+++
title = "Adding a HAL driver"
description = "Add a USB, HID, SMBus, serial, or MIDI device to Hypercolor: research, the Protocol trait, descriptors, udev rules, tests, the device database, and shipping it honestly when nobody has run it yet."
weight = 30
+++

A HAL driver teaches Hypercolor to talk to a device plugged into the machine. You write an
encoder that turns colors into bytes, a descriptor that says which USB ID it belongs to and
how to open it, and tests that pin the bytes. The daemon does the rest: it opens the device,
retries, reconnects, and applies brightness.

You do not need to own the device to contribute one. You do need to say so, and this page
covers how.

---

## Is this the right page?

Use a HAL driver for a device with a USB ID or an SMBus address: keyboards, mice, fan hubs,
strips behind a controller, LCD panels, motherboards, RAM.

Follow [Adding a network driver](@/contributing/adding-a-network-driver.md) instead when the
device lives on the network, or when it needs an address typed in, pairing, credentials, or
its own control surface. That includes generic serial boards with no USB identity of their
own.

Check `data/drivers/vendors/` first. Your device may already have a row with research notes,
or share a protocol with a family that is supported. In that case the work may be a single
new descriptor.

{% <callout type="warning"> %}
Ask one question before you write code: if this encoder is wrong, can the device or the
computer end up worse than "the lights look wrong"? If a mistake could corrupt firmware,
disable a keyboard, wedge a bus, or stop a fan, open an issue first. Those drivers do not get
registered until someone has proven them safe.
{% </callout> %}

---

## What a driver touches

| Path | What goes there |
|---|---|
| `docs/specs/NN-<family>-driver.md` | The wire format and where each fact came from |
| `crates/hypercolor-hal/src/drivers/<family>/` | Packets, the encoder, descriptors |
| `crates/hypercolor-hal/src/drivers/mod.rs` | `pub mod <family>;` |
| `crates/hypercolor-hal/src/database.rs` | One line that adds your descriptors |
| `crates/hypercolor-hal/src/smbus_registry.rs` | SMBus only: the probe and the protocol ID |
| `udev/70-hypercolor.rules` | Permission to open a USB device on Linux |
| `crates/hypercolor-hal/tests/` | Encoding and registration tests |
| `data/drivers/vendors/<vendor>.toml` | The public compatibility entry |
| `e2e/harness/browser-config.toml` | A disabled entry, for a new family only |

`hypercolor-hal` sits below `hypercolor-core` and must never depend on it. Name the family
after the silicon or OEM that defines the protocol, not the brand on the box, so rebranded
products share one encoder.

---

## Step 1: Research and write the spec

The best source is a USB capture of the vendor's software driving the device. Use Wireshark
with USBPcap on Windows or `usbmon` on Linux. Capture solid red, then solid green, and compare
them: the bytes that change are the colors and possibly a checksum. Capture the software
starting up and closing too, since that is where the handshake and the way back to hardware
lighting live.

Without a capture, use vendor SDKs and other open-source projects. Take the facts and write
them in your own words. Many of those projects are GPL, so do not copy code. Record the
project, commit, and license.

Put the result in `docs/specs/` before you implement. Good models are
`90-wooting-protocol-driver.md` and `96-thermalright-hid-lcd-driver.md`: both were written
without the hardware and list what is still unknown.

If you work with an AI agent, `.agents/skills/protocol-research/` and
`.agents/skills/hal-driver-development/` hold the long versions of this page, and the
`driver-porter` agent runs the whole sequence.

---

## Step 2: Define the packets

The rest of this page builds a driver for an invented product, the Acme Strip Controller: 90
LEDs, 64-byte HID output reports, 20 LEDs per packet.

Fixed-size packets are `#[repr(C)]` structs with zerocopy derives and a compile-time size
check. In `crates/hypercolor-hal/src/drivers/acme/packet.rs`:

