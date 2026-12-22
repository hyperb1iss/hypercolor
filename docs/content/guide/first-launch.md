+++
title = "First launch"
description = "What happens the first time Hypercolor runs: app starts, daemon boots, single-instance guard, the first-run wizard, and the tray appearing."
weight = 60
+++

The first time you open Hypercolor, several things happen in quick succession. The app
shell starts, the daemon boots inside it, a single-instance guard fires, and a welcome
wizard guides you through the three setup decisions that matter most. This page walks you
through each stage so you know what to expect and can intervene if anything stalls.

---

## What "the app" actually is

Hypercolor ships as two cooperating processes: the **app** (`hypercolor-app`) and the
**daemon** (`hypercolor-daemon`). When you launch the desktop installer build, you are
launching the app, a Tauri native shell that owns the window, the system tray, and
autostart registration. The app *supervises* the daemon as a child process, starting it
automatically and keeping it running for you.

The daemon is the real engine: it runs the render loop, hosts the REST and WebSocket API
on port 9420, discovers devices, and applies effects. The app's built-in web UI connects
to the daemon at that address and is what you see in the window.

If you are running Hypercolor headless (no desktop app), you start `hypercolor-daemon`
directly, and the single-instance guard and first-run wizard are app-only features. See
[The pieces](@/guide/the-pieces.md) for the full mental model.

---

## Launch sequence

### 1. App starts

The app reads any command-line flags it was given:

- `--minimized` or `--hidden`: start with the window hidden (used by autostart).
- `--show`: if another instance is already running, bring its window to the front.
- `--quit`: if another instance is already running, tell it to exit.

On Linux, the WebKit environment is checked first; if the required environment variables
are absent the binary re-execs itself with the correct setup.

### 2. Single-instance guard

The app uses `tauri-plugin-single-instance`. If a second copy of the app launches while
one is already running, the new copy forwards its arguments to the running instance and
exits. This means:

- Launching from your application menu when the app is already in the tray brings the
  window to the front. It does not start a second daemon.
- The `--quit` flag routes through the same mechanism and gracefully stops the running
  instance.

The daemon has its own independent single-instance guard (`single_instance::SingleInstance`
keyed to `"hypercolor-daemon"` on Linux/Windows, and a lockfile under the system temp
directory on macOS). If you somehow launch `hypercolor-daemon` directly while the app's
supervised daemon is running, the second daemon prints `hypercolor-daemon is already
running; exiting` and stops immediately.

### 3. Daemon supervisor starts

Inside the app's `setup` hook, the daemon supervisor checks whether a daemon is already
answering on the API port. If one is, it reuses that instance; on Linux it will also try a
systemd user service. Otherwise it spawns the daemon child process and monitors it. The
daemon binds to `127.0.0.1:9420` by default (loopback only) and starts the render loop.
Bundle resources, including bundled effect HTML files, are unpacked to the data directory
if they have not been installed yet.

### 4. Tray icon appears

The tray icon registers immediately after the window is created. You will see the
Hypercolor mark in your notification area. The tray is live even when the window is hidden,
giving you quick access to effects, brightness, and controls without opening the full UI.

### 5. Webview window opens

The app opens a native window (default 1200×800 px, minimum 800×500 px) pointing at
`http://localhost:9420`, the daemon's embedded web UI. Links that open new pages route to
your system browser rather than opening additional in-app tabs.

---

## The first-run wizard

On a fresh install the desktop app asks the Tauri backend whether the first-run marker
file exists, and shows the **Welcome to Hypercolor** overlay before you reach the
dashboard when it does not. The check is a Tauri command, so the wizard appears only
inside the desktop app, never in a plain browser pointed at `:9420`.

The wizard is a single centered card. It names the devices found so far, points at three
things worth doing first, and holds one preference toggle. Two offers appear only when
your hardware needs them.

### What to do first

- **Pick an effect.** The main button closes the wizard and opens the effects library.
  Audio-reactive effects need a monitor source. See [Audio setup](@/guide/audio-setup.md).
- **Match your desk.** Studio is where you place devices so colors move across them the way
  they really sit.
- **Make it react.** Effects can follow your music, your screen, or your typing. Turn each
  one on in Settings.

USB devices are discovered automatically once udev rules are installed. Network devices
(WLED, Nanoleaf, Hue, Govee) are picked up via mDNS without configuration on most
networks. If a device does not appear, see [Finding devices](@/guide/finding-devices.md).

### Set up OpenRGB

This offer appears when something plugged in has no Hypercolor driver of its own. If it has
lights, [OpenRGB](@/hardware/openrgb-fallback.md) may be able to reach them. The offer's button
opens Settings → Finding devices.

### Light up your motherboard and memory (Windows only)

