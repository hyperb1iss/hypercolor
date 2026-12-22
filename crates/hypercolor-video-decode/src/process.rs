//! Video decoded by an `ffmpeg` process that writes frames to a pipe.
//!
//! Where no decoder ships with the platform, the one already installed is
//! the native one. Running it as a process keeps it out of the daemon's
//! link line: a machine without `ffmpeg` loses video and nothing else.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::timing::FrameDurations;
use crate::{Container, QuarterTurns, VideoError, VideoFrame, VideoRequest, fit_within};

const WHAT_IS_MISSING: &str = "ffmpeg and ffprobe installed and on the PATH";
/// Nothing shows frames faster than this, so nothing is decoded faster.
const MAX_FRAMES_PER_SECOND: u64 = 60;
const FALLBACK_FRAME_US: u64 = 33_333;
const DECODE_THREADS: &str = "2";
/// How long a network read may stall before `ffmpeg` gives the stream up.
const STREAM_STALL_US: &str = "5000000";
/// The header `ffmpeg` writes ahead of each frame is seven short lines.
const HEADER_LINES: usize = 16;
const HEADER_LINE_BYTES: u64 = 64;
/// How long a process that has closed its pipe gets to exit by itself.
const EXIT_GRACE: Duration = Duration::from_secs(2);
const EXIT_POLL: Duration = Duration::from_millis(2);
/// How much of what `ffmpeg` said last is kept to explain a failure.
const LOG_TAIL_LINES: usize = 6;
const LOG_LINE_BYTES: usize = 240;

/// The two programs a decoder runs.
#[derive(Debug, Clone, Copy)]
struct Programs<'a> {
    decode: &'a OsStr,
    probe: &'a OsStr,
}

impl Programs<'static> {
    fn installed() -> Self {
        Self {
            decode: OsStr::new("ffmpeg"),
            probe: OsStr::new("ffprobe"),
        }
    }
}

#[derive(Debug, Clone)]
enum Input {
    File(PathBuf),
    Stream(String),
}

pub(crate) struct Decoder {
    input: Input,
    request: VideoRequest,
    run_us: Option<u64>,
    rate: Option<(u64, u64)>,
    /// The filter chain: frame rate and, when the picture is too large, size.
    filters: String,
    running: Option<Running>,
    stop: StopHandle,
}

impl Decoder {
    pub(crate) fn open(path: &Path, request: &VideoRequest) -> Result<Self, VideoError> {
        Self::open_with(Programs::installed(), path, request)
    }

    fn open_with(
        programs: Programs<'_>,
        path: &Path,
        request: &VideoRequest,
    ) -> Result<Self, VideoError> {
        // Read here so a missing file is told apart from a file the
        // decoder turns down.
        std::fs::File::open(path)
            .map_err(|error| VideoError::Decode(format!("{}: {error}", path.display())))?;
        let probed = probe(programs.probe, path, request.container)?;

        let (wide, tall) = probed.shown_size();
        let fitted = fit_within(wide, tall, request.max_width, request.max_height);
        let mut filters = format!("fps={}/{}", probed.rate.0, probed.rate.1);
        if fitted != (wide, tall) {
            filters.push_str(&format!(",scale={}:{}", fitted.0, fitted.1));
        }

        let mut decoder = Self {
            input: Input::File(path.to_path_buf()),
            request: *request,
            run_us: probed.run_us,
            rate: Some(probed.rate),
            filters,
            running: None,
            stop: StopHandle::default(),
        };
        decoder.start(programs)?;
        Ok(decoder)
    }

    pub(crate) fn open_stream(url: &str, request: &VideoRequest) -> Result<Self, VideoError> {
        // A stream's size is not known until it plays, so the size cap is
        // left to the filter.
        let filters = format!(
            "scale=w='min(iw,{})':h='min(ih,{})':force_original_aspect_ratio=decrease",
            request.max_width.max(1),
            request.max_height.max(1)
        );
        let mut decoder = Self {
            input: Input::Stream(url.to_owned()),
            request: *request,
            run_us: None,
            rate: None,
            filters,
            running: None,
            stop: StopHandle::default(),
        };
        decoder.start(Programs::installed())?;
        Ok(decoder)
    }

    pub(crate) fn duration_us(&self) -> Option<u64> {
        self.run_us
    }

    pub(crate) fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    pub(crate) fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError> {
        let Some(running) = self.running.as_mut() else {
            return Ok(None);
        };
        let limit = (
            self.request.max_width.max(1),
            self.request.max_height.max(1),
        );
        match running.read_frame(self.rate, limit) {
            Ok(Some(frame)) => Ok(Some(frame)),
            Ok(None) => match self.running.take() {
                Some(running) => running.finish().map(|()| None),
                None => Ok(None),
            },
            Err(error) => Err(match self.running.take() {
                Some(running) => running.fail(error),
                None => error,
            }),
        }
    }

