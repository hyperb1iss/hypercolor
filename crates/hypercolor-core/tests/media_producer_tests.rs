use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use gif::{Encoder, Frame, Repeat};
use hypercolor_core::asset::StreamUrlPolicy;
use hypercolor_core::effect::EffectRegistry;
use hypercolor_core::effect::builtin::register_builtin_effects;
use hypercolor_core::effect::media::{MediaProducer, animation_info};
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
    animated_webp_run([100; 3], 1)
}

fn animated_webp_run(delays_ms: [u32; 3], repeats: usize) -> Vec<u8> {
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
    for (frame, delay) in frames.iter().zip(delays_ms).cycle().take(repeats * 3) {
        let mut payload = Vec::new();
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, 0);
        push_u24_le(&mut payload, delay);
        payload.push(0);
        payload.extend_from_slice(webp_payload_chunks(frame));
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
    const LAST_SHOWN: usize = 79;
    const WINDOW_FRAMES: usize = 32;

    let colors = numbered_colors(16_400);
    let producer = MediaProducer::from_bytes(&gif_bytes(1, &colors), "image/gif")
        .expect("a long GIF should stream");
    let playback = MediaPlayback::default();

    assert!(producer.is_streaming());
    assert!(producer.error().is_none());
    for (step, color) in colors.iter().enumerate().take(LAST_SHOWN + 1) {
        assert_eq!(
            streamed_pixel(&producer, &playback, step_ms(step), *color),
            rgba(*color),
            "step {step}"
        );
    }

    // Hold the playhead while the decoder fills the window, including the
    // frame on screen. A jump must stop at the newest frame in that window.
    let decoded = LAST_SHOWN + WINDOW_FRAMES;
    let deadline = Instant::now() + Duration::from_secs(20);
    while producer.frame_count() < decoded && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(producer.frame_count(), decoded, "the window should fill");

    let jumped = producer
        .frame(&playback, 600_000)
        .map(|canvas| canvas.get_pixel(0, 0))
        .expect("a frame after the jump");
    assert_eq!(jumped, rgba(colors[decoded - 1]));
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

fn wait_for_decoded_frames(producer: &MediaProducer, count: usize) {
    assert!(producer.is_streaming());
    let deadline = Instant::now() + Duration::from_secs(20);
    while producer.frame_count() < count && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    assert!(
        producer.frame_count() >= count,
        "stream should buffer {count} frames"
    );
}

#[test]
fn explicit_playback_positions_round_scaled_time_to_microseconds() {
    let playback = MediaPlayback {
        speed: 0.7,
        ..Default::default()
    };
    for count in [12, 16_400] {
        let colors = numbered_colors(count);
        let producer =
            MediaProducer::from_bytes(&gif_bytes(1, &colors), "image/gif").expect("timed GIF");
        if producer.is_streaming() {
            wait_for_decoded_frames(&producer, 8);
        }
        assert_eq!(pixel_at(&producer, &playback, 0), rgba(colors[0]));
        assert_eq!(pixel_at(&producer, &playback, 1_000), rgba(colors[7]));
    }
}

#[test]
fn sampling_a_stream_at_an_exact_position_keeps_the_whole_delay() {
    let colors = numbered_colors(16_400);
    let producer = MediaProducer::from_bytes(&gif_bytes(1, &colors), "image/gif")
        .expect("a long GIF should stream");
    wait_for_decoded_frames(&producer, 2);
    let playback = MediaPlayback::default();
    assert_eq!(
        producer
            .frame_for_deadline(0, &playback, Duration::ZERO)
            .expect("buffered GIF")
            .get_pixel(0, 0),
        rgba(colors[0])
    );
    assert_eq!(pixel_at(&producer, &playback, 99), rgba(colors[0]));
    assert_eq!(
        streamed_pixel(&producer, &playback, 100, colors[1]),
        rgba(colors[1])
    );
}

#[test]
fn streamed_webp_preserves_each_frame_across_rounded_delays() {
    let bytes = animated_webp_run([17, 16, 17], 5_500);
    let producer = MediaProducer::from_bytes(&bytes, "image/webp").expect("animated WebP");
    wait_for_decoded_frames(&producer, 30);
    let playback = MediaPlayback::default();
    assert_pixel_near(pixel_at(&producer, &playback, 0), Rgba::new(255, 0, 0, 255));
    assert_webp_ticks(&producer, &playback);
}

#[test]
fn short_webp_preserves_each_frame_across_rounded_delays() {
    let bytes = animated_webp_run([17, 16, 17], 1);
    let producer = MediaProducer::from_bytes(&bytes, "image/webp").expect("animated WebP");
    assert!(!producer.is_streaming());
    assert_webp_ticks(&producer, &MediaPlayback::default());
}

#[test]
fn seeking_a_streamed_webp_keeps_the_encoded_clock() {
    let bytes = animated_webp_run([17, 16, 17], 5_500);
    let producer = MediaProducer::from_bytes(&bytes, "image/webp").expect("animated WebP");
    wait_for_decoded_frames(&producer, 32);
    let playback = MediaPlayback {
        start_offset_secs: 1.0,
        ..Default::default()
    };
    assert!(
        producer
            .frame_for_deadline(0, &playback, Duration::ZERO)
            .is_none()
    );
    wait_for_decoded_frames(&producer, 62);
    assert_webp_ticks(&producer, &playback);
}

fn assert_webp_ticks(producer: &MediaProducer, playback: &MediaPlayback) {
    let colors = [
        Rgba::new(255, 0, 0, 255),
        Rgba::new(0, 255, 0, 255),
        Rgba::new(0, 0, 255, 255),
    ];
    for (step, expected) in colors.into_iter().cycle().take(30).enumerate() {
        let tick = Duration::from_nanos(16_666_666);
        let elapsed = tick * u32::try_from(step).expect("short test");
        let frame = producer
            .frame_for_deadline(0, playback, elapsed)
            .expect("buffered WebP frame");
        assert_pixel_near(frame.get_pixel(0, 0), expected);
    }
}

#[test]
fn a_render_deadline_keeps_the_fraction_of_a_millisecond() {
    let tempdir = tempfile::tempdir().expect("test directory");
    let colors = numbered_colors(2);
    write_png(&tempdir.path().join("0.png"), colors[0]);
    write_png(&tempdir.path().join("1.png"), colors[1]);
    let producer = MediaProducer::from_png_sequence_dir(tempdir.path(), 16_666)
        .expect("a 60 fps sequence should decode");
    let playback = MediaPlayback::default();
    let pixel = |elapsed| {
        producer
            .frame_for_deadline(0, &playback, elapsed)
            .expect("a resident frame")
            .get_pixel(0, 0)
    };

    assert_eq!(pixel(Duration::from_nanos(16_665_999)), rgba(colors[0]));
    assert_eq!(pixel(Duration::from_nanos(16_666_666)), rgba(colors[1]));
    assert_eq!(pixel_at(&producer, &playback, 16), rgba(colors[0]));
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

#[test]
fn decoded_media_is_not_a_live_stream() {
    let producer = MediaProducer::from_bytes(&animated_gif_bytes(), "image/gif")
        .expect("animated GIF should decode");

    assert!(!producer.is_live_stream());
}

const STREAM_URL_MIME: &str = "application/vnd.hypercolor.stream-url";

/// Ten 72 x 40 frames at 10 fps: red, green, blue and white quarters
/// around a grey square that brightens by twenty levels a frame.
fn video_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../hypercolor-video-decode/tests/fixtures/quadrants.mp4")
}

fn loopback_only() -> StreamUrlPolicy {
    StreamUrlPolicy::from_private_network_allowlist(["127.0.0.1/32"])
}

fn stream_producer(url: &str, policy: &StreamUrlPolicy) -> MediaProducer {
    MediaProducer::from_bytes_with_stream_policy(
        format!("{url}\n").as_bytes(),
        STREAM_URL_MIME,
        policy,
    )
    .expect("a stream URL producer starts without waiting on its stream")
}

/// Wait for a stream's worker to say why it is not playing.
fn stream_error(producer: &MediaProducer) -> String {
    let deadline = Instant::now() + Duration::from_secs(7);
    while Instant::now() < deadline {
        if let Some(error) = producer.error() {
            return error;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("the stream should have reported an error");
}

/// Serve on loopback, handing each connection to `answer`.
fn serve(answer: impl Fn(TcpStream) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("the bound address");
    thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            answer(connection);
        }
    });
    format!("http://{address}/clip.mp4")
}

