//! Tests for built-in native effect renderers.
//!
//! Verifies initialization, frame production, control responsiveness,
//! audio reactivity, and full lifecycle for every built-in renderer.

#[path = "support/control_renderer.rs"]
mod control_renderer;

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use hypercolor_core::effect::builtin::{
    AudioPulseRenderer, BreathingRenderer, CalibrationRenderer, ColorWaveRenderer,
    ColorZonesRenderer, GradientRenderer, RainbowRenderer, ScreenCastRenderer, SolidColorRenderer,
    create_builtin_renderer, register_builtin_effects,
};
use hypercolor_core::effect::{EffectRegistry, EffectRenderer, FrameInput};
use hypercolor_core::input::screen::consumer::{
    CaptureConfig, ColorTuning, PixelExtent, ScreenCaptureInput, SyntheticScreenPublisher,
};
use hypercolor_core::input::{InputData, InteractionData, ManagedSource, ScreenBranchPublication};
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_types::audio::AudioData;
use hypercolor_types::canvas::{Canvas, Rgba};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{EffectCategory, EffectId, EffectMetadata, EffectSource};
use hypercolor_types::sensor::SystemSnapshot;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    StripDirection,
};
use hypercolor_types::viewport::ViewportRect;
use uuid::Uuid;

use control_renderer::TestControlRenderer;

// ── Helpers ─────────────────────────────────────────────────────────────────

const W: u32 = 32;
const H: u32 = 16;
static SILENCE: LazyLock<AudioData> = LazyLock::new(AudioData::silence);
static DEFAULT_INTERACTION: LazyLock<InteractionData> = LazyLock::new(InteractionData::default);
static EMPTY_SENSORS: LazyLock<SystemSnapshot> = LazyLock::new(SystemSnapshot::empty);

trait RenderFrameExt: EffectRenderer {
    fn render_frame(&mut self, input: &FrameInput<'_>) -> anyhow::Result<Canvas> {
        let mut canvas = Canvas::new(input.canvas_width, input.canvas_height);
        self.render_into(input, &mut canvas)?;
        Ok(canvas)
    }
}

impl<T: EffectRenderer + ?Sized> RenderFrameExt for T {}

fn make_metadata(name: &str) -> EffectMetadata {
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.into(),
        author: "test".into(),
        version: "0.1.0".into(),
        description: "test effect".into(),
        category: EffectCategory::Ambient,
        tags: vec![],
        controls: Vec::new(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network: hypercolor_types::effect_network::EffectNetwork::default(),
        source: EffectSource::Native {
            path: PathBuf::from(format!("builtin/{name}")),
        },
        license: None,
    }
}

fn frame(time_secs: f64, frame_number: u64) -> FrameInput<'static> {
    FrameInput {
        time_secs,
        delta_secs: 1.0 / 60.0,
        frame_number,
        audio: &SILENCE,
        interaction: &DEFAULT_INTERACTION,
        screen: None,
        sensors: &EMPTY_SENSORS,
        sources: hypercolor_core::effect::FrameDataSources::default(),
        canvas_width: W,
        canvas_height: H,
    }
}

fn frame_with_size(
    time_secs: f64,
    frame_number: u64,
    width: u32,
    height: u32,
) -> FrameInput<'static> {
    FrameInput {
        time_secs,
        delta_secs: 1.0 / 60.0,
        frame_number,
        audio: &SILENCE,
        interaction: &DEFAULT_INTERACTION,
        screen: None,
        sensors: &EMPTY_SENSORS,
        sources: hypercolor_core::effect::FrameDataSources::default(),
        canvas_width: width,
        canvas_height: height,
    }
}

fn frame_with_audio(time_secs: f64, audio: &AudioData) -> FrameInput<'_> {
    FrameInput {
        time_secs,
        delta_secs: 1.0 / 60.0,
        frame_number: 0,
        audio,
        interaction: &DEFAULT_INTERACTION,
        screen: None,
        sensors: &EMPTY_SENSORS,
        sources: hypercolor_core::effect::FrameDataSources::default(),
        canvas_width: W,
        canvas_height: H,
    }
}

fn frame_with_screen(time_secs: f64, screen: &Arc<ScreenBranchPublication>) -> FrameInput<'_> {
    FrameInput {
        time_secs,
        delta_secs: 1.0 / 60.0,
        frame_number: 0,
        audio: &SILENCE,
        interaction: &DEFAULT_INTERACTION,
        screen: Some(screen),
        sensors: &EMPTY_SENSORS,
        sources: hypercolor_core::effect::FrameDataSources::default(),
        canvas_width: W,
        canvas_height: H,
    }
}

/// Publish one exact 4x2 RGBA surface: red on the left, blue on the right.
fn make_screen_publication() -> Arc<ScreenBranchPublication> {
    let mut canvas = Canvas::new(4, 2);
    for y in 0..2 {
        for x in 0..4 {
            let color = if x < 2 {
                Rgba::new(255, 0, 0, 255)
            } else {
                Rgba::new(0, 0, 255, 255)
            };
            canvas.set_pixel(x, y, color);
        }
    }
    publish_canvas(&canvas)
}

fn publish_canvas(canvas: &Canvas) -> Arc<ScreenBranchPublication> {
    let extent = PixelExtent::new(canvas.width(), canvas.height())
        .expect("screen fixture canvas is non-empty");
    SyntheticScreenPublisher::surface(extent).publish_rgba(canvas.as_rgba_bytes())
}

/// Returns true if any pixel in the canvas is not opaque black.
fn has_non_black_pixels(canvas: &hypercolor_types::canvas::Canvas) -> bool {
    canvas.pixels().any(|[r, g, b, _a]| r > 0 || g > 0 || b > 0)
}

/// Returns the pixel at (0, 0).
fn top_left(canvas: &hypercolor_types::canvas::Canvas) -> Rgba {
    canvas.get_pixel(0, 0)
}

fn render_color_wave(renderer: &mut ColorWaveRenderer, frames: u64) -> Canvas {
    let mut canvas = renderer.render_frame(&frame(0.0, 0)).expect("render");

    for i in 1..frames {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        canvas = renderer.render_frame(&frame(t, i)).expect("render");
    }

    canvas
}

fn count_non_black_pixels_in_row(canvas: &Canvas, y: u32) -> usize {
    (0..canvas.width())
        .filter(|&x| canvas.get_pixel(x, y) != Rgba::BLACK)
        .count()
}