```rust
//! Acme strip controller packets.

use zerocopy::{FromZeros, Immutable, IntoBytes, KnownLayout};

pub const PACKET_LEN: usize = 64;
pub const LEDS_PER_PACKET: usize = 20;

pub const CMD_MODE: u8 = 0x01;
pub const CMD_BRIGHTNESS: u8 = 0x02;
pub const CMD_COLOR: u8 = 0x10;

pub const MODE_HARDWARE: u8 = 0x00;
pub const MODE_DIRECT: u8 = 0x01;

/// One command and its argument.
#[derive(FromZeros, IntoBytes, KnownLayout, Immutable)]
#[repr(C)]
pub struct ControlPacket {
    pub command: u8,
    pub value: u8,
    pub reserved: [u8; 62],
}

/// Colors for up to 20 LEDs.
#[derive(FromZeros, IntoBytes, KnownLayout, Immutable)]
#[repr(C)]
pub struct ColorPacket {
    pub command: u8,
    pub start_led: u8,
    pub led_count: u8,
    pub reserved: u8,
    pub rgb: [u8; LEDS_PER_PACKET * 3],
}

const _: () = assert!(
    std::mem::size_of::<ControlPacket>() == PACKET_LEN,
    "ControlPacket must match the 64-byte output report"
);
const _: () = assert!(
    std::mem::size_of::<ColorPacket>() == PACKET_LEN,
    "ColorPacket must match the 64-byte output report"
);
```

- Derive `FromBytes` instead of `FromZeros` for a packet you also parse. Never derive both.
- Use `zerocopy::byteorder` types such as `U16<LittleEndian>` for multi-byte fields.
- These packets have no report ID field, because the transport adds it in the report mode
  chosen in step 4. With a mode ending in `WithReportId` the packet carries it as its first
  byte. Getting this wrong shifts every byte by one.

---

## Step 3: Implement `Protocol`

The trait is in `crates/hypercolor-hal/src/protocol.rs`. It does no I/O: it returns commands
and interprets replies. In `protocol.rs`:

