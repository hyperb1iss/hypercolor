+++
title = "Native Rust effects"
description = "Write an effect that is compiled into the daemon: the renderer trait, per-frame input, controls, registration, and tests."
weight = 90
template = "page.html"
+++

A native effect is a Rust struct compiled into the engine. It fills a canvas on the CPU, with no web page involved. Hypercolor uses native effects for things that must work in every build: plain colors, simple motion, calibration patterns, and sources such as media and screen capture.

Most new effects belong in the [TypeScript SDK](@/effects/typescript-effects.md) or in a [shader](@/effects/glsl-effects.md), where you can change them without rebuilding the daemon. Choose native when the effect has to work without Servo, the web engine that renders HTML effects.

Native means compiled Rust on the CPU. There is no native GPU path for effects. The `Shader` effect source exists in the types and is rejected when you try to run it, and shader effects run as WebGL2 inside Servo.

## Where they live

Each effect is one module in `crates/hypercolor-core/src/effect/builtin/`:

| Module | What it does | Good example of |
|---|---|---|
| `solid_color` | One color, splits, and checkers | Caching a frame that does not change |
| `breathing` | A slow brightness pulse | The shortest complete effect |
| `gradient` | Blends two or three colors | Oklab and OKLCH interpolation |
| `rainbow` | A moving hue sweep | Hue cycling |
| `color_wave` | Bands that travel and leave trails | Keeping the last frame, spawning over time |
| `color_zones` | A grid with a color for each cell | Many related controls |
| `audio_pulse` | Rings that expand on the beat | Audio without strobing |
| `calibration` | High-contrast patterns for checking a layout | Exact geometry |
| `screen_cast` | A crop of your screen | Reading screen capture |
| `media_player` | Images, animations, and video | Uploaded files |
| `web_viewport` | A web page. Only in builds with Servo | A renderer that wraps Servo |

`common.rs` holds the constructors they share, and `mod.rs` registers them.

{% <callout type="warning"> %}
In a daemon built with Servo, several of these are replaced by SDK versions of the same effect. The SDK version declares `builtinId: 'breathing'`, for example, and takes over that effect's id. If you change a native effect and nothing happens, look for a matching `builtinId` in `sdk/src/effects/`. `hypercolor effects list --source native` shows the ones your daemon still runs natively.
{% </callout> %}

## The renderer trait

Every renderer implements `EffectRenderer`, defined in `crates/hypercolor-core/src/effect/traits.rs`. You have to write these methods:

| Method | When it runs | What to do |
|---|---|---|
| `init` | Once, when the effect starts | Set up from the metadata. An error stops the effect |
| `render_into` | Every frame | Draw into the canvas you are given |
| `apply_controls` | Before the first frame, then whenever settings change | Store the new values |
| `destroy` | Once, at the end | Release what `init` acquired. Often empty |

The others have defaults that suit most effects:

| Method | Override it when |
|---|---|
| `init_with_canvas_size` | You need the canvas size before the first frame |
| `render_cpu_output` | Your output is often unchanged, and you can hand back a cached frame |
| `render_output`, `advance_output` | You produce frames on the GPU |
| `initialize_controls` | Starting from a full set of controls differs from applying a change |
| `bind_asset_library` | You show files the user uploaded |
| `set_display_descriptor` | You draw on an LCD and adapt to its shape |
| `preview_canvas` | You have a larger source image to show in the control panel |
| `park` | You do work between frames that should stop when nobody is watching |
| `is_warming` | Your first real frame takes a while, such as a file that has to load |
| `has_failed` | Your content can fail for good, and only a rebuild would help |

The trait is `Send` but not `Sync`. One thread at a time uses your renderer, so plain fields are fine for state.

## A complete effect