fn full_canvas_strip_layout(led_count: u32) -> SpatialLayout {
    SpatialLayout {
        id: format!("hardware-visual-{led_count}"),
        name: format!("Hardware Visual {led_count}"),
        description: None,
        canvas_width: W,
        canvas_height: H,
        zones: vec![Output {
            id: "strip".to_owned(),
            name: "Strip".to_owned(),
            device_id: "test:strip".to_owned(),
            zone_name: None,
            position: NormalizedPosition::new(0.5, 0.5),
            size: NormalizedPosition::new(1.0, 1.0),
            rotation: 0.0,
            scale: 1.0,
            orientation: None,
            topology: LedTopology::Strip {
                count: led_count,
                direction: StripDirection::LeftToRight,
            },
            led_positions: Vec::new(),
            led_mapping: None,
            sampling_mode: Some(SamplingMode::Bilinear),
            edge_behavior: Some(EdgeBehavior::Clamp),
            shape: None,
            shape_preset: None,
            display_order: 0,
            attachment: None,
            brightness: None,
        }],
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn sample_strip(canvas: &Canvas, led_count: u32) -> Vec<[u8; 3]> {
    let engine = SpatialEngine::new(full_canvas_strip_layout(led_count));
    engine
        .sample(canvas)
        .into_iter()
        .next()
        .expect("strip zone should sample")
        .colors
}

fn lit_colors(colors: &[[u8; 3]]) -> impl Iterator<Item = [u8; 3]> + '_ {
    colors
        .iter()
        .copied()
        .filter(|[r, g, b]| u8::max(*r, u8::max(*g, *b)) >= 32)
}

fn average_saturation(colors: &[[u8; 3]]) -> f32 {
    let mut total = 0.0;
    let mut count = 0_u32;
    for [r, g, b] in lit_colors(colors) {
        let min = u8::min(r, u8::min(g, b));
        let max = u8::max(r, u8::max(g, b));
        total += 1.0 - f32::from(min) / f32::from(max);
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        total / count as f32
    }
}

fn max_whiteness_ratio(colors: &[[u8; 3]]) -> f32 {
    lit_colors(colors)
        .map(|[r, g, b]| {
            let min = u8::min(r, u8::min(g, b));
            let max = u8::max(r, u8::max(g, b));
            f32::from(min) / f32::from(max)
        })
        .fold(0.0, f32::max)
}

fn dark_ratio(colors: &[[u8; 3]]) -> f32 {
    let dark = colors
        .iter()
        .filter(|[r, g, b]| u8::max(*r, u8::max(*g, *b)) < 24)
        .count();
    dark as f32 / colors.len() as f32
}

fn changed_led_ratio(previous: &[[u8; 3]], current: &[[u8; 3]]) -> f32 {
    let changed = previous
        .iter()
        .zip(current)
        .filter(|([pr, pg, pb], [cr, cg, cb])| {
            pr.abs_diff(*cr) > 32 || pg.abs_diff(*cg) > 32 || pb.abs_diff(*cb) > 32
        })
        .count();
    changed as f32 / previous.len() as f32
}

// ── Hardware Visual Quality Tests ───────────────────────────────────────────

#[test]
fn hardware_visual_color_zones_stay_vivid_after_led_sampling() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    r.apply_test_control("zone_count", &ControlValue::Enum("2".to_owned()));
    r.apply_test_control("blend", &ControlValue::Float(0.0));
    r.apply_test_control("zone_1", &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]));
    r.apply_test_control("zone_2", &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    for led_count in [8, 96] {
        let colors = sample_strip(&canvas, led_count);
        assert!(
            average_saturation(&colors) >= 0.95,
            "{led_count}-LED strip should keep vivid saturation"
        );
        assert!(
            max_whiteness_ratio(&colors) <= 0.05,
            "{led_count}-LED strip should not wash vivid zones toward white"
        );
    }
}

#[test]
fn hardware_visual_color_wave_preserves_dark_space_after_led_sampling() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");
    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "wave_color",
        &ControlValue::linear_color([0.0, 1.0, 0.92, 1.0]),
    );
    r.apply_test_control("wave_width", &ControlValue::Float(6.0));
    r.apply_test_control("speed", &ControlValue::Float(100.0));
    r.apply_test_control("trail", &ControlValue::Float(0.0));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    for led_count in [8, 96] {
        let colors = sample_strip(&canvas, led_count);
        assert!(
            dark_ratio(&colors) >= 0.5,
            "{led_count}-LED strip should retain intentional negative space"
        );
        assert!(
            average_saturation(&colors) >= 0.7,
            "{led_count}-LED strip should keep the wave color saturated"
        );
    }
}

#[test]
fn hardware_visual_color_wave_retained_frames_do_not_flicker() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");
    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "wave_color",
        &ControlValue::linear_color([0.0, 1.0, 0.92, 1.0]),
    );
    r.apply_test_control("wave_width", &ControlValue::Float(12.0));
    r.apply_test_control("speed", &ControlValue::Float(35.0));
    r.apply_test_control("trail", &ControlValue::Float(80.0));

    let mut previous = sample_strip(&r.render_frame(&frame(0.0, 0)).expect("render"), 32);
    for frame_number in 1..12 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let time_secs = frame_number as f64 / 60.0;
        let current = sample_strip(
            &r.render_frame(&frame(time_secs, frame_number))
                .expect("render"),
            32,
        );
        assert!(
            changed_led_ratio(&previous, &current) <= 0.35,
            "retained color-wave frames should evolve smoothly at frame {frame_number}"
        );
        previous = current;
    }
}

// ── Initialization Tests ────────────────────────────────────────────────────

#[test]
fn solid_color_initializes() {
    let mut r = SolidColorRenderer::new();
    r.init(&make_metadata("solid_color"))
        .expect("init should succeed");
}

#[test]
fn static_outputs_share_pixels_until_controls_or_size_change() {
    for name in ["solid_color", "color_zones", "gradient"] {
        let mut renderer = create_builtin_renderer(name).expect("static renderer");
        renderer.init(&make_metadata(name)).expect("init");
        let mut render = |input: FrameInput<'_>| {
            renderer
                .render_output(&input)
                .expect("output")
                .into_cpu_canvas()
                .expect("canvas")
        };
        let first = render(frame(0.0, 0));
        let second = render(frame(1.0, 1));
        assert!(
            std::ptr::eq(first.as_rgba_bytes(), second.as_rgba_bytes()),
            "{name}"
        );
        let resized = render(frame_with_size(2.0, 2, H, W));
        assert_eq!((resized.width(), resized.height()), (H, W));

        renderer.apply_test_control("brightness", &ControlValue::Float(0.0));
        let dark = renderer
            .render_cpu_output(&frame_with_size(3.0, 3, H, W))
            .expect("adjusted output")
            .into_cpu_canvas()
            .expect("adjusted canvas");
        assert_ne!(resized.as_rgba_bytes(), dark.as_rgba_bytes(), "{name}");
        assert_eq!(dark.get_pixel(0, 0), Rgba::BLACK, "{name}");
    }
}

#[test]
fn moving_horizontal_gradient_repeats_each_ramp_and_advances() {
    let mut renderer = GradientRenderer::new();
    renderer.apply_test_control("speed", &ControlValue::Float(0.25));
    let mut render = |time, number| {
        renderer
            .render_output(&frame_with_size(time, number, 17, 5))
            .expect("output")
            .into_cpu_canvas()
            .expect("canvas")
    };
    let first = render(0.0, 0);
    let next = render(1.0, 1);
    assert_ne!(first.as_rgba_bytes(), next.as_rgba_bytes());
    for row in next.as_rgba_bytes().as_chunks::<{ 17 * 4 }>().0 {
        assert_eq!(row, &next.as_rgba_bytes()[..17 * 4]);
    }
}

#[test]
fn audio_pulse_cpu_output_matches_an_opaque_target() {
    let mut renderer = AudioPulseRenderer::new();
    let mut reference = AudioPulseRenderer::new();
    let mut audio = AudioData::silence();
    audio.rms_level = 0.125;
    for (w, h) in [(1, 1), (16, 12), (17, 12), (16, 13), (17, 13)] {
        for beat in [false, true, false] {
            audio.beat_detected = beat;
            let input = FrameInput {
                audio: &audio,
                ..frame_with_size(0.0, 0, w, h)
            };
            let canvas = renderer
                .render_cpu_output(&input)
                .expect("audio pulse output")
                .into_cpu_canvas()
                .expect("CPU canvas");
            let opaque = reference.render_frame(&input).expect("opaque target");
            assert_eq!(canvas.as_rgba_bytes(), opaque.as_rgba_bytes());
        }
    }
}

#[test]
fn audio_pulse_mirrors_rings_across_odd_and_even_axes() {
    let mut audio = AudioData::silence();
    audio.beat_detected = true;
    for (w, h) in [(17, 12), (16, 13), (17, 13), (1, 1)] {
        let mut renderer = AudioPulseRenderer::new();
        let input = FrameInput {
            audio: &audio,
            ..frame_with_size(0.0, 0, w, h)
        };
        let canvas = renderer.render_frame(&input).expect("pulse");
        for y in 0..h {
            for x in 0..w {
                let pixel = canvas.get_pixel(x, y);
                assert_eq!(pixel.a, 255);
                assert_eq!(pixel, canvas.get_pixel(w - 1 - x, y));
                assert_eq!(pixel, canvas.get_pixel(x, h - 1 - y));
            }
        }
    }
}

#[test]
fn gradient_initializes() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient"))
        .expect("init should succeed");
}

#[test]
fn rainbow_initializes() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow"))
        .expect("init should succeed");
}

#[test]
fn breathing_initializes() {
    let mut r = BreathingRenderer::new();
    r.init(&make_metadata("breathing"))
        .expect("init should succeed");
}

