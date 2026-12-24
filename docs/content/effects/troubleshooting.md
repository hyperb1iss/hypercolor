+++
title = "Effect troubleshooting"
description = "What each build and validation error means, and what to do when your effect is missing, black, frozen, or ignoring its controls."
weight = 150
template = "page.html"
+++

Find your symptom. The first half of this page covers errors that stop the build, and the second half covers effects that build and then misbehave.

If an effect somebody else wrote is the one giving you trouble, see [an effect froze or crashed](@/troubleshooting/performance.md#an-effect-froze-or-crashed) instead.

## The build stops

### "no effect definitions were registered"

```text
Metadata extraction failed for <path>: no effect definitions were registered
```

The build ran your file, and nothing in it called `canvas()`, `effect()`, or `face()`. Make that call at the top level of `main.ts`, not inside an `if` or a function that nobody calls. If the file is a helper, move it out of `main.ts` or put it in a folder of its own without one: `--all` builds every `effects/<id>/main.ts` it finds.

### "missing audio: true" or "missing input: true"

```text
Audio reactivity validation failed for <path>: effect uses audio helpers but is missing audio: true
Input reactivity validation failed for <path>: effect uses input helpers but is missing input: true
```

Hypercolor captures sound, keys, and pointer movement only for effects that ask. Add the flag to the options, which come after the draw function:

```typescript
import { audio, canvas } from "hypercolor";

export default canvas(
  "Pulse",
  { tint: "#ff2d95" },
  (ctx, _time, controls) => {
    const { width, height } = ctx.canvas;
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = controls.tint as string;
    ctx.fillRect(0, 0, width * audio().bassEnv, height);
  },
  { audio: true },
);
```

The check reads the text of `main.ts`, so two things can fool it:

- A comment that mentions `audio()` triggers the error. Delete the comment.
- A helper file that reads audio does **not** trigger it. The build passes and the effect hears silence. Set the flag yourself.

### "missing control uniforms"

```text
Shader binding validation failed for <path>: missing control uniforms iTrailLength
```

Every control of a shader effect needs a uniform to land in, except `asset` controls. The name is `i` plus the control's key with a capital first letter, so `trailLength` needs this in `fragment.glsl`:

```glsl
uniform float iTrailLength;
```

If the line is there and you still get the error, look at how it is written. The build only finds one uniform per line, with no qualifier such as `highp`.

If you want another name, set the control's `uniform` option to one that starts with `i`. Any other name fails with this same error. [GLSL effects](@/effects/glsl-effects.md#controls-become-uniforms) lists the type for each kind of control.

The build compares names only. It does not notice a wrong type, and it skips the check for a shader that declares no `i…` uniform at all. If a control does nothing, look there first.

### "Cannot infer control type"

A control written as a bare value has a shape the SDK does not recognize, such as an empty list or an object. [Controls](@/effects/controls.md#shorthand-inference) shows the shapes that work.

## The build warns

| Warning | What to do |
|---|---|
| `shader exposes uniforms with no controls` | The shader has an `i…` uniform that no control feeds, so it stays 0. Usually a typo in either name |
| `declares range … but its name triggers the magic speed normalization` | A control called `speed` is converted for you, and the conversion expects a range of 1 to 10. Use that range, or pass `normalize: 'none'` ([details](@/effects/controls.md#auto-normalized-speed)) |
| `cover.webp … keep them under 256KB` | Shrink the image. The daemon ignores a cover over about 750 KB |
| `font embed: …` | The font could not be put into the file, so the face uses a system font |

The build does not check your TypeScript types and does not compile shaders. Run `bunx tsc --noEmit` for the first. Shader errors show up when the effect runs, in the [console](#the-effect-is-black-or-frozen).

## Artifact validation errors

`bunx hypercolor validate` checks built files, and both install commands run the same checks first. An error blocks the install:

| Code | Fix |
|---|---|
| `MISSING_RENDER_SURFACE` | The page needs `<canvas id="exCanvas">`, or `<div id="faceContainer">` for a face. Built files always have one, so this means a [raw HTML](@/effects/raw-html.md) page with another id |
| `MISSING_TITLE` | Add a `<title>`. It is the effect's name |
| `MISSING_SCRIPT` | Add an inline `<script>` |
| `INVALID_CONTROL_TYPE` | Use a [known control type](@/effects/raw-html.md#controls-as-meta-tags) |
| `DUPLICATE_CONTROL_ID` | Give each control its own key |
| `INVALID_CONTROL_RANGE` | Make the minimum smaller than the maximum. In shorthand the order is `[min, max, default]` |
| `MISSING_COMBOBOX_VALUES` | Give the dropdown at least one option |
| `INVALID_MEDIA_KIND` | Use `any`, `image`, `video`, or `lottie` |
| `DUPLICATE_PRESET_ID` | Two presets share a name or an `id`. Rename one |
| `INVALID_PRESET_JSON` | Fix the JSON in the preset's `preset-controls` attribute |
| `INVALID_CANVAS_WIDTH`, `INVALID_CANVAS_HEIGHT` | Use a positive whole number, or remove the size and read it every frame |

Warnings do not block anything unless you add `--strict`:

| Code | Meaning |
|---|---|
| `DEFAULT_OUT_OF_RANGE` | A control starts outside its own range |
| `UNKNOWN_PRESET_CONTROL` | A preset sets a control that does not exist. Often a leftover from a rename |
| `INVALID_PRESET_COMBOBOX_VALUE` | A preset picks an option the dropdown does not have |
| `EXTERNAL_ASSET_REFERENCE` | The page loads a script or stylesheet from elsewhere. Effects have [no network access](@/effects/raw-html.md#using-the-network) unless they ask for it |
| `INVALID_AUDIO_META` | `audio-reactive` must be `true` or `false` |
| `MISSING_VERSION`, `MISSING_DESCRIPTION`, `MISSING_PUBLISHER` | The page lacks that `<meta>` tag |

Passing these checks means the file is well formed. It does not mean the script runs.

## The effect is not in the list

**You used `bun run ship`.** It copies the file into your user effects folder. Hypercolor watches that folder, but not if it was created after Hypercolor started. Run `hypercolor effects rescan` once. On macOS and Windows, use `bun run ship:daemon`, because `ship` copies to a folder Hypercolor does not read there.

**You used `bun run ship:daemon`.** The command prints an error if the upload failed. Check that Hypercolor is running on the address it used, `http://127.0.0.1:9420` unless you changed it.

**It is a display face.** Faces do not appear among the effects. Select a screen in Studio to assign one.

**It is there twice.** Running `ship` again adds a second copy with a number at the end. Delete the extra file and use `ship:daemon` while you work.

## The effect is black or frozen

Start with what your script printed:

```bash
hypercolor effects console --level warn
```

| Message | Cause |
|---|---|
| `Failed to initialize …` with `Shader compile failed` | An error in your GLSL. If you use a [built-in color helper](@/effects/glsl-effects.md), the build inserts it into the shader, so line numbers below it are higher than in your file |
| `controls.palette is not a function` | The control is a plain dropdown. See [below](#palette-is-not-a-function) |
| `… is undefined` | A control key is misspelled, or the first frame ran before something it needs was ready |

In a raw HTML page, one error inside your frame function ends the animation for good unless you ask for the next frame first. SDK effects keep trying, so the same error repeats.

If the console is empty, look at the picture itself:

```bash
hypercolor effects capture -o now.png
```

- **The picture is fine and the lights are dark.** The problem is outside your effect: brightness, output power, or the [layout](@/studio/layouts.md). [Everything is dark](@/troubleshooting/common-issues.md#everything-is-dark) goes through them.
- **The picture is black.** Check for colors with an alpha of 0, for shapes drawn outside the canvas, and, if the effect needs sound, for silence.
- **The picture fills only the top-left corner.** The effect assumes a canvas size. Read `ctx.canvas.width` and `ctx.canvas.height` every frame.

## A control does nothing

- **You read it once, outside the draw function.** Read `controls.speed` inside the frame every time. Values taken in the setup function never change.
- **You used the label instead of the key.** The value of `trailLength: num("Trail Length", …)` is `controls.trailLength`.
- **You are changing another copy.** Two zones that run the same effect have separate settings.

### Palette is not a function

Only `paletteControl()` gives you a function to sample. A list of strings, or `combo()`, gives you the name of the selected option, even when the control is called `palette`:

```typescript
import type { PaletteFn } from "hypercolor";
import { canvas, paletteControl } from "hypercolor";

export default canvas(
  "Flow",
  { palette: paletteControl("Palette", ["SilkCircuit", "Aurora", "Fire"]) },
  (ctx, time, controls) => {
    const palette = controls.palette as PaletteFn;
    ctx.fillStyle = palette(0.5 + 0.5 * Math.sin(time));
    ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  },
);
```

If everything comes out magenta, the name is not a [registered palette](@/effects/palettes.md#the-registry).

## It ignores the music

1. Open the console and check for errors.
2. Check that the effect sets `audio: true`, above all if a helper file reads the audio.
3. Check that the zone has **React to audio** turned on. Its menu in Studio has the switch.
4. Try a built-in effect such as Audio Pulse. If that one is still too, sound is not reaching Hypercolor, and [audio setup](@/guide/audio-setup.md) helps.

## It looks wrong on the lights

| Symptom | Where to look |
|---|---|
| Colors look pale or white | [Color science](@/effects/color-science.md) |
| Fine detail disappears or flickers | Shapes are smaller than the gap between LEDs. Make them span at least three |
| Speed or trail length changes by itself | Something moves by a fixed amount per frame. See [performance](@/effects/performance.md#move-with-time-not-with-frames) |
| Old frames never go away | `canvas()` effects are not cleared for you. Paint a background first |
| It moves the wrong way on one device | The [layout](@/studio/layouts.md) places that device turned around |
