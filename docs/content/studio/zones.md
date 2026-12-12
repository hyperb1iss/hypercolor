+++
title = "Zones"
description = "Zones are partitions of your rig, one tab each: add, rename, color, turn on or off, dim, reorder, and delete them, plus the Main zone and the Unassigned section."
weight = 40
+++

A **zone** is a partition of your rig. Each zone claims its own device outputs and has its own canvas, and it shows its own layer stack, so it lights its slice of the rig independently. Your rig can be a single zone covering everything, or several zones that each drive a different slice of your hardware with a different look.

A zone stays what it is under every scene: its name, its color, its devices, and where they sit on its canvas. A [scene](@/studio/scenes.md) decides what it shows.

Every LED zone is a tab in the Studio header, in the zone order. The tab you open is the zone the device pane, the Stage, and the composition panel describe. This page covers the zone lifecycle (add, rename, recolor, turn on or off, dim, reorder, delete), the permanent **Main** zone, and the **Unassigned** section for hardware no zone has claimed.

{{< img path="img/ui/studio.webp" alt="The Studio zone tab strip with the Main tab open and a + after the tabs" />}}

{% <callout type="info"> %}
Zones split your rig into independently lit parts, and scenes fill them. Switching scenes changes what your zones show. It never changes which zones you have or what is in them.
{% </callout> %}

## One zone or several

Every rig starts with one zone, **Main**, which covers your LED hardware. That is a complete, useful setup on its own: pick an effect, and it plays across everything.

A single-zone rig keeps zones out of the way. Studio shows one **Main** tab with a **+** after it, and no other page shows a zone selector at all. The **Unassigned** section appears in the device pane only when some hardware is actually unclaimed.

Your rig becomes **multi-zone** the moment you add a second LED zone, in every scene at once. Then:

- The tab strip shows a tab per zone, and the device pane lists the other zones under the open one.
- The **Unassigned** section stays in the pane even when empty, as a place to move devices out to.
- The scene picker shows which zones each scene covers and where it is on, and can put a scene on in one zone or take it off some.
- The Dashboard and Effects previews grow compact zone tabs, the sidebar's Now Playing panel shows a zone card with the selected zone's power and brightness, and the command palette names the zone an apply lands in.

This progressive split keeps the simple case simple. You meet the multi-zone surfaces once you have more than one zone to compose.

## The Main zone

The Main zone is the rig's **primary** zone, and it is permanent. You can rename it, recolor it, turn it on or off, reorder it, and move devices in and out of it, but you cannot delete it: its **Delete zone** menu item is disabled. There is always one Main zone, so there is always a home for your lights.

A new rig names it **Main**. A primary zone with a blank name, or with a name older versions seeded ("Primary" or "Default zone"), shows as **Main** too. Rename it and your name takes over immediately.

{% <callout type="tip"> %}
While Main is your only LED zone, its canvas is your rig's layout: moving a device there, adding one, or removing a screen updates the active named layout. A light you remove stays in that layout and returns the next time the layout is applied. Once there is a second LED zone, every zone keeps its own canvas and the named layout is left alone. See [Layouts](@/studio/layouts.md#where-a-canvas-edit-lands).
{% </callout> %}

## Adding a zone

Click **+** after the tabs. Studio creates a zone named **New zone** (or **New zone 2** and up when that name is taken), opens its tab, and selects the name so you can type over it. Type a name and press **Enter**. Press **Escape** to keep the default name.

```text
● Main   ● Desk strips   ┊  ▢ Screens 2   +
                                          └─ click: a "New zone" tab opens, name selected
```

A new zone starts empty: no devices, no layers. Its canvas reads **Drag devices here, or add them from Unassigned**, and the device pane expands every other zone's row so the devices you might bring in are in view. Those rows fold up again once the zone has its first device or you leave its tab. Bring hardware in from the [device pane](@/studio/device-assignment.md); the first devices you add are placed from your rig and fitted to the canvas.

Two other routes make a zone and fill it in one move:

