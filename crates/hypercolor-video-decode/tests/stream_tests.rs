//! Live streams, on the platforms whose decoder plays them.
#![cfg(not(any(target_os = "windows", target_os = "macos")))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use hypercolor_video_decode::{Container, VideoDecoder, VideoError, VideoRequest};

const REQUEST: VideoRequest = VideoRequest {
    container: Container::Mp4,
    max_width: 1920,
    max_height: 1080,
};

fn fixture() -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/quadrants.mp4");
    std::fs::read(path).expect("the fixture is read")
}

/// Serve on loopback and hand each connection to `answer`. The address is
/// a URL to the server.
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

fn read_request(connection: &mut TcpStream) {
    let mut request = Vec::new();
    let mut byte = [0_u8];
    while !request.ends_with(b"\r\n\r\n") && connection.read(&mut byte).unwrap_or(0) == 1 {
        request.push(byte[0]);
    }
}

#[test]
fn a_stream_over_http_decodes_as_it_arrives() {
    let body = fixture();
    let url = serve(move |mut connection| {
        read_request(&mut connection);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            body.len()
        );
        let _ = connection.write_all(head.as_bytes());
        let _ = connection.write_all(&body);
    });

    let mut decoder = VideoDecoder::open_stream(&url, &REQUEST).expect("the stream should open");
    assert_eq!(
        decoder.duration_us(),
        None,
        "a stream has no run to speak of"
    );
    let mut frames = 0;
    while let Some(frame) = decoder.next_frame().expect("a frame should decode") {
        assert_eq!((frame.width, frame.height), (72, 40));
        assert!(frame.duration_us > 0);
        frames += 1;
    }
    assert_eq!(frames, 10, "every frame the server sent is decoded");
}

#[test]
fn stopping_a_quiet_stream_ends_the_wait() {
    let (held, accepted) = std::sync::mpsc::channel();
    let url = serve(move |connection| {
        // Hold the connection open and never answer.
        let _ = held.send(connection);
    });

    let mut decoder = VideoDecoder::open_stream(&url, &REQUEST).expect("the stream should open");
    let stop = decoder.stop_handle();
    let stopper = thread::spawn(move || {
        // Stop only once the decoder is on the line and waiting, so the
        // stop is what ends the wait and not a failure to connect.
        let connection = accepted.recv_timeout(Duration::from_secs(10));
        thread::sleep(Duration::from_millis(100));
        stop.stop();
        connection.is_ok()
    });

    let waiting_since = Instant::now();
    let waited = decoder.next_frame();
    let waited_for = waiting_since.elapsed();
    assert!(
        stopper.join().expect("the stopper finishes"),
        "the decoder should have connected to the stream before it was stopped"
    );

    assert!(
        matches!(waited, Err(VideoError::Decode(_))),
        "a stopped decoder reports an error, found {waited:?}"
    );
    assert!(
        waited_for < Duration::from_secs(3),
        "the wait should end when the decoder is stopped, not when the stream \
         times out; it took {waited_for:?}"
    );
    assert!(
        matches!(decoder.next_frame(), Ok(None)),
        "a stopped decoder has nothing more"
    );
}

#[test]
fn a_stream_cannot_rewind() {
    let url = serve(drop);
    let mut decoder = VideoDecoder::open_stream(&url, &REQUEST).expect("the stream should open");
    assert!(matches!(decoder.rewind(), Err(VideoError::Unsupported(_))));
}
