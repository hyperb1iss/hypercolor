+++
title = "SMBus / I²C"
description = "Set up ASUS Aura motherboard, graphics card, and memory lighting on Linux and Windows: kernel modules, permissions, PawnIO, and what to do when a stick is missing."
weight = 30
+++

RGB memory, graphics cards, and many motherboards have no USB connection for their lighting. Their controllers sit on SMBus, a slow bus inside the PC, which programs reach over a protocol called I²C.

Hypercolor drives **ASUS Aura** controllers on this bus: motherboards and memory on Linux and Windows, and graphics cards on Linux. macOS has no way to reach it. For another brand's memory or motherboard lighting, use the [OpenRGB fallback](@/hardware/openrgb-fallback.md).

Some motherboards have a USB lighting controller instead, including many from ASUS. If yours is already in `hypercolor devices list`, it needs nothing from this page.

Linux needs a kernel module and a permission rule before anything shows up. Windows needs a helper service. After that, discovery is automatic.

## Linux setup

### Load the kernel modules

The `i2c-dev` module creates the `/dev/i2c-*` nodes that Hypercolor opens:

```bash
sudo modprobe i2c-dev

# Load it at every boot
echo "i2c-dev" | sudo tee /etc/modules-load.d/i2c-dev.conf

# Check that the nodes exist
ls /dev/i2c-*
```

If there are still no nodes, load your chipset's driver too: `sudo modprobe i2c-i801` on Intel, or `sudo modprobe i2c-piix4` on AMD. Add that name to the same file to keep it.

### Install the udev rules

