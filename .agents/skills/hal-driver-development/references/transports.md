# Transports

How each transport in `crates/hypercolor-hal/src/transport/` behaves where the
difference changes what a driver has to do.

## Choosing one

Set `DeviceDescriptor::transport` in this order of preference.

| Device | Transport | Used by |
| --- | --- | --- |
| Any HID device, and always one that carries input | Intent, `HidAccessMode::HostManaged` | ASUS, Nollie, NZXT, Thermalright |
| HID device needing a usage-page match without an interface, feature and output reports in one session, or replies longer than 91 bytes (set `max_report_len`) | `UsbHidApi` | Razer, Corsair peripherals, QMK, Wooting, Lian Li TL hub |
| Lighting controller or LCD with no input function | Intent, `HidAccessMode::Direct` | Corsair Lighting Node, LINK and LCD, PrismRGB, Lian Li TL LCD |
| Same, already known to need interrupt endpoints and `SET_REPORT` together | `UsbHid` | Lian Li ENE hubs |
| Vendor bulk endpoints | `UsbBulk` | Lian Li wireless LCD receivers and Universal Screen |
| Vendor control requests | `UsbVendor` | Early Lian Li hubs |
| Two USB functions, MIDI, or a custom opener | `DriverUsb` | Push 2, Lian Li wireless controller |
| CDC serial with a USB identity | `UsbSerial` | Dygma, Nollie serial |
| DRAM, motherboard, GPU over I2C | `I2cSmBus` | ASUS Aura |

`UsbControl` still exists and no descriptor uses it. Razer moved off it because
claiming the interface detached `usbhid` and killed the pointer.

HAL serial needs a VID and PID. A board behind a generic UART bridge has no
identity to match, so it belongs in a standalone driver crate.

## Hidraw and hidapi are not interchangeable

An intent with `HostManaged` runs through `hidraw.rs` on Linux and `hidapi.rs`
on Windows and macOS. The same protocol meets two different contracts:

| | hidraw (Linux) | hidapi |
| --- | --- | --- |
| Transfer types | `Primary` only; anything else is `UnsupportedTransfer`, which ends the session | `Primary`, `Bulk` (same as primary), `HidReport` (feature report) |
| Read size | Fixed at 91 bytes. `max_report_len` is ignored and longer replies are truncated | `max_report_len` |
| Input report read past its timeout | `TransportError::Timeout` | `Ok` with an empty buffer |
| Feature report read | Ignores the timeout you set and returns when the OS call does | Same |
| Several matching units | Opens the first match, so pin `interface` and rely on the serial or USB path | Refuses when distinct paths match and none can be told apart |
| Written length | Exact | Windows reports 0 or a padded length for a good write |

Test the empty-reply path in the protocol even if you develop on Linux. For a
device that needs time to prepare a feature reply, set `response_delay`: the
read happens once, and a longer `response_timeout` does not make it wait.

Windows splits one interface into a HID path per top-level collection, so an
interface number alone can match several. Pin `usage_page` and `usage` when
descriptors list them. Linux hidraw can filter on them too, and udev cannot, so
the interface still needs pinning for the permission rule.

## Who owns the report ID byte

Writing:

| Transport | What the protocol supplies |
| --- | --- |
| hidraw and hidapi, `OutputReport` or `FeatureReport` | Payload only. The transport prepends `report_id` from the descriptor |
| hidraw and hidapi, `*WithReportId` | The whole report, ID first |
| `UsbHid`, `Primary` | The whole report. A leading `0x00` is dropped when the packet is one byte longer than the endpoint. Packets up to 65 bytes are padded to the endpoint size |
| `UsbHid`, `HidReport` | The whole report. Byte 0 becomes the report ID in `SET_REPORT` |
| `UsbControl`, and `UsbBulk` with `HidReport` | Payload only. The descriptor's `report_id` goes in `wValue` |

Find out whether the device numbers its reports: look for a Report ID item
(`0x85`) in the report descriptor. Linux hidraw sends byte 0 as given, so a
`*WithReportId` packet can work there on a device with unnumbered reports.
Windows and macOS treat byte 0 as the report ID and need a leading `0x00`.
Spec 39 section 9 lists this as open for NZXT.

Reading:

- Input reports on hidraw and hidapi arrive as the OS delivers them: numbered
  reports keep their ID in byte 0, unnumbered reports have none.
- Feature reports lose the ID only in the plain modes, and only when the reply
  fills the buffer.
- `UsbHid` prepends `0x00` to a 64-byte packet, so an unnumbered report is
  65 bytes there and 64 bytes on hidapi.

Write the parser to accept both forms. `strip_report_id` in `asus/protocol.rs`
and `strip_optional_report_id` in `lianli/ene.rs` are the pattern. Test both.

