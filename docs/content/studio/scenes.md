+++
title = "Scenes"
description = "A scene is what your zones show. Switch, create, rename, and delete scenes with the scene picker, put one on in a single zone, take it off again, and learn what a locked scene allows."
weight = 30
+++

A scene is what your zones show, saved under a name. For each zone it covers, it holds:

- The zone's [layers](@/studio/layers.md), with their effects, media, and settings, and the faces on the screens the zone places.
- The zone's **brightness**, and whether the zone is **on**.

A scene that covers the Main zone also holds what [unassigned hardware](@/studio/zones.md#the-unassigned-section) shows.

Zones, their names and colors, the devices in them, and where those sit on the canvas belong to your rig, not to a scene. Rename a zone or move a device once, and it is true in every scene. The one exception is a scene that [brings back a named layout](@/studio/layouts.md#your-rig-s-layout).

There is nothing to save as you go. A layer you add or a slider you move is part of the scene straight away.

## Which scene a zone shows

A scene can cover your whole rig, or only some of your zones. Putting one on changes the zones it covers and leaves the rest as they are, so a "Movie Night" made for the Theater zone never touches your desk. Several scenes can be on at once this way.

Where two scenes cover the same zone, the one you put on last is on top, and the zone shows that one. The other is still on underneath. Taking the top scene off a zone uncovers the next one that covers it, all the way down to **Default**, which is always on beneath the rest and covers every zone.

A screen follows the scene of the zone it is in, or of Main while it is in **Unassigned**. There is one exception. A scene keeps a face you gave the screen while it was unassigned, or before its zone was deleted. If you put that scene on last, the screen shows that face, even in a zone the scene does not cover. When a screen shows another scene than the one in the picker, select it, and the composition panel names the scene you are editing.

{% <callout type="info"> %}
Scenes also have a priority, and a higher priority goes on top whatever the order. Every scene you make in Hypercolor gets the same one, so in practice the latest wins. Only the REST API can set another.
{% </callout> %}

## The scene picker

The picker sits at the right of the page header in Studio, on the Dashboard, and on the Effects page. It shows the name of the scene you put on last. A lock beside the name means the selected zone shows that scene and the scene is [locked](#locked-scenes).

{{< img path="img/ui/ui-scenes.webp" alt="The scene picker open on the Dashboard, listing Default, the saved scenes with one that is on in every zone, and New scene" />}}

Open it to see **Default** first, then your saved scenes, then **New scene**. A check marks what is on. Choose a scene to put it on in every zone it covers. The picker waits for Hypercolor to confirm the switch before it shows the new name, and if the switch fails, a message says so and nothing changes.

Once you have a second zone, each row says more:

- **Colored dots** are the zones a scene covers, when that is not all of them. Hover them for the names.
- **A line under the name** says where the scene is on, such as **On in Theater** or **On in every zone**.
- **This zone only** puts the scene on in the zone you have selected and leaves the others alone. On the **Default** row, it returns that one zone to Default.
- **Take off** takes the scene off and uncovers what is beneath it. A scene that is on in several zones opens a checklist first, so you can keep it on in some of them.

A scene with nothing left to show, because its zones were deleted and it holds no face for any screen, stays in the list as **Has nothing to show on this rig**. You cannot put it on, but you can still delete it.

The picker works from the keyboard: the arrow keys open it and move through the rows and their buttons, **Enter** chooses, and **Escape** closes it. On a phone, the player lists the same scenes under **Scene**.

## The Default scene

**Default** is what your rig shows when no saved scene is on. On a new install it plays Hyperbloom, so your first devices light up as soon as you add them to a zone. After that it holds whatever you leave in it.

Choose **Default** in the picker to take every saved scene off at once. A scene given a higher priority through the API is the exception: it stays on. You cannot rename or delete Default.

## Create a scene

Choose **New scene**, type a name, choose where it starts, and click **Create scene**:

- **Duplicate current** copies what your zones show now, whichever scenes that comes from.
- **Blank** starts with nothing playing.

With more than one zone, also choose what it covers:

- **Whole rig** covers every zone.
- **Some zones** opens a checklist, with the selected zone already ticked. Use this to save the look of one zone under a name of its own.

The new scene goes on as soon as it is created.

{% <callout type="tip" title="Duplicate to make variants"> %}
Build your everyday scene once, then duplicate it for gaming or a movie and change only what should differ.
{% </callout> %}

To save scenes from the command line, or put one on from a script, see [Scenes and snapshots](@/guide/scenes-and-snapshots.md).

## Rename or delete a scene

Point at a scene in the picker and click the pencil on its row. Type a new name and click **Save name**, or choose **Delete**. You can do either whether or not the scene is on.

Deleting asks first, and it cannot be undone. The scene's layers go with it. Your zones and the devices in them stay.

## Locked scenes

A scene saved with `hypercolor scenes snapshot` is locked, so it stays exactly as you saved it. Scenes you create in the picker are not locked.

A lock applies in the zones and on the screens that show the scene. There, you cannot change its layers or its controls, and pointing at one says which scene is locked. What unassigned hardware shows is held too, while the Main zone shows the scene. Everything else still works:

- **Power and brightness** change as usual. The saved scene does not take them over, so putting it on again brings back what you saved.
- **Picking an effect or a preset** works. The scene comes off that zone, unchanged, and your effect plays there instead. **Default** in the preset menu is the exception: it resets the controls, so the lock blocks it.
- **The zone itself** (its name, color, devices, canvas, and whether it reacts to audio) is never locked.

When the selected zone shows a locked scene, the Effects page says so and offers to return the zone to Default, where you can edit everything. In Studio, the composition panel shows the lock beside the scene's name.

## Where a picked effect lands

An effect you pick on the Effects page, from your favorites, or in the command palette goes to one zone, the selected one. In Studio that is the open tab. On the Dashboard and the Effects page, choose it with the zone tabs over the preview, and on Media, Devices, and Settings with the zone menu in the sidebar's player. They all move together.

A picked effect never lands on several zones at once. To give your whole rig one look, keep it in one zone.
