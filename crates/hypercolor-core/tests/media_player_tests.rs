//! Security and resolution tests for the builtin `media_player` effect.

#[path = "support/control_renderer.rs"]
mod control_renderer;

use std::io::Cursor;
use std::sync::Arc;

use hypercolor_core::asset::{AssetLibrary, AssetUploadOptions};
use hypercolor_core::effect::builtin::create_builtin_renderer;
use hypercolor_core::effect::{EffectRenderer, FrameInput};
use hypercolor_core::input::InteractionData;
use hypercolor_types::audio::AudioData;
use hypercolor_types::canvas::{BYTES_PER_PIXEL, Canvas};
use hypercolor_types::control::ControlValue;
use hypercolor_types::sensor::SystemSnapshot;
use image::{ImageBuffer, ImageFormat, Rgba};
use tempfile::TempDir;
use tokio::sync::RwLock;

use control_renderer::TestControlRenderer;

const W: u32 = 16;
const H: u32 = 16;

fn png_bytes(color: [u8; 4]) -> Vec<u8> {
    let image = ImageBuffer::from_pixel(2, 2, Rgba(color));
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("encode test png");
    bytes.into_inner()
}

fn render_media_player(asset_value: &str, library: Arc<RwLock<AssetLibrary>>) -> Canvas {
    render_media_player_with_controls(asset_value, library, &[])
}

fn render_media_player_with_controls(
    asset_value: &str,
    library: Arc<RwLock<AssetLibrary>>,
    controls: &[(&str, ControlValue)],
) -> Canvas {
    let mut renderer = create_builtin_renderer("media_player").expect("media_player renderer");
    renderer.bind_asset_library(library);
    renderer
        .as_mut()
        .apply_test_control("asset", &ControlValue::Text(asset_value.to_owned()));
    for (name, value) in controls {
        renderer.as_mut().apply_test_control(name, value);
    }
    render_settled(renderer.as_mut())
}

/// Render until the player has its asset or knows it has none. An asset
/// decodes off the thread that draws it, so the first frames may be black.
fn render_settled(renderer: &mut dyn EffectRenderer) -> Canvas {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let canvas = render_frame(renderer);
        if !renderer.is_warming() || std::time::Instant::now() >= deadline {
            return canvas;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn render_frame(renderer: &mut dyn EffectRenderer) -> Canvas {
    let audio = AudioData::silence();
    let interaction = InteractionData::default();
    let sensors = SystemSnapshot::empty();
    let input = FrameInput {
        time_secs: 0.0,
        delta_secs: 1.0 / 60.0,
        frame_number: 0,
        audio: &audio,
        interaction: &interaction,
        screen: None,
        sensors: &sensors,
        sources: hypercolor_core::effect::FrameDataSources::default(),
        canvas_width: W,
        canvas_height: H,
    };
    let mut canvas = Canvas::new(W, H);
    renderer
        .render_into(&input, &mut canvas)
        .expect("media_player render");
    canvas
}

/// True when any pixel has a non-black color channel. A cleared canvas is
/// opaque black, so this distinguishes rendered media from "no producer".
fn canvas_has_content(canvas: &Canvas) -> bool {
    canvas
        .as_rgba_bytes()
        .as_chunks::<BYTES_PER_PIXEL>()
        .0
        .iter()
        .any(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0)
}

#[test]
fn media_player_renders_a_library_asset_resolved_by_id() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let upsert = library
        .add_bytes(
            &png_bytes([255, 0, 200, 255]),
            AssetUploadOptions::new("clip.png"),
        )
        .expect("add asset");
    let asset_id = upsert.record.id;
    let library = Arc::new(RwLock::new(library));

    let canvas = render_media_player(&asset_id.to_string(), library);
    assert!(
        canvas_has_content(&canvas),
        "an asset resolved by id through the library should render visible media"
    );
}

/// A player that has yet to hear from a busy library draws black in place of
/// its asset and says so. It warms until the library has answered and the
/// asset it named is decoded; then what it draws is all it has.
#[test]
fn media_player_warms_until_the_library_answers() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let stored = library
        .add_bytes(
            &png_bytes([255, 0, 200, 255]),
            AssetUploadOptions::new("clip.png"),
        )
        .expect("add asset")
        .record
        .id;
    let library = Arc::new(RwLock::new(library));
    for (asset, found) in [
        (stored, true),
        (hypercolor_types::asset::AssetId::new(), false),
    ] {
        let mut renderer = create_builtin_renderer("media_player").expect("media_player renderer");
        renderer.bind_asset_library(Arc::clone(&library));
        renderer
            .as_mut()
            .apply_test_control("asset", &ControlValue::Text(asset.to_string()));
        let busy = library.try_write().expect("nothing else holds the library");
        assert!(!canvas_has_content(&render_frame(renderer.as_mut())));
        assert!(renderer.is_warming(), "found {found}: the library is busy");
        drop(busy);
        assert_eq!(
            canvas_has_content(&render_settled(renderer.as_mut())),
            found
        );
        assert!(
            !renderer.is_warming(),
            "found {found}: the library answered"
        );
    }
}

#[test]
fn media_player_rejects_filesystem_paths() {
    let tempdir = TempDir::new().expect("tempdir");
    let library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let library = Arc::new(RwLock::new(library));

    // A real, valid PNG that exists on disk but was never added to the library
    // must not be loadable by passing its path as the asset control value.
    let stray_png = tempdir.path().join("stray.png");
    std::fs::write(&stray_png, png_bytes([0, 255, 0, 255])).expect("write stray png");

    let canvas = render_media_player(&stray_png.display().to_string(), library);
    assert!(
        !canvas_has_content(&canvas),
        "a filesystem path must not resolve to media even when the file is a valid image"
    );
}

#[test]
fn media_player_rejects_unknown_asset_ids() {
    let tempdir = TempDir::new().expect("tempdir");
    let library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let library = Arc::new(RwLock::new(library));

    let canvas = render_media_player("00000000-0000-0000-0000-000000000000", library);
    assert!(
        !canvas_has_content(&canvas),
        "an asset id absent from the library must not resolve to media"
    );
}

#[test]
fn media_player_hue_shift_rotates_rendered_colors() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let upsert = library
        .add_bytes(
            &png_bytes([255, 0, 0, 255]),
            AssetUploadOptions::new("red.png"),
        )
        .expect("add asset");
    let asset_id = upsert.record.id.to_string();
    let library = Arc::new(RwLock::new(library));

    let baseline = render_media_player(&asset_id, Arc::clone(&library));
    let rotated = render_media_player_with_controls(
        &asset_id,
        library,
        &[(
            "hue_shift",
            ControlValue::Float(f64::from(std::f32::consts::PI)),
        )],
    );

    let base_pixel = baseline.get_pixel(W / 2, H / 2);
    let rotated_pixel = rotated.get_pixel(W / 2, H / 2);
    assert_ne!(
        base_pixel, rotated_pixel,
        "a pi hue shift should visibly rotate the media colors"
    );
    assert!(
        rotated_pixel.r < base_pixel.r,
        "red media rotated half the color wheel should no longer be red-dominant, got {rotated_pixel:?}"
    );
    assert!(
        canvas_has_content(&rotated),
        "hue-shifted media should still render visible content"
    );
}
