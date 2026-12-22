+++
title = "Audio API"
description = "Every audio field an effect can read, what each one measures, how the analysis works, and the different field names native Rust effects use."
weight = 60
template = "page.html"
+++

An audio-reactive effect asks for the current analysis once per frame and draws from it. This page lists every field you get, says what each one measures, and helps you pick the right one. To get sound into Hypercolor in the first place, see [audio setup](@/guide/audio-setup.md).

## Read audio in an effect

Set `audio: true` and call `audio()` inside your draw function:

```typescript
import { audio, canvas } from "hypercolor";

export default canvas(
  "Kick Glow",
  { color: "#80ffea" },
  (ctx, _time, controls) => {
    const { width, height } = ctx.canvas;
    const a = audio();
    const glow = 0.15 + a.bassEnv * 0.5;
    const radius = Math.min(width, height) * (0.2 + a.beatPulse * 0.25);

    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, width, height);
    ctx.globalAlpha = glow;
    ctx.fillStyle = controls.color as string;
    ctx.beginPath();
    ctx.arc(width / 2, height / 2, radius, 0, Math.PI * 2);
    ctx.fill();
    ctx.globalAlpha = 1;
  },
  { audio: true },
);
```

Call `audio()` every frame, not once when the module loads. Outside the daemon it returns silence, so the effect still runs in a plain browser.

{% <callout type="warning"> %}
The build fails if your entry file reads audio without `audio: true`. The daemon also uses the flag to decide whether to capture sound at all, so an effect that reads audio through a helper file and leaves the flag off sees only silence.
{% </callout> %}

