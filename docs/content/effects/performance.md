+++
title = "Effect performance"
description = "Write effects that look the same at every frame rate, find out what a slow one costs, and make it cheaper."
weight = 160
template = "page.html"
+++

Hypercolor renders at up to 60 frames per second and slows down by itself when the computer is busy. A good effect looks the same at 10 FPS as at 60, only less smooth, and leaves room for everything else that is running.

This page is for people writing effects. If your lights stutter and you want them to stop, read [low FPS and stuttering](@/troubleshooting/performance.md).

## How the frame rate changes { #how-tiers-shift }

The engine renders at 60, 45, 30, 20, or 10 FPS. After two slow frames in a row it drops one step. It climbs back one step after five seconds in which frames took no more than 70% of the time they have now and would also have fit into the shorter time of the next step. The **Frame rate** setting is the most it will use. [Adaptive FPS](@/architecture/render-pipeline.md#adaptive-fps) has the exact budgets.

## Move with time, not with frames

Anything you change by a fixed amount per frame changes speed whenever the frame rate does.

For motion that depends only on the clock, compute it from `time`, the seconds since your effect started. For anything that builds up, such as particles, keep the previous time and work out how much has passed:

```typescript
import { canvas, num } from "hypercolor";

export default canvas.stateful(
  "Drifter",
  { drift: num("Drift", [10, 200], 60) },
  () => {
    let x = 0;
    let last: number | undefined;

    return (ctx, time, controls) => {
      const { width, height } = ctx.canvas;
      const dt = Math.min(time - (last ?? time), 0.1);
      last = time;

      x = (x + (controls.drift as number) * dt) % width;

      // Fade the last frame by the same amount per second at any frame rate.
      ctx.fillStyle = `rgba(0, 0, 0, ${1 - Math.exp(-6 * dt)})`;
      ctx.fillRect(0, 0, width, height);

      ctx.fillStyle = "#00e5ff";
      ctx.fillRect(x, 0, width * 0.08, height);
    };
  },
);
```

The limit on `dt` matters after a pause: without it, everything jumps forward at once.

Fades are the part people miss. A trail drawn with a fixed `rgba(0, 0, 0, 0.1)` is six times longer at 10 FPS than at 60. The same goes for smoothing, so replace `value += (target - value) * 0.1` with `value += (target - value) * (1 - Math.exp(-rate * dt))`. The SDK's `smoothed()` does that for you.

In a shader, `iTime` is the same clock. In [native Rust effects](@/effects/native-rust-effects.md), use `time_secs` and `delta_secs`.

## What a slow effect costs

HTML effects draw in the background, and the engine shows the newest finished picture from each. If yours takes 40 ms per frame, the lights keep running and your effect updates less often.

It still costs other things. All HTML effects and [display faces](@/effects/display-faces.md) take turns on one thread, so a slow page makes the others wait. Heavy shaders share the graphics card with the engine's own work, and that can bring the whole rig down a step. The same effect in two zones is drawn twice.

A native Rust effect runs inside the frame itself. Every millisecond it takes comes straight out of the budget, which is 16.6 ms at 60 FPS for everything together.

## Make it cheaper

**Draw less.** LEDs cannot show fine detail, so work spent on it is lost twice. Fewer, larger shapes look better on hardware and cost less. [Color science](@/effects/color-science.md) shows what survives.

**Use a shader for per-pixel work.** If you loop over pixels with `createImageData` and `putImageData`, a [GLSL effect](@/effects/glsl-effects.md) does the same on the graphics card. Shaders run as WebGL2, so layered noise and raymarching still need restraint: lower the number of steps before anything else.

**If you must loop, loop over less.** Draw into a small offscreen canvas and scale it up with `drawImage`. A canvas a quarter as wide and a quarter as tall has one sixteenth of the pixels.

**Build once.** Create buffers, particle arrays, and lookup tables in the setup function and reuse them. Rebuild them only when the canvas size changes.

**Read the canvas size every frame.** People can change it while your effect runs, and the cost of anything that touches every pixel changes with it. The default is 640×480.

**Watch your loops grow.** A particle count that comes from a slider should have a ceiling you have tried on a slow machine, with the slider at its maximum.

## Measure it

Put your effect on, wait ten seconds, and look at the `Render` lines:

```bash
hypercolor status
```

Compare the tier with what you get from a simple effect such as `rainbow`. If the tier drops with yours and recovers without it, the effect is too heavy.

For the time a single page takes to draw, ask for the running totals twice, ten seconds apart:

```bash
hypercolor status -j | jq '.effect_health | {servo_render_requests_total, servo_render_frame_total_ms}'
```

Divide the difference in milliseconds by the difference in requests. The totals cover every HTML effect and face that is running, so remove the others first if you want a clean number.

The `latest_frame` object in the same output times each stage of the last frame. `producer_render_ms` is where native effects show up, and `composition_ms` is the cost of blending layers.

{% <callout type="info"> %}
When nothing receives the frames (no lights connected and no preview open), Hypercolor stops drawing. Effect time stops too, and your effect picks up where it left off. That is why a measurement needs a connected device or an open preview.
{% </callout> %}

## Before you ship

- It looks right with **Frame rate** set to 10 in **Settings → Performance**, only less smooth.
- It holds its frame rate with every slider at its most expensive end.
- It keeps working when the canvas size changes while it runs.
- It does not flash the whole canvas on every beat. [Audio](@/effects/audio.md#pick-the-right-field) has better ways to show one.
