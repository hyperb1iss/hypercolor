+++
title = "Scenes"
description = "A scene is what your zones show. Switch, create, duplicate, rename, and delete scenes with the scene picker, and learn how the Default scene and the target zone fit together."
weight = 30
+++

A scene is what your rig shows, saved as one configuration: the layers, effects, controls, brightness, and power of each zone it covers. Your zones and the devices in them belong to the rig, so they stay put when you switch. A scene made in Studio covers every zone, and switching to it changes the whole rig in one move. The scene picker sits at the trailing edge of the page header in Studio, on the Dashboard, and on the Effects page: the same control, in the same place, behaving the same way.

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

A scene can cover a single zone. Activating it changes that zone and leaves the rest as they are, on top of whatever was on; deactivating it gives the zone back. Scenes like that are saved and activated over the [REST API](@/api/rest.md) and by agents through [MCP](@/agents/tools-reference.md), with a `zones` list.

{% <callout type="info"> %}
Zones are partitions of your rig and scenes are what they show. Hypercolor uses no smart-home vocabulary for either. See [Vocabulary and naming](@/studio/vocabulary-and-naming.md) for the locked terms.
{% </callout> %}

## The scene picker

The picker's trigger shows a **Scene** label, the active scene's name, and a chevron. Two glyphs can join them:

- A **lock** marks a snapshot-locked scene. It still activates, but it refuses layer and control edits. You can still turn a zone on or off and dim it, and applying an effect takes that zone from the scene without changing the scene.
- A **spinner** turns while a switch is in flight.

Click the trigger to open the panel:

1. **Default**, always first.
2. Every saved scene, with a check on the active one and a lock on snapshot-locked ones.
3. After a divider, the actions: **New scene**, **Rename**, and **Delete**.

{{< img path="img/ui/ui-scenes.webp" alt="The scene picker open: Default, the saved scenes, and the New scene, Rename, and Delete actions" />}}

The panel is a menu: scenes are radio items with the active one checked, and the actions sit in their own group. It works from the keyboard. The arrow keys on the trigger open it, and focus moves into the menu as it opens. The arrow keys, **Home**, and **End** move the highlight, **Enter** or **Space** chooses, and **Tab** or **Escape** closes it and returns focus to the trigger. Name entry and the delete confirmation happen inside the panel, so you never leave it mid-task.

## The Default scene

When you first run Hypercolor, you are in the **Default** scene. It is the live working state of your rig before you have saved anything, and the daemon never lists it as a saved scene. The picker still names it, as **Default**, so you always know what is on screen. **Rename** and **Delete** do not appear while it runs, because there is nothing persisted to rename or delete.

On a brand-new install the Default scene starts with Hyperbloom in its Main zone, so something is on screen before you pick an effect. From then on it holds whatever you leave in it, including nothing at all.

The **Default** row is always in the panel. Choose it to return to the Default scene from any saved scene; the daemon rebuilds the ephemeral working state, and the picker flips once it confirms the switch.

## Create a scene

Choose **New scene**, type a name, pick where it starts, and click **Create scene**:

- **Duplicate current** (the default) copies what every zone shows now. A duplicate starts editable, so you can change it right away.
- **Blank** starts a fresh scene: all your zones, with nothing in them yet.

The new scene is created and activated immediately. A few details worth knowing:

- An empty name creates nothing.
- **Cancel** or **Escape** returns to the list without creating anything.
- If a duplicate is created but cannot be made editable, it still appears in the list, and a toast explains why Studio did not switch into it.

{% <callout type="tip" title="Duplicate to make variants"> %}
Duplicating keeps every look you built. Make your daily scene once, then duplicate it into Gaming, Movie, and Off, and change only what should differ.
{% </callout> %}

## Switch scenes

Choose a different scene in the panel. The daemon activates it, and every zone it covers changes to it.

Activation is deliberately not optimistic. Because switching can change every zone at once and can fail validation on the daemon side, the picker does not flip to the new scene until the daemon confirms the switch. A spinner marks the row being switched to, and the panel closes once the switch settles. If activation fails, a toast says so and the picker stays on the scene that is genuinely active.

Switching scenes also resets Studio's undo history, because the steps it holds belong to the previous scene.

## Rename a scene

Choose **Rename**, edit the name, and click **Save name** or press Enter. **Cancel** or **Escape** backs out. Renaming to the same name, or to an empty name, changes nothing.

Rename acts on the **active** scene, so it appears only when the active scene is a saved one, never for Default. If another client switches scenes while the rename form is open, the form stands down rather than renaming whatever became active.

{% <callout type="warning"> %}
Renaming uses the same whole-document replacement contract as every stored-scene edit. The UI first reads the complete scene, changes only its name, then sends the document back with its revision as `If-Match`. If another client changes the scene before the rename lands, the daemon rejects the stale write instead of overwriting it.
{% </callout> %}

## Delete a scene

Choose **Delete**. Like rename, delete acts on the active saved scene and never appears for Default. The panel asks you to confirm, naming the scene and warning that this cannot be undone. Your zones and the devices in them are not touched: only what the scene showed in them goes. Choose **Delete scene** to remove it, or **Keep scene** to back out. A toast confirms what was deleted.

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
