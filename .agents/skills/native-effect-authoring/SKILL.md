---
name: native-effect-authoring
version: 2.0.0
description: >-
  Write, change, or debug the effects compiled into Hypercolor in Rust: the
  EffectRenderer implementations in crates/hypercolor-core/src/effect/builtin/.
  Use this for "native effect", "builtin effect", "Rust effect",
  "EffectRenderer", "FrameInput", "render_into", "register a builtin", "audio
  reactive Rust", "breathing effect", "color wave", "media player effect",
  "screen cast", or when a builtin is missing from the list, ignores a change, or
  draws at the wrong size. For effects written in TypeScript, GLSL, or HTML use
  rgb-effect-design.
---

# Native Effect Authoring

A native effect is a Rust struct that fills an sRGB `Canvas` on the CPU, inside
the render loop. Its cost comes straight out of the frame budget. There is no
native GPU path: `EffectSource::Shader` is rejected by `effect/factory.rs`.

## Decide whether it should be native

Write it in the SDK (`rgb-effect-design`) unless it must work in a build without
Servo or wraps an engine feature such as screen capture or media.

**In a Servo build, SDK effects replace several builtins.** An effect in
`sdk/src/effects/` that declares `builtinId: 'breathing'` takes over that builtin's
id, so a change to `breathing.rs` has no visible effect on a normal daemon. Run
`rg builtinId sdk/src/effects` before you touch a builtin. If it is taken over,
decide with the requester whether the change belongs in the SDK version, in both,
or only in the fallback. `hypercolor effects list --source native` shows the ones a
running daemon really uses.

## The contract

`crates/hypercolor-core/src/effect/traits.rs` is short. Read it. Implement `init`,
`render_into`, `apply_controls`, and `destroy`, and leave the defaulted methods
alone unless [the reference](references/effect-renderer-contract.md) gives you a
reason.

What the signatures do not tell you:

- **Call `prepare_target_canvas(canvas, input.canvas_width, input.canvas_height)`
  first, every frame.** The canvas can be resized while the effect runs.
- **Never rely on the canvas's previous contents.** The live path hands you a fresh
  black canvas each frame, while other callers reuse one. For trails, keep your own
  copy and reset it on resize, as `color_wave.rs` does.
- **Accumulate phase from `delta_secs`.** `time_secs * speed` jumps when someone
  drags the speed slider, and a fixed step per frame changes speed as the loop moves
  between 10 and 60 FPS. Decay is `value *= (-delta_secs / tau).exp()`.
- **`time_secs` is `f64`** and `delta_secs` is `f32`. Wrap a phase with `fract()`
  before you narrow it, or motion gets coarse after a few days of uptime.
- **Colors arrive in linear light.** `ControlValue::ColorLinear` is a `LinearRgba`.
  Do the math there or in `Oklab`/`Oklch`, and call `to_encoded()` when you write.
  Never apply gamma yourself.
- **Keep `apply_controls` cheap.** A control bound to a sensor can change on every
  frame. Store the value and mark derived state dirty.
- **`apply_controls` runs before the first frame** with every control, so defaults
  in `new()` are overwritten by the ones in the metadata. Keep the two equal, because
  tests often skip that step.
- **Silence is normal.** `audio` is `AudioData::silence()` when nothing plays and in
  zones that ignore audio. `sensors` can be empty, and `screen` can be `None` or have
  no pixels on the CPU (`surface_canvas()` returns `None`).
- **No `unwrap()`**, and no unsafe code in this crate.

## Beats become motion

Use `beat_pulse`, not `beat_detected`, for anything you can see, and send it into
size, speed, or spawning. It jumps to 1.0 however quiet the music is, so scale it by
`rms_level` if soft passages should move less. A canvas-wide brightness jump on a beat
is a defect here:
`audio_pulse_beat_does_not_brighten_far_field` guards against it for Audio Pulse.
Copy that test for a new audio effect. `docs/content/effects/audio.md` explains every
field.

## Register it

All in `crates/hypercolor-core/src/effect/builtin/mod.rs`: the `mod` line, the
`pub use`, an entry in `builtin_metadata()`, an arm in `create_builtin_renderer()`,
and a row in the module docs. Then update the tests that list the builtins:
`register_builtin_effects_populates_registry` and
`registered_builtins_use_human_readable_names_and_stable_native_keys` in
`tests/builtin_effect_tests.rs`. Add the effect to
`docs/content/effects/catalog.md`.

| Mistake | What you see |
|---|---|
| No `builtin_metadata()` entry | It compiles, and the effect is never listed |
| No `create_builtin_renderer()` arm | Listed, then fails with "is registered but has no built-in renderer implementation" |
| Arm name differs from the last part of `EffectSource::Native { path }` | The same failure |
| Two presets with one name | The whole effect is skipped, with "duplicate preset id" in the log |
| `builtin_effect_id` name changed later | Saved scenes lose the effect |

Build controls and presets with the constructors in `builtin/common.rs`. In
`apply_controls`, accept both `ControlValue::Enum` and `ControlValue::Text` for a
dropdown.

## Copy from

| Need | File |
|---|---|
| Smallest complete effect | `breathing.rs` |
| Unchanging output, cached | `solid_color.rs` |
| Oklab and OKLCH gradients | `gradient.rs` |
| Kept frame, trails, timed spawning | `color_wave.rs` |
| Audio without strobing | `audio_pulse.rs` |
| Screen pixels | `screen_cast.rs` |
| Uploaded files, slow loading | `media_player.rs` |

## Test and finish

`tests/builtin_effect_tests.rs` has the fixtures: `frame`, `frame_with_size`,
`frame_with_audio`, `frame_with_screen`, `render_frame`, and `apply_test_control`.
Compare two frames that differ in one input instead of asserting exact pixels. Cover
the defaults, every control, a size change between frames, silence, and the same
elapsed time split into 10 and 60 FPS steps.

```bash
just test-crate hypercolor-core
just verify
```
