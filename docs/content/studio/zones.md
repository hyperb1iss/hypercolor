+++
title = "Zones"
description = "Zones are the parts of your rig, one tab each: add, name, color, turn off, dim, reorder, and delete them, stop one reacting to audio, and choose what unassigned hardware shows."
weight = 40
+++

A **zone** is a part of your rig. It has its own devices and its own canvas, and it plays its own layers, so one zone can mirror your screen while another breathes a slow gradient.

A zone stays what it is under every scene: its name, its color, its devices, where they sit, and whether it reacts to audio. Only a scene that [brings back a named layout](@/studio/layouts.md#your-rig-s-layout) can move devices. Otherwise, a [scene](@/studio/scenes.md) just decides what the zone shows.

{{< img path="img/ui/ui-studio-zones.webp" alt="Studio with a tab for each zone and a + button after them. The open zone, Theater, plays its own effect on its own canvas" />}}

## One zone or several

A new rig has one zone, **Main**. Add your devices to it from [Unassigned](#the-unassigned-section), and that is a complete setup on its own: pick an effect, and it plays on all of them.

Add a second zone when parts of your rig should do different things. From then on:

- Studio shows a tab per zone, and the device pane lists the other zones under the open one.
- The preview on the Dashboard and the Effects page gets zone tabs, and the player in the sidebar gets the selected zone's power and brightness.
- The [scene picker](@/studio/scenes.md#the-scene-picker) shows which zones each scene covers.

Main is permanent. You can rename it, recolor it, turn it off, and empty it, but not delete it.

## Adding a zone

Click **+** after the tabs. A zone named **New zone** opens with its name selected; type over it and press **Enter**.

It starts empty, with no devices and no layers, and its canvas reads **Drag devices here, or add them from Unassigned**. The device pane unfolds your other zones so you can bring devices over. See [Device assignment](@/studio/device-assignment.md).

Two shortcuts make a zone and fill it in one move: choose **Move to**, then **A new zone** from a device's menu, or drag the device onto the **+**. The zone takes the device's name until you type another.

## Zone settings

Click **⋯** on the open tab, or right-click any tab. The menu holds:

**Rename.** Double-clicking the tab works too, and so does **F2** with the tab focused. **Enter** saves the name and **Escape** cancels.

**Color.** Pick one of the swatches, a custom color, or **No color**. The color marks the zone's dot wherever the zone is listed. It never changes what your lights show.

**Power.** Turns the zone on or off. A zone that is off goes dark, its screens included, and [screens that can](@/hardware/device-quirks.md#screens-which-ones-go-fully-dark) turn their backlight off. It keeps its layers, canvas, and brightness, so turning it on brings it back as it was.

**React to audio.** On by default. Turn it off, and the effects in this zone behave as if the room were silent while the rest of your rig follows the music. It covers the faces on the zone's screens too. The setting belongs to the zone, so it holds in every scene.

**Brightness.** Dims this zone's lights only, and they follow as you drag. Zone brightness multiplies with the global brightness: at 50% in both, the zone looks like a rig at 25%. Click the percentage to type a value. Screens keep their own brightness. The item appears once you have a second zone, since a lone zone has the global slider already.

**Move left** and **Move right.** Reorder the tabs. Dragging a tab does the same.

**Delete zone.** See below.

Name, color, order, and **React to audio** are the same in every scene. Power and brightness are part of the scene the zone shows, so they can change when you switch scenes.

From the command line, `hypercolor zones list` shows your zones, and `hypercolor zones on`, `off`, and `set --brightness` control one:

```bash
hypercolor zones off Theater
hypercolor zones set Desk --brightness 40
```

## Deleting a zone

Choose **Delete zone** from the menu. An empty zone goes at once. One that holds devices, or that a saved scene has something for, asks first and tells you how many devices become unassigned and how many saved scenes lose what they show there.

Its devices go to **Unassigned**. What your scenes played on the zone's lights is removed from every scene. The faces on its screens stay in the scenes that had them, so a scene can still have something to show after its last zone is gone.

A bar at the bottom of the Stage then offers **Undo** for a few seconds, and `Ctrl+Z` works until you leave Studio or make another 100 edits. Undo brings back the zone, its name, color, place among the tabs, and its devices where they sat, except any you have put in another zone since.

{% <callout type="warning"> %}
Undo cannot bring back everything. What your other saved scenes played on the zone's lights is gone for good. The zone comes back showing the scene that is on in Main, or **Default** if that scene is locked. If it showed a different one before, its layers, brightness, and power are not restored, and Studio tells you.
{% </callout> %}

## The Unassigned section

**Unassigned**, at the bottom of the device pane, holds the hardware that is in no zone. Devices Hypercolor has just found wait here, and so do the ones you take out of a zone or leave behind when you delete one. Click **+** on a card to add the device to the open zone.

The menu in the section's header chooses what unassigned lights show:

| Option | What unassigned lights do |
| --- | --- |
| **Off** | Go dark. This is the default. |
| **Hold last colors** | Keep whatever they showed last. |
| **Follow** a zone | Show the same as the zone you choose. |

The choice belongs to the scene that is on in the Main zone. If that scene is [locked](@/studio/scenes.md#locked-scenes), the menu is off. A screen in **Unassigned** goes on showing its own face.

## When someone else is editing too

Your rig can be changed from several places at once: another browser tab, your phone, the command line, or an agent. If something changed under you, Studio does not overwrite it. It reloads and says **Scene changed elsewhere. Reloaded, try again.**, and you make your change again on what is really there. Brightness and an effect's controls are the exception: there the latest change wins.
