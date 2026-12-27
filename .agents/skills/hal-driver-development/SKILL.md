---
name: hal-driver-development
version: 1.0.0
description: >-
  This skill should be used when writing, porting, reviewing, or debugging
  device drivers in hypercolor-hal: USB, HID, SMBus, serial, and MIDI hardware.
  Triggers on "add a driver", "port a driver", "implement protocol", "device not
  working", "wrong colors on my keyboard", "wire format", "encode frame", "USB
  HID packet", "zerocopy struct", "CommandBuffer", "device database entry",
  "transport type", "udev rule", "keepalive", "response parsing", "LCD panel
  driver", "add device support", or any work in crates/hypercolor-hal/. For
  drivers that talk over the network, use network-driver-development.
---

# Hypercolor HAL Driver Development

A HAL driver is a pure encoder (`Protocol`), a row that says which USB ID it
drives and how to open it (`DeviceDescriptor`), a udev grant, and an entry in
the public device database. `hypercolor-core` owns the session: it opens the
transport, runs your commands, retries, reconnects, and applies brightness.

`hypercolor-hal` must never depend on `hypercolor-core`.

## Is HAL the right crate?

A HAL descriptor gives you wire encoding on the shared USB or SMBus backend and
nothing else. Every module derived from descriptors gets the `protocol_catalog`
capability alone (`src/database.rs`). Choose a standalone driver crate instead
when the device needs user configuration, pairing, credentials, active
discovery, or control surfaces, even if it hangs off a serial port:
`hypercolor-driver-adalight` is a crate because its boards have no USB identity
to claim and the user names the port. That path is the
`network-driver-development` skill.

Name the module after the silicon or OEM family, not the brand on the box. A
rebranded SKU is another descriptor or model enum variant in the family it
shares a wire format with.

## Start from the closest driver

Paths are under `crates/hypercolor-hal/src/drivers/`.

| Your device | Read first |
| --- | --- |
| Keyboard or mouse taking checksummed feature reports | `razer/` |
| Output-report frames bracketed by feature-report commands | `wooting/` |
| Topology learned from a reply, status packets interleaved | `nzxt/gen2.rs`, `asus/protocol.rs` |
| Fan hub with activate, color, commit phases | `lianli/ene.rs`, `corsair/lighting_node/` |
| Many channels, skip what did not change | `nollie/`, `asus/smbus.rs` |
| LCD over HID | `thermalright/`, `lianli/lcd.rs`, `corsair/lcd/` |
| LCD over USB bulk | `lianli/universal_screen.rs` |
| One USB ID, several firmware protocols | `lianli/devices.rs`, `thermalright/devices.rs` |
| Two USB functions, a radio link, flow control | `lianli/wireless/` |
| USB MIDI with a display | `push2/` |
| Serial text protocol | `dygma/` |
| SMBus | `asus/smbus.rs`, `asus/smbus_probe.rs` |

## Rules that came from hardware

Each of these was a real failure. The reasons and the commits behind them are
in `references/hardware-lessons.md`.

1. **Keep input alive.** A keyboard, mouse, headset, or laptop goes through the
   host HID stack (`UsbHidRaw`, `UsbHidApi`). `UsbControl`, `UsbHid`, and
   `UsbBulk` detach the kernel driver from the interface they claim, and an
   interface that carries input stops working. An interface can look
   vendor-only in software and still be a live HID mouse.
2. **Colors arrive finished.** The bytes in `encode_frame_into` already have
   global, zone, and device brightness applied. Do not dim, gamma correct, or
   decode them again. If the device runs its own gamma curve, report
   `DeviceColorSpace::Srgb` in `capabilities()`.
3. **Set hardware brightness to full in `init_sequence`.** Nothing in the
   daemon calls `encode_brightness` today. A screen's backlight is the
   exception: the daemon drives it through `encode_display_backlight`.
4. **You reorder the channels.** `SegmentInfo::color_format` describes the
   wire; no shared stage converts for you.
5. **A missing topology reply fails init.** Never fall through to a connected
   device with no channels.
6. **`Unsolicited` is not `Busy`.** `Busy` resends the command. `Unsolicited`
   reads the next report without resending, which is what a device that
   volunteers fan speeds needs.
7. **Never encode a firmware write or a persistent save.** If the vendor
   protocol has one, name it in the spec and leave it out of the code.
8. **Skip frames with `FrameBatch`, not with an empty command list.** Return
   `Unchanged` or `Held` and say which.
9. **A keepalive failure ends the session.** Traffic that may miss belongs in
   `pump_frame_into`.
10. **Placeholder serials collapse two devices into one.** If firmware reports
    the same serial on every unit, set `serial_quirk`.
11. **Unsafe means unregistered.** If a wrong byte can brick firmware, lose
    input, wedge a bus, or stop a fan, the encoder may exist but no descriptor
    points at it (Spec 89 section 5).

## Build it

### 1. Encoder