#[test]
fn audio_pulse_initializes() {
    let mut r = AudioPulseRenderer::new();
    r.init(&make_metadata("audio_pulse"))
        .expect("init should succeed");
}

#[test]
fn color_wave_initializes() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave"))
        .expect("init should succeed");
}

#[test]
fn calibration_initializes() {
    let mut r = CalibrationRenderer::new();
    r.init(&make_metadata("calibration"))
        .expect("init should succeed");
}

// ── Non-Black Canvas Tests ──────────────────────────────────────────────────

#[test]
fn solid_color_produces_non_black() {
    let mut r = SolidColorRenderer::new();
    r.init(&make_metadata("solid_color")).expect("init");
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert!(
        has_non_black_pixels(&canvas),
        "solid color should produce non-black pixels"
    );
}

#[test]
fn gradient_produces_non_black() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert!(
        has_non_black_pixels(&canvas),
        "gradient should produce non-black pixels"
    );
}

#[test]
fn rainbow_produces_non_black() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert!(
        has_non_black_pixels(&canvas),
        "rainbow should produce non-black pixels"
    );
}

#[test]
fn breathing_produces_non_black() {
    let mut r = BreathingRenderer::new();
    r.init(&make_metadata("breathing")).expect("init");
    // At t=0, sine wave is at midpoint, so we get some brightness
    let canvas = r.render_frame(&frame(0.5, 30)).expect("render");
    assert!(
        has_non_black_pixels(&canvas),
        "breathing should produce non-black pixels at t=0.5"
    );
}

#[test]
fn audio_pulse_produces_non_black_with_audio() {
    let mut r = AudioPulseRenderer::new();
    r.init(&make_metadata("audio_pulse")).expect("init");
    let mut audio = AudioData::silence();
    audio.rms_level = 0.8;
    let canvas = r
        .render_frame(&frame_with_audio(0.0, &audio))
        .expect("render");
    assert!(
        has_non_black_pixels(&canvas),
        "audio pulse should produce non-black pixels with audio"
    );
}

#[test]
fn color_wave_produces_non_black() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");
    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control("wave_width", &ControlValue::Float(8.0));
    r.apply_test_control("speed", &ControlValue::Float(100.0));
    r.apply_test_control("trail", &ControlValue::Float(0.0));
    let canvas = render_color_wave(&mut r, 1);
    assert!(
        has_non_black_pixels(&canvas),
        "color wave should produce non-black pixels"
    );
}

#[test]
fn calibration_produces_non_black() {
    let mut r = CalibrationRenderer::new();
    r.init(&make_metadata("calibration")).expect("init");
    let canvas = r.render_frame(&frame(0.5, 30)).expect("render");
    assert!(has_non_black_pixels(&canvas));
}

// ── Control Value Tests ─────────────────────────────────────────────────────

#[test]
fn solid_color_changes_with_control() {
    let mut r = SolidColorRenderer::new();
    r.init(&make_metadata("solid_color")).expect("init");

    // Default is white
    let canvas1 = r.render_frame(&frame(0.0, 0)).expect("render");
    let p1 = top_left(&canvas1);

    // Change to pure red
    r.apply_test_control("color", &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]));
    let canvas2 = r.render_frame(&frame(0.0, 1)).expect("render");
    let p2 = top_left(&canvas2);

    assert_ne!(p1, p2, "changing color control should change output");
    assert_eq!(p2.r, 255);
    assert_eq!(p2.g, 0);
    assert_eq!(p2.b, 0);
}

#[test]
fn solid_color_brightness_control() {
    let mut r = SolidColorRenderer::new();
    r.init(&make_metadata("solid_color")).expect("init");

    r.apply_test_control("color", &ControlValue::linear_color([1.0, 1.0, 1.0, 1.0]));
    r.apply_test_control("brightness", &ControlValue::Float(0.5));
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let p = top_left(&canvas);

    // At 50% linear brightness, the sRGB-encoded canvas value is around 188.
    assert!(
        p.r > 180 && p.r < 195,
        "brightness should dim the color, got r={}",
        p.r
    );
}

#[test]
fn gradient_angle_control() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    // Horizontal gradient: pixels across X should differ
    r.apply_test_control("angle", &ControlValue::Float(0.0));
    r.apply_test_control("speed", &ControlValue::Float(0.0)); // freeze animation
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    let right = canvas.get_pixel(W - 1, 0);
    assert_ne!(left, right, "horizontal gradient endpoints should differ");
}

#[test]
fn solid_color_split_pattern_uses_secondary_color() {
    let mut r = SolidColorRenderer::new();
    r.init(&make_metadata("solid_color")).expect("init");

    r.apply_test_control("pattern", &ControlValue::Enum("Vertical Split".into()));
    r.apply_test_control("position", &ControlValue::Float(0.5));
    r.apply_test_control("color", &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]));
    r.apply_test_control(
        "secondary_color",
        &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
    );

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    let right = canvas.get_pixel(W - 1, 0);

    assert!(left.r > left.b, "left side should favor the primary color");
    assert!(
        right.b > right.r,
        "right side should favor the secondary color"
    );
}

#[test]
fn rainbow_speed_control() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    r.apply_test_control("speed", &ControlValue::Float(0.0));
    let canvas1 = r.render_frame(&frame(0.0, 0)).expect("render t=0");
    let canvas2 = r.render_frame(&frame(10.0, 600)).expect("render t=10");

    // With speed=0, frames at different times should be identical
    let p1 = top_left(&canvas1);
    let p2 = top_left(&canvas2);
    assert_eq!(p1, p2, "with speed=0, rainbow should be static");
}

#[test]
fn breathing_speed_control() {
    let mut r = BreathingRenderer::new();
    r.init(&make_metadata("breathing")).expect("init");

    r.apply_test_control("speed", &ControlValue::Float(60.0)); // 60 BPM = 1 Hz
    r.apply_test_control("color", &ControlValue::linear_color([1.0, 1.0, 1.0, 1.0]));
    r.apply_test_control("min_brightness", &ControlValue::Float(0.0));
    r.apply_test_control("max_brightness", &ControlValue::Float(1.0));

    // At t=0 sine is 0, brightness is midpoint
    let canvas_start = r.render_frame(&frame(0.0, 0)).expect("render t=0");
    // At t=0.25 sine is 1 (peak)
    let canvas_peak = r.render_frame(&frame(0.25, 15)).expect("render t=0.25");

    let p_start = top_left(&canvas_start);
    let p_peak = top_left(&canvas_peak);

    assert_ne!(
        p_start, p_peak,
        "breathing should vary brightness over time"
    );
}

// ── Audio Reactivity Tests ──────────────────────────────────────────────────

#[test]
fn audio_pulse_responds_to_silence_vs_loud() {
    let mut r = AudioPulseRenderer::new();
    r.init(&make_metadata("audio_pulse")).expect("init");

    // Silence
    let canvas_silent = r
        .render_frame(&frame_with_audio(0.0, &AudioData::silence()))
        .expect("render silent");
    let p_silent = top_left(&canvas_silent);

    // Loud audio
    let mut loud = AudioData::silence();
    loud.rms_level = 1.0;
    let canvas_loud = r
        .render_frame(&frame_with_audio(0.0, &loud))
        .expect("render loud");
    let p_loud = top_left(&canvas_loud);

    assert_ne!(
        p_silent, p_loud,
        "audio pulse should look different with silence vs loud audio"
    );
}

#[test]
fn audio_pulse_responds_to_beat() {
    let mut r = AudioPulseRenderer::new();
    r.init(&make_metadata("audio_pulse")).expect("init");

    // Same RMS on both frames so only the beat differs.
    let mut steady = AudioData::silence();
    steady.rms_level = 0.5;
    let canvas_no_beat = r
        .render_frame(&frame_with_audio(0.0, &steady))
        .expect("render no beat");

    let mut beat_audio = AudioData::silence();
    beat_audio.beat_detected = true;
    beat_audio.rms_level = 0.5;
    let canvas_beat = r
        .render_frame(&frame_with_audio(0.0, &beat_audio))
        .expect("render with beat");

    let center_no_beat = canvas_no_beat.get_pixel(W / 2, H / 2);
    let center_beat = canvas_beat.get_pixel(W / 2, H / 2);

    assert_ne!(
        center_no_beat, center_beat,
        "a beat should spawn a ring visible at the canvas center"
    );
}

