+++
title = "Layers"
description = "The per-zone layer stack: add effect, face, and media layers, 11 blend modes, opacity, transform and color, reorder, and the health pill."
weight = 60
template = "page.html"
+++

Layers are how a single zone shows more than one thing at once. Each zone owns a stack of layers, and the engine composites them bottom-to-top into the finished image that drives that zone's LEDs or screen. A pulsing effect on the bottom, a logo clip blended over it, a color wash on top: that is a layer stack.

You edit the stack in the **Layer Stack** panel. It opens from the Stage by clicking the now-playing chip, which opens the composition panel beside the canvas. The panel always edits the stack of the tab you have open.

{{< img path="img/ui/studio.webp" alt="The Studio composition panel open beside the Stage, showing the open zone's layer stack" />}}

This page covers adding layers, the 11 blend modes, opacity, the transform and color adjustments, reordering, the runtime health pill, and sending one face layer to every screen at once.

{% <callout type="info"> %}
A **zone** is a partition of your rig and a **scene** is what your zones show. A layer stack is one zone's, in one scene. Opening another zone's tab swaps which stack you are editing. See [Zones](@/studio/zones.md) for the zone model.
{% </callout> %}

## The layer stack at a glance

The panel header names the zone or screen you are editing. Below it sits the **Add layer** button, and under that the stack itself, listed from **Top** to **Bottom**.

The list is drawn in reverse of how layers are authored: layers are stored bottom-to-top (the bottom layer renders first, everything else composites over it), but the panel shows the top layer first so it reads like a stack of cards from above. The **Top** and **Bottom** markers only appear once you have more than one layer; with a single layer there is no order to convey.

Each layer is a card. From top to bottom a card carries:

- The source icon, the layer title, and the runtime health pill.
- The source kind in small caps: **Effect**, **Media**, **Screen capture**, **Web page**, or **Color**.
- Reorder arrows (only in a multi-layer stack) and a delete button.
- The **blend mode** dropdown.
- An **Opacity** slider.
- The source's own controls: an effect's live parameters, or a media clip's playback.
- A collapsed **Transform & Color** disclosure.

## Adding a layer

Click **Add layer** to open the picker. It has two tabs, **Effect** and **Media**. A new layer lands on the open tab's zone or screen.

{{< img path="img/ui/effects.webp" alt="The Effects page catalog, the same effects the Effect tab lists" />}}

### Effect and face layers

The **Effect** tab lists every runnable effect from the catalog. Search filters by name or category. Picking one adds it as a layer named after the effect.

When you add a layer to a screen, the tab reads **Face** and puts the faces first: clocks, gauges, and the other effects made for a panel, with the rest still available below. Either way you are adding an effect layer; "Face" is the same picker pointed at a screen. Browse the full set on the [effect catalog](@/effects/catalog.md).

### Media layers

The **Media** tab shows your uploaded assets as a grid. Search filters by filename or MIME type. Click a tile and it is added immediately as a media layer, with no separate confirm step. If the grid is empty, upload from the Media library first; the picker refreshes its asset list every time you open it, so a file you just uploaded shows up without reloading the page.

Images, GIF, APNG, and animated WebP play everywhere. Video is decoded by what your system already has, so what plays depends on the platform:

| Platform | Decoder | Plays |
| --- | --- | --- |
| Windows | Media Foundation, built in | MP4 (H.264). HEVC, AV1, and WebM play when the matching extension from the Microsoft Store is installed. |
| macOS | AVFoundation, built in | MP4 (H.264 and HEVC). WebM is not supported. |
| Linux | `ffmpeg`, from your package manager | MP4 and WebM, with any codec your `ffmpeg` build decodes. |

On Linux, install `ffmpeg` (which brings `ffprobe` with it) and restart the daemon. Without it a video layer's health pill reads "video playback needs ffmpeg and ffprobe installed and on the PATH" and everything else keeps working. Frames larger than 1,920 pixels on a side are scaled down as they are decoded.

