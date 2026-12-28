+++
title = "Prompting a model"
description = "A prompt that gives any coding model what it needs to write a Hypercolor effect, and how to check what comes back."
weight = 170
template = "page.html"
+++

Coding models can write canvas animations, but they do not know Hypercolor's SDK, and they design for a monitor. The result tends to be pale, too detailed, and full of functions that do not exist. The prompt on this page supplies the missing facts.

{% <callout type="tip" title="If your agent can run commands"> %}
Skip the copying and pasting. Give it the [effect-livecoding skill](https://github.com/hyperb1iss/hypercolor/tree/main/crates/hypercolor-skills/guides/effect-livecoding), and it can install each version, read the errors, look at the picture, and fix what it sees. [Write an effect live](@/agents/workflows.md#workflow-c-write-an-effect-live) shows the same loop over MCP.
{% </callout> %}

## The prompt

You need a [workspace](@/effects/setup.md) to build the result. Fill in the first part and leave the rest as it is.

```text
Write a lighting effect for Hypercolor. It draws on a canvas, and Hypercolor
reads the color of that canvas at the position of each LED on keyboards,
strips, fans, and lamps.

WHAT I WANT
- Name: <display name>
- File: effects/<folder-name>/main.ts
- Look and motion: <what it shows, how it moves, how it should feel>
- Colors: <a palette name, specific colors, or "your choice">
- Reacts to music: <yes or no>
- Mostly seen on: <keyboard, LED strip, fans and rings, a mix>

THE API
Use the "hypercolor" package and nothing else. This is all you need of it:

  import type { PaletteFn } from "hypercolor";
  import {
    audio, canvas, color, combo, num, paletteControl, toggle,
  } from "hypercolor";

  export default canvas.stateful(name, controls, setup, options);

controls is an object. Its keys are how you read the values later.
  num(label, [min, max], default, { step?, group?, tooltip? })
  color(label, "#rrggbb", { group?, tooltip? })
  toggle(label, true or false, { group?, tooltip? })
  combo(label, ["One", "Two"], { default?, group?, tooltip? })
      gives you the chosen string
  paletteControl(label, ["Aurora", "Ember"], { default?, group?, tooltip? })
      gives you a function: palette(t, alpha?) returns a CSS color.
      t goes from 0 to 1.
      Names that exist: SilkCircuit, Aurora, Cyberpunk, Vaporwave, Synthwave,
      Ocean, Deep Sea, Forest, Sunset, Fire, Lava, Ember, Ice, Midnight
  A control with the key "speed" must have the range [1, 10]. You receive a
  multiplier instead of the slider value: 5 arrives as 1.

setup is () => (ctx, time, controls) => void. It runs once, and the function
it returns runs every frame.
  ctx is a CanvasRenderingContext2D. time is in seconds.
  controls values are typed unknown, so cast them: controls.size as number,
  controls.palette as PaletteFn.

options is { description, author, category, audio, presets }.
  category: ambient, audio, generative, particle, scenic, or fun
  audio: true is required if you call audio()
  presets: [{ name, description, controls: { every control key: a value } }]

audio() returns the current analysis. Call it every frame. All from 0 to 1:
  bassEnv, midEnv, trebleEnv   smooth level of each band
  levelShort                   smooth overall level
  beatPulse, onsetPulse        jump up on a beat or any attack, then fade
  beatConfidence               how steady the beat is
  melBandsNormalized           24 values, low to high

RULES
- Read ctx.canvas.width and ctx.canvas.height every frame. They can change.
- Nothing clears the canvas. Paint an opaque background each frame, or fade
  the last frame for trails.
- The frame rate varies between 10 and 60. Keep the previous time, compute
  dt = Math.min(time - last, 0.1), and base all motion, fading, and smoothing
  on it. For a fade use an alpha of 1 - Math.exp(-rate * dt).
- Saturated colors: the smallest of R, G, B stays under 30 percent of the
  largest, unless something is meant to be white. Pull green down in yellows.
- Leave part of the picture dark.
- Big shapes. No thin lines, text, grain, or fine texture.
- Music changes size, speed, or position first and brightness second. Never
  flash the whole canvas on a beat. It must still move in silence.
- 3 to 6 controls that each make a visible difference, sorted into groups.
  The defaults must look finished.
- 3 presets with different moods, each setting every control.
- TypeScript that passes strict type checking.

Reply with the complete file and nothing else.
```

An example of the first part, filled in:

```text
- Name: Ember Halo
- File: effects/ember-halo/main.ts
- Look and motion: a molten ring that turns slowly and throws off flares that
  cool as they drift outward. Heavy and calm.
- Colors: the Ember palette, with Lava and Sunset to choose from
- Reacts to music: yes. Bass swells the ring, attacks release flares
- Mostly seen on: fans and rings
```

Describe a scene and how it moves. "A molten ring that throws off flares" gives a model something to build. "Something cool and energetic" gets you the same plasma as everyone else.

### For a shader

Shaders suit pictures where every pixel is computed, such as noise, tunnels, and plasma. Take out the lines about `canvas.stateful`, `setup`, and `paletteControl`, the rules about reading `ctx.canvas`, clearing, and `dt`, and the last line. Put this in their place:

```text
Write two files: effects/<folder-name>/main.ts and
effects/<folder-name>/fragment.glsl.

  import { color, combo, effect, num, toggle } from "hypercolor";
  import shader from "./fragment.glsl";

  export default effect(name, shader, controls, options);

The shader is GLSL ES 3.00: "#version 300 es" on the first line, then
"precision highp float;" and one "out vec4 fragColor".
Uniforms you always have: float iTime (seconds), vec2 iResolution (pixels).
Every control needs a uniform named i plus its key with a capital letter:
  num    -> float (key "glow"  -> uniform float iGlow)
  color  -> vec3  (key "tint"  -> uniform vec3 iTint)
  combo  -> int, the position in the list
  toggle -> int, 0 or 1
With audio: true you can declare these float uniforms, from 0 to 1:
iAudioLevel, iAudioBass, iAudioMid, iAudioTreble, iAudioBeatPulse,
iAudioOnsetPulse.
Compute everything from iTime. Reply with both complete files and nothing else.
```

## Give it an example

A model copies good habits from good code. Paste one of these below the prompt and ask it to match the structure, not the look:

| File in the Hypercolor repository | Shows |
|---|---|
| [`meteor-storm/main.ts`](https://github.com/hyperb1iss/hypercolor/blob/main/sdk/src/effects/meteor-storm/main.ts) | Particles that move with time |
| [`iris/main.ts`](https://github.com/hyperb1iss/hypercolor/blob/main/sdk/src/effects/iris/main.ts) | Careful use of sound |
| [`borealis/`](https://github.com/hyperb1iss/hypercolor/tree/main/sdk/src/effects/borealis) | A shader and its controls |

## Check what comes back

```bash
bunx tsc --noEmit            # finds functions the model made up
bun run build                # finds missing uniforms, and missing flags in main.ts
bun run ship:daemon          # sends it to Hypercolor
hypercolor effects activate "Ember Halo"
hypercolor effects console --level warn
```

If one of these reports an error, paste it back to the model as it is. [Troubleshooting](@/effects/troubleshooting.md) explains the build errors.

Then look at your lights and try to break it:

- Move every slider to both ends. Each one should change something you can see, and none should ruin the picture.
- Switch between the presets. They should look like different moods, not like small adjustments.
- Pause the music. Something should still be happening.
- Play something loud with a hard beat. It should not turn white or strobe.

When something is off, say what you see on the lights and not what you think the code should do: "the ring is almost white on my fans" or "on the strip I only see flicker". If you can, attach a picture from `hypercolor effects capture -o now.png`.

If you work in the Hypercolor repository, the `effect-reviewer` agent in `.agents/agents/` reads an effect and checks it against the same rules.