    pub(crate) fn rewind(&mut self) -> Result<(), VideoError> {
        if matches!(self.input, Input::Stream(_)) {
            return Err(VideoError::Unsupported(
                "rewinding a live stream".to_owned(),
            ));
        }
        self.running = None;
        self.start(Programs::installed())
    }

    fn start(&mut self, programs: Programs<'_>) -> Result<(), VideoError> {
        let mut command = Command::new(programs.decode);
        command.args(["-nostdin", "-hide_banner", "-v", "error"]);
        // Two decoding threads keep up with anything shown in real time. A
        // thread per core holds a frame per thread before the first comes
        // out, and more than twice the memory.
        command.args(["-threads", DECODE_THREADS]);
        // `ffmpeg` would fetch through the proxy this names, past the check
        // made on the stream's own host.
        command.env_remove("http_proxy");
        match &self.input {
            Input::File(path) => {
                command
                    .args(["-protocol_whitelist", "file"])
                    .args(["-f", demuxer(self.request.container)])
                    .arg("-i")
                    .arg(path);
            }
            Input::Stream(url) => {
                let transport = StreamTransport::of(url);
                command.args(["-protocol_whitelist", transport.protocols]);
                if transport.stall_timeout {
                    command.args(["-rw_timeout", STREAM_STALL_US]);
                }
                command.arg("-i").arg(url);
            }
        }
        command
            .args(["-map", "0:v:0", "-an", "-sn", "-dn"])
            .args(["-filter_threads", "1", "-vf", &self.filters])
            .args(["-c:v", "pam", "-pix_fmt", "rgba", "-f", "image2pipe", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let running = Running::spawn(command)?;
        self.stop.watch(&running.child);
        self.running = Some(running);
        Ok(())
    }
}

fn demuxer(container: Container) -> &'static str {
    match container {
        Container::Mp4 => "mov",
        Container::WebM => "matroska",
    }
}

/// How `ffmpeg` is told to fetch a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StreamTransport {
    /// What the stream may be fetched over. Never `file`: a playlist must
    /// not be able to name something on this machine.
    protocols: &'static str,
    /// Whether `-rw_timeout` applies. RTSP is a demuxer with sockets of its
    /// own: it refuses that option outright, and its own socket timeout
    /// changed name and meaning between ffmpeg 4 and 5, so it gets none.
    stall_timeout: bool,
}

impl StreamTransport {
    fn of(url: &str) -> Self {
        let scheme = url.split(':').next().unwrap_or_default();
        if scheme.eq_ignore_ascii_case("rtsp") {
            Self {
                protocols: "rtsp,rtp,udp,tcp",
                stall_timeout: false,
            }
        } else if scheme.eq_ignore_ascii_case("rtmp") {
            Self {
                protocols: "rtmp,tcp",
                stall_timeout: true,
            }
        } else {
            Self {
                protocols: "http,https,tcp,tls,crypto",
                stall_timeout: true,
            }
        }
    }
}

/// Stops a decoder from another thread: a read that is waiting on a quiet
/// stream ends at once.
#[derive(Debug, Clone, Default)]
pub(crate) struct StopHandle {
    child: Arc<Mutex<Option<SharedChild>>>,
}

type SharedChild = Arc<Mutex<Child>>;

impl StopHandle {
    fn watch(&self, child: &SharedChild) {
        *lock(&self.child) = Some(Arc::clone(child));
    }

    pub(crate) fn stop(&self) {
        if let Some(child) = lock(&self.child).as_ref() {
            let _ = lock(child).kill();
        }
    }
}

/// A poisoned lock still guards a process that has to be reaped.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Running {
    child: SharedChild,
    frames: BufReader<ChildStdout>,
    durations: FrameDurations,
    log: Arc<Mutex<VecDeque<String>>>,
    log_reader: Option<JoinHandle<()>>,
}

