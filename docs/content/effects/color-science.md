+++
title = "Color science for LEDs"
description = "Why colors that look right on a screen look wrong on LEDs, what Hypercolor does to your colors on the way out, and how to pick colors that hold up."
weight = 70
template = "page.html"
+++

A color you like on your monitor can look washed out, greenish, or simply white on your rig. This page explains why, what Hypercolor already corrects for you, and what is left for you to decide when you design an effect. It applies to TypeScript, GLSL, and native Rust effects alike.

## What Hypercolor does with your colors

Draw ordinary sRGB colors, the same hex values you would use in CSS. The engine handles the rest:

1. **Blending.** Layers are converted to linear light, blended, and converted back, so overlapping light adds up the way real light does.
2. **Sampling.** Each LED reads the canvas at its position in the layout, blending the pixels around that point by default.
3. **Output.** Each LED's color is converted to linear light, dim saturated colors get a small lift, and zone, device, and master brightness are applied. The result is then encoded the way that device expects.

Brightness set on a single output is the exception. It scales the color before the conversion, so it bites harder: 50% on an output leaves about a fifth of the light, while 50% on a zone leaves half.

Most LED hardware lights up in proportion to the number it receives, so the output step sends linear values. Halfway on the canvas is far below halfway at the LED:

| Canvas value | LED level at full brightness |
|---|---|
| 255 | 255 |
| 192 | 135 |
| 128 | 57 |
| 64 | 14 |
| 32 | 4 |
| 6 and below | 0 (off) |

Those numbers are for grays. Dim, saturated colors land slightly higher. Devices that apply a curve of their own, such as Nanoleaf panels, receive sRGB values instead, so the correction still happens exactly once. On those, a dark gray can keep a faint glow where other lights are off.

{% <callout type="warning"> %}
Do not gamma-correct colors in your effect. The engine already does it, and a second pass crushes everything but the brightest parts into darkness.
{% </callout> %}

The bottom of the table matters when you design. A background of `rgb(6, 6, 6)` that looks almost black on screen is fully off on most lights, and turning the brightness down raises that cutoff. If a glow must survive at low brightness, keep it well above the floor. If something must be off everywhere, make it pure black.

## Saturated colors win

An LED makes color by mixing red, green, and blue light. The more the three share, the closer the result gets to white. On a screen, a soft pastel sits next to other pixels that make it read as pastel. On a keyboard it reads as slightly tinted white.

A quick test for any color is its whiteness: the smallest channel divided by the largest.

| `min(R, G, B) / max(R, G, B)` | How it reads on LEDs |
|---|---|
| 0 | As vivid as the hardware can be |
| Up to 0.3 | Still clearly a color |
| 0.5 | Pastel, easily mistaken for tinted white |
| 0.75 and up | White |

These are rules of thumb, and they hold up well:

- Use saturation from 85 to 100 percent for colors, and 0 when you want white. The middle looks undecided.
- In HSL, keep lightness at or below 50 to 55 percent for vivid colors. Past 60 percent you are adding white.
- To make a color darker, lower the value or lightness. To make it softer, dim it before you desaturate it.

## Some hues are harder than others

| Hue | Works? | Notes |
|---|---|---|
| Red, green, blue, cyan, magenta | Always | One or two channels, nothing to balance |
| Purple, azure, rose, spring green | Well | Easy to tune |
| Orange, amber | Well, with less green than you expect | Try `rgb(255, 140, 0)` |
| Yellow | With care | Pure `rgb(255, 255, 0)` is very bright and leans green. Bring green down to somewhere between 200 and 220 |
| Warm white, pastels | Poorly on RGB-only LEDs | All three channels are lit |
| Brown, gray | No | A dim orange is just dim orange, and a gray is dim white |

Hues from cyan around to magenta are the safest. Orange to yellow-green needs the most testing.

Channels also differ a lot in how bright they look. Green carries about ten times the luminance of blue at the same level, so a rainbow at constant value has bright and dark stretches. If you want even brightness across hues, pick your colors in OKLCH with the same lightness. The [palette registry](@/effects/palettes.md) already interpolates in Oklab, so its gradients stay even without extra work.

## Interpolate in the right space

Blending two colors channel by channel in sRGB dips through a dull middle. Yellow to blue passes through gray.

| Job | Use |
|---|---|
| A gradient between two or more colors | Oklab, or a palette from the registry |
| A set of colors with equal weight | OKLCH: hold lightness and chroma, change hue |
| A rainbow sweep | HSV or HSL, stepping the hue |
| Fading a color to black | Lower the value, or lower the alpha over black |

The SDK exports `rgbToLinear`, `linearToOklab`, `oklabToLinear`, and `linearToRgba` for effects that mix colors by hand. See [the color section of the SDK reference](@/effects/sdk-api-reference.md#color).

## Shapes that survive sampling

An effect draws hundreds of thousands of pixels, and a keyboard reads about a hundred of them. Anything smaller than the gap between two LEDs is either missed or flickers as it passes.

| Holds up | Falls apart |
|---|---|
| Plasma and slow noise fields | Fine grain and single-pixel noise |
| Expanding rings and waves | Hairlines and thin outlines |
| Particles with trails | Particles smaller than an LED gap |
| Large cells and blobs | Fractals with fine structure everywhere |
| Wide gradients | Small text |

Make features span at least three LEDs, and make a moving band wide enough that it is always lighting something. LCD screens are the exception: a [display face](@/effects/display-faces.md) shows every pixel you draw.

## Use the dark

Unlit LEDs are what make the lit ones look bright. An effect that keeps part of the rig dark has more contrast, draws less power, and leaves room for another layer on top. A white or pale background does the opposite: it uses the most power and hides every color drawn over it.

One color with one accent looks deliberate. Three related hues still hold together. Past that you are making a rainbow, which is fine when a rainbow is the point.

## Pace

| Motion | Start from |
|---|---|
| Breathing | One cycle in 2 to 4 seconds |
| A sweep across the rig | 0.5 to 2 seconds |
| A full trip through a palette | About 20 seconds |
| A reaction to a key or a beat | Up in under 100 ms, down over 300 to 500 ms |

Changes faster than about 200 ms read as flicker unless they are a reaction to something. Always animate from elapsed time, because [the frame rate changes](@/effects/performance.md).

## Check it on the rig

The preview in Studio shows the canvas, before the output step. It is right about shape and motion, and only a guide for color and brightness. Before you call an effect finished, look at it on real LEDs, at the brightness you actually use, in the light you normally sit in.

## Related

- [Palettes](@/effects/palettes.md): ready-made gradients that work on LEDs.
- [Composite modes and trails](@/effects/typescript-effects.md#composite-modes-and-trails): additive glow and fading trails on a canvas.
- [Layers](@/studio/layers.md#blend-modes): the blend modes between effects in a zone.
