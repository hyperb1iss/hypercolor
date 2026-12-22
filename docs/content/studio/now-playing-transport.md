+++
title = "Now playing & transport"
description = "The player at the bottom of the sidebar and on your phone: change the effect, pause everything, and set the power and brightness of one zone or the whole rig."
weight = 100
+++

The player at the bottom of the sidebar lets you pause your rig and set its brightness from any page. It appears as soon as something plays.

{{< img path="img/ui/dashboard.webp" alt="The Dashboard with the player at the bottom of the sidebar, and the live preview with its effect buttons in the center" />}}

## On every page

- **Pause all output** stops everything on your rig, in every zone. The same button then reads **Resume all output**.
- The **Brightness** slider beside it sets the brightness of the whole rig.
- The **sound button** turns audio capture on or off for the whole rig, and lights up on the beat. While audio is off, the button is there only if the effect that is playing reacts to sound.

## Change the effect

These buttons sit with the live picture, so you see what they do:

- **Previous effect** and **Next effect** step through your effects in order, and start over at the end.
- **Random effect** picks another one.

On the Dashboard and the Effects page they are on the preview. The Media, Devices, and Settings pages have no preview, so there the player shows a live thumbnail with the effect's name and the buttons beside it. Studio has none, because there you build a look instead of flipping through effects.

## With several zones

Once you have a second zone, the player gets a row for the selected zone, with two controls for that zone alone:

- The **power button** turns it on or off, and leaves the others playing.
- The **slider** dims it. The rig's slider is then labeled **All zones**, to tell the two apart. They multiply: a zone at 50% on a rig at 50% looks like a rig at 25%.

On Media, Devices, and Settings, the zone's name in that row is a menu of your zones, where one that is off is marked **(off)**. The Dashboard, the Effects page, and Studio have a tab for each zone instead, and the row follows the tab you pick. If the zone shows a different scene from the one the scene picker names, the scene follows the effect's name, as in **Breathing · Evening**.

Choosing a zone selects it everywhere: in the preview, in Studio, and as the place where the next effect you pick will play. The previous, next, and random buttons act on that zone.

While Studio is open, changes you make here can be undone there with `Ctrl+Z`. On other pages there is no undo.

A warning triangle on a zone's tab means a layer failed or the zone has no devices, and a power-off mark means the zone is off.

## With the sidebar collapsed

The button at the foot of the sidebar shrinks it to a strip of icons. The player then keeps the pause button, and on pages without a preview the previous, next, and random buttons too. Expand the sidebar to reach the sliders.

A window narrower than 1,120 pixels starts with the strip. Your browser remembers what you choose, separately for narrow and wide windows.

## On a phone

On a phone, the player is a strip above the tab bar, with buttons to pause everything and to go to the next effect. Tap the strip to open the full player:

- **Random effect**, **Previous effect**, pause, **Next effect**, and **Effect controls**, which takes you to the controls of what is playing.
- The brightness of the whole rig.
- **Zones**, when you have several, each with its own power switch. Tap one to select it.
- **Scene**, to put scenes on and take them off.

## In Studio

Studio's Stage has a now-playing chip of its own. It says how many layers the open zone has and names the top one, and clicking it opens the [layers](@/studio/layers.md).