#[test]
fn audio_pulse_can_widen_an_offscreen_ring_back_into_view() {
    let mut renderer = AudioPulseRenderer::new();
    let mut audio = AudioData::silence();
    audio.rms_level = 0.125;
    let floor = renderer
        .render_frame(&frame_with_audio(0.0, &audio))
        .expect("ambient floor");

    // At radius 1.296 even the inner edge of the default ring is past the corners.
    audio.beat_detected = true;
    let beat = FrameInput {
        delta_secs: 0.6,
        ..frame_with_audio(0.6, &audio)
    };
    let mut canvas = renderer.render_frame(&beat).expect("offscreen ring");
    assert_eq!(canvas.as_rgba_bytes(), floor.as_rgba_bytes());

    renderer.apply_test_control("wave_width", &ControlValue::Float(0.5));
    audio.beat_detected = false;
    let paused = FrameInput {
        delta_secs: 0.0,
        ..frame_with_audio(0.6, &audio)
    };
    renderer
        .render_into(&paused, &mut canvas)
        .expect("wider ring");
    assert_ne!(top_left(&canvas), top_left(&floor));
    assert_eq!(
        canvas.get_pixel(W / 2, H / 2),
        floor.get_pixel(W / 2, H / 2)
    );
}

#[test]
fn audio_pulse_beat_does_not_brighten_far_field() {
    let mut r = AudioPulseRenderer::new();
    r.init(&make_metadata("audio_pulse")).expect("init");

    // Same RMS on both frames so the ambient floor is identical.
    let mut steady = AudioData::silence();
    steady.rms_level = 0.5;
    let canvas_no_beat = r
        .render_frame(&frame_with_audio(0.0, &steady))
        .expect("render no beat");

    let mut beat_audio = AudioData::silence();
    beat_audio.beat_detected = true;
    beat_audio.rms_level = 0.5;
    let canvas_beat = r
        .render_frame(&frame_with_audio(0.0, &beat_audio))
        .expect("render with beat");

    // The freshly spawned ring sits near the center; the far corner must be
    // untouched — beat energy drives ring motion, never a canvas-wide
    // brightness add.
    assert_eq!(
        top_left(&canvas_no_beat),
        top_left(&canvas_beat),
        "beat energy must not flat-boost pixels far from the ring"
    );
}

// ── Gradient Spatial Tests ──────────────────────────────────────────────────

#[test]
fn gradient_has_spatial_variation() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    r.apply_test_control("angle", &ControlValue::Float(0.0));
    r.apply_test_control("speed", &ControlValue::Float(0.0));
    r.apply_test_control(
        "color_start",
        &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "color_end",
        &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
    );

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    let right = canvas.get_pixel(W - 1, 0);

    assert_ne!(
        left, right,
        "gradient must produce different colors at opposite ends"
    );

    // Left should be reddish, right should be bluish
    assert!(left.r > left.b, "left end should be more red than blue");
    assert!(right.b > right.r, "right end should be more blue than red");
}

#[test]
fn gradient_vertical_varies_along_y() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    r.apply_test_control("angle", &ControlValue::Float(90.0));
    r.apply_test_control("speed", &ControlValue::Float(0.0));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let top = canvas.get_pixel(0, 0);
    let bottom = canvas.get_pixel(0, H - 1);

    assert_ne!(
        top, bottom,
        "vertical gradient should differ between top and bottom"
    );
}

#[test]
fn gradient_middle_color_changes_midpoint_output() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    r.apply_test_control("speed", &ControlValue::Float(0.0));
    r.apply_test_control("use_mid_color", &ControlValue::Bool(true));
    r.apply_test_control(
        "color_start",
        &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "color_mid",
        &ControlValue::linear_color([0.0, 1.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "color_end",
        &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
    );
    r.apply_test_control("midpoint", &ControlValue::Float(0.5));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let center = canvas.get_pixel(W / 2, H / 2);

    assert!(
        center.g >= center.r && center.g >= center.b,
        "middle stop should influence the canvas center"
    );
}

#[test]
fn gradient_repeat_mode_wraps_offset() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    r.apply_test_control("speed", &ControlValue::Float(0.0));
    r.apply_test_control("repeat_mode", &ControlValue::Enum("Repeat".into()));
    r.apply_test_control("offset", &ControlValue::Float(1.0));
    let wrapped = r.render_frame(&frame(0.0, 0)).expect("wrapped render");

    r.apply_test_control("offset", &ControlValue::Float(0.0));
    let baseline = r.render_frame(&frame(0.0, 1)).expect("baseline render");

    assert_eq!(
        top_left(&wrapped),
        top_left(&baseline),
        "repeat mode should wrap a full-cycle offset"
    );
}

// ── Rainbow Temporal Tests ──────────────────────────────────────────────────

#[test]
fn rainbow_changes_over_time() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    let canvas0 = r.render_frame(&frame(0.0, 0)).expect("render frame 0");
    let canvas100 = r.render_frame(&frame(5.0, 100)).expect("render frame 100");

    let p0 = top_left(&canvas0);
    let p100 = top_left(&canvas100);

    assert_ne!(p0, p100, "rainbow should look different at t=0 vs t=5.0");
}

#[test]
fn rainbow_has_spatial_variation() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    let right = canvas.get_pixel(W - 1, 0);

    assert_ne!(
        left, right,
        "rainbow should produce different hues across the canvas"
    );
}

#[test]
fn rainbow_horizontal_is_uniform_down_each_column() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert_eq!(
        canvas.get_pixel(W / 2, 0),
        canvas.get_pixel(W / 2, H - 1),
        "default horizontal sweep should not vary along y"
    );
}

#[test]
fn rainbow_vertical_direction_varies_by_row() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");
    r.apply_test_control("direction", &ControlValue::Enum("Vertical".into()));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert_ne!(
        canvas.get_pixel(0, 0),
        canvas.get_pixel(0, H - 1),
        "vertical sweep should vary along y"
    );
    assert_eq!(
        canvas.get_pixel(0, H / 2),
        canvas.get_pixel(W - 1, H / 2),
        "vertical sweep should not vary along x"
    );
}

#[test]
fn rainbow_diagonal_direction_varies_along_both_axes() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");
    r.apply_test_control("direction", &ControlValue::Enum("Diagonal".into()));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert_ne!(
        canvas.get_pixel(0, 0),
        canvas.get_pixel(W - 1, 0),
        "diagonal sweep should vary along x"
    );
    assert_ne!(
        canvas.get_pixel(0, 0),
        canvas.get_pixel(0, H - 1),
        "diagonal sweep should vary along y"
    );
}

#[test]
fn rainbow_defaults_to_vivid_red_at_origin() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let origin = top_left(&canvas);

    assert!(
        origin.r >= 180,
        "default rainbow should start with a strong red band, got {origin:?}"
    );
    assert!(
        origin.g <= 10 && origin.b <= 10,
        "default rainbow should not wash red into pastel orange, got {origin:?}"
    );
}

#[test]
fn rainbow_saturation_control_desaturates_to_grayscale() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    r.apply_test_control("speed", &ControlValue::Float(0.0));
    r.apply_test_control("saturation", &ControlValue::Float(0.0));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let origin = top_left(&canvas);

    assert_eq!(
        origin.r, origin.g,
        "desaturated rainbow should have equal red and green channels"
    );
    assert_eq!(
        origin.g, origin.b,
        "desaturated rainbow should have equal green and blue channels"
    );
}

// ── Full Lifecycle Tests ────────────────────────────────────────────────────

#[test]
fn solid_color_full_lifecycle() {
    let mut r = SolidColorRenderer::new();
    let meta = make_metadata("solid_color");

    // Init
    r.init(&meta).expect("init");

    // Tick 10 frames
    for i in 0..10 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        let canvas = r.render_frame(&frame(t, i)).expect("render");
        assert_eq!(canvas.width(), W);
        assert_eq!(canvas.height(), H);
    }

    // Change control
    r.apply_test_control("color", &ControlValue::linear_color([0.0, 1.0, 0.0, 1.0]));

    // Tick 10 more frames
    for i in 10..20 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        let canvas = r
            .render_frame(&frame(t, i))
            .expect("render after control change");
        let p = top_left(&canvas);
        assert_eq!(p.g, 255, "should be green after control change");
    }

    // Destroy
    r.destroy();
}

