+++
title = "Layouts"
description = "Place your lights and screens on a zone's canvas: drag, resize, rotate, align, and Fit, and why a device that is not on a canvas stays dark."
weight = 70
template = "page.html"
+++

A layout says where each of your lights sits on a zone's canvas. The zone's layers paint the canvas, and each light takes the color at its own spot. When the layout matches your desk, a wave that crosses the screen from left to right crosses your desk the same way.

A device that is not on any canvas has no spot to take a color from, so by default it stays dark. If an effect is playing and a device shows nothing, look for the device under **Unassigned** and add it to a zone. See [Device assignment](@/studio/device-assignment.md).

{{< img path="img/ui/studio-layout.webp" alt="The Stage with one output selected on the canvas, and its exact position, size, rotation, and scale in the bar underneath" />}}

In Studio, the Stage is the layout editor. Each zone has its own canvas, and only that zone's outputs are on it. A change is saved when you finish it, and it holds in every scene.

## Placing a box

- **Drag** a box to move it.
- **Drag a corner** of a selected box to resize it. Rings and fans stay round.
- **Rotate and scale** it in the bar under the canvas.
- **Fit**, in the Stage header, scales and centers the whole zone so it fills the canvas. Use it when your devices sit small in a corner and most of the effect plays where there is nothing to see it.

The preview and your lights follow as you drag.

## Say what is plugged into a controller { #controller-channels }

A fan or strip controller cannot tell what hangs on each channel, so you tell it once, before you place anything. Each box then has the right shape and number of lights.

1. Open **Devices** and click the controller. Its channels are listed in its details, beside the other devices.
2. If you don't know which channel is which, identify one and watch which part flashes.
3. Add what is plugged in, in the order it is wired. **From library** searches the parts Hypercolor knows, such as a particular fan. **Strip** takes a number of lights, and **Matrix** takes columns and rows.
4. Click **Save channel**. **Undo changes** puts the channel back as it was.

{{< img path="img/ui/ui-device-detail.webp" alt="The Devices page with a fan controller open: its first channel lists the fans plugged into it, with buttons to add a strip, a matrix, or a part from the library" />}}

A channel can only drive so many lights. If you add more than it can, the total says so and **Save channel** stays off until you remove a part or lower a count.

## The bar under the canvas

With nothing selected, the bar counts the zone's devices and outputs. If you have hidden any boxes, it says how many, and **Show all** brings them back.

Select one output and the bar shows its name and its exact placement:

| Control | What it does |
| --- | --- |
| **X** and **Y** | Position of the center, in canvas pixels, with buttons to center it across or down |
| **W** and **H** | Size in canvas pixels, with a link button that keeps the proportions |
| Rotation | A slider, and a field for exact degrees |
| Scale | Grows or shrinks the box, from 0.5 to 3 times |

After those come buttons to add a [layer for this output alone](@/studio/layers.md#choosing-what-a-layer-applies-to), move it to another zone, identify it (its lights flash), reset its placement, and remove it from the zone. A screen also has its **Mounting**, for a panel installed sideways or upside down, and a **Preview** link.

Type a number and press **Enter**, or leave the field, to apply it. In a narrow bar, click **Arrange** to see the placement controls.

## Selecting

- **Click** a box to select its device. On a crowded canvas a click takes the smallest box under the pointer.
- **Reach the ones beneath** with `Alt`-click, which steps down through the pile. Or open the list in the bar, which reads **3 stacked** or however many there are: pointing at a name lights its box, and choosing one selects that light alone.
- **`Shift`-click** adds a box to the selection, or takes it out.
- **Double-click** a device with several parts to select its parts one by one. **Escape** steps back out, and so does the button in the corner of the canvas, which names the device you are in.
- **Click empty canvas** to select nothing.

Boxes show their names when most of them have room to. On a crowded canvas they stay plain, and a caption names what you point at or select. Pointing at a box dims the rest, and selecting one opens its card in the device pane. If the canvas is still too busy, hide a device with the eye on its card.

With several outputs selected, the bar moves, rotates, and scales them as a group, and offers:

- **Align**: line up their edges or centers.
- **Distribute**: even out the gaps, with three or more selected.
- **Pack**: close the gaps.
- **Mirror**: flip the arrangement.

## Your rig's layout

While **Main** is your only zone, its canvas is your rig's layout: the record of where your hardware physically sits. Arrange it once, with everything where it really is. When you add zones later, devices joining them are [placed from it](@/studio/device-assignment.md#where-a-device-lands).

Once you have a second zone, every zone keeps its own canvas, and arranging one never moves anything on another. If you go back to Main alone, its canvas becomes the rig's layout again, just as it stands.

You can keep several named layouts and switch between them from the command line; `hypercolor layouts --help` lists the commands. Applying one rearranges Main while it is your only zone, and a device that is not in that layout goes to **Unassigned**.

Scenes can do this too. When you save what Main shows now, with **Duplicate current** in the scene picker or with `hypercolor scenes snapshot`, the scene remembers the named layout in use. Putting that scene on applies the layout again.

## If an edit cannot be saved

If the connection drops, or something else keeps changing your rig while you work, a message says the layout change is **not saved yet**. Your edit stays on the canvas and goes out again by itself when the connection is back, or with your next edit.

If two people move different things, both changes are kept. If they move the same thing, the later one wins.

Canvas edits are part of [undo and redo](@/studio/workspace-tour.md#undo-and-redo). Undoing an edit from another zone opens that zone first, so you can see what changed.
