+++
title = "Finding devices"
description = "Get every light to show up: scan for devices, allow USB access on Linux, pair network lights, tell similar devices apart, and add them to your canvas."
weight = 110
+++

Hypercolor looks for your hardware by itself: when it starts, when you plug something in, and every few minutes after that. This page covers what to do when that isn't enough, and the two steps it leaves to you, which are pairing some network lights and adding new devices to your canvas.

## See what it found

Open the **Devices** page, or run:

```bash
hypercolor devices list
```

{{< img path="img/ui/ui-devices.webp" alt="The Devices page of the web UI, listing each device, with the Scan button in the header" />}}

The **Status** column tells you where each device stands:

| Status | Meaning |
|---|---|
| `known` | Found, but not connected. It isn't in a zone yet, or it needs [pairing](#pair-network-lights) |
| `connected` | Connected, and waiting for its first colors |
| `active` | Lit and following your effects |
| `reconnecting` | The connection dropped and Hypercolor is trying again |
| `disabled` | You turned it off |

To shorten a long list, filter it:

```bash
hypercolor devices list --status connected
hypercolor devices list --driver razer
```

## Scan again

After you plug in a light or connect one to your Wi-Fi, press **Scan** on the Devices page, or run:

```bash
hypercolor devices discover
```

The scan runs in the background, so give it about ten seconds before you list your devices again. You can limit a scan to one kind of device, and give a slow network more time:

```bash
hypercolor devices discover --target usb
hypercolor devices discover --target wled --timeout 20
```

Use `usb` or `smbus` for wired hardware, and the brand's driver name, such as `hue` or `wled`, for network lights. If a name isn't a target, the error lists the ones that are.

## USB devices

On Windows and macOS, a supported USB device shows up when you plug it in, with nothing to set up.

On Linux, your system has to allow Hypercolor to use the device first. That permission comes from **udev rules**, small files that say who may use which hardware. The `.deb`, AUR, and NixOS packages install them. If you used the release installer, [copy them yourself](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access), then unplug the device and plug it back in. [USB devices](@/hardware/usb-devices.md) explains how to check that they work.

Another lighting program can also keep a device to itself. Close it, then scan again. [Conflicting software](@/hardware/conflicting-software.md) lists the ones to look for.

Memory, graphics cards, and many motherboards don't have their lighting on USB, and need [their own setup](@/hardware/smbus-i2c.md).

## Network lights

Most network lights show up once they're on the same network as Hypercolor. Some need a switch turned on in the maker's app first, such as **LAN Control** for Govee and Yeelight, and Philips Hue needs an Entertainment area. [Network devices](@/hardware/network-devices.md#before-you-scan) lists what each brand needs.

A search only reaches your own network segment. If a light is on a guest network or a separate one for smart devices, give Hypercolor its address instead:

```bash
hypercolor config set drivers.wled.known_ips '["192.168.1.42"]'
```

The setting has a different name for some brands, so check [the brand's page](@/hardware/network-devices.md#how-each-vendor-is-found).

Pixel controllers and serial LED boards aren't searched for at all. You describe them in the config: see [Pixel controllers](@/hardware/pixel-controllers.md) and [Adalight serial](@/hardware/adalight.md).

### Pair network lights

Philips Hue and Nanoleaf want proof that you are near the device before they let a program in:

- **Philips Hue:** press the round button on the bridge, then pair within 30 seconds.
- **Nanoleaf:** hold the power button on the controller for 5 to 7 seconds, then pair.

To pair, open the **Devices** page, where the device reads **Needs pairing**, and click **Pair**. Or run:

```bash
hypercolor devices pair "Hue Bridge"
```

Hypercolor saves the key it gets, so you do this once.

## Tell devices apart

Two of the same fan hub look alike in a list. Make one flash to find out which it is:

```bash
hypercolor devices identify "Desk Strip"
hypercolor devices identify "Desk Strip" --duration 10
```

Use the full name from the list. Capital letters don't matter. If two devices share a name, use the ID, which `hypercolor devices list --json` shows.

## Add them to your canvas

A device you've just found stays dark until you give it a place. In **Studio**, click **+** on its card under **Unassigned**, then drag it to where it sits in real life. If it is a fan or strip controller, first [say what is plugged into each channel](@/studio/layouts.md#controller-channels). [Device assignment](@/studio/device-assignment.md) covers the rest.

## Still missing?

- [Devices not found](@/troubleshooting/devices-not-found.md) works through USB, motherboard, and memory problems.
- [Network device not discovered](@/troubleshooting/network-discovery.md) covers firewalls, Wi-Fi isolation, and separate networks.
- [My device isn't supported](@/hardware/unsupported-devices.md) shows what to do when there is no driver.
