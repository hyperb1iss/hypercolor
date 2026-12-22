+++
title = "Multi-zone walkthrough"
description = "Split your rig into zones step by step: start a scene, add a zone, bring devices in, give each zone its own look, and undo anything."
weight = 25
+++

In this walkthrough you split a rig so the keyboard plays one effect, the desk strips another, and everything else a third. Each step is saved as you take it, and you can undo any of them.

{% <callout type="info"> %}
A **zone** is a part of your rig, and a **scene** is what your zones show. The zones you make here stay for every scene. What you play in them is saved in the scene you start in step 1.
{% </callout> %}

## Before you start

- Add your devices to the **Main** zone, if you have not yet: click **+** on each card under **Unassigned**. See [Finding devices](@/guide/finding-devices.md) if one is missing.
- Drag them on the canvas to roughly where they sit on your desk. Zones you make later place their devices from this arrangement.

## 1. Start a scene

A scene of its own keeps the looks you have now safe.

1. Open the **scene picker** at the right of the Studio header and choose **New scene**.
2. Type a name, such as `Desk Session`.
3. Leave **Duplicate current** selected and click **Create scene**.

The header now shows `Desk Session`, and nothing on your desk has changed yet.

## 2. Add a zone

Click **+** after the tabs. A tab named **New zone** opens with its name selected. Type `Keyboard` and press **Enter**.

The zone is empty, so its canvas reads **Drag devices here, or add them from Unassigned**, and its tab shows a warning triangle until you add a device. Everything is still in Main.

## 3. Bring the keyboard in

Under **Other zones**, find the keyboard in Main and drag it onto the canvas. If you would rather not drag, click it there and choose **Keyboard** from the menu.

It arrives scaled to fill the canvas, so an effect will cover all of it. Bring in a mouse as well, and it lands beside the keyboard, as it does on your desk.

{% <callout type="tip" title="Steps 2 and 3 in one move"> %}
On the Main tab, open the keyboard's **⋯** menu and choose **Move to**, then **A new zone**. The new zone is named after the keyboard, and the name is ready to type over.
{% </callout> %}

## 4. Give it a look

Click the now-playing chip at the left of the Stage header. It reads **Layers**, then **No layers** for a new zone. In the panel that opens, click **Add layer** and pick an effect, such as Borealis. It plays under the keyboard's box and on the keyboard itself.

You can tune it right there. See [Effects and controls](@/studio/effects-and-controls.md).

## 5. Do the same for the strips

1. Click **+** again and name the zone `Desk strips`.
2. Bring the strips in. If they hang on a controller that also runs your fans, move only their channel: open the **Main** tab and drag that channel's row from the controller's card onto the **Desk strips** tab. The rest of the controller stays in Main.
3. Open the **Desk strips** tab and give it an effect.
4. Open the **Main** tab and change its effect too.

All three now play at once. Press `[` and `]` to step between the tabs.

{% <callout type="info"> %}
Every zone hears the same audio. To keep one still while the others follow the music, open its tab's menu and turn **React to audio** off.
{% </callout> %}

## 6. Tidy up

Right-click a tab, or click **⋯** on the open one, to rename the zone, give it a color, turn it off, dim it, or move it along the strip. [Zones](@/studio/zones.md#zone-settings) covers each of these.

If you took a wrong turn, press `Ctrl+Z` to step back and `Ctrl+Shift+Z` to go forward again. [Undo and redo](@/studio/workspace-tour.md#undo-and-redo) lists what it covers.

## What you have now

`Desk Session` covers all three zones, so choosing it in the scene picker brings all three looks back together. The scene you started from still has its own looks. Your devices are in their new zones in every scene, so the new zones may be dark in the older ones until you give them something to play there.

To save the look of a single zone, open its tab, choose **New scene**, and pick **Some zones**. Putting that scene on later changes only that zone. See [Which scene a zone shows](@/studio/scenes.md#which-scene-a-zone-shows).
