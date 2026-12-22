+++
title = "TypeScript canvas effects"
description = "How canvas effects work: the draw function, time, state between frames, canvas size, palettes, sound, keys and touches, the screen, and trails."
weight = 30
template = "page.html"
+++

A canvas effect is a function that draws one frame with the browser's Canvas 2D API. Hypercolor calls it for every frame, reads the picture at the position of each LED, and sends the colors to your devices. This page explains what your function receives and what you can rely on. If you have not built an effect before, start with [your first effect](@/effects/creating-effects.md).

```typescript
import { canvas, num, paletteControl } from "hypercolor";
import type { PaletteFn } from "hypercolor";

export default canvas(
  "Drift",
  {
    palette: paletteControl("Palette", ["Aurora", "Ember", "Ocean"]),
    bands: num("Bands", [1, 6], 2, { step: 1 }),
  },
  (ctx, time, controls) => {
    const { width, height } = ctx.canvas;
    const color = controls.palette as PaletteFn;
    const bands = controls.bands as number;

    ctx.fillStyle = "#04050a";
    ctx.fillRect(0, 0, width, height);

    const steps = 48;
    for (let i = 0; i < steps; i++) {
      const place = i / steps;
      const wave = 0.5 + 0.5 * Math.sin(place * bands * Math.PI * 2 - time);
      ctx.fillStyle = color(place, wave * wave);
      ctx.fillRect(place * width, 0, width / steps + 1, height);
    }
  },
  { description: "Soft bands of light drifting sideways" },
);
```

Each effect is one module with one `export default canvas(...)`. The build turns it into a single HTML file.

{{< img path="img/effects/fiberflies.webp" alt="Fiberflies, a canvas effect that remembers its particles from frame to frame: glowing dots drifting through a dark field" />}}

## The `canvas()` call

```typescript
canvas(name, controls, draw, options?)
canvas.stateful(name, controls, factory, options?)
```

