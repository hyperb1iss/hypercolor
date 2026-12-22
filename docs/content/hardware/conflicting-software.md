+++
title = "Conflicting software"
description = "Another RGB program can keep Hypercolor from driving your devices. How to spot it, and how to stop each one on Linux, Windows, and macOS."
weight = 110
template = "page.html"
+++

Most RGB hardware can take orders from only one program. If another RGB program is running, Hypercolor may see your device but fail to open it, or the two may fight and make the lights flicker.

## Let Hypercolor check

On Linux and Windows, Hypercolor looks for known RGB programs by itself. When it finds one:

- The **Devices** page shows a warning that names the program, what it competes for, and how to quit it. **Check again** looks again right away. If you run the program on purpose, you can dismiss the warning, and it stays hidden until that program stops and starts again.
- Each affected device shows a line such as "SignalRGB is running and may be holding this device".
- `hypercolor diagnose` lists the same programs on its **competing software** line.

A clean result does not rule out a conflict. Hypercolor only recognizes programs it knows about, it cannot check on macOS, and inside a container it cannot see programs on the host.

Once you have closed the other program, replug the device or scan:

```bash
hypercolor devices discover
```

## Windows

Closing the window is rarely enough. Most of these keep running in the tray, and many also run a Windows service. Right-click the tray icon and choose **Exit** or **Quit**, then stop the services below in `services.msc`.

| Program | Services to stop |
|---|---|
| **ASUS Armoury Crate, Aura Sync** | ASUS AURA SYNC lighting service, Armoury Crate Service |
| **Corsair iCUE** | Corsair Service, iCUE Device Plugin Host |
| **Lian Li L-Connect** | L-Connect Service Watcher first, then L-Connect Service. The watcher restarts the service if you stop them in the other order |
| **MSI Center** | MSI Center Service (MSI Central Service with Dragon Center), Mystic Light Service, LightKeeper Service |
| **NZXT CAM** | CAM Service |
| **Razer Synapse** | Razer Synapse Service, with Synapse 3 only |
| **SignalRGB** | SignalRgb.Service, from version 2.5 |

These only need to be closed: ASRock Polychrome RGB, Gigabyte RGB Fusion, NollieRGB, Thermalright TRCC, and Thermaltake TT RGB Plus.

To keep a program from coming back at sign-in, turn it off on Task Manager's **Startup apps** page, and set its services to **Manual** in `services.msc`.

## Linux

| Program | Stop it |
|---|---|
| **openrazer** | See [below](#openrazer) |
| **ckb-next** | `sudo systemctl stop ckb-next-daemon` |
| **OpenLinkHub** | `sudo systemctl stop OpenLinkHub`, or `openlinkhub` for the Arch package |
| **lian-li-linux** | `systemctl --user stop lianli-daemon`, or `sudo systemctl stop lianli-daemon-system` for a system install |
| **CoolerControl** | `sudo systemctl stop coolercontrold` |
| **TRCC Linux** | `systemctl --user stop trccd trcc-display` |
| **linux-thermalright-lcd-control** | Quit it from its tray icon. It starts minimized |

To keep one from starting again, run the same command with `disable` in place of `stop`.

CoolerControl opens every cooler and controller it finds, including Corsair, Lian Li, ASUS, and NZXT ones, for as long as it runs. `liquidctl` on its own only conflicts while a command is running, unless you set up a service for it.

Windows RGB programs running under Wine or Proton can hold devices too. Close those as well.

### openrazer

Hypercolor has its own Razer driver and does not need openrazer. Stop its service first:

```bash
systemctl --user disable --now openrazer-daemon
```

Its kernel modules can hold the devices even without the service. Unload them:

```bash
sudo modprobe -r razerkbd razermouse razerkraken razeraccessory
```

To keep them from loading at the next boot:

```bash
sudo tee /etc/modprobe.d/no-openrazer.conf <<'CONF'
blacklist razerkbd
blacklist razermouse
blacklist razerkraken
blacklist razeraccessory
CONF
```

On Debian and Ubuntu, also run `sudo update-initramfs -u`. Then replug your Razer devices.

### Find out what is holding a device

When nothing above matches, ask the system. Look for a program other than `hypercolor-daemon`:

```bash
sudo fuser -v /dev/hidraw* /dev/i2c-*
```

## OpenRGB

OpenRGB is fine when Hypercolor starts it. `hypercolor openrgb start` launches a copy that [skips the hardware Hypercolor is using](@/hardware/openrgb-fallback.md#what-openrgb-skips). [OpenRGB fallback](@/hardware/openrgb-fallback.md) shows how to set it up.

An OpenRGB you open yourself does conflict, because it looks for every device it knows. If one is already running, `hypercolor openrgb start` uses it as it is instead of launching its own. Close its window and stop any OpenRGB service you set up, then let Hypercolor start it. If you have to run your own, [give it Hypercolor's configuration](@/hardware/openrgb-fallback.md#run-openrgb-yourself).

If you would rather have OpenRGB drive something Hypercolor supports, [hand the device over](@/hardware/openrgb-fallback.md#hand-a-device-to-the-bridge).

## Wootility

Wootility and Hypercolor can run together. Wooting keyboards accept several programs at once, and Wootility leaves the key lighting alone while Hypercolor is using it. A second program that also sets the key colors will still flicker against Hypercolor.

## Motherboard and memory lighting

Memory, graphics cards, and many motherboards have their lighting on a slow shared bus, and nothing stops two programs from writing to it at the same moment.

{% <callout type="danger"> %}
Do not let two programs write to motherboard or memory lighting at once. It can lock up the lighting controller, and you may have to switch the PC off at the power supply to recover it.
{% </callout> %}

This includes `openrgb --list-devices`, which probes the same bus. If memory shows the wrong LED count or flickers afterward, close the other program and scan again. [SMBus / I²C](@/hardware/smbus-i2c.md) has more.

## macOS

Few RGB programs exist for macOS, and Hypercolor cannot detect them. If a device will not connect, quit any other program that controls it, then scan again.

## Still not connecting?

If nothing else is running, the problem is more likely permissions or an unsupported device. [Devices not found](@/troubleshooting/devices-not-found.md) walks through both.
