+++
title = "Layers"
description = "Stack effects, faces, and media on a zone: add layers, limit one to chosen outputs, blend and adjust them, and set up what each screen shows."
weight = 60
template = "page.html"
+++

Layers let a zone show more than one thing at once. They stack from bottom to top: a slow gradient at the bottom, your logo over it, a flash on the beat over that. The result is what your lights and screens show.

A zone's layers belong to the scene it is showing, so switching scenes swaps the stack.

## Open the panel

Click the now-playing chip at the left of the Stage header, which reads **Layers**. The panel opens beside the canvas, or under it in a narrower window. It names the zone, and lists its layers with the **Top** one first.

{{< img path="img/ui/studio-layers.webp" alt="The Layers panel docked beside the Stage, with one layer's blend mode, opacity, and effect controls" />}}

Each layer has its icon and name, what kind of layer it is, what it applies to, its blend mode and **Opacity**, and then the controls of the effect or media it plays. A long stack folds each layer to one line; click a line to open that layer.

## Adding a layer

Click **Add layer**, then pick from the **Effect** tab or the **Media** tab. Both have a search field. The new layer goes on top.

A new effect layer starts with the settings you last used for that effect. Added over other layers, it starts on the **Screen** blend mode, so it lights up what is there instead of hiding it. A first layer, and every media layer, starts on **Alpha**.

To put an effect on a zone in place of what it is playing, pick it from the Effects page instead. See [Effects and controls](@/studio/effects-and-controls.md).

### Media layers

The **Media** tab lists the files in your Media library. Upload them on the **Media** page first. From there you can also skip Studio: pick a file, then **Show on lights** adds it as the top layer of the zone you choose.

{{< img path="img/ui/ui-media.webp" alt="The Media page: a grid of uploaded pictures, filters by type, and the details of the selected file" />}}

Pictures, GIF, APNG, and animated WebP work everywhere. Video depends on your system:

| Platform | What plays |
| --- | --- |
| Windows | MP4 (H.264). HEVC, AV1, and WebM play with the matching extension from the Microsoft Store. |
| macOS | MP4 (H.264 and HEVC). WebM is not supported. |
| Linux | MP4 and WebM, once `ffmpeg` is installed. |

On Linux, install `ffmpeg` from your package manager and restart Hypercolor. Until then a video layer is marked **Failed**, and pointing at the mark says what is missing. Video larger than 1,920 pixels on a side is scaled down.

## Choosing what a layer applies to

A layer covers the whole zone unless you say otherwise. To limit it, click the target under the layer's name, which reads **Whole zone** at first. Tick the outputs you want in the list, or choose **Pick on canvas** and click their boxes. Click **Done** to finish.

You can also start from the outputs:

- Select boxes on the canvas and click **+ Layer** in the bar underneath. The new layer plays on those alone.
- Choose **Add layer to this device** from a card's **⋯** menu, or right-click one of its channels and add a layer there.

With outputs selected, the panel dims the layers that do not reach them, so you can see what is playing where. Click **All** to stop comparing.

When you move outputs to another zone, a layer follows if everything it applies to moves together. If only some of them move, the layer stays behind with the rest. A layer whose outputs have all gone is marked **Not in this zone** and draws nothing until you give it other outputs or remove it.

## Blend modes

The blend mode decides how a layer combines with what is under it.

| Mode | What it does |
| --- | --- |
| **Alpha** | Covers what is below, except where the layer is transparent. |
| **Replace** | Covers what is below completely, ignoring transparency. |
| **Add** | Adds its colors to what is below. Good for glows and sparks. |
| **Screen** | Lightens, more softly than Add. |
| **Multiply** | Darkens. Useful for masks and shadows. |
| **Overlay** | Darkens dark areas and lightens bright ones, for more contrast. |
| **Soft Light** | A gentler Overlay. |
| **Color Dodge** | Brightens what is below into intense highlights. |
| **Difference** | Shows how far apart the two layers are. Inverted, high-energy color. |
| **Tint** | Pushes what is below toward the layer's color. |
| **Luma Reveal** | Shows what is below only where the layer is bright. |