impl Running {
    fn spawn(mut command: Command) -> Result<Self, VideoError> {
        let mut child = command.spawn().map_err(|error| spawn_error(&error))?;
        let (Some(frames), Some(said)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(VideoError::Decode(
                "the decoder started without its pipes".to_owned(),
            ));
        };
        let log = Arc::new(Mutex::new(VecDeque::new()));
        let kept = Arc::clone(&log);
        // Read to the end so a decoder with a lot to say never waits on a
        // full pipe.
        let log_reader = thread::Builder::new()
            .name("hypercolor-video-log".to_owned())
            .spawn(move || keep_tail(said, &kept))
            .ok();
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            frames: BufReader::new(frames),
            durations: FrameDurations::default(),
            log,
            log_reader,
        })
    }

    /// The next frame, or `None` when the process has written its last.
    fn read_frame(
        &mut self,
        rate: Option<(u64, u64)>,
        limit: (u32, u32),
    ) -> Result<Option<VideoFrame>, VideoError> {
        let Some((width, height)) = read_header(&mut self.frames, limit)? else {
            return Ok(None);
        };
        let bytes = u64::from(width) * u64::from(height) * 4;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(usize::try_from(bytes).map_err(|_| cut_short())?)
            .map_err(|_| VideoError::Decode("a frame is too large to hold".to_owned()))?;
        let read = (&mut self.frames)
            .take(bytes)
            .read_to_end(&mut rgba)
            .map_err(|error| VideoError::Decode(error.to_string()))?;
        if read as u64 != bytes {
            return Err(cut_short());
        }
        let frame_us = rate.map_or(FALLBACK_FRAME_US, |(frames, seconds)| {
            self.durations.next_us(seconds, frames)
        });
        VideoFrame::from_rgba(width, height, rgba, frame_us)
            .map(Some)
            .ok_or_else(cut_short)
    }

    /// Reap a process that has closed its pipe, and say whether it ended
    /// well.
    fn finish(mut self) -> Result<(), VideoError> {
        let status = self.reap();
        self.join_log();
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => {
                Err(VideoError::Decode(self.last_words().unwrap_or_else(|| {
                    format!("the decoder stopped with {status}")
                })))
            }
            Err(error) => Err(VideoError::Decode(error.to_string())),
        }
    }

    /// Stop a process whose output could not be read. It may still be
    /// writing to a pipe nobody reads, so it is never waited for alive. The
    /// reason is what it said last, or else what went wrong with the read.
    fn fail(mut self, error: VideoError) -> VideoError {
        self.kill();
        self.join_log();
        self.last_words().map_or(error, VideoError::Decode)
    }

    /// Wait without holding the lock across the wait, so a stop from
    /// another thread always gets through. A process that closed its pipe
    /// and then stays is killed.
    fn reap(&self) -> io::Result<ExitStatus> {
        let deadline = Instant::now() + EXIT_GRACE;
        loop {
            {
                let mut child = lock(&self.child);
                if let Some(status) = child.try_wait()? {
                    return Ok(status);
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    return child.wait();
                }
            }
            thread::sleep(EXIT_POLL);
        }
    }

    fn kill(&self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }

    fn join_log(&mut self) {
        if let Some(reader) = self.log_reader.take() {
            let _ = reader.join();
        }
    }

    fn last_words(&self) -> Option<String> {
        let lines = lock(&self.log);
        (!lines.is_empty()).then(|| lines.iter().cloned().collect::<Vec<_>>().join("; "))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
        self.join_log();
    }
}

fn spawn_error(error: &io::Error) -> VideoError {
    // A program that is there but may not be run is as absent as one that
    // is not there.
    if matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::PermissionDenied
    ) {
        VideoError::DecoderMissing(WHAT_IS_MISSING.to_owned())
    } else {
        VideoError::Decode(format!("the decoder did not start: {error}"))
    }
}

fn cut_short() -> VideoError {
    VideoError::Decode("the decoder stopped part way through a frame".to_owned())
}

fn keep_tail(said: impl Read, kept: &Mutex<VecDeque<String>>) {
    let mut lines = BufReader::new(said);
    let mut line = Vec::new();
    loop {
        line.clear();
        // A line with no end in sight is cut, never grown.
        let read = (&mut lines)
            .take(LOG_LINE_BYTES as u64)
            .read_until(b'\n', &mut line);
        match read {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let mut kept = lock(kept);
        if kept.len() == LOG_TAIL_LINES {
            kept.pop_front();
        }
        kept.push_back(text.to_owned());
    }
}

/// Read the header ahead of a frame: `WIDTH` and `HEIGHT` among a few
/// lines that end with `ENDHDR`. `None` when the pipe closed between
/// frames. A frame larger than `limit`, the size that was asked for, is
/// refused before anything is set aside to hold it.
fn read_header(
    frames: &mut impl BufRead,
    limit: (u32, u32),
) -> Result<Option<(u32, u32)>, VideoError> {
    let (mut width, mut height, mut depth) = (None, None, None);
    let mut line = Vec::new();
    for index in 0..HEADER_LINES {
        line.clear();
        let read = (&mut *frames)
            .take(HEADER_LINE_BYTES)
            .read_until(b'\n', &mut line)
            .map_err(|error| VideoError::Decode(error.to_string()))?;
        if read == 0 {
            return if index == 0 {
                Ok(None)
            } else {
                Err(cut_short())
            };
        }
        let text = std::str::from_utf8(&line).map_err(|_| unexpected_header())?;
        let mut words = text.split_ascii_whitespace();
        match (words.next(), words.next()) {
            (Some("P7"), None) if index == 0 => {}
            (Some("ENDHDR"), None) => {
                return match (width, height, depth) {
                    (Some(width), Some(height), Some(4)) if width > 0 && height > 0 => {
                        if width > limit.0 || height > limit.1 {
                            return Err(VideoError::Decode(format!(
                                "the decoder wrote a {width}x{height} frame, larger than the \
                                 {}x{} asked for",
                                limit.0, limit.1
                            )));
                        }
                        Ok(Some((width, height)))
                    }
                    _ => Err(unexpected_header()),
                };
            }
            (Some("WIDTH"), Some(value)) => width = value.parse::<u32>().ok(),
            (Some("HEIGHT"), Some(value)) => height = value.parse::<u32>().ok(),
            (Some("DEPTH"), Some(value)) => depth = value.parse::<u32>().ok(),
            (Some(_), _) if index > 0 => {}
            _ => return Err(unexpected_header()),
        }
    }
    Err(unexpected_header())
}

fn unexpected_header() -> VideoError {
    VideoError::Decode("the decoder wrote something that is not a frame".to_owned())
}

/// What `ffprobe` says about a file's first video stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Probed {
    width: u32,
    height: u32,
    turns: QuarterTurns,
    /// Frames per second as a fraction, already held to the most that is
    /// shown.
    rate: (u64, u64),
    run_us: Option<u64>,
}