{% <callout type="tip"> %}
A new **Effect** layer added onto a non-empty stack defaults to the **Screen** blend mode, so it lights up over what is already there instead of hiding it. The very first layer, and every media layer, starts on **Alpha**.
{% </callout> %}

## Blend modes

The blend mode decides how a layer combines with everything beneath it. Pick it from the dropdown on each layer card. There are 11 modes:

| Mode | What it does |
| --- | --- |
| **Alpha** | Standard transparency. The layer's own alpha decides how much shows through. The default for a base or media layer. |
| **Replace** | Overwrites the layers below outright, ignoring transparency. |
| **Add** | Sums colors with what is below. Brightens, never darkens. Great for glows and sparks. |
| **Screen** | Inverse-multiply lightening. Softer than Add, never blows past white. The default for stacked effect layers. |
| **Multiply** | Multiplies colors, which darkens. Useful for masks and shadowing. |
| **Overlay** | Multiply in the dark regions, screen in the bright ones. Boosts contrast. |
| **Soft Light** | A gentler Overlay. Subtle contrast and tinting. |
| **Color Dodge** | Brightens the lower layers based on the upper layer. Intense highlights. |
| **Difference** | Absolute difference of the two layers. Produces inverted, high-energy color. |
| **Tint** | Pushes the lower layers toward the upper layer's hue. |
| **Luma Reveal** | Uses the upper layer's brightness as a mask to reveal the layers below. |

The dropdown's wire tokens, if you ever inspect the API, are the snake-case forms: `alpha`, `replace`, `add`, `screen`, `multiply`, `overlay`, `soft_light`, `color_dodge`, `difference`, `tint`, `luma_reveal`.

## Opacity

The **Opacity** slider sets how strongly the whole layer contributes, from 0 to 100 percent, independent of its blend mode. Drag it down to fade a layer back into the mix or pull it to full strength. The percentage readout updates live as you drag.

## Transform & color

Expand the **Transform & Color** disclosure on a layer card to reshape and recolor its content before it composites. These adjustments are most meaningful for media and screen-capture layers, where the source has real geometry, but they apply to any layer.

**Fit** controls how the source fills the zone canvas:

| Fit | Behavior |
| --- | --- |
| **Cover** | Scale to fill the canvas, cropping overflow. The default. |
| **Contain** | Scale to fit entirely inside, letterboxing the gaps. |
| **Stretch** | Distort to fill exactly, ignoring aspect ratio. |
| **Tile** | Repeat the source across the canvas. |
| **Mirror** | Repeat with alternating reflection. |

The remaining sliders fine-tune the layer:

- **Brightness**: 0 to 4x, default 1.0. Below 1 dims, above 1 boosts.
- **Saturation**: 0 to 4x, default 1.0. 0 is grayscale, above 1 is more vivid.
- **Tint**: 0 to 1. How strongly a color tint is applied to the layer.
- **Scale X / Scale Y**: 0.1 to 4x each, default 1.0. Stretch or shrink the source along one axis.

