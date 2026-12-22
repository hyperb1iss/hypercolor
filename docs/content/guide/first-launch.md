+++
title = "First launch"
description = "What you see the first time Hypercolor runs: the welcome card, the tray icon, the effect that is already playing, and how to start without the desktop app."
weight = 60
+++

This page covers the first minute with Hypercolor: what starts, what it asks you, and what it does on its own. When you're past it, the [Quick start](@/guide/quick-start.md) takes you from there to a saved setup.

## With the desktop app

Opening Hypercolor starts two programs. The **app** is the window and the tray icon. The **daemon** is the engine behind it, which finds your devices and draws the lighting. The app starts the daemon for you, restarts it if it crashes, and uses one that is already running instead of starting a second.

Closing the window leaves both running, so your lights stay on. Click the tray icon or choose **Show Window** in its menu to bring the window back, and choose **Quit** there to stop everything. Opening Hypercolor again while it is running brings up the window you already have. [Desktop app](@/guide/desktop-app.md) covers the tray menu, logs, and the rest.

### The welcome card

On a fresh install, a **Welcome to Hypercolor** card appears over the dashboard. It names the devices it has found so far and what to do first: pick an effect, place your devices in [Studio](@/studio/_index.md) the way they sit on your desk, and turn on whatever your effects should react to.

It has one setting, **Start at sign in**. That starts on, because most people want their lights to come up with their computer. When Hypercolor starts this way, it goes straight to the tray without opening a window.

Depending on your machine, the card may also make one of these offers. Either one closes the card and opens **Settings → Finding devices**:

- **Is something still dark?** appears when something you have plugged in has no Hypercolor driver. If it has lights, [OpenRGB may be able to reach them](@/hardware/openrgb-fallback.md). Click **Set up OpenRGB**.
- **Light up your motherboard and memory** appears on Windows when your motherboard comes from a brand that often has built-in lighting and Hypercolor can't reach it yet. This lighting needs a small system driver called PawnIO, and Windows asks for administrator approval to install it. Click **Set it up**, then **Install** beside **Motherboard and memory lighting**. [Motherboard and memory lighting](@/hardware/smbus-i2c.md) explains what gets installed and which boards work. Quit other lighting software before you install it, since two programs driving the same hardware cause glitches.

**Pick an effect** closes the card and opens the Effects page. **Look around first**, or Escape, just closes it. Each of them saves your choice, and the card won't come back on its own. To see it again, click **Show again** beside **Welcome screen** under **Settings → Developer**, then restart the app. You can change **Start at sign in** later under **Settings → Startup, sleep, and lock**.

The card is part of the desktop app, so you won't see it when you open the web UI in a browser.

## Without the desktop app

On a server, over SSH, or with a command-line install, start the daemon yourself. Both commands also bring it back every time you log in.

```bash
hypercolor service enable && hypercolor service start   # Linux
brew services start hypercolor                          # Homebrew, on macOS or Linux
```

Then open [http://localhost:9420](http://localhost:9420) in a browser on the same machine, or run `hypercolor tui` for the terminal interface. By default the daemon only accepts connections from the machine it runs on. To reach it from another device, see [Configuration](@/guide/configuration.md#network).

## What Hypercolor sets up for you

The first time the daemon runs with nothing saved, it gives you something to look at:

- It loads the **Hyperbloom** effect, so the dashboard glows right away. Your devices join in once you [add them to your canvas](@/guide/quick-start.md#2-add-them-to-your-canvas).
- It fills your favorites with Hyperbloom, Borealis, Bubble Garden, Plasma Engine, and Spectral Fire.

This happens once. Change the effect, clear it, or remove the favorites, and Hypercolor leaves them the way you left them. Upgrading never touches an existing setup.

Hyperbloom also moves with sound when Hypercolor can hear what your computer is playing. On Linux and Windows that usually works without any setup. macOS needs one extra step, covered in [Audio setup](@/guide/audio-setup.md).

## If something looks wrong

- **Your devices are listed but dark.** New devices wait until you [add them to your canvas](@/guide/quick-start.md#2-add-them-to-your-canvas).
- **Your devices are missing.** See [Finding devices](@/guide/finding-devices.md).
- **The tray menu says "Hypercolor isn't responding".** The daemon is still starting. Give it a few seconds, then check [Common issues](@/troubleshooting/common-issues.md).
- **The lights flicker or ignore Hypercolor.** Another lighting program is probably running. See [Conflicting software](@/hardware/conflicting-software.md).
