# Writing effects that work on LEDs

Project-specific guidance on motion, trails, audio, input, and shaders. General
graphics technique (noise, Voronoi, metaballs, easing) works here as it does
anywhere, as long as the result is large and slow enough to survive sampling.

## Size and sampling

Each LED takes one bilinear sample of the canvas by default. The canvas is not
blurred first, so a feature smaller than the gap between two LEDs is hit or missed
as it moves, and that shows up as sparkle or flicker.

- Give features at least three LEDs of width, and waves ten or more.
- Two or three octaves of noise are enough. Further octaves are aliasing.
- Judge a design at LED resolution. `just effect-sheet <id> --device huntsman`
  shows it for input effects.
- A layer can be limited to some of a zone's outputs. The canvas then covers just
  those outputs, so its aspect ratio can be a long strip or a small square. Never
  assume 4:3.

Do not spend time on bloom, film grain, motion blur, ray-marched detail, or text.
Draw glow as a radial falloff and add the sources together with
`globalCompositeOperation = 'lighter'`.

## Time

The render loop shifts between 10 and 60 FPS, so every rate must come from `dt`.
`canvas()` hands you absolute seconds only.

```typescript
import { canvas, smoothed } from 'hypercolor'

canvas.stateful('Comet', { trail: [0.1, 2, 0.6] }, () => {
    let last = 0
    let x = 0
    const pace = smoothed(0.2, 0.25)

    return (ctx, time, controls) => {
        const dt = last === 0 ? 0 : Math.min(time - last, 0.1)
        last = time
        const { width, height } = ctx.canvas

        const fade = 1 - Math.exp(-dt / (controls.trail as number))
        ctx.fillStyle = `rgba(0, 0, 0, ${fade})`
        ctx.fillRect(0, 0, width, height)

        x = (x + pace.update(0.35, dt) * dt) % 1
        ctx.fillStyle = 'rgb(0, 220, 255)'
        ctx.beginPath()
        ctx.arc(x * width, height / 2, height * 0.12, 0, Math.PI * 2)
        ctx.fill()
    }
})
```

- **Trail alpha comes from `dt`.** `1 - exp(-dt / tau)` leaves the same trail at
  every frame rate. A constant such as `0.15` makes trails longer when the engine
  slows down.
- **A fade never quite reaches black.** Eight-bit alpha rounds, so very long trails
  leave a gray floor. Most devices show levels of 6 and below as off, which hides
  most of it. If a haze stays, clear fully now and then or subtract a constant.
- **Decay with `value *= exp(-dt / tau)`**, never `value *= 0.95`.
- **Use the motion primitives** in `sdk/packages/core/src/motion/`: `smoothed`
  (half-life in seconds), `spring`, `tween`, `transitionOnChange`, `timeline`.

Starting points: breathing takes 2 to 4 seconds per cycle, a palette journey about
20 seconds, a reaction rises in under 100 ms and falls over 300 to 500 ms.

## Audio

Read `docs/content/effects/audio.md` before choosing fields. Several names promise
more than the engine computes: `chordMood` does not detect major and minor,
`harmonicHue` steps 30 degrees per semitone and has nothing to do with the circle of
fifths (`pitchClassToHue` does), and `width` is always 0.5.

- Declare `audio: true`. Without it the build fails, or worse, a helper module
  slips past the entry-file scan and reads silence.
- A person can switch a zone to ignore audio, and then every field reads as silence.
  The effect still has to look finished.
- Use `beatPulse` and `onsetPulse` for hits, `bassEnv`, `midEnv`, and `trebleEnv` for
  bodies, and `melBandsNormalized` for spectra.
- **The bands sit lower than their names suggest.** `bass` is 20 to 80 Hz, `mid` is
  80 Hz to 1.8 kHz, and `treble` is everything above. Bass guitar and voices are
  mostly in `mid`. The 80 Hz edge is soft, so a kick lifts `mid` too. `beat` does not
  use these bands: it fires on attacks below 250 Hz.
- Do not call `getBassLevel`, `getMidLevel`, or `getTrebleLevel`. They split at 28 and
  320 Hz, so a voice counts as treble.
- Smooth in your own state from `dt`. Hold a pitch color for a moment before letting
  it move, or it will jitter between notes.
- Let hits change speed, scale, or spawn rate. Keep brightness changes local.
- `sdk/src/effects/iris/motion.ts` is the reference implementation for all of this.

## Input

Declare `input: true`. `getInputData()` returns keyboard, mouse, touch, and device
buttons.

- **Use `sdk/src/effects/_shared/contacts.ts`** when a press can come from anywhere.
  It turns touches, keys, and clicks into strikes, holds, and lifts, and drops the
  duplicate when a keyboard reports the same press as a key and as a touch.
- **Draw at the `x` and `y` it gives you.** They are canvas pixels, and `nx` and `ny`
  are the same point from 0 to 1. For a touch, that is where the LED under the finger
  samples the canvas. Touches with no such point are dropped.
- **If you read `getInputData().touch` yourself, draw at `touch.canvas`**, not at
  `touch.x` and `touch.y`, which are positions on the device. `canvas` is `null` when
  that part of the device is not placed in the layout, or is placed more than once.
- **`keyToGridPosition` is an approximation** of a QWERTY board, for keyboards that
  do not report where their keys are.
- **Time animations on the render clock.** Event timestamps only arrive on frames
  that carry events, so anything driven by them stalls in between.
- **Rest state matters.** Most input effects run as overlays. Leave black when
  nothing is pressed.

## Shaders

- Write for WebGL2: `#version 300 es`, and declare the output. Servo runs it, so test
  there and not only in Chrome.
- The SDK supplies `iTime`, `iResolution`, and `iMouse`, plus the `iAudio*` uniforms
  with `audio: true`, and `iMouseDown` and `iWheel` with `input: true`. The list and
  types are in `docs/content/effects/glsl-effects.md`.
- `iResolution` is a `vec2`. Shadertoy code expects a `vec3`.
- There is one pass. A shader that needs feedback buffers has to manage its own
  framebuffers in `setup` and `frame`.
- Palettes reach a shader as an index. `getPalette(name)` gives you stops to upload
  yourself.
- When porting: remove post-processing first, widen the pattern, then limit
  whiteness. A shader that looked busy on screen is usually three times too fine.

## Controls and presets

- Three to six controls that each change something visible. Names become ids, and
  saved scenes refer to them by id, so renaming one drops people's settings.
- For raw HTML, the change callback is `on` plus the property name exactly as
  written plus `Changed`: `property="speed"` calls `window.onspeedChanged`.
- Presets are the first thing people try. Give each its own mood, and check that
  every id and combo value in it still exists. The validator only warns.
