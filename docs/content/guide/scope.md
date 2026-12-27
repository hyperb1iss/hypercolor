+++
title = "What Hypercolor controls"
description = "The kinds of devices Hypercolor drives, what differs between Linux, Windows, and macOS, what it can't control yet, and how to check your own hardware."
weight = 50
+++

Hypercolor drives RGB lighting and the small screens on PC hardware. This page gives you the overview. To check a particular model, look it up in the [compatibility matrix](@/hardware/compatibility.md).

## What it drives

| Kind | Examples | How it connects |
|---|---|---|
| Keyboards, mice, headsets, speakers | Razer, Corsair, Wooting, and QMK keyboards such as Keychron and ZSA | [USB](@/hardware/usb-devices.md) |
| Fan hubs, strip controllers, coolers | Corsair, Lian Li, NZXT, Nollie, PrismRGB | [USB](@/hardware/usb-devices.md) |
| Screens on coolers and fans | Corsair, Lian Li, Thermalright | [USB](@/hardware/usb-devices.md) |
| Motherboards, graphics cards, memory | ASUS Aura, Gigabyte RGB Fusion 2 motherboards | USB or [SMBus](@/hardware/smbus-i2c.md), a bus inside the PC |
| Smart lights | Philips Hue, Nanoleaf, WLED, Govee, LIFX, Twinkly, WiZ, Yeelight | [Your network](@/hardware/network-devices.md) |
| Pixel controllers | Anything that speaks sACN (E1.31), Art-Net, or DDP | [Your network](@/hardware/pixel-controllers.md) |
| Home-built LED boards | Adalight and HyperSerial firmware | [A serial port](@/hardware/adalight.md) |
| Music gear | Ableton Push 2, ROLI Lightpads and LUMI Keys | USB, or [the `blocksd` helper](@/hardware/roli-blocks.md) for ROLI |

A brand on this list doesn't mean every product it makes. Some drivers were written from documentation and haven't been confirmed on real hardware yet, and the matrix marks those as unverified.

## What differs by system

| | Linux | Windows | macOS |
|---|---|---|---|
| USB devices | Yes, with [udev rules](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access) | Yes | Yes |
| Network lights | Yes | Yes | Yes |
| ASUS motherboard and memory lighting over SMBus | Yes | Yes, with [hardware support](@/hardware/smbus-i2c.md) installed | No |
| ROLI Blocks | Yes | No | Yes |

ASUS graphics cards are found on Linux only.

## What it doesn't drive yet

- **Memory and graphics cards from other brands.** The only memory and graphics card driver is for ASUS Aura.
- **Dygma keyboards.** There is a driver, but the keyboard's current firmware gives Hypercolor no way to send it live colors, so the driver is switched off.
- **NZXT screens.** Hypercolor drives the lighting on NZXT coolers, not the display.
- **Fan and pump speeds.** Hypercolor has no cooling controls. Keep using your BIOS or a fan control program for that.

For most of the hardware it doesn't drive, there is a way around: Hypercolor can run [OpenRGB](@/hardware/openrgb-fallback.md) in the background and light those devices through it.

## Check your own hardware

```bash
hypercolor devices list        # what Hypercolor has found
hypercolor devices unclaimed   # USB devices no driver recognizes
```

Then:

- **Your device is supported but missing:** see [Devices not found](@/troubleshooting/devices-not-found.md).
- **It is listed but stays dark:** a new device waits until you [add it to a zone](@/studio/device-assignment.md). If it's already in one, [another lighting program](@/hardware/conflicting-software.md) may be holding it.
- **It isn't supported:** [My device isn't supported](@/hardware/unsupported-devices.md) covers OpenRGB and how to ask for a driver. If you write code, you can [add the driver yourself](@/contributing/adding-a-driver.md).
