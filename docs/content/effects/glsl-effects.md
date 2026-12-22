+++
title = "GLSL shader effects"
description = "Write an effect as a fragment shader: the uniforms you get, how controls and sound reach your shader, hooks for everything else, and how to find errors."
weight = 80
template = "page.html"
+++

In a shader effect you write one small program in GLSL that computes the color of a single pixel, and it runs for every pixel of the canvas. That suits noise, waves, warped patterns, and anything else where the color follows from the position. If you need to keep track of things, such as particles, a [canvas effect](@/effects/typescript-effects.md) is easier.

Shader effects are WebGL2 pages, bundled into one HTML file like any other effect. Everything you know about WebGL2 and GLSL ES 3.00 fragment shaders applies.

## A complete shader effect

A shader effect consists of two files in one folder. `main.ts` declares it:

```typescript
import { effect, num, paletteControl } from "hypercolor";
import shader from "./fragment.glsl";

export default effect(
  "Swirl",
  shader,
  {
    palette: paletteControl("Palette", ["Aurora", "Fire", "Ocean"]),
    speed: num("Speed", [1, 10], 5),
    intensity: num("Intensity", [0, 200], 100, { normalize: "percentage" }),
  },
  { audio: true, description: "Slow swirls that swell with the bass" },
);
```

`fragment.glsl` draws it:

```glsl
#version 300 es
precision highp float;

uniform float iTime;
uniform vec2 iResolution;
uniform int iPalette;
uniform float iSpeed;
uniform float iIntensity;
uniform float iAudioBass;
uniform float iAudioBeatPulse;

out vec4 fragColor;

vec3 paletteColor(float t, int which) {
  if (which == 1) return mix(vec3(0.55, 0.0, 0.0), vec3(1.0, 0.55, 0.0), t); // Fire
  if (which == 2) return mix(vec3(0.0, 0.12, 0.25), vec3(0.22, 0.8, 0.8), t); // Ocean
  return mix(vec3(0.0, 0.74, 0.83), vec3(0.42, 0.17, 1.0), t); // Aurora
}

void main() {
  vec2 uv = (gl_FragCoord.xy - 0.5 * iResolution.xy) / iResolution.y;
  float t = iTime * iSpeed;
  float push = 0.5 * iAudioBass + 0.4 * iAudioBeatPulse;

  float swirl = sin(uv.x * 3.0 + t) + cos(uv.y * 4.5 - t * 1.4);
  float glow = smoothstep(1.0 + push, 0.1, length(uv) - 0.12 * swirl);

  vec3 color = paletteColor(0.5 + 0.25 * swirl, iPalette);
  fragColor = vec4(clamp(color * glow * glow * iIntensity, 0.0, 1.0), 1.0);
}
```

Start the shader with `#version 300 es` on the first line and write the color to one `out vec4`.