```rust
//! Acme strip controller encoder.

use std::borrow::Cow;
use std::time::Duration;

use hypercolor_types::device::{
    DeviceCapabilities, DeviceColorFormat, DeviceColorSpace, DeviceFeatures, DeviceTopologyHint,
    SegmentInfo,
};
use tracing::warn;
use zerocopy::FromZeros;

use crate::protocol::{
    CommandBuffer, FrameBatch, Protocol, ProtocolCommand, ProtocolError, ProtocolResponse,
    ResponseStatus, TransferType,
};

use super::packet::{
    CMD_BRIGHTNESS, CMD_COLOR, CMD_MODE, ColorPacket, ControlPacket, LEDS_PER_PACKET, MODE_DIRECT,
    MODE_HARDWARE,
};

const LED_COUNT: u32 = 90;

pub struct AcmeProtocol;

fn normalize_colors(colors: &[[u8; 3]]) -> Cow<'_, [[u8; 3]]> {
    let expected = LED_COUNT as usize;
    if colors.len() == expected {
        return Cow::Borrowed(colors);
    }
    warn!(
        actual = colors.len(),
        expected, "Acme frame length mismatch; padding or truncating"
    );
    let mut normalized = colors.to_vec();
    normalized.resize(expected, [0, 0, 0]);
    Cow::Owned(normalized)
}

fn push_control(buffer: &mut CommandBuffer<'_>, command: u8, value: u8) {
    let mut packet = ControlPacket::new_zeroed();
    packet.command = command;
    packet.value = value;
    buffer.push_struct(
        &packet,
        true,
        Duration::ZERO,
        Duration::ZERO,
        TransferType::Primary,
    );
}

impl Protocol for AcmeProtocol {
    fn name(&self) -> &'static str {
        "Acme Strip Controller"
    }

    fn init_sequence(&self) -> Vec<ProtocolCommand> {
        let mut commands = Vec::new();
        let mut buffer = CommandBuffer::new(&mut commands);
        push_control(&mut buffer, CMD_MODE, MODE_DIRECT);
        push_control(&mut buffer, CMD_BRIGHTNESS, 0xFF);
        buffer.finish();
        commands
    }

    fn shutdown_sequence(&self) -> Vec<ProtocolCommand> {
        let mut commands = Vec::new();
        let mut buffer = CommandBuffer::new(&mut commands);
        push_control(&mut buffer, CMD_MODE, MODE_HARDWARE);
        buffer.finish();
        commands
    }

    fn encode_frame(&self, colors: &[[u8; 3]]) -> Vec<ProtocolCommand> {
        let mut commands = Vec::new();
        self.encode_frame_into(colors, &mut commands);
        commands
    }

    fn encode_frame_into(
        &self,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
    ) -> FrameBatch {
        let colors = normalize_colors(colors);
        let mut buffer = CommandBuffer::new(commands);
        for (index, chunk) in colors.chunks(LEDS_PER_PACKET).enumerate() {
            let mut packet = ColorPacket::new_zeroed();
            packet.command = CMD_COLOR;
            packet.start_led =
                u8::try_from(index * LEDS_PER_PACKET).expect("start LED should fit in u8");
            packet.led_count = u8::try_from(chunk.len()).expect("chunk length should fit in u8");
            packet.rgb[..chunk.len() * 3].copy_from_slice(chunk.as_flattened());
            buffer.push_struct(
                &packet,
                false,
                Duration::ZERO,
                Duration::ZERO,
                TransferType::Primary,
            );
        }
        buffer.finish();
        FrameBatch::WHOLE
    }

    fn parse_response(&self, data: &[u8]) -> Result<ProtocolResponse, ProtocolError> {
        let status = match data {
            [CMD_MODE | CMD_BRIGHTNESS, 0x00, ..] => ResponseStatus::Ok,
            [CMD_MODE | CMD_BRIGHTNESS, 0x01, ..] => {
                return Err(ProtocolError::DeviceError {
                    status: ResponseStatus::Busy,
                });
            }
            [CMD_MODE | CMD_BRIGHTNESS, ..] => {
                return Err(ProtocolError::DeviceError {
                    status: ResponseStatus::Failed,
                });
            }
            [] => {
                return Err(ProtocolError::MalformedResponse {
                    detail: "the controller did not answer".to_owned(),
                });
            }
            _ => ResponseStatus::Unsolicited,
        };
        Ok(ProtocolResponse {
            status,
            data: Vec::new(),
        })
    }

    fn zones(&self) -> Vec<SegmentInfo> {
        vec![SegmentInfo {
            name: "Strip".to_owned(),
            led_count: LED_COUNT,
            topology: DeviceTopologyHint::Strip,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }]
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            led_count: LED_COUNT,
            supports_direct: true,
            supports_brightness: false,
            has_display: false,
            display_resolution: None,
            max_fps: 60,
            color_space: DeviceColorSpace::Rgb,
            features: DeviceFeatures::default(),
        }
    }

    fn total_leds(&self) -> u32 {
        LED_COUNT
    }

    fn frame_interval(&self) -> Duration {
        Duration::from_millis(16)
    }
}
```

### Colors arrive ready to send

Brightness and the conversion to LED output are done before your encoder runs. Do not dim or
gamma correct. Two things are still yours:

- **Channel order.** If the device wants green first, write green first. `color_format`
  describes the wire; nothing converts for you.
- **Color space.** The default, `DeviceColorSpace::Rgb`, sends linear bytes, which is right
  when a byte is a PWM duty. If the firmware applies its own gamma curve, return
  `DeviceColorSpace::Srgb`, or dark scenes will turn black.

Nothing in the daemon calls `encode_brightness` today, so set the device's own LED brightness
to full during init as the example does. A screen's backlight is different: implement
`encode_display_backlight`, set `features.display_backlight`, and the daemon drives it.

### What your reply status does

| Return | Effect |
|---|---|
| A response with status `Ok` | Continue |
| `Err(DeviceError)` with status `Busy` or `Timeout` | Wait briefly and resend the command, up to three times. If the device is still busy, stop |
| A response with status `Busy` or `Timeout` | The same resends, but then **accept** the reply and continue |
| A response with status `Unsolicited` | Read the next report without resending |
| Any other `Err` | Stop |

When a command stops during init, the connection fails. The daemon tries again later, unless
the error's status was `Unsupported`.

A device that is still busy after the last resend never confirmed that it took the command. If
the command matters, as both init commands do here, return the error form so the user sees a
failed connection and not a connected device that stays dark. Do the same when a required
reply is missing or wrong. On Windows and macOS an input report that never came reaches you as
an empty slice.

