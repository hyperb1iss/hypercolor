# Capturing and Reading a Protocol

## Contents

- [Read the descriptors first](#read-the-descriptors-first)
- [What to capture](#what-to-capture)
- [Capturing on Windows](#capturing-on-windows)
- [Capturing on Linux](#capturing-on-linux)
- [Reading the capture](#reading-the-capture)
- [Translating another project's code](#translating-another-projects-code)

## Read the descriptors first

```bash
lsusb -v -d <vid>:<pid>
sudo usbhid-dump -d <vid>:<pid> -e descriptor
```

`/sys/class/hidraw/hidrawN/device/report_descriptor` has the same report
descriptor without root.

From these you get the interface numbers and classes, endpoint types and
packet sizes, `bcdDevice`, `iProduct`, `iSerial`, usage pages, report lengths,
and whether reports are numbered (a `0x85` item). On a multi-function device they also tell you which interface is the
keyboard. Paste the relevant part into the spec. For a device you do not own,
search for a posted `lsusb` dump or the Linux Hardware Database.

`iSerial` that reads like a constant or a model name is probably the same on
every unit. Flag it.

## What to capture

One change per capture, starting before the vendor software opens:

1. Software start with the device plugged in: handshake, firmware query, mode
   switch, topology
2. Solid red, then solid green, then solid blue
3. One LED lit at each end of the device, to get order and addressing
4. A dim gray, to see whether the software sends linear or sRGB values
5. Brightness slider at 0, 50, and 100 percent
6. An animation, for frame cadence and how dropped frames look
7. A static color left alone for a minute, for keepalives
8. Software exit: how control returns to the device

Stop other RGB software first. Two programs writing to one device make a
capture you cannot read.

## Capturing on Windows

Wireshark with USBPcap. If `dumpcap -D` lists no USB interface, `tshark -D` may
still show `\\.\USBPcap1`. The extcap needs that literal path:

```powershell
& "C:\Program Files\Wireshark\extcap\USBPcapCMD.exe" `
  --extcap-config --extcap-interface "\\.\USBPcap1"
```

For CDC serial devices, the `usbcom` dissector fields beat raw `usb.capdata`.
This gives a transcript of both directions:

```powershell
tshark -r capture.pcapng `
  -Y "usb.device_address == <addr> && (usbcom.data.out_payload || usbcom.data.in_payload)" `
  -T fields `
  -e frame.number -e frame.time_relative -e usb.src -e usb.dst `
  -e usb.endpoint_address -e usbcom.data.out_payload -e usbcom.data.in_payload
```

Capturing every device on an RGB machine can reach hundreds of megabytes in a
minute. Filter by device address. Commit a decoded transcript and the SHA-256 of
the capture, not the `.pcapng`. Check it for serial numbers first.

Vendor apps drawn with OpenGL have little UI Automation support, and a UAC prompt
can close transient windows. Start the capture, then let a person click slowly
with two or three seconds between actions.

## Capturing on Linux

```bash
sudo modprobe usbmon
lsusb                       # note the bus and device number
sudo wireshark              # interface usbmon<bus>, filter usb.device_address == <dev>
```

Useful for comparing what Hypercolor sends against a vendor capture, or for
vendor software in a VM with the device passed through. Hypercolor's own packets
are also visible with `RUST_LOG=info,hypercolor_hal=trace just daemon`, which prints
the first 32 bytes.

## Reading the capture

1. **Color bytes.** Diff red against green. Bytes that go `FF 00` and `00 FF` are
   color; their positions give the order.
2. **Checksum.** Bytes that change and are not color. Try XOR and sum over ranges
   before CRC variants. Verify on at least three different packets.
3. **Chunking.** Look for a counter, a start index, a count, and a final flag.
   Note whether a short last packet still declares full length: Corsair LCD does.
4. **Commit.** A short identical packet after every frame.
5. **Delays.** Take the smallest gap the vendor ever uses at each step. Averages
   mix in host scheduling.
6. **Replies.** Match each IN report to the OUT that caused it. What is left over
   is volunteered, and the driver has to answer it with
   `ResponseStatus::Unsolicited`.
7. **Unknown bytes.** Record the value and "unknown", and send what the vendor
   sends.

## Translating another project's code

| In the source | In HAL |
| --- | --- |
| `hid_write(buf, len + 1)` | The extra byte is the report ID. Either `report_mode` ends in `WithReportId` and the packet carries it, or the transport adds it |
| `hid_send_feature_report` | A feature `report_mode` on `UsbHidApi`, sent as `TransferType::Primary`; or `TransferType::HidReport` when the session mostly uses output reports |
| `hid_get_feature_report` after a write | `expects_response: true` on the write |
| `libusb_control_transfer` | Class request `0x09`/`0x01` is a HID report, so prefer a HID transport. A vendor request is `UsbVendor` |
| `libusb_claim_interface` or `detach_kernel_driver` | Check that the interface carries no input before you copy the approach |
| `usleep(1000)` | Microseconds: `Duration::from_millis(1)`, as `post_delay` or `response_delay` |
| A gamma table, or brightness multiplied into colors | Leave it out. Bytes arrive dimmed. If the firmware applies gamma itself, declare `DeviceColorSpace::Srgb` |
| `RGBGetRValue(color)` and friends | Channel names tell you nothing about the wire. Follow the byte positions |
| A sleep loop that resends the last frame | `keepalive` or `pump_frame_into` |

How each transport treats the report ID byte is in
`hal-driver-development/references/transports.md`.

Other projects often fail silently where HAL must not. Note every ignored return
value: it may hide an answer the device gives.
