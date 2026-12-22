+++
title = "Studio"
description = "The creative workspace: split your rig into zones, fill them with scenes, stack layers, and place every light and screen on a live canvas."
weight = 20
sort_by = "weight"
template = "section.html"
aliases = ["/studio/overview/"]
+++

Studio is where you compose what your lights and screens show. Open **Studio** in the sidebar and you land on one zone of your rig: its devices fill the pane on the left, and its canvas renders live in the center. Drag a device where it physically sits, stack effects and media on the zone, and watch your hardware follow.

{{< img path="img/ui/studio.webp" alt="The Studio workspace: the scene picker and zone tabs in the header, the device pane on the left, and the open zone's live canvas on the Stage" />}}

## The model 🔮

These words describe everything in Studio.

- **Rig**: all the hardware Hypercolor drives.
- **Zone**: a part of your rig, with its own devices and its own canvas. A new rig has one, called **Main**. Zones stay the same whichever scene is on.
- **Scene**: what your zones show. For each zone it covers, a scene holds the layers, the brightness, and whether the zone is on. Switching scenes leaves your devices where they are, unless a scene [brings back a named layout](@/studio/layouts.md#your-rig-s-layout).
- **Layer**: one thing a zone is playing, such as an effect, a video, or your captured screen. Layers stack and blend. You edit them in a panel that opens beside the canvas.
- **Layout**: where each of a zone's outputs sits on its canvas. An effect paints the canvas, and each light takes the color under it.
- **Output**: one addressable run of lights on a device, or one screen. An output is in one zone at a time, so a controller with several channels can be split across zones.
- **Face**: what a device's screen shows, such as a clock or a gauge. A screen is an output like any other, with a box on its zone's canvas, and its face is a layer that plays on that screen alone.

```text
Your rig
 └─ Zone  ── a part of the rig; one tab in Studio
     └─ Layout  ── the zone's canvas
         └─ Output ── a run of lights or a screen, placed on the canvas

Scene  ── what is on
 └─ For each zone it covers
     ├─ Layers  ── effects, faces, media, screen capture, color
     └─ Brightness and power
```

Several scenes can be on at once. Each zone shows the top scene that covers it, and taking that scene off uncovers the one beneath, down to **Default**, which is always on under the rest. See [Which scene a zone shows](@/studio/scenes.md#which-scene-a-zone-shows).

With a single zone, none of this gets in your way: there is one **Main** tab, and an effect you pick plays on every device you have added to it. The controls for choosing and dimming zones appear across the app when you add a second one.

{% <callout type="tip" title="First time here?"> %}
Hypercolor finds your hardware, and you place it. New devices wait under **Unassigned** in the device pane, dark until you click **+** on their cards to add them to the open zone.
{% </callout> %}

## Your edits save themselves

Studio has no Save button. Moving a device, dragging a box, and changing a layer are each saved as you do them. **Undo** (`Ctrl+Z`) takes back moves, canvas edits, zone changes, and added, removed, or reordered layers; [Undo and redo](@/studio/workspace-tour.md#undo-and-redo) lists what it covers.

What is on is shared by the whole app. A change made on the Dashboard, on your phone, from the command line, or by an agent shows up in Studio straight away. The tab you have open is also where effects land when you pick one anywhere else in the app.

## Start here

- [Workspace tour](@/studio/workspace-tour.md): every part of the page, the keyboard shortcuts, and Studio on a phone.
- [Multi-zone walkthrough](@/studio/multi-zone-walkthrough.md): split a rig into zones step by step, with a different look in each.

## Compose your rig

- [Scenes](@/studio/scenes.md): switch, create, rename, and delete scenes, put one on in a single zone, and take it off again.
- [Zones](@/studio/zones.md): add, name, color, turn off, dim, and delete zones, and stop one reacting to audio.
- [Device assignment](@/studio/device-assignment.md): move devices and single channels between zones.
- [Layers](@/studio/layers.md): stack and blend effects, faces, and media, and limit a layer to chosen outputs.
- [Layouts](@/studio/layouts.md): place, resize, and rotate outputs on a zone's canvas.
- [Effects and controls](@/studio/effects-and-controls.md): put an effect on a zone and tune it live.
- [Now playing and transport](@/studio/now-playing-transport.md): the player in the sidebar and on your phone.

## Under the hood

For people working on Studio or building a client:

- [Architecture](@/studio/architecture.md): how the workspace is built, and the names the interface uses.
- [Zone API and concurrency](@/studio/zone-api-and-concurrency.md): the live scene routes, revision fences, and the preview protocol.

## Related sections

To write your own effects, head to [Effects](@/effects/_index.md). When something in Studio does not behave, see [Studio troubleshooting](@/troubleshooting/studio.md).