```rust
use std::path::PathBuf;

use hypercolor_types::canvas::{Canvas, LinearRgba};
use hypercolor_types::control::{ControlDeltaBatch, ControlValue};
use hypercolor_types::effect::{EffectCategory, EffectMetadata, EffectSource};

use super::common::{builtin_effect_id, color_control, slider_control};
use crate::effect::traits::{EffectRenderer, FrameInput, prepare_target_canvas};

pub struct TideRenderer {
    color: LinearRgba,
    period_secs: f32,
    phase: f32,
}

impl TideRenderer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            color: LinearRgba::new(0.0, 0.35, 1.0, 1.0),
            period_secs: 6.0,
            phase: 0.0,
        }
    }
}

impl Default for TideRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectRenderer for TideRenderer {
    fn init(&mut self, _metadata: &EffectMetadata) -> anyhow::Result<()> {
        Ok(())
    }

    fn render_into(&mut self, input: &FrameInput<'_>, canvas: &mut Canvas) -> anyhow::Result<()> {
        prepare_target_canvas(canvas, input.canvas_width, input.canvas_height);

        self.phase = (self.phase + input.delta_secs / self.period_secs).fract();
        let level = 0.15 + 0.85 * (0.5 - 0.5 * (self.phase * std::f32::consts::TAU).cos());

        let pixel = LinearRgba::new(
            self.color.r * level,
            self.color.g * level,
            self.color.b * level,
            1.0,
        );
        canvas.fill(pixel.to_encoded());
        Ok(())
    }

    fn apply_controls(&mut self, batch: &ControlDeltaBatch<'_>) -> anyhow::Result<()> {
        for (control_id, value) in batch.changes {
            match control_id.as_str() {
                "color" => {
                    if let ControlValue::ColorLinear(color) = value {
                        self.color = *color;
                    }
                }
                "period" => {
                    if let Some(value) = value.as_effect_f32() {
                        self.period_secs = value.max(0.1);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn destroy(&mut self) {}
}

pub(super) fn metadata() -> EffectMetadata {
    EffectMetadata {
        id: builtin_effect_id("tide"),
        name: "Tide".into(),
        author: "Hypercolor".into(),
        version: "0.1.0".into(),
        description: "A color that swells and recedes".into(),
        category: EffectCategory::Ambient,
        tags: vec!["calm".into()],
        controls: vec![
            color_control(
                "color",
                "Color",
                [0.0, 0.35, 1.0, 1.0],
                "Colors",
                "The color at its brightest.",
            ),
            slider_control(
                "period",
                "Period",
                6.0,
                1.0,
                20.0,
                0.5,
                "Motion",
                "Seconds for one full swell.",
            ),
        ],
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        source: EffectSource::Native {
            path: PathBuf::from("builtin/tide"),
        },
        license: Some("Apache-2.0".into()),
    }
}
```

The phase is accumulated from `delta_secs`, so the motion stays smooth when someone drags the period slider. Computing it from `time_secs / period` would make it jump.

## What each frame gives you

`FrameInput` carries everything a renderer can read:

| Field | What it holds |
|---|---|
| `time_secs` | Seconds since the effect started, as `f64` |
| `delta_secs` | Seconds since the last frame, as `f32` |
| `frame_number` | A counter. Never use it for motion |
| `canvas_width`, `canvas_height` | The size to draw at. It can change between frames |
| `audio` | The current audio analysis. Silence when there is no sound or the zone ignores audio |
| `interaction` | Keyboard, mouse, touches, and device buttons |
| `screen` | The current screen capture, if one is running |
| `sensors` | CPU, GPU, and memory readings. Empty before the first poll |
| `sources` | Data for display faces (`media`, `net`, `lighting`), the state of the input source, and where touch surfaces sit on the canvas |

`audio` and `sensors` are always present, so you can read them without a check. `screen` is optional, and a capture that lives on the GPU has no pixels for a native effect: `surface_canvas()` returns `None`. Draw something sensible in that case.

