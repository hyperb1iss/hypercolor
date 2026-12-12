+++
title = "Scenes"
description = "A scene is what your zones show. Switch, create, duplicate, rename, and delete scenes with the scene picker, put one on in a single zone, and learn how the Default scene, locks, and the target zone fit together."
weight = 30
+++

A scene is what your rig shows, saved as one configuration: the layers, effects, controls, brightness, and power of each zone it covers. Your zones and the devices in them belong to the rig, so they stay put when you switch. A scene can cover the whole rig, so switching to it changes everything in one move, or only some of your zones, so the rest stay as they are. The scene picker sits at the trailing edge of the page header in Studio, on the Dashboard, and on the Effects page: the same control, in the same place, behaving the same way.

{{< img path="img/ui/studio.webp" alt="The Studio header with the scene picker at its trailing edge" />}}

If you want the full mental model first, read the [Studio overview](@/studio/overview.md). This page covers the scene itself: the switch, create, rename, and delete cycle, the Default scene you start out in, and how the active scene connects to where effects land.

## What a scene holds

For each zone it covers, a scene holds a look:

- The zone's **layer** stack of effects, faces, media, screen capture, and color (see [Layers](@/studio/layers.md)).
- Its **brightness** and whether it is **on**.

A scene that covers the Main zone also carries the **Unassigned** policy for hardware no zone claims.

What a scene does not hold is the rig itself. Zones, their names and colors, the devices in them, and where those sit on the canvas are the same under every scene: rename a zone or move a device once, and every scene has it. See [Zones](@/studio/zones.md) and [Layouts](@/studio/layouts.md).

Because what is on is shared across the entire app, a switch made in Studio, from the dashboard, from another browser tab, or from the CLI lands everywhere at once.

Edits land as you make them. There is no separate save step: a new layer is part of the scene, and a device move or a canvas edit is part of the rig, the moment Studio confirms it.

### Scenes that cover some of your zones

A scene can cover a single zone, or a few. Putting it on changes those zones and leaves the rest as they are, so a "Movie Night" made for the Theater zone never touches your desk. Several scenes can be on at once this way, each in its own zones. Where two of them cover the same zone, the zone shows the one with the higher priority, and of two with the same priority the one you put on last. Taking that one off gives the zone back to the other.

