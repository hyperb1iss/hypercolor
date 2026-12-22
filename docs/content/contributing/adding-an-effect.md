+++
title = "Adding an effect"
description = "Contribute an effect to Hypercolor: where the files go, how to build and check it, cover art, and what reviewers look for."
weight = 20
+++

This page takes an effect from your editor to a pull request against `main`. If you are making an effect for yourself, or to share on your own, [creating effects](@/effects/creating-effects.md) is the better start. You do not need a copy of this repository for that.

## Choose where it belongs

| Kind | Source | When to choose it |
|---|---|---|
| Canvas or shader effect | `sdk/src/effects/<id>/` | Almost always |
| Display face | `sdk/src/faces/<id>/` | It fills an LCD instead of lighting LEDs |
| Native Rust effect | `crates/hypercolor-core/src/effect/builtin/` | It has to work in a build without Servo, or it wraps an engine feature |

Look through the [catalog](@/effects/catalog.md) first. An effect that adds a new kind of motion or a new way to use sound is much easier to say yes to than another variation on plasma.

## Canvas and shader effects

### Files

```text
sdk/src/effects/your-effect/
├── main.ts          # calls canvas() or effect()
├── fragment.glsl    # shader effects only
└── cover.webp       # card art
```

The folder name becomes the name of the built file, and the effect's id comes from it. Pick one you can live with, because saved scenes refer to the id.

A small canvas effect looks like this:

```typescript
import type { PaletteFn } from "hypercolor";
import { canvas, num, paletteControl } from "hypercolor";

export default canvas(
  "Slow Tide",
  {
    speed: num("Speed", [1, 10], 4, { group: "Motion" }),
    palette: paletteControl("Palette", ["Aurora", "Ocean", "Fire"], { group: "Color" }),
  },
  (ctx, time, controls) => {
    const { width, height } = ctx.canvas;
    const palette = controls.palette as PaletteFn;
    const speed = controls.speed as number;

    const drift = time * speed * 0.05;
    for (let x = 0; x < width; x += 8) {
      const t = 0.5 + 0.5 * Math.sin((x / width) * Math.PI * 2 + drift * Math.PI * 2);
      ctx.fillStyle = palette(t);
      ctx.fillRect(x, 0, 8, height);
    }
  },
  {
    description: "Wide bands of color that slide across the rig",
    author: "Your Name",
    category: "ambient",
    presets: [{ name: "Embers", controls: { speed: 2, palette: "Fire" } }],
  },
);
```

[TypeScript effects](@/effects/typescript-effects.md), [GLSL effects](@/effects/glsl-effects.md), and [display faces](@/effects/display-faces.md) cover the SDK itself.

### Build and look at it

```bash
just effect-build your-effect     # or: just face-build your-face
just sdk-check
just sdk-lint
```

The build writes `effects/hypercolor/your-effect.html`. That folder is generated. Never edit it or commit it. The build does not check types, which is why `just sdk-check` is on the list.

Install the file on your daemon and turn it on:

```bash
hypercolor effects install effects/hypercolor/your-effect.html --activate
hypercolor effects console --level warn
```

The second command shows errors your script threw while running. Repeat the install after each build. The running effect picks up the new version, so you only need `--activate` once.

For an effect that reacts to keys or touch, `just effect-sheet your-effect --device huntsman` draws a contact sheet of it under scripted input, including how it looks once sampled down to a keyboard.

### Cover art

The image beside `main.ts` is the card people see when they browse. The build embeds it in the effect file.

Taking the pictures disturbs the daemon you take them on. `just capture-screenshots` puts your effect on the primary zone, then clears the lighting of **every** zone, and it does not put anything back. Give it something you can lose:

- **On Linux, a private daemon.** The [private daemon recipe](https://github.com/hyperb1iss/hypercolor/blob/main/.agents/skills/running-hypercolor/references/private-daemon.md) starts one beside your own that drives no lights. Put its `nsenter` prefix in front of the capture command below.
- **Anywhere else, a scene of your own.** Your lights still change while it runs, but the scene takes the changes, and deleting it brings back what was there. Run `hypercolor scenes create "Covers"` and `hypercolor scenes activate "Covers"` before the capture, and `hypercolor scenes delete "Covers" --yes` after it.

Then capture, save, and rebuild:

```bash
just capture-screenshots --effect slow-tide
just sync-covers --effect your-effect
just effect-build your-effect
```

The first command wants the effect's display name in lowercase with hyphens, so "Slow Tide" becomes `slow-tide`. The other two want the folder name.

The capture leaves its best frames in `effects/screenshots/drafts/slow-tide/`. Look at them before you go on. `just sync-covers` shrinks the top pick and saves it as `cover.webp`, which you commit. If the effect already has a cover, add `--force` to replace it. The [screenshots README](https://github.com/hyperb1iss/hypercolor/blob/main/effects/screenshots/README.md) covers effects that need sound or key presses, and faces.

Covers are at most 960 pixels wide. The build warns when one is over 256 KB, and the daemon ignores one over about 750 KB. It also ignores a cover given as a web address, so that showing a card never contacts another server. For an effect without one, the daemon takes its own picture the first time the effect has had the scene to itself for a few seconds.

## Native Rust effects

[Native Rust effects](@/effects/native-rust-effects.md) has a complete example, the registration steps, and how to test. Say in your pull request why the effect has to be native.

## Add it to the catalog

List your effect in `docs/content/effects/catalog.md`, under its category.

## What reviewers look for

The `effect-reviewer` agent in `.agents/agents/` checks most of this list. Run it before you open the pull request if you work with a coding agent.

**It looks good on LEDs.** Colors are saturated or deliberately white. Part of the frame stays dark. Shapes are big enough to survive sampling. [Color science](@/effects/color-science.md) has the reasoning.

**It moves with time.** Motion, fades, and decay all use elapsed seconds, so the effect looks the same at 10 FPS and at 60. See [effect performance](@/effects/performance.md).

**It adapts.** It reads the canvas size every frame and holds up on a keyboard, a long strip, and a small ring.

**Sound changes the motion first.** A beat that flashes the whole canvas is hard to live with. The effect also has something to do in silence. See [audio](@/effects/audio.md).

**The controls earn their place.** Each one changes something you can see, the defaults look finished, and the presets differ in mood.

**You looked at it.** Tell us what hardware you saw it on. If you only saw the preview, say so. That is fine, and it helps us know what to check.

## Open the pull request

| Kind | Checks to run | Title |
|---|---|---|
| Canvas, shader, or face | `just sdk-lint && just sdk-check && just sdk-build`, and `just effects-build` | `feat(effects): add slow tide` |
| Native | `just verify` | `feat(builtin): add slow tide` |

Include a screenshot or a short clip. The [contributing guide](@/contributing/_index.md) covers setup and everything that applies to all pull requests.