- A device card's **Move to** menu ends with **A new zone**. It creates a zone named after the device, moves the device in, and opens the tab with the name ready to type over.
- Dragging a device from the pane onto **+** does the same thing.

Making a zone is one step in Studio's undo history, and so is making one from a device, move included. `Ctrl+Z` removes the new zone again and puts back any device it took in. If the zone has gained devices or layers since, undo keeps it, says "Kept" and the zone's name, and carries on past that step.

The **+** button and the **A new zone** item appear only once the daemon reports it can create zones, so on a freshly started daemon they may take a moment to show up.

## Zone settings: rename, color, power, brightness, reorder

Every zone's settings live on its tab. Open the zone menu with the **⋯** button on the open tab, by right-clicking any tab, or with **Shift+F10** on a focused tab. The menu offers **Rename**, **Color**, **Power**, **Brightness** (once there is a second LED zone), **Move left**, **Move right**, and **Delete zone**. The Main zone has the same menu, so you can rename or recolor it even when it is your only zone.

Name, color, and order are the zone's own and the same in every scene. Power and brightness are part of what is on: switch scenes and they follow the new one. Under a [locked scene](@/studio/scenes.md#locked-scenes) they still turn, without being saved into it.

**Rename.** Choose **Rename**, double-click the tab, or press **F2** on a focused tab, and the tab becomes a text field. Press **Enter** or click away to commit, **Escape** to cancel. A blank or unchanged name is ignored rather than saved.

**Color.** **Color** opens a row of eight identity swatches (Purple, Cyan, Coral, Green, Yellow, Blue, Orange, and Red), a custom color picker, and **No color**. The color tints the zone's dot on its tab, in the device pane, in the preview's zone tabs, and on its Now Playing row in the sidebar. It is an identity cue for the zone, not a lighting color, so it never changes what your LEDs display.

**Power.** **Power** shows **On** or **Off**, and choosing it switches the zone to the other. A zone that is off stops driving its devices but keeps its layers, canvas, color, and brightness, so turning it on brings it back exactly as it was. Its tab shows a power-off glyph, and its row under **Other zones** is dimmed. The power button in the sidebar's Now Playing panel flips the same switch; while Studio is open that is an undo step too.

**Brightness.** **Brightness** shows the zone's percent and opens a slider inside the menu. It dims only the LEDs this zone owns, and they follow as you drag. Zone brightness multiplies with global brightness: a zone at 50% while the whole rig is at 50% looks like a rig at 25%. Screens keep their own display brightness. The item appears with the second LED zone, because a lone zone has the global slider already.

Click the percent beside the slider to type a value, or double-click the slider to return to 100%. One drag is one undo step however far it travels, and so is one held arrow key. The sidebar's Now Playing panel has the same slider for the selected zone.

**Reorder.** **Move left** and **Move right** step the zone one tab over; dragging a tab along the strip drops it anywhere. Tab order is the zone order, which the preview's zone tabs and the sidebar rows follow too.

Every rename, recolor, power change, brightness change, and reorder made in Studio is one step in the undo history, so `Ctrl+Z` takes it back and `Ctrl+Shift+Z` puts it back, in order with your device moves and canvas edits.

{{< img path="img/ui/ui-studio-zones.webp" alt="The zone menu open on a Studio tab: Rename, Color, Pause zone, Move left, Move right, Delete zone" />}}

**Brightness over the API.** The slider sets the zone's `brightness`, a multiplier clamped to `0.0`-`1.0` that you can also set with `PATCH /api/v1/scene/zones/{zone}`. It dims on the same curve as the global brightness, so with global brightness at `1.0`, a zone at `0.5` looks exactly like the whole rig at `0.5`. See [zone API and concurrency](@/studio/zone-api-and-concurrency.md) for the route and its revision guard.

## Deleting a zone

Choose **Delete zone** from the zone menu. The Main zone and the last LED zone cannot be deleted; for those the item is disabled and carries the reason, such as "The main zone can't be deleted".

