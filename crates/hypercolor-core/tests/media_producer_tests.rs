use std::path::Path;
#[cfg(feature = "media-video")]
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use gif::{Encoder, Frame, Repeat};
use hypercolor_core::asset::StreamUrlPolicy;
use hypercolor_core::effect::EffectRegistry;
use hypercolor_core::effect::builtin::register_builtin_effects;
use hypercolor_core::effect::media::{MediaProducer, animation_info};
#[cfg(feature = "media-video")]
use hypercolor_driver_support::testing::ClosedPort;
use hypercolor_types::canvas::Rgba;
use hypercolor_types::effect::ControlType;
use hypercolor_types::layer::{LoopMode, MediaPlayback};
use image::codecs::webp::WebPEncoder;
use image::{ImageEncoder, ImageFormat, RgbaImage};

fn animated_gif_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder =
            Encoder::new(&mut bytes, 1, 1, &[]).expect("test GIF encoder should initialize");
        encoder
            .set_repeat(Repeat::Infinite)
            .expect("test GIF repeat should set");
        write_gif_frame(&mut encoder, [255, 0, 0, 255]);
        write_gif_frame(&mut encoder, [0, 255, 0, 255]);
        write_gif_frame(&mut encoder, [0, 0, 255, 255]);
    }
    bytes
}

/// A GIF of `colors.len()` frames on a `side` by `side` canvas. Each frame
/// paints one pixel, so the file is small however much it decodes to.
fn gif_bytes(side: u16, colors: &[[u8; 4]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder =
            Encoder::new(&mut bytes, side, side, &[]).expect("test GIF encoder should initialize");
        encoder
            .set_repeat(Repeat::Infinite)
            .expect("test GIF repeat should set");
        for color in colors {
            write_gif_frame(&mut encoder, *color);
        }
    }
    bytes
}

/// `count` colors, each one telling its place in the run.
fn numbered_colors(count: usize) -> Vec<[u8; 4]> {
    (0..count)
        .map(|index| {
            let step = u8::try_from(index % 250).expect("a remainder of 250 fits a byte");
            [step + 1, 255 - step, 0, 255]
        })
        .collect()
}

/// The pixel a streamed run shows once its playhead is at `elapsed_ms`. The
/// playhead waits for the decoder, so this waits for the frame to be due.
fn streamed_pixel(
    producer: &MediaProducer,
    playback: &MediaPlayback,
    elapsed_ms: u64,
    expected: [u8; 4],
) -> Rgba {
    streamed_pixel_for(0, producer, playback, elapsed_ms, expected)
}

/// [`streamed_pixel`] as one of several layers that draw the producer.
fn streamed_pixel_for(
    consumer: u64,
    producer: &MediaProducer,
    playback: &MediaPlayback,
    elapsed_ms: u64,
    expected: [u8; 4],
) -> Rgba {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let pixel = producer
            .frame_for(consumer, playback, elapsed_ms)
            .map(|canvas| canvas.get_pixel(0, 0));
        if pixel == Some(rgba(expected)) || Instant::now() >= deadline {
            return pixel.unwrap_or(Rgba::TRANSPARENT);
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// Every pixel a streamed run shows at `elapsed_ms` until it shows one,
/// which is the last. A run that is still starting shows nothing.
fn first_streamed_pixel(
    producer: &MediaProducer,
    playback: &MediaPlayback,
    elapsed_ms: u64,
) -> Option<Rgba> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let pixel = producer
            .frame(playback, elapsed_ms)
            .map(|canvas| canvas.get_pixel(0, 0));
        if pixel.is_some() || Instant::now() >= deadline {
            return pixel;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// When the frame at `step` of a run of 100 ms frames is due.
fn step_ms(step: usize) -> u64 {
    u64::try_from(step).expect("a step fits u64") * 100
}

fn rgba(color: [u8; 4]) -> Rgba {
    Rgba::new(color[0], color[1], color[2], color[3])
}

fn write_gif_frame(encoder: &mut Encoder<&mut Vec<u8>>, rgba: [u8; 4]) {
    let mut pixels = rgba.to_vec();
    let mut frame = Frame::from_rgba_speed(1, 1, &mut pixels, 10);
    frame.delay = 10;
    encoder
        .write_frame(&frame)
        .expect("test GIF frame should encode");
}

fn animated_webp_bytes() -> Vec<u8> {
    let frames = [
        encoded_still_webp([255, 0, 0, 255]),
        encoded_still_webp([0, 255, 0, 255]),
        encoded_still_webp([0, 0, 255, 255]),
    ];
    let mut body = Vec::new();
    push_chunk(
        &mut body,
        b"VP8X",
        &[
            0x12, 0, 0, 0, // animation + alpha
            0, 0, 0, // canvas width minus one
            0, 0, 0, // canvas height minus one
        ],
    );
    push_chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);
    for frame in frames {
        let mut payload = Vec::new();
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 100);
        payload.push(0);
        payload.extend_from_slice(webp_payload_chunks(&frame));
        push_chunk(&mut body, b"ANMF", &payload);
    }

    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    let riff_size = u32::try_from(4 + body.len()).expect("test WebP should fit in u32");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WEBP");
    bytes.extend_from_slice(&body);
    bytes
}

#[cfg(feature = "media-lottie")]
fn empty_lottie_bytes() -> &'static [u8] {
    br#"{
        "v": "5.7.6",
        "fr": 30,
        "ip": 0,
        "op": 2,
        "w": 1,
        "h": 1,
        "nm": "hypercolor-test",
        "ddd": 0,
        "assets": [],
        "layers": []
    }"#
}

