+++
title = "Device assignment"
description = "Put devices in zones and move them between zones by drag or menu, split a controller's channels across zones, and see where an arriving device lands."
weight = 50
+++

The device pane at the left of Studio is where devices join and leave zones. The open zone's devices come first, then your other zones, then **Unassigned**.

What moves is an **output**: one run of lights on a device, or its screen. A simple strip has one output, and a fan controller has one for each channel. An output is in one zone at a time, so putting it in a zone takes it out of the one it was in. A move holds in every scene.

{{< img path="img/ui/ui-studio-zones.webp" alt="The Studio device pane: cards for the open zone's devices, rows for the other zones, and the Unassigned section" />}}

## Adding a device to a zone

Open the zone's tab, then:

- **From Unassigned:** click **+** on the device's card.
- **From another zone:** unfold that zone under **Other zones**, click the device, and choose where it should go.
- **By dragging:** drag the card onto the canvas. It lands where you drop it.

Hypercolor finds your hardware on its own, but it never puts a device in a zone for you. A new device waits in **Unassigned** until you add it, and its lights stay dark unless you choose otherwise in the [Unassigned menu](@/studio/zones.md#the-unassigned-section). A screen that is waiting can still show a face. Click its card to open the [face's settings](@/studio/layers.md#a-screen-that-is-not-on-the-canvas) without placing it.

## Moving a device

Every drag has a menu that does the same, so you can work with a mouse, the keyboard, or a screen reader.

### By menu

Open the card's **⋯** menu and choose **Move to**. You can also right-click the card or one of its channels. The menu lists your other zones, **Unassigned**, and **A new zone**, which makes a zone named after the device and moves it in.

For a device with several channels, the menu first asks what to **Move**: **Whole device** or one channel.

### By dragging

Drag a card, a single channel, or a device listed under **Other zones**. A hint beside the pointer names what letting go will do.

| Drop it on | What happens |
| --- | --- |
| The canvas | It joins the open zone where you drop it |
| Another zone's tab | It moves to that zone |
| A tab, held for half a second | The tab opens, and you can carry on to its canvas |
| The **+** after the tabs | It gets a new zone of its own |
| A zone's row under **Other zones** | It moves to that zone |
| **Unassigned** | It leaves its zone |

You can also drag a box off the canvas onto another tab. **Escape** cancels a drag. On a touchscreen, press and hold to pick a card up.

### Splitting a controller

Move one channel instead of the whole device, and the controller is split: one fan in `Desk`, another in `Shelf`. Its card then lists only the channels in the open zone, with a line such as `2 more outputs in Shelf`. Click the line to see them.

{% <callout type="info"> %}
When you move an output, a layer that applied only to that output [moves with it](@/studio/layers.md#choosing-what-a-layer-applies-to), as long as everything the layer applied to moves together.
{% </callout> %}

## The device card

Each card names the device and shows how many lights it has and how it is connected. A screen's card shows its resolution and the face it is showing, or **Choose a face**. Click that line to pick a face or change its settings.

A device with several channels lists them underneath, each with its light count and what is plugged into it. A long list folds away behind a line that counts the outputs; click it to see them.

Click a card or a channel to select its boxes on the canvas. Point at a box on the canvas, and its card lights up.

The **eye** hides a device's boxes on the canvas, or one channel's, when a busy canvas gets in your way. The lights keep playing. Your browser remembers what you hid, for each scene and zone.

The **⋯** menu holds:

- **Identify**, which flashes the device so you can tell which one it is.
- **Add layer to this device**, for a [layer that plays there alone](@/studio/layers.md#choosing-what-a-layer-applies-to).
- **Move to**.
- **Hardware layout**, on devices that report how their own lights are arranged. It puts the boxes back in that arrangement.
- **Remove from this zone**, which sends the device to **Unassigned**.

### Offline devices

A device that is in the zone but not connected waits under **Offline** and keeps its place, so you can unplug something and plug it back in later. If it is gone for good, choose **Forget controller** from its **⋯** menu. That removes it from every layout and scene, and asks first.

## Where a device lands

Hypercolor remembers where your hardware sits, from the layout you arranged while Main was your only zone. Devices that join another zone are placed from it:

- **A zone's first devices** are scaled together to fill the canvas, so an effect covers them completely.
- **Later ones** keep their place relative to the devices already there. A fan that sits above the strip in your case lands above it on the canvas.
- **A device you drop** on the canvas lands under the pointer.

A device Hypercolor has no position for lands at a default spot; drag it where it belongs. **Fit** in the Stage header scales the whole zone to fill the canvas again. See [Layouts](@/studio/layouts.md).

## Removing a light from your only zone

While Main is your only zone, its canvas is your rig's layout. A screen you remove stays out. A light you remove comes back the next time the zone is rebuilt from that layout, which happens when you restart Hypercolor, apply a layout, or put on a scene that names one. Add a second zone, even an empty one, and a removed light stays removed. To keep a light dark instead, put it in a zone of its own and turn that zone off.

Every move is one step of [undo](@/studio/workspace-tour.md#undo-and-redo).
