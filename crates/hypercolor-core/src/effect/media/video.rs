//! Video files and live streams, decoded by what the platform ships.

use std::path::Path;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use hypercolor_types::canvas::Canvas;
use hypercolor_video_decode::{
    Container, StopHandle, VideoDecoder, VideoError, VideoFrame, VideoRequest,
};
use hypercolor_worker_retention::{retain_worker, spawn_worker};

use super::MediaProducerError;
use super::source::{DecodedMediaFrame, FrameSource, MediaInput, RunSize};
use crate::asset::library::{StreamUrlPolicy, stream_url_from_bytes_with_policy};

/// Neither side of a decoded frame passes this. Anything larger is scaled
/// down by the decoder, where it costs least.
const VIDEO_MAX_SIDE: u32 = 1_920;
const LIVE_STREAM_SHUTDOWN_POLL: Duration = Duration::from_millis(100);
const LIVE_STREAM_RECONNECT_BACKOFF_MS: [u64; 5] = [1_000, 2_000, 5_000, 10_000, 30_000];

fn request(container: Container) -> VideoRequest {
    VideoRequest {
        container,
        max_width: VIDEO_MAX_SIDE,
        max_height: VIDEO_MAX_SIDE,
    }
}

fn decoded(frame: VideoFrame) -> Result<DecodedMediaFrame, MediaProducerError> {
    let (width, height, duration_us) = (frame.width, frame.height, frame.duration_us);
    let canvas = Canvas::try_from_vec(frame.rgba, width, height)
        .map_err(|_| MediaProducerError::EmptyFrame { width, height })?;
    Ok(DecodedMediaFrame {
        canvas,
        duration_us,
    })
}

/// A video file, decoded a frame at a time from its start.
pub(super) struct VideoSource {
    decoder: VideoDecoder,
    /// The first frame, pulled early to learn what the file decodes to.
    first: Option<DecodedMediaFrame>,
    run_size: Option<RunSize>,
}

impl VideoSource {
    pub(super) fn open(path: &Path, container: Container) -> Result<Self, MediaProducerError> {
        let mut decoder = VideoDecoder::open(path, &request(container))?;
        let first = decoder.next_frame()?.map(decoded).transpose()?;
        // An estimate from the first frame. A file that does not say how
        // long it runs is streamed.
        let run_size = first.as_ref().and_then(|frame| {
            let frames = decoder.duration_us()?.div_ceil(frame.duration_us.max(1));
            Some(RunSize {
                bytes: frame.byte_len().saturating_mul(frames),
                frames,
            })
        });
        Ok(Self {
            decoder,
            first,
            run_size,
        })
    }
}

impl FrameSource for VideoSource {
    fn delay_unit_us(&self) -> u64 {
        1
    }

    fn run_size(&self) -> Option<RunSize> {
        self.run_size
    }

    fn next_frame(&mut self) -> Result<Option<DecodedMediaFrame>, MediaProducerError> {
        match self.first.take() {
            Some(frame) => Ok(Some(frame)),
            None => self.decoder.next_frame()?.map(decoded).transpose(),
        }
    }

    fn rewind(&mut self) -> Result<(), MediaProducerError> {
        self.first = None;
        Ok(self.decoder.rewind()?)
    }
}

/// The newest frame of a live stream, kept current by a worker that
/// reconnects when the stream drops.
#[derive(Debug, Clone)]
pub(super) struct LiveStreamProducer {
    inner: Arc<LiveStreamInner>,
}

#[derive(Debug)]
struct LiveStreamInner {
    shared: Arc<LiveStreamShared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Debug, Default)]
struct LiveStreamShared {
    state: Mutex<LiveStreamState>,
    shutdown: AtomicBool,
}

#[derive(Debug, Default)]
struct LiveStreamState {
    latest_frame: Option<DecodedMediaFrame>,
    frames_seen: usize,
    last_error: Option<String>,
    /// Ends the wait of the decoder now reading the stream.
    stop: Option<StopHandle>,
}

impl LiveStreamShared {
    fn state(&self) -> std::sync::MutexGuard<'_, LiveStreamState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_shut_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    fn fail(&self, reason: impl Into<String>) {
        self.state().last_error = Some(reason.into());
    }
}