A zone with nothing to lose deletes immediately. One that holds devices, or that a saved scene has something for, asks first: the dialog names the zone, how many devices become unassigned, and how many saved scenes lose what they show there, and offers **Keep zone** and **Delete zone**. If that has grown by the time you choose **Delete zone**, because a scene was saved meanwhile, it asks again with the new count. **Keep zone** has focus, and **Escape** or a click outside the dialog also keeps the zone.

Either way, a bar at the bottom of the Stage then reads **Deleted** and the zone's name, with an **Undo** button, for eight seconds. The delete is also one step in the undo history, so `Ctrl+Z` works the same way after the bar has gone. The two share one record: whichever you use restores the zone, and the zone never comes back twice.

Undo rebuilds the zone: its name, color, layers, brightness, whether it was on, its position among the tabs, and the devices it held, back where they sat on its canvas. A device you moved somewhere else in the meantime stays where you put it. When the deleted zone was open, the tab to its left (or, for the first tab, its right) opens in its place.

{% <callout type="warning"> %}
Deleting a zone releases its devices to Unassigned and removes it from every scene, saved ones included, along with what each of them showed in it. Undo brings the zone, its devices, and what it showed on screen back; what other saved scenes showed in it is gone. A rebuilt zone shows the scene that is on in the Main zone. If the deleted one showed another, its devices come back, but its layers, its brightness, and whether it was off do not, and Studio says so. Once you leave Studio the undo history is gone, so a delete is final from then on. The physical devices are never touched.
{% </callout> %}

## The Unassigned section

The **Unassigned** section at the bottom of the device pane collects every device that no zone has claimed. It is not a zone: it has no tab, no layer stack, and no canvas. It answers one question: what should hardware do when it belongs to no zone?

### Unassigned policy

The section header carries the policy of the scene that is on in the Main zone, for unclaimed outputs, as a compact select. Its options list in full, however long the zone names, and the select is disabled for a moment while another Studio write runs. Changing it is not an undo step.

| Option | What it does |
| --- | --- |
| **Off** | Unclaimed outputs go dark. |
| **Hold last colors** | They keep whatever they were last showing. |
| **Follow** a zone | They mirror the zone you choose, so they share that zone's look. |

The select lists one **Follow** option per LED zone, Main included.

The policy is editable only when the daemon advertises the `scene-unassigned-behavior-write` capability. When it does not, the header shows the current policy in plain words as a read-only label.

{{< img path="img/ui/studio.webp" alt="The Unassigned section of the Studio device pane, with its policy select set to Off" />}}

The cleanest fix for unclaimed hardware is usually to assign it. Each Unassigned card has a **+** that adds the device to the open tab's zone, and you can also drag a card onto a canvas, a tab, or a zone row. See [device assignment](@/studio/device-assignment.md) for every route.

## How zone edits stay safe under concurrent changes

Studio shares one active scene across every client, the CLI, and the MCP server. Two people, or you and an agent, can be editing the same scene at once. To keep edits from clobbering each other, zone changes carry the scene's current revision as a precondition.

If the scene changed somewhere else between when you loaded it and when your edit went out, your edit does not silently overwrite the newer state. Studio reloads the scene, shows a "Scene changed elsewhere. Reloaded, try again." toast, and lets you reapply your change against the fresh state. This applies to adding, renaming, recoloring, turning on or off, reordering, and deleting a zone, and to the Unassigned policy. A brightness drag is the exception: it carries no revision, so the newest value wins, the way it does for an effect's sliders.

The full revision model, REST routes, and stale-retry semantics live in [zone API and concurrency](@/studio/zone-api-and-concurrency.md).

## Where to go next

- [Device assignment](@/studio/device-assignment.md) brings hardware into your zones and splits outputs across them.
- [Layouts](@/studio/layouts.md) arranges each zone's devices on its own canvas.
- [Layers](@/studio/layers.md) stacks effects, media, and faces on a zone.
- [Multi-zone walkthrough](@/studio/multi-zone-walkthrough.md) splits a rig into zones step by step.