**Opacity** sets how strongly the layer counts, whatever its mode.

## Adjusting a layer

Open **Transform & Color** to change how the layer's picture sits and looks:

- **Fit** chooses how the picture fills the canvas. **Cover** fills it and crops the overflow, **Contain** shows all of it and leaves gaps, **Stretch** distorts it to fit, **Tile** repeats it, and **Mirror** repeats it flipped.
- **Brightness** and **Saturation** go from 0 to 4, where 1 is unchanged.
- **Tint** goes from 0 to 1 and sets how strongly a color is washed over the layer.
- **Scale X** and **Scale Y** stretch or shrink it from 0.1 to 4 times.

**Reset** appears once you change something and puts all of them back.

{% <callout type="tip" title="Every slider works the same way"> %}
Click the number to type a value. The arrow keys change it one step, and `Shift` with an arrow takes ten. Double-click the slider, or use the reset button that appears beside it, to go back to the default.
{% </callout> %}

## Order and removal

With more than one layer, use the arrows on a layer to move it up or down the stack. The trash button removes it. Both can be undone with `Ctrl+Z`; changes to blend, opacity, and the adjustments cannot, so set those back by hand.

## When a layer is in trouble

A layer that is playing carries no mark. Otherwise you see one of these, and pointing at it says more:

| Mark | What it means |
| --- | --- |
| **Loading** | It is still starting. |
| **Stalled** | It stopped producing pictures. |
| **Missing** | Its media file is gone from the library. |
| **Failed** | It hit an error. |

A **Missing** or **Failed** layer also puts a red banner on the Stage and a warning triangle on the zone's tab.

## A screen's layers

The LCD on a cooler or keyboard is an output with a box on the canvas, among the lights. What it shows is its **face**: a layer of the zone that applies to that screen alone. The zone's own picture shows behind the box, wherever the face lets it through.

{{< img path="img/ui/ui-displays.webp" alt="Studio with a pump screen selected on the canvas and the settings of its face open in the panel beside it" />}}

Select the screen, on the canvas or by its card, and click **Face settings** in the Stage header. If the screen shows nothing, the button reads **+ Face** and lets you pick one. The face's name on the device's card opens the same settings. The **Face** tab lists clocks, gauges, and other faces first, with your effects after them.

The panel then shows two lists:

- **On this screen** holds the screen's own layers. A face's settings come first in its row: a clock's hour format, or a gauge's sensor. A screen can have several layers, such as a clock over a photo.
- **Behind it, from Main** (or whichever zone it is in) holds the zone's layers that show through. Click one to edit it with the rest of the zone.

How the face mixes with what is behind it is in a section that starts closed, **Blend with what is behind**. Its **Looks** are ready-made combinations you can apply with one click.

With no screen selected, the zone's panel lists its faces under **On screens**. Click one to select the screens it is on.

### One face on several screens

`Shift`-click several screens and add a face, and they share it: one layer, one set of settings. Click its target to add or remove screens. If you remove it with only some of its screens selected, only those lose it.

When your rig has more screens than you selected, the picker also offers **All screens**. That puts the face on every screen a zone has placed, and tells you which it will skip: screens in no zone, and screens showing a [locked scene](@/studio/scenes.md#locked-scenes).

Lights have no such choice. To give several parts of your rig one look, keep them in one zone.

### The same face in every scene

A face belongs to the scene you add it in. To have it everywhere, use the **Copy to every scene** button on its row. It replaces what those screens show in your other scenes, skips locked ones, and tells you how many it will change before it does. Each copy is separate afterwards, and this cannot be undone with `Ctrl+Z`.

### A face saved with the screen

A screen can also have a face of its own, outside any scene. It shows whenever the scene gives the screen nothing, goes dark when the screen's zone is switched off, and is marked **Saved with this screen**. Changing its settings changes it in every scene that shows it. **Use in this scene** makes the current scene its own copy. **Remove** takes the saved face away everywhere; it asks first, and it cannot be undone.

### A screen that is not on the canvas

A screen in **Unassigned** still has layers and still shows them, with nothing behind. Click its card to edit them. **Place on canvas** adds the screen to the open zone and brings its face along.