## USB endpoint transports

`UsbHid`, `UsbBulk`, and `UsbVendor` share the native lane in `usb.rs`:

- One request is in flight at a time, and a command holds the lane until its
  whole reply is read.
- Buffers are recycled between frames. A cancelled transfer is drained before
  the next submission.
- An exchange interrupted after its write retires the session as `Closed`,
  because the late reply would answer the next command.
- A short write is an error.

A bulk reply spanning several packets needs `with_response_capacity`. Reads
accumulate until a short packet, the capacity, or a 20 ms gap.

## Serial

`serial.rs` never calls `flush`. On Linux that is `tcdrain`, which has no timeout
and parks the async worker until the port drains. Writes have a 1 second
deadline instead.

Closing can block too: the kernel waits up to 30 seconds for a device that
stopped reading. The descriptor closes on its own thread, a reconnect waits up
to 2 seconds for it, and then reports `NotReady`.

Several ports with the same VID and PID and no serial number are refused rather
than guessed.

## SMBus

SMBus devices are not in the USB descriptor path. `smbus_registry.rs` holds the
probe and the protocol builder, and the backend is
`crates/hypercolor-core/src/device/smbus_backend.rs`. Linux and Windows are
supported, macOS is not.

- A protocol encodes a batch of `SmBusOperation` values into one command.
  `SmBusOperation::Delay` sleeps inside the batch; use it for a device's own
  busy time. ENE controllers need the pause between bus steps, not after the
  frame.
- A write-only batch to one address claims that address and shares the bus with
  other sticks. Any read, probe, remap, or close claims the whole bus.
- Probe only the adapters and addresses the device family uses. The ASUS probe
  skips adapters that cannot hold its controllers and reads the ENE firmware
  name before it accepts a responder (`asus/smbus_probe.rs`).
- Windows goes through the PawnIO broker. The operation set in
  `hypercolor-windows-pawnio` is what is available there.

### Registering an SMBus family

ASUS Aura is the only family today, and parts of the wiring name it directly.
A second one touches:

1. **Probe.** Write `probe_<family>_smbus_devices_in_root` and `_system`, shaped
   like the ASUS pair in `asus/smbus_probe.rs`. The Windows version of the first
   returns nothing, because its buses are not device nodes.
2. **`src/smbus_registry.rs`.** `probe_smbus_devices_in_root` and
   `probe_smbus_devices_system` each forward to ASUS alone. Call your probe from
   both and merge the results, or the device is never found. `SmBusProbe` and
   `SmBusProbeError` are defined in the ASUS module, so move them somewhere
   shared first.
3. **Protocol ID.** Add a constant beside `ASUS_AURA_SMBUS_PROTOCOL_ID` and an
   arm in `build_smbus_protocol`. Set the same ID on the probe's
   `DeviceInfo::origin` with `with_protocol_id`.
4. **Probe metadata.** The backend adopts a device only when the metadata has
   `bus_path` and a hexadecimal `smbus_address`.
5. **`src/database.rs`.** Push a `DriverProtocolDescriptor` in
   `PROTOCOL_DESCRIPTORS` with the SMBus transport, `SMBUS_OUTPUT_BACKEND_ID` as
   its route, and the experimental label. Then add the SMBus transport to the
   module in `derive_module_descriptors`. That function builds modules from USB
   descriptors and patches `asus` afterwards, so a family with no USB device has
   to insert its own module there.

The scanner, backend, and udev rule are shared and need no change. Test the probe
against a temporary root as `tests/asus_smbus_probe_tests.rs` does, the registry
in `tests/smbus_registry_tests.rs`, and adoption in
`crates/hypercolor-core/tests/smbus_backend_tests.rs`. Never point a test at the
real `/dev`.

## DriverUsb, companions, and MIDI

`UsbTransportBinding` lets a family supply its own opener plus lifecycle hints:
a longer `connect_timeout`, background connect, no retry on timeout, and whether
the device publishes input.

- `companion.rs` presents two USB functions as one transport.
  `TransferType::Companion` reaches the sibling. The Lian Li wireless controller
  uses it for its receive half.
- Push 2 (`push2/transport.rs`) carries MIDI on `Primary` and the display on
  `Bulk`, with separate lanes, so display frames do not delay pads.
- MIDI needs pacing. Raw Linux MIDI takes bytes far faster than the firmware
  reads them, and a palette flood wedged it until a power cycle. A message must
  be written whole or not at all.
- Pads, encoders, and buttons leave through `TransportInputSink` (`input.rs`).

## Adding a transport

Try `DriverUsb` first. A new `TransportType` variant means a file in
`src/transport/`, a match arm in the backend's opener, a case in the scanner, the
udev model in `tests/support/udev_model.rs`, and a `transport` value in
`data/drivers/README.md`.
