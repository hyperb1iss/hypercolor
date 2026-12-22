+++
title = "Now playing & transport"
description = "The player at the bottom of the sidebar and on your phone: change the effect, pause everything, and set the power and brightness of one zone or the whole rig."
weight = 100
+++

The player at the bottom of the sidebar shows what is playing and lets you steer it from any page. It appears as soon as something plays.

{{< img path="img/ui/dashboard.webp" alt="The Dashboard with the player at the bottom of the sidebar and the live preview in the center" />}}

## The buttons

- **Previous effect** and **Next effect** step through your effects in order, and start over at the end.
- **Pause all output** stops everything on your rig, in every zone. The same button then reads **Resume all output**.
- **Random effect** picks another one.
- The **slider** sets the brightness of the whole rig.

With one zone, the player also names the effect and shows a sound button, which turns audio capture on or off for the whole rig. While audio is off, the button is there only if the effect that is playing reacts to sound.

On pages without a large preview of their own, the player shows a live thumbnail too.

## With several zones

Once you have a second zone, the player gets a menu that names the selected zone and what it is playing. If the zone shows a different scene from the one the scene picker names, the scene follows the effect, as in **Breathing · Evening**. A zone that is off is marked **(off)** in the menu.

Choosing a zone there selects it everywhere: in the preview, in Studio, and as the place where the next effect you pick will play. The previous, next, and random buttons act on that zone.

Under the menu are two controls for that zone alone:

- The **power button** turns it on or off, and leaves the others playing.
- The **slider** dims it. The rig's slider is then labeled **All**, to tell the two apart. They multiply: a zone at 50% on a rig at 50% looks like a rig at 25%.

While Studio is open, changes you make here can be undone there with `Ctrl+Z`. On other pages there is no undo.

The preview on the Dashboard and the Effects page has a tab for each zone, which selects the zone in the same way. A warning triangle on a tab means a layer failed or the zone has no devices, and a power-off mark means the zone is off.

## On a phone

On a phone, the player is a strip above the tab bar, with buttons to pause everything and to go to the next effect. Tap the strip to open the full player:

- **Random effect**, **Previous effect**, pause, **Next effect**, and **Effect controls**, which takes you to the controls of what is playing.
- The brightness of the whole rig.
- **Zones**, when you have several, each with its own power switch. Tap one to select it.
- **Scene**, to put scenes on and take them off.

## In Studio

Studio's Stage has a now-playing chip of its own. It names the open zone's top layer, and clicking it opens the [layers](@/studio/layers.md).
