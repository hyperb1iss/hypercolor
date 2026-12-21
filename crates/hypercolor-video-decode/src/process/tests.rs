use std::ffi::OsStr;
use std::io::Cursor;
use std::path::PathBuf;

use super::{Decoder, Probed, Programs, frame_rate, read_header, read_probe};
use crate::{Container, QuarterTurns, VideoError, VideoRequest};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/quadrants.mp4")
}

const REQUEST: VideoRequest = VideoRequest {
    container: Container::Mp4,
    max_width: 1920,
    max_height: 1080,
};

fn probed(report: &str) -> Probed {
    read_probe(report.as_bytes()).expect("the report should read")
}

#[test]
fn a_machine_without_the_programs_says_what_to_install() {
    let nowhere = Programs {
        decode: OsStr::new("hypercolor-no-such-ffmpeg"),
        probe: OsStr::new("hypercolor-no-such-ffprobe"),
    };
    let opened = Decoder::open_with(nowhere, &fixture(), &REQUEST);
    let Err(VideoError::DecoderMissing(what)) = opened.map(|_| ()) else {
        panic!("a missing program should be reported as a missing decoder");
    };
    assert!(what.contains("ffmpeg"), "the message names the program");
}

#[test]
fn a_probe_reads_size_rate_run_and_turn() {
    let probed = probed(
        r#"{"streams":[{"width":1920,"height":1080,"r_frame_rate":"30000/1001",
            "avg_frame_rate":"30000/1001","duration":"12.512500",
            "side_data_list":[{"rotation":90}]}],"format":{"duration":"12.6"}}"#,
    );
    assert_eq!((probed.width, probed.height), (1920, 1080));
    assert_eq!(probed.rate, (30_000, 1_001));
    assert_eq!(probed.frame_us(), 33_366);
    assert_eq!(probed.run_us, Some(12_512_500));
    assert_eq!(
        probed.turns,
        QuarterTurns::Three,
        "the report counts the other way"
    );
    assert_eq!(probed.shown_size(), (1080, 1920));
}

#[test]
fn a_stream_that_does_not_say_its_rate_falls_back() {
    let probed = probed(
        r#"{"streams":[{"width":64,"height":48,"avg_frame_rate":"0/0",
            "r_frame_rate":"25/1","duration":"N/A"}],"format":{"duration":"2.0"}}"#,
    );
    assert_eq!(probed.rate, (25, 1));
    assert_eq!(probed.run_us, Some(2_000_000), "the file's run stands in");
    assert_eq!(probed.turns, QuarterTurns::Zero);

    let silent = self::probed(r#"{"streams":[{"width":64,"height":48}],"format":{}}"#);
    assert_eq!(silent.rate, (30, 1));
    assert_eq!(silent.run_us, None);
}

#[test]
fn a_rate_faster_than_anything_shown_is_held() {
    let probed = probed(r#"{"streams":[{"width":64,"height":48,"avg_frame_rate":"240/1"}]}"#);
    assert_eq!(probed.rate, (60, 1));
    assert_eq!(
        frame_rate("60000/1001"),
        Some((60_000, 1_001)),
        "59.94 is kept"
    );
}

#[test]
fn a_file_with_no_video_stream_is_refused() {
    let read = read_probe(br#"{"streams":[],"format":{"duration":"3.0"}}"#);
    assert!(matches!(read, Err(VideoError::Decode(_))));
}

#[test]
fn a_frame_header_gives_its_size() {
    let mut header = Cursor::new(
        &b"P7\nWIDTH 72\nHEIGHT 40\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\nrest"[..],
    );
    assert_eq!(read_header(&mut header).expect("a header"), Some((72, 40)));
    assert_eq!(header.position(), 67, "the pixels start right after it");
}

#[test]
fn a_closed_pipe_between_frames_is_the_end() {
    assert_eq!(
        read_header(&mut Cursor::new(&b""[..])).expect("an end"),
        None
    );
}

#[test]
fn a_header_that_is_cut_or_wrong_is_an_error() {
    for bytes in [
        &b"P7\nWIDTH 72\n"[..],
        b"P6\n72 40\n255\n",
        b"P7\nWIDTH 72\nHEIGHT 40\nDEPTH 3\nENDHDR\n",
        b"P7\nWIDTH 0\nHEIGHT 40\nDEPTH 4\nENDHDR\n",
        b"P7\nWIDTH 99999\nHEIGHT 40\nDEPTH 4\nENDHDR\n",
        b"P7\nWIDTH 72\nHEIGHT 40\nDEPTH 4\n\xff\xfe\n",
    ] {
        assert!(
            read_header(&mut Cursor::new(bytes)).is_err(),
            "{:?} should be refused",
            String::from_utf8_lossy(bytes)
        );
    }
}
