# Display faces

A face fills an LCD with a web page. It keeps every pixel, so the LED rules about
thin lines and text do not apply, and legibility rules do. The public guide is
`docs/content/effects/display-faces.md`. This file is what you need while you write or
review one in `sdk/src/faces/`.

## How a face differs from an effect

| | Effect | Face |
|---|---|---|
| Entry point | `canvas()` or `effect()` | `face(name, controls, options, setup)` |
| Page | One `#exCanvas` | `#faceContainer`: your DOM, plus a canvas that is cleared every frame |
| Update receives | `(ctx, time, controls)` | `(time, controls, sensors, audio, data)` |
| Size | 640x480 canvas, stretched over a layout | The panel's real pixels |
| Where it lives in a scene | A layer in a zone | A layer on one screen, over the zone behind it |
| Applied with | `set_effect`, `effects activate` | Studio, `PUT /api/v1/displays/{id}/face`, or `set_display_face`. `set_effect` refuses it |

`setup` runs once. Build DOM there, keep references, and only change text, styles, and
canvas drawing in the update. Rebuilding DOM every frame costs a full layout.

## Shapes to design for

`ctx.display` has `shape`, `class`, `aspect`, `circular`, and `safeArea`.

- Check a face at 480x480 round and 960x160 wide. Those are what `just face-dev`
  creates. Real panels also come in 400x400 round, 320x240, and 480x1920 portrait.
- `square` means "neither wide nor tall", so 320x240 is `square`.
- On a round panel, text stays inside `safeArea` (339 pixels of 480). Rings and
  backgrounds bleed to the edge.
- `ctx.scale` follows the shorter side against `designBasis`. On a strip that is the
  height, so a layout made for a square shrinks into a small island in the middle.
  Give strips a `variants.wide` setup that uses the full width.
- Portrait panels get their mount rotation after you draw. Never rotate yourself.

## Contracts that fail quietly

- **Ask for data in the options.** `audio`, `media`, `net`, and `lighting` are off
  unless set, and then their readers return empty values instead of failing. Sensors
  are always on.
- **A missing sensor is `null`** from `read()`, `--` from `formatted()`, and 0 from
  `normalized()`. A gauge at 0 looks like a real reading, so check `read()` first.
- **Use a `sensor()` control** instead of a hardcoded label. `cpu_temp` and `gpu_temp`
  are missing on many machines.
- **`withAlpha()` and `parseHex()` take hex only.** An `hsl()` string gives you a
  color the canvas refuses, and `addColorStop` throws. That error repeats every frame.
- **`@container` is ignored.** Flexbox `gap`, grid, `clip-path: circle()`,
  aspect-ratio media queries, and `backdrop-filter` (within your own page) work. The
  list is tested in `crates/hypercolor-core/tests/servo_css_probe_tests.rs`. Add a
  probe before you rely on something new.
- **No fonts are downloaded.** The build embeds the options of combo controls whose
  id or label contains "font", from `sdk/assets/fonts/`. A family named only in CSS
  falls back without an error.
- **The canvas sits at `z-index: 2`.** Elements without a higher `z-index` are behind
  it, so a background filled on the canvas hides them. `createFaceRoot()` in
  `shared/dom.ts` gives you a root at 3, above the canvas.

## Transparency and the backdrop

The zone's live effect shows through wherever the page is transparent. Offer
`transparentBackgroundControl()` from `sdk/src/faces/shared/atmosphere.ts`, and skip
your background and particles when it is on (`atmosphereVisible()` tells you, if the
control's key is `transparentBackground`).

**CSS cannot touch that effect.** Servo renders your page by itself, and the
compositor puts the finished picture over the zone afterwards
(`sparkleflinger/display_finalize.wgsl` in the daemon's `render_thread/`).
`backdrop-filter`, `mix-blend-mode`, and the like only see what your own page painted,
so a frosted card blurs your nebula and leaves the zone sharp.

What keeps text readable over a zone you cannot predict is alpha, because the zone
shows through in proportion to it:

- Put text on a dark card. The blend happens in linear light, so it takes more alpha
  than it looks like in a browser: about 0.82 for small text over a white zone (4.5:1),
  0.7 for large digits (3:1). At 0.45, white text over a bright zone is lost.
- Where a card would be heavy, use near-white text with a tight dark `text-shadow`.
- Judge it over a bright, busy effect, not over black.

A card darkens the zone only with the Alpha blend, which is what a face gets unless
someone changes it. With Add or Screen, dark pixels add nothing and the card is gone.

## Look

- One thing should be readable from across a desk: a time, a temperature, a title.
  Everything else supports it.
- Many panels receive JPEG with halved color resolution (`pixelFormat: 'yuv420'`).
  Thin strokes and small text in saturated red or blue smear. Use near-white for text
  and put the color in large shapes.
- Use tabular figures or a fixed width for changing numbers, so the layout does not
  shift. `clearWidth()` in `shared/typography.ts` tells you how wide a line of text
  may be at a given height on a round panel.
- Faces run at 30 FPS by default and can be capped at 15. Ease slowly. Avoid fast
  sweeps, blinking, and one-pixel scrolling.

Start from the shared kits before you write your own: `shared/components.ts` (readouts,
progress bars, cards, charts), `shared/dom.ts` (root and styles), `shared/atmosphere.ts`
(nebula fields, drifting motes, comet rings), `shared/typography.ts`, and the SDK's
gauges and motion helpers. `system-pulse` is a good model for several shapes,
`now-playing` for media and its empty state, `spectrum` for audio.

## Build and look

Run the loop against a private daemon, not the user's. `face-dev` takes over any
simulated screen named `Face Dev Round` or `Face Dev Strip`, or of the same size and
shape, and replaces its saved face and settings on every build. Launch the daemon as in
`.agents/skills/running-hypercolor/references/private-daemon.md`. `PID` is the number
in its `pid` file:

```bash
just face-build <name>      # build only, touches no daemon
nsenter --preserve-credentials -U -n -t PID just face-dev <name>
nsenter --preserve-credentials -U -n -t PID just capture-faces --face <name>
```

- `face-dev` keeps running and rebuilds on every save, so start it in the background.
  The page it opens in a browser is outside the namespace and shows the user's daemon.
  Ignore it.
- `capture-faces` writes `effects/screenshots/drafts/<slug>/default/rank-1.png` (round)
  and `strip/rank-1.png`. Open them. It finds its two screens by those names only and
  creates none, so run `face-dev` first, and do not make a 480x480 round or 960x160
  screen under another name before that.
- It captures with Replace, so a transparent background comes out black. For that
  state, assign the face again with `"blend_mode": "alpha"` and look at it over a zone
  that contains the screen.
- To reach a daemon at another address, set `HYPERCOLOR_URL` for `face-dev` and pass
  `--daemon URL` to `capture-faces`.
- **A simulated screen draws only while a client subscribes to its `display_preview`
  topic.** `capture-faces` does. A plain `GET /api/v1/displays/{id}/frame` answers 404
  until something has. The `/preview?display=<id>` page subscribes too, and
  `running-hypercolor/references/looking.md` shows how to screenshot it.
- `capture_canvas` shows the LED canvas and never a face.

On macOS and Windows there is no private daemon. Ask before you run either command on
the user's. `capture-faces` puts back the face it found showing, as the screen's saved
face. If a scene was covering another saved face, that one is lost.

Check four states on both shapes: live data, no data, transparent background, and
the longest text you can expect.
