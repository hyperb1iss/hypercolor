+++
title = "Quick start"
description = "Go from a fresh install to your first lit scene: see your devices, apply an effect, tune it, split the rig into zones, and save the result."
weight = 70
aliases = ["/guide/your-first-10-minutes/", "/guide/first-session/"]
+++

This walkthrough takes you from a fresh install to a lighting setup you can save and come back to. You need Hypercolor [installed](@/guide/installation.md). You don't need any RGB hardware to follow along, because the web UI shows a live preview of everything the engine draws.

You can do nearly all of it in the web UI, and most steps have a terminal command too. Both talk to the same **daemon**, the background program that finds your devices and renders the lighting, so you can switch whenever you want. With the Windows or macOS desktop app, stay in the web UI or [find the command first](@/agents/cli-scripting.md#find-the-command), because the app doesn't add `hypercolor` to your terminal.

## Before you start

**Close other lighting software.** iCUE, Armoury Crate, Razer Synapse, SignalRGB, and the openrazer daemon can hold the same USB devices Hypercolor needs, and a device can only take orders from one of them. The Devices page warns you when it spots one, and so does `hypercolor diagnose`. OpenRGB is a special case that can run alongside Hypercolor. [Conflicting software](@/hardware/conflicting-software.md) has the details.

**Open the web UI.** Use the desktop app window, or visit [http://localhost:9420](http://localhost:9420) in a browser on the same machine. If the page loads, the daemon is running and you're ready. If it doesn't, open the desktop app, which starts the daemon, or [start it yourself](@/guide/first-launch.md#without-the-desktop-app). [Common issues](@/troubleshooting/common-issues.md) covers what else can be wrong.

{{< img path="img/ui/dashboard.webp" alt="The Hypercolor dashboard with the live preview of the running effect, the scene picker, and favorite effects" />}}

On a brand new install the dashboard is already glowing. Hypercolor loads an effect called Hyperbloom the first time it runs, so there is something to look at right away.

## 1. See your devices

Open **Devices** in the sidebar, or list them from a terminal:

```bash
hypercolor devices list
```

USB devices show up on their own when the daemon starts and when you plug them in. Most network lights are found on their own too, though some, such as Philips Hue and Nanoleaf, have to be paired first. If something is missing, scan again:

```bash
hypercolor devices discover
```

To find out which physical device an entry belongs to, make it flash. Use the full device name as it appears in the list, or its ID:

```bash
hypercolor devices identify "Desk Keyboard"
```

Still missing something? [Finding devices](@/guide/finding-devices.md) walks through USB permissions, pairing, and network lights.

## 2. Add them to your canvas

Hypercolor finds your hardware, and you decide where it goes. Until you do, a new device stays dark.

Open **Studio**. New devices wait under **Unassigned** in the panel on the left. Click **+** on a card to add that device, and it lights up with whatever is playing.

The picture in the middle is the **canvas**. Effects are drawn there many times a second, and each device takes its colors from the part it sits on. Drag every device to where it is in real life, and a wave that moves left to right on screen moves left to right across your gear. You can resize and rotate them too. There is no save button, because every change is saved as you make it.

A fan or strip controller can't tell what is plugged into it. If you have one, [set up its channels](@/studio/layouts.md#controller-channels) before you place it.

{{< img path="img/ui/studio.webp" alt="Studio with the device list on the left and every output placed over the live effect on the canvas" />}}

[Device assignment](@/studio/device-assignment.md) and [Layouts](@/studio/layouts.md) go deeper. This step needs the web UI; everything after it works from a terminal too.

## 3. Apply an effect

Open **Effects**, browse or search, and click one to run it. From a terminal:

```bash
hypercolor effects list
hypercolor effects list --search aurora
hypercolor effects list --category ambient
hypercolor effects list --audio

hypercolor effects activate borealis
```

Capital letters, spaces, and punctuation don't matter in an effect name, so `"Audio Pulse"` and `audio-pulse` are the same effect. You do need the whole name.

A few to try first:

- **Borealis** is a slow aurora, good for a calm background.
- **Audio Pulse** blooms and throws rings with the beat of whatever is playing.
- **Digital Rain** is falling code.
- **Color Wave** sweeps color across the whole rig.
- **Breathing** is a gentle fade for focus time.

If an audio effect sits still while music plays, [Audio setup](@/guide/audio-setup.md) gets sound into Hypercolor.

## 4. Make it yours

Most effects have controls such as speed, palette, and glow. In the web UI they appear beside the preview, and every change shows up as you make it.

{{< img path="img/ui/ui-effect-controls.webp" alt="The Effects page with Bubble Garden running: the effect cards on the left, the live preview at the top right, and its color, theme, and speed controls below" />}}

From a terminal, change controls on the running effect with `effects patch`:

```bash
hypercolor effects patch --param palette=Ice --param speed=3
hypercolor effects reset
```

Each effect has its own controls and its own ranges. Borealis speed runs from 1 to 10, for example, while Audio Pulse uses 0 to 100. Values outside the range are moved to the nearest end. To see the control names for an effect, with their defaults and limits:

```bash
hypercolor effects info borealis --json
```

Brightness is separate from the effect and applies on top of it:

```bash
hypercolor brightness set 70
hypercolor brightness get
```

## 5. Give parts of the rig their own look

A **zone** is a group of devices that shows one thing at a time. You start with a single zone called Main. In Studio, use the **+** beside the zone tabs to add another, then move devices into it from the panel on the left.

Now the desk can run one effect while the shelves run another. In a terminal, name the zone you mean:

```bash
hypercolor zones list
hypercolor effects activate lava-lamp --zone "Shelves"
hypercolor brightness set 40 --zone "Shelves"
hypercolor zones off "Shelves"
```

Without `--zone`, effects go to your main zone and brightness applies to the whole rig. [Studio zones](@/studio/zones.md) covers everything you can do with them.

## 6. Save it as a scene

A **scene** remembers what your zones are showing: effects, control settings, and each zone's brightness and power. Save what you have now:

```bash
hypercolor scenes snapshot "Evening"
```

A snapshot is a locked copy, so it always comes back the same way. Change the lights as much as you like, then bring it back or take it off again:

```bash
hypercolor scenes activate "Evening"
hypercolor scenes deactivate
```

In the web UI, the scene picker at the top of Dashboard, Effects, and Studio does the same job, and scenes you create there stay editable. When the daemon restarts, it puts back the scenes that were on. [Scenes and snapshots](@/guide/scenes-and-snapshots.md) explains how scenes stack and how to switch them from a timer or a smart home.

## 7. Try the terminal interface

If you live in a terminal, or you are connected over SSH, there is a full-screen interface with the same preview, effects, and controls:

```bash
hypercolor tui
```

Press `?` for the keys and `q` to leave. [The TUI](@/guide/tui.md) has the full tour.

## Turning it all off

```bash
hypercolor effects stop        # clear every zone
hypercolor effects pause       # turn the output off and keep the effects
hypercolor effects resume      # turn the output back on
```

## No hardware yet? { #no-hardware-use-the-simulator }

Everything above works without a single light, because the previews in the web UI and the terminal interface come straight from the engine. If you want a device to point at, such as a small screen for trying [display faces](@/effects/display-faces.md), create a simulated one:

```bash
curl -s -X POST http://localhost:9420/api/v1/simulators/displays \
  -H "Content-Type: application/json" \
  -d '{"name": "Test Screen", "width": 480, "height": 480, "circular": true}'
```

It shows up in the device list like any other screen, and it is still there after a restart. The response includes an `id`, which you can use to save the picture it is showing or to remove it:

```bash
curl -s http://localhost:9420/api/v1/simulators/displays/<id>/frame --output frame.jpg
curl -s -X DELETE http://localhost:9420/api/v1/simulators/displays/<id>
```

## Where to go next

- [Studio](@/studio/_index.md): zones, layers, and placement in depth
- [Audio setup](@/guide/audio-setup.md): make effects react to your music
- [Input and screen capture](@/guide/input-capture.md): effects that respond to your keys or mirror your screen
- [Effect catalog](@/effects/catalog.md): every effect that ships with Hypercolor
- [Creating effects](@/effects/creating-effects.md): write your own
- [Configuration](@/guide/configuration.md): frame rate, canvas size, network access, and the rest
- [CLI reference](@/api/cli.md): every command and flag
