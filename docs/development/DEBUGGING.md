# Debugging devices and drivers

This guide is for someone holding a device that Hypercolor does not find, does
not light, or lights wrongly, and who is ready to read packets. It covers
detection, permissions, the wire, and testing without the hardware.

Related guides:

- Your lights are wrong and you are not changing code:
  [Troubleshooting](../content/troubleshooting/_index.md)
- Logs, `hypercolor diagnose`, frame timing, Servo, and display faces:
  [Debugging & diagnostics](../content/contributing/debugging.md)
- Writing the driver in the first place:
  [Adding a HAL driver](../content/contributing/adding-a-driver.md)

## Find the layer that fails

Work down this list and stop at the first step that fails.

| Step | Check | If it fails |
| --- | --- | --- |
| The system sees the device | `lsusb`, or Device Manager on Windows | Cable, hub, or port |
| A driver claims it | `hypercolor devices unclaimed` does not list it | [No driver matched](#no-driver-matched) |
| Discovery finds it | `hypercolor-debug detect` prints it | [Watch discovery](#watch-discovery) |
| The daemon can open it | No `Permission denied` in the log | [Permissions](#permissions) |
| It answers | The init sequence succeeds | [Read the packets](#read-the-packets) |
| It shows the right colors | `hypercolor devices identify <device>` flashes it | [Read the packets](#read-the-packets), then the layout in Studio |

### No driver matched

`hypercolor devices unclaimed` lists USB hardware that no enabled driver
recognizes, with its vendor and product ID. Look for that ID in the driver
descriptors:

```bash
rg -i '0x1532' crates/hypercolor-hal/src/drivers
```

`hypercolor devices coverage` also shows devices another stack owns, such as
the OpenRGB bridge.

## Watch discovery

`hypercolor-debug` runs the discovery scanners without the rest of the daemon
and prints what each one finds. It probes the same USB and SMBus hardware as
the daemon, so stop the daemon first.

```bash
# USB and SMBus, a new sweep every 5 seconds, and on every plug or unplug
cargo run -p hypercolor-daemon --bin hypercolor-debug -- detect

# USB only, for 30 seconds
cargo run -p hypercolor-daemon --bin hypercolor-debug -- \
  detect --targets usb --duration-secs 30

# Add a network driver, with a shorter scan
cargo run -p hypercolor-daemon --bin hypercolor-debug -- \
  detect --targets usb,smbus,wled --timeout-ms 5000
```

A target is any driver ID that supports discovery. A wrong one stops the
command and prints the ones it accepts. `--no-hotplug` leaves only the timed
sweeps, and `--log-level` goes before `detect`.

```text
[14:32:05.456] scan trigger=initial new=2 reappeared=0 vanished=0 total=2 duration_ms=332
  scanner=USB Transport status=ok discovered=1 duration_ms=120
  scanner=SMBus Transport status=ok discovered=1 duration_ms=331
  + Example Keyboard [<device id>] driver=razer route=usb transport=usb
  + Example Motherboard [<device id>] driver=asus route=smbus transport=smbus
```

`+` is a new device, `~` one that came back, and `-` one that is gone.
`status=partial` means a scanner could not reach everything it wanted to. The
`gap:` lines under it say what it skipped and why.

## Permissions

On Linux, `Permission denied` means the udev rules are missing, are out of date,
or do not cover the device. It can also mean the daemon runs outside a local
login, such as over SSH, under an account that is not in the `users` group.
[Check your access](../content/hardware/usb-devices.md#check-your-access) shows
how to tell, and how to fix it.

From a checkout, `just udev-install` copies the current rules and applies them.
It asks for sudo. Then replug the device, because it keeps its old permissions
until it is connected again.

`udev/70-hypercolor.rules` grants lighting access per product, never per vendor.
`udev/70-hypercolor-input.rules` lets effects react to supported keyboards and
mice. `udev/70-hypercolor-input-all.rules` does that for every keyboard and
mouse. It is opt-in, nothing installs it, and you do not need it to debug
lighting.

Each driver descriptor needs a matching rule. This test names the rule to add
when one is missing:

```bash
just test-crate hypercolor-hal --test udev_rules_tests
```

## Read the packets

Bytes are logged at `trace`. Results and probes are logged at `debug`.

```bash
# One transport, plus the queue that feeds it
RUST_LOG=info,hypercolor_hal::transport=trace,hypercolor_core::device::usb_backend=trace just daemon

# One driver family's own decisions
RUST_LOG=info,hypercolor_hal::drivers::razer=trace just daemon

# SMBus
RUST_LOG=info,hypercolor_core::device::smbus_backend=trace,hypercolor_hal::drivers::asus=debug just daemon
```

Keep the leading `info`: `RUST_LOG` replaces the whole filter, so without it
you lose every warning from the rest of the daemon. A running device logs
several lines per frame, so write to a file and search it.

Each packet passes two layers, and seeing it in both tells you where it
stopped:

| Layer | Source | Look for |
| --- | --- | --- |
| Command queue | `crates/hypercolor-core/src/device/usb_backend/` | `usb command queued`, `usb command bytes`, `usb response bytes`, `usb response parsed` |
| Transport | `crates/hypercolor-hal/src/transport/` | One line per send and receive, worded by transport, such as `hidraw output report send` |

A packet appears as its length and its first bytes in hex:

```text
len=90 bytes=00 1F 00 00 00 03 0F 00 01 00 ... (+80 bytes)
```

Only the beginning is printed, 32 bytes on USB and 24 on SMBus. If the byte you
need comes later, check the encoder in a test instead, where you can print the
whole packet.

Three lines are worth searching for first:

- `protocol response parse failed` carries the bytes the driver rejected.
- `usb first frame diagnostics` shows how many LEDs the first frame lit and a
  sample of its colors. If it says none, the scene started black. Wait for
  `usb first non-black frame observed`. Both lines are logged before the write,
  so they show what Hypercolor meant to send, not what arrived. If a lit frame
  was logged and the device stays dark, look for
  `transient USB frame write failed` or `device output worker write failed`, then
  read the bytes that went out.
- `USB post-connect diagnostic probe failed` means a device that never answers
  color writes did not answer a direct question either.

### What the errors mean

`TransportError` in `crates/hypercolor-hal/src/transport.rs` is a failure to
exchange bytes. `ProtocolError` in `crates/hypercolor-hal/src/protocol.rs` is a
reply that made no sense.

| Error | Usual cause |
| --- | --- |
| `NotFound` | The interface or usage page in the descriptor does not exist on this unit |
| `PermissionDenied` | The udev rule does not cover the node this transport opens |
| `Timeout` | Wrong report ID or length, or a device that does not reply to this command |
| `UnsupportedTransfer` | The command asks for a transfer type its transport cannot do |
| `UnsupportedPlatform` | The transport has no backend on this operating system |
| `CrcMismatch` | A checksum over the wrong range, or a reply to an earlier command |
| `MalformedResponse` | A different firmware, or a status packet taken for a reply |
| `DeviceError` | The device understood the command and refused it |

If a device sends status packets of its own, return
`ResponseStatus::Unsolicited` from `parse_response`. The backend then reads the
next report instead of failing the command.

### Hooks a driver can use

The `Protocol` trait has two hooks that help when a device gives little
feedback:

- `connection_diagnostics` returns commands that run once after the init
  sequence. Use it to ask a write-only device something it has to answer.
- `response_timeout` sets how long to wait for a reply. A single command can
  override it through its `ResponsePlan`.

## Check the colors

If packets go out and the device answers but the colors are wrong, feed it
something you can predict. In the web UI, apply **Solid Color** to the zone the
device is in, set it to pure red, and read the packet bytes in the trace log.

- **The LEDs and the bytes are both wrong.** `FF 00 00` became `00 FF 00`: the
  encoder has the channel order wrong.
- **The bytes are right and the LEDs are not.** The device expects another
  order, or is still in a mode where it ignores direct colors.
- **Solid colors are right, but patterns move the wrong way or jump.** The LED
  order is wrong. Compare the driver's topology with the device, then the
  output's placement in Studio. The **Calibration** effect is made for this.

## Test without the hardware

### Encoders

A protocol turns colors into bytes and touches no hardware, so a plain test can
check it against a capture:

```bash
just test-crate hypercolor-hal
just test-crate hypercolor-hal --test razer_protocol_tests
```

`just test-one <pattern>` matches test function names, not file names. A pattern
that matches nothing still passes, so check that the output says something ran.

### The rest of the pipeline

`crates/hypercolor-core/src/device/mock.rs` has a mock device backend, a mock
discovery source, and a mock effect renderer. The backend records every call and
keeps the last frame for each device, and it can be told to fail connects or
writes. `crates/hypercolor-core/tests/mock_integration_tests.rs` shows all three
wired together. Copy from there.

### Network drivers

Every network driver runs the shared contract in
`crates/hypercolor-driver-conformance` against an emulator of its own. Start
there when connects, disconnects, or retries misbehave: it reproduces the race
without a device.
