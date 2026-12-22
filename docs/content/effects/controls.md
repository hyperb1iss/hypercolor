+++
title = "Controls reference"
description = "Declare the sliders, menus, and pickers people use to adjust your effect: the shorthand, every factory, groups, presets, and what your code receives."
weight = 40
template = "page.html"
+++

Controls are the settings people change while your effect runs: sliders, menus, color pickers, switches. You declare them once, as an object with one entry per control. The build writes them into the HTML file, the app draws a panel from them, and your draw function receives the current values on every frame.

```typescript
import { canvas, num, paletteControl, toggle } from "hypercolor";
import type { PaletteFn } from "hypercolor";

export default canvas(
  "Drift",
  {
    repeat: num("Repeat", [1, 6], 2, { step: 1 }),
    palette: paletteControl("Palette", ["Aurora", "Ember", "Ocean"]),
    mirror: toggle("Mirror", false),
  },
  (ctx, time, controls) => {
    const repeat = controls.repeat as number;
    const color = controls.palette as PaletteFn;
    const mirror = controls.mirror as boolean;

    const { width, height } = ctx.canvas;
    const columns = 32;
    for (let i = 0; i < columns; i++) {
      const place = i / columns;
      const position = mirror ? Math.abs(place * 2 - 1) : place;
      ctx.fillStyle = color((position * repeat + time * 0.2) % 1);
      ctx.fillRect(place * width, 0, width / columns + 1, height);
    }
  },
);
```

The keys (`repeat`, `palette`, `mirror`) are the names your code uses, and the names that scenes, presets, the CLI, and the API save values under. The labels are what people read. You can change a label at any time, but renaming a key loses the value people had set.

## Every control type

| Control | Factory | Your code receives | Shorthand |
| --- | --- | --- | --- |
| Slider | `num` | `number` | `[min, max, default]` |
| Menu | `combo` | `string` | `["A", "B"]` |
| Palette menu | `paletteControl` | A `PaletteFn` in canvas effects | none |
| Font menu | `font` | `string`, a family name | none |
| Switch | `toggle` | `boolean` | `true` or `false` |
| Color | `color` | `string` like `"#80ffea"` | `"#80ffea"` |
| Hue | `hue` | `number`, in degrees | none |
| Text | `text` | `string` | `"any other text"` |
| Sensor | `sensor` | `string`, a sensor label | none |
| Rectangle | `rect` | `{ x, y, width, height }` | none |
| Media reference | `asset` | `string` | none |

