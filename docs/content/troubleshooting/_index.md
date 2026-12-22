+++
title = "Troubleshooting"
description = "Start from what your lights are doing, run one check, and go straight to the fix."
weight = 70
sort_by = "weight"
template = "section.html"
+++

Something is not working. Run one check, match your symptom in the tables below, and follow the link to the fix.

## Run one check first

```bash
hypercolor diagnose
```

It asks the running daemon (the background service that drives your lights) to inspect itself, and prints one row per check, marked as passed, a warning, or failed. Read the rows that did not pass:

| Row that is not passing | What it means | Go to |
|---|---|---|
| The command cannot connect | The daemon is not running, or it listens on another port | [The daemon will not start](@/troubleshooting/common-issues.md#the-daemon-will-not-start) |
| `render loop` says `state=paused` | Output is paused, stopped, or asleep with your session | [Everything is dark](@/troubleshooting/common-issues.md#everything-is-dark) |
| `competing software` | Another lighting program is running and may be holding your devices | [Conflicting software](@/hardware/conflicting-software.md) |
| `output queues` has failed | Writes to a device are failing. A mere warning is usually harmless | [One device stutters or freezes](@/troubleshooting/performance.md#one-device-stutters-or-freezes) |
| Any row in the `input` group, such as `audio` | A sound, screen, or keyboard source an effect needs is not delivering | [Audio not reacting](@/troubleshooting/audio-not-reacting.md) or [Input capture](@/guide/input-capture.md#checking-whether-it-is-working) |
| `config persistence` | Settings are not reaching the disk | [Settings do not survive a restart](@/troubleshooting/common-issues.md#settings-do-not-survive-a-restart) |
| `openrgb` | The OpenRGB bridge cannot reach its server | [OpenRGB bridge troubleshooting](@/hardware/openrgb-fallback.md#troubleshooting) |

A `servo memory` warning is not a fault. It appears on Windows, and anywhere no web-based effect has run yet.

If you only have the desktop app, open its tray menu and choose **Export Diagnostics**. It saves a zip to your Desktop with the logs and, on Windows, this same report.

## Lights are dark or missing

| What you see | Go to |
|---|---|
| Every light is off, but the app says it is running | [Everything is dark](@/troubleshooting/common-issues.md#everything-is-dark) |
| Part of the rig is dark and the rest is fine | [One zone is dark](@/troubleshooting/common-issues.md#one-zone-is-dark) |
| A new device is listed, but it stays dark | Add it to a zone: [Device assignment](@/studio/device-assignment.md) |
| A USB device is plugged in but not listed | [Devices not found](@/troubleshooting/devices-not-found.md) |
| `Permission denied` in the log for a USB device | [Devices not found](@/troubleshooting/devices-not-found.md) |
| A network light (WLED, Hue, Nanoleaf, Govee, LIFX, Twinkly, WiZ, Yeelight) is not listed | [Network discovery](@/troubleshooting/network-discovery.md) |
| No driver recognizes the device at all | [My device isn't supported](@/hardware/unsupported-devices.md) |
| A device is listed under a different name than the one on the box | [Device quirks](@/hardware/device-quirks.md) |
| Motherboard or RAM lighting is dark on Windows | [Windows hardware support](@/troubleshooting/common-issues.md#windows-motherboard-and-ram-lighting-stays-dark) |

## Lights are on but wrong

| What you see | Go to |
|---|---|
| Effects ignore the music | [Audio not reacting](@/troubleshooting/audio-not-reacting.md) |
| Effects react to your voice instead of the music | [Lights follow the room, not the music](@/troubleshooting/audio-not-reacting.md#lights-follow-the-room-not-the-music) |
| Every LED shows one flat color | [All LEDs show the same color](@/troubleshooting/studio.md#all-leds-show-the-same-color) |
| Lights stutter or lag | [Low FPS and stuttering](@/troubleshooting/performance.md) |
| An effect froze, or vanished with "crashed" | [An effect froze or crashed](@/troubleshooting/performance.md#an-effect-froze-or-crashed) |
| Your keyboard or mouse does not affect a reactive effect | [Input capture](@/guide/input-capture.md#checking-whether-it-is-working) |
| Something changed and you did not change it | [Undoing an unwanted change](@/troubleshooting/common-issues.md#undoing-an-unwanted-change) |

## The app or web UI misbehaves

| What you see | Go to |
|---|---|
| The daemon exits right after starting | [The daemon will not start](@/troubleshooting/common-issues.md#the-daemon-will-not-start) |
| Lights do not come back after a reboot (Linux) | [The service does not start on its own](@/troubleshooting/common-issues.md#the-service-does-not-start-on-its-own-linux) |
| Lights work but the preview is black | [The preview is black](@/troubleshooting/common-issues.md#the-preview-is-black-but-the-lights-work) |
| `403` with "not a name this daemon answers to" | [403 from a host name](@/troubleshooting/common-issues.md#403-not-a-name-this-daemon-answers-to) |
| Studio rejects or loses an edit | [Studio issues](@/troubleshooting/studio.md) |
| You went back to an older release and it will not start | [An older release will not start](@/troubleshooting/common-issues.md#an-older-release-will-not-start) |

If you write effects and the build is what failed, see [effect build troubleshooting](@/effects/troubleshooting.md).

## Read the log

When a check fails without an obvious cause, the log usually names it.

- **Linux service:** `hypercolor service logs --follow`
- **macOS LaunchAgent:** the same command
- **Desktop app, any platform:** tray menu, **Open Logs Folder**. The daemon writes `daemon-supervised.log` there, beside the app's own log.

The daemon logs at `info` by default. For more detail, open **Settings > Developer**, set **Log detail** to **Detailed**, restart the daemon, and reproduce the problem. Set it back to **Normal** afterwards.

## Report a bug

Save a full report while the problem is happening:

```bash
hypercolor diagnose --report hypercolor-diag.json
```

Attach it to a [GitHub issue](https://github.com/hyperb1iss/hypercolor/issues) with the first `WARN` or `ERROR` line from the log and what you were doing when it appeared. The report contains your device names and identifiers, so read it before posting it in public.