#[cfg(feature = "media-lottie")]
fn oversized_lottie_bytes() -> &'static [u8] {
    br#"{
        "v": "5.7.6",
        "fr": 30,
        "ip": 0,
        "op": 2,
        "w": 16384,
        "h": 16384,
        "nm": "hypercolor-oversized",
        "ddd": 0,
        "assets": [],
        "layers": []
    }"#
}

#[cfg(feature = "media-lottie")]
fn too_many_frames_lottie_bytes() -> &'static [u8] {
    br#"{
        "v": "5.7.6",
        "fr": 30,
        "ip": 0,
        "op": 601,
        "w": 100,
        "h": 100,
        "nm": "hypercolor-too-many-frames",
        "ddd": 0,
        "assets": [],
        "layers": []
    }"#
}

#[cfg(feature = "media-lottie")]
fn budget_exceeded_lottie_bytes() -> &'static [u8] {
    br#"{
        "v": "5.7.6",
        "fr": 30,
        "ip": 0,
        "op": 33,
        "w": 1024,
        "h": 1024,
        "nm": "hypercolor-budget-exceeded",
        "ddd": 0,
        "assets": [],
        "layers": []
    }"#
}

#[cfg(feature = "media-video")]
fn write_test_webm(path: &Path) -> bool {
    Command::new("gst-launch-1.0")
        .args([
            "-q",
            "videotestsrc",
            "num-buffers=2",
            "pattern=white",
            "!",
            "video/x-raw,width=16,height=16,framerate=1/1",
            "!",
            "videoconvert",
            "!",
            "vp8enc",
            "!",
            "webmmux",
            "!",
            "filesink",
            &format!("location={}", path.display()),
        ])
        .status()
        .is_ok_and(|status| status.success())
}

fn encoded_still_webp(rgba: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    WebPEncoder::new_lossless(&mut bytes)
        .write_image(&rgba, 1, 1, image::ColorType::Rgba8.into())
        .expect("test WebP frame should encode");
    bytes
}

fn webp_payload_chunks(bytes: &[u8]) -> &[u8] {
    assert!(
        bytes.len() >= 12,
        "test WebP frame should include RIFF header"
    );
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WEBP");
    &bytes[12..]
}

fn push_chunk(bytes: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    bytes.extend_from_slice(fourcc);
    let payload_len = u32::try_from(payload.len()).expect("test chunk should fit in u32");
    bytes.extend_from_slice(&payload_len.to_le_bytes());
    bytes.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        bytes.push(0);
    }
}

fn push_u24_le(bytes: &mut Vec<u8>, value: u32) {
    bytes.push((value & 0xff) as u8);
    bytes.push(((value >> 8) & 0xff) as u8);
    bytes.push(((value >> 16) & 0xff) as u8);
}

fn pixel_at(producer: &MediaProducer, playback: &MediaPlayback, elapsed_ms: u64) -> Rgba {
    producer
        .render_frame(playback, elapsed_ms, 1, 1)
        .get_pixel(0, 0)
}

