+++
title = "OpenRGB fallback"
description = "Light a device Hypercolor has no driver for by letting Hypercolor run OpenRGB in the background: the quick setup, permissions, hub channels, settings, and fixes."
weight = 90
+++

When Hypercolor has no driver for a device, it can drive that device through
[OpenRGB](https://openrgb.org), a separate free program with its own list of supported
hardware. Hypercolor starts OpenRGB in the background, sends it colors, and keeps it away
from the devices Hypercolor already drives itself.

## Do you need it?

Look for the one device that is dark. Whether your other devices work says nothing about it.

```bash
hypercolor devices list
hypercolor devices unclaimed
```

- **It is in `devices list`.** Hypercolor drives it, so you do not need OpenRGB. If it stays
  dark, see [Devices not found](@/troubleshooting/devices-not-found.md#listed-but-not-working).
- **It is in `devices unclaimed` with `no native protocol`.** Hypercolor has no driver for it.
  Try OpenRGB.
- **It is in `devices unclaimed` with a driver named beside it.** That driver is turned off.
  [Check whether turning it on will help](@/hardware/unsupported-devices.md#2-see-what-hypercolor-sees)
  first.
- **It is memory, a graphics card, or a motherboard, and it is in neither list.** Many of these
  are not USB devices, so Hypercolor cannot tell you they are there. For ASUS Aura hardware, set
  up [SMBus](@/hardware/smbus-i2c.md) first. For any other brand, try OpenRGB.

## Quick setup

1. Install OpenRGB. This prints the command for your system:

   ```bash
   hypercolor openrgb hints
   ```

2. Close any OpenRGB that is already running. One you started yourself looks for every device it
   knows, including the ones Hypercolor is driving.

3. Turn the bridge on, start OpenRGB, and scan:

   ```bash
   hypercolor config set drivers.openrgb.enabled true
   hypercolor config set drivers.openrgb.ownership.mode open_rgb_owned
   hypercolor openrgb start
   hypercolor devices discover --target openrgb
   ```

4. Find the new device in `hypercolor devices list` or on the **Devices** page, where its
   details say **through OpenRGB**. Flash it to be sure it is the right one:

   ```bash
   hypercolor devices identify "Example Keyboard"
   ```

5. Add it to a zone in [Studio](@/studio/device-assignment.md). It lights up with whatever
   that zone is playing.

If `openrgb start` says OpenRGB requires host permissions, run `hypercolor openrgb status` to
see which check failed, then follow [Linux permissions](#linux-permissions). If the device
never appears, work through [Troubleshooting](#troubleshooting) first, because permissions can
hide it too. If OpenRGB does not support it either,
[ask for a driver](@/hardware/unsupported-devices.md).

## Install OpenRGB

Hypercolor does not include OpenRGB. `hypercolor openrgb hints` prints the choices for your
system:

| System | How to install |
|---|---|
| Arch Linux | `sudo pacman -S openrgb` |
| Debian, Ubuntu | `sudo apt install openrgb` |
| Fedora | `sudo dnf install openrgb` |
| openSUSE | `sudo zypper install openrgb` |
| Any Linux, Flatpak | `flatpak install flathub org.openrgb.OpenRGB` |
| Any Linux, AppImage | Download from [openrgb.org](https://openrgb.org/releases.html), make it executable, and keep it in `~/Applications`, `~/.local/bin`, or `~/bin` so Hypercolor finds it |
| Windows | `winget install -e --id OpenRGB.OpenRGB`, or the installer or zip from [openrgb.org](https://openrgb.org/releases.html) |
| macOS | The Apple Silicon or Intel zip from [openrgb.org](https://openrgb.org/releases.html) |

Distribution packages can be older than the current release and miss newer hardware. If yours
does, [openrgb.org](https://openrgb.org/releases.html) has `.deb` and RPM files too. Install the
matching `hidapi-hotplug` package from the same page with them.

### Linux permissions

OpenRGB needs its own udev rules, separate from Hypercolor's. Distribution packages install
them. After an AppImage or Flatpak install, OpenRGB 1.1 can write them out for you:

```bash
# AppImage
sudo ./OpenRGB.AppImage --generate-udev-rules /etc/udev/rules.d/60-openrgb.rules

# Flatpak
sudo sh -c 'flatpak run org.openrgb.OpenRGB --print-udev-rules > /etc/udev/rules.d/60-openrgb.rules'

# Then, for either one
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Motherboard, memory, and graphics card lighting also needs the I2C kernel modules.
[Load the kernel modules](@/hardware/smbus-i2c.md#load-the-kernel-modules) covers it, and
you can skip that if Hypercolor's own motherboard lighting already works.

Hypercolor will not start OpenRGB until the rules file is present, `i2c-dev` is loaded, and
your user can write to the devices those rules cover.

### Windows and macOS

On Windows, USB devices need nothing extra. Motherboard, memory, and graphics card lighting
needs OpenRGB to run as Administrator or as its own service, and OpenRGB uses the PawnIO
driver for it, the same one [Hypercolor uses](@/hardware/smbus-i2c.md).

On macOS the bridge reaches USB devices only.

## Start, stop, and check the server

```bash
hypercolor openrgb start
hypercolor openrgb status
hypercolor openrgb stop
```

`start` waits up to 20 seconds while OpenRGB looks for hardware. If a server is
already answering on the OpenRGB port, Hypercolor uses it as it is and does not tell it what to
skip, so stop that one first unless you [set it up to skip](#run-openrgb-yourself).
`stop` only stops a server Hypercolor started.

If the desktop app is running, it owns the OpenRGB process and stops it when you quit the
app. Otherwise OpenRGB keeps running in the background until you run `stop`. Hypercolor does
not restart OpenRGB if it exits, or start it at login, so run `start` again after a reboot.

You can also check the setup under **Settings → Finding devices**. Turn on **OpenRGB** there
to see what is missing, and use **Devices for OpenRGB** to choose what it may light. It cannot
start the server; use the command for that.

### Run OpenRGB yourself

To run the server your own way, for example from a systemd unit, have Hypercolor write the
list of devices to skip, then point OpenRGB at it:

```bash
hypercolor openrgb partition
openrgb --server --server-host 127.0.0.1 --noautoconnect \
        --config ~/.local/share/hypercolor/openrgb
```

The list covers the devices you have connected at that moment, so run `partition` again and
restart OpenRGB after you add hardware. Hypercolor keeps this OpenRGB configuration in its own
data folder and never reads or changes your personal one in `~/.config/OpenRGB`.

{% <callout type="warning"> %}
Always pass that `--config` folder. Without it, OpenRGB opens devices Hypercolor is driving.
Two programs writing to motherboard or memory lighting at once can scramble it, and even
`openrgb --list-devices` can collide with a running Hypercolor daemon.
{% </callout> %}

## Who drives which device

A device Hypercolor supports is always driven by Hypercolor's own driver, unless you turn
that off:

| Your device | Who drives it |
|---|---|
| Hypercolor supports it | Hypercolor |
| Hypercolor supports it, but you disabled the device or its driver | OpenRGB, once you restart its server |
| Only OpenRGB supports it | OpenRGB |

### What OpenRGB skips

Each time Hypercolor starts OpenRGB, it goes through its own drivers. If a driver is on and has
found at least one device that you have not disabled, OpenRGB skips everything that driver
supports, including models you have not plugged in. Everything else stays open to it, including
hardware for a driver that is on but has found nothing yet.

So connect your supported devices before you start OpenRGB. When you later plug in the first
device for a driver, restart OpenRGB so it lets go of that hardware:

```bash
hypercolor openrgb stop
hypercolor openrgb start
```

Some OpenRGB detectors, mostly for memory and motherboards, do not say which device they
match. Those stay off for a whole brand while you use Hypercolor's driver for that brand.

If a device still shows up on both sides, Hypercolor stops sending to the OpenRGB copy and
gives the reason `native driver owns this device`.

### Read the coverage table

`hypercolor devices coverage` shows one row for each device that Hypercolor, OpenRGB, or the USB
scan has found. Hardware nobody has found yet is not in it. The **Active** column says who is
sending a device colors:

| Active | Meaning |
|---|---|
| `native` | Hypercolor's own driver |
| `bridge` | OpenRGB |
| `none` | Nobody yet. A bridged device reads `none` until you add it to a layout |
| `conflict` | Both. Run `hypercolor devices discover`, and [report it](https://github.com/hyperb1iss/hypercolor/issues) if it stays |

### Hand a device to the bridge

To let OpenRGB drive something Hypercolor also supports, turn it off in Hypercolor first.
Open the device on the **Devices** page and turn off **Light this device**, or turn off its whole driver:

```bash
hypercolor config set drivers.corsair.enabled false
```

Then stop and start OpenRGB as above so it looks for that hardware, and scan:

```bash
hypercolor devices discover --target openrgb
```

Disabling one device is enough only if it was the last one using its driver. While another
device still uses that driver, OpenRGB keeps skipping everything the driver supports, so
disable the driver. Enable the device again to take it back.

## Zone sizes

A fan hub cannot tell how many LEDs you plugged into each channel, so OpenRGB reports those
channels as empty until someone sets a size. Take the channel name from
`hypercolor devices info`, then set the LED count:

```bash
hypercolor openrgb resize "Example Fan Hub" "Channel 1" 30
```

Hypercolor saves the size and applies it each time it connects. A size outside the range the
hub allows is moved to the nearest allowed value. Hypercolor can only save sizes for a
controller that reports a serial number or location.

Strimer cables show up as separate strips, so Hypercolor's strimer templates do not fit them.
Lay out each strip as its own row instead.

Keyboards that report key positions get a matching layout automatically. When the positions
are missing or unclear, the keys form one row in LED order.

## Troubleshooting

Start with these. The first checks the connection and lists every device that is held back,
and the second shows the reason for one device under **Bridge route**:

```bash
hypercolor diagnose --check openrgb
hypercolor devices info "Example Keyboard"
```

**`openrgb start` refuses.** The message says why:

| Message | Fix |
|---|---|
| Enable the OpenRGB bridge driver before starting its server | `hypercolor config set drivers.openrgb.enabled true` |
| Install OpenRGB before starting its server | `hypercolor openrgb hints` |
| OpenRGB requires host permissions | See which check failed with `hypercolor openrgb status`, then follow [Linux permissions](#linux-permissions) |
| The configured OpenRGB port belongs to another service | Something else is using port 6742. Stop it, or change `endpoints` |

If OpenRGB starts and then exits, read `logs/openrgb.log` in Hypercolor's
[data folder](@/guide/desktop-app.md#logs).

**The server runs but no devices appear.** Check that `drivers.openrgb.ownership.mode` is
`open_rgb_owned`. It starts as `disabled`, which hides every bridged device. Then scan again
with `hypercolor devices discover --target openrgb`.

**OpenRGB is open but Hypercolor cannot reach it.** Its window alone does not accept
connections. Close it and run `hypercolor openrgb start`.

**The device is listed but stays dark.** Add it to a layout first. If its output is off,
match the reason:

| Reason contains | What to do |
|---|---|
| `native driver owns this device` | Nothing. Hypercolor is driving it directly |
| `ownership is disabled` | Set `drivers.openrgb.ownership.mode` to `open_rgb_owned` |
| `not in the ownership partition` | Add the class to `allowed_detector_classes`, or use `open_rgb_owned` |
| `reserved for native Hypercolor drivers` | Remove the class from `native_claimed_detector_classes` |
| `reports zero LEDs` | Set its [zone sizes](#zone-sizes) |
| `zone shape changed` or `zone layout changed` | Scan again. For a hub, check its [zone sizes](#zone-sizes) |
| `no approved per-LED writable mode` | OpenRGB cannot set this device's LEDs one by one, so the bridge cannot drive it |
| `collides with another controller` | Two devices look identical to OpenRGB. Connect only one of them |
| `index-only identity` or `confidence is low` | OpenRGB reports no serial, location, or usable name, so Hypercolor cannot tell the device apart safely |

**Memory or motherboard lighting flickers, or shows the wrong LED count.** Another program
was using the same bus while OpenRGB was looking for devices. Close
[other RGB software](@/hardware/conflicting-software.md), then stop and start the managed
server and scan again.

**A graphics card is missing.** OpenRGB lists supported cards one by one. Ask the
[OpenRGB project](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues) to add yours.

**Devices change after OpenRGB restarts.** Hypercolor reconnects on its own and restores your
zone sizes. If something is still missing, scan again.

## Settings reference

These live in the [configuration file](@/guide/configuration.md). You can also set them with
`hypercolor config set drivers.openrgb.<key> <value>`.

```toml
[drivers.openrgb]
enabled = false
endpoints = ["127.0.0.1:6742"]          # OpenRGB servers to connect to
allow_insecure_remote = false            # required for a server on another computer
auto_connect = true
connect_timeout_ms = 750                 # each timeout accepts 1 to 10000
read_timeout_ms = 750
write_timeout_ms = 750
startup_rescan = false                   # ask OpenRGB to look for hardware again on connect
default_target_fps = 30                  # for classes without a rate of their own
teardown_policy = "restore_previous_or_leave"
detector_partition_confirmed = false     # see Ownership modes
mode_per_led_mask = 32                   # OpenRGB mode flags a usable mode must have
mode_persistent_mask = 0                 # OpenRGB mode flags that rule a mode out

[drivers.openrgb.ownership]
mode = "disabled"                        # disabled | open_rgb_owned | detector_partitioned
allowed_detector_classes = []
native_claimed_detector_classes = []
allow_low_confidence = false

[drivers.openrgb.controller_fps]
# "hid" = 60
# "bridge:openrgb:127.0.0.1:6742:serial:EXAMPLE123" = 45

[drivers.openrgb.zone_sizes]
# "bridge:openrgb:127.0.0.1:6742:serial:EXAMPLE123" = { "Channel 1" = 30 }
```

The long `bridge:openrgb:...` names are fingerprints. `hypercolor devices info` shows each
device's fingerprint under **Bridge route**.

### Ownership modes

| Mode | **Devices for OpenRGB** in Settings | Which OpenRGB devices Hypercolor uses |
|---|---|---|
| `disabled` | None yet | None |
| `open_rgb_owned` | Everything it finds | Everything Hypercolor does not already drive |
| `detector_partitioned` | Types in the settings file | Only the classes in `allowed_detector_classes` |

`open_rgb_owned` is right for almost everyone. The third mode is for an OpenRGB you run
yourself without Hypercolor's configuration folder. It, and
`native_claimed_detector_classes`, also need `detector_partition_confirmed = true`. Set that
only after you have switched off OpenRGB's detectors for the hardware Hypercolor drives.

### Detector classes and frame rate

| Class | Devices | Default rate |
|---|---|---|
| `smbus` | Motherboards, memory, graphics cards | 62 FPS |
| `hid` | Keyboards, mice, coolers, strips, and most other USB devices | `default_target_fps` |
| `virtual` | Virtual devices and lamps | `default_target_fps` |
| `unknown` | Anything OpenRGB does not classify | `default_target_fps` |

`controller_fps` overrides the rate for one device or one class. A device's own entry wins,
then its class, then the defaults above. A slow device never slows the rest of your rig.

### What happens on disconnect

`teardown_policy` decides how a device is left when Hypercolor lets go of it:

| Value | Result |
|---|---|
| `restore_previous_or_leave` | Goes back to its earlier mode, or keeps the last colors if that is unknown |
| `restore_previous_or_blackout` | Goes back to its earlier mode, or turns off if that is unknown |
| `blackout` | Turns off |
| `leave_last_frame` | Keeps the last colors |

Hypercolor never saves colors into the device's own memory.

### How devices are recognized

Hypercolor recognizes a bridged device by its serial number, or by its location when it has
no serial. Without either, it falls back to the maker, name, and LED layout, which cannot
tell two identical devices apart. When even that is missing, only OpenRGB's position in the
list is left, and output stays off unless you set `allow_low_confidence = true`. That setting
never applies to `hid` and `smbus` devices.

### OpenRGB on another computer

List more than one server in `endpoints` and set `allow_insecure_remote = true`. Each server
is a separate source, so a device that two servers report appears twice. `openrgb start` only
manages a server on this computer.

{% <callout type="danger"> %}
OpenRGB connections have no password and no encryption. Never expose port 6742 to a network
you do not trust.
{% </callout> %}

## With an AI agent

An agent connected over [MCP](@/agents/mcp-setup.md) can check all of this with the
`openrgb_status` tool and walk you through setup with the `openrgb_setup` prompt.
[Agent rig setup](@/agents/rig-setup.md) includes bridged devices when it lays out a whole PC.

## See also

- [My device isn't supported](@/hardware/unsupported-devices.md)
- [Conflicting software](@/hardware/conflicting-software.md)
- [Compatibility matrix](@/hardware/compatibility.md)