For audio, set `audio_reactive: true` in the metadata. Prefer `beat_pulse` over `beat_detected`, and turn it into motion before you turn it into brightness. [Audio](@/effects/audio.md#native-rust-effects) lists the fields and how they differ from the names scripts see.

## Drawing

Call `prepare_target_canvas` first, on every frame. It gives the canvas the right size, which can change while your effect runs. It does not clear anything.

Never rely on what is already in the canvas. It may be new and black, or it may hold some earlier frame. Cover every pixel or start with `fill`, and if you want trails, keep a copy of your last frame the way `color_wave` does. Copying a `Canvas` is cheap until one of the copies changes.

| Method | Use |
|---|---|
| `fill(color)` | One color everywhere |
| `fill_with(\|x, y\| ...)` | Compute each pixel |
| `set_pixel(x, y, color)`, `get_pixel(x, y)` | A few pixels |
| `as_rgba_bytes_mut()` | Bulk work, with four bytes per pixel |
| `sample_nearest`, `sample_bilinear`, `sample_area` | Read at coordinates from 0 to 1 |

The canvas holds sRGB bytes. Do your math in `LinearRgba` and call `to_encoded()` at the end. Color controls already arrive in linear light. For gradients, `Oklab` and `Oklch` have `lerp` and convert both ways. [Color science](@/effects/color-science.md) explains what happens after your canvas leaves the effect.

## Controls

Build definitions with the constructors in `common.rs`: `color_control`, `slider_control`, `toggle_control`, `dropdown_control`, `rect_control`, `asset_control`, and `text_control` (in Servo builds). `preset` and `preset_with_desc` build presets.

Values are checked against the definition before they reach you. In `apply_controls`, handle every id you declared:

| Control | Match |
|---|---|
| Slider | `value.as_effect_f32()` |
| Color | `ControlValue::ColorLinear` |
| Toggle | `ControlValue::Bool` |
| Dropdown | `ControlValue::Enum`, and `ControlValue::Text` to be safe |
| Rectangle | `ControlValue::Rect` |
| Asset, text | `ControlValue::Text` |

## Register it

All of this is in `crates/hypercolor-core/src/effect/builtin/mod.rs`:

```rust
mod tide;
pub use self::tide::TideRenderer;

// in builtin_metadata()
tide::metadata(),

// in create_builtin_renderer()
"tide" => Some(Box::new(TideRenderer::new())),
```

Add a line to the table in the module docs too, and list the effect in the [catalog](@/effects/catalog.md).

The tests in `crates/hypercolor-core/tests/builtin_effect_tests.rs` know which builtins exist, so they fail until you add yours. Update `register_builtin_effects_populates_registry` and `registered_builtins_use_human_readable_names_and_stable_native_keys`.

The name in `create_builtin_renderer` must match the last part of the path in your metadata. Two mistakes are easy to miss:

- **Forget the metadata line** and everything compiles, but the effect is never listed.
- **Use the same preset name twice** and the whole effect is skipped, with an error in the daemon log.

The effect's id is derived from the name you pass to `builtin_effect_id`. Saved scenes refer to it, so do not rename an effect once it has shipped.

## Test it

Tests live in `crates/hypercolor-core/tests/builtin_effect_tests.rs`. That file has helpers for building a frame (`frame`, `frame_with_size`, `frame_with_audio`, `frame_with_screen`), `render_frame` for drawing one, and `apply_test_control` for changing a setting:

```rust
#[test]
fn tide_changes_over_time() {
    let mut renderer = TideRenderer::new();
    renderer.init(&make_metadata("tide")).expect("init");

    let first = renderer.render_frame(&frame(0.0, 0)).expect("first frame");
    let mut later = first.clone();
    for number in 1..=60_u32 {
        later = renderer
            .render_frame(&frame(f64::from(number) / 60.0, u64::from(number)))
            .expect("later frame");
    }

    assert_ne!(first.get_pixel(0, 0), later.get_pixel(0, 0));
}
```

Compare two frames that differ in one thing, as this does, instead of checking exact colors. Cover the default settings, each control, a canvas that changes size, and silence if you use audio. Then run:

```bash
just test-crate hypercolor-core
just verify
```

[Adding an effect](@/contributing/adding-an-effect.md) covers the rest of the way to a pull request.