fn assert_pixel_near(actual: Rgba, expected: Rgba) {
    assert!(
        actual.r.abs_diff(expected.r) <= 1
            && actual.g.abs_diff(expected.g) <= 1
            && actual.b.abs_diff(expected.b) <= 1
            && actual.a == expected.a,
        "actual {actual:?} should be within one RGB step of {expected:?}",
    );
}

#[test]
fn animated_webp_loop_timing_is_deterministic() {
    let bytes = animated_webp_bytes();
    let producer =
        MediaProducer::from_bytes(&bytes, "image/webp").expect("test WebP should decode");
    let playback = MediaPlayback::default();

    assert_eq!(producer.frame_count(), 3);
    assert_eq!(producer.total_duration_us(), 300_000);
    assert_eq!(producer.estimated_cost_us(), 400);
    assert_pixel_near(pixel_at(&producer, &playback, 0), Rgba::new(255, 0, 0, 255));
    assert_pixel_near(
        pixel_at(&producer, &playback, 100),
        Rgba::new(0, 255, 0, 255),
    );
    assert_pixel_near(
        pixel_at(&producer, &playback, 200),
        Rgba::new(0, 0, 255, 255),
    );
    assert_pixel_near(
        pixel_at(&producer, &playback, 300),
        Rgba::new(255, 0, 0, 255),
    );
}

/// A run of more frames than are held whole streams from its first frame,
/// in order, however little it decodes to.
#[test]
fn a_run_of_too_many_frames_streams_in_order() {
    let colors = numbered_colors(16_400);
    let producer = MediaProducer::from_bytes(&gif_bytes(1, &colors), "image/gif")
        .expect("a long GIF should stream");
    let playback = MediaPlayback::default();

    assert!(producer.is_streaming());
    assert!(producer.error().is_none());
    for (step, color) in colors.iter().enumerate().take(80) {
        assert_eq!(
            streamed_pixel(&producer, &playback, step_ms(step), *color),
            rgba(*color),
            "step {step}"
        );
    }
    // The playhead never passes the newest decoded frame, so a jump ahead
    // lands inside the window and not past it.
    let jumped = producer
        .frame(&playback, 600_000)
        .map(|canvas| canvas.get_pixel(0, 0))
        .expect("a frame after the jump");
    let landed = colors
        .iter()
        .position(|color| rgba(*color) == jumped)
        .expect("a frame of the run");
    assert!((80..=112).contains(&landed), "landed on frame {landed}");
}

/// A run that decodes to more than is held whole streams from its first
/// frame, loops, and reports its length once it has been through.
#[test]
fn a_run_past_the_memory_budget_streams_and_loops() {
    // 2048 x 2048 is 16 MiB a frame, so 33 frames pass the 512 MiB budget.
    let colors = numbered_colors(33);
    let producer = MediaProducer::from_bytes(&gif_bytes(2048, &colors), "image/gif")
        .expect("a large GIF should stream");
    let playback = MediaPlayback::default();

    assert!(producer.is_streaming());
    for step in 0..(colors.len() + 2) {
        let color = colors[step % colors.len()];
        assert_eq!(
            streamed_pixel(&producer, &playback, step_ms(step), color),
            rgba(color),
            "step {step}"
        );
    }
    assert_eq!(producer.frame_count(), colors.len());
    assert_eq!(producer.total_duration_us(), 3_300_000);
}

/// A streamed run that does not loop holds its last frame.
#[test]
fn a_streamed_run_that_does_not_loop_holds_its_last_frame() {
    let colors = numbered_colors(33);
    let producer = MediaProducer::from_bytes(&gif_bytes(2048, &colors), "image/gif")
        .expect("a large GIF should stream");
    let playback = MediaPlayback {
        loop_mode: LoopMode::None,
        ..MediaPlayback::default()
    };
    let last = colors[colors.len() - 1];

    for (step, color) in colors.iter().enumerate() {
        assert_eq!(
            streamed_pixel(&producer, &playback, step_ms(step), *color),
            rgba(*color),
            "step {step}"
        );
    }
    for elapsed_ms in [3_300, 3_400, 60_000] {
        thread::sleep(Duration::from_millis(20));
        assert_eq!(
            producer
                .frame(&playback, elapsed_ms)
                .map(|canvas| canvas.get_pixel(0, 0)),
            Some(rgba(last)),
            "at {elapsed_ms} ms"
        );
    }
}

