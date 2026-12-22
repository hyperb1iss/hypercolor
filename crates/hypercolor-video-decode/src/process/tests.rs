use std::ffi::OsStr;
use std::io::Cursor;
use std::path::PathBuf;

use super::{
    Decoder, FrameDurations, Probed, Programs, StreamTransport, frame_rate, read_header, read_probe,
};
use crate::{Container, QuarterTurns, VideoError, VideoRequest};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/quadrants.mp4")
}

const REQUEST: VideoRequest = VideoRequest {
    container: Container::Mp4,
    max_width: 1920,
    max_height: 1080,
};

const LIMIT: (u32, u32) = (REQUEST.max_width, REQUEST.max_height);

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
    assert_eq!(
        FrameDurations::default().next_us(probed.rate.1, probed.rate.0),
        33_366
    );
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
    assert_eq!(
        read_header(&mut header, LIMIT).expect("a header"),
        Some((72, 40))
    );
    assert_eq!(header.position(), 67, "the pixels start right after it");
}

#[test]
fn a_closed_pipe_between_frames_is_the_end() {
    assert_eq!(
        read_header(&mut Cursor::new(&b""[..]), LIMIT).expect("an end"),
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
        b"P7\nWIDTH 99999999999\nHEIGHT 40\nDEPTH 4\nENDHDR\n",
        b"P7\nWIDTH 72\nHEIGHT 40\nDEPTH 4\n\xff\xfe\n",
    ] {
        assert!(
            read_header(&mut Cursor::new(bytes), LIMIT).is_err(),
            "{:?} should be refused",
            String::from_utf8_lossy(bytes)
        );
    }
}

#[test]
fn a_frame_larger_than_was_asked_for_is_refused_before_it_is_read() {
    for bytes in [
        &b"P7\nWIDTH 1921\nHEIGHT 1080\nDEPTH 4\nENDHDR\n"[..],
        b"P7\nWIDTH 1920\nHEIGHT 1081\nDEPTH 4\nENDHDR\n",
        b"P7\nWIDTH 16384\nHEIGHT 16384\nDEPTH 4\nENDHDR\n",
    ] {
        let Err(VideoError::Decode(why)) = read_header(&mut Cursor::new(bytes), LIMIT) else {
            panic!("{:?} should be refused", String::from_utf8_lossy(bytes));
        };
        assert!(why.contains("larger"), "the reason names the size: {why}");
    }
    assert_eq!(
        read_header(
            &mut Cursor::new(&b"P7\nWIDTH 1920\nHEIGHT 1080\nDEPTH 4\nENDHDR\n"[..]),
            LIMIT
        )
        .expect("the largest frame asked for"),
        Some((1920, 1080))
    );
}

#[test]
fn an_rtsp_stream_is_not_given_the_timeout_its_demuxer_refuses() {
    for url in ["rtsp://camera.example/live", "RTSP://camera.example/live"] {
        let transport = StreamTransport::of(url);
        assert!(!transport.stall_timeout, "{url} takes no -rw_timeout");
        assert!(!transport.protocols.contains("file"));
    }
    for url in [
        "http://tv.example/live.ts",
        "https://tv.example/live.m3u8",
        "rtmp://tv.example/live/key",
    ] {
        let transport = StreamTransport::of(url);
        assert!(transport.stall_timeout, "{url} gives up on a stalled read");
        assert!(!transport.protocols.contains("file"));
    }
}

/// A program checked in next to the video fixtures, standing in for one of
/// the two a decoder runs.
#[cfg(unix)]
fn stand_in(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[cfg(unix)]
#[test]
fn a_decoder_that_keeps_writing_nonsense_is_stopped_not_waited_for() {
    let (probe, decode) = (stand_in("probe-72x40.sh"), stand_in("writes-nonsense.sh"));
    let programs = Programs {
        decode: decode.as_os_str(),
        probe: probe.as_os_str(),
    };
    let mut decoder =
        Decoder::open_with(programs, &fixture(), &REQUEST).expect("the stand-ins should start");
    let (told, read) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = told.send(decoder.next_frame().map(|frame| frame.is_some()));
    });
    // A read that waits on the stand-in never answers; the stand-in ends
    // with this test's pipe either way.
    let read = read.recv_timeout(std::time::Duration::from_secs(10));
    let Ok(Err(VideoError::Decode(_))) = read else {
        panic!("nonsense should be a decode error and not a wait: {read:?}");
    };
    reader.join().expect("the reader should end");
}
