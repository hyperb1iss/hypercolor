#![cfg(feature = "servo")]

#[path = "support/control_renderer.rs"]
mod control_renderer;

use std::path::PathBuf;
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use hypercolor_core::effect::builtin::WebViewportRenderer;
use hypercolor_core::effect::{EffectRenderer, FrameInput};
use hypercolor_core::input::InteractionData;
use hypercolor_types::audio::AudioData;
use hypercolor_types::canvas::{Canvas, Rgba};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{EffectCategory, EffectId, EffectMetadata, EffectSource};
use hypercolor_types::sensor::SystemSnapshot;
use hypercolor_types::viewport::ViewportRect;
use reqwest::Url;
use tempfile::tempdir;
use uuid::Uuid;

use control_renderer::TestControlRenderer;

const FRAME_DT_SECONDS: f32 = 1.0 / 30.0;
const OUTPUT_WIDTH: u32 = 32;
const OUTPUT_HEIGHT: u32 = 18;
const PREVIEW_WIDTH: u32 = 640;
const PREVIEW_HEIGHT: u32 = 360;
static SILENCE: LazyLock<AudioData> = LazyLock::new(AudioData::silence);
static INTERACTION: LazyLock<InteractionData> = LazyLock::new(InteractionData::default);
static SENSORS: LazyLock<SystemSnapshot> = LazyLock::new(SystemSnapshot::empty);

fn metadata() -> EffectMetadata {
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: "Web Viewport".into(),
        author: "hypercolor-tests".into(),
        version: "0.1.0".into(),
        description: "web viewport integration test".into(),
        category: EffectCategory::Source,
        tags: vec!["servo".into(), "web".into(), "viewport".into()],
        controls: Vec::new(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network: hypercolor_types::effect_network::EffectNetwork::default(),
        source: EffectSource::Native {
            path: PathBuf::from("builtin/web_viewport"),
        },
        license: None,
    }
}

fn frame(frame_number: u64) -> FrameInput<'static> {
    FrameInput {
        time_secs: frame_number as f64 * f64::from(FRAME_DT_SECONDS),
        delta_secs: FRAME_DT_SECONDS,
        frame_number,
        audio: &SILENCE,
        interaction: &INTERACTION,
        screen: None,
        sensors: &SENSORS,
        sources: hypercolor_core::effect::FrameDataSources::default(),
        canvas_width: OUTPUT_WIDTH,
        canvas_height: OUTPUT_HEIGHT,
    }
}

struct FixturePage {
    _temp: tempfile::TempDir,
    url: String,
}

fn write_two_panel_fixture() -> FixturePage {
    let temp = tempdir().expect("tempdir should create");
    let path = temp.path().join("two-panel.html");
    std::fs::write(
        &path,
        r#"<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body {
      margin: 0;
      width: 100%;
      height: 100%;
      overflow: hidden;
      background: #000;
    }
    .half {
      position: absolute;
      top: 0;
      bottom: 0;
      width: 50%;
    }
    .left { left: 0; background: rgb(255, 0, 0); }
    .right { right: 0; background: rgb(0, 0, 255); }
  </style>
</head>
<body>
  <div class="half left"></div>
  <div class="half right"></div>
</body>
</html>"#,
    )
    .expect("fixture write should succeed");

    let url = Url::from_file_path(&path).expect("fixture path should convert to file URL");
    FixturePage {
        _temp: temp,
        url: url.to_string(),
    }
}

fn render_until(
    renderer: &mut WebViewportRenderer,
    predicate: impl Fn(&Canvas, Option<&Canvas>) -> bool,
) -> (Canvas, Option<Canvas>) {
    let mut last_preview = None::<Canvas>;
    let mut canvas = Canvas::new(OUTPUT_WIDTH, OUTPUT_HEIGHT);

    for frame_number in 0..60 {
        renderer
            .render_into(&frame(frame_number), &mut canvas)
            .expect("frame should render");
        let preview = renderer.preview_canvas();
        if predicate(&canvas, preview.as_ref()) {
            return (canvas, preview);
        }
        last_preview = preview;
        thread::sleep(Duration::from_millis(16));
    }

    panic!(
        "web viewport never reached the expected render state; last preview dimensions = {:?}",
        last_preview
            .as_ref()
            .map(|canvas| (canvas.width(), canvas.height()))
    );
}

fn pixel_is_red_dominant(pixel: Rgba) -> bool {
    pixel.r >= 180 && pixel.g <= 80 && pixel.b <= 80
}

fn pixel_is_blue_dominant(pixel: Rgba) -> bool {
    pixel.b >= 180 && pixel.r <= 80 && pixel.g <= 80
}

fn canvas_is_black(canvas: &Canvas) -> bool {
    canvas
        .pixels()
        .all(|[r, g, b, _]| r == 0 && g == 0 && b == 0)
}