/// A streamed run starts at its start offset, shows nothing from before
/// it, and paused playback holds there.
#[test]
fn a_streamed_run_starts_at_its_offset() {
    let colors = numbered_colors(33);
    let producer = MediaProducer::from_bytes(&gif_bytes(2048, &colors), "image/gif")
        .expect("a large GIF should stream");
    let playback = MediaPlayback {
        start_offset_secs: 0.5,
        auto_play: false,
        ..MediaPlayback::default()
    };

    assert_eq!(
        first_streamed_pixel(&producer, &playback, 0),
        Some(rgba(colors[5]))
    );
    assert_eq!(
        producer
            .frame(&playback, 10_000)
            .map(|canvas| canvas.get_pixel(0, 0)),
        Some(rgba(colors[5]))
    );
}

/// An offset that lands inside a frame leaves that frame the rest of its
/// time, the way a run held whole plays it.
#[test]
fn a_streamed_offset_inside_a_frame_keeps_the_rest_of_it() {
    let colors = numbered_colors(33);
    let producer = MediaProducer::from_bytes(&gif_bytes(2048, &colors), "image/gif")
        .expect("a large GIF should stream");
    let playback = MediaPlayback {
        start_offset_secs: 0.15,
        ..MediaPlayback::default()
    };

    assert_eq!(
        first_streamed_pixel(&producer, &playback, 0),
        Some(rgba(colors[1]))
    );
    assert_eq!(
        producer
            .frame(&playback, 40)
            .map(|canvas| canvas.get_pixel(0, 0)),
        Some(rgba(colors[1]))
    );
    assert_eq!(
        streamed_pixel(&producer, &playback, 60, colors[2]),
        rgba(colors[2])
    );
}

/// A start offset longer than a looping run wraps around it.
#[test]
fn a_streamed_offset_past_the_end_wraps_a_looping_run() {
    let colors = numbered_colors(33);
    let producer = MediaProducer::from_bytes(&gif_bytes(2048, &colors), "image/gif")
        .expect("a large GIF should stream");
    let playback = MediaPlayback {
        start_offset_secs: 3.5,
        auto_play: false,
        ..MediaPlayback::default()
    };

    // The run is 3.3 s, so 3.5 s in is 0.2 s into its second pass.
    assert_eq!(
        first_streamed_pixel(&producer, &playback, 0),
        Some(rgba(colors[2]))
    );
}

/// Layers that draw one streamed run are shown the same frame, and the
/// first to draw it steers. One that asks for another start offset, on its
/// own ticks or the same ones, does not restart the run under the first.
#[test]
fn layers_sharing_a_streamed_run_do_not_restart_it_against_each_other() {
    let colors = numbered_colors(33);
    let producer = MediaProducer::from_bytes(&gif_bytes(2048, &colors), "image/gif")
        .expect("a large GIF should stream");
    let steering = MediaPlayback::default();
    let following = MediaPlayback {
        start_offset_secs: 2.0,
        ..MediaPlayback::default()
    };
    let follower_sees = |elapsed_ms| {
        producer
            .frame_for(2, &following, elapsed_ms)
            .map(|canvas| canvas.get_pixel(0, 0))
    };

    for (step, color) in colors.iter().enumerate().take(12) {
        assert_eq!(
            streamed_pixel_for(1, &producer, &steering, step_ms(step), *color),
            rgba(*color),
            "step {step}"
        );
        assert_eq!(
            follower_sees(step_ms(step)),
            Some(rgba(*color)),
            "step {step}: the second layer draws the shared frame"
        );
        // A layer on a faster cadence draws between the first one's ticks.
        assert_eq!(
            follower_sees(step_ms(step) + 50),
            Some(rgba(*color)),
            "step {step}: a draw between ticks does not steer"
        );
    }

    // Once the first layer has stopped drawing, the second takes over and
    // the run starts from its offset.
    assert_eq!(
        streamed_pixel_for(2, &producer, &following, 10_000, colors[20]),
        rgba(colors[20])
    );
}