The rule for SMBus is in `70-hypercolor.rules`, the same file USB devices use. The `.deb`, AUR, and NixOS packages install it. After the release installer, [copy it yourself](@/guide/installation.md#linux-udev-rules-usb-and-input-device-access).

The rule lets whoever is logged in at the computer, and members of the `users` group, open every `/dev/i2c-*` node. You need the group only if the daemon runs while nobody is logged in there, or if you still have the older `99-hypercolor.rules`. [Check your access](@/hardware/usb-devices.md#check-your-access) shows how to tell, and how to join.

### If the bus is blocked

On some boards the firmware reserves the SMBus controller, so the nodes exist but every access fails. Add this to your kernel command line and reboot:

```
acpi_enforce_resources=lax
```

With GRUB, add it to `GRUB_CMDLINE_LINUX_DEFAULT` in `/etc/default/grub`, then run `sudo update-grub` on Debian and Ubuntu, or `sudo grub-mkconfig -o /boot/grub/grub.cfg` on Arch.

### Scan

```bash
hypercolor devices discover --target smbus
hypercolor devices list
```

Controllers appear with their bus address, such as `ASUS Aura Motherboard (SMBus 0x40)` or `ASUS Aura DRAM (SMBus 0x71)`. Each memory stick is its own device.

## Windows setup

Windows needs the PawnIO driver and Hypercolor's SMBus service. In the desktop app, open **Settings → Finding devices**, click **Install** beside **Motherboard and memory lighting** to install or repair both, and approve the administrator prompt. Then scan as above.

If nothing shows up, run `hypercolor diagnose --check devices`. Its **smbus broker** line fails when the service is installed but not running.

## Troubleshooting

**Close other RGB software first.** SMBus has no locking between programs. If Armoury Crate, OpenRGB, or another tool writes to a controller while Hypercolor does, colors go wrong and the controller can lock up until you switch the power off. [Conflicting software](@/hardware/conflicting-software.md) covers how to stop each one. On Linux, this shows who has the bus open:

```bash
sudo fuser -v /dev/i2c-*
```

**Nothing is found (Linux).** Work down this list:

1. `ls /dev/i2c-*` lists nothing: [load the kernel modules](#load-the-kernel-modules).
2. `ls -l /dev/i2c-*` does not show `crw-rw----` and `users`: the rule is missing or has not run. Install it, then run `sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=i2c-dev`.
3. That line has no `+` after `crw-rw----`, and `id -nG` does not include `users`: [check your access](@/hardware/usb-devices.md#check-your-access).
4. All of that is right: turn on debug logging, scan again, and read the log.

   ```bash
   hypercolor config set daemon.log_level debug
   hypercolor service restart
   hypercolor devices discover --target smbus
   hypercolor service logs --lines 200
   ```

   `discovered ASUS Aura SMBus controller` means a controller answered. Set `daemon.log_level` back to `info` when you are done.

**A memory stick is missing.** Close other RGB software, shut the PC down fully, wait ten seconds, and start it again. A restart is not enough, because the memory controllers keep their addresses while they have power. Then look in the debug log for `detected ASUS Aura DRAM remap hub`. Without that hub, Hypercolor can only see sticks that already have different addresses, so it cannot tell apart two that share one.

**The controller answers but is not recognized.** Hypercolor only drives firmware it knows. Run the commands from step 4 above with `trace` in place of `debug`, and look for `ASUS Aura SMBus firmware probe rejected candidate`. If you see it, [open an issue](https://github.com/hyperb1iss/hypercolor/issues) with your exact motherboard, memory, or graphics card model and that log line.

## Reference for contributors

This section describes how the driver works. You do not need it to use your lighting. The code is in `crates/hypercolor-hal/src/drivers/asus/smbus.rs` and `crates/hypercolor-hal/src/drivers/asus/smbus_probe.rs`.

### Which addresses are probed

Hypercolor reads the PCI identity of each adapter and probes only addresses that belong on that kind of bus. Display cables, sensor hubs, and other I²C adapters are skipped.

| Controller | Addresses | Adapters |
|---|---|---|
| Motherboard | `0x40`, `0x4E`, `0x4F` | Intel and AMD chipset SMBus |
| Graphics card (Linux only) | `0x29`, `0x2A`, `0x67` | AMD (`0x1002`) and NVIDIA (`0x10DE`) graphics cards |
| Memory | The pool below, after the remap hub is programmed | Intel and AMD chipset SMBus |

At each address the probe reads the firmware name from register `0x1000`, looks it up in the table of known variants, then reads the configuration table at `0x1C00` for the LED count. An unknown name or a zero LED count rejects the address.

### The memory remap hub

Memory sticks can power up at the same address. ASUS puts a remap hub at `0x77` to separate them:

1. Check whether `0x77` answers.
2. Find which addresses in the pool are taken.
3. For each of 8 possible slots, write the slot number to register `0x80F8` and a free address, shifted left one bit, to `0x80F9`.
4. Probe the addresses that are now in use.

Without a hub, the driver probes the pool directly: `0x70` to `0x76`, `0x78` to `0x7F`, `0x4F`, `0x66`, `0x67`, and `0x39` to `0x3D`.

### The ENE protocol

Every ASUS Aura controller on SMBus uses the same indirect register access:

| SMBus register | Role |
|---|---|
| `0x00` | Address port: the 16-bit ENE register, byte-swapped |
| `0x01` | Write one byte |
| `0x03` | Write a block of up to 3 bytes |
| `0x81` | Read one byte |

The driver leaves 1 ms between operations and sends up to 60 frames per second. Colors go out in red, blue, green order, to a register that depends on the firmware:

| Firmware name | Color register | Notes |
|---|---|---|
| `LED-0116`, `AUMA0-E8K4-0101` | `0x8000` | First generation |
| `AUMA0-E6K5-0104`, `-0105`, `-0106`, `-0107`, `-1107`, `-1110`, `-1111`, `-1113` | `0x8100` | Second generation motherboards |
| `AUMA0-E6K5-0008` | `0x8100` | Second generation variant |
| `DIMM_LED-0102` | `0x8000` | Memory. Each frame ends with a write to `0x802F` |
| `AUDA0-E6K5-0101` | `0x8100` | Memory. Each frame ends with a write to `0x802F` |

Writing `0x01` to register `0x8020` puts a controller in direct mode, where it shows the colors it is sent.

## See also

- [USB devices](@/hardware/usb-devices.md): permissions for everything on USB
- [Compatibility matrix](@/hardware/compatibility.md): supported ASUS products
- [Devices not found](@/troubleshooting/devices-not-found.md): when nothing shows up
