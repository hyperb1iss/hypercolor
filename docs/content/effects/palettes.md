+++
title = "Palettes"
description = "Use the SDK's color palettes: the picker control, the function your canvas effect receives, what shaders get instead, and how to use colors of your own."
weight = 50
template = "page.html"
+++

A palette is a named set of colors that blend into each other. Draw your whole effect from one palette and it stays coherent, and people can change its mood by picking another. The SDK comes with a collection that both your effect and its controls can use.

## Offer a palette menu

Declare the control with `paletteControl()`. In a canvas effect you receive a function. Give it a position from 0 to 1, and it returns a color you can assign to `ctx.fillStyle`:

```typescript
import { canvas, paletteControl } from "hypercolor";
import type { PaletteFn } from "hypercolor";

export default canvas(
  "Glow",
  { palette: paletteControl("Palette", ["Fire", "Ocean", "Deep Sea"]) },
  (ctx, time, controls) => {
    const { width, height } = ctx.canvas;
    const color = controls.palette as PaletteFn;

    ctx.fillStyle = color(0);
    ctx.fillRect(0, 0, width, height);

    const radius = Math.min(width, height) * (0.3 + 0.1 * Math.sin(time));
    const glow = ctx.createRadialGradient(width / 2, height / 2, 0, width / 2, height / 2, radius);
    glow.addColorStop(0, color(0.8));
    glow.addColorStop(1, color(0.4, 0));
    ctx.fillStyle = glow;
    ctx.fillRect(0, 0, width, height);
  },
);
```

`color(t)` returns `rgb(...)`. The optional second argument is the opacity, and `color(0.4, 0)` above fades to nothing. Positions below 0 or above 1 give you the first or the last color.

The palettes in this example go from dark to bright, so position 0 works as a background. Not all of them do: `SilkCircuit` and `Aurora` are vivid from one end to the other. For those, start from a dark color of your own, or use the palette's [`background`](#the-registry).

{% <callout type="warning" title="You got a string where you expected a function?"> %}
Only `paletteControl()` gives you the function. The key name makes no difference, and a plain menu such as `palette: ["Ember", "Ocean"]` or `combo("Palette", [...])` gives you the selected name. If you want to keep the plain menu, turn the name into a function with `createPaletteFn(name)`.
{% </callout> %}

`paletteControl` takes the same options as `combo`: `default`, `tooltip`, `group`, and `uniform`. The names in its list have to match the registry, including capitals and spaces.

## The registry

`paletteNames()` returns every name, and `getPalette(name)` returns one entry:

```typescript
import { getPalette, paletteNames } from "hypercolor";

console.log(paletteNames());

const entry = getPalette("SilkCircuit");
console.log(entry?.stops); // ['#e135ff', '#00e5d0', '#ff2f9e', '#ffd21e', '#22e05e']
```

An entry has these fields:

| Field | What it is |
| --- | --- |
| `name` | The name you use everywhere else |
| `id` | The same name in lowercase with dashes |
| `mood` | A few words that describe it |
| `stops` | The colors it is made of, as hex |
| `accent` | Its most characteristic color |
| `background` | A very dark color that goes with it |
| `iq` | Numbers for a [shader approximation](#palettes-in-shaders) |

Here are some of them, to show the range:

| Palette | Mood |
| --- | --- |
| `SilkCircuit` | electric, dark, vibrant |
| `Cyberpunk` | dark, neon, futuristic |
| `Vaporwave` | retro, dreamy, pastel-neon |
| `Synthwave` | retro, warm, 80s |
| `Aurora` | cool, ethereal, northern |
| `Ocean` | calm, deep, aquatic |
| `Forest` | earthy, organic, lush |
| `Fire` | hot, intense, primal |
| `Ember` | warm, cozy, glowing |
| `Ice` | cold, crisp, frozen |
| `Viridis`, `Inferno`, `Plasma`, `Magma` | The scientific color maps, for effects that show data |
| `Phosphor` | retro, terminal, hacker |

The full list, with all colors, is in [`sdk/shared/palettes.json`](https://github.com/hyperb1iss/hypercolor/blob/main/sdk/shared/palettes.json).

## Use a palette without a control

`createPaletteFn` gives you the same kind of function for a fixed palette, for example for an accent that never changes:

```typescript
import { createPaletteFn } from "hypercolor";

const ember = createPaletteFn("Ember");
ctx.strokeStyle = ember(0.85);
```

For numbers instead of a CSS string, sample the palette directly:

```typescript
import { samplePalette, samplePaletteCSS } from "hypercolor";

const [r, g, b] = samplePalette("Ember", 0.5); // each from 0 to 1
const css = samplePaletteCSS("Ember", 0.5, 0.4); // 'rgba(...)'
```

All of these are cheap enough to call many times per frame. The SDK works out the 256 steps of a palette the first time you use it and looks them up from then on. A name it does not know comes out magenta, so a typo is hard to miss.

## Palettes in shaders

A shader cannot call a function from TypeScript. A `paletteControl` in a shader effect arrives as a whole number instead: the position of the selected name in your list, starting at 0. A plain `combo` arrives the same way. The colors are up to your shader:

```typescript
import { effect, paletteControl } from "hypercolor";
import shader from "./fragment.glsl";

export default effect("Glow Shader", shader, {
  palette: paletteControl("Palette", ["Aurora", "Fire", "Ocean"]),
});
```

```glsl
#version 300 es
precision highp float;

uniform float iTime;
uniform vec2 iResolution;
uniform int iPalette;
out vec4 fragColor;

vec3 paletteColor(float t, int which) {
  if (which == 1) return mix(vec3(0.55, 0.0, 0.0), vec3(1.0, 0.55, 0.0), t); // Fire
  if (which == 2) return mix(vec3(0.0, 0.12, 0.25), vec3(0.22, 0.8, 0.8), t); // Ocean
  return mix(vec3(0.0, 0.74, 0.83), vec3(0.42, 0.17, 1.0), t); // Aurora
}

void main() {
  vec2 uv = gl_FragCoord.xy / iResolution.xy;
  float wave = 0.5 + 0.5 * sin(uv.x * 6.0 - iTime);
  fragColor = vec4(paletteColor(uv.x, iPalette) * wave * wave, 1.0);
}
```

For a smoother ramp, use a cosine palette. Every registry entry has matching coefficients in its `iq` field:

```glsl
vec3 cosPal(float t, vec3 a, vec3 b, vec3 c, vec3 d) {
  return a + b * cos(6.28318 * (c * t + d));
}
```

Copy the `a`, `b`, `c`, and `d` values of a palette into your shader, or send them as uniforms from a [hook](@/effects/glsl-effects.md#setup-and-frame-hooks). The result resembles the palette without matching it exactly.

## Your own colors

You cannot add to the registry from your own workspace. For a ramp of your own, keep a list of hex colors and blend between them with `colorByValue`:

```typescript
import { canvas, colorByValue } from "hypercolor";

const DUSK = ["#0d0221", "#4a0080", "#ff006a", "#ff6600"];

export default canvas("Dusk", {}, (ctx, time) => {
  const { width, height } = ctx.canvas;
  const steps = 32;
  for (let i = 0; i < steps; i++) {
    const place = i / (steps - 1);
    ctx.fillStyle = colorByValue(place * (0.8 + 0.2 * Math.sin(time)), DUSK);
    ctx.fillRect(0, (i / steps) * height, width, height / steps + 1);
  }
});
```

In the Hypercolor repository, add the palette to `sdk/shared/palettes.json` and run `just sdk-build`, which copies the file into the SDK package.

What works well on LEDs:

- **Start dark.** A palette with a near-black end gives you a background and a highlight from the same family.
- **Keep the colors saturated.** Pale colors read as white on hardware.
- **Watch what lies between two colors.** The SDK blends palettes in Oklab, which keeps the brightness even. Two opposite colors still meet in something duller halfway, so put a vivid color between them.
- **Be careful with yellow.** It is very bright and leans toward green. For warmth, go through red and orange, as `Ember` and `Lava` do.

[Color science](@/effects/color-science.md) explains where these rules come from.