/// An asset opened without waiting has no frame until it is decoded, and
/// one that cannot be read says why.
#[test]
fn an_opened_asset_settles_to_its_frames_or_its_reason() {
    let tempdir = tempfile::tempdir().expect("test tempdir should be created");
    let policy = StreamUrlPolicy::default();
    let missing = MediaProducer::open(&tempdir.path().join("missing.gif"), "image/gif", &policy);
    let path = tempdir.path().join("clip.gif");
    std::fs::write(&path, animated_gif_bytes()).expect("test GIF should write");
    let decoded = MediaProducer::open(&path, "image/gif", &policy);

    let deadline = Instant::now() + Duration::from_secs(20);
    while (missing.is_loading() || decoded.is_loading()) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }

    assert!(!missing.has_renderable_frame());
    assert!(
        missing
            .error()
            .is_some_and(|error| error.contains("missing.gif"))
    );
    assert!(decoded.error().is_none());
    assert!(!decoded.is_streaming());
    assert_eq!(decoded.frame_count(), 3);
    assert_eq!(
        pixel_at(&decoded, &MediaPlayback::default(), 100),
        Rgba::new(0, 255, 0, 255)
    );
}

/// A frame can name a size far past the image it belongs to. The decoder
/// refuses it instead of allocating it.
#[test]
fn a_frame_larger_than_the_decoder_allows_fails_the_run() {
    let mut bytes = Vec::new();
    {
        let mut encoder =
            Encoder::new(&mut bytes, 1, 1, &[]).expect("test GIF encoder should initialize");
        write_gif_frame(&mut encoder, [255, 0, 0, 255]);
        write_gif_frame(&mut encoder, [0, 255, 0, 255]);
    }
    // The second image descriptor: the 0x2C after the first frame's data.
    let descriptor = bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == 0x2C)
        .map(|(index, _)| index)
        .nth(1)
        .expect("a second image descriptor");
    bytes[descriptor + 5..descriptor + 9].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);

    let error = MediaProducer::from_bytes(&bytes, "image/gif")
        .expect_err("a 65535 x 65535 frame should not decode");

    assert!(error.to_string().contains("exceeds limit"), "{error}");
}

#[cfg(not(feature = "media-video"))]
#[test]
fn video_says_this_build_cannot_play_it() {
    let error = MediaProducer::from_bytes(b"\0\0\0\x18ftypmp42", "video/mp4")
        .expect_err("video should not decode without the video feature");

    assert_eq!(
        error.to_string(),
        "video playback is not part of this build"
    );
}

#[test]
fn animation_info_reads_frames_and_duration_without_decoding() {
    let info = |bytes: &[u8], mime_type| animation_info(std::io::Cursor::new(bytes), mime_type);

    let gif = info(&animated_gif_bytes(), "image/gif").expect("an animated GIF");
    assert_eq!((gif.width, gif.height, gif.frame_count), (1, 1, 3));
    assert_eq!(gif.duration_us, Some(300_000));

    let webp = info(&animated_webp_bytes(), "image/webp").expect("an animated WebP");
    assert_eq!((webp.width, webp.height, webp.frame_count), (1, 1, 3));
    assert_eq!(webp.duration_us, Some(300_000));

    assert_eq!(
        info(&encoded_still_webp([1, 2, 3, 255]), "image/webp"),
        None
    );
    assert_eq!(info(&gif_bytes(1, &[[1, 2, 3, 255]]), "image/gif"), None);
    assert_eq!(info(b"not an image", "image/gif"), None);
    assert_eq!(info(&animated_gif_bytes(), "video/mp4"), None);
}

#[test]
fn gif_loop_timing_is_deterministic() {
    let bytes = animated_gif_bytes();
    let producer = MediaProducer::from_bytes(&bytes, "image/gif").expect("test GIF should decode");
    let playback = MediaPlayback::default();

    assert_eq!(producer.frame_count(), 3);
    assert_eq!(producer.total_duration_us(), 300_000);
    assert_eq!(producer.estimated_cost_us(), 400);
    assert_eq!(pixel_at(&producer, &playback, 0), Rgba::new(255, 0, 0, 255));
    assert_eq!(
        pixel_at(&producer, &playback, 100),
        Rgba::new(0, 255, 0, 255)
    );
    assert_eq!(
        pixel_at(&producer, &playback, 200),
        Rgba::new(0, 0, 255, 255)
    );
    assert_eq!(
        pixel_at(&producer, &playback, 300),
        Rgba::new(255, 0, 0, 255)
    );
}

