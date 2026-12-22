+++
title = "Low FPS and stuttering"
description = "Lights stutter, lag, or freeze. One command tells you whether the cause is your computer, one device, or one effect."
weight = 60
+++

Hypercolor draws up to 60 frames a second. When your computer cannot keep up, it steps down to 45, 30, 20, or 10 so that motion stays even, and climbs back when there is room.

## Find out which part is slow

While the lights are stuttering, run:

```bash
hypercolor status
```

Look at the `Render` lines:

```text
  Render       60.0 / 60  ████████████████████████  100%
               60fps (full) tier  ceiling 60  0 misses  184,302 frames
```

- **It says `60fps (full) tier`** (or whatever you set as **Target FPS**). Your computer keeps up. The slow part is after it: go to [One device stutters or freezes](#one-device-stutters-or-freezes).
- **It says a lower tier**, such as `30fps (medium) tier`. Your computer cannot draw everything in time: go to [The whole rig is slow](#the-whole-rig-is-slow).
- **The tier is fine but the picture has stopped.** Go to [An effect froze or crashed](#an-effect-froze-or-crashed).
- **It says `parked`.** Nothing is using the frames, so nothing is drawn. That is normal with no device connected and no preview open. If you expected lights, see [Everything is dark](@/troubleshooting/common-issues.md#everything-is-dark).

## The whole rig is slow

[Save the current look](@/agents/cli-scripting.md#put-it-back) if you want it back. Then apply a simple effect and run `hypercolor status` again after ten seconds:

```bash
hypercolor effects activate rainbow
```

This changes the primary zone. If you have more zones, repeat it for each with `--zone "<name>"`, because one heavy zone slows them all.

**It climbs back to full speed.** The effect you had is too heavy for this computer, or for this computer while it is busy. Pick a lighter one, or show the heavy effect in fewer zones: each zone with its own effect is one more picture to draw.

**It stays slow.** The computer is the limit. Check these in order:

1. **The graphics card is not being used.** Look at the `Frame` lines. If they say `cpu compose`, open **Settings > Rendering > Advanced** and set **Compositor Acceleration** to **Auto (prefer GPU)**, then restart the daemon. If it already is, this names the reason:

   ```bash
   hypercolor status -j | jq '.compositor_acceleration.fallback_reason'
   ```

   It is usually a missing or outdated graphics driver.

2. **Something else is using the machine.** A game, a video export, or a large build takes time away from Hypercolor. It recovers by itself a few seconds after the load ends.

3. **The daemon has low priority (Linux).** A daemon you start by hand inherits the priority of the terminal or script that started it. Hypercolor corrects that at startup where the system allows it, and logs `frame pacing will suffer` where it does not. Run it with `hypercolor service start` instead.

You do not need to lower **Target FPS** or the canvas resolution. Hypercolor already steps down when it has to, and a lower limit also holds it back when the computer is free.

## One device stutters or freezes

The rest of the rig is smooth. Open **Devices** in the web UI and look at the bottom of that device's card. A readout like `30/60 fps` means the device takes 30 of the 60 frames Hypercolor draws each second. Point at it to see the **Queue cap**, the most this device is meant to take.

| The card shows | What it means | Fix |
|---|---|---|
| A first number close to the queue cap | The device runs at its own full speed. Many devices take fewer than 60 frames a second, and Hypercolor skips frames for them on purpose. The readout can be red even so, because its color compares the device with the rig. | Nothing is wrong. |
| A first number well below the queue cap | The connection or the device is too slow. | See below. |
| An error count above zero | Writes to the device fail. Point at the count to read the last error. | Unplug it and plug it back in. If the errors return, see [USB devices](@/hardware/usb-devices.md#troubleshooting). |

**A USB device is slow.** It is probably sharing one connection with too much else. Plug it into a different port on the computer instead of a hub, away from other lighting controllers. On Linux, `lsusb -t` shows what shares a connection. Another lighting program writing to the same device causes this too: see [Conflicting software](@/hardware/conflicting-software.md).

**A network light is slow.** That is nearly always Wi-Fi. Move the light or the access point closer, and connect the computer by cable if you can. Smart bulbs also take far fewer updates than an LED strip, so quick effects look coarser on them however good the connection is.

**It froze and does not come back.** Its worker may have stopped:

```bash
hypercolor diagnose --check devices
```

`worker_finished` above zero on the `output queues` row means a device no longer receives frames. Unplug it and plug it back in, and [report it](@/troubleshooting/_index.md#report-a-bug) if it happens again.

A mere warning on that row is usually harmless. It appears as soon as any device skips frames, and slower devices skip them on purpose.

## An effect froze or crashed

Most effects are small web pages that run inside Hypercolor, in an embedded browser engine called Servo. When one fails, the lights hold its last picture, and the web UI shows a message with the effect's name. In **Studio**, its layer is marked **Failed**: point at the mark for the reason.

**Apply a different effect.** It replaces the settings of the one that failed, so [save the look first](@/agents/cli-scripting.md#put-it-back) if you tuned it.

- **The other effect works.** The first one is broken. This shows the errors it printed:

  ```bash
  hypercolor effects console --level error
  ```

  If it is your own effect, [read what it printed](@/effects/dev-workflow.md#read-what-your-effect-printed). If it came with Hypercolor, [report it](@/troubleshooting/_index.md#report-a-bug).

- **Every effect fails.** The browser engine itself went down. Restart the daemon with `hypercolor service restart`, or quit and reopen the desktop app. The log says `Servo runtime is unrecoverable until the daemon restarts` in this case.

- **It says it is `cooling down after repeated failures`.** The engine failed to start several times in a row, and Hypercolor waits between 30 seconds and 5 minutes before it tries again. Wait, then apply the effect again.

If you would rather have the zone go dark than hold a frozen picture, set **Settings > Rendering > Advanced > Effect Error Fallback** to **Clear failed zones**.

## Still stuttering

Save a report while it is happening and attach it to an issue, as described in [Report a bug](@/troubleshooting/_index.md#report-a-bug):

```bash
hypercolor diagnose --report hypercolor-diag.json
```

To read that report yourself, see [Debugging and diagnostics](@/contributing/debugging.md#read-the-diagnose-report). For how the frame rate steps up and down, see [effect performance](@/effects/performance.md#how-tiers-shift).