Shader effects set the same flag and declare the `iAudio*` uniforms they need. Shaders get the scalar fields and `iAudioFluxBands`, but none of the arrays such as `frequency` or `chromagram`. [GLSL effects](@/effects/glsl-effects.md#audio-uniforms) lists them.

## How the analysis works

The daemon captures sound on its own thread and analyzes it 100 times a second, counted in audio samples. The results therefore do not depend on your render rate or on the size of the packets the sound server delivers. Each frame, your effect gets the newest result. A beat or onset that happens between two frames still reaches the next one.

Pitch is measured separately from attacks. The beat and onset detectors look at a short window so a kick registers right away. The chromagram looks at a longer one, because telling two low notes apart takes more signal. Drums and noise have no clear pitch, so they fade out of the chromagram instead of showing up as random notes.

If capture stalls for a quarter of a second, the analysis is treated as silence.

## Fields

### Level and bands

| Field | Range | What it is |
|---|---|---|
| `levelLinear` | 0 to 1 | Overall level, mixed from the three bands and weighted toward bass, with a small lift on beats |
| `levelDb` | -100 to 0 | `levelLinear` in decibels |
| `levelShort` | 0 to 1 | `levelLinear` smoothed quickly |
| `levelLong` | 0 to 1 | `levelLinear` smoothed slowly |
| `bass` | 0 to 1 | 20 to 80 Hz, with a lift on beats |
| `mid` | 0 to 1 | 80 Hz to 1.8 kHz |
| `treble` | 0 to 1 | 1.8 to 20 kHz |
| `bassEnv`, `midEnv`, `trebleEnv` | 0 to 1 | The bands with a fast rise and a slow fall |

`bass` is narrower than you may expect. It holds the weight of a kick drum and sub-bass. `mid` holds most of the music: bass guitar above its lowest notes, voices, snares, and nearly every melody. `treble` is hats, cymbals, and the edge of a voice or a snare.

The line at 80 Hz is soft. With the default settings the analysis can only tell low frequencies apart in steps of about 47 Hz, so a kick also raises `mid`, and a low bass line also raises `bass`. To follow the kick, use `beatPulse`. It answers to sudden low hits, not to a low note that is held.

### Beats and attacks

| Field | Range | What it is |
|---|---|---|
| `beat` | 0 or 1 | 1 on the frame after an attack below 250 Hz: a kick, or a hard bass note |
| `beatPulse` | 0 to 1 | Jumps up on a beat and falls to 0 within 200 ms |
| `beatPhase` | 0 to 1 | Position between one beat and the next |
| `beatConfidence` | 0 to 1 | How steady the tempo is |
| `tempo` | BPM | Estimated tempo between 60 and 180, or 120 when there is none yet |
| `onset` | 0 or 1 | 1 on the frame after an attack in any band: a snare, a hat, a plucked note |
| `onsetPulse` | 0 to 1 | Like `beatPulse`, for onsets |
| `spectralFlux` | 0 to 1 | How much the spectrum is changing |
| `spectralFluxBands` | 3 values | Rising energy in `bass`, `mid`, and `treble` |

The pulses and `spectralFlux` scale with loudness, so a quiet track gives a smaller `beatPulse` than a loud one.

The tempo needs a few regular beats before it settles. When the beat stops, the estimate carries on for two beats, then fades out over a few seconds.

### Spectrum

| Field | Size | What it is |
|---|---|---|
| `frequency` | 200 | The spectrum in logarithmic steps from 20 Hz to 20 kHz, 0 to 1 |
| `frequencyWeighted` | 200 | `frequency` with a slight tilt toward the top end |
| `frequencyRaw` | 200 | `frequency` as whole numbers from 0 to 127, for older LightScript effects |
| `melBands` | 24 | The spectrum in bands spaced the way we hear pitch, 0 to 1 |
| `melBandsNormalized` | 24 | `melBands` with more contrast: each band is scaled down the further it sits below its own recent peak |

The SDK exports the sizes as `FFT_SIZE`, `MEL_BANDS`, and `PITCH_CLASSES`.

Bin `i` of `frequency` starts at `20 * 1000 ** (i / 200)` Hz, so `bass` is bins 0-39, `mid` is 40-129, and `treble` is 130-199. The lowest bins are finer than the analysis: by default, bins 0-24 all show one value, and 25-44 the next. If you draw one bar per bin, those bars move as blocks.

### Pitch

| Field | Range | What it is |
|---|---|---|
| `chromagram` | 12 values, 0 to 1 | Strength of each note name, C first, B last, across all octaves |
| `dominantPitch` | 0 to 11 | The strongest note. It is 0 (C) when there is no pitch, so check the confidence |
| `dominantPitchConfidence` | 0 to 1 | How strong that note is |
| `harmonicHue` | 0 to 360 | `dominantPitch` times 30, so neighboring hues are a semitone apart. With no pitch, a hue mixed from the bands |

### Simple descriptors

These fields are cheap mixes of the values above. Their names come from LightScript and promise more than they measure, so treat them as slow-moving modulation and not as music analysis.

| Field | What it really is |
|---|---|
| `swell` | The largest of the beat pulse, onset pulse, flux, and level, with a fast rise and a slow fall |
| `momentum` | Mid minus bass, smoothed, -1 to 1 |
| `density` | Mostly `levelLinear`, with a little `spectralFlux` |
| `brightness` | Rises with treble. 0.22 in silence |
| `rolloff` | Rises with treble. 0.46 in silence |
| `roughness` | The gap between mid and treble. 0.15 when they match |
| `chordMood` | Mid minus about half the bass, -1 to 1. It does not detect major or minor |
| `width` | Always 0.5. The analysis is mono |
| `spread` | Always about 0.47 |

### Only on `engine.audio`

A few raw readings are on the global `engine.audio` object but not in what `audio()` returns: `rms` (loudness before any shaping), `peak`, and `bpm` (0 when there is no tempo, where `tempo` says 120). Reading `engine.audio` also needs `audio: true`.

## Pick the right field

**For a hit**, use `beatPulse`, or `onsetPulse` to catch snares and plucks too. Send it into size, speed, or position first. Driving full brightness from it strobes, and driving it from `beat` is harsher still, because `beat` lasts one frame.

**For steady movement with the music**, use `bassEnv` or `levelShort`. `levelLong` suits slow drifts that follow the energy of a whole section.

**For bars and landscapes**, use `melBandsNormalized`. Its bands separate more clearly than those of `melBands`, which reads better on a coarse row of LEDs.

**For color that follows the notes**, use `dominantPitch`, and only when it is sure. Hold the last note through drums and gaps, so the color does not jump:

```typescript
import { audio, canvas, pitchClassToHue } from "hypercolor";

export default canvas.stateful(
  "Note Color",
  {},
  () => {
    let hue = 210;
    let last: number | undefined;
    return (ctx, time) => {
      const dt = Math.min(time - (last ?? time), 0.1);
      last = time;

      const a = audio();
      if (a.dominantPitchConfidence > 0.5) {
        const target = pitchClassToHue(a.dominantPitch);
        const turn = ((target - hue + 540) % 360) - 180;
        hue = (hue + turn * (1 - Math.exp(-3 * dt)) + 360) % 360;
      }

      ctx.fillStyle = `hsl(${hue}, 100%, ${20 + a.levelShort * 30}%)`;
      ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
    };
  },
  { audio: true },
);
```

`pitchClassToHue` spreads the notes around the circle of fifths, so notes that sound related get related colors. The bundled Iris effect (`sdk/src/effects/iris/motion.ts`) uses the same approach.

**For chords**, draw from the whole `chromagram`: give each of the 12 notes its own place.

**For anything timed to the beat**, multiply by `beatConfidence`. Speech and ambient music produce attacks but no steady tempo, and the confidence keeps your effect calm through them.

```typescript
const push = a.beatPulse * a.beatConfidence;
```

The envelopes (`levelShort`, `bassEnv`, `swell`, and the rest) are smoothed once per rendered frame, so they respond a little more slowly when the frame rate drops. If timing matters, smooth the raw band yourself with the time since the last frame, as the example above does.

## Design for silence

Your effect will spend a lot of time with nothing playing. Give it motion of its own, and let the music add to it:

```typescript
const breath = 0.5 + 0.5 * Math.sin(time * 0.6);
const level = 0.1 + breath * 0.1 + a.levelShort * 0.8;
```

Do not test for exact zeros. In silence the levels, pulses, and arrays go to 0, but several descriptors rest at the values listed above.

## Zones that ignore the music

You can stop a zone from reacting to sound. In Studio, open the zone's menu and turn off **React to audio**. Every effect in that zone then gets silence, while the rest of the rig keeps listening. The setting belongs to the zone, so it stays when you change scenes.

Your effect needs no code for this, but it is one more reason to look good in silence. If an effect of yours sits still in one zone and works in another, check this setting. Over REST it is the `audio` field of a zone: `rig` to listen, `none` to ignore.

## Helpers

| Function | What it does |
|---|---|
| `getBassLevel(frequency)`, `getMidLevel(frequency)`, `getTrebleLevel(frequency)` | Average 20 to 28 Hz, 28 to 320 Hz, and 320 Hz to 20 kHz. Use the fields `bass`, `mid`, and `treble` instead: here a voice counts as treble |
| `getFrequencyRange(frequency, start, end)` | Average of bins `start` up to, but not including, `end`. Use it for a split of your own |
| `getMelRange(audio, start, end)` | Average of a range of `melBandsNormalized` |
| `getPitchEnergy(audio, note)` | Chromagram value for a note number or a name such as `"F#"` |
| `getPitchClassName(index)`, `getPitchClassIndex(name)` | Convert between 0-11 and note names |
| `pitchClassToHue(index)` | Hue for a note, around the circle of fifths |
| `getHarmonicColor(audio, saturation?, lightness?)` | `harmonicHue` as `[r, g, b]`, each 0 to 1 |
| `getMoodColor(a, b, audio)` | Blend from color `b` to color `a` as `chordMood` rises, in the same units you passed in |
| `getBeatAnticipation(audio, lead?)` | Rises over the last part of the beat, 20 percent by default, so motion can land on the next one |
| `isOnBeat(audio, division?, tolerance?)` | True close to a beat, or to a fraction of one |
| `smoothValue(current, previous, smoothing?)` | Fixed step per call, so its speed depends on the frame rate |
| `normalizeFrequencyBin(value, max?)` | Scale one `frequencyRaw` value to 0 to 1 |

## Native Rust effects

Effects compiled into the daemon read `input.audio`, a `hypercolor_types::audio::AudioData`. It holds the analysis before it is shaped for scripts, and most names differ:

| Rust field | Closest script field | Difference |
|---|---|---|
| `spectrum` | `frequency` | Not reshaped or scaled by loudness |
| `mel_bands` | `melBands` | Same |
| `chromagram` | `chromagram` | Identical |
| `beat_detected`, `onset_detected` | `beat`, `onset` | `bool` instead of a number |
| `beat_pulse`, `onset_pulse` | `beatPulse`, `onsetPulse` | Full height at any volume |
| `beat_phase`, `beat_confidence` | `beatPhase`, `beatConfidence` | Identical |
| `bpm` | `tempo` | 0 when there is no tempo |
| `rms_level`, `peak_level` | none in `audio()` | Available to scripts as `engine.audio.rms` and `engine.audio.peak` |
| `spectral_centroid` | none | `brightness` is not this value |
| `spectral_flux` | `spectralFlux` | Not scaled by loudness |

`AudioData` also has `bass()`, `mid()`, and `treble()`, which average the same bands listed above, and `AudioData::silence()`. The `audio_pulse` builtin is a short effect to learn from. It spawns rings on `beat_detected` and sets its glow from `rms_level`. See [native Rust effects](@/effects/native-rust-effects.md).