impl LiveStreamProducer {
    /// Start playing the stream a stream URL asset names. The asset is
    /// read and its host looked up on the worker, so this answers at once.
    pub(super) fn spawn(asset: MediaInput, policy: StreamUrlPolicy) -> Self {
        let shared = Arc::new(LiveStreamShared::default());
        let worker_shared = Arc::clone(&shared);
        let worker = spawn_worker(
            thread::Builder::new().name("hypercolor-media-stream".to_owned()),
            move || {
                let url = asset.bytes().and_then(|asset| {
                    stream_url_from_bytes_with_policy(&asset, &policy)
                        .ok_or(MediaProducerError::InvalidStreamUrl)
                });
                match url {
                    Ok(url) => play_live_stream(&url, &worker_shared),
                    Err(error) => worker_shared.fail(error.to_string()),
                }
            },
        );
        let worker = match worker {
            Ok(worker) => Some(worker),
            Err(error) => {
                shared.fail(MediaProducerError::Worker(error.to_string()).to_string());
                None
            }
        };
        Self {
            inner: Arc::new(LiveStreamInner {
                shared,
                worker: Mutex::new(worker),
            }),
        }
    }

    pub(super) fn latest_frame(&self) -> Option<Canvas> {
        self.inner
            .shared
            .state()
            .latest_frame
            .as_ref()
            .map(|frame| frame.canvas.clone())
    }

    pub(super) fn frame_count(&self) -> usize {
        self.inner.shared.state().frames_seen
    }

    pub(super) fn has_frame(&self) -> bool {
        self.inner.shared.state().latest_frame.is_some()
    }

    pub(super) fn last_error(&self) -> Option<String> {
        self.inner.shared.state().last_error.clone()
    }
}

impl Drop for LiveStreamInner {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Relaxed);
        if let Some(stop) = self.shared.state().stop.take() {
            stop.stop();
        }
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // The worker winds down on its own time; whoever drops a producer
        // does not wait for it.
        if let Some(worker) = worker {
            retain_worker(worker, "live media stream worker");
        }
    }
}

fn play_live_stream(url: &str, shared: &LiveStreamShared) {
    let mut backoff = LiveStreamBackoff::default();
    while !shared.is_shut_down() {
        let frames_before = shared.state().frames_seen;
        let ended = pump_live_stream(url, shared);
        shared.state().stop = None;
        let reason = match ended {
            Ok(LiveStreamEnd::ShutDown) => return,
            Ok(LiveStreamEnd::Ended) => "live stream ended".to_owned(),
            // No amount of reconnecting installs a decoder.
            Err(error @ (VideoError::DecoderMissing(_) | VideoError::Unsupported(_))) => {
                shared.fail(error.to_string());
                return;
            }
            Err(error) => error.to_string(),
        };
        if shared.is_shut_down() {
            return;
        }
        tracing::warn!(%url, %reason, "live media stream reconnecting");
        shared.fail(reason);
        if shared.state().frames_seen > frames_before {
            backoff = LiveStreamBackoff::default();
        }
        if sleep_live_stream_backoff(backoff.next_delay(), shared) {
            return;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveStreamEnd {
    ShutDown,
    Ended,
}

/// Read the stream until it ends, fails, or the producer is dropped.
fn pump_live_stream(url: &str, shared: &LiveStreamShared) -> Result<LiveStreamEnd, VideoError> {
    // The container is whatever the stream turns out to be; only a file
    // is told what it holds.
    let mut decoder = VideoDecoder::open_stream(url, &request(Container::Mp4))?;
    shared.state().stop = Some(decoder.stop_handle());
    // A drop that came before the handle was there to stop.
    while !shared.is_shut_down() {
        let Some(frame) = decoder.next_frame()? else {
            return Ok(LiveStreamEnd::Ended);
        };
        // A frame the canvas cannot hold is skipped, not fatal.
        if let Ok(frame) = decoded(frame) {
            let mut state = shared.state();
            state.latest_frame = Some(frame);
            state.frames_seen = state.frames_seen.saturating_add(1);
            state.last_error = None;
        }
    }
    Ok(LiveStreamEnd::ShutDown)
}

/// Wait out `delay`. `true` when the producer was dropped meanwhile.
fn sleep_live_stream_backoff(delay: Duration, shared: &LiveStreamShared) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if shared.is_shut_down() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        thread::sleep((deadline - now).min(LIVE_STREAM_SHUTDOWN_POLL));
    }
}

#[derive(Debug, Default)]
struct LiveStreamBackoff {
    failures: usize,
}

impl LiveStreamBackoff {
    fn next_delay(&mut self) -> Duration {
        let index = self
            .failures
            .min(LIVE_STREAM_RECONNECT_BACKOFF_MS.len().saturating_sub(1));
        self.failures = self.failures.saturating_add(1);
        Duration::from_millis(LIVE_STREAM_RECONNECT_BACKOFF_MS[index])
    }
}