Every adjustment saves the moment you release the slider, guarded so a write never clobbers a change made elsewhere (see [optimistic concurrency](#how-edits-are-saved) below).

## Reordering and removing

In a stack of more than one layer, each card shows **up** and **down** arrows. The up arrow moves a layer toward the top of the visual stack (later in compositing); the down arrow moves it toward the bottom. The arrow disables itself at the ends of the stack. A single-layer stack hides the arrows entirely, since there is nowhere to move.

The **trash** button removes a layer for good and pops a confirmation toast.

## The health pill

Each layer carries a small status pill next to its title that flags runtime trouble. The pill is silent when a layer is healthy; it only appears when something needs attention. Health streams in live over the WebSocket, independent of the stack you are editing.

| Pill | Meaning |
| --- | --- |
| *(none)* | The layer is **Active** and rendering normally. |
| **Loading** | The layer is still spinning up. |
| **Stalled** | The layer's producer has stalled and stopped delivering frames. |
| **Missing** | The layer's asset cannot be found (a deleted or moved media file). |
| **Failed** | The layer hit an error; hover the pill for the reason. |

If a layer is **Missing** or **Failed**, the Stage also raises a surface-level degraded banner so you notice without opening the stack.

## A screen's layers

Select a screen's box on the canvas, or click its card, and open **Face settings**. The panel turns to that screen and shows two groups.

**On this screen** lists the screen's own layers, top first. A face leads its row with its own settings, so the thing you came to change is the first thing you see. How the layer blends sits under them in a section that starts closed and says what it holds, such as "Blend with what is behind" and the current blend. A screen can have more than one layer: a clock over a photo, for example.

**Behind it, from Main** lists the zone's layers that reach the screen from behind its box. They are shown for reference; click one to open it in the zone's own list.

With no screen selected, the zone's list leads with **On screens**: one line per face, naming the screens it is on. Click a line to select those screens.

### One face on several screens

Shift-click several screens and add a face, and they share it as one layer. It is one row, its target chip names the screens ("TL LCD 1 and TL LCD 2", then "3 screens"), and a change to its settings reaches all of them. Click the chip to add or remove screens, from a checklist or by picking boxes on the canvas. Removing the row with only some of its screens selected takes just those screens out of it.

### Sending a face to every screen

When the scene has screens beyond the ones you selected, the picker grows an **Add to** row with two choices:

- The screens you selected. The default.
- **All screens**: every screen a zone has placed gets the layer. The picker says how many that is before you pick, and names any screen that is in no zone and will be skipped.

Either way the add is one step in Studio's undo history.

LED zones have no such choice. Each zone is its own canvas, and the same effect added to several zones would run as separate, unsynchronized copies. To give several parts of your rig one look, put them in one zone.

### Copying a face to every scene

A face you add in Studio belongs to the scene you added it in. The copy button on a face's row puts the same face on the same screens in every other scene that places them, after telling you how many scenes that is. Each copy is its own afterwards: change the clock in one scene and the others keep theirs.

### A face saved with the screen

A screen can also carry a face saved with the screen itself instead of in a scene. It shows in every scene that gives that screen nothing of its own. Studio marks its row **Saved with this screen** and says beside its settings that a change applies in every scene using it. **Use in this scene** makes the current scene its own copy as a layer. **Remove** takes the saved face away from every scene, and asks first.

Select several screens that show the same saved face with the same settings and the row stands for all of them. If their saved faces or settings differ, one line says so and points you at a single screen.

### A screen that is not on the canvas

A screen in **Unassigned** has no box, but it still has layers and still shows them, with nothing behind. Click its card to open them. Everything above works the same, except that there is no "Behind it" group. **Place on canvas** adds the screen to the open zone and brings its face along.

## How edits are saved

Every structural stack change sends the live scene document's current
`revision` as an `If-Match` precondition. If another client changes the scene
first, the write is rejected as stale rather than silently overwriting their
work. The panel reloads the document and asks you to reapply the change.
Control-value patches are unguarded and apply in commit order against the real
layer id.

This is the same one-revision concurrency model the rest of Studio uses. For
the developer-level detail on `SceneDocument.revision`, `If-Match`, and the
stale-outcome flow, see [Zone API and concurrency](@/studio/zone-api-and-concurrency.md).

## Where to go next

- [Effects and controls](@/studio/effects-and-controls.md): the live effect-control panel that lives inside an effect layer.
- [Zones](@/studio/zones.md): creating and managing the zones each stack belongs to.
- [Layouts](@/studio/layouts.md): the spatial canvas that maps a zone's composite onto real devices.
- [Multi-zone walkthrough](@/studio/multi-zone-walkthrough.md): building a second zone and composing across both.
