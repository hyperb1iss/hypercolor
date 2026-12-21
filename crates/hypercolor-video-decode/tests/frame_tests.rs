//! The pixel work every backend shares.

use hypercolor_video_decode::{QuarterTurns, VideoFrame, fit_within};

/// A 2 x 2 picture: red, green on top; blue, white below.
fn quarters() -> VideoFrame {
    #[rustfmt::skip]
    let rgba = vec![
        255, 0, 0, 255,    0, 255, 0, 255,
        0, 0, 255, 255,    255, 255, 255, 255,
    ];
    VideoFrame::from_rgba(2, 2, rgba, 1_000).expect("a whole picture")
}

fn pixels(frame: &VideoFrame) -> Vec<[u8; 3]> {
    frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect()
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn a_size_that_fits_is_kept() {
    assert_eq!(fit_within(640, 480, 1920, 1080), (640, 480));
    assert_eq!(fit_within(1920, 1080, 1920, 1080), (1920, 1080));
}

#[test]
fn a_size_that_does_not_fit_keeps_its_shape() {
    assert_eq!(fit_within(3840, 2160, 1920, 1080), (1920, 1080));
    assert_eq!(fit_within(2160, 3840, 1920, 1080), (608, 1080));
    assert_eq!(fit_within(72, 40, 36, 36), (36, 20));
    assert_eq!(
        fit_within(8000, 2, 100, 100),
        (100, 1),
        "no side reaches zero"
    );
}

#[test]
fn a_quarter_turn_clockwise_moves_the_top_left_to_the_top_right() {
    let turned = quarters().turned(QuarterTurns::One);
    assert_eq!(pixels(&turned), [BLUE, RED, WHITE, GREEN]);
}

#[test]
fn three_quarter_turns_move_the_top_right_to_the_top_left() {
    let turned = quarters().turned(QuarterTurns::Three);
    assert_eq!(pixels(&turned), [GREEN, WHITE, RED, BLUE]);
}

#[test]
fn a_half_turn_reverses_the_picture() {
    let turned = quarters().turned(QuarterTurns::Two);
    assert_eq!(pixels(&turned), [WHITE, BLUE, GREEN, RED]);
}

#[test]
fn a_turn_swaps_the_sides_of_a_picture_that_is_not_square() {
    let wide = VideoFrame::from_rgba(3, 1, [RED, GREEN, BLUE].map(opaque).concat(), 1)
        .expect("a whole picture");
    let turned = wide.turned(QuarterTurns::One);
    assert_eq!((turned.width, turned.height), (1, 3));
    assert_eq!(pixels(&turned), [RED, GREEN, BLUE]);
}

fn opaque(color: [u8; 3]) -> Vec<u8> {
    vec![color[0], color[1], color[2], 255]
}

#[test]
fn degrees_round_to_the_nearest_quarter_turn() {
    assert_eq!(QuarterTurns::from_clockwise_degrees(0), QuarterTurns::Zero);
    assert_eq!(QuarterTurns::from_clockwise_degrees(90), QuarterTurns::One);
    assert_eq!(
        QuarterTurns::from_clockwise_degrees(-90),
        QuarterTurns::Three
    );
    assert_eq!(
        QuarterTurns::from_clockwise_degrees(270),
        QuarterTurns::Three
    );
    assert_eq!(QuarterTurns::from_clockwise_degrees(180), QuarterTurns::Two);
    assert_eq!(
        QuarterTurns::from_clockwise_degrees(360),
        QuarterTurns::Zero
    );
    assert_eq!(QuarterTurns::from_clockwise_degrees(89), QuarterTurns::One);
}

#[test]
fn bgra_rows_become_opaque_rgba_and_drop_their_padding() {
    // Two pixels a row, three bytes of padding after each row.
    #[rustfmt::skip]
    let bgra = [
        0, 0, 255, 7,    0, 255, 0, 7,    9, 9, 9,
        255, 0, 0, 7,    255, 255, 255, 7,
    ];
    let rows = bgra.chunks(11).map(|row| &row[..8]);
    let frame = VideoFrame::from_bgra_rows(2, 2, rows, 500).expect("rows are whole");
    assert_eq!(pixels(&frame), [RED, GREEN, BLUE, WHITE]);
    assert!(
        frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 255)
    );
    assert_eq!(frame.duration_us, 500);
}

#[test]
fn rows_too_short_for_the_picture_are_refused() {
    let row = [0_u8; 8];
    for rows in [
        vec![&row[..]],
        vec![&row[..], &row[..7]],
        vec![&row[..], &row[..], &row[..]],
        vec![],
    ] {
        assert!(VideoFrame::from_bgra_rows(2, 2, rows, 1).is_none());
    }
    assert!(VideoFrame::from_rgba(2, 2, vec![0; 15], 1).is_none());
    assert!(VideoFrame::from_rgba(0, 2, Vec::new(), 1).is_none());
}

#[test]
fn shrinking_averages_what_each_pixel_covers() {
    #[rustfmt::skip]
    let rgba = vec![
        0, 0, 0, 255,      200, 0, 0, 255,    10, 10, 10, 255,   10, 10, 10, 255,
        100, 0, 0, 255,    100, 0, 0, 255,    10, 10, 10, 255,   10, 10, 10, 255,
    ];
    let small = VideoFrame::from_rgba(4, 2, rgba, 1)
        .expect("a whole picture")
        .fitted_within(2, 2);
    assert_eq!((small.width, small.height), (2, 1));
    assert_eq!(pixels(&small), [[100, 0, 0], [10, 10, 10]]);
}

#[test]
fn a_frame_that_fits_is_not_touched() {
    let frame = quarters();
    assert_eq!(frame.clone().fitted_within(2, 2), frame);
    assert_eq!(frame.clone().turned(QuarterTurns::Zero), frame);
}