#[test]
fn gradient_full_lifecycle() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    for i in 0..10 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i)).expect("render");
    }

    r.apply_test_control("mode", &ControlValue::Enum("Radial".into()));

    for i in 10..20 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i))
            .expect("render after control change");
    }

    r.destroy();
}

#[test]
fn rainbow_full_lifecycle() {
    let mut r = RainbowRenderer::new();
    r.init(&make_metadata("rainbow")).expect("init");

    for i in 0..10 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i)).expect("render");
    }

    r.apply_test_control("scale", &ControlValue::Float(2.0));

    for i in 10..20 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i))
            .expect("render after control change");
    }

    r.destroy();
}

#[test]
fn breathing_full_lifecycle() {
    let mut r = BreathingRenderer::new();
    r.init(&make_metadata("breathing")).expect("init");

    for i in 0..10 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i)).expect("render");
    }

    r.apply_test_control("speed", &ControlValue::Float(30.0));

    for i in 10..20 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i))
            .expect("render after control change");
    }

    r.destroy();
}

#[test]
fn audio_pulse_full_lifecycle() {
    let mut r = AudioPulseRenderer::new();
    r.init(&make_metadata("audio_pulse")).expect("init");

    // 10 frames with silence
    for i in 0..10 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        r.render_frame(&frame(t, i)).expect("render");
    }

    // Change sensitivity
    r.apply_test_control("sensitivity", &ControlValue::Float(5.0));

    // 10 frames with audio
    for i in 10..20 {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        let mut audio = AudioData::silence();
        audio.rms_level = 0.5;
        if i == 15 {
            audio.beat_detected = true;
        }
        let input = FrameInput {
            time_secs: t,
            delta_secs: 1.0 / 60.0,
            frame_number: i,
            audio: &audio,
            interaction: &DEFAULT_INTERACTION,
            screen: None,
            sensors: &EMPTY_SENSORS,
            sources: hypercolor_core::effect::FrameDataSources::default(),
            canvas_width: W,
            canvas_height: H,
        };
        r.render_frame(&input).expect("render with audio");
    }

    r.destroy();
}

#[test]
fn color_wave_full_lifecycle() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");

    render_color_wave(&mut r, 10);

    r.apply_test_control("direction", &ControlValue::Enum("left".into()));
    r.apply_test_control("wave_width", &ControlValue::Float(24.0));
    r.apply_test_control("spawn_delay", &ControlValue::Float(80.0));

    render_color_wave(&mut r, 10);

    r.destroy();
}

// ── Color Wave Spatial Tests ────────────────────────────────────────────────

#[test]
fn color_wave_has_spatial_variation() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");
    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control("wave_width", &ControlValue::Float(8.0));
    r.apply_test_control("speed", &ControlValue::Float(100.0));
    r.apply_test_control("trail", &ControlValue::Float(0.0));

    let canvas = render_color_wave(&mut r, 1);

    // Collect unique brightness values across the top row
    let mut seen_values = std::collections::HashSet::new();
    for x in 0..W {
        let p = canvas.get_pixel(x, 0);
        seen_values.insert((p.r, p.g, p.b));
    }

    assert!(
        seen_values.len() > 1,
        "color wave should produce varying brightness across the canvas"
    );
}

#[test]
fn color_wave_wave_width_accepts_float_slider_values() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");

    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control("speed", &ControlValue::Float(100.0));
    r.apply_test_control("trail", &ControlValue::Float(0.0));
    r.apply_test_control("wave_width", &ControlValue::Float(24.0));
    let wide = render_color_wave(&mut r, 1);

    r.apply_test_control("wave_width", &ControlValue::Float(8.0));
    let narrow = render_color_wave(&mut r, 1);

    assert!(
        count_non_black_pixels_in_row(&wide, 0) > count_non_black_pixels_in_row(&narrow, 0),
        "float-backed slider updates should change wave width"
    );
}

#[test]
fn color_wave_direction_accepts_vertical_pass() {
    let mut r = ColorWaveRenderer::new();
    r.init(&make_metadata("color_wave")).expect("init");

    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control("wave_width", &ControlValue::Float(8.0));
    r.apply_test_control("speed", &ControlValue::Float(100.0));
    r.apply_test_control("trail", &ControlValue::Float(0.0));
    r.apply_test_control("direction", &ControlValue::Enum("Vertical Pass".into()));

    let canvas = render_color_wave(&mut r, 1);
    let mut seen_values = std::collections::HashSet::new();
    for y in 0..H {
        let p = canvas.get_pixel(0, y);
        seen_values.insert((p.r, p.g, p.b));
    }

    assert!(
        seen_values.len() > 1,
        "vertical pass should vary down the canvas height"
    );
}

#[test]
fn screen_cast_initializes() {
    let mut r = ScreenCastRenderer::new();
    r.init(&make_metadata("screen_cast"))
        .expect("init should succeed");
}

#[test]
fn screen_cast_renders_capture_frame() {
    let mut r = ScreenCastRenderer::new();
    r.init(&make_metadata("screen_cast")).expect("init");
    let screen = make_screen_publication();

    let canvas = r
        .render_frame(&frame_with_screen(0.0, &screen))
        .expect("render");

    assert_eq!(canvas.get_pixel(0, 0), Rgba::new(255, 0, 0, 255));
    assert_eq!(canvas.get_pixel(W - 1, 0), Rgba::new(0, 0, 255, 255));
}

#[test]
fn screen_analysis_consumers_share_letterbox_smoothing_and_tuning_policy() {
    let mut input = ScreenCaptureInput::new(CaptureConfig {
        grid_cols: 1,
        grid_rows: 3,
        smoothing_alpha: 0.0,
        scene_cut_threshold: 10_000.0,
        letterbox_enabled: true,
        tuning: ColorTuning {
            saturation: 0.0,
            ..ColorTuning::default()
        },
        ..CaptureConfig::default()
    });
    input.start().expect("screen input should start");
    let frame = |content: [u8; 3]| {
        (0..6)
            .flat_map(|y| {
                let color = if (2..4).contains(&y) {
                    content
                } else {
                    [0, 0, 0]
                };
                std::iter::repeat_n([color[0], color[1], color[2], 255], 6).flatten()
            })
            .collect::<Vec<_>>()
    };
    input
        .push_frame(&frame([220, 20, 20]), 6, 6)
        .expect("first test frame is admitted");
    input
        .push_frame(&frame([20, 20, 220]), 6, 6)
        .expect("second test frame is admitted");
    let InputData::Screen(screen) = input.sample().expect("policy frame should publish") else {
        panic!("expected analyzed screen data");
    };
    let surface = screen
        .canvas_downscale
        .as_ref()
        .expect("policy frame should include pixels");
    let first = surface.get_pixel(0, 0);

    assert_eq!(screen.letterbox, [1, 1, 0, 0]);
    assert_eq!(screen.zone_colors.len(), 1);
    assert_eq!(
        screen.zone_colors[0].colors,
        vec![[first.r, first.g, first.b]]
    );
    assert_eq!(first.r, first.g, "desaturation should reach effect pixels");
    assert_eq!(first.g, first.b, "desaturation should reach effect pixels");
    assert!(
        surface
            .rgba_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [first.r, first.g, first.b, 255]),
        "letterbox bars should be absent and frozen tuned content should fill the policy surface"
    );

    let mut renderer = ScreenCastRenderer::new();
    renderer
        .init(&make_metadata("screen_cast"))
        .expect("screen cast should initialize");
    let publication = publish_canvas(&Canvas::from_published_surface(surface));
    let rendered = renderer
        .render_frame(&frame_with_screen(0.0, &publication))
        .expect("screen cast should render policy pixels");
    assert_eq!(rendered.get_pixel(W / 2, H / 2), first);
}

