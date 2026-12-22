---
name: rgb-effect-design
version: 2.0.0
description: >-
  Design and write Hypercolor effects and LCD display faces with the TypeScript
  SDK in this repository, so they look right on physical LEDs. Use this when
  creating, porting, restyling, or debugging anything under sdk/src/effects or
  sdk/src/faces, or an HTML effect whose look is the problem. Triggers on
  "create an effect", "write a lighting effect", "make it audio reactive",
  "react to keys", "port a shader to LEDs", "design a palette", "fix washed out
  colors", "effect looks white", "why does this look bad on LEDs", "effect
  flickering", "gamma", "display face", "LCD face", "pump screen", and
  "Push 2 display". For the live install, read errors, capture loop against a
  running daemon use effect-livecoding; for compiled Rust renderers use
  native-effect-authoring.
---

# RGB Effect Design

An effect paints a canvas (640x480 by default, set by the user). The engine reads
that canvas at each LED's position and sends the result to hardware. A keyboard
reads about a hundred points. Everything below follows from that.

## Pick the reference you need

| Work | Read |
|---|---|
| Choosing colors, gradients, or debugging a color that looks wrong | [references/color-science.md](references/color-science.md) |
| Motion, trails, audio, input, shader porting, SDK contracts | [references/effect-design.md](references/effect-design.md) |
| A face for an LCD: pump screen, Push 2, fan or case screen | [references/display-faces.md](references/display-faces.md) |
| SDK signatures | `docs/content/effects/sdk-api-reference.md` |
| What each audio field really means | `docs/content/effects/audio.md` |

## Where things live

| Path | Contents |
|---|---|
| `sdk/src/effects/<id>/main.ts` | One effect. The folder name is the file stem and the effect id is derived from it |
| `sdk/src/effects/<id>/fragment.glsl` | Its shader, when it uses `effect()` |
| `sdk/src/effects/<id>/cover.webp` | Card art, embedded at build |
| `sdk/src/effects/_shared/` | `contacts.ts` (one press model for keys, touch, and pointer) and `tones.ts` (flat palette stops for input overlays) |
| `sdk/src/faces/<id>/main.ts`, `sdk/src/faces/shared/` | Faces and their atmosphere, component, and typography kits |
| `sdk/shared/palettes.json` | The palette registry |
| `effects/hypercolor/` | Build output. Never edit or commit it |

Good models to copy from: `borealis` for a shader, `meteor-storm` for a stateful
canvas, `iris` for audio, `fracture` for input.

## The loop in this repository

1. `just effect-build <id>` (or `just face-build <id>`). The build typechecks
   nothing, so run `just sdk-check` too.
2. Install and look at it on a running daemon with the `effect-livecoding` skill.
   Applying an effect changes someone's real lights, so do it only when the task
   includes that.
3. For effects that react to input, `just effect-sheet <id> --device huntsman`
   renders a contact sheet in headless Chromium with scripted keys and touches.
   It needs no daemon. Judge the third tile of each column, which shows the canvas
   sampled down to an LED grid.
4. `just sdk-lint` before you finish.

## Contracts that fail quietly

- **`canvas()` counts the parameters of your function.** Zero parameters means a
  factory that runs once and returns the draw function. A draw function that
  ignores its arguments is mistaken for a factory. Use `canvas.stateful()` for
  factories: it skips the guess, and TypeScript can then infer the inner parameters.
- **The canvas is never cleared for you** in `canvas()` effects. Paint an opaque
  background or fade the last frame on purpose. Faces are cleared every frame.
- **Your draw function gets absolute time in seconds, no delta.** Keep the last
  time and compute `dt` yourself, clamped, because the first frame after a pause
  can be a long one.
- **A control named `speed` is transformed.** The SDK applies
  `max(0.2, (v / 5) ^ 1.5)`, which assumes a 1 to 10 range. Any other range warns
  at build time and misbehaves. Use `num(..., { normalize: 'none' })` to opt out.
- **Only `paletteControl()` gives you a palette function.** A plain string array
  named `palette` gives you the selected string. Values are names from the
  registry, never hex stops.
- **A shader control must have its uniform.** `trailLength` needs
  `uniform float iTrailLength;`. Combo and palette controls are `uniform int`, asset
  controls get none, and a name you set with `uniform` has to start with `i`. The
  build stops on a missing name, and that is all it checks: not the type, and nothing
  at all when the shader declares no `i` uniform. It does not see a declaration with a
  qualifier, such as `uniform highp float iSpeed;`.
- **Common color helpers are injected into shaders** when you call them and do not
  define them: `hsv2rgb`, `rgb2hsv`, `softClip`, `blendOverlay`, `blendSoftLight`,
  `saturateColor`, `limitWhiteness` (`sdk/shared/glsl/color.glsl`). The other files
  in that folder are for copying from; nothing injects them.
- **Reading audio or input needs `audio: true` or `input: true`** in the options.
  The build checks this by scanning only the entry file's text, so a helper module
  that reads audio passes the build and gets silence at runtime.
- **Read the canvas size every frame** from `ctx.canvas`. For a fixed design grid,
  use `scaleContext(ctx.canvas, { width, height })`.

## Design rules for LEDs

- **Never gamma-correct.** Draw sRGB. The output stage decodes, dims, and encodes
  per device.
- **Saturation 85 to 100 percent, or 0 for a deliberate white.** Keep
  `min(r,g,b) / max(r,g,b)` under 0.3 wherever the color should read as a color.
- **Pull green down in yellows.** `rgb(255, 190, 0)` is a good gold.
- **Keep part of the frame dark.** On most devices canvas grays of 6 and below are
  fully off, and dimming raises that cutoff. Devices that apply their own curve, such
  as Nanoleaf, still show a trace of them, so use 0 where you mean off.
- **Features span at least three LEDs, and waves ten or more.** Hairlines, grain,
  small text, and bloom vanish.
- **Animate from `dt`.** The render loop moves between 10 and 60 FPS. A fixed
  per-frame decay changes speed with load.
- **Music drives motion and structure first, brightness second.** A full-field
  flash on every beat is the fastest way to make people turn an effect off.
- **Good at the default settings.** Ship presets that differ in character, not
  only in color.

## Before you call it done

- `just sdk-check`, `just sdk-lint`, and the single build all pass, with no
  warnings about control ranges or unused uniforms.
- You have looked at a rendered capture or an effect sheet, not only at the source.
- It holds up with audio silent, with no input, and at every end of each slider.
- A new effect has a `cover.webp` (see `effects/screenshots/README.md`) and an
  entry in `docs/content/effects/catalog.md`.
- You say plainly that color on real hardware is unverified unless someone looked.