| Argument | What it is |
| --- | --- |
| `name` | The name people see in the app |
| `controls` | The settings people can change. See [controls](@/effects/controls.md) |
| `draw` | Your draw function |
| `factory` | A function that returns your draw function. See [below](#remember-things-between-frames) |
| `options` | What the effect is and what it needs. All optional |

The options:

| Option | What it does |
| --- | --- |
| `description`, `author` | Shown with the effect in the app |
| `category` | Where the app files it, such as `"ambient"` |
| `presets` | Named sets of control values. See [presets](@/effects/controls.md#presets) |
| `audio: true` | The effect reacts to [sound](#sound) |
| `input: true` | The effect reacts to [keys, the mouse, and touches](#input-and-touch) |
| `screen: true` | The effect reacts to [what is on your screen](#screen) |

Your draw function receives three arguments:

- `ctx`: a standard Canvas 2D context. The canvas size comes from `ctx.canvas`.
- `time`: seconds, as a decimal number. It stops while output is paused. Use it for differences and cycles, and do not count on it starting at 0.
- `controls`: the current value of every control, under the key you gave it.

## Remember things between frames

A draw function that takes arguments starts from nothing on every frame. For particles, trails, or anything else that has to persist, use `canvas.stateful()` and pass a function that returns the draw function. Hypercolor calls the outer one once, when the effect starts, and the inner one on every frame:

```typescript
import { canvas, num } from "hypercolor";

interface Fly {
  x: number;
  y: number;
  phase: number;
}

export default canvas.stateful(
  "Fireflies",
  { count: num("Count", [5, 80], 30, { step: 1 }) },
  () => {
    const flies: Fly[] = Array.from({ length: 80 }, () => ({
      x: Math.random(),
      y: Math.random(),
      phase: Math.random() * Math.PI * 2,
    }));

    return (ctx, time, controls) => {
      const { width, height } = ctx.canvas;
      const size = Math.min(width, height) * 0.05;

      ctx.fillStyle = "#04050a";
      ctx.fillRect(0, 0, width, height);

      ctx.fillStyle = "#ffb000";
      for (const fly of flies.slice(0, controls.count as number)) {
        ctx.globalAlpha = 0.5 + 0.5 * Math.sin(time * 2 + fly.phase);
        ctx.beginPath();
        ctx.arc(fly.x * width, fly.y * height, size, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.globalAlpha = 1;
    };
  },
);
```

Plain `canvas()` accepts this form too: it treats a function without arguments as the outer one. TypeScript cannot work out the types of the inner arguments there, so `canvas.stateful()` saves you from writing them.

## Motion that does not jump

`time * speed` looks right until someone moves the speed slider. The new speed is then applied to all the time that has already passed, and the picture leaps to a new place. Add up the movement instead, one frame at a time:

```typescript
import { canvas, num } from "hypercolor";

export default canvas.stateful(
  "Sweep",
  { speed: num("Speed", [1, 10], 5) },
  () => {
    let last: number | undefined;
    let position = 0;

    return (ctx, time, controls) => {
      const dt = Math.min(time - (last ?? time), 0.1);
      last = time;
      position = (position + dt * 0.2 * (controls.speed as number)) % 1;

      const { width, height } = ctx.canvas;
      ctx.fillStyle = "#0d0221";
      ctx.fillRect(0, 0, width, height);
      ctx.fillStyle = "#80ffea";
      ctx.fillRect(position * width, 0, width * 0.2, height);
    };
  },
);
```

`dt` is the time since the last frame. The limit of 0.1 seconds keeps a long pause from turning into one big step.

Always move by time, never by a fixed amount per frame. Hypercolor lowers and raises its frame rate to suit the work it has to do, so a fixed step makes the effect run at a different speed on another computer. The SDK has helpers for eased and springy movement in its [motion section](@/effects/sdk-api-reference.md#motion).

## Canvas size

The canvas is 640×480 unless someone changes it in the settings, and it can change while your effect runs. An effect that covers only part of a zone gets a canvas shaped like the devices it covers, so a light strip might give you one that is very wide and only a few pixels tall. Read the size on every frame, and measure everything as a share of it:

```typescript
const { width, height } = ctx.canvas;
const unit = Math.min(width, height);
const radius = unit * 0.2;
```

If you compute something expensive from the size, such as a grid, keep the size you used and compute it again when it differs.

### Drawing on a fixed grid

It can be easier to think in fixed coordinates, for example when you port an effect that was written for 320×200. `scaleContext` converts them:

```typescript
import { canvas, scaleContext } from "hypercolor";

export default canvas("Badge", {}, (ctx, time) => {
  const s = scaleContext(ctx.canvas, { width: 320, height: 200 });
  ctx.fillStyle = "#0d0221";
  ctx.fillRect(0, 0, s.width, s.height);

  ctx.fillStyle = "#e135ff";
  ctx.fillRect(s.dx(20), s.dy(30), s.dw(60), s.dh(40));

  ctx.fillStyle = "#80ffea";
  ctx.beginPath();
  ctx.arc(s.dx(230), s.dy(100), s.ds(40 + 10 * Math.sin(time)), 0, Math.PI * 2);
  ctx.fill();
});
```

| Member | What it gives you |
| --- | --- |
| `width`, `height` | The real canvas size |
| `dx(x)`, `dy(y)` | A position on your grid, in real pixels |
| `dw(w)`, `dh(h)` | A width or height on your grid, in real pixels |
| `ds(value)` | A size that must not be stretched, such as a radius or a font size |
| `nx(t)`, `ny(t)` | A position from 0 to 1, in real pixels |
| `sx`, `sy`, `scale` | The factors behind them. `scale` is the smaller of the two |

Build it again on every frame. It costs next to nothing, and the canvas may have changed.

## Palettes

A `paletteControl` gives you a function. Pass it a position from 0 to 1 and it returns a color for `ctx.fillStyle`. Pass a second number for transparency:

```typescript
const color = controls.palette as PaletteFn;
ctx.fillStyle = color(0.25);
ctx.strokeStyle = color(0.8, 0.5);
```

[Palettes](@/effects/palettes.md) explains how to use one palette for a whole effect, and what else you can read from it.

## Sound

Set `audio: true` and call `audio()` inside your draw function:

```typescript
import { audio, canvas, color } from "hypercolor";

export default canvas(
  "Pulse",
  { tint: color("Color", "#e135ff") },
  (ctx, _time, controls) => {
    const { width, height } = ctx.canvas;
    const a = audio();
    const reach = 0.25 + 0.35 * a.bassEnv + 0.3 * a.beatPulse;

    ctx.fillStyle = "#04050a";
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = controls.tint as string;
    ctx.fillRect(0, height * (1 - reach), width, height * reach);
  },
  { audio: true },
);
```

The build fails if `main.ts` reads sound and you forget the option. It does not look into helper files. With nothing playing, levels and beats fall to 0, so give the effect some life of its own for quiet moments. [Audio](@/effects/audio.md) lists every field and helps you pick one.

## Input and touch

An effect can react to the keyboard, the mouse, and to devices with their own touch surfaces and buttons, such as a ROLI Lightpad or an Ableton Push 2. Set `input: true` and call `getInputData()` inside your draw function. This effect starts a ring wherever something is touched or clicked:

```typescript
import { canvas, getInputData, num } from "hypercolor";

interface Ring {
  x: number;
  y: number;
  born: number;
}

export default canvas.stateful(
  "Ripples",
  { life: num("Life", [0.3, 3], 1.2) },
  () => {
    let rings: Ring[] = [];

    return (ctx, time, controls) => {
      const { width, height } = ctx.canvas;
      const life = controls.life as number;
      const input = getInputData();

      for (const event of input.touch.events) {
        if (event.phase === "began" && event.canvas) {
          rings.push({ x: event.canvas.x, y: event.canvas.y, born: time });
        }
      }
      for (const event of input.mouse.events) {
        if (event.kind === "button" && event.state === "pressed" && input.mouse.available) {
          rings.push({ x: input.mouse.nx * width, y: input.mouse.ny * height, born: time });
        }
      }

      ctx.fillStyle = "#04050a";
      ctx.fillRect(0, 0, width, height);

      rings = rings.filter((ring) => time - ring.born < life);
      ctx.strokeStyle = "#80ffea";
      ctx.lineWidth = Math.min(width, height) * 0.08;
      for (const ring of rings) {
        const age = (time - ring.born) / life;
        ctx.globalAlpha = 1 - age;
        ctx.beginPath();
        ctx.arc(ring.x, ring.y, age * width * 0.6, 0, Math.PI * 2);
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
    };
  },
  { input: true },
);
```

The build fails if `main.ts` reads input and you forget the option. It does not look into helper files. People also have to allow keyboard and mouse capture before those reach any effect, and the app asks them when they apply yours. [Input and screen capture](@/guide/input-capture.md) shows what they see. Touch surfaces and device buttons work without that permission.

### Keys

`input.keyboard` has three views of the same thing:

| Field | Use it for |
| --- | --- |
| `keys` | What is held right now: `input.keyboard.keys["a"]`, `keys["Space"]`, `keys["Shift"]` |
| `recent` | The names of keys pressed since the last frame |
| `events` | Every press, repeat, and release in order, with the time it happened |

A name stands for the key's place on the board and not for the letter printed on it. `pressEnvelope()` turns the events into a value that rises and fades for each key, and `typingRate()` measures how fast someone is typing. Both are in the [SDK reference](@/effects/sdk-api-reference.md#input).

### Touches

`input.touch.touches` lists every finger that is down, with its position as of this frame. `input.touch.events` lists the ones that landed or lifted since the last frame. Each has:

- `canvas`: where the finger is on your canvas. Draw at `canvas.x` and `canvas.y`, and the light appears under the finger. `nx` and `ny` are the same point from 0 to 1.
- `x`, `y`: where it is on the device, from 0 to 1, counted from the device's first LED.
- `pressure`: from 0 to 1.
- `device` and `contact`: which device, and a number that stays the same until that finger lifts.

`canvas` already accounts for where the device sits in the layout and for the part of the zone your effect covers. It is `null` when the touch has no place in your picture: the device is not in the layout, it is there more than once, or the finger is outside the area your effect fills. Decide what should happen then. Skipping the touch is usually right.

An event's `phase` is `"began"`, `"ended"`, or `"cancelled"`. Treat `cancelled` as a finger that is gone, without playing the effect you have for a lift.

### Keys that count as touches

On keyboards that can say which light sits under which key, a key press also arrives as a touch at that key's position. The ripple above therefore starts under the key you press, with no code for keyboards at all. The key still appears in `input.keyboard`, so an effect that draws for both draws twice. A touch event that came from a key has a `physicalCode`. Once you have seen one, ignore the keyboard events. On a keyboard without this information, `keyToGridPosition(key)` gives you a rough position on a standard layout.

### Mouse and device buttons

`input.mouse` has the pointer position from 0 to 1 (`nx`, `ny`), `down`, `buttons`, `velocity`, and `scroll`. `available` is false when the position is not known, so check it before you use one. `input.deviceButtons` has the buttons on devices such as the Lightpad's side button: `held`, `buttons`, and `events`.

The bundled Touch Ripple effect (`sdk/src/effects/touch-ripple/main.ts`) uses touches, pressure, and buttons together.

## Screen

With `screen: true`, `getScreenZoneData()` gives you the colors on the captured display as a small grid:

```typescript
import { canvas, getScreenZoneData } from "hypercolor";

export default canvas(
  "Screen Blocks",
  {},
  (ctx) => {
    const { width, height } = ctx.canvas;
    const screen = getScreenZoneData();
    const cellWidth = width / screen.width;
    const cellHeight = height / screen.height;

    for (let row = 0; row < screen.height; row++) {
      for (let column = 0; column < screen.width; column++) {
        const i = row * screen.width + column;
        const saturation = screen.saturation[i] * 100;
        const lightness = screen.lightness[i] * 100;
        ctx.fillStyle = `hsl(${screen.hue[i]}, ${saturation}%, ${lightness}%)`;
        ctx.fillRect(column * cellWidth, row * cellHeight, cellWidth + 1, cellHeight + 1);
      }
    }
  },
  { screen: true },
);
```

`hue` runs from 0 to 360, `saturation` and `lightness` from 0 to 1. Read the grid size from `width` and `height` instead of assuming one. To let people pick a part of the screen, add a [`rect` control](@/effects/controls.md#rect-label-default-options) with `preview: "screen"`.

## Composite modes and trails

The canvas keeps its picture from one frame to the next until you paint over it. For a clean start, fill it with a solid color first:

```typescript
ctx.fillStyle = "#04050a";
ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
```

For trails, fill it with a transparent color, so older frames fade out little by little:

```typescript
ctx.fillStyle = "rgba(4, 5, 10, 0.22)";
ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
```

How long a trail lasts then depends on the frame rate, because each frame fades it once more.

To let overlapping light add up, change how new shapes combine with what is there, and change it back when you are done:

```typescript
ctx.save();
ctx.globalCompositeOperation = "screen";
// Draw the glowing parts here.
ctx.restore();
```

`screen` gets brighter without hitting white as quickly as `lighter` does.

{{< img path="img/effects/lava-lamp.webp" alt="Lava Lamp, a canvas effect with warm blobs that rise, sink, and melt into each other" />}}

## Drawing for LEDs

A few habits make the difference between an effect that looks good on a monitor and one that looks good on hardware:

- Use saturated colors. A vivid color has at least one of red, green, and blue near zero.
- Keep most of the canvas dark, and make a few things bright. Large pale areas turn into a white glare.
- Draw big. A keyboard has a few LEDs in each direction, so anything thinner than about a twentieth of the canvas can fall between them.

[Color science](@/effects/color-science.md) explains why. To see your effect the way the LEDs will show it, use the [LED sheet](@/effects/dev-workflow.md#judge-it-at-led-resolution).

## Where to go next

- [Controls](@/effects/controls.md): every control and option.
- [Dev workflow](@/effects/dev-workflow.md): the edit, build, and look loop.
- [GLSL effects](@/effects/glsl-effects.md): the same idea with a shader.
- [Publishing](@/effects/publishing.md): presets, cover art, and sharing.

The sources of the bundled canvas and shader effects are in [`sdk/src/effects/`](https://github.com/hyperb1iss/hypercolor/tree/main/sdk/src/effects).