Use `Unsolicited` for status reports the device sends on its own. Answering them with `Busy`
resends the command over and over.

### Optional hooks

| Hook | For |
|---|---|
| `connect_timeout` | Startup that needs more than five seconds |
| `keepalive`, `keepalive_commands` | Devices that fall back to their own lighting without traffic. A failed keepalive ends the session |
| `frame_pump_interval`, `pump_frame_into` | Resending the last frame, or pacing output on acknowledgements |
| `frame_write_finished` | Sending only the LEDs that changed |
| `session_restart` | Recovery that needs a fresh connection |
| `encode_display_payload_into` | LCD panels, with helpers in `crates/hypercolor-hal/src/display/` |

---

## Step 4: Register the device

In `devices.rs`:

```rust
//! Acme device descriptors.

use std::sync::LazyLock;

use hypercolor_types::device::{DeviceFamily, DriverStability};

use crate::protocol::Protocol;
use crate::registry::{DeviceDescriptor, HidRawReportMode, ProtocolBinding};
use crate::transport::{
    HidAccessMode, HidTransportIntent, TransportIntent, resolve_current_transport,
};

use super::packet::PACKET_LEN;
use super::protocol::AcmeProtocol;

pub const ACME_VENDOR_ID: u16 = 0x1209;
pub const ACME_STRIP_PID: u16 = 0x0001;

const ACME_TRANSPORT: TransportIntent = TransportIntent::Hid(HidTransportIntent {
    access: HidAccessMode::HostManaged,
    interface: 0,
    report_id: 0x00,
    report_mode: HidRawReportMode::OutputReport,
    max_report_len: PACKET_LEN + 1,
    usage_page: None,
    usage: None,
});

fn build_strip() -> Box<dyn Protocol> {
    Box::new(AcmeProtocol)
}

static ACME_DESCRIPTORS: LazyLock<Vec<DeviceDescriptor>> = LazyLock::new(|| {
    vec![DeviceDescriptor {
        vendor_id: ACME_VENDOR_ID,
        product_id: ACME_STRIP_PID,
        name: "Acme Strip Controller",
        family: DeviceFamily::new_static("acme", "Acme"),
        transport: resolve_current_transport(ACME_TRANSPORT)
            .expect("Acme HID transport should support the current platform"),
        protocol: ProtocolBinding {
            id: "acme/strip",
            build: build_strip,
        },
        firmware_predicate: None,
        release_predicate: None,
        serial_quirk: None,
        stability: DriverStability::Experimental,
    }]
});

#[must_use]
pub fn descriptors() -> &'static [DeviceDescriptor] {
    ACME_DESCRIPTORS.as_slice()
}
```

Then `mod.rs`:

```rust
//! Acme lighting controllers.

pub mod devices;
pub mod packet;
pub mod protocol;
```

Add `pub mod acme;` to `src/drivers/mod.rs`, and in `src/database.rs`, next to the other
families:

```rust
descriptors.extend_from_slice(crate::drivers::acme::devices::descriptors());
```

The part of the protocol ID before the slash becomes the driver's ID in configuration.
Everything after registration is automatic: the driver shows up in the daemon, the API, and
the UI.

### Choosing a transport

| Device | Use |
|---|---|
| HID, and anything with keys or a pointer | An intent with `HidAccessMode::HostManaged`, as above. The system's HID driver stays attached. Runs over hidraw on Linux and hidapi elsewhere |
| HID, found by usage page or mixing output and feature reports | `TransportType::UsbHidApi`, also safe for input devices |
| HID controller with no input function that needs endpoint access | An intent with `HidAccessMode::Direct` |
| Bulk endpoints, vendor control requests, serial ports | `UsbBulk`, `UsbVendor`, `UsbSerial` |

`UsbControl`, `UsbHid`, and `UsbBulk` take the interface away from the operating system. On an
input device that stops the keyboard or mouse.

### One USB ID, several protocols

Register one descriptor per protocol and tell them apart with what USB reports before the
device is opened: `firmware_predicate` receives the product string and `release_predicate`
receives `bcdDevice`. If a version can only be learned by asking, handle it inside the
protocol.

Then decide what happens to a revision you have never seen, because the two predicates treat
it differently:

- `release_predicate` is a filter. If every descriptor for the USB ID has one and none accepts
  the device's release, the device is left alone.
- `firmware_predicate` is only a preference. When no product string matches, the device gets
  the descriptor without a `firmware_predicate`, and if there is none, the first one
  registered.

So if the wrong protocol could harm the device, give every descriptor for that ID a
`release_predicate` that accepts only the releases you know. If `bcdDevice` does not tell the
revisions apart, start `init_sequence` with a command that only reads the model, and return
`Err(ProtocolError::DeviceError { status: ResponseStatus::Unsupported })` for one you do not
recognize. Nothing after that command is sent. If there is no safe way to ask, do not register
the ID.

Test the outcome with `ProtocolDatabase::lookup_with_firmware`, passing a product string and a
release nobody has reported.

If every unit of a product reports the same serial number, list that value in `serial_quirk`
so that two of them stay two devices.

### SMBus devices

RAM, motherboards, and graphics cards on SMBus have no USB ID, so they get no descriptor. They
are found by a probe that `crates/hypercolor-hal/src/smbus_registry.rs` calls, and the same
file maps a protocol ID to your encoder. Until your probe is called from both functions there,
the device never appears. "Registering an SMBus family" in
`.agents/skills/hal-driver-development/references/transports.md` lists every place to change.
Skip step 5: one existing rule covers all SMBus devices.

---

## Step 5: Grant access on Linux

Add a rule for the product to `udev/70-hypercolor.rules`:

```udev
# Acme Strip Controller
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1209", ATTRS{idProduct}=="0001", MODE="0660", GROUP="users", TAG+="uaccess"
```

Never grant a whole vendor. If the vendor makes keyboards, mice, or headsets, restrict the
rule to the lighting interface. Access to the others would expose keystrokes to local
programs:

```udev
SUBSYSTEM=="hidraw", ATTRS{modalias}=="usb:v1532p0044d*ic03isc*ip*in00", MODE="0660", GROUP="users", TAG+="uaccess"
```

The udev tests check every descriptor against the file and print the rule you are missing.

---

## Step 6: Test the bytes

Tests run without hardware and live in `crates/hypercolor-hal/tests/`, here
`acme_protocol_tests.rs`:

```rust
use hypercolor_hal::database::ProtocolDatabase;
use hypercolor_hal::drivers::acme::devices::{ACME_STRIP_PID, ACME_VENDOR_ID};
use hypercolor_hal::drivers::acme::protocol::AcmeProtocol;
use hypercolor_hal::protocol::{Protocol, ProtocolError, ResponseStatus};
use hypercolor_types::device::DriverStability;

#[test]
fn frame_splits_into_twenty_led_packets() {
    let commands = AcmeProtocol.encode_frame(&[[10, 20, 30]; 90]);

    assert_eq!(commands.len(), 5);
    assert!(commands.iter().all(|command| command.data.len() == 64));
    assert_eq!(&commands[0].data[..7], &[0x10, 0, 20, 0, 10, 20, 30]);

    let last = &commands[4].data;
    assert_eq!(&last[..3], &[0x10, 80, 10]);
    assert_eq!(&last[4 + 30..], &[0; 30], "unused slots stay black");
}

#[test]
fn unrelated_reports_are_not_replies() {
    let response = AcmeProtocol
        .parse_response(&[0x7F, 0x01, 0x02])
        .expect("a status report should parse");
    assert_eq!(response.status, ResponseStatus::Unsolicited);
}

#[test]
fn a_busy_reply_is_an_error() {
    assert!(matches!(
        AcmeProtocol.parse_response(&[0x01, 0x01]),
        Err(ProtocolError::DeviceError {
            status: ResponseStatus::Busy
        })
    ));
}

#[test]
fn silence_fails_the_handshake() {
    assert!(matches!(
        AcmeProtocol.parse_response(&[]),
        Err(ProtocolError::MalformedResponse { .. })
    ));
}

#[test]
fn strip_is_registered_as_experimental() {
    let descriptor = ProtocolDatabase::lookup(ACME_VENDOR_ID, ACME_STRIP_PID)
        .expect("the strip should be registered");
    assert_eq!(descriptor.protocol.id, "acme/strip");
    assert_eq!(descriptor.stability, DriverStability::Experimental);
}
```

