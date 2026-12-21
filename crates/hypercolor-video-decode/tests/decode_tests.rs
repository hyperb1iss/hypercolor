//! Every backend decodes the same small files to the same pictures.
//!
//! `quadrants.mp4` is ten 72 x 40 H.264 frames at 10 fps with B-frames:
//! red, green, blue and white quarters around a grey square that gets
//! brighter by twenty levels a frame. Its coded size is not a multiple of
//! sixteen, so a backend that hands out padding rows fails here.
//! `turned.mp4` is the same stream tagged to display turned a quarter turn
//! counter-clockwise, and `quadrants.webm` is the same picture in VP9.

use std::path::PathBuf;

use hypercolor_video_decode::{Container, VideoDecoder, VideoError, VideoFrame, VideoRequest};

const FRAMES: usize = 10;
const FRAME_US: u64 = 100_000;

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];

fn request(container: Container) -> VideoRequest {
    VideoRequest {
        container,
        max_width: 1920,
        max_height: 1080,
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn open(name: &str, container: Container) -> VideoDecoder {
    VideoDecoder::open(&fixture(name), &request(container))
        .unwrap_or_else(|error| panic!("{name} should open: {error}"))
}

fn every_frame(decoder: &mut VideoDecoder) -> Vec<VideoFrame> {
    let mut frames = Vec::new();
    while let Some(frame) = decoder.next_frame().expect("a frame should decode") {
        assert_eq!(
            frame.rgba.len(),
            frame.width as usize * frame.height as usize * 4,
            "a frame is packed RGBA"
        );
        frames.push(frame);
        assert!(
            frames.len() <= FRAMES * 4,
            "the decoder should reach an end"
        );
    }
    frames
}

fn pixel(frame: &VideoFrame, x: u32, y: u32) -> [u8; 4] {
    let at = (y as usize * frame.width as usize + x as usize) * 4;
    [
        frame.rgba[at],
        frame.rgba[at + 1],
        frame.rgba[at + 2],
        frame.rgba[at + 3],
    ]
}

fn assert_color(frame: &VideoFrame, x: u32, y: u32, expected: [u8; 3], what: &str) {
    let found = pixel(frame, x, y);
    for (channel, (found, expected)) in found.iter().zip(expected).enumerate() {
        assert!(
            found.abs_diff(expected) <= 48,
            "{what} at ({x}, {y}) should be near {expected:?}, found {found:?} (channel {channel})"
        );
    }
    assert_eq!(found[3], u8::MAX, "{what} should be opaque");
}

/// The four quarters, named by where they sit on screen.
fn assert_quarters(frame: &VideoFrame, quarters: [[u8; 3]; 4]) {
    let (left, right) = (frame.width / 4, frame.width * 3 / 4);
    let (top, bottom) = (frame.height / 4, frame.height * 3 / 4);
    assert_color(frame, left, top, quarters[0], "the top left quarter");
    assert_color(frame, right, top, quarters[1], "the top right quarter");
    assert_color(frame, left, bottom, quarters[2], "the bottom left quarter");
    assert_color(
        frame,
        right,
        bottom,
        quarters[3],
        "the bottom right quarter",
    );
}

fn centre_level(frame: &VideoFrame) -> u8 {
    pixel(frame, frame.width / 2, frame.height / 2)[0]
}

fn assert_brightening_run(frames: &[VideoFrame]) {
    assert_eq!(frames.len(), FRAMES, "every frame should decode, once");
    for (index, frame) in frames.iter().enumerate() {
        let expected = 20 + 20 * u8::try_from(index).expect("ten frames");
        assert!(
            centre_level(frame).abs_diff(expected) <= 9,
            "frame {index} should show grey {expected}, found {}: frames out of order?",
            centre_level(frame)
        );
        assert!(
            frame.duration_us.abs_diff(FRAME_US) <= FRAME_US / 5,
            "frame {index} should last about {FRAME_US} us, found {}",
            frame.duration_us
        );
    }
}

#[test]
fn an_mp4_decodes_every_frame_in_order_and_the_right_way_up() {
    let mut decoder = open("quadrants.mp4", Container::Mp4);
    let run = decoder.duration_us().expect("an MP4 says how long it runs");
    assert!(
        run.abs_diff(FRAME_US * FRAMES as u64) <= FRAME_US,
        "the run should be about one second, found {run} us"
    );

    let frames = every_frame(&mut decoder);
    assert_brightening_run(&frames);
    for frame in &frames {
        assert_eq!((frame.width, frame.height), (72, 40));
        assert_quarters(frame, [RED, GREEN, BLUE, WHITE]);
    }
    assert!(
        decoder
            .next_frame()
            .expect("the end is not an error")
            .is_none(),
        "past the last frame there is nothing"
    );
}

/// The asset library names a file by its hash, with no extension to go by.
#[test]
fn a_file_with_no_extension_opens_as_the_container_it_was_asked_for() {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory
        .path()
        .join("9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08");
    std::fs::copy(fixture("quadrants.mp4"), &path).expect("the fixture is copied");

    let mut decoder =
        VideoDecoder::open(&path, &request(Container::Mp4)).expect("the file should open");
    assert_brightening_run(&every_frame(&mut decoder));
}

#[test]
fn rewinding_starts_over_from_the_first_frame() {
    let mut decoder = open("quadrants.mp4", Container::Mp4);
    for _ in 0..4 {
        decoder
            .next_frame()
            .expect("a frame should decode")
            .expect("the file has ten frames");
    }
    decoder.rewind().expect("a file rewinds");
    assert_brightening_run(&every_frame(&mut decoder));

    decoder.rewind().expect("a finished file rewinds");
    assert_brightening_run(&every_frame(&mut decoder));
}

#[test]
fn a_frame_larger_than_the_request_is_scaled_to_fit() {
    let request = VideoRequest {
        container: Container::Mp4,
        max_width: 36,
        max_height: 36,
    };
    let mut decoder =
        VideoDecoder::open(&fixture("quadrants.mp4"), &request).expect("the file should open");
    let frames = every_frame(&mut decoder);
    assert_eq!(frames.len(), FRAMES);
    for frame in &frames {
        assert_eq!((frame.width, frame.height), (36, 20), "the shape is kept");
        assert_quarters(frame, [RED, GREEN, BLUE, WHITE]);
    }
}

#[test]
fn a_turned_video_is_shown_the_way_it_was_shot() {
    let mut decoder = open("turned.mp4", Container::Mp4);
    let frames = every_frame(&mut decoder);
    assert_brightening_run(&frames);
    for frame in &frames {
        assert_eq!((frame.width, frame.height), (40, 72), "the sides swap");
        assert_quarters(frame, [GREEN, WHITE, RED, BLUE]);
    }
}

/// AVFoundation has no WebM reader. Media Foundation plays VP9 only where
/// the VP9 extension is installed, so Windows may answer either way.
#[test]
fn a_webm_decodes_where_the_platform_can_play_one() {
    let opened = VideoDecoder::open(&fixture("quadrants.webm"), &request(Container::WebM));
    if cfg!(target_os = "macos") {
        assert!(
            matches!(opened, Err(VideoError::Unsupported(_))),
            "macOS should say it cannot play WebM, found {:?}",
            opened.map(|_| "a decoder")
        );
        return;
    }
    let mut decoder = match opened {
        Ok(decoder) => decoder,
        Err(VideoError::Unsupported(_)) if cfg!(target_os = "windows") => return,
        Err(error) => panic!("a WebM should open: {error}"),
    };
    let frames = every_frame(&mut decoder);
    assert_brightening_run(&frames);
    for frame in &frames {
        assert_eq!((frame.width, frame.height), (72, 40));
        assert_quarters(frame, [RED, GREEN, BLUE, WHITE]);
    }
}

#[test]
fn bytes_that_are_not_a_video_fail_to_open() {
    let directory = tempfile::tempdir().expect("a temp dir");
    let path = directory.path().join("not-a-video");
    std::fs::write(&path, b"this is plainly not an MPEG-4 file").expect("the file is written");

    let opened = VideoDecoder::open(&path, &request(Container::Mp4));
    assert!(
        matches!(
            opened,
            Err(VideoError::Decode(_) | VideoError::Unsupported(_))
        ),
        "junk should be refused, found {:?}",
        opened.map(|_| "a decoder")
    );
}

#[test]
fn a_file_that_is_not_there_fails_to_open() {
    let directory = tempfile::tempdir().expect("a temp dir");
    let opened = VideoDecoder::open(
        &directory.path().join("missing.mp4"),
        &request(Container::Mp4),
    );
    assert!(
        matches!(opened, Err(VideoError::Decode(_))),
        "a missing file should be a decode error, found {:?}",
        opened.map(|_| "a decoder")
    );
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[test]
fn a_live_stream_is_refused_where_the_platform_cannot_play_one() {
    let opened = VideoDecoder::open_stream("http://127.0.0.1:9/stream", &request(Container::Mp4));
    assert!(
        matches!(opened, Err(VideoError::Unsupported(_))),
        "a live stream should be refused, found {:?}",
        opened.map(|_| "a decoder")
    );
}