#[test]
fn an_mp4_plays_through_the_platform_decoder() {
    let producer = MediaProducer::from_path(&video_fixture(), "video/mp4")
        .expect("the platform's decoder should play H.264 in an MP4");
    let playback = MediaPlayback::default();

    assert_eq!(producer.frame_count(), 10);
    assert!(
        producer.total_duration_us().abs_diff(1_000_000) <= 20_000,
        "ten frames at 10 fps run one second, found {} us",
        producer.total_duration_us()
    );
    assert_eq!(producer.estimated_cost_us(), 20_000);
    assert!(!producer.is_streaming(), "a clip this short is held whole");
    assert!(!producer.is_live_stream());

    let frame_at = |elapsed_ms| {
        producer
            .frame(&playback, elapsed_ms)
            .expect("a decoded clip has a frame for every moment")
    };
    let first = frame_at(0);
    assert_eq!((first.width(), first.height()), (72, 40));
    let top_left = first.get_pixel(18, 10);
    assert!(
        top_left.r > 200 && top_left.g < 50 && top_left.b < 50 && top_left.a == 255,
        "the top left quarter is red, found {top_left:?}"
    );
    for (elapsed_ms, level) in [(0_u64, 20_u8), (450, 100), (950, 200), (1_050, 20)] {
        let grey = frame_at(elapsed_ms).get_pixel(36, 20).r;
        assert!(
            grey.abs_diff(level) <= 9,
            "at {elapsed_ms} ms the square should be grey {level}, found {grey}"
        );
    }
}

