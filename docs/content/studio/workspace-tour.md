+++
title = "Workspace tour"
description = "Every part of Studio: the scene picker, the zone tabs, the device pane, the Stage, the composition panel, undo, the keyboard shortcuts, and Studio on a phone."
weight = 20
template = "page.html"
+++

Studio shows one zone at a time. The header carries the scene picker and a tab for every zone. Below it, the device pane sits on the left and the Stage fills the center, and a panel with the zone's layers opens beside the Stage when you ask for it.

{{< img path="img/ui/ui-studio-zones.webp" alt="Studio with the zone tabs and scene picker in the header, the open zone's devices in the left pane, and its live canvas on the Stage" />}}

For what a scene, zone, layer, and layout are, start at [Studio](@/studio/_index.md).

## The header

The first row holds the page title and, at the right, the **scene picker**. It names the scene you put on last. Open it to switch scenes, start a new one, or rename and delete the ones you have. The same picker is on the Dashboard and the Effects page. See [Scenes](@/studio/scenes.md).

The second row holds the **zone tabs**, one per zone of lights. Each shows the zone's color dot, its name, and at most one status mark:

- A **warning triangle** means a layer on the zone failed to render, or the zone has no devices yet.
- A **power-off mark** means the zone is off.

Hover the tab to read which. Click a tab to open its zone, drag it to reorder, double-click it to rename, and right-click it for the zone's menu. The open tab carries a **⋯** button for the same menu, described in [Zones](@/studio/zones.md#zone-settings).

The **+** after the tabs makes a new zone. When there are more tabs than fit, the rest fold into a **more** menu, and the open tab stays in view. Screens have no tab of their own: each one lives in the zone that places it.

## The device pane

The pane answers what is in this zone, and what could be.

- **Search devices** filters the whole pane by device, brand, channel, or component name, or by the face a screen shows. The matching boxes light up on the canvas, and counts read like `3 of 19`. Press **Enter** to select what it found in the open zone.
- **The open zone** comes first, with a card for each of its devices. Devices that are placed here but not connected gather under **Offline**.
- **Other zones** lists the rest of your zones as rows. Click one to unfold its devices without leaving the tab you are on.
- **Unassigned** holds hardware that is in no zone. Its header has a menu for what that hardware shows: **Off**, **Hold last colors**, or **Follow** one of your zones.

Click a device to select its boxes on the canvas. To move devices around, see [Device assignment](@/studio/device-assignment.md).

Drag the edge between the pane and the Stage to change the pane's width. Your browser remembers it.

## The Stage

The Stage is the open zone's canvas, with the zone's layers playing under a box for each output. Drag, resize, and rotate the boxes there; the bar under the canvas edits the selected one with exact numbers. [Layouts](@/studio/layouts.md) covers the editor.

The Stage header carries, from the left:

- The **now-playing chip**, which opens the composition panel. It reads **Layers**, how many the zone has, and the name of the top one. When the zone shows a different scene from the one the picker names, the chip names that scene too.
- **Undo** and **Redo**.
- **Fit**, which scales and centers the zone's outputs to fill the canvas.

A red banner across the Stage says when a layer failed to render or its media file is missing. Open the panel to see which one.

### When a screen is selected

A screen's box shows the screen's live picture. Select it and the Stage turns to that screen:

- The chip names its face and reads **Face settings**. If the screen shows nothing, it reads **+ Face**.
- **Focus** fills the Stage with that one screen, which is the easy way to judge a round or very wide panel. Press **Escape** or click **Focus** again to go back.
- The bar under the canvas gains the screen's **mounting**, for a panel installed sideways or upside down, and a **Preview** link that opens the live face full screen in a new tab.

See [A screen's layers](@/studio/layers.md#a-screen-s-layers).

## The composition panel

Click the now-playing chip and the panel opens with the zone's layers, or with the selected screen's. On a wide window it sits to the right of the Stage. On a narrower one it docks underneath, with a divider you can drag. Either way the canvas stays live and editable while the panel is open.

Close it with its **X**, with **Escape**, or with the chip. [Layers](@/studio/layers.md) covers what is inside.

## Undo and redo

One history holds your steps in the order you made them. **Undo** covers:

- Device moves, including **+** from Unassigned and **Remove from this zone**.
- Canvas edits, including **Fit**.
- New, renamed, recolored, reordered, and deleted zones.
- A zone's power, brightness, and **React to audio**.
- Layers you added, removed, or reordered, and changes to what a layer applies to.

A drag or a held arrow key counts as one step. These are not steps, so change them back by hand: a layer's blend, opacity, transform, and effect controls, the **Unassigned** menu, and **Copy to every scene**.

The history holds your last 100 steps, and leaving Studio clears it. It goes on when you switch scenes: you can still undo changes to zones, devices, and layouts. A change to what a zone shows can be undone only while the zone still shows the scene you made it in, and Studio says so when it cannot. A deleted zone may not come back whole; [Deleting a zone](@/studio/zones.md#deleting-a-zone) says what is lost.

Deleting a zone, or moving a device that takes layers with it, also shows a bar at the bottom of the Stage with its own **Undo** for a few seconds. It is the same step as `Ctrl+Z`.

## Keyboard shortcuts

On macOS, use **Cmd** where this table says **Ctrl**.

| Keys | What they do |
| --- | --- |
| `Ctrl+Z` | Undo |
| `Ctrl+Shift+Z` or `Ctrl+Y` | Redo |
| `[` and `]` | Previous and next zone tab |
| `/` | Jump to **Search devices** |
| `Enter`, in the search | Select the matching outputs in the open zone |
| `Escape` | Clear the search, cancel a drag, leave **Focus**, step out of a selection, or close the panel |
| Arrow keys, `Home`, `End` | Move between zone tabs, with a tab focused |
| `F2` | Rename the zone, with its tab focused |
| `Shift+F10` or the menu key | Open the menu of the focused tab, device card, or channel |
| `Shift`-click a box | Add it to the selection, or take it out |
| `Alt`-click a box | Reach the box underneath |
| Double-click a box | Select the parts of that device one by one |
| Arrow keys on a slider | Change it by one step; with `Shift`, by ten |

Shortcuts stay out of the way while you type in a text field.

## Narrow windows

On a tablet, or in a window with too little room beside the canvas, the device pane moves underneath it. Open the layers and they share that row, so the canvas, the devices, and the layers stay on screen together.

The bar under the canvas gets shorter too. When it can't hold everything, the position, size, and rotation of what you selected wait behind **Arrange**.

## Studio on a phone

{{< img path="img/ui/ui-phone.webp" alt="Hypercolor on a phone: the Dashboard, and beside it Studio's summary with a zone's power switch, its effect, and the face on each of its screens" />}}

On a phone, Studio opens on a summary with a card for each zone:

- The zone's name, how many outputs it has, and its power switch.
- What it is playing, with **Change** to pick another effect. Your favorites come first.
- **Screens** it places, each with its face. Tap one to edit its layers and mounting.
- **Also playing**, for layers that apply to only some of the zone's outputs. Tap the target beside one to choose other outputs.

Screens that no zone has placed are listed under **Unassigned**. The scene picker is in the header as usual, and **Open the editor** takes you to the full workspace, where **Zone summary** brings you back. In the workspace, the device pane slides in from the left when you tap **Devices** under the header. Pick a tab or tap outside the pane to put it away.
