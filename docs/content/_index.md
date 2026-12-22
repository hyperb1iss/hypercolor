+++
title = "Hypercolor"
description = "Open-source RGB lighting orchestration for Linux, Windows, and macOS. Your desk is the canvas. Effects are web pages."
template = "index.html"
sort_by = "weight"
weight = 0
+++

RGB lighting is fragmented. Vendor tools that don't talk to each other, half-working
daemons, and effects that look like they were designed in 2012. Hypercolor is the fix.

One app for every device you own. Keyboards, mice, LED strips, case fans, cooler screens, and
smart lights all run from the same engine at up to 60 fps. Effects are web pages, rendered by an
embedded [Servo](https://servo.org) browser and sampled onto your physical LED layout every
frame. It runs on Linux, Windows, and macOS.

{{< img path="img/ui/dashboard.webp" alt="The Hypercolor dashboard with a live effect preview, zone tabs, and favorites" />}}

---

## Get started

- **Installing?** The [download page](@/download.md) picks the right build for your system, and
  [quick start](@/guide/quick-start.md) gets lights moving.
- **Lights not showing up?** [Finding devices](@/guide/finding-devices.md) covers permissions and
  network pairing, and [compatibility](@/hardware/compatibility.md) says whether your hardware has
  a driver.
- **Building an effect?** [Creating effects](@/effects/creating-effects.md) starts from one HTML
  file or the TypeScript SDK.
- **Working with an AI assistant?** [Agents and MCP](@/agents/_index.md) connects Claude Code,
  Codex, Cursor, or anything else that speaks MCP.

---

## What you can do with it

**Give every part of the rig its own look.** A zone is a set of devices that share a picture. The
desk can run a slow aurora while the shelf dances to music, each with its own brightness and power
switch. [Zones](@/studio/zones.md) shows how to split a rig.

**Save looks and put them on.** A [scene](@/studio/scenes.md) covers some or all of your zones.
Take it off and whatever was underneath comes back.

**Place your lights where they really are.** In [Studio](@/studio/_index.md) you drag each output
onto a canvas, and the sampler reads the picture at every LED's position.

**React to sound, screens, and touch.** Effects can hear beats and pitch in whatever your computer
is playing, mirror your display, and respond to keys, the pointer, and touch pads. Keyboard and
pointer capture stay off until you turn them on. See [audio setup](@/guide/audio-setup.md) and
[input capture](@/guide/input-capture.md).

**Use the screens on your hardware.** Pump and fan LCDs run faces: clocks, temperatures, now
playing, or anything you can draw in HTML. [Display faces](@/effects/display-faces.md) covers
using and writing them.

**Hand it to an agent.** The daemon has a built-in [MCP server](@/agents/mcp-setup.md), off until
you enable it. Bundled skills teach an agent to control your lights, write effects while looking at
the result, and map a PC from scratch.

---

## How it works

The render pipeline runs on its own thread. On every tick:

1. Audio, screen capture, sensors, and key presses feed the running effects.
2. **SparkleFlinger**, the compositor, blends the newest frame from each effect into one RGBA
   canvas per zone. It runs on the GPU, with a CPU fallback.
3. The **spatial sampler** reads that canvas at the position of every LED.
4. Encoded frames go out to all devices in parallel over USB, SMBus, serial, or the network.

Layouts store positions as fractions of the canvas, so the same layout fits any canvas size. Canvas size and
target frame rate both change live. [Architecture](@/architecture/_index.md) goes deeper.

---

## The interfaces

{{< img path="img/ui/studio.webp" alt="Hypercolor Studio with zone tabs, the device list, and every output placed over the live effect" />}}

**Web UI.** The daemon serves it at `http://localhost:9420`. Browse effects, change controls live,
arrange zones, and manage devices. It fits a phone too, so any phone on your network can be the
remote once you [allow network access](@/guide/configuration.md).

**Desktop app.** The same interface in a window, with a tray icon, autostart, and updates. See
[desktop app](@/guide/desktop-app.md).

**Terminal.** `hypercolor tui` opens a full-color [terminal interface](@/guide/tui.md) with a live
preview.

**Command line.** Everything is scriptable, with JSON output. Try
`hypercolor effects activate "Neon City"`, then read the [CLI reference](@/api/cli.md).

---

## Sections

- [Guide](@/guide/_index.md): install, first launch, configuration, and everyday use.
- [Studio](@/studio/_index.md): scenes, zones, layers, and layouts.
- [Effects](@/effects/_index.md): the catalog, the SDK, shaders, and display faces.
- [Agents and MCP](@/agents/_index.md): connect an AI assistant and give it skills.
- [API](@/api/_index.md): REST, WebSocket, CLI, and the stability policy.
- [Hardware](@/hardware/_index.md): supported devices and a page for each driver.
- [Troubleshooting](@/troubleshooting/_index.md): when something is dark, slow, or missing.
- [Architecture](@/architecture/_index.md): how the engine is put together.
- [Contributing](@/contributing/_index.md): add an effect or a driver.
- [Theme](@/theme/_index.md): the design system behind this site.