Implement `Protocol` (`src/protocol.rs`). Put the encoding in
`encode_frame_into` and let `encode_frame` call it; the default direction
allocates on every frame. Fill commands through `CommandBuffer`, which recycles
slots and their byte buffers. Normalize the color slice to `total_leds()` with a
private `Cow` helper; Razer's logs a `warn!` on a length mismatch, which is the
behavior to copy.

`references/protocol-implementation.md` covers the trait method by method, what
the USB actor does with each response status, partial and held frames, keepalive
versus pump, and the display engine for LCD panels.

`references/zerocopy-wire-formats.md` covers packet structs.

### 2. Transport and descriptor

HID devices declare a platform-free `TransportIntent` and resolve it with
`resolve_current_transport`. `HostManaged` becomes hidraw on Linux and hidapi
elsewhere. `Direct` becomes a claimed `UsbHid` interface on Linux and hidapi
elsewhere, so it is only for devices with no input function. Never write
`TransportType::UsbHidRaw` in a descriptor: it exists only on Linux.

Two cases need a literal `TransportType::UsbHidApi`: selecting a collection by
usage page without knowing the interface, and mixing output reports with feature
reports, because the hidraw transport opens one kind of handle and refuses any
transfer type but `Primary`.

`references/transports.md` has the full table, who owns the report ID byte on
each one, and how SMBus, serial, MIDI, and paired USB functions differ.

A descriptor names every field, so copy a current one
(`thermalright/devices.rs` is short). The parts that surprise people:

- `protocol.id` is `"<driver_id>/<model>"`. The half before the slash becomes
  the driver module ID, the `config.drivers` key, and the filter for enabled
  drivers. Keep it identical across the module.
- `DeviceFamily` is a struct. Use `DeviceFamily::new_static("acme", "Acme")`;
  there is no enum to extend.
- `resolve_current_transport(..).expect(..)` is not const, so those tables live
  in a `LazyLock<Vec<DeviceDescriptor>>`.
- `firmware_predicate` receives the **USB product string**, not a version your
  protocol parsed. It runs during the scan, before anything is opened.
- `release_predicate` receives `bcdDevice`. A descriptor with one never matches
  a device whose release is unknown.