Use colors with three different channels, so a swap fails the test. Take expected bytes from
the spec or a capture, never from the encoder's own output. Also test a color slice that is
too short or too long, encoding twice into the same buffer, and any checksum.

A driver for an input device needs a test that lists the interface each product opens and
refuses a transport that would claim it. `razer_input_safety_tests.rs` shows the shape.

Add a case to `crates/hypercolor-hal/benches/protocol_encoding.rs` if your encoder does more
than copy bytes.

---

## Step 7: Tell the rest of the project

Add the device to `data/drivers/vendors/<vendor>.toml`:

```toml
[[devices]]
pid = 0x0001
name = "Strip Controller"
type = "argb_controller"
status = "supported"
driver = "acme"
transport = "usb_hid_raw"
leds = 90
notes = "Wire format from a public protocol write-up; not run on hardware yet."
```

The first device from a vendor needs a new file that starts with a `[vendor]` table, as shown
in `data/drivers/README.md`.

Leave `verification` out unless someone ran it. Regenerate the matrix with `just compat` and
commit what it writes. Never edit the generated files yourself.

Then check which of these apply:

| If | Then |
|---|---|
| The family is new | Add `[drivers.acme]` with `enabled = false` to `e2e/harness/browser-config.toml`. A daemon test fails without it |
| Vendor software holds the device | Add it to `crates/hypercolor-core/src/device/conflicts/catalog.toml` |
| OpenRGB can drive the device too | Update `crates/hypercolor-openrgb-host/data/detectors.toml` so both do not claim it |
| Users must install or configure something | Say so in [USB devices](@/hardware/usb-devices.md) or [Device quirks](@/hardware/device-quirks.md) |

---

## Step 8: Run the checks

```bash
just test-crate hypercolor-hal
just compat-check
just verify
```

`just verify` does not include `compat-check`. CI runs it as a separate job.

---

## Try it on hardware

If you have the device, close the vendor's software, install the udev rules on Linux, and run
the daemon with packet logging:

```bash
just udev-install
RUST_LOG=info,hypercolor_hal=trace,hypercolor_core::device=debug just daemon
```

Look for more than "it lights up":

- Solid red, green, and blue each show the right color.
- A single lit LED moves in the right direction along the device.
- A slow fade to black stays smooth and does not cut out early.
- A static color survives a minute, and black stays black.
- Unplugging and replugging recovers without a restart.
- Quitting the daemon hands the device back to its own lighting.
- Keyboard and mouse input keeps working throughout.

Record the device, firmware, operating system, and what you checked. That is the evidence
that moves a driver from experimental to stable.

If you do not have the device, that is fine. Keep `DriverStability::Experimental`, leave
`verification` out of the database row, set the spec status to "Implemented, awaiting hardware
confirmation", and write steps an owner can follow to test it. Say in the pull request which
facts came from a capture, which came from another project, and which are guesses. Passing
tests show that the encoder matches the spec. They do not show that the spec matches the
device.

---

## Checklist

- [ ] Spec in `docs/specs/` with sources, open questions, and a test plan
- [ ] Packet structs with compile-time size checks
- [ ] `encode_frame_into` holds the encoding and `encode_frame` calls it
- [ ] No brightness or gamma math in the encoder
- [ ] A required reply that never comes is an error
- [ ] Input devices use the system HID stack and have a safety test
- [ ] Descriptor registered with `DriverStability::Experimental`, or for SMBus, the probe and
      its catalog entry
- [ ] One USB ID with several protocols: a test for an unknown revision
- [ ] udev rule scoped to the product, and to the interface on input vendors
- [ ] Tests for bytes, chunk boundaries, replies, and registration
- [ ] Database row added and `just compat` run
- [ ] `just compat-check` and `just verify` pass
- [ ] Pull request says what was and was not run on hardware

---

## Related pages

- [Adding a network driver](@/contributing/adding-a-network-driver.md): devices reached over the network
- [Debugging](@/contributing/debugging.md): log targets and the diagnose command
- [USB devices](@/hardware/usb-devices.md): permissions and transports from the user's side
- [Compatibility](@/hardware/compatibility.md): the generated device list
