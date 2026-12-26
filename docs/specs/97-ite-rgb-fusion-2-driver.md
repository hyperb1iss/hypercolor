# 97 -- ITE RGB Fusion 2 Motherboard Driver

> Native HID driver for the IT8297 and IT5702 lighting controllers on Gigabyte motherboards: onboard zones, two addressable headers, how the controller identifies itself, and the commands the driver never sends.

**Status:** Implemented. One IT5702 tried through this driver (section 10); the IT8297 is untested
**Crate:** `hypercolor-hal`
**Module path:** `hypercolor_hal::drivers::ite`
**Author:** KawLLx
**Date:** 2026-12-26

---

## Table of Contents

1. [Overview](#1-overview)
2. [Device Registry](#2-device-registry)
3. [Wire Format](#3-wire-format)
4. [Session](#4-session)
5. [Frames](#5-frames)
6. [Topology](#6-topology)
7. [HAL Integration](#7-hal-integration)
8. [Open Questions](#8-open-questions)
9. [Testing Strategy](#9-testing-strategy)
10. [Field Test Plan](#10-field-test-plan)
11. [References](#references)

---

## 1. Overview

Gigabyte puts an ITE microcontroller on its boards and calls the lighting RGB Fusion 2. The controller is a USB HID device. It drives the 12 V RGB headers and onboard lights as single-colour zones, and two 5 V headers as strips with a colour per LED.

The facts here come from two open-source implementations, OpenRGB and liquidctl, and from the descriptors of one IT5702 (section 2.2). Both projects are GPL, so they were read for the protocol facts only. This document restates those in its own words and tables, and the driver contains none of their code. A source line at each table of protocol facts names the file it comes from; the commits are under [References](#references).

### Core conclusions

- Every command is a 64-byte **feature report** with report ID `0xCC`. There are no input or output reports.
- One query, `0x60`, returns the controller's identity. It is the only reply in the protocol, and the driver sends nothing else to a controller that does not answer it as expected.
- Onboard zones take an effect report each and change together on an apply command. Addressable pixels are shown as they are written, 19 LEDs per report.
- Each addressable header has its own stored channel order. The driver reads it and never writes it.
- Three commands write to storage that outlives a power cycle. The driver has no code for them (section 3.6).

---

## 2. Device Registry

### 2.1 Identification

Source: OpenRGB `GigabyteRGBFusion2USBControllerDetect.cpp`; liquidctl lists the first two as well.

| Controller | VID | PID | Status |
|---|---|---|---|
| IT5702 | `0x048D` | `0x5702` | Registered |
| IT8297 | `0x048D` | `0x8297` | Registered |
| IT5711 | `0x048D` | `0x5711` | Not registered: four headers, other pixel registers |
| IT8950 | `0x048D` | `0x8950` | Not registered: OpenRGB drives it like the IT5702, but nobody has tried it here |

`0x048D` is ITE's own vendor ID. Laptop keyboards and other embedded controllers use it too, so everything here matches on the product as well.

### 2.2 HID collections

Source: read by the author from an IT5702 with `bcdDevice` 0.01 on a B760 GAMING X DDR4 (Windows 11, descriptors only):

| Usage page | Usage | Feature report | Use |
|---|---|---|---|
| `0xFF89` | `0x00CC` | 64 bytes | Lighting |
| `0xFF89` | `0x0010` | 17 bytes | Unknown, never opened |

Neither collection has input or output reports. The product string is `ITE Device` and the serial number is empty. Its identity reply names it `IT5701-GIGABYTE V3.5.7.0`, with firmware bytes `03 05 07 00`, no LampArray support, and GRB stored for both headers.

Both controllers have one USB interface, number 0, with one interrupt IN endpoint. Source: `lsusb` output from an [IT5702](https://github.com/liquidctl/liquidctl/issues/127#issuecomment-641621214) with `bcdDevice` 0.01 and an [IT8297](https://github.com/liquidctl/liquidctl/issues/151#issuecomment-665171651) with `bcdDevice` 0.03, posted by liquidctl users. The IT8297 calls its interface a boot keyboard (subclass 1, protocol 1), but the report descriptor in the same post holds the two collections above and no input report.

---

## 3. Wire Format

All reports are 64 bytes, zero-padded, and start with the report ID `0xCC`. Offsets below count it. Multi-byte integers are little-endian.

### 3.1 Commands

Source: OpenRGB `GigabyteRGBFusion2USBController.cpp` and `.h`. liquidctl uses `CC 60`, `CC 20` to `CC 27` and `CC 28` the same way.

| Bytes | Effect |
|---|---|
| `CC 60` | Prepare the identity reply for the next feature read |
| `CC 20` to `CC 27` | Stage the effect of onboard zone 0 to 7. All zeros clears it |
| `CC 28 <mask>` | Show the staged effects of the zones in the mask |
| `CC 31 00` | Sound-reactive mode off |
| `CC 32 <mask>` | Stop the built-in effect of the headers in the mask: bit 0 is `D_LED1`, bit 1 is `D_LED2`. A clear bit gives the header back |
| `CC 34 <lengths>` | LEDs each header clocks out, `D_LED1` in the low nibble and `D_LED2` in the high one: 0 is 32, 1 is 64, 2 is 256 |
| `CC 48 00` | HID LampArray off |
| `CC 58`, `CC 59` | Pixels of `D_LED1` and `D_LED2` |

### 3.2 Identity reply

Source: OpenRGB, `IT8297Report` in `GigabyteRGBFusion2USBController.h`. The report ID of 0 comes from liquidctl's `initialize`.

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | Report ID. IT8297 firmware may leave it at 0 |
| 1 | 1 | Product, `0x01` |
| 2 | 1 | Device number: 0 for the main controller, 1 for a second one |
| 4 | 4 | Firmware version |
| 11 | 1 | Support flags. Bit 1: the firmware speaks HID LampArray |
| 12 | 28 | Product name, NUL-terminated |
| 44 | 4 | Channel order of `D_LED1` |
| 48 | 4 | Channel order of `D_LED2` |

### 3.3 Channel order

Source: OpenRGB, `RGBA` in `GigabyteRGBFusion2USBController.h` and the calibration table in the `.cpp`. The validity check and the fallback are the driver's own.

Four bytes: the position of blue, of green and of red inside a pixel, then a zero. GRB is `02 00 01 00`. A header without a setting holds four zeros. The driver uses an order only if it names three different positions from 0 to 2. Otherwise it falls back to GRB, the order of WS2812 LEDs.

A header's segment reports its order as its color format. `DeviceColorFormat` names RGB, GRB and RBG; a header with another order reports RGB, and so do the onboard zones, which take BGR. The driver does the permutation itself, so this is a label only.

### 3.4 Onboard zone effect

Source: OpenRGB, `PktEffect` in `GigabyteRGBFusion2USBController.h`. liquidctl puts the effect, brightness and colour at the same offsets.

| Offset | Size | Field |
|---|---|---|
| 1 | 1 | `0x20` plus the zone |
| 2 | 4 | Zone mask, `1 << zone` |
| 11 | 1 | Effect. 1 holds one colour |
| 12 | 1 | Maximum brightness, 255 |
| 13 | 1 | Minimum brightness, 0 |
| 14 | 3 | Colour: blue, green, red |

The rest stays zero, fade times included.

### 3.5 Header pixels

Source: OpenRGB, `PktRGB` in `GigabyteRGBFusion2USBController.h`.

| Offset | Size | Field |
|---|---|---|
| 1 | 1 | `0x58` or `0x59` |
| 2 | 2 | Offset of the first colour byte |
| 4 | 1 | Colour bytes in this report, at most 57 |
| 5 | 57 | Colours in the header's channel order |

### 3.6 Commands the driver never sends

Source: OpenRGB `GigabyteRGBFusion2USBController.cpp`.

| Command | Why |
|---|---|
| `0x33` | Overwrites the stored channel order |
| `0x47` | Changes the lighting the board starts with |
| `0x5E` | Saves the current state to flash |

A test checks every command of an init, a full frame and a shutdown against a list of allowed ones.

---

## 4. Session

**Init**, in order:

1. `CC 60`, then read the identity. A missing reply fails the connection. A reply with another product byte is refused as unsupported. Nothing below is sent in either case.
2. Clear all eight zone registers and apply them with mask `0xFF`.
3. Sound-reactive mode off.
4. Header lengths `0x22`. The length below it stops at 64 LEDs, short of the 120 the driver offers.
5. Host control of both headers, then wait 50 ms.

**First frame.** If the firmware speaks LampArray, its LampArray mode is turned off first, so Windows Dynamic Lighting does not write over the frame. This depends on the identity reply, so it cannot be part of the fixed init list.

**Shutdown.** Both headers go back to their built-in effects. Init cleared those, so the lights stay off until the driver runs again or the PC restarts from a full shutdown, when the board loads its own setting (section 10). A controller that never identified itself is left alone.

---

## 5. Frames

A full frame on the main controller is 22 reports: host control, seven for each header, six zones and one apply. Firmware that speaks LampArray gets one more, which turns that mode off. The driver remembers the colours the controller last accepted and writes only the reports that differ. The apply mask holds only the zones staged in that frame.

The host does not send a frame that repeats the last one, so a still picture causes no traffic. The remembered colours are dropped, and the next frame is written in full, when:

- a write failed,
- a frame was replaced before its write was reported, or
- 60 frames have passed, about two seconds of a moving picture. A controller that lost its state without failing a write gets it back then.

A full frame repeats the LampArray and host-control commands for the same reason.

The frame interval is 33 ms. On the board in section 2.2 one report takes 1.1 ms, and a frame that changes every LED takes 23 ms (median of 57 frames, 24 ms at the 95th percentile).

---

## 6. Topology

Source: OpenRGB, `PktEffect::Init` in `GigabyteRGBFusion2USBController.h`, for the zone registers. The segments are the driver's own.

| Segment | LEDs | Zone register |
|---|---|---|
| `D_LED1` | 120 | |
| `D_LED2` | 120 | |
| `LED 1` to `LED 5` | 1 each | 0 to 4 |
| `LED 8` | 1 | 7 |

Registers 5 and 6 hold the built-in effects of the two addressable headers, so they are not offered as zones. A second controller (device number 1) has no addressable headers and offers all eight registers.

Which zones are wired differs per board. On a B760 GAMING X DDR4, OpenRGB maps the two 12 V headers to zones 1 and 4. The controller cannot say, and the HAL does not know the board, so all of them are offered. An unwired zone does nothing.

The controller cannot count the LEDs on a header either. 120 per header matches the ASUS driver's default. The user says which strips, fans, coolers or rings are really there, and `attachment_profile.rs` offers those parts on `D_LED1` and `D_LED2` only.

---

## 7. HAL Integration

| File | Contents |
|---|---|
| `drivers/ite/packet.rs` | Report structs with size and offset assertions, channel order, identity parser |
| `drivers/ite/protocol.rs` | `RgbFusion2Protocol`: init, frames, shutdown, segments |
| `drivers/ite/devices.rs` | Two descriptors, protocol ID `ite/rgb-fusion2`, stability `Experimental` |

The transport is `UsbHidApi` with the report ID in the payload. The collection is chosen by usage page and usage. No interface number is set, because the USB function has a single interface.

The udev rules grant `hidraw` access to interface 0 of the two products. The OpenRGB bridge withholds its `Gigabyte RGB Fusion 2 USB` detector while this driver owns a device. That detector also covers the controllers this driver leaves alone, so a board with only an IT5711 stays with OpenRGB.

---

## 8. Open Questions

1. **Hardware coverage.** Only `D_LED1` has had LEDs on it. `D_LED2` and the onboard zones took their reports without an error, but nothing was connected to show the result.
2. **Zone brightness.** OpenRGB writes a maximum of 255. liquidctl stays at 100 or below. The driver uses 255 for a steady colour, and the field test compares it with 100.
3. **GRB fallback.** Not confirmed on a board whose stored order is empty.
4. **IT8297.** Registered from the references alone. Both treat it like the IT5702 for everything used here.
5. **Second controller.** Header commands are part of the fixed init list, so a controller without headers gets them too. OpenRGB does the same: it sends `0x32` to every controller it opens, and `0x34` whenever the lengths change, without looking at the device number. Nobody has confirmed the result on such a board here.

---

## 9. Testing Strategy

`crates/hypercolor-hal/tests/ite_protocol_tests.rs` opens no device. It checks:

- both descriptors and the collection they select, and that `0x5711` stays unregistered,
- the init list byte by byte, and that only the first command waits for a reply,
- refusal of unknown, empty and short replies,
- the identity reply of a real IT5702, identity fields and channel orders, unset and invalid ones included,
- header offsets, the short last report, per-header channel order, and a zone report byte by byte,
- partial frames, failed and unreported writes, and the periodic full frame,
- LampArray firmware, a second controller, and shutdown,
- that every report is 64 bytes and only allowed commands are used.

`udev_rules_tests.rs` covers the new rules, and `benches/protocol_encoding.rs` has a full-frame case.

---

## 10. Field Test Plan

Close RGB Fusion, SignalRGB and OpenRGB first.

1. Read only: send the identity query and note the name, firmware and channel orders.
2. Set one zone at a time to red, green and blue. Note which connector lights up and whether the colours are right.
3. Light LED 1, 19, 20 and the last one of each header, to check offsets across reports.
4. Compare a zone at maximum brightness 255 and 100.
5. Run a moving effect for ten minutes. Watch for flicker, wrong colours and write errors.
6. Stop Hypercolor, then start it again without a reboot.
7. Show a still colour, put the PC to sleep and wake it. The colour must come back on both headers and the onboard zones.
8. Shut down and cut the power. The board's own lighting must come back as it was before the test.

### Results through the daemon

One B760 GAMING X DDR4 (`IT5701-GIGABYTE V3.5.7.0`) on Windows 11, with two fans on `D_LED1` that share one signal:

- **Fans.** Two 16-LED fans were attached to `D_LED1` and placed in the layout through the API. Solid red and a rainbow were correct on both.
- **Sleep (step 7).** Solid red came back on `D_LED1` after waking, once the Windows session monitor reported the sleep (#760). The board shows its own rainbow until Windows is awake.
- **Shutdown (step 8).** With the daemon still running, the fans kept their last colours while the PC was off. The board's own lighting returned at the next start. The power was not cut at the wall.

---

## References

- OpenRGB, `gitlab.com/CalcProgrammer1/OpenRGB`, `Controllers/GigabyteRGBFusion2USBController/` at commit `a4244aba79073d6f41990194dec41807824fab24` (GPL-2.0-or-later). Read as a reference; nothing copied.
- liquidctl, `github.com/liquidctl/liquidctl`, `liquidctl/driver/rgb_fusion2.py` at commit `292dc561361cfbc0cdee155c26662131fe160989` (GPL-3.0-or-later). Read as a reference; nothing copied.
- HID descriptors of the IT5702 in section 2.2, read by the author.