`iTime * iSpeed` is the simplest way to use a speed slider, but the picture jumps when someone moves it. The [hooks section](#setup-and-frame-hooks) has a version that does not.

The `glsl` template of the [scaffolder](@/effects/setup.md) gives you this layout. If your editor or `bunx tsc --noEmit` complains that it cannot find `./fragment.glsl`, add the small declaration file from [type-checking](@/effects/setup.md#type-checking).

## The `effect()` call

```typescript
effect(name, shader, controls, options?)
```

`description`, `author`, `category`, `presets`, `audio`, `input`, and `screen` work as they do for [canvas effects](@/effects/typescript-effects.md#the-canvas-call). Four options exist only here:

| Option | What it does |
| --- | --- |
| `setup` | Runs once, after the shader has compiled. See [hooks](#setup-and-frame-hooks) |
| `frame` | Runs before every frame. See [hooks](#setup-and-frame-hooks) |
| `vertexShader` | Replaces the built-in vertex shader, which covers the canvas with one rectangle. Yours receives the corner as `in vec2 aPosition` |
| `preserveDrawingBuffer` | Keeps the last picture, for shaders that `discard` pixels |

## Built-in uniforms

Declare the ones you use. The SDK fills them in before every frame:

```glsl
uniform float iTime;       // seconds. Stops while output is paused
uniform vec2  iResolution; // canvas size in pixels
```

With `input: true` you also get the pointer:

```glsl
uniform vec2  iMouse;      // pointer position from 0 to 1, counted from the top left
uniform float iMouseDown;  // 1 while a mouse button is held
uniform float iWheel;      // total scrolling so far. 120 is one notch of a mouse wheel
```

`gl_FragCoord` counts from the bottom and `iMouse.y` from the top, so flip one of them before you compare the two: `vec2(iMouse.x, 1.0 - iMouse.y)`. For keys and touches, use a [hook](#setup-and-frame-hooks).

The canvas is 640×480 by default, but people can change it, and an effect on part of a zone gets a canvas in the shape of those devices. Derive everything from `iResolution`:

```glsl
vec2 uv = (gl_FragCoord.xy - 0.5 * iResolution.xy) / iResolution.y;
```

With this line, `uv` is zero in the middle and runs from -0.5 to 0.5 from bottom to top, and circles stay round.

## Controls become uniforms

Each control arrives in a uniform named `i` plus its key with a capital letter:

| Control | Declare it as |
| --- | --- |
| `speed: num(...)` | `uniform float iSpeed;` |
| `trailLength: num(...)` | `uniform float iTrailLength;` |
| `palette: paletteControl(...)` or `combo(...)` | `uniform int iPalette;` The position in the list, starting at 0 |
| `mirror: toggle(...)` | `uniform bool iMirror;` or `int` |
| `tint: color(...)` | `uniform vec3 iTint;` Red, green, and blue from 0 to 1 |

The build compares your controls with the uniforms in the shader, and stops if one is missing:

```text
Shader binding validation failed for effects/swirl/main.ts: missing control uniforms iSpeed
```

It looks for lines of the form `uniform float iSpeed;`. Declare one uniform per line and leave out qualifiers such as `highp`, or it will not find them.

To use another name, set the `uniform` option on the control. The name has to start with `i`:

```typescript
backdrop: color("Background", "#0d0221", { uniform: "iBackgroundColor" });
```

A control keyed `speed` is converted on the way: 5 on the slider arrives as 1, and 10 as about 2.8. [Speed and percentages](@/effects/controls.md#auto-normalized-speed) has the details. Text, sensor, and rectangle controls have no form a shader could use directly. They need a uniform too, but it stays 0, so read them in a hook and pass on what you need.

## Audio uniforms

Set `audio: true` and declare the ones you need:

```glsl
uniform float iAudioLevel;          // overall level, 0 to 1
uniform float iAudioBass;           // 20 to 80 Hz, 0 to 1
uniform float iAudioMid;            // 80 Hz to 1.8 kHz, 0 to 1
uniform float iAudioTreble;         // 1.8 to 20 kHz, 0 to 1

uniform float iAudioBeat;           // 1 for one frame after a bass attack
uniform float iAudioBeatPulse;      // jumps up on a beat, falls to 0 within 200 ms
uniform float iAudioBeatPhase;      // position between two beats, 0 to 1
uniform float iAudioBeatConfidence; // how steady the tempo is, 0 to 1
uniform float iAudioTempo;          // beats per minute, 120 when unknown
uniform float iAudioOnset;          // 1 for one frame after any attack
uniform float iAudioOnsetPulse;     // like iAudioBeatPulse, for any attack

uniform float iAudioSpectralFlux;   // how much the spectrum is changing, 0 to 1
uniform vec3  iAudioFluxBands;      // rising energy in bass, mid, and treble
uniform float iAudioHarmonicHue;    // strongest note times 30, in degrees

uniform float iAudioSwell;          // largest of pulses, flux, and level, falls slowly
uniform float iAudioMomentum;       // mid minus bass, smoothed, -1 to 1
uniform float iAudioBrightness;     // rises with treble, 0.22 in silence
uniform float iAudioChordMood;      // mid minus about half the bass, -1 to 1
```

Each carries the value of the field with the same name on the [audio page](@/effects/audio.md#fields), and `iAudioLevel` is `levelLinear`. That page explains what they measure and which to pick. `iAudioChordMood` does not detect major or minor, in spite of its name.

Send beats into size or position before you send them into brightness. `iAudioBeat` on brightness strobes, and `iAudioBeatPulse` is kinder.

The arrays, such as the spectrum and the twelve notes, have no uniforms. A [hook](#setup-and-frame-hooks) can pass on single values from them.

## Setup and frame hooks

`setup` and `frame` are TypeScript functions that run next to your shader. Use them for what a shader cannot do alone: remember something from the last frame, or read touches, sensors, and notes. Register a uniform in `setup` and set it in `frame`.

This effect uses a hook to add up the movement, so that the speed slider changes the speed without making the picture jump:

```typescript
import { effect, num } from "hypercolor";
import shader from "./fragment.glsl";

let last: number | undefined;
let travel = 0;

export default effect(
  "Stripes",
  shader,
  { speed: num("Speed", [1, 10], 5) },
  {
    setup: (ctx) => {
      ctx.registerUniform("uTravel", 0);
    },
    frame: (ctx, time) => {
      const dt = Math.min(time - (last ?? time), 0.1);
      last = time;
      travel += dt * (ctx.controls.speed as number);
      ctx.setUniform("uTravel", travel);
    },
  },
);
```

```glsl
#version 300 es
precision highp float;

uniform vec2 iResolution;
uniform float iSpeed;
uniform float uTravel;

out vec4 fragColor;

void main() {
  float x = gl_FragCoord.x / iResolution.x;
  float wave = 0.5 + 0.5 * sin(x * 12.0 - uTravel);
  fragColor = vec4(vec3(0.0, 0.75, 1.0) * wave * wave, 1.0);
}
```

Give your own uniforms a name that does not start with `i`. The build then knows that no control belongs to them.

The hooks receive the same object:

| Member | What it is |
| --- | --- |
| `controls` | Current control values, under their keys. Menus arrive as text, `paletteControl` as its position in the list |
| `audio` | Everything `audio()` returns, including the arrays |
| `width`, `height` | Canvas size |
| `registerUniform(name, value)`, `setUniform(name, value)` | A number, or a list of 2 to 4 numbers |
| `gl`, `program` | The WebGL2 context and the compiled program, for textures and arrays |

Interference (`sdk/src/effects/interference/`) is a bundled effect that sends touches to its shader this way.

## Color helpers

If your shader calls one of these functions without defining it, the build adds it for you:

| Function | What it does |
| --- | --- |
| `vec3 hsv2rgb(vec3 c)`, `vec3 rgb2hsv(vec3 c)` | Convert between RGB and hue, saturation, value, all from 0 to 1 |
| `vec3 saturateColor(vec3 color, float factor)` | More or less saturated |
| `vec3 limitWhiteness(vec3 color, float threshold)` | Lowers the smallest channel until it is at most `threshold` times the largest, which keeps bright colors from turning white |
| `vec3 softClip(vec3 c, float k)` | Compresses bright values gently |
| `vec3 blendOverlay(vec3 base, vec3 blend)`, `vec3 blendSoftLight(vec3 base, vec3 blend)` | The blend modes you know from image editors |

## Shaders for LEDs

- **Keep colors from drifting to white.** Adding light on light pushes all three channels up. Divide by the largest channel when it goes over 1, or use `limitWhiteness(color, 0.3)`.
- **Do not gamma-correct the result.** Hypercolor converts your colors for the hardware. A second correction makes everything too dark.
- **Leave room for black.** A dark background makes the bright parts stand out, and it costs nothing.
- **Skip fine detail.** The canvas is read at each LED's position. Thin lines and fine noise turn into flicker.
- **Mind the cost.** Your shader runs for every pixel of the canvas. If it takes too long, Hypercolor lowers its frame rate. Keep loops short, and prefer formulas to many steps of marching.

[Color science](@/effects/color-science.md) and [performance](@/effects/performance.md) go further.

## Finding errors

The build checks that every control has its uniform. It does not compile your shader. A typo in the GLSL shows up when the effect starts, as an empty canvas and a message in the effect console:

```bash
hypercolor effects console
```

The message contains `Shader compile failed`, followed by the line and the reason from the GLSL compiler. Lines are counted in the shader as built, so if the build added [color helpers](#color-helpers), they are included in the count.

When a shader runs but looks wrong, output the value you are unsure about as a gray: `fragColor = vec4(vec3(glow), 1.0);`. The [dev workflow](@/effects/dev-workflow.md) shows how to capture the canvas and rebuild on every save.
