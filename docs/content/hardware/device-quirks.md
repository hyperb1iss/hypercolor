+++
title = "Device quirks & rebrands"
description = "Known oddities of specific devices: rebrands, firmware that changes how a device works, screens that need patience, and wireless dongles that do not light up yet."
weight = 100
+++

Some supported devices behave in ways the [compatibility matrix](@/hardware/compatibility.md) cannot show. Find yours below.

## ASUS ROG STRIX B850-F: the motherboard logo is slow

The onboard logo on the B850-F GAMING WIFI7 NEO takes a single color for the whole logo, and its first update takes a few seconds. After that it follows your scene. Hypercolor drives it on Linux and Windows, and nobody has confirmed it on a real board yet.

## Corsair wireless dongles: use the cable

Hypercolor does not light wireless Corsair keyboards and mice through their USB dongle yet. Connect the device with its cable instead, and it works if the [matrix](@/hardware/compatibility.md) lists the wired version. The Harpoon, Ironclaw, and Dark Core RGB Pro SE all do.

This affects these dongles:

| Dongle | USB product ID |
|---|---|
| K57 Wireless | `0x1B62` |
| Ironclaw RGB Wireless | `0x1B66` |
| Harpoon Wireless | `0x1B65` |
| Dark Core RGB Pro Wireless | `0x1B81` |
| Dark Core RGB Pro SE Wireless | `0x1B7F` |
| Generic Bragi | `0x1BA6` |

## Older Corsair keyboards and mice: firmware matters

This covers the K55, K65, K70, and K95 RGB generation, the Lux and MK.2 boards, the K95 Platinum, Strafe RGB, M65, Scimitar, MM800 Polaris, and ST100.

Hypercolor can only reach the lighting on newer firmware, seen on 3.x versions. On some 2.0x firmware the device keeps working but stays unlit. Updating it with Corsair's own software may fix that. Nobody has confirmed these devices with Hypercolor yet, so [tell us how yours does](https://github.com/hyperb1iss/hypercolor/issues/new/choose).

The M95 and the keyboards marked **Legacy** in the matrix are not supported, because lighting them would mean opening up the whole USB device, including its keystrokes. The K66 has no backlight at all.

## Gigabyte motherboards: say what is plugged in

This covers boards with an IT5702 (`0x5702`) or IT8297 (`0x8297`) lighting controller. Neither can tell what is connected to it, so Hypercolor lists every output a board can have:

- **D_LED1** and **D_LED2** are the two addressable headers. Each one shows 120 lights until you open the board on the **Devices** page and say which fans or strips are plugged in.
- **LED 1** to **LED 5** and **LED 8** are the 12 V headers and the lights on the board itself, with one color each. Which ones are connected depends on the board. The rest do nothing.

Some boards have a second controller. It shows up as its own device with **LED 1** to **LED 8** and no addressable headers.

After Hypercolor stops, the lights stay off until it runs again. To get the board's own lighting back, shut the PC down and start it. If Hypercolor is still running when you shut down, the lights can keep their last colors while the PC is off.

Newer boards with an IT5711 (`0x5711`) are not supported yet. Use the [OpenRGB fallback](@/hardware/openrgb-fallback.md) for those.

## Lian Li Uni Hub AL: two firmware versions

The Uni Hub AL (`0xA101`) works with firmware 1.0 and 1.7 only. Hypercolor picks the right method for each by itself. A hub on any other version is not recognized. You can see the version in Lian Li's L-Connect on Windows. The Uni Hub AL V2 (`0xA104`) is a different device and has no such limit.

## Lian Li Uni Fan TL LCD: keep each fan on its port

Every one of these fans reports the same serial number, so Hypercolor tells them apart by USB port. If you move a fan to another port, it counts as a new device and you need to place it in your layout again.

## Nollie 8 and PrismRGB Prism 8: the same controller

The PrismRGB Prism 8 is a rebranded Nollie 8 v2. The device list shows the name on your box, and the matrix lists both together. Hypercolor limits its brightness to 75 percent, because the controller has less power to spare than others.

## Screens: which ones go fully dark

A black picture on an LCD still glows, because the light behind the picture stays on. On these screens Hypercolor controls that light:

- Ableton Push 2
- Corsair iCUE LINK, Nautilus, Elite Capellix, and XD6 screens
- Lian Li TL screens, wired and wireless, and the 8.8" Universal Screen

The screen's own brightness, on the Devices page, sets the light directly. The light turns off when you pause or stop output, when the screen's zone is off or shows nothing, and when the screen's brightness is 0. It also turns off when the computer locks or sleeps, if [that action](@/guide/configuration.md#session) is `off`; `dim` lowers your lights and leaves screens as they are. It stays on for an effect that draws black, and while output is paused on a color other than black.

Hypercolor only turns off screens it draws on, so a screen needs a place in a zone or a face of its own. With `off_output_behavior = "release"`, locking or sleeping hands each screen back instead of turning it off. It then shows its own picture or keeps the last one, still lit.

The Corsair XC7 and the Thermalright screens have no backlight control in Hypercolor yet. There, brightness darkens the picture instead, and a dark screen keeps a faint glow.

## Thermalright cooler screens: one ID, several sizes

Thermalright uses the USB ID `0416:5302` for screens of different sizes. Hypercolor drives the 320×240 ones, such as the Frozen Warframe. It recognizes the 1280×480 and 240×240 models but does not draw on them yet.

On panels with firmware 4.07, Hypercolor listens for about 8 seconds before it draws anything. One version of the Frozen Warframe SE restarts itself when a program connects the usual way, so Hypercolor waits to recognize it and then leaves it alone. That version is not supported yet.

## Wooting keyboards: update the firmware

Newer Wooting models, including the ARM versions, the 60HE+, 60HE v2, 80HE, and UwU, need firmware 2.12 or newer. Update them in Wootility. On Linux, most Wooting keyboards also need [Wooting's own udev rules](@/hardware/usb-devices.md#what-the-rules-allow).

## What the statuses in the matrix mean

| Status | Meaning |
|---|---|
| **Supported** | Hypercolor has a driver. Most devices appear by themselves. Some need a step first, such as pairing or an entry in the config file |
| **In progress** | A driver is being written |
| **Planned** | We intend to support it, but nobody has started |
| **Researched** | We know how to talk to the device, but there is no driver yet |
| **Blocked** | A driver exists, but the device's own firmware or design prevents it from working |
| **Known** | We know the device exists and have not looked into it yet |

The [hardware overview](@/hardware/_index.md#what-supported-means) explains the **Verified** column.

## Related pages

- [Devices not found](@/troubleshooting/devices-not-found.md): when a supported device does not appear
- [My device isn't supported](@/hardware/unsupported-devices.md): OpenRGB and driver requests
