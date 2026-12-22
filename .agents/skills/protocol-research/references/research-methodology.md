# Capturing and Reading a Protocol

## Contents

USB and HID:

- [Read the descriptors first](#read-the-descriptors-first)
- [What to capture](#what-to-capture)
- [Capturing on Windows](#capturing-on-windows)
- [Capturing on Linux](#capturing-on-linux)

Network lights:

- [Look before you capture](#look-before-you-capture)
- [Getting the traffic to pass your machine](#getting-the-traffic-to-pass-your-machine)
- [What to capture from a network light](#what-to-capture-from-a-network-light)
- [Encrypted traffic](#encrypted-traffic)
- [Clean it before you commit it](#clean-it-before-you-commit-it)

Both:

- [Reading the capture](#reading-the-capture)
- [Translating another project's code](#translating-another-projects-code)

## Read the descriptors first

```bash
lsusb -v -d <vid>:<pid>
xxd /sys/class/hidraw/hidrawN/device/report_descriptor
```

`/sys/class/hidraw/hidrawN/device/uevent` names the VID, PID, and product, so you
can find the right `N`. Reading sysfs needs no root and does not touch the
device.

If the device has no hidraw node, `sudo usbhid-dump -d <vid>:<pid> -e descriptor`
reads the same bytes over USB. It detaches the kernel driver from every HID
interface it dumps and puts it back afterwards. Use it only on a device that has
no input function, never on the keyboard or mouse somebody is using.

From these you get the interface numbers and classes, endpoint types and
packet sizes, `bcdDevice`, `iProduct`, `iSerial`, usage pages, report lengths,
and whether reports are numbered (a `0x85` item). On a multi-function device they
also tell you which interface is the keyboard. Paste the relevant part into the
spec. For a device you do not own, search for a posted `lsusb` dump or the Linux
Hardware Database.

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
This gives a transcript of both directions (TShark 4.4 or newer):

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

## Look before you capture

Read the vendor's LAN documentation and the library behind the Home Assistant
integration first. You may only need a capture to settle what they disagree on.

With the owner's permission, these tell you how a light announces itself:

```bash
avahi-browse -art                    # mDNS services, with ports and TXT records
nmap -p- <light-ip>                  # open TCP ports; UDP ones rarely answer a scan
```

## Getting the traffic to pass your machine

On a switched network or Wi-Fi, traffic between a phone and a light never reaches
a third computer. Running Wireshark there shows the broadcasts and nothing else.
Use one of these:

- **The vendor's desktop app**, on the machine you capture on. This is the easiest.
- **A Wi-Fi hotspot** on the capturing machine, with the phone and the light both
  joined to it.
- **The router**, if it runs `tcpdump`. Two devices on the same access point can
  still bypass it.
- **A port mirror** on a managed switch, for a wired bridge.
- **A capture app on an Android phone** that works as a local VPN, such as
  PCAPdroid. It sees what the phone's apps send. Multicast may be missing.

```bash
sudo tshark -i <interface> -f "host <light-ip> or broadcast or multicast" -w light.pcapng
tshark -r light.pcapng -Y "udp && ip.addr == <light-ip>" -T fields \
  -e frame.time_relative -e ip.src -e ip.dst -e udp.dstport -e udp.payload
tshark -r light.pcapng -q -z follow,tcp,ascii,0
```

Keep `broadcast or multicast` in the capture filter. The app's search goes to a
broadcast or multicast address, so a filter on the light alone misses it.

## What to capture from a network light

One change per capture, starting before the app opens:

1. App start with the light already paired: the search, the reply, and every query
   that follows
2. Pairing from scratch, including one attempt that fails
3. Solid red, green, and blue, then a dim gray, then brightness at 1, 50, and 100
   percent
4. The app's fastest mode: music sync, screen sync, or a dragged color wheel. It
   often uses another port or message than a single color does
5. A static color left alone for several minutes, for keepalives and expiry
6. A second client taking over while the first is streaming
7. The light losing power and coming back
8. App exit

Do not start a firmware update to see what it looks like.

A capture shows what the app chose to send, not what the light can take. Take rate
limits from the vendor's documentation, or write them down as open questions.

## Encrypted traffic

Most of these protocols are plain UDP, TCP, or HTTP on the local network. When
one is not:

- For local HTTPS, look for the vendor's API documentation before you try to
  intercept it. Hue's local HTTPS API is documented.
- DTLS with a pre-shared key, as in Hue's Entertainment API, can be decrypted when
  you hold the key from your own pairing: `tshark -o dtls.psk:<hex key>`.
- Traffic to the vendor's cloud is not the local protocol. Record which features
  need the cloud and leave it there.

## Clean it before you commit it

A capture from someone's home can hold tokens, pairing keys, MAC addresses,
account and home IDs, network names, and a location. Commit a decoded transcript,
never the `.pcapng`. Replace each of those with an invented value of the same
length, and use addresses from `192.0.2.0/24`. If a value is covered by a checksum
or signature, recompute it with an invented key and say so, because that packet
becomes a test vector.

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
   is volunteered. A HAL driver has to answer it with
   `ResponseStatus::Unsolicited`; a network driver has to skip it while it waits
   for its own reply.
7. **Unknown bytes.** Record the value and "unknown", and send what the vendor
   sends.

## Translating another project's code

For a HAL driver:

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

For a network driver:

| In the source | In a driver crate |
| --- | --- |
| A broadcast in a loop, with replies kept by IP | `DiscoveryCapability::discover`, keyed by the ID in the reply, with `DiscoveryRequest::timeout` as the whole budget |
| A sleep between frames, or an FPS constant | `OutputPolicy`. The host paces frames |
| A token bucket or a "too many requests" retry | `SkipReason::Deferred` until the budget refills, so the newest frame goes out then |
| A heartbeat or token refresh thread | A task started with `Session::spawn` |
| A token in a settings file | `host.credentials()`, filled by pairing |
| A token pasted into the URL | The whole URL becomes a secret. See `network-driver-development/references/config-controls-credentials.md` |
| `verify=False` | `accept_invalid_certs()`, only if the device can only be self-signed |
| `recv(65535)` or a read with no timeout | A byte cap and a deadline for each reply |
| A fade or transition time in each command | Record the range. A live frame wants none, or about one frame |
| Reconnecting and logging in again on any error | Find out who else holds the login first. The other app may have taken it |

Other projects often fail silently where a Hypercolor driver must not. Note every
ignored return value: it may hide an answer the device gives.
