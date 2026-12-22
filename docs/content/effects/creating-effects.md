+++
title = "Creating effects"
description = "Make your first Hypercolor effect: scaffold a workspace, write a draw function, build it, and see it on your lights or in the preview."
weight = 20
template = "page.html"
+++

This page takes you from an empty folder to an effect of your own running in Hypercolor. You need [Bun](@/effects/setup.md#install-bun) and a running Hypercolor. You do not need any RGB hardware, because the app shows a live preview of everything it renders.

You will write a canvas effect: a TypeScript function that draws a picture, many times a second. Hypercolor stretches that picture over your layout and gives each LED the color underneath it. If you would rather write a shader, a face for an LCD, or plain HTML, [the overview](@/effects/_index.md#pick-an-authoring-path) compares the options. Shaders and faces build and install with the same steps as below. A plain HTML effect needs no build: [install the file itself](@/effects/publishing.md).

## Scaffold a workspace

```bash
bun create hypercolor my-effects --template canvas --first aurora
cd my-effects
```

You now have a project with one starter effect in `effects/aurora/main.ts`. [Setup](@/effects/setup.md) explains the other files and the other templates.

## Write the effect

Open `effects/aurora/main.ts`. The starter in it already works, so you can skip ahead and build it. To see how an effect fits together, replace it with this one, which drifts three soft lights over a dark background:

```typescript
import { canvas, num, paletteControl } from "hypercolor";
import type { PaletteFn } from "hypercolor";

export default canvas(
  "Aurora",
  {
    palette: paletteControl("Palette", ["Aurora", "SilkCircuit", "Ember"]),
    size: num("Size", [10, 100], 60),
    speed: num("Speed", [1, 10], 5),
  },
  (ctx, time, controls) => {
    const { width, height } = ctx.canvas;
    const color = controls.palette as PaletteFn;
    const size = (controls.size as number) / 100;
    const speed = controls.speed as number;

    // Paint over the last frame with a dark floor.
    ctx.fillStyle = "#04050a";
    ctx.fillRect(0, 0, width, height);

    // Three soft lights that drift at different rates.
    for (let i = 0; i < 3; i++) {
      const angle = time * speed * (0.5 + i * 0.2) + i * 2;
      const x = width * (0.5 + 0.4 * Math.sin(angle));
      const y = height * (0.5 + 0.35 * Math.cos(angle * 0.7));
      const radius = Math.min(width, height) * size;

      const glow = ctx.createRadialGradient(x, y, 0, x, y, radius);
      glow.addColorStop(0, color(i / 2, 0.9));
      glow.addColorStop(1, color(i / 2, 0));
      ctx.fillStyle = glow;
      ctx.fillRect(0, 0, width, height);
    }
  },
  {
    author: "Your Name",
    description: "Soft lights drifting over a dark floor",
    presets: [
      {
        name: "Embers",
        description: "Small, slow, and warm",
        controls: { palette: "Ember", size: 35, speed: 2 },
      },
    ],
  },
);
```

`canvas()` takes four things:

1. **A name**, shown in the app.
2. **Controls**, which become the sliders and pickers people use to adjust the effect. Each one arrives in your draw function under the same key. [Controls](@/effects/controls.md) lists every kind.
3. **A draw function**, called once per frame with a standard [Canvas2D context](https://developer.mozilla.org/en-US/docs/Web/API/CanvasRenderingContext2D), the time in seconds, and the current control values.
4. **Options**: author, description, presets, and what the effect reacts to.

Three habits make an effect behave on every rig:

- **Read the canvas size every frame.** It is 640 by 480 by default, but people can change it while your effect runs. A layer that covers only some of the outputs can get a different shape again.
- **Move with `time`, not with a frame counter.** Hypercolor lowers its frame rate when the machine is busy, and motion based on `time` keeps its speed.
- **Clear the canvas yourself.** Nothing wipes it between frames. An opaque fill starts clean, and a translucent one leaves trails.

Bright white areas and pale colors look washed out on LEDs. A dark background with a few saturated shapes works much better. [Color science](@/effects/color-science.md) explains why.

## Build and check it

```bash
bun run build
bun run validate
```

The build bundles your code, its palettes, and its controls into one HTML file, `dist/aurora.html`. `validate` checks that Hypercolor will accept it:

```text
aurora.html

PASS  Render surface + title + script

Result: PASS
```

If the build stops with an error, [effect troubleshooting](@/effects/troubleshooting.md) explains the common ones.

{% <callout type="warning" title="Reacting to sound or input"> %}
An effect that reads audio must set `audio: true` in its options, and one that reads the keyboard, mouse, or touch must set `input: true`. The build fails if you forget, but it checks only `main.ts`. If a helper file does the reading, nothing warns you and the effect gets no data. See [audio](@/effects/audio.md) and [input and touch](@/effects/typescript-effects.md#input-and-touch).
{% </callout> %}

## Put it on your lights

With Hypercolor running, upload the effect:

```bash
bun run ship:daemon
```

```text
✓ /home/you/my-effects/dist/aurora.html → /home/you/.local/share/hypercolor/effects/user/aurora.html (Aurora, 3 controls)
```

Open the app or `http://localhost:9420`, go to **Effects**, find Aurora, and click it. It starts on your lights and in the preview, and the controls you declared appear next to it.

{{< img path="img/ui/ui-effect-controls.webp" alt="The Effects page with an effect selected, showing its live preview and the panel of controls it declares" />}}

You can do the same from a terminal with the `hypercolor` command that ships with the app:

```bash
hypercolor effects activate aurora
```

{% <callout type="info" title="Two commands with the same name"> %}
`bunx hypercolor`, which the workspace scripts use, is the authoring tool: it builds and installs effects. The `hypercolor` command installed with the app controls the running system: it applies effects, changes controls, and manages scenes.
{% </callout> %}

## Change it

Edit the source, then build and upload again:

```bash
bun run build && bun run ship:daemon
```

Uploading the same file name replaces the effect. If it is running, your lights switch to the new version right away, so apply it only once.

If the effect stays black or freezes, ask what the script printed:

```bash
hypercolor effects console --level warn
```

Line numbers in the output refer to the built file in `dist/`, not to `main.ts`. [Dev workflow](@/effects/dev-workflow.md) has more ways to iterate, including rebuilding on every save.

## Where to go next

- [TypeScript canvas effects](@/effects/typescript-effects.md): effects that remember things between frames, trails, keyboard and touch input.
- [Controls](@/effects/controls.md) and [palettes](@/effects/palettes.md): everything you can let people adjust.
- [Audio](@/effects/audio.md): which field to use for a kick, a melody, or a slow swell.
- [GLSL shader effects](@/effects/glsl-effects.md) and [display faces](@/effects/display-faces.md): the other things a workspace can build.
- [Write an effect live with an agent](@/agents/workflows.md#workflow-c-write-an-effect-live): let an AI agent write, install, and look at the effect for you.
