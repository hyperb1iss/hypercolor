+++
title = "Hardware overview"
description = "Check whether your device is supported, connect it, and find the setup guide for USB, motherboard, serial, and network lighting."
sort_by = "weight"
template = "section.html"
weight = 60
+++

Hypercolor drives lights over USB, SMBus (memory, graphics cards, and many motherboards), serial ports, and your local network. Whatever the connection, every device ends up in the same scenes and plays the same effects.

**Is my device supported?** Look it up in the [compatibility matrix](@/hardware/compatibility.md). If your device is not there, [My device isn't supported](@/hardware/unsupported-devices.md) shows what you can do.

## What "supported" means

| Word | Where you see it | Meaning |
|---|---|---|
| **Supported** | The matrix | Hypercolor has a driver for this device |
| **Hardware** | The matrix, under **Verified** | A maintainer ran the driver on the real device |
| **Community** | The matrix, under **Verified** | A user reported that it works |
| **Unverified** | The matrix, under **Verified** | The driver was written from documentation or captured traffic, and nobody has confirmed it on the real device yet |
| **Experimental** | `hypercolor drivers list`, and beside a device's driver in `hypercolor devices list` | Nobody has run this driver on real hardware yet |

Unverified and experimental drivers are switched on like any other. If you own one of those devices, you may be the first person to try it, so [tell us whether it works](https://github.com/hyperb1iss/hypercolor/issues/new/choose).

Dygma keyboards are listed as **Blocked**, and their driver ships switched off, because the keyboard's firmware does not accept lighting from Hypercolor yet.

## Connect your device

| Connection | What it covers | Before it works | Guide |
|---|---|---|---|
| USB | Keyboards, mice, headsets, fan hubs, lighting controllers, some motherboards, cooler and fan screens, Ableton Push 2 | Linux needs udev rules | [USB devices](@/hardware/usb-devices.md) |
| SMBus | ASUS Aura memory, graphics cards, and motherboards without a USB lighting controller | Linux needs a kernel module, Windows needs a helper service, macOS cannot reach it | [SMBus / I²C](@/hardware/smbus-i2c.md) |
| Network | Philips Hue, Nanoleaf, WLED, Govee, LIFX, Twinkly, WiZ, Yeelight | Some need pairing or a setting in the maker's app | [Network devices](@/hardware/network-devices.md) |
| Pixel controllers | Falcon, ESPixelStick, and other sACN, Art-Net, or DDP hardware | You list each controller in the config | [Pixel controllers](@/hardware/pixel-controllers.md) |
| Serial | Arduino, ESP, and RP2040 boards running Adalight or HyperSerial | You list each board in the config | [Adalight serial](@/hardware/adalight.md) |
| ROLI Blocks | Lightpads and LUMI Keys, on Linux and macOS | You run the `blocksd` helper | [ROLI Blocks](@/hardware/roli-blocks.md) |
| OpenRGB | Hardware Hypercolor has no driver for | You install OpenRGB and turn the bridge on | [OpenRGB fallback](@/hardware/openrgb-fallback.md) |

Supported USB devices appear by themselves when you plug them in. Network devices are found by regular scans. To scan now, choose **Scan** on the **Devices** page, or run:

```bash
hypercolor devices discover
```

A new device waits in **Unassigned** and stays dark until you [add it to a zone](@/studio/device-assignment.md).

{{< img path="img/ui/ui-devices.webp" alt="The Devices page, with a card for each device Hypercolor has found" />}}

## Screens

Some hardware has a screen as well as lights. Hypercolor can draw on supported Corsair and Lian Li cooler and fan screens, Thermalright cooler screens, and the display on the Ableton Push 2. Each one shows a [face](@/studio/layers.md#a-screen-that-is-not-on-the-canvas), such as a clock or a temperature readout, or joins the canvas and plays your effect. NZXT screens are not supported yet, only NZXT lighting.

## If something is missing

- **It is listed as Supported but does not appear:** [Devices not found](@/troubleshooting/devices-not-found.md)
- **It appears but stays dark:** another program may be using it. See [Conflicting software](@/hardware/conflicting-software.md)
- **It behaves oddly:** [Device quirks](@/hardware/device-quirks.md) lists what we know about specific models
- **It is not in the matrix:** [My device isn't supported](@/hardware/unsupported-devices.md)

To write a driver yourself, start with [Adding a driver](@/contributing/adding-a-driver.md) for USB hardware or [Adding a network driver](@/contributing/adding-a-network-driver.md).