#[test]
fn screen_cast_frame_controls_crop_region() {
    let mut r = ScreenCastRenderer::new();
    r.init(&make_metadata("screen_cast")).expect("init");
    r.apply_test_control(
        "viewport",
        &ControlValue::rect(ViewportRect::new(0.5, 0.0, 0.5, 1.0)),
    );
    r.apply_test_control("fit_mode", &ControlValue::Enum("Stretch".into()));
    let screen = make_screen_publication();

    let canvas = r
        .render_frame(&frame_with_screen(0.0, &screen))
        .expect("render");

    // Interior samples: with a 4-pixel source and the crop flush against
    // the red/blue boundary, half-pixel-centered bilinear at output x=0
    // picks up ~0.03 of the source pixel immediately outside the crop
    // (standard image-library behavior). Asserting the interior still
    // proves the crop was applied — if it weren't, the whole output
    // would gradient from red to blue across the width.
    assert_eq!(canvas.get_pixel(W / 2, H / 2), Rgba::new(0, 0, 255, 255));
    assert_eq!(canvas.get_pixel(W - 1, H - 1), Rgba::new(0, 0, 255, 255));
}

// ── Factory & Registry Tests ────────────────────────────────────────────────

#[test]
fn factory_creates_all_builtins() {
    let names = [
        "solid_color",
        "gradient",
        "rainbow",
        "breathing",
        "audio_pulse",
        "color_wave",
        "color_zones",
        "screen_cast",
        "media_player",
        "calibration",
    ];

    for name in &names {
        let renderer = create_builtin_renderer(name);
        assert!(
            renderer.is_some(),
            "factory should create renderer for '{name}'"
        );
    }
}

#[test]
fn factory_returns_none_for_unknown() {
    assert!(
        create_builtin_renderer("nonexistent_effect").is_none(),
        "factory should return None for unknown effect names"
    );
}

#[test]
fn register_builtin_effects_populates_registry() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let expected_builtin_count = if cfg!(feature = "servo") { 11 } else { 10 };
    assert_eq!(
        registry.len(),
        expected_builtin_count,
        "should register all built-in effects"
    );

    // Verify category filtering works
    let ambient = registry.by_category(EffectCategory::Ambient);
    assert_eq!(ambient.len(), 6, "6 ambient effects expected");

    let audio = registry.by_category(EffectCategory::Audio);
    assert_eq!(audio.len(), 1, "1 audio effect expected");

    let utility = registry.by_category(EffectCategory::Utility);
    assert_eq!(utility.len(), 2, "2 utility effects expected");

    let source = registry.by_category(EffectCategory::Source);
    let expected_source_count = if cfg!(feature = "servo") { 2 } else { 1 };
    assert_eq!(
        source.len(),
        expected_source_count,
        "{expected_source_count} source effects expected"
    );
}

#[test]
fn registered_builtin_preset_ids_are_unique_within_each_effect() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    for (_, entry) in registry.iter() {
        let mut ids = std::collections::HashSet::new();
        assert!(
            entry
                .metadata
                .presets
                .iter()
                .all(|preset| ids.insert(preset.id)),
            "{} has duplicate preset ids",
            entry.metadata.name
        );
    }
}

#[test]
fn registered_builtins_use_human_readable_names_and_stable_native_keys() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let mut expected = vec![
        ("Solid Color", "solid_color"),
        ("Gradient", "gradient"),
        ("Rainbow", "rainbow"),
        ("Breathing", "breathing"),
        ("Audio Pulse", "audio_pulse"),
        ("Color Wave", "color_wave"),
        ("Color Zones", "color_zones"),
        ("Screen Cast", "screen_cast"),
        ("Media Player", "media_player"),
        ("Calibration", "calibration"),
    ];
    if cfg!(feature = "servo") {
        expected.push(("Web Viewport", "web_viewport"));
    }

    for (display_name, source_key) in expected {
        let (_, entry) = registry
            .iter()
            .find(|(_, entry)| entry.metadata.name == display_name)
            .unwrap_or_else(|| panic!("missing built-in '{display_name}'"));

        assert_eq!(entry.metadata.source.source_stem(), Some(source_key));
        assert_eq!(
            entry.source_path,
            PathBuf::from(format!("builtin/{source_key}"))
        );
    }
}

#[cfg(feature = "servo")]
#[test]
fn web_viewport_metadata_uses_source_category() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("web_viewport"))
        .expect("Web Viewport should be registered");

    assert_eq!(entry.metadata.category, EffectCategory::Source);
}

#[test]
fn registered_builtins_expose_controls_and_capitalized_author() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    for (_, entry) in registry.iter() {
        assert_eq!(entry.metadata.author, "Hypercolor");
        assert!(
            !entry.metadata.controls.is_empty(),
            "built-in '{}' should expose controls",
            entry.metadata.name
        );
    }
}

#[test]
fn solid_color_metadata_includes_diagnostic_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("solid_color"))
        .expect("Solid Color should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert!(ids.contains(&"pattern"));
    assert!(ids.contains(&"secondary_color"));
    assert!(ids.contains(&"softness"));
}

#[test]
fn gradient_metadata_includes_geometry_and_motion_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("gradient"))
        .expect("Gradient should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert!(ids.contains(&"mode"));
    assert!(ids.contains(&"angle"));
    assert!(ids.contains(&"repeat_mode"));
    assert!(ids.contains(&"use_mid_color"));
}

#[test]
fn rainbow_metadata_includes_color_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("rainbow"))
        .expect("Rainbow should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert!(ids.contains(&"speed"));
    assert!(ids.contains(&"scale"));
    assert!(ids.contains(&"saturation"));
    assert!(ids.contains(&"brightness"));
    assert!(ids.contains(&"direction"));
}

#[test]
fn registered_effects_searchable_by_name() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let results = registry.search("rainbow");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].metadata.name, "Rainbow");
}

#[test]
fn registered_effects_searchable_by_tag() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let results = registry.search("reactive");
    let names: Vec<&str> = results
        .iter()
        .map(|entry| entry.metadata.name.as_str())
        .collect();
    assert_eq!(results.len(), 2, "found: {names:?}");
    assert!(names.contains(&"Audio Pulse"), "audio-reactive tag matches");
    assert!(
        names.contains(&"Screen Cast"),
        "screen-reactive tag matches"
    );
}

#[test]
fn calibration_sweep_direction_moves_the_band_origin() {
    let mut r = CalibrationRenderer::new();
    r.init(&make_metadata("calibration")).expect("init");
    r.apply_test_control("pattern", &ControlValue::Enum("Sweep".to_owned()));
    r.apply_test_control("speed", &ControlValue::Float(0.0));
    r.apply_test_control("size", &ControlValue::Float(18.0));
    r.apply_test_control("softness", &ControlValue::Float(0.0));
    r.apply_test_control(
        "background_color",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );

    r.apply_test_control("direction", &ControlValue::Enum("Left to Right".to_owned()));
    let left_origin = r.render_frame(&frame(0.0, 0)).expect("left sweep");
    let left_edge = left_origin.get_pixel(0, H / 2);
    let right_edge = left_origin.get_pixel(W - 1, H / 2);
    assert_ne!(
        left_edge, right_edge,
        "left-origin sweep should bias left edge"
    );

    r.apply_test_control("direction", &ControlValue::Enum("Right to Left".to_owned()));
    let right_origin = r.render_frame(&frame(0.0, 1)).expect("right sweep");
    let left_edge_reversed = right_origin.get_pixel(0, H / 2);
    let right_edge_reversed = right_origin.get_pixel(W - 1, H / 2);
    assert_ne!(
        left_edge_reversed, right_edge_reversed,
        "right-origin sweep should bias right edge"
    );
    assert_ne!(
        left_edge, left_edge_reversed,
        "reversing direction should move the hot band"
    );
}