impl Probed {
    /// The size once `ffmpeg` has turned the picture for display.
    fn shown_size(&self) -> (u32, u32) {
        match self.turns {
            QuarterTurns::Zero | QuarterTurns::Two => (self.width, self.height),
            QuarterTurns::One | QuarterTurns::Three => (self.height, self.width),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ProbeReport {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    #[serde(default)]
    format: ProbeFormat,
}

#[derive(Debug, Default, Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    side_data_list: Vec<ProbeSideData>,
}

#[derive(Debug, Deserialize)]
struct ProbeSideData {
    rotation: Option<f64>,
}

fn probe(program: &OsStr, path: &Path, container: Container) -> Result<Probed, VideoError> {
    let output = Command::new(program)
        .args(["-v", "error", "-protocol_whitelist", "file"])
        .args(["-f", demuxer(container)])
        .args(["-select_streams", "v:0"])
        .args([
            "-show_entries",
            "stream=width,height,avg_frame_rate,r_frame_rate,duration\
             :stream_side_data=rotation:format=duration",
        ])
        .args(["-of", "json", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| spawn_error(&error))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.lines().map(str::trim).rfind(|line| !line.is_empty());
        return Err(VideoError::Decode(said.map_or_else(
            || format!("the file could not be read as video ({})", output.status),
            |line| line.chars().take(LOG_LINE_BYTES).collect(),
        )));
    }
    read_probe(&output.stdout)
}

fn read_probe(report: &[u8]) -> Result<Probed, VideoError> {
    let report: ProbeReport = serde_json::from_slice(report)
        .map_err(|error| VideoError::Decode(format!("unreadable probe report: {error}")))?;
    let stream = report
        .streams
        .first()
        .ok_or_else(|| VideoError::Decode("the file holds no video".to_owned()))?;
    let rate = [&stream.avg_frame_rate, &stream.r_frame_rate]
        .into_iter()
        .find_map(|rate| frame_rate(rate.as_deref()?))
        .unwrap_or((30, 1));
    let run_us = [&stream.duration, &report.format.duration]
        .into_iter()
        .find_map(|seconds| seconds_to_us(seconds.as_deref()?));
    // The report counts the turn counter-clockwise.
    let turned = stream
        .side_data_list
        .iter()
        .find_map(|side_data| side_data.rotation)
        .unwrap_or(0.0);
    Ok(Probed {
        width: stream.width,
        height: stream.height,
        turns: QuarterTurns::from_clockwise_degrees(-(turned.round() as i32)),
        rate: hold_rate(rate),
        run_us,
    })
}

/// A rate written `30000/1001`. `None` for the `0/0` of a stream that does
/// not say.
fn frame_rate(text: &str) -> Option<(u64, u64)> {
    let (frames, seconds) = text.split_once('/')?;
    let (frames, seconds) = (frames.parse::<u64>().ok()?, seconds.parse::<u64>().ok()?);
    (frames > 0 && seconds > 0).then_some((frames, seconds))
}

fn hold_rate(rate: (u64, u64)) -> (u64, u64) {
    if rate.0 > MAX_FRAMES_PER_SECOND.saturating_mul(rate.1) {
        (MAX_FRAMES_PER_SECOND, 1)
    } else {
        rate
    }
}

fn seconds_to_us(text: &str) -> Option<u64> {
    let seconds = text.parse::<f64>().ok()?;
    (seconds.is_finite() && seconds > 0.0).then(|| (seconds * 1_000_000.0).round() as u64)
}

#[cfg(test)]
mod tests;
