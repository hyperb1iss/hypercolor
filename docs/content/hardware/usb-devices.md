+++
title = "USB devices"
description = "Get USB keyboards, mice, fan hubs, and controllers working: Linux udev rules, access problems, hotplug, and how Hypercolor reaches each kind of device."
weight = 20
+++

On Windows and macOS, USB lighting needs no setup. Plug the device in and it appears on the **Devices** page.

On Linux, programs may not talk to USB lighting hardware until a udev rule allows it. Without the rules, Hypercolor lists your device but cannot open it, so it never lights up.

## Install the udev rules

The `.deb`, AUR, and NixOS packages install the rules for you, so you can go straight to [Check your access](#check-your-access). With any other install:

- **Release installer:** run the [copy commands in the installation guide](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access). The installer never asks for `sudo`, so it leaves this step to you.
- **Source checkout:** run `just udev-install`.

Both install two files. `70-hypercolor.rules` allows lighting, including [SMBus](@/hardware/smbus-i2c.md). `70-hypercolor-input.rules` lets effects react to your keys and mouse. Without the second one, lighting still works and reactive effects see no input.

### Check your access

Replug your device. The rules then let whoever is logged in at the computer use it, with no group to join.

If it still does not open, look at which lighting rules you have:

```bash
find /etc/udev/rules.d/ /usr/lib/udev/rules.d/ -name '*-hypercolor.rules'
```

`70-hypercolor.rules` is the current file. `99-hypercolor.rules` comes from Hypercolor 0.11.0 or older. On systemd 258 and newer, that older file gives access only to members of the `users` group. `systemctl --version` shows which systemd you have. To fix it, upgrade Hypercolor and [reinstall the rules](#reinstall-the-rules-after-upgrading), or join the group.

You also need the group if the daemon runs while nobody is logged in at the computer, such as on a server you reach over SSH. To join it, run this, then log out and back in, or reboot if Hypercolor is set to keep running while you are logged out:

```bash
sudo usermod -aG users $USER
```

### Reinstall the rules after upgrading

Rules you copied into `/etc/udev/rules.d/` do not change when Hypercolor updates, and they override a packaged copy with the same name. After every upgrade:

- **Release installer:** run the [copy commands](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access) again.
- **Source checkout:** run `just udev-install`.
- **Packages:** nothing to do. If you ever copied the rules into `/etc/udev/rules.d/` yourself, delete those copies so the packaged ones take effect.

The copy commands and `just udev-install` also delete `/etc/udev/rules.d/99-hypercolor.rules`, the name used up to 0.11.0. If you copied the rules some other way, delete that file yourself, because it keeps granting whatever it granted before.

Then replug your devices or reboot. A device keeps its old permissions until it is connected again.

{% <callout type="warning"> %}
Older rule files let the `users` group read whole vendors, including the parts of Razer, ASUS, Dygma, and QMK keyboards that carry keystrokes. The current rules are narrower. If another program relied on the old access, install that program's own rules. OpenRGB and Bazecor both ship theirs.
{% </callout> %}

## Plugging in while Hypercolor runs

Hypercolor notices devices as they come and go, with no restart. If one does not appear within a few seconds, scan:

```bash
hypercolor devices discover --target usb
```

Only one scan runs at a time, so a second request during a scan is refused.

## Troubleshooting

Start with `hypercolor devices list`. What it shows tells you which problem you have.

**The device is not listed.** Hypercolor does not have a driver for it, the driver is off, or the computer does not see it. [Devices not found](@/troubleshooting/devices-not-found.md) sorts out which.

**The device is listed but never connects.** On Linux this is usually permissions. Check these in order:

1. The rules are installed, in one of these places:

   ```bash
   find /etc/udev/rules.d/ /usr/lib/udev/rules.d/ -name '*-hypercolor.rules'
   ```

2. The device's node belongs to `users`. Most devices use a `hidraw` node, serial ones use `ttyACM` or `ttyUSB`:

   ```bash
   ls -l /dev/hidraw* /dev/ttyACM* /dev/ttyUSB* 2>/dev/null
   ```

   The right line reads `crw-rw----` and `root users`. If yours says `root root`, replug the device. Other hardware on your PC also has `hidraw` nodes, and those stay `root root`.

3. That line has a `+` after `crw-rw----`, which means the person logged in at the computer has access. If there is no `+`, you need the current rules or the `users` group, as explained [above](#check-your-access).

4. No other program is holding the device. See [Conflicting software](@/hardware/conflicting-software.md).

5. The daemon log says why the device failed to open. Look for `lifecycle connect action failed`:

   ```bash
   hypercolor service logs --lines 200
   ```

### Push 2: the MIDI port is already in use

Hypercolor needs the Push 2's User MIDI port. Close Ableton Live or any other program that has it open, or remove the Push 2 from that program's MIDI devices.

### Push 2: it stops responding until you power-cycle it

MIDI output to the Push 2 can stall while it is still plugged in. On Linux the log then shows `Push 2 MIDI output stalled`, followed by `Push 2 MIDI output is still stalled` on each retry, and the kernel log shows `rawmidi drain error`. Restarting Hypercolor does not clear it. Unplug both the USB cable and the power supply, wait a few seconds, and plug them back in.

If it keeps happening, open an issue with the log lines that start `Push 2 identified` and `Push 2 reported its power source and uptime`, plus the kernel log from the minutes before the first stall.

## What the rules allow

Any program run by the person logged in at the computer, or by a member of `users`, gets the same access Hypercolor does, so the rules open as little as they can. Keyboards, mice, and headsets carry keystrokes and pointer movement next to their lighting, and the rules open only the part Hypercolor uses.

| Vendor | USB vendor ID | Access |
|---|---|---|
| Razer | `1532` | Lighting interface of each supported product |
| Corsair | `1b1c` | Keyboards, mice, and desk accessories: lighting interface only. Fan, screen, and Lighting Node controllers: the whole device |
| ASUS Aura | `0b05` | Interface 2 of each Aura USB controller |
| Keychron, ZSA, Drop/OLKB, Glorious (QMK) | `3434`, `3297`, `feed`, `320f` | Raw HID interface of each supported product |
| Wooting | `31e3` | Configuration interface of the products confirmed below |
| Dygma | `35ef` | Serial port |
| Gigabyte (ITE) | `048d` | Interface 0 of each supported motherboard controller |
| Lian Li | `0416`, `04fc`, `1cbe` | Each supported product |
| Lian Li Uni Hub | `0cf2` | Every device with this vendor ID |
| NZXT | `1e71` | Each supported product |
| Thermalright | `0416` | Interface 0 of the cooler screen |
| PrismRGB, Nollie, GCS | `16d0`, `16d1`, `16d2`, `16d3`, `16d5`, `3061` | Each supported product |
| Ableton | `2982` | Every device with this vendor ID |

A few products put lighting on the same interface as some input, so their rule exposes that input too:

- **Razer mice** share it with pointer movement and buttons.
- **Razer Blade and Book laptops** share it with a mouse interface. The keyboard's own interfaces stay closed.
- **The Razer Seiren V3 Chroma** shares it with its mute and volume controls.
- **QMK keyboards** built with the debug console on may also expose its debug text.

**Wooting** rules exist only where a published report confirms which interface is safe to open: the Two HE (ARM) at `31e3:1232` and the 60HE (ARM) at `31e3:1312`, both with gamepad emulation off. For any other Wooting keyboard or mode, install [Wooting's own udev rules](https://help.wooting.io/article/147-configuring-device-access-for-wootility-under-linux-udev-rules), which Wootility needs anyway.

`70-hypercolor-input.rules` works differently. It lets the person logged in at the computer read everything their Razer, Corsair, Dygma, ASUS, Keychron, ZSA, Drop/OLKB, and Glorious devices send as input: keys and mouse movement, and also things like the volume buttons on a headset. Any program you run gets the same access, so it could log what you type on those keyboards.

If you do not use effects that react to input, switch this file off, then restart the computer. Do it again if you reinstall Hypercolor or its rules:

```bash
sudo ln -sf /dev/null /etc/udev/rules.d/70-hypercolor-input.rules
```

There is also a file called `70-hypercolor-input-all.rules`, which opens **every** keyboard and mouse, whatever the brand. Nothing installs it by default. Copy it yourself only if you accept the same risk for all of them.

## How Hypercolor reaches each device

You do not need this to use your lights. It helps when you are reading logs, writing rules, or working on a driver. The names come from `TransportType` in `crates/hypercolor-hal/src/registry.rs`.

| Transport | Devices | Linux node | Shares the device with the system |
|---|---|---|---|
| `UsbHidApi` | Razer, Corsair keyboards and mice, QMK, Wooting, Lian Li TL Fan Hub, ASUS motherboard logo, Gigabyte motherboards | `/dev/hidraw*` | Yes |
| `UsbHidRaw` (Linux) | ASUS Aura USB, NZXT, Nollie, Thermalright | `/dev/hidraw*` | Yes |
| `UsbHid` | Lian Li Uni Hub. On Linux, also PrismRGB, Corsair LINK, Lighting Node, and screens, and the wired Lian Li TL screen | `/dev/bus/usb/*` | No |
| `UsbVendor` | The original Lian Li Uni Hub, and the Uni Hub AL on firmware 1.0 | `/dev/bus/usb/*` | No |
| `UsbBulk` | Lian Li wireless fan screens | `/dev/bus/usb/*` | No |
| `UsbSerial` | Dygma, and the Nollie 1 at `16d5:2a01` | `/dev/ttyACM*` | No |
| `DriverUsb` | Ableton Push 2, Lian Li wireless controller | `/dev/bus/usb/*`, plus the MIDI port for the Push 2 | No |

On Windows and macOS, the `UsbHidRaw` devices use `UsbHidApi` instead, and so do the Linux-only entries in the `UsbHid` row.

Where the last column says No, only one program can use the device at a time, so another RGB program that opens it first locks Hypercolor out.

If you write your own rules, note that `hidraw` and `tty` rules match with `ATTRS{idVendor}`, which looks up through parent devices, while `usb` rules match with `ATTR{idVendor}` and `ENV{DEVTYPE}=="usb_device"`. To pin one interface of one product, match the interface's `ATTRS{modalias}`, because a single rule cannot combine `idProduct` and `bInterfaceNumber`. Every `hidraw` rule names a product, and `crates/hypercolor-hal/tests/udev_rules_tests.rs` fails when a new product has none.

## Related pages

- [SMBus / I²C](@/hardware/smbus-i2c.md): ASUS Aura motherboard, graphics card, and memory lighting
- [Compatibility matrix](@/hardware/compatibility.md): supported devices
- [Device quirks](@/hardware/device-quirks.md): notes on specific models
- [Devices not found](@/troubleshooting/devices-not-found.md): step-by-step diagnosis
