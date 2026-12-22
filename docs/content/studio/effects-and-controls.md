+++
title = "Effects & controls"
description = "Put an effect on a zone, add one as a layer instead, tune its controls live, play media, and adjust screen capture for effects that follow your screen."
weight = 80
template = "page.html"
+++

There are two ways to play an effect on a zone. Pick it from the **Effects** page to replace what the zone is playing, or add it in Studio as a [layer](@/studio/layers.md) over what is there.

## From the Effects page

Click an effect, and it plays on the zone you have selected. Favorites and the command palette do the same.

{{< img path="img/ui/ui-effect-controls.webp" alt="The Effects page: effect cards under a row of categories, and at the right the live preview with its zone tabs, the preset menu, and the effect's controls" />}}

With more than one zone, choose where effects go with the zone tabs over the preview. When the preview isn't beside the effects, as in a narrower window, **Apply to** above them names the selected zone and lets you choose another. The tabs in Studio and the zone menu in the [sidebar's player](@/studio/now-playing-transport.md) select the same zone. In the command palette, which opens with `Ctrl+K` (`⌘K` on a Mac), the zone's name is beside the search field.

{{< img path="img/ui/ui-command-palette.webp" alt="The command palette with a search for neon, the matching effects, and the zone they apply to" />}}

The effect replaces the zone's layers, with two exceptions: layers you limited to certain outputs stay, and so do the faces on the zone's screens.

If the zone shows a [locked scene](@/studio/scenes.md#locked-scenes), your effect still plays. The scene comes off that zone, unchanged.

If the zone is off, or all output is paused, the page says so above the controls, with a button that starts it again.

Faces are not on the Effects page, because they play on screens. Add them in Studio; see [A screen's layers](@/studio/layers.md#a-screen-s-layers).

## From Studio

Open the zone's tab, click the now-playing chip, and click **Add layer**. The effect you pick goes on top of what is playing. See [Adding a layer](@/studio/layers.md#adding-a-layer).

## Tuning an effect

Every effect brings its own controls: sliders, colors, menus, and switches chosen by whoever made it. You find them on the Effects page beside the preview, and in Studio under the effect's layer. Your lights follow as you change one, and the effect keeps playing without a restart.

Controls are saved with the scene. To keep a set of them under a name, use a **preset**. The menu is under the preview on the Effects page and the Dashboard: pick one from it, or save the current controls as a new one. **Default** puts the effect's own settings back.

While a zone shows a locked scene, its controls are dimmed.

## Media

A picture or video layer has **Playback** settings instead:

- **Speed**, from 0.1 to 4 times normal.
- What happens at the end: **Loop**, **Ping-pong** (forward, then back), or **Play once**.
- **Auto-play**, which starts it as soon as the layer is on.

Upload files on the **Media** page first. To play one, choose **Show on lights** there and pick a zone, or add it from the **Media** tab of **Add layer** in Studio.

## Effects that follow your screen

An effect that reacts to your screen has a **Screen capture** group under its own controls:

| Control | What it does |
| --- | --- |
| **Saturation** | Makes the captured colors stronger or weaker |
| **Brightness** | Makes them brighter or darker |
| **Gamma** | Shapes the midtones; above 1 deepens the darks |
| **Smoothing** | Sets how closely your lights follow: low follows gently, high follows every change |

These are shared by the whole rig. Change one here, and every effect that follows your screen changes with it. To set up screen capture, see [Input capture](@/guide/input-capture.md).

## Related pages

- [Effect catalog](@/effects/catalog.md): every effect, with its controls.
- [Audio setup](@/guide/audio-setup.md): for effects that react to sound. To keep one zone out of it, turn off [React to audio](@/studio/zones.md#zone-settings).
- [Effect controls reference](@/effects/controls.md): for effect authors, how controls are defined.