#[test]
fn gif_ping_pong_timing_is_deterministic() {
    let bytes = animated_gif_bytes();
    let producer = MediaProducer::from_bytes(&bytes, "image/gif").expect("test GIF should decode");
    let playback = MediaPlayback {
        loop_mode: LoopMode::PingPong,
        ..MediaPlayback::default()
    };

    assert_eq!(pixel_at(&producer, &playback, 0), Rgba::new(255, 0, 0, 255));
    assert_eq!(
        pixel_at(&producer, &playback, 100),
        Rgba::new(0, 255, 0, 255)
    );
    assert_eq!(
        pixel_at(&producer, &playback, 200),
        Rgba::new(0, 0, 255, 255)
    );
    assert_eq!(
        pixel_at(&producer, &playback, 400),
        Rgba::new(0, 255, 0, 255)
    );
    assert_eq!(
        pixel_at(&producer, &playback, 500),
        Rgba::new(255, 0, 0, 255)
    );
    assert_eq!(
        pixel_at(&producer, &playback, 600),
        Rgba::new(255, 0, 0, 255)
    );
}

#[test]
fn png_sequence_directory_uses_lexical_frame_order() {
    let tempdir = tempfile::tempdir().expect("test tempdir should be created");
    write_png(tempdir.path().join("002.png").as_path(), [0, 0, 255, 255]);
    write_png(tempdir.path().join("001.png").as_path(), [255, 0, 0, 255]);

    let producer = MediaProducer::from_png_sequence_dir(tempdir.path(), 100_000)
        .expect("test PNG sequence should decode");
    let playback = MediaPlayback::default();

    assert_eq!(producer.frame_count(), 2);
    assert_eq!(producer.estimated_cost_us(), 400);
    assert_eq!(pixel_at(&producer, &playback, 0), Rgba::new(255, 0, 0, 255));
    assert_eq!(
        pixel_at(&producer, &playback, 100),
        Rgba::new(0, 0, 255, 255)
    );
}

#[cfg(feature = "media-lottie")]
#[test]
fn lottie_frames_decode_when_feature_is_enabled() {
    let producer = MediaProducer::from_bytes(empty_lottie_bytes(), "application/json")
        .expect("test Lottie should decode");
    let playback = MediaPlayback::default();

    assert_eq!(producer.frame_count(), 2);
    assert_eq!(producer.total_duration_us(), 66_666);
    assert_eq!(producer.estimated_cost_us(), 8_000);
    assert_eq!(pixel_at(&producer, &playback, 0), Rgba::new(0, 0, 0, 0));
    assert_eq!(pixel_at(&producer, &playback, 34), Rgba::new(0, 0, 0, 0));
}

#[cfg(feature = "media-lottie")]
#[test]
fn oversized_lottie_dimensions_are_rejected() {
    let error = MediaProducer::from_bytes(oversized_lottie_bytes(), "application/json")
        .expect_err("oversized Lottie should be rejected");
    assert!(
        matches!(
            error,
            hypercolor_core::effect::media::MediaProducerError::InvalidLottieSize { .. }
        ),
        "expected InvalidLottieSize, got {error:?}"
    );
}

#[cfg(feature = "media-lottie")]
#[test]
fn lottie_frame_count_over_budget_is_rejected() {
    let error = MediaProducer::from_bytes(too_many_frames_lottie_bytes(), "application/json")
        .expect_err("Lottie with too many frames should be rejected");
    assert!(
        matches!(
            error,
            hypercolor_core::effect::media::MediaProducerError::LottieFrameCountExceeded { .. }
        ),
        "expected LottieFrameCountExceeded, got {error:?}"
    );
}

#[cfg(feature = "media-lottie")]
#[test]
fn lottie_decoded_budget_exceeded_is_rejected() {
    let error = MediaProducer::from_bytes(budget_exceeded_lottie_bytes(), "application/json")
        .expect_err("Lottie exceeding the decode budget should be rejected");
    assert!(
        matches!(
            error,
            hypercolor_core::effect::media::MediaProducerError::LottieDecodedBudgetExceeded { .. }
        ),
        "expected LottieDecodedBudgetExceeded, got {error:?}"
    );
}

