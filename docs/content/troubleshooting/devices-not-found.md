+++
title = "Devices not found"
description = "A device is missing, or listed but never lights up: find out which, then fix permissions, other RGB software, hubs, or a missing driver."
weight = 10
template = "page.html"
+++

Start by finding out what Hypercolor sees:

```bash
hypercolor devices list
hypercolor devices unclaimed
```

| What you see | Go to |
|---|---|
| The device is in `devices list`, but it stays dark or keeps reconnecting | [Listed but not working](#listed-but-not-working) |
| The device is in `devices unclaimed` | [Seen, but no driver](#seen-but-no-driver) |
| A USB device is in neither list | [Not seen at all](#not-seen-at-all) |
| A motherboard, graphics card, or memory is in neither list | [Motherboard, graphics card, and memory](#motherboard-graphics-card-and-memory) |
| A network device is missing | [Network discovery](@/troubleshooting/network-discovery.md) |
| A device you use through OpenRGB is missing | [OpenRGB troubleshooting](@/hardware/openrgb-fallback.md#troubleshooting) |

{% <callout type="info"> %}
A new device stays dark until you [add it to a zone](@/studio/device-assignment.md). To check that the connection works, flash it: `hypercolor devices identify "Example Keyboard"`.
{% </callout> %}

## Listed but not working

Hypercolor recognizes the device but cannot open it. The cause is almost always permissions or another program.

### Linux: check permissions

1. **Are the rules installed?** This should print a file:

   ```bash
   find /etc/udev/rules.d/ /usr/lib/udev/rules.d/ -name '*-hypercolor.rules'
   ```

   The `.deb`, AUR, and NixOS packages install the rules. The release installer does not, so [copy them yourself](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access). From a source checkout, run `just udev-install`.

2. **Is it the current file?** `70-hypercolor.rules` is. `99-hypercolor.rules` comes from Hypercolor 0.11.0 or older, and on systemd 258 and newer it lets in only members of the `users` group. [Check your access](@/hardware/usb-devices.md#check-your-access) covers both ways to fix that. It also covers a daemon that runs while nobody is logged in at the computer.

3. **Did the device pick up the rules?** Replug it, then look for `crw-rw----+` and `root users` on its node. The `+` means the person logged in has access. `root root` is normal for hardware Hypercolor does not support.

   ```bash
   ls -l /dev/hidraw* /dev/ttyACM* 2>/dev/null
   ```

### Close other RGB software

Two programs cannot drive the same device. `hypercolor diagnose` names the ones it recognizes on its **competing software** line, and the **Devices** page shows a warning.

- **Linux:** `openrazer`, `ckb-next`, OpenLinkHub, CoolerControl, or an OpenRGB you started yourself.
- **Windows:** iCUE, Armoury Crate, SignalRGB, Razer Synapse, L-Connect, NZXT CAM, or MSI Center. Most keep running in the tray or as a service after you close the window.
- **macOS:** any other RGB tool. Hypercolor cannot detect them there.

[Conflicting software](@/hardware/conflicting-software.md) has the steps for each one. Hypercolor has its own Razer driver, so you do not need `openrazer`.

### Read the error

If it still will not open, the daemon log says why. Look for `lifecycle connect action failed`:

```bash
hypercolor service logs --lines 200
```

If the desktop app runs Hypercolor for you, choose **Open Logs Folder** in the tray menu instead.

## Seen, but no driver

`hypercolor devices unclaimed` lists USB devices that no enabled driver recognizes. Look at the **Claimable By** column:

- **It names a driver.** Hypercolor has a driver, but it is off. If the [compatibility matrix](@/hardware/compatibility.md) lists your device as **Blocked**, as it does Dygma keyboards, the driver cannot light it yet, so leave it off and [try OpenRGB](@/hardware/openrgb-fallback.md). Otherwise turn it on and scan, using the driver name shown:

  ```bash
  hypercolor config set drivers.corsair.enabled true
  hypercolor devices discover --target usb
  ```

- **It says `no native protocol`.** Hypercolor has no driver for this device. [My device isn't supported](@/hardware/unsupported-devices.md) shows how to use it through OpenRGB and how to ask for a driver.

## Not seen at all

The computer itself may not see the device. Check with `lsusb` on Linux, Device Manager on Windows, or **System Report → USB** on macOS.

If it is missing there too, the problem is the cable, the port, or the power:

- Plug it straight into a port on the back of the PC. Unpowered hubs and front-panel ports are common causes.
- For an internal device, check that its USB cable is on a motherboard USB header and that its power cable is connected.
- On Linux, run `sudo dmesg | tail -30` right after plugging it in, and look for USB errors.

If the computer sees it but Hypercolor lists it nowhere, scan again with `hypercolor devices discover --target usb`. If that changes nothing, [send us a report](#still-stuck).

## Motherboard, graphics card, and memory

Some motherboards have a USB lighting controller, including many from ASUS and Gigabyte, and the NZXT N5 and N7. Those show up in `devices list` or `devices unclaimed` like any other USB device, so use the sections above and skip the setup below.

Memory, graphics cards, and the other motherboards are not USB devices, so they never appear in `lsusb` or `devices unclaimed`. Hypercolor reaches ASUS Aura hardware of this kind over SMBus. For another brand, use the [OpenRGB fallback](@/hardware/openrgb-fallback.md).

- **Linux** needs the `i2c-dev` module and the udev rules. Follow the [SMBus setup](@/hardware/smbus-i2c.md#linux-setup).
- **Windows** needs the PawnIO driver and Hypercolor's SMBus service. `hypercolor diagnose` reports the service as **smbus broker**. That check fails when the service is installed but stopped, and says why. Start it from an administrator PowerShell with `Start-Service HypercolorSmBus`, or reinstall it from **Settings → Finding devices → Motherboard and memory lighting**. Its logs are in `%ProgramData%\Hypercolor\logs`.
- **macOS** has no way to reach these devices.

If memory shows the wrong LED count or flickers, another program was using the bus while Hypercolor was scanning. Close it and scan again.

## Still stuck

Collect a report and [open an issue](https://github.com/hyperb1iss/hypercolor/issues/new/choose) with your device's model:

```bash
hypercolor diagnose --report hypercolor-report.json
```

For more detail in the log, set `hypercolor config set daemon.log_level debug`, restart with `hypercolor service restart`, and scan again.

## Related pages

- [USB devices](@/hardware/usb-devices.md): the udev rules in full
- [Compatibility matrix](@/hardware/compatibility.md): supported devices
- [Device quirks](@/hardware/device-quirks.md): notes on specific models
- [Common issues](@/troubleshooting/common-issues.md): the daemon will not start, or the UI does not load
