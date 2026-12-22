# Logo masks

Masks for drawing the Hypercolor logo in a color chosen at runtime. `../build.py`
generates every file here, so never edit one by hand.

The web UI does not tint its logo today: [the design system](../../../docs/DESIGN-SYSTEM.md)
keeps the mark in its own colors. These are for pages and shaders outside it.

## Files

| File                                        | What it is                                                      |
| ------------------------------------------- | --------------------------------------------------------------- |
| `mark-mask.png`                             | The three petals                                                |
| `wordmark-mask.png`                         | The wordmark                                                    |
| `lockup-vertical-mask.png`                  | Mark above wordmark                                             |
| `lockup-horizontal-mask.png`                | Mark beside wordmark                                            |
| `petal-top-mask.png`                        | One petal alone, for animations that rotate a single shape      |
| `petal-{top,left,right}-segmented-mask.png` | One petal each, in position, for layering                       |
| `petal-mask-tri.png`                        | All three petals packed into red, green, and blue, for a shader |

Every file except `petal-mask-tri.png` is an RGBA PNG: white, with the mask in the
alpha channel, so it works directly as a CSS `mask-image`. `petal-mask-tri.png` is
plain RGB (red is the top petal, green the left, blue the right) and does not.

The three segmented masks and `petal-mask-tri.png` share the 1145x1032 canvas of
`mark-mask.png`, so stacked layers line up without offsets. They do not overlap,
and they leave out the shared outer glow. `petal-top-mask.png` is 874x1122 and does
not belong in that stack.

The web UI serves a copy of `mark-mask.png` and the segmented petals from
`crates/hypercolor-ui/assets/brand/`, at `/assets/brand/`. Copy any other mask there
before a page refers to it.

## One color

Use the mask as a matte and put a color under it. The mask's gradient becomes the
alpha falloff, so the highlights still read.

```css
.mark {
  width: 256px;
  height: 256px;
  background-color: var(--mark-color, #e135ff);
  mask: url("/assets/brand/mark-mask.png") center / contain no-repeat;
}
```

To keep the original shading and only shift the hue, put that element over
`mark-color.png` (in `../master/`) with `mix-blend-mode: color` and an opacity
around 0.55.

## One color per petal

Stack three elements, one per segmented mask.

```css
.mark-tri {
  position: relative;
  width: 256px;
  height: 256px;
}
.mark-tri > div {
  position: absolute;
  inset: 0;
}
.mark-tri .top {
  background: var(--petal-top, #e135ff);
  mask: url("/assets/brand/petal-top-segmented-mask.png") center / contain
    no-repeat;
}
.mark-tri .left {
  background: var(--petal-left, #80ffea);
  mask: url("/assets/brand/petal-left-segmented-mask.png") center / contain
    no-repeat;
}
.mark-tri .right {
  background: var(--petal-right, #ff6ac1);
  mask: url("/assets/brand/petal-right-segmented-mask.png") center / contain
    no-repeat;
}
```

```html
<div class="mark-tri">
  <div class="top"></div>
  <div class="left"></div>
  <div class="right"></div>
</div>
```

## In a shader

Sample `petal-mask-tri.png` once and weight each color by its channel:

```wgsl
let mask = textureSample(tri_mask, tri_sampler, uv);
let color = petal_top * mask.r + petal_left * mask.g + petal_right * mask.b;
let alpha = max(mask.r, max(mask.g, mask.b));
```

## Where each mask comes from

The mark and lockup masks come from the color masters in `../master/`,
`petal-top-mask.png` from the cyan petal there, and `wordmark-mask.png` from
`source/hypercolor-bw-mask.png`. The segmented petals use the isolated petal clips
in `source/` when they are present, cut only at the shared center. Without them the
script cuts the mark into angular wedges.