In shader effects each control arrives as a uniform instead. See [controls in shaders](#controls-in-shaders).

## Shorthand { #shorthand-inference }

For a quick draft, write the value and let the SDK work out the control:

| You write | You get |
| --- | --- |
| `speed: [1, 10, 5]` | Slider from 1 to 10, starting at 5 |
| `density: [0, 1000, 200, 10]` | The same, in steps of 10 |
| `opacity: 80` | Slider from 0 to 100, starting at 80 |
| `shape: ["Circle", "Square"]` | Menu, starting at the first entry |
| `mirror: false` | Switch |
| `tint: "#80ffea"` | Color picker |
| `message: "HELLO"` | Text field |

The label comes from the key: `trailLength` becomes "Trail Length". A string is a color only if it starts with `#`. A value the SDK cannot place fails the build and names the key:

```text
Cannot infer control type for "weird". Expected [min, max, default],
string[], boolean, '#hex', string, or number. Got: {}
```

Use a factory when you want a tooltip, a group, your own label, or a type that has no shorthand. You can mix both in one effect.

## Factories

Every factory takes the label first and an optional options object last. These options work on all of them:

- `tooltip`: text shown when someone points at the control.
- `group`: the heading the control is listed under. See [groups](#groups).

All except `font`, `sensor`, `rect`, and `asset` also take `uniform`, which renames the control's [shader uniform](#controls-in-shaders).

### `num(label, [min, max], default, options?)`

A slider.

```typescript
density: num("Particle Density", [10, 1000], 200, {
  step: 10,
  tooltip: "How many particles are in the field",
});
```

- `step`: the distance between two positions. If you leave it out, the app picks one from the range: whole numbers for a range of 50 or more, and finer steps for smaller ones. Set `step: 1` for a small count, such as 3 to 12 petals.
- `normalize`: `"speed"`, `"percentage"`, or `"none"`. See [speed and percentages](#auto-normalized-speed).

### `combo(label, values, options?)`

A menu. Your code gets the selected string.

```typescript
shape: combo("Shape", ["Circle", "Square", "Hexagon"], { default: "Hexagon" });
```

- `default`: the entry to start with. Without it, the first one.

Do not put a comma inside a value. The build stores the list separated by commas, so `"Red, Blue"` would come out as two entries.

### `paletteControl(label, values, options?)`

A menu of palettes from the SDK's collection. Canvas effects receive a function that turns a position from 0 to 1 into a color. It takes the same options as `combo`.

```typescript
palette: paletteControl("Palette", ["Aurora", "Fire", "Ocean"]);
```

Only `paletteControl` gives you the function. A `combo` full of palette names gives you a name. [Palettes](@/effects/palettes.md) covers both.

### `color(label, default, options?)`

A color picker. Give the default as six-digit hex.

```typescript
tint: color("Tint", "#80ffea");
```

### `toggle(label, default, options?)`

A switch.

```typescript
mirror: toggle("Mirror", false, { tooltip: "Reflect the effect left to right" });
```

### `hue(label, [min, max], default, options?)`

A slider for a hue angle, usually from 0 to 360. The app draws it like any other slider.

```typescript
baseHue: hue("Base Hue", [0, 360], 270);
```

### `text(label, default, options?)`

A one-line text field, for effects and [display faces](@/effects/display-faces.md) that draw words.

```typescript
message: text("Message", "HELLO");
```

### `font(label, defaultFamily, options?)`

A menu of typefaces. Your code gets the family name, ready for `ctx.font` or CSS.

```typescript
typeface: font("Font", "JetBrains Mono", {
  families: ["JetBrains Mono", "Orbitron"],
  weights: [400, 700],
});
```

- `families`: the choices. Without it, you get a built-in list of families that read well on small screens. Your default is added if the list does not contain it.
- `weights`: the weights to embed, 400 and 600 unless you say otherwise.

The build recognizes the control by the word "font" in its key or its label, and embeds the families it has files for. Hypercolor does not download fonts while an effect runs. A family that is not embedded falls back to one installed on the computer, and the build warns you. The npm package contains no font files, so in your own workspace embed the font yourself. [Display faces](@/effects/display-faces.md#fonts) explains how.

### `sensor(label, default, options?)`

A menu of the sensors this computer reports, such as CPU temperature or GPU load. Your code gets the sensor's label, and you look up the reading with it. In a canvas effect, use the `engine` global:

```typescript
import { canvas, sensor } from "hypercolor";

export default canvas(
  "Load Bar",
  { source: sensor("Sensor", "cpu_load") },
  (ctx, _time, controls) => {
    const reading = engine.getSensorValue(controls.source as string);
    const range = reading ? reading.max - reading.min : 0;
    const level = reading && range > 0 ? (reading.value - reading.min) / range : 0;

    const { width, height } = ctx.canvas;
    ctx.fillStyle = "#0d0221";
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = "#80ffea";
    ctx.fillRect(0, 0, width * level, height);
  },
);
```

A reading has `value`, `min`, `max`, and `unit`. A sensor that does not exist reads as 0 out of 100. In a face, use the `sensors` argument, which also formats and scales the reading for you. See [data you can show](@/effects/display-faces.md#data-you-can-show).

### `rect(label, default, options?)`

A rectangle drawn over a preview. All four numbers run from 0 to 1, as a share of the preview's width and height.

```typescript
region: rect(
  "Region",
  { x: 0.1, y: 0.1, width: 0.8, height: 0.8 },
  { aspectLock: 16 / 9, preview: "screen" },
);
```

- `aspectLock`: keep this ratio of width to height while someone drags.
- `preview`: what is shown behind the rectangle: `"screen"`, `"web"`, or `"canvas"`. For `"web"`, add a text control with the key `url` in the same group. The preview shows that page.

### `asset(label, mediaKind?, options?)`

A reference to an image, video, or Lottie file. `mediaKind` is `"any"`, `"image"`, `"video"`, or `"lottie"`.

{% <callout type="warning"> %}
The app shows this control as a plain text field, and your code receives exactly what was typed. Hypercolor does not turn it into a file or a URL. To put pictures or video on the lights, people can add a [media layer](@/studio/effects-and-controls.md#media) next to your effect.
{% </callout> %}

## Groups

Once an effect has more than a handful of controls, sort them under headings with `group`:

```typescript
{
  palette: paletteControl("Palette", ["Aurora", "Fire", "Ocean"], { group: "Color" }),
  bloom: num("Bloom", [0, 100], 62, { group: "Color" }),

  speed: num("Speed", [1, 10], 5, { group: "Motion" }),
  rotation: num("Rotation", [-10, 10], 4, { group: "Motion" }),

  petals: combo("Petals", ["6", "8", "12"], { group: "Shape" }),
}
```

Headings appear in alphabetical order, and the controls under one keep the order you wrote them in. An effect with a single group shows no heading. Give every control a group or none at all. Controls without one get no heading, so in a mixed panel they can look as if they belong to the group above them.

## Reading values

Values arrive as `Record<string, unknown>`, so cast each one to its type:

```typescript
import type { PaletteFn, RectValue } from "hypercolor";

const speed = controls.speed as number;
const color = controls.palette as PaletteFn;
const mirror = controls.mirror as boolean;
const region = controls.region as RectValue;
```

Read them inside your draw function. A change in the app reaches your next frame, and the effect does not restart.

Position that depends on `time * speed` jumps when someone moves the speed slider, because the whole elapsed time is multiplied by the new value. To avoid that, add up the movement frame by frame. [TypeScript effects](@/effects/typescript-effects.md#motion-that-does-not-jump) shows how.

## Speed and percentages { #auto-normalized-speed }

A slider with the key `speed` is converted before you see it. The value becomes a multiplier: 5 on the slider arrives as 1, 1 as 0.2, and 10 as about 2.8. The conversion assumes a slider from 1 to 10, and the build warns if yours has another range.

This is the only key that behaves this way. You can steer it with `normalize`:

| `normalize` | What your code receives |
| --- | --- |
| `"speed"` | `max(0.2, (value / 5) ** 1.5)`. The default for the key `speed` |
| `"percentage"` | `max(0.01, value / 100)`, so 100 arrives as 1 |
| `"none"` | The slider's own value. The default for every other key |

`"percentage"` suits an intensity or scale slider from 0 to 200, where 100 means "as designed".

## Controls in shaders

In a shader effect, declare one uniform per control. Its name is `i` plus the key with a capital letter: `trailLength` becomes `iTrailLength`.

| Control | Uniform | Value |
| --- | --- | --- |
| `num`, `hue` | `float` | The number, after any conversion |
| `combo`, `paletteControl`, `font` | `int` | Position in the list, starting at 0 |
| `toggle` | `int` or `bool` | 0 or 1 |
| `color` | `vec3` | Red, green, and blue from 0 to 1 |
| `text`, `sensor`, `rect` | `float` | Always 0. Read the value in a [hook](@/effects/glsl-effects.md#setup-and-frame-hooks) instead |
| `asset` | none | Needs no uniform |

The build fails if a control has no uniform, unless the shader declares no `i` uniforms at all. To use another name, set the `uniform` option. The name has to start with `i`, for example `uniform: "iBackgroundColor"`.

## Presets

A preset is a named set of values. Presets go in the options, the last argument of `canvas()` and `effect()`:

```typescript
{
  presets: [
    {
      name: "Rose Window",
      description: "Twelve petals, slow rotation, plenty of bloom",
      controls: { bloom: 70, palette: "SilkCircuit", petals: "12", rotation: 3, speed: 3 },
    },
    {
      name: "Hex",
      description: "Six petals, quick and tight",
      controls: { bloom: 40, palette: "Aurora", petals: "6", rotation: 8, speed: 7 },
    },
  ],
}
```

Use the same values the controls use: slider positions, menu entries, hex colors. A control you leave out goes to its default. A name that is not one of your controls is dropped, and `bunx hypercolor validate` warns about it.

People pick presets from the menu under the preview, next to the ones they saved themselves.

## What the build writes

Each control becomes a `<meta>` tag in the HTML file, and so does each preset. You never write these yourself in a TypeScript effect, but they are the place to look when a control does not appear the way you expect:

```html
<meta property="speed" label="Speed" type="number" min="1" max="10" step="1" default="5" group="Motion" />
<meta property="palette" label="Palette" type="combobox" default="Aurora" values="Aurora,Fire,Ocean" group="Color" />
```

[Raw HTML](@/effects/raw-html.md#controls-as-meta-tags) describes every attribute. `bunx hypercolor validate` checks them: duplicate names, ranges that run backward, menus without entries, and presets that do not match.

## Changing controls from outside

The CLI changes controls on the running effect by key:

```bash
hypercolor effects patch --param speed=7 --param palette=Fire
hypercolor effects patch --param speed=3 --zone Desk
```

Scripts and apps can use the REST API, where a control belongs to a layer in a zone of the live scene. [The zone API](@/studio/zone-api-and-concurrency.md#layers) describes the request. Agents use the `adjust_controls` tool from the [tools reference](@/agents/tools-reference.md).
