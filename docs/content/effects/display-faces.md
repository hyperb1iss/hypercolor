+++
title = "Display faces"
description = "Design full-screen pages for the LCDs on your rig: pump caps, fan screens, case panels, and the Push 2 strip."
weight = 110
+++

A face is a page that fills one of the screens on your rig: a pump cap, a fan hub, a panel in the case, the display on an Ableton Push 2. An [effect](@/effects/typescript-effects.md) is sampled down to a handful of LEDs. A face keeps every pixel you draw, so type, layout, and detail matter here in a way they do not for lights.

Faces use the same SDK, build, and [controls](@/effects/controls.md) as effects. This page covers what is different.

If you only want to put a face on a screen, open Studio, select the screen, and add a layer. [Layers](@/studio/layers.md#a-screen-s-layers) walks through it.

{{< img path="img/ui/ui-displays.webp" alt="Studio with an LCD selected: its live preview on the canvas and the settings of its face beside it" />}}

## A complete face

```typescript
import { color, face, palette, sensor, smoothed, withAlpha } from "hypercolor";

export default face(
  "Quiet Temp",
  {
    accent: color("Accent", palette.neonCyan),
    source: sensor("Sensor", "cpu_temp"),
  },
  {
    description: "One temperature, large and calm",
    presets: [{ name: "Ember", controls: { accent: "#ff6a00" } }],
  },
  (ctx) => {
    const label = document.createElement("div");
    label.style.font = `600 ${Math.round(110 * ctx.scale)}px sans-serif`;
    label.style.color = palette.fg.primary;
    ctx.container.appendChild(label);

    const fill = smoothed(0, 0.4);
    let last: number | undefined;

    return (time, controls, sensors) => {
      const dt = Math.min(time - (last ?? time), 0.1);
      last = time;

      const source = controls.source as string;
      const accent = controls.accent as string;
      label.textContent = sensors.formatted(source);

      const { x, y, width, height } = ctx.display.safeArea;
      const level = fill.update(sensors.normalized(source), dt);
      ctx.ctx.fillStyle = withAlpha(accent, 0.25);
      ctx.ctx.fillRect(x, y + height - 12, width, 12);
      ctx.ctx.fillStyle = accent;
      ctx.ctx.fillRect(x, y + height - 12, width * level, 12);
    };
  },
);
```

`face(name, controls, options, setup)` calls your setup function once. Build your elements there and return an update function, which runs every frame.

## What setup receives

| Field | What it is |
|---|---|
| `ctx.container` | A `<div>` that fills the screen. Put your elements in it |
| `ctx.canvas`, `ctx.ctx` | A 2D canvas the size of the screen, for gauges and graphics. It is cleared before every frame |
| `ctx.width`, `ctx.height` | Screen size in pixels |
| `ctx.scale` | How the screen compares with your `designBasis` (480×480 unless you set it), measured on the shorter side |
| `ctx.display` | Shape, class, aspect, and safe area. See below |

The container is a flexbox that centers its children. The canvas lies on top of them. To put an element above the canvas, for example text over a background you draw yourself, give it a `position` and a `z-index` of 3 or more.

## Know the screen

`ctx.display` describes the physical screen, as reported by the daemon. In an ordinary browser tab, the SDK works it out from the window size instead.

| Field | Meaning |
|---|---|
| `shape` | `round`, `square`, `wide` (at least 2:1), or `tall` (at most 1:2) |
| `class` | `pump-lcd`, `panel`, or `strip`. A hint about the kind of device |
| `circular` | Whether the corners are cut off |
| `safeArea` | The largest rectangle that nothing cuts into |
| `aspect` | Width divided by height |

On a round screen the safe area is the square that fits inside the circle: 339×339 in the middle of a 480×480 screen. Keep text and numbers inside it. Backgrounds and rings can run to the edge.

These are the screens faces run on today:

| Screen | Pixels | Shape | Class |
|---|---|---|---|
| Corsair pump and cooler LCDs | 480×480 | `round` | `pump-lcd` |
| Lian Li fan LCDs | 400×400 | `round` | `pump-lcd` |
| Thermalright cooler LCDs | 320×240 | `square` | `panel` |
| Lian Li Universal Screen 8.8" | 480×1920 | `tall` | `strip` |
| Ableton Push 2 | 960×160 | `wide` | `strip` |

A `square` screen is not always square. It is anything between the wide and tall limits, so 320×240 counts. The Universal Screen takes portrait images whichever way you mount it, and the rotation you set for it is applied after your face is drawn.

The daemon also passes `targetFps` and `pixelFormat` in `window.hypercolor.display`. With `yuv420`, the panel receives JPEG frames with reduced color detail, so avoid hairlines and small text in saturated colors. Light text on a dark ground stays sharp.

### One layout per shape

A centered cluster that fills a round screen looks lost on a 960×160 strip. Give each shape its own setup where it needs one. Any shape you leave out uses the main setup:

```typescript
{
  variants: {
    wide: (ctx) => buildStrip(ctx),
  },
},
(ctx) => buildFace(ctx),
```

On a strip, run the composition edge to edge, put the main element at one end, and size type from `ctx.height`.

## Data you can show

The update function receives `(time, controls, sensors, audio, data)`. `time` is in seconds. Sensors are always there. Turn on the others in the options, because the daemon only collects what a face asks for.

| Option | Read it from | What you get |
|---|---|---|
| none | `sensors` | `read(label)`, `normalized(label)`, `formatted(label)`, `list()` |
| `audio: true` | `audio.data()` | The same fields effects read. See [audio](@/effects/audio.md) |
| `media: true` | `data.media` | `state()` with track, artist, album, and `artDataUrl`, plus `positionMs()` and `progress()`, which move smoothly between updates |
| `net: true` | `data.net.state()` | `rxBps`, `txBps`, and `iface`, updated once a second |
| `lighting: true` | `data.lighting.state()` | `sceneName`, `effectNames`, and `dominantColors` as hex strings |

Built-in sensor labels include `cpu_load`, `cpu_temp`, `gpu_load`, `gpu_temp`, `gpu_vram_used`, `ram_used`, and `ram_used_mb`. A computer usually reports more. Offer a `sensor()` control instead of fixing a label in code, and let people pick.

Every source has a safe empty state. `sensors.read()` returns `null` for a missing sensor, `formatted()` returns `--`, and `data.media.available()` is `false` with no player running.

{% <callout type="tip"> %}
Design the empty state too. Nothing playing, no sensor, and the first second after startup should all look deliberate.
{% </callout> %}

## What is behind the face

A face is a layer on the screen. The zone that contains the screen is drawn behind it, so a transparent face floats over your lighting effect. Leave the background unpainted, or offer a control for it, and let people choose. Opacity and blend mode belong to the layer, and people set them in Studio.

CSS cannot reach that effect. Your page is drawn by itself, and Hypercolor lays the finished picture over the zone afterwards. `backdrop-filter: blur()` blurs what your own page painted behind an element, and the zone behind the face stays sharp.

### Keep text readable

You cannot know what will move behind your text, so bring your own darkness. Put text on a dark card, and make the card more solid than you would on a web page:

```css
.card {
  background: rgba(10, 10, 18, 0.82);
  color: #fff;
}
.loose-label {
  color: #fff;
  text-shadow: 0 0 3px #000, 0 1px 6px #000;
}
```

- **0.82 keeps small white text readable** even over a zone that is fully white. Large digits get by with 0.7. At 0.45, white text over a bright effect is lost.
- **Text without a card** needs to be large, near white, and have a tight dark shadow.
- **Check it over a bright, busy effect**, not over black.
- **Dark cards depend on the blend mode.** They work with **Alpha**, which a face starts with. If someone switches the face to **Add** or **Screen**, dark areas add nothing and the card disappears.
- **Offer a background control too**, so people can make the whole face solid.

## Motion

Faces run at up to 30 FPS by default. The `display.face_fps_cap` setting raises or lowers that between 15 and 60, and a slower screen sets its own limit. Animate from elapsed time so the same face works at any rate.

The SDK's motion helpers take care of that: `smoothed` follows a live value, `transitionOnChange` glides between settings, `spring` adds a little overshoot, and `timeline` sequences an entrance. They are listed in the [SDK reference](@/effects/sdk-api-reference.md#motion).

Slow, eased movement reads well on a small screen. Fast travel breaks into steps at 15 FPS, and a hard blink looks like a fault.

## Fonts

`font()` controls give people a choice of typefaces, and the build embeds each choice in the file. The bundled families are Audiowide, Bebas Neue, DM Sans, Exo 2, Inter, JetBrains Mono, Orbitron, Rajdhani, Roboto Condensed, Sora, Space Grotesk, and Space Mono.

The daemon does not download fonts. A family that is not embedded falls back to one installed on the computer, and the build prints a warning when that will happen. The font files live in the Hypercolor repository and are not part of the npm package, so in your own workspace expect that warning. To be sure of your type, embed the font yourself with an `@font-face` rule and a `data:` URL.

Use tabular numbers (`font-variant-numeric: tabular-nums`) for anything that counts, or the layout shifts with every digit.

## Servo CSS support

Faces are rendered by Servo, not by Chrome. Test there, because a feature Servo does not know is skipped without an error.

| Works | Ignored |
|---|---|
| Flexbox with `gap`, CSS grid, transforms, `clip-path: circle()`, aspect-ratio media queries, `backdrop-filter` within your own page, WebGL2 | Container queries (`@container`) |

The engine's test suite checks this table against real pixels. For sizes, use `ctx.scale` and `ctx.display` in place of container queries.

Canvas gradients throw when given a color they cannot parse. `withAlpha()` and `parseHex()` accept hex colors only, so convert `hsl()` values before you pass them in.

## Try it without an LCD { #the-dev-loop }

Hypercolor can create a simulated screen of any size, and a face cannot tell the difference. In a source checkout, `just face-dev` runs the whole loop. It builds your face, installs it, puts it on a round 480×480 screen and a 960×160 strip, and does it again each time you save.

It takes those two screens over. If the daemon already has a simulated screen of the same size and shape, `face-dev` uses it instead of creating one, and every build replaces the face and settings saved on it. Your lights are left alone. On Linux, you can keep all of this away from your setup by running it against a [private daemon](https://github.com/hyperb1iss/hypercolor/blob/main/.agents/skills/running-hypercolor/references/private-daemon.md). Otherwise, use a daemon whose simulated screens you can spare:

```bash
just face-dev system-pulse
```

It talks to `http://127.0.0.1:9420`, or to the address in `HYPERCOLOR_URL`. Leave it running while you work, and stop it with `Ctrl+C`.

To watch a screen, open `http://127.0.0.1:9420/preview?display=<id>` in your browser. `GET /api/v1/displays` lists the ids. To save a picture of both shapes, run this in a second terminal:

```bash
just capture-faces --face system-pulse --daemon http://127.0.0.1:9420
```

`capture-faces` ignores `HYPERCOLOR_URL`, so give it the address that `face-dev` uses, and the same `nsenter` prefix if that is a private daemon. It looks for screens named exactly `Face Dev Round` and `Face Dev Strip`. If `face-dev` reused a screen of yours with another name, rename it first. The pictures go to `effects/screenshots/drafts/` and show the face without the zone behind it. They are also the way to look at a face on a private daemon, which your browser cannot reach.

Those two shapes catch most layout mistakes. A face is ready when it looks deliberate on both, with live data and without.

In your own workspace, build and install as you would an effect:

```bash
bunx hypercolor build effects/quiet-temp/main.ts
bunx hypercolor install dist/quiet-temp.html --daemon
```

Installing a file with the same name again replaces the face in place, and screens that show it pick up the new version. Create a simulated screen with `POST /api/v1/simulators/displays`, as the [quick start](@/guide/quick-start.md) shows.

## Put it on a screen

Use Studio, or the API if you are scripting:

{% <api_endpoint method="PUT" path="/api/v1/displays/{id}/face"> %}
Puts a face on a screen. Send `effect_id`, and optionally `controls`, `opacity`, and `blend_mode`. With `"scope": "scene"` the face becomes a layer in the active scene, in the zone that contains the screen. Without a scope it is saved with the screen and shows in every scene that leaves that screen alone. That older form is deprecated and keeps working through 1.x.
{% </api_endpoint> %}

`GET /api/v1/displays` lists the screens, and `GET /api/v1/displays/{id}/frame` returns what one is showing. A simulated screen draws only while someone has its preview open, so that route answers `404` until then. Agents can use the `set_display_face` tool, described in the [tools reference](@/agents/tools-reference.md).

## Controls and presets

- Ship a few presets with different moods, including a bare one with no decoration.
- Keep control names stable. Scenes save settings by name, so renaming one loses what people had set.
- Give a background control, so the face can sit over an effect or stand on its own.

## Learn from the bundled faces

The sources are in `sdk/src/faces/`: `neon-clock`, `now-playing`, `pulse-temp`, `sensor-grid`, `silkcircuit-hud`, `spectrum`, and `system-pulse`. Shared pieces for backgrounds, cards, and type are in `sdk/src/faces/shared/`.

[Renderer internals](@/architecture/renderer-internals.md) explains how a face travels from the page to the panel.