#[cfg(feature = "media-video")]
#[test]
fn webm_video_frames_decode_when_feature_is_enabled() {
    let tempdir = tempfile::tempdir().expect("test tempdir should be created");
    let path = tempdir.path().join("sample.webm");
    if !write_test_webm(&path) {
        eprintln!("skipping media-video test because GStreamer VP8 plugins are unavailable");
        return;
    }

    let producer = MediaProducer::from_path(&path, "video/webm")
        .expect("test WebM should decode through GStreamer");
    let playback = MediaPlayback::default();

    assert_eq!(producer.frame_count(), 2);
    assert_eq!(producer.total_duration_us(), 2_000_000);
    assert_eq!(producer.estimated_cost_us(), 20_000);
    assert_eq!(producer.render_frame(&playback, 0, 16, 16).width(), 16,);
    let pixel = pixel_at(&producer, &playback, 0);
    assert!(pixel.r >= 250 && pixel.g >= 250 && pixel.b >= 250 && pixel.a == 255);
}

#[test]
fn decoded_media_is_not_a_live_stream() {
    let producer = MediaProducer::from_bytes(&animated_gif_bytes(), "image/gif")
        .expect("animated GIF should decode");

    assert!(!producer.is_live_stream());
}

#[cfg(feature = "media-video")]
#[test]
fn stream_url_producer_reports_a_live_stream() {
    let producer = MediaProducer::from_bytes_with_stream_policy(
        b"http://1.1.1.1/hypercolor-missing-live.m3u8\n",
        "application/vnd.hypercolor.stream-url",
        &StreamUrlPolicy::default(),
    )
    .expect("stream URL producer should start");

    assert!(producer.is_live_stream());
}

#[cfg(feature = "media-video")]
#[test]
fn stream_url_producer_returns_before_first_live_frame() {
    let started = Instant::now();
    let producer = MediaProducer::from_bytes_with_stream_policy(
        b"http://1.1.1.1/hypercolor-missing-live.m3u8\n",
        "application/vnd.hypercolor.stream-url",
        &StreamUrlPolicy::default(),
    )
    .expect("stream URL producer should start");

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stream URL producer should not preroll frames before returning"
    );
    assert_eq!(producer.frame_count(), 0);
    assert_eq!(producer.estimated_cost_us(), 25_000);
    assert!(!producer.has_renderable_frame());
    let playback = MediaPlayback::default();
    assert_eq!(pixel_at(&producer, &playback, 0), Rgba::new(0, 0, 0, 255));
}

#[cfg(feature = "media-video")]
#[test]
fn stream_url_producer_surfaces_worker_errors() {
    let closed = ClosedPort::new().expect("a closed port should reserve");
    let addr = closed.addr();
    let policy = StreamUrlPolicy::from_private_network_allowlist(["127.0.0.1/32"]);
    let producer = MediaProducer::from_bytes_with_stream_policy(
        format!("http://{addr}/missing-live.m3u8\n").as_bytes(),
        "application/vnd.hypercolor.stream-url",
        &policy,
    )
    .expect("stream URL producer should start");
    let deadline = Instant::now() + Duration::from_secs(7);

    while Instant::now() < deadline {
        if let Some(error) = producer.error() {
            assert!(!error.is_empty());
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }

    panic!("stream URL producer should surface a worker error");
}

#[test]
fn media_player_registers_asset_control() {
    let mut registry = EffectRegistry::new(Vec::new());
    register_builtin_effects(&mut registry);

    let media_player = registry
        .iter()
        .find_map(|(_, entry)| {
            (entry.metadata.source.source_stem() == Some("media_player")).then_some(entry)
        })
        .expect("media player builtin should be registered");
    let asset = media_player
        .metadata
        .controls
        .iter()
        .find(|control| control.id == "asset")
        .expect("media player should declare an asset control");

    assert_eq!(asset.control_type, ControlType::Asset);
}

fn write_png(path: &Path, rgba: [u8; 4]) {
    let image = RgbaImage::from_pixel(1, 1, image::Rgba(rgba));
    image
        .save_with_format(path, ImageFormat::Png)
        .expect("test PNG should write");
}