#[test]
fn calibration_vertical_sweeps_repeat_across_columns() {
    let mut renderer = CalibrationRenderer::new();
    renderer.init(&make_metadata("calibration")).expect("init");
    renderer.apply_test_control("show_grid", &ControlValue::Bool(false));
    renderer.apply_test_control("direction", &ControlValue::Enum("Top to Bottom".to_owned()));
    renderer.apply_test_control("size", &ControlValue::Float(18.0));
    for pattern in ["Sweep", "Opposing Sweeps"] {
        renderer.apply_test_control("pattern", &ControlValue::Enum(pattern.to_owned()));
        let output = renderer.render_frame(&frame(0.0, 0)).expect("sweep");
        assert_ne!(output.get_pixel(0, 0), output.get_pixel(0, H / 4));
        for y in 0..H {
            assert!((1..W).all(|x| output.get_pixel(x, y) == output.get_pixel(0, y)));
        }
    }
}

#[test]
fn calibration_quadrant_cycle_uses_distinct_orientation_colors() {
    let mut r = CalibrationRenderer::new();
    r.init(&make_metadata("calibration")).expect("init");
    r.apply_test_control("pattern", &ControlValue::Enum("Quadrant Cycle".to_owned()));
    r.apply_test_control("speed", &ControlValue::Float(0.0));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let top_left = canvas.get_pixel(0, 0);
    let top_right = canvas.get_pixel(W - 1, 0);
    let bottom_left = canvas.get_pixel(0, H - 1);

    assert_ne!(top_left, top_right, "top quadrants should differ");
    assert_ne!(top_left, bottom_left, "left quadrants should differ");
}

#[test]
fn calibration_corner_cycle_uses_distinct_corner_colors() {
    let mut r = CalibrationRenderer::new();
    r.init(&make_metadata("calibration")).expect("init");
    r.apply_test_control("pattern", &ControlValue::Enum("Corner Cycle".to_owned()));
    r.apply_test_control("speed", &ControlValue::Float(0.0));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let top_left = canvas.get_pixel(0, 0);
    let top_right = canvas.get_pixel(W - 1, 0);
    let bottom_left = canvas.get_pixel(0, H - 1);

    assert_ne!(top_left, top_right, "top corners should differ");
    assert_ne!(top_left, bottom_left, "left corners should differ");
}

#[test]
fn calibration_grid_overlay_changes_output() {
    let mut r = CalibrationRenderer::new();
    r.init(&make_metadata("calibration")).expect("init");
    r.apply_test_control("pattern", &ControlValue::Enum("Sweep".to_owned()));
    r.apply_test_control("speed", &ControlValue::Float(0.0));
    r.apply_test_control("direction", &ControlValue::Enum("Left to Right".to_owned()));

    r.apply_test_control("show_grid", &ControlValue::Bool(false));
    let without_grid = r.render_frame(&frame(0.0, 0)).expect("without grid");

    r.apply_test_control("show_grid", &ControlValue::Bool(true));
    r.apply_test_control("grid_scale", &ControlValue::Float(4.0));
    let with_grid = r.render_frame(&frame(0.0, 1)).expect("with grid");

    assert_ne!(
        without_grid.as_rgba_bytes(),
        with_grid.as_rgba_bytes(),
        "grid overlay should alter the rendered frame"
    );
}

#[test]
#[ignore = "profiling helper for calibration producer cost"]
fn calibration_perf_profile() {
    let width = 640;
    let height = 480;
    let frames = 120_u64;

    let mut calibration = CalibrationRenderer::new();
    calibration
        .init(&make_metadata("calibration"))
        .expect("init");
    calibration.apply_test_control("pattern", &ControlValue::Enum("Sweep".to_owned()));
    calibration.apply_test_control("direction", &ControlValue::Enum("Left to Right".to_owned()));
    calibration.apply_test_control("show_grid", &ControlValue::Bool(false));
    calibration.apply_test_control("softness", &ControlValue::Float(0.0));

    let mut calibration_canvas = Canvas::new(width, height);
    let calibration_start = Instant::now();
    for i in 0..frames {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        calibration
            .render_into(
                &frame_with_size(t, i, width, height),
                &mut calibration_canvas,
            )
            .expect("calibration render");
    }
    let calibration_avg_ms = calibration_start.elapsed().as_secs_f64() * 1000.0 / frames as f64;

    let mut rainbow = RainbowRenderer::new();
    rainbow.init(&make_metadata("rainbow")).expect("init");
    let mut rainbow_canvas = Canvas::new(width, height);
    let rainbow_start = Instant::now();
    for i in 0..frames {
        #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
        let t = i as f64 / 60.0;
        rainbow
            .render_into(&frame_with_size(t, i, width, height), &mut rainbow_canvas)
            .expect("rainbow render");
    }
    let rainbow_avg_ms = rainbow_start.elapsed().as_secs_f64() * 1000.0 / frames as f64;

    eprintln!(
        "calibration avg: {:.2} ms/frame | rainbow avg: {:.2} ms/frame",
        calibration_avg_ms, rainbow_avg_ms
    );
}

// ── Color Zones Tests ───────────────────────────────────────────────────────

#[test]
fn color_zones_initializes() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones"))
        .expect("init should succeed");
}

#[test]
fn color_zones_produces_non_black() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert!(has_non_black_pixels(&canvas));
}

#[test]
fn color_zones_has_spatial_variation() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    // Default: 3 columns
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    let right = canvas.get_pixel(W - 1, 0);
    assert_ne!(
        left, right,
        "left and right columns should be different colors"
    );
}

#[test]
fn color_zones_blended_path_reflects_zone_color_updates() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    // Blend > 0 exercises the Oklab path, which reads the cached zone
    // conversions — a stale cache would keep rendering the old color.
    r.apply_test_control("zone_count", &ControlValue::Enum("2".to_owned()));
    r.apply_test_control("blend", &ControlValue::Float(0.5));
    r.apply_test_control("zone_1", &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]));
    r.apply_test_control("zone_2", &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]));

    let before = r.render_frame(&frame(0.0, 0)).expect("render");
    let left_before = top_left(&before);
    assert!(left_before.r > left_before.g, "zone 1 should start red");

    r.apply_test_control("zone_1", &ControlValue::linear_color([0.0, 1.0, 0.0, 1.0]));
    let after = r
        .render_frame(&frame(0.0, 1))
        .expect("render after recolor");
    let left_after = top_left(&after);
    assert!(
        left_after.g > left_after.r,
        "updating zone_1 must refresh the blended output, got {left_after:?}"
    );
}

#[test]
fn color_zones_responds_to_zone_count() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");

    r.apply_test_control("zone_1", &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]));
    r.apply_test_control("zone_2", &ControlValue::linear_color([0.0, 1.0, 0.0, 1.0]));
    r.apply_test_control("zone_3", &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]));

    // With 2 zones, the midpoint must collapse into one of the two active zones.
    r.apply_test_control("zone_count", &ControlValue::Enum("2".to_owned()));
    r.apply_test_control("blend", &ControlValue::Float(0.0));
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    let middle = canvas.get_pixel(W / 2, 0);
    let right = canvas.get_pixel(W - 1, 0);
    assert_ne!(left, right, "two zones should produce two colors");
    assert_eq!(
        middle, right,
        "zone_count=2 should remove the third column instead of leaving the default 3-zone layout"
    );
}

#[test]
fn color_zones_layout_rows_varies_vertically() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    r.apply_test_control("layout", &ControlValue::Enum("Rows".to_owned()));
    r.apply_test_control("blend", &ControlValue::Float(0.0));

    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let top = canvas.get_pixel(0, 0);
    let bottom = canvas.get_pixel(0, H - 1);
    assert_ne!(top, bottom, "row layout should vary vertically");
}

#[test]
fn color_zones_blend_produces_intermediate_colors() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    r.apply_test_control("zone_count", &ControlValue::Enum("2".to_owned()));
    r.apply_test_control("zone_1", &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]));
    r.apply_test_control("zone_2", &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]));

    // Hard boundary: mid pixel should be one of the two zone colors.
    r.apply_test_control("blend", &ControlValue::Float(0.0));
    let canvas_hard = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_hard = canvas_hard.get_pixel(W / 2, 0);

    // Soft boundary: mid pixel should be an interpolated color.
    r.apply_test_control("blend", &ControlValue::Float(1.0));
    let canvas_soft = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_soft = canvas_soft.get_pixel(W / 2, 0);

    assert_ne!(
        mid_hard, mid_soft,
        "blending should produce intermediate colors at boundary"
    );
}