/// An address the viewport refuses draws nothing, so the layers below it
/// show through for as long as it stays set.
#[test]
fn a_refused_address_draws_nothing_over_the_layers_below() {
    let mut renderer = WebViewportRenderer::new();
    renderer.apply_test_control("url", &ControlValue::Text("192.168.1.8:8080".into()));

    let mut canvas = Canvas::new(OUTPUT_WIDTH, OUTPUT_HEIGHT);
    for number in 0..200 {
        renderer
            .render_into(&frame(number), &mut canvas)
            .expect("a refused address is not a render error");
        if renderer.has_failed() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(renderer.has_failed(), "the address should be refused");
    for number in 200..203 {
        canvas.fill(Rgba::new(255, 0, 0, 255));
        renderer
            .render_into(&frame(number), &mut canvas)
            .expect("a failed viewport still renders");
        assert_eq!(canvas.get_pixel(0, 0), Rgba::TRANSPARENT);
    }
}

#[test]
#[ignore = "requires full Servo runtime and local file rendering"]
fn web_viewport_renders_local_fixture_and_exposes_preview_canvas() {
    let fixture = write_two_panel_fixture();
    let mut renderer = WebViewportRenderer::new();
    renderer.apply_test_control("url", &ControlValue::Text(fixture.url));
    renderer.apply_test_control("fit_mode", &ControlValue::Enum("Stretch".into()));
    renderer.apply_test_control(
        "render_width",
        &ControlValue::Float(f64::from(PREVIEW_WIDTH)),
    );
    renderer.apply_test_control(
        "render_height",
        &ControlValue::Float(f64::from(PREVIEW_HEIGHT)),
    );
    renderer
        .init(&metadata())
        .expect("web viewport init should succeed");

    let (canvas, preview) = render_until(&mut renderer, |canvas, preview| {
        preview.is_some()
            && pixel_is_red_dominant(canvas.get_pixel(0, OUTPUT_HEIGHT / 2))
            && pixel_is_blue_dominant(canvas.get_pixel(OUTPUT_WIDTH - 1, OUTPUT_HEIGHT / 2))
    });

    let preview = preview.expect("preview canvas should be published");
    assert_eq!(preview.width(), PREVIEW_WIDTH);
    assert_eq!(preview.height(), PREVIEW_HEIGHT);
    assert!(pixel_is_red_dominant(
        canvas.get_pixel(0, OUTPUT_HEIGHT / 2)
    ));
    assert!(pixel_is_blue_dominant(
        canvas.get_pixel(OUTPUT_WIDTH - 1, OUTPUT_HEIGHT / 2)
    ));

    renderer.destroy();
}

#[test]
#[ignore = "requires full Servo runtime and local file rendering"]
fn web_viewport_viewport_control_crops_the_requested_region() {
    let fixture = write_two_panel_fixture();
    let mut renderer = WebViewportRenderer::new();
    renderer.apply_test_control("url", &ControlValue::Text(fixture.url));
    renderer.apply_test_control("fit_mode", &ControlValue::Enum("Stretch".into()));
    renderer.apply_test_control(
        "render_width",
        &ControlValue::Float(f64::from(PREVIEW_WIDTH)),
    );
    renderer.apply_test_control(
        "render_height",
        &ControlValue::Float(f64::from(PREVIEW_HEIGHT)),
    );
    renderer.apply_test_control(
        "viewport",
        &ControlValue::rect(ViewportRect::new(0.55, 0.0, 0.45, 1.0)),
    );
    renderer
        .init(&metadata())
        .expect("web viewport init should succeed");

    let (canvas, _) = render_until(&mut renderer, |canvas, _| {
        pixel_is_blue_dominant(canvas.get_pixel(0, OUTPUT_HEIGHT / 2))
            && pixel_is_blue_dominant(canvas.get_pixel(OUTPUT_WIDTH - 1, OUTPUT_HEIGHT / 2))
    });

    assert!(pixel_is_blue_dominant(
        canvas.get_pixel(0, OUTPUT_HEIGHT / 2)
    ));
    assert!(pixel_is_blue_dominant(
        canvas.get_pixel(OUTPUT_WIDTH - 1, OUTPUT_HEIGHT / 2)
    ));

    renderer.destroy();
}

#[test]
#[ignore = "requires full Servo runtime"]
fn web_viewport_shows_black_and_stops_loading_at_a_refused_address() {
    for address in ["192.168.1.8:8080", "homeassistant.local:8123", "not a url"] {
        let mut renderer = WebViewportRenderer::new();
        // A host that never resolves, so the test leaves the machine alone.
        renderer.apply_test_control("url", &ControlValue::Text("https://page.invalid".into()));
        renderer.init(&metadata()).expect("web viewport init");
        // The address of a layer reaches its renderer after init.
        renderer.apply_test_control("url", &ControlValue::Text(address.into()));
        assert!(renderer.is_warming(), "{address} has not been tried yet");

        let mut canvas = Canvas::new(OUTPUT_WIDTH, OUTPUT_HEIGHT);
        for frame_number in 0..60 {
            renderer
                .render_into(&frame(frame_number), &mut canvas)
                .expect("frame should render");
            thread::sleep(Duration::from_millis(16));
        }
        assert!(!renderer.is_warming(), "{address} never loads");
        assert!(canvas_is_black(&canvas), "{address} shows nothing");
        renderer.destroy();
    }
}