You choose the zones when you [create a scene](#create-a-scene). With a single zone there is nothing to choose, and none of what this page says about zones shows up anywhere.

{% <callout type="info"> %}
Zones are partitions of your rig and scenes are what they show. Hypercolor uses no smart-home vocabulary for either. See [Vocabulary and naming](@/studio/vocabulary-and-naming.md) for the locked terms.
{% </callout> %}

## The scene picker

The picker's trigger shows a **Scene** label, the name of the scene you put on last, and a chevron. Two glyphs can join them:

- A **lock** means the zone you have selected shows that scene and the scene is [locked](#locked-scenes).
- A **spinner** turns while a switch is in flight.

Click the trigger to open the panel:

1. **Default**, always first.
2. Every saved scene, with a check on what is on and a lock on locked scenes.
3. After a divider, **New scene**.

Point at a saved scene, or move the keyboard highlight to it, and a pencil appears at the end of its row. It renames or deletes that scene, whether or not the scene is on.

{{< img path="img/ui/ui-scenes.webp" alt="The scene picker open: Default, the saved scenes, and New scene" />}}

Once you have a second zone, the rows say more:

- **Dots** beside a name are the zones the scene covers, in the zones' colors, when that is only part of the rig. Hover them for the names.
- **A line under the name** says where a scene is on, such as **On in Theater** or **On in every zone**. A scene beneath another one is still on in the zones the other leaves it.
- **This zone only** puts a scene on in the zone you have selected and changes no other zone, its power and brightness included. It appears on scenes that cover that zone and others. On the **Default** row it returns that one zone to Default.
- **Take off** takes a scene off and gives its zone back to what it showed before. For a scene that is on in several zones it opens a checklist, so you can take the scene off some of them and keep it on the rest. When the zone you have selected shows the scene, only that zone starts ticked. When it does not, every zone that shows the scene does. Change the ticks before you choose **Take off**. It takes off the scene you chose and no other: a zone that shows a different one by then keeps it.

A scene whose zones have all been deleted stays in the list, dimmed, with **Has nothing to show on this rig** under its name. It cannot be put on, and its pencil still deletes it.

The panel is a menu, and it works from the keyboard. The arrow keys on the trigger open it, and focus moves into the menu as it opens. The arrow keys, **Home**, and **End** move the highlight, through a row's **This zone only**, **Take off**, and pencil as well, **Enter** or **Space** chooses, and **Tab** or **Escape** closes it and returns focus to the trigger. Name entry, the zone checklists, and the delete confirmation happen inside the panel, so you never leave it mid-task. The highlight stays with what you put it on: if another client changes what is on and that choice goes away, the highlight moves to the scene's row and **Enter** does nothing until you press it again.

On a phone, the player sheet above the tab bar lists the same scenes with the same choices. Creating, renaming, and deleting stay in the page header's picker.

## The Default scene

When you first run Hypercolor, you are in the **Default** scene. It is the live working state of your rig before you have saved anything, and the daemon never lists it as a saved scene. The picker still names it, as **Default**, so you always know what is on screen. Its row has no pencil, because there is nothing saved to rename or delete.

On a brand-new install the Default scene starts with Hyperbloom in its Main zone, so something is on screen before you pick an effect. From then on it holds whatever you leave in it, including nothing at all.

The **Default** row is always in the panel. Choose it to take every saved scene off at once, however many are on. To return one zone to Default and leave the rest, select that zone and choose **This zone only** on the Default row. A scene with a priority above 50, which only the API can set, outranks Default: it keeps its zones, and nothing offers to return them.

## Locked scenes

A scene saved with `hypercolor scenes snapshot`, or through the API, is locked: it stays as it was saved. Scenes you create in the picker are not.

A lock belongs to the scene, so it holds only in the zones that show the scene. In those, you cannot change its layers or its controls: they show what the scene holds, dimmed, and hovering one says which scene is locked. **Default** in the list of presets puts controls back, so it is off as well. Everything else still works:

- Power and brightness turn as usual. The saved scene does not take them over, so putting it on again brings back what you saved.
- Picking an effect or a preset works. The scene comes off that zone, unchanged, and your effect plays there instead.
- The zone's name, color, devices, and canvas are the rig's, and no scene locks them.

When the zone you have selected shows a locked scene, the Effects page says so above the grid and offers to return that zone to Default, where everything can be edited. In Studio, the composition panel shows the lock and the scene's name beside the zone's, and says why above the layers. A screen follows the scene that gives it its face, which can be another one than its zone shows. **All screens** passes over a screen whose scene is locked. Undoing a layer change made before the scene was locked does not work either: Studio says so and takes the step out of history.

## Create a scene

Choose **New scene**, type a name, pick where it starts, and click **Create scene**:

- **Duplicate current** (the default) copies what is showing now, whichever scenes it comes from. A duplicate starts editable, so you can change it right away.
- **Blank** starts with no effects.

With more than one zone, you also choose what the scene covers:

- **Whole rig** (the default) covers every zone.
- **Some zones** opens a checklist with the zone you have selected already ticked. The scene holds only the zones you tick, and putting it on leaves the others alone. This is how you save the look of one zone under a name of its own.

The new scene is created and activated immediately. A few details worth knowing:

- An empty name, or a checklist with nothing ticked, creates nothing.
- If a zone you ticked is deleted while the form is open, the form says so and waits until you choose **Leave it out** or other zones. **Some zones** never turns into the whole rig by itself.
- **Cancel** or **Escape** returns to the list without creating anything.
- If a duplicate is created but cannot be made editable, it still appears in the list, and a toast explains why Studio did not switch into it.

{% <callout type="tip" title="Duplicate to make variants"> %}
Duplicating keeps every look you built. Make your daily scene once, then duplicate it into Gaming, Movie, and Off, and change only what should differ.
{% </callout> %}

## Switch scenes

Choose a scene in the panel. The daemon puts it on, and every zone it covers changes to it. A scene that is already on in some of its zones takes the rest of them too.

Activation is deliberately not optimistic. Because switching can change every zone at once and can fail validation on the daemon side, the picker does not flip to the new scene until the daemon confirms the switch. A spinner marks the row being switched, and the panel closes once the switch settles. If the switch fails, a toast says so and the picker stays on what is genuinely on.

Studio's undo history goes on when you switch scenes. Where zones are, what they are called, and which devices they hold can always be undone. A change to what a zone shows (a layer, its power, its brightness) can be undone while the zone still shows the scene you made it in; otherwise Studio says which scene is gone and takes the step out of history. A step that changed several zones is undone where it can be, and Studio names the zones it left alone.

## Rename a scene

Choose the pencil on the scene's row, edit the name, and click **Save name** or press Enter. **Cancel** or **Escape** backs out. Renaming to the same name, or to an empty name, changes nothing.

Any saved scene can be renamed, on or off, and renaming changes no lights. If another client deletes the scene while the form is open, the form closes.

{% <callout type="warning"> %}
Renaming uses the same whole-document replacement contract as every stored-scene edit. The UI first reads the complete scene, changes only its name, then sends the document back with its revision as `If-Match`. If another client changes the scene before the rename lands, the daemon rejects the stale write instead of overwriting it.
{% </callout> %}

## Delete a scene

Choose the pencil on the scene's row, then **Delete…**. The panel asks you to confirm, naming the scene and warning that this cannot be undone. Your zones and the devices in them are not touched: only what the scene showed in them goes. Choose **Delete scene** to remove it, or **Keep scene** to back out. A toast confirms what was deleted.

## Scenes and the target zone

Quick-applied effects land in one zone, the app's **target zone**:

- In Studio, it is the LED zone whose tab you have open.
- On the Dashboard and the Effects page, the preview's compact zone tabs choose it. They appear once the rig has more than one LED zone.

Applying an effect from the Effects page, a favorite, or the command palette lands in the target zone, and the command palette names that zone when there are several. Choosing a zone anywhere moves the preview, the controls, the presets, and the target together, and Studio opens on the same zone next time.

The target is always one LED zone; there is no "every zone" target. A screen is never a target, and a target that points at a deleted zone falls back to Main, so a quick-apply always has a defined destination. To give your whole rig one look, put it in one zone.

## Where scenes live in the bigger picture

{% <mermaid> %}
graph TD
    R[Your rig] --> Z1[Zone: devices and layout]
    R --> Z2[Zone: devices and layout]
    S[Scene] --> L1[Look: layers, brightness, power]
    S --> L2[Look: layers, brightness, power]
    L1 -. shows in .-> Z1
    L2 -. shows in .-> Z2
{% </mermaid> %}

For the engine and concurrency story behind scene and zone mutations, see [Studio architecture](@/studio/architecture.md) and [Zone API and concurrency](@/studio/zone-api-and-concurrency.md). For the REST surface itself, see the [API reference](@/api/rest.md).