#[test]
fn color_zones_zone_color_control_updates() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    r.apply_test_control("zone_count", &ControlValue::Enum("2".to_owned()));
    r.apply_test_control("blend", &ControlValue::Float(0.0));

    // Set zone 1 to pure white.
    r.apply_test_control("zone_1", &ControlValue::linear_color([1.0, 1.0, 1.0, 1.0]));
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    let left = canvas.get_pixel(0, 0);
    assert_eq!(
        left,
        Rgba::new(255, 255, 255, 255),
        "zone 1 should be white"
    );
}

#[test]
fn color_zones_brightness_dims_output() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    r.apply_test_control("zone_1", &ControlValue::linear_color([1.0, 1.0, 1.0, 1.0]));

    let canvas_full = r.render_frame(&frame(0.0, 0)).expect("render");
    let pixel_full = canvas_full.get_pixel(0, 0);

    r.apply_test_control("brightness", &ControlValue::Float(0.5));
    let canvas_dim = r.render_frame(&frame(0.0, 0)).expect("render");
    let pixel_dim = canvas_dim.get_pixel(0, 0);

    assert!(
        pixel_dim.r < pixel_full.r,
        "brightness 0.5 should dim output: full={}, dim={}",
        pixel_full.r,
        pixel_dim.r
    );
}

#[test]
fn color_zones_full_lifecycle() {
    let mut r = ColorZonesRenderer::new();
    r.init(&make_metadata("color_zones")).expect("init");
    r.apply_test_control("zone_count", &ControlValue::Enum("4".to_owned()));
    r.apply_test_control("layout", &ControlValue::Enum("Grid".to_owned()));
    r.apply_test_control("blend", &ControlValue::Float(0.2));
    let canvas = r.render_frame(&frame(0.0, 0)).expect("render");
    assert!(has_non_black_pixels(&canvas));
    r.destroy();
}

// ── Gradient New Feature Tests ──────────────────────────────────────────────

#[test]
fn gradient_vivid_interpolation_preserves_chroma() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");

    // Red to blue — Oklch should keep chroma high through the midpoint.
    r.apply_test_control(
        "color_start",
        &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "color_end",
        &ControlValue::linear_color([0.0, 0.0, 1.0, 1.0]),
    );
    r.apply_test_control("interpolation", &ControlValue::Enum("Vivid".to_owned()));

    let canvas_vivid = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_vivid = canvas_vivid.get_pixel(W / 2, 0);

    // Same gradient but with Smooth (Oklab) — midpoint should be more desaturated.
    r.apply_test_control("interpolation", &ControlValue::Enum("Smooth".to_owned()));
    let canvas_smooth = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_smooth = canvas_smooth.get_pixel(W / 2, 0);

    // Vivid midpoint should be more chromatic (less gray) than Smooth.
    let vivid_max = mid_vivid.r.max(mid_vivid.g).max(mid_vivid.b);
    let smooth_max = mid_smooth.r.max(mid_smooth.g).max(mid_smooth.b);

    assert_ne!(
        mid_vivid, mid_smooth,
        "Vivid and Smooth interpolation should produce different midpoints"
    );
    assert!(
        vivid_max >= smooth_max,
        "Vivid midpoint should have stronger color channel: vivid={vivid_max}, smooth={smooth_max}"
    );
}

#[test]
fn gradient_saturation_boost_increases_chroma() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");
    r.apply_test_control(
        "color_start",
        &ControlValue::linear_color([0.5, 0.2, 0.8, 1.0]),
    );
    r.apply_test_control(
        "color_end",
        &ControlValue::linear_color([0.2, 0.7, 0.5, 1.0]),
    );

    // Normal saturation.
    r.apply_test_control("saturation", &ControlValue::Float(1.0));
    let canvas_normal = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_normal = canvas_normal.get_pixel(W / 2, 0);

    // Boosted saturation.
    r.apply_test_control("saturation", &ControlValue::Float(1.5));
    let canvas_boosted = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_boosted = canvas_boosted.get_pixel(W / 2, 0);

    assert_ne!(
        mid_normal, mid_boosted,
        "saturation boost should change the output"
    );
}

#[test]
fn gradient_easing_redistributes_colors() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");
    r.apply_test_control(
        "color_start",
        &ControlValue::linear_color([0.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "color_end",
        &ControlValue::linear_color([1.0, 1.0, 1.0, 1.0]),
    );

    // Linear easing: mid should be ~50% gray.
    r.apply_test_control("easing", &ControlValue::Enum("Linear".to_owned()));
    let canvas_linear = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_linear = canvas_linear.get_pixel(W / 2, 0);

    // Ease In: mid should be darker (t^2 < t for t<1).
    r.apply_test_control("easing", &ControlValue::Enum("Ease In".to_owned()));
    let canvas_ease_in = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_ease_in = canvas_ease_in.get_pixel(W / 2, 0);

    assert!(
        mid_ease_in.r < mid_linear.r,
        "Ease In should darken the midpoint: ease_in={}, linear={}",
        mid_ease_in.r,
        mid_linear.r
    );
}

#[test]
fn gradient_direct_interpolation_differs_from_vivid() {
    let mut r = GradientRenderer::new();
    r.init(&make_metadata("gradient")).expect("init");
    r.apply_test_control(
        "color_start",
        &ControlValue::linear_color([1.0, 0.0, 0.0, 1.0]),
    );
    r.apply_test_control(
        "color_end",
        &ControlValue::linear_color([0.0, 1.0, 0.0, 1.0]),
    );

    r.apply_test_control("interpolation", &ControlValue::Enum("Vivid".to_owned()));
    let canvas_vivid = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_vivid = canvas_vivid.get_pixel(W / 2, 0);

    r.apply_test_control("interpolation", &ControlValue::Enum("Direct".to_owned()));
    let canvas_direct = r.render_frame(&frame(0.0, 0)).expect("render");
    let mid_direct = canvas_direct.get_pixel(W / 2, 0);

    assert_ne!(
        mid_vivid, mid_direct,
        "Vivid (Oklch) and Direct (linear sRGB) should produce different midpoints"
    );
}

#[test]
fn gradient_metadata_includes_new_color_science_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("gradient"))
        .expect("Gradient should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert!(
        ids.contains(&"interpolation"),
        "should have interpolation control"
    );
    assert!(
        ids.contains(&"saturation"),
        "should have saturation control"
    );
    assert!(ids.contains(&"easing"), "should have easing control");
}

#[test]
fn color_zones_metadata_includes_zone_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("color_zones"))
        .expect("Color Zones should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert!(
        ids.contains(&"zone_count"),
        "should have zone_count control"
    );
    assert!(ids.contains(&"layout"), "should have layout control");
    assert!(ids.contains(&"blend"), "should have blend control");
    assert!(ids.contains(&"zone_1"), "should have zone_1 control");
    assert!(ids.contains(&"zone_9"), "should have zone_9 control");
}

#[test]
fn screen_cast_metadata_exposes_frame_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("screen_cast"))
        .expect("Screen Cast should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert!(
        entry.metadata.screen_reactive,
        "screen cast should request screen input"
    );
    assert!(ids.contains(&"viewport"), "should expose viewport");
    assert!(ids.contains(&"fit_mode"), "should expose fit_mode");
}

#[test]
fn calibration_metadata_exposes_layout_setup_controls() {
    let mut registry = EffectRegistry::default();
    register_builtin_effects(&mut registry);

    let (_, entry) = registry
        .iter()
        .find(|(_, entry)| entry.metadata.source.source_stem() == Some("calibration"))
        .expect("Calibration should be registered");
    let ids: Vec<&str> = entry
        .metadata
        .controls
        .iter()
        .map(hypercolor_types::effect::ControlDefinition::control_id)
        .collect();

    assert_eq!(entry.metadata.category, EffectCategory::Utility);
    assert!(ids.contains(&"pattern"), "should expose pattern control");
    assert!(
        ids.contains(&"direction"),
        "should expose direction control"
    );
    assert!(ids.contains(&"size"), "should expose size control");
    assert!(ids.contains(&"show_grid"), "should expose grid toggle");
}