- `firmware_predicate` picks between descriptors and never rules a unit out.
  Read [Unknown firmware](#unknown-firmware) before you split one USB ID.
- `stability` starts as `DriverStability::Experimental`. Descriptors that share
  a protocol ID must agree on it.

Then add `descriptors.extend_from_slice(..)` for the family in
`src/database.rs` and `pub mod` in `src/drivers/mod.rs`. No row in
`BUILTIN_DRIVERS` is needed: `hypercolor-driver-builtin` derives HAL modules
from the database.

An SMBus device has no USB ID, so it has no `DeviceDescriptor` and none of the
steps above find it. It registers through a probe in `src/smbus_registry.rs`.
`references/transports.md` lists every place to touch.

#### Unknown firmware

`ProtocolDatabase::lookup_with_firmware` (`src/database.rs`) drops the
descriptors whose `release_predicate` rejects the unit, then takes the first
match in this order:

1. a descriptor whose `firmware_predicate` accepts the product string
2. a descriptor with no `firmware_predicate`
3. the first descriptor registered for that USB ID, **even though its
   `firmware_predicate` said no**

A missing product string starts at step 2. So a revision you have never seen is
still opened and sent an init sequence, unless `release_predicate` stops it.
When the wrong protocol could harm the device:

- **`bcdDevice` tells the revisions apart.** Put a `release_predicate` that
  accepts only the releases you know on every descriptor for that USB ID. A unit
  with any other release then matches nothing and is never opened. One
  descriptor without a release predicate undoes this. The ASUS NEO logo in
  `asus/devices.rs` works this way, and `tests/asus_neo_tests.rs` proves it.
- **Only the product string tells them apart.** Assume the descriptor from step
  2 or 3 will meet hardware it does not know. Its init sequence must begin with
  a read-only identity query whose reply is required, and `parse_response` must
  return `ProtocolError::DeviceError` with `ResponseStatus::Unsupported` for a
  model it does not recognize. The connect fails, nothing after the query is
  sent, and the daemon does not retry it on its own. `parse_response` in
  `thermalright/hid_lcd.rs` shows the refusal.
- **`ProtocolCommand::listen` does not identify anything.** Its reply is
  optional, so a device that stays silent passes and gets the next command. Use
  it only when that command is safe to send to a stranger.
- **Neither works and there is no safe query.** Leave the USB ID unregistered.

Test the answer you chose with
`ProtocolDatabase::lookup_with_firmware(vid, pid, Some("made-up string"), Some(0x9999))`,
and once more with `None` for the product string.

### 3. udev

Every USB descriptor needs a grant in `udev/70-hypercolor.rules`, scoped to the
product and, on any vendor that also makes input devices, to the exact
interface you open. `tests/udev_rules_tests.rs` evaluates the rules against
every descriptor and prints the line to add when one is missing.
`references/udev-and-input-safety.md` has the forms and the reasoning. SMBus
needs no new rule: one existing rule covers every `/dev/i2c-*` node.

### 4. Tests

Integration tests go in `crates/hypercolor-hal/tests/<family>_*_tests.rs` and
need no hardware. Feed asymmetric colors such as `[10, 20, 30]` so a channel
swap shows. Assert `transfer_type`, `post_delay`, and `expects_response` along
with the bytes. Cover chunk boundaries, short and long color slices, a
malformed reply, an empty reply, and an unsolicited report ahead of the real
one. Add a case to `benches/protocol_encoding.rs`.

Input devices also get a safety test that lists the expected interface, usage
page, and usage for each product and rejects any transport that claims an
interface. Copy `razer_input_safety_tests.rs` or
`corsair_peripheral_input_safety_tests.rs`.

Tests that need a device are `#[ignore]` with a reason and check an environment
variable before opening anything (`razer_hardware_smoke.rs`).

### 5. The rest of the repository

| File | When |
| --- | --- |
| `docs/specs/NN-<family>-driver.md` | Every new protocol; see the `protocol-research` skill |
| `data/drivers/vendors/<vendor>.toml`, then `just compat` | Every new device. Leave `verification` out unless someone ran it |
| `docs/content/hardware/usb-devices.md` | New family, or anything a user must install or configure |
| `e2e/harness/browser-config.toml` | New family: add a disabled `[drivers.<id>]`. The daemon test `browser_e2e_config_disables_every_compiled_driver` fails without it |
| `crates/hypercolor-core/src/device/conflicts/catalog.toml` | The vendor ships software that holds the same interface |
| `crates/hypercolor-openrgb-host/data/detectors.toml` | OpenRGB has a detector for the device, so both would claim it |
| `crates/hypercolor-ui/src/vendors.rs` | New vendor name or logo in the UI |

An open ARGB header takes fans, coolers, and rings only if its segment is a
`Strip` named like the others: `Channel 1`, `ARGB Header 1`. A new naming scheme
goes in `HEADER_NAMES` in `src/attachment_profile.rs`. Parts with their own
layout, such as strimer cables, also touch that file and `src/protocol_config.rs`,
which match on protocol ID constants there. A new protocol ID that should behave
like an existing one has to be added by hand.

### 6. Gates

```bash
just test-crate hypercolor-hal
just compat-check
just bench-hal <case>
just verify
```

`just verify` does not run `compat-check`; CI does. On Linux,
`just udev-install` installs the rules for a device on your desk.

## Say what was not tested

A driver nobody has run ships, honestly labeled:

- `DriverStability::Experimental` on the descriptor
- no `verification` key on the TOML row (it defaults to `unverified`)
- spec status "Implemented, awaiting hardware confirmation"
- open questions and a field test plan in the spec, as in
  `docs/specs/96-thermalright-hid-lcd-driver.md` sections 9 and 11
- a PR body that says which claims come from captures, which from another
  project's source, and which are guesses

A capture from someone else's machine, a protocol catalog entry, or a passing
test suite is not hardware evidence. Promotion changes the label and the TOML
row together and cites the evidence (Spec 89 section 6).

## Debugging a device that misbehaves

For "everything stutters" or "my USB devices lag", read telemetry before you
touch an encoder. Against a running daemon:

```bash
just diagnose --json
hypercolor diagnose --system -j
```

Then place the fault using the JSON `snapshot`:

- `render.latest_frame.gpu_sample_stale`, or `output_frame_source` of
  `published_frame`: the LEDs were handed old data before any USB write.
- `device_output.items[]`, one entry per queue: compare `fps_sent` with
  `fps_target`, then read `avg_queue_wait_ms`, `avg_write_ms`, `errors_total`,
  and `last_error`. One family with slow writes or errors is a transport or
  protocol problem. Every family slow at once is not.
- `frames_dropped` is a sum of two counters beside it. `coalesced_target_cadence`
  is healthy: a device capped below the render rate replaces its pending frame
  on purpose. `coalesced_backend_overrun` is not: a newer frame arrived while the
  transport or its worker was still behind.
- `usb.display_frames_delayed_for_led_total` and
  `display_led_priority_wait_avg_ms`: an LCD sharing the actor with LEDs is
  waiting its turn.

`RUST_LOG=info,hypercolor_hal=trace,hypercolor_core::device=trace just daemon`
prints packets in both directions. Keep the leading `info`: `RUST_LOG` replaces the
whole filter, so without it every other target goes silent. Do not lower FPS,
LED counts, or resolution to hide a symptom.

## References

- `references/protocol-implementation.md`: trait contract, actor behavior, displays
- `references/transports.md`: transport choice, report IDs, per-transport behavior
- `references/zerocopy-wire-formats.md`: packet structs and parsing
- `references/udev-and-input-safety.md`: grants and input devices
- `references/hardware-lessons.md`: failures by symptom, and per-family wire quirks
- `docs/specs/16-hardware-abstraction-layer.md`, `docs/specs/89-experimental-drivers-and-device-verification.md`