USB-HID and network devices work on Windows without any extra step. Motherboard and DRAM
RGB zones use the SMBus bus, which requires an additional kernel-level driver called
**PawnIO**. The wizard offers to set it up when:

- The host is Windows.
- WMI reports a motherboard vendor whose lighting may need SMBus access.
  Hypercolor drives supported ASUS Aura hardware natively. MSI, Gigabyte,
  ASRock, and other vendors may use the separately installed
  [OpenRGB bridge](@/hardware/openrgb-fallback.md).
- The SMBus broker service (`HypercolorSmBus`) is not already running.

If those conditions are not met (you are on Linux or macOS, your board is not
RGB-capable, or PawnIO is already installed), the offer does not appear.

**Set it up** closes the wizard and opens Settings → Finding devices. **Install**, under
Motherboard and memory lighting, handles PawnIO, the SMBus broker service
(`HypercolorSmBus`), and five kernel modules
(`SmbusI801.bin`, `SmbusPIIX4.bin`, `SmbusNCT6793.bin`, `IntelMSR.bin`, `AMDFamily17.bin`).
Installation requires a UAC elevation prompt (PowerShell running
`install-windows-hardware-support.ps1`).

{% <callout type="warning"> %}
If another RGB tool is running (SignalRGB, Corsair iCUE, ASUS Armoury Crate, MSI Center,
Gigabyte RGB Fusion, Razer Synapse, and others), it may already hold the SMBus or the HID
device open.
Settings → Finding devices warns about conflicting tools so you can close them before
clicking **Install**. Two RGB managers fighting for the same bus produces unpredictable
behavior.
{% </callout> %}

### Start at sign in

A toggle in the wizard card controls **autostart**. It defaults to on, since most users
who installed an RGB orchestration tool want it running with their session. The toggle
registers or removes a system-level autostart entry (LaunchAgent on macOS, the Tauri
autostart plugin mechanism on Windows and Linux). When autostart fires, the app starts
with `--minimized`, so it goes directly to the tray without opening the window.

You can change this preference at any time in Settings → Startup, sleep, and lock.

### Closing the wizard

**Pick an effect**, **Look around first**, and Escape all apply the autostart choice and
write a marker file to disk. The overlay will not appear again on subsequent launches.

The marker file lives at:

| Platform | Path |
|---|---|
| Linux | `~/.local/share/hypercolor/first-run-complete` |
| Windows | `%LOCALAPPDATA%\hypercolor\first-run-complete` |
| macOS | `~/Library/Application Support/hypercolor/first-run-complete` |

The file is empty; its presence is the entire state machine. Deleting it (or using
the **Welcome screen** row in Settings → Developer) resets the wizard so it appears on the next
launch.

---

## After the wizard

The window lands on the Hypercolor dashboard. The daemon is running, the tray is live,
and device discovery is already in progress.

On a fresh install the dashboard is already lit. The first time the daemon starts with no
saved session, scenes, or library, it loads **Hyperbloom** into the default scene with its
default controls, so the preview glows on its own and reacts to sound, and it seeds your
favorites with Hyperbloom, Borealis, Bubble Garden, Plasma Engine, and Spectral Fire. This
happens once: clear the scene or remove the favorites and they stay that way, and an
upgraded install keeps exactly what it had. From here:

- Head to **Devices** to confirm your hardware was found.
- Open **Effects** to apply your first look.
- Follow [Your first 10 minutes](@/guide/your-first-10-minutes.md) for an opinionated
  path through the most useful features.

If devices are missing, the [Finding devices](@/guide/finding-devices.md) guide covers
USB udev rules, network mDNS, and per-protocol pairing.

On macOS, Hyperbloom glows without reacting until it has something to listen to. The
default audio source never falls back to your microphone before you have granted it
access, so first boot asks for nothing unless a loopback-named device is already
installed. Choose an input under **Device** in the Audio settings, a loopback driver
such as BlackHole or Default Microphone, and macOS asks for Microphone permission then.
See [Audio setup](@/guide/audio-setup.md#macos-install-a-loopback-driver).

---

## Launching without the desktop app

If you installed the daemon only (Linux server, headless setup, or manual `just daemon`
from source), there is no wizard and no tray. The daemon starts, writes its config to
`~/.config/hypercolor/hypercolor.toml` on first run, and listens on `:9420`. It applies
the same first-run defaults, Hyperbloom in the default scene and the curated favorites,
without any help from the app. You can
reach the web UI at `http://localhost:9420` in a browser, or use the CLI or TUI:

```bash
# Check that the daemon is up
hypercolor status

# Open the terminal UI
hypercolor tui
```

See [Quick start](@/guide/quick-start.md) for the CLI-first path.
