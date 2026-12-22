# Effect renderer reference

What each defaulted trait method is for, and the details that are easy to get wrong.
Signatures are in `crates/hypercolor-core/src/effect/traits.rs`.

## When to override a default

| Method | Default | Override when |
|---|---|---|
| `init_with_canvas_size` | Calls `init` | You need the size before the first frame |
| `render_cpu_output` | New canvas, then `render_into` | Your output often repeats. Pass a kept canvas to `render_cpu_frame`, which returns it untouched if the size still matches. Drop the kept canvas whenever anything the picture depends on changes, or the effect freezes |
| `render_output` | Calls `render_cpu_output` | You produce a GPU frame (Servo does), or have none ready and return `EffectRenderOutput::Pending` |
| `advance_output` | Nothing | You have work in flight that must move on although nobody takes this frame |
| `initialize_controls` | Sends the full set through `apply_controls` | Replacing all state differs from applying a change |
| `bind_asset_library` | Nothing | You resolve uploaded files by asset id |
| `set_display_descriptor` | Nothing | You draw on an LCD. Called before `init_with_canvas_size` |
| `preview_canvas` | `None` | The control panel should show a larger source image, as Web Viewport does for its crop |
| `park` | Nothing | You work between frames without being asked, such as a page with timers. The next render call resumes you |
| `is_warming` | `false` | Your content takes time to arrive. The loop keeps rendering until it does, then may park |
| `has_failed` | `false` | Your content is gone for good. The pool rebuilds a failed renderer instead of reusing it |

### Caching a frame

Drop the cache in `apply_controls`, and let `render_cpu_frame` handle the size:

```rust
fn render_cpu_output(&mut self, input: &FrameInput<'_>) -> anyhow::Result<EffectRenderOutput> {
    let output = render_cpu_frame(self.cached_frame.take(), input, self)?;
    self.cached_frame = output.as_cpu_canvas().cloned();
    Ok(output)
}
```

Cloning a `Canvas` copies a handle. The pixels are copied only when one of the
copies is written to while the other still exists, which is what happens in an
effect that keeps its last frame and draws over it.

## Call order

`set_display_descriptor` and `bind_asset_library`, then `init_with_canvas_size`, then
`initialize_controls`, then frames, with `apply_controls` between them, then
`destroy`. One instance exists per layer, so the same effect in two zones never shares
state. Time and `frame_number` belong to the layer and stop while the loop is parked.

## Per-frame data beyond audio

- **`screen`**: `input.screen.and_then(|screen| screen.surface_canvas())` gives CPU
  pixels or `None`. Set `screen_reactive: true` in the metadata.
- **`interaction`**: keyboard, mouse, touches, and device buttons. Set
  `input_reactive: true`. `sources.input_availability` tells you whether a source is
  routed, healthy, and fresh, so you can tell "no keys pressed" from "no input".
  `sources.device_surfaces` maps touches onto the canvas and is `None` without a
  placed device.
- **`sensors`**: a `SystemSnapshot`. Loads are plain numbers, while temperatures and
  GPU values are `Option`.
- **`sources.media`, `.net`, `.lighting`**: `None` until the first snapshot arrives,
  and permanently on platforms without a producer.

The metadata flags decide what the daemon captures
(`render_thread/scene_snapshot.rs`). Reading a field without its flag compiles, and
works only while some other effect asks for the same source.

## Audio fields

Names differ from the ones scripts see. In Rust they are `rms_level`, `peak_level`,
`beat_detected`, `beat_confidence`, `beat_phase`, `beat_pulse`, `bpm` (0 when
unknown), `onset_detected`, `onset_pulse`, `spectral_centroid`, `spectral_flux`,
`spectrum` (200 log-spaced bins), `mel_bands` (24), and `chromagram` (12, C first).
`bass()`, `mid()`, and `treble()` average bins 0-39, 40-129, and 130-199, which is
20 to 80 Hz, 80 Hz to 1.8 kHz, and 1.8 to 20 kHz. The comments in `audio.rs` give
other frequencies. Go by the bins.

- `beat_pulse` falls in a straight line and reaches 0 within 200 ms. For a longer
  tail, keep your own envelope with an exponential decay.
- `beat_pulse` and `onset_pulse` jump to 1.0 at any volume. Scripts see them scaled by
  loudness, and you do not, so a quiet passage triggers full motion unless you scale it
  yourself. `(rms_level * 2.8).clamp(0.0, 1.0)` is the factor `effect/lightscript.rs`
  uses for scripts.
- `beat_detected` fires on attacks below 250 Hz, a wider range than `bass()`.
- `chromagram` fades to zero for drums and noise. Hold your last hue.

## Control values

| Control | Variant to match |
|---|---|
| Slider | `as_effect_f32()`, which refuses non-finite values |
| Color | `ColorLinear(LinearRgba)` |
| Toggle | `Bool` |
| Dropdown | `Enum` or `Text` |
| Rectangle | `Rect(NormalizedRect)` |
| Asset, text | `Text` |

Values have passed the definition's own checks when they reach you. Still guard
against zero before you divide by one, since tests and presets can sit at the
minimum. Ignore ids you do not know.

## Media

`media_player.rs` finds files through the bound `AssetLibrary` with `try_read`,
because a frame must never wait for a lock. It draws black until the file is ready
and reports that through `is_warming`. Decoders are in `effect/media/`: images,
animations, Lottie, and video. Video decoding uses the platform (Media Foundation on
Windows, AVFoundation on macOS, `ffmpeg` and `ffprobe` from the path on Linux) and
runs on its own thread.

## Fixtures

- `AudioData` has no `Default`, because its arrays have fixed lengths. Start from
  `AudioData::silence()` and change fields.
- A `FrameInput` literal needs every field. Use the helpers in the test file.
- `frame(time, number)` sets a fixed `delta_secs` of 1/60 second. For a frame-rate
  test, change `delta_secs` on the returned value.
- Assert on differences. This is the pattern for "a beat moves something, and does not
  brighten everything":

```rust
let mut quiet = AudioData::silence();
quiet.rms_level = 0.5;
let mut beat = quiet.clone();
beat.beat_detected = true;
beat.beat_pulse = 1.0;

let before = without_beat.render_frame(&frame_with_audio(0.0, &quiet)).expect("quiet");
let after = with_beat.render_frame(&frame_with_audio(0.0, &beat)).expect("beat");
assert_ne!(before.get_pixel(W / 2, H / 2), after.get_pixel(W / 2, H / 2));
assert_eq!(before.get_pixel(0, 0), after.get_pixel(0, 0));
```
