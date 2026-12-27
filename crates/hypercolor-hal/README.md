# hypercolor-hal

*Hardware abstraction layer for USB, HID, SMBus, serial, and MIDI device drivers.*

This crate keeps wire-format encoding apart from I/O. A `Protocol` turns colors
into commands and interprets replies. A `Transport` moves bytes. A
`DeviceDescriptor` says which USB ID a protocol drives and how to open it, and
`ProtocolDatabase` holds every descriptor.

Sessions live elsewhere: `hypercolor-core` owns the USB and SMBus backends that
open transports, run commands, retry, and reconnect. `hypercolor-hal` must never
depend on it. Network devices have their own driver crates built on
`hypercolor-driver-api`.

## Workspace position

**Depends on:** `hypercolor-color`, `hypercolor-types`, and
`hypercolor-worker-retention`. On Windows it adds `hypercolor-windows-pawnio` for
SMBus; Linux uses the kernel's `/dev/i2c-*` nodes.

**Depended on by:** `hypercolor-core` and `hypercolor-driver-builtin`.

## Modules

| Module | What it holds |
|---|---|
| `protocol` | `Protocol`, `ProtocolCommand`, `CommandBuffer`, `FrameBatch`, `ResponsePlan`, `ResponseStatus`, `ProtocolError` |
| `registry` | `DeviceDescriptor`, `ProtocolBinding`, `TransportType`, `SerialQuirk`, and `UsbTransportBinding` for drivers that bring their own opener |
| `database` | `ProtocolDatabase`: lookup by VID and PID, narrowed by product string, `bcdDevice`, and enabled drivers |
| `transport` | `Transport`, `TransportError`, the platform-free `TransportIntent`, and one submodule per transport |
| `display` | LCD framing shared by drivers: chunked and prefixed frames, packed 16-bit conversion, resend timing |
| `drivers` | One submodule per device family |
| `smbus_registry` | SMBus probing and protocol construction |
| `attachment_profile`, `protocol_config` | Slots and runtime settings for fans, strips, and cables attached to a controller |

## Driver families

Families are named for the silicon or OEM that defines the protocol, so a
rebranded product can appear under another name.

| Family | Covers |
|---|---|
| `asus` | Aura over USB (motherboards, addressable headers, terminals) and over SMBus (DRAM, motherboard, GPU) |
| `corsair` | Lighting Node, iCUE LINK, LCD panels, and Bragi and NXP/CUE peripherals |
| `dygma` | Defy keyboards over serial; off by default because stock firmware has no live lighting path |
| `ite` | Gigabyte RGB Fusion 2 motherboards with an IT5702 or IT8297 controller |
| `lianli` | ENE hubs, the TL hub, early hubs, the wireless controller, and wired and wireless LCDs |
| `nollie` | Nollie multi-channel controllers over HID and serial |
| `nzxt` | RGB and fan controllers, motherboards, and Kraken coolers |
| `prismrgb` | Prism S and Prism Mini controllers |
| `push2` | Ableton Push 2: pads and buttons over MIDI, and the display over USB bulk |
| `qmk` | Keyboards running QMK with the RGB HID protocol |
| `razer` | Keyboards, mice, mousepads, laptops, headsets, microphones, and ARGB controllers |
| `thermalright` | HID cooler LCDs |
| `wooting` | Analog keyboards and the UwU keypad |

Registered does not mean tested on hardware. `DeviceDescriptor::stability` and
the `verification` field in `data/drivers/vendors/` say which devices someone has
run.

## Features

None. Platform differences are target-specific dependencies.

## Adding a driver

Start with
[Adding a HAL driver](../../docs/content/contributing/adding-a-driver.md). Run
the tests with `just test-crate hypercolor-hal` and the encoding benchmarks with
`just bench-hal`.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor): open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under Apache-2.0.