#[test]
fn a_file_the_decoder_turns_down_fails_with_the_reason() {
    let tempdir = tempfile::tempdir().expect("test tempdir should be created");
    let path = tempdir.path().join("not-a-video");
    std::fs::write(&path, b"this is plainly not an MPEG-4 file").expect("junk is written");

    let error =
        MediaProducer::from_path(&path, "video/mp4").expect_err("junk should not decode as video");

    assert!(
        matches!(
            error,
            hypercolor_core::effect::media::MediaProducerError::Video(_)
        ),
        "the decoder's own reason is kept, found {error:?}"
    );
    assert!(!error.to_string().is_empty());
}

#[test]
fn video_that_is_not_a_file_is_refused() {
    let error = MediaProducer::from_bytes(b"\0\0\0\x18ftypmp42", "video/mp4")
        .expect_err("the platform decoders read files");

    assert_eq!(
        error.to_string(),
        "unsupported media type: video that is not a file on disk"
    );
}

#[test]
fn a_stream_url_producer_answers_before_its_stream_does() {
    let closed = ClosedPort::new().expect("a closed port should reserve");
    let started = Instant::now();
    let producer = stream_producer(
        &format!("http://{}/missing-live.m3u8", closed.addr()),
        &loopback_only(),
    );

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a stream URL producer does not wait for a frame"
    );
    assert!(producer.is_live_stream());
    assert_eq!(producer.frame_count(), 0);
    assert_eq!(producer.estimated_cost_us(), 25_000);
    assert!(!producer.has_renderable_frame());
    let playback = MediaPlayback::default();
    assert_eq!(pixel_at(&producer, &playback, 0), Rgba::new(0, 0, 0, 255));
}

#[test]
fn a_stream_that_cannot_be_played_says_why() {
    let closed = ClosedPort::new().expect("a closed port should reserve");
    let producer = stream_producer(
        &format!("http://{}/missing-live.m3u8", closed.addr()),
        &loopback_only(),
    );

    assert!(!stream_error(&producer).is_empty());
    assert!(!producer.is_loading(), "a failed stream is not loading");
}

/// The host of a stream URL is looked up on the stream's worker, so a URL
/// the policy refuses is reported there too.
#[test]
fn a_stream_url_the_policy_refuses_is_never_played() {
    let producer = stream_producer("http://127.0.0.1:9/live.m3u8", &StreamUrlPolicy::default());

    assert_eq!(stream_error(&producer), "invalid stream URL asset");
    assert_eq!(producer.frame_count(), 0);
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
#[test]
fn a_live_stream_shows_its_newest_frame() {
    use std::io::{Read, Write};

    let body = std::fs::read(video_fixture()).expect("the fixture is read");
    // The clip is sent once. A reconnect finds nothing, so the newest frame
    // stays the last one of the clip however long this test is kept waiting.
    let sent = std::sync::atomic::AtomicBool::new(false);
    let url = serve(move |mut connection| {
        if sent.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut request = Vec::new();
        let mut byte = [0_u8];
        while !request.ends_with(b"\r\n\r\n") && connection.read(&mut byte).unwrap_or(0) == 1 {
            request.push(byte[0]);
        }
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            body.len()
        );
        let _ = connection.write_all(head.as_bytes());
        let _ = connection.write_all(&body);
    });
    let producer = stream_producer(&url, &loopback_only());
    let playback = MediaPlayback::default();

    let deadline = Instant::now() + Duration::from_secs(10);
    while producer.frame_count() < 10 {
        assert!(
            Instant::now() < deadline,
            "the stream should decode, error: {:?}",
            producer.error()
        );
        thread::sleep(Duration::from_millis(20));
    }

    let newest = producer
        .frame(&playback, 0)
        .expect("a stream that decoded has a frame");
    assert_eq!((newest.width(), newest.height()), (72, 40));
    let grey = newest.get_pixel(36, 20).r;
    assert!(
        grey.abs_diff(200) <= 9,
        "the newest frame is the last one sent, found grey {grey}"
    );
}

/// Whoever drops a producer is not held up by a stream that has gone
/// quiet.
#[test]
fn dropping_a_quiet_live_stream_does_not_wait_for_it() {
    let (held, accepted) = std::sync::mpsc::channel();
    let url = serve(move |connection| {
        let _ = held.send(connection);
    });
    let producer = stream_producer(&url, &loopback_only());
    // Where streams play, drop only once the decoder is on the line and
    // waiting on the silent server.
    let _connection = if cfg!(any(target_os = "windows", target_os = "macos")) {
        thread::sleep(Duration::from_millis(300));
        None
    } else {
        let connection = accepted
            .recv_timeout(Duration::from_secs(10))
            .expect("the decoder should connect to the stream");
        thread::sleep(Duration::from_millis(100));
        Some(connection)
    };

    let dropping_since = Instant::now();
    drop(producer);

    assert!(
        dropping_since.elapsed() < Duration::from_millis(250),
        "dropping took {:?}",
        dropping_since.elapsed()
    );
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
