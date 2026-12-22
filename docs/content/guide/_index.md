+++
title = "Guide"
description = "Install Hypercolor, light your rig for the first time, and set up sound, input, scenes, and everything else."
sort_by = "weight"
weight = 10
template = "section.html"
+++

Hypercolor runs all your RGB lighting from one place: keyboards, fans, motherboards, light strips, smart lights, and the small screens on coolers. You arrange your devices on a canvas, an effect plays across it, and every light takes the color under it. It is free and open source, and it runs on Linux, Windows, and macOS.

{{< img path="img/ui/dashboard.webp" alt="The Hypercolor dashboard with a live preview of the running effect, the scene picker, and favorite effects" />}}

## ⚡ Start here

1. **[Choose your install](@/guide/choose-your-install.md)** tells you which download fits your system. [Installation](@/guide/installation.md) has the steps.
2. **[First launch](@/guide/first-launch.md)** explains what you see the first time it runs.
3. **[Quick start](@/guide/quick-start.md)** takes you from there to a lit rig and a saved scene.

{% <callout type="warning"> %}
**Close other lighting software first.** iCUE, Armoury Crate, Razer Synapse, SignalRGB, and the openrazer daemon can hold the same devices Hypercolor needs. [Conflicting software](@/hardware/conflicting-software.md) lists what to look for.
{% </callout> %}

## Get to know it

- [The pieces](@/guide/the-pieces.md): the daemon, the app, the web UI, the terminal interface, and the command line, and which to open for what
- [What Hypercolor controls](@/guide/scope.md): the kinds of devices it drives and what it can't do yet
- [Finding devices](@/guide/finding-devices.md): scanning, USB access on Linux, and pairing network lights
- [Scenes and snapshots](@/guide/scenes-and-snapshots.md): save looks, stack them, and switch them from a timer or a smart home

## React to sound, keys, and your screen

- [Audio setup](@/guide/audio-setup.md): make effects follow your music
- [Input and screen capture](@/guide/input-capture.md): effects that respond to your keyboard and mouse or mirror your screen

## Other ways to run it

- [Desktop app](@/guide/desktop-app.md): the tray menu, starting at sign-in, logs, and diagnostics
- [The TUI](@/guide/tui.md): the full-screen terminal interface
- [Docker](@/guide/docker.md): a server that drives lights on your network
- [Linux release installs](@/guide/linux-release-installs.md): how the release installer updates and rolls back

## Look things up

- [Configuration](@/guide/configuration.md): every setting in `hypercolor.toml`
- [Changelog](@/guide/changelog.md): where release notes live and how versions work
- [Uninstall](@/guide/uninstall.md): remove Hypercolor cleanly

## Beyond this guide

- [Studio](@/studio/_index.md): zones, layers, and placing devices
- [Effects](@/effects/_index.md): the catalog, and how to write your own
- [Hardware](@/hardware/_index.md): setup for each kind of device
- [Agents](@/agents/_index.md): let an AI assistant see and control your lights
- [API](@/api/_index.md): build your own integration
- [Architecture](@/architecture/_index.md): how the engine works inside

If something isn't working, run `hypercolor diagnose` for a health check, then look through [Troubleshooting](@/troubleshooting/_index.md).
