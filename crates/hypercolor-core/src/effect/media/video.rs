//! Video files and live streams, decoded through GStreamer.

use std::path::Path;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use hypercolor_types::canvas::Canvas;

use super::MediaProducerError;
use super::source::{DEFAULT_FRAME_DURATION_US, DecodedMediaFrame, FrameSource, RunSize};

const GST_FRAME_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(5);
const LIVE_STREAM_FRAME_TIMEOUT: gst::ClockTime = gst::ClockTime::from_mseconds(250);
const LIVE_STREAM_STALL_TIMEOUT: Duration = Duration::from_secs(5);
const LIVE_STREAM_SHUTDOWN_POLL: Duration = Duration::from_millis(100);
const LIVE_STREAM_RECONNECT_BACKOFF_MS: [u64; 5] = [1_000, 2_000, 5_000, 10_000, 30_000];
/// Decoded frames the sink holds before the decoder waits for the reader.
const VIDEO_SINK_QUEUE_FRAMES: u32 = 2;

/// A video file, decoded a frame at a time from its start.
pub(super) struct VideoSource {
    uri: String,
    video: RgbaVideoPipeline,
    /// The first frame, pulled early to learn what the file decodes to.
    first: Option<DecodedMediaFrame>,
    run_size: Option<RunSize>,
}

impl VideoSource {
    pub(super) fn open(path: &Path) -> Result<Self, MediaProducerError> {
        ensure_gstreamer()?;
        let uri = gst::glib::filename_to_uri(path, None)
            .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?
            .to_string();
        let video = RgbaVideoPipeline::play(&uri)?;
        let first = video.pull_frame()?;
        // An estimate from the first frame. A file that does not say how
        // long it runs is streamed.
        let run_size = first.as_ref().and_then(|frame| {
            let run = video.pipeline.query_duration::<gst::ClockTime>()?;
            let frames = clock_time_to_us(run).div_ceil(frame.duration_us.max(1));
            Some(RunSize {
                bytes: frame.byte_len().saturating_mul(frames),
                frames,
            })
        });
        Ok(Self {
            uri,
            video,
            first,
            run_size,
        })
    }
}

impl FrameSource for VideoSource {
    fn run_size(&self) -> Option<RunSize> {
        self.run_size
    }

    fn next_frame(&mut self) -> Result<Option<DecodedMediaFrame>, MediaProducerError> {
        match self.first.take() {
            Some(frame) => Ok(Some(frame)),
            None => self.video.pull_frame(),
        }
    }

    fn rewind(&mut self) -> Result<(), MediaProducerError> {
        self.first = None;
        // Nothing reads the bus while frames arrive, and every pass leaves
        // messages on it.
        if let Some(bus) = self.video.pipeline.bus() {
            while bus.pop().is_some() {}
        }
        // Seeking keeps the decoder and its buffers. A file that cannot
        // seek is opened again.
        let seek = gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT;
        if self
            .video
            .pipeline
            .seek_simple(seek, gst::ClockTime::ZERO)
            .is_err()
        {
            self.video = RgbaVideoPipeline::play(&self.uri)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(super) struct LiveStreamProducer {
    inner: Arc<LiveStreamInner>,
}

#[derive(Debug)]
struct LiveStreamInner {
    state: Arc<Mutex<LiveStreamState>>,
    shutdown: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Debug, Default)]
struct LiveStreamState {
    latest_frame: Option<DecodedMediaFrame>,
    frames_seen: usize,
    last_error: Option<String>,
}

impl LiveStreamProducer {
    pub(super) fn spawn(uri: String) -> Result<Self, MediaProducerError> {
        let state = Arc::new(Mutex::new(LiveStreamState::default()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_state = Arc::clone(&state);
        let worker_shutdown = Arc::clone(&shutdown);
        let worker = thread::Builder::new()
            .name("hypercolor-media-stream".to_owned())
            .spawn(move || run_live_stream_worker(uri, worker_state, worker_shutdown))
            .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;

        Ok(Self {
            inner: Arc::new(LiveStreamInner {
                state,
                shutdown,
                worker: Mutex::new(Some(worker)),
            }),
        })
    }

    pub(super) fn latest_frame(&self) -> Option<Canvas> {
        self.inner.state.lock().ok().and_then(|state| {
            state
                .latest_frame
                .as_ref()
                .map(|frame| frame.canvas.clone())
        })
    }

    pub(super) fn frame_count(&self) -> usize {
        self.inner.state.lock().map_or(0, |state| state.frames_seen)
    }

    pub(super) fn has_frame(&self) -> bool {
        self.inner
            .state
            .lock()
            .is_ok_and(|state| state.latest_frame.is_some())
    }

    pub(super) fn last_error(&self) -> Option<String> {
        self.inner
            .state
            .lock()
            .ok()
            .and_then(|state| state.last_error.clone())
    }
}

impl Drop for LiveStreamInner {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Ok(mut worker) = self.worker.lock()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
    }
}

fn ensure_gstreamer() -> Result<(), MediaProducerError> {
    static GST_INIT: OnceLock<Result<(), String>> = OnceLock::new();
    GST_INIT
        .get_or_init(|| gst::init().map_err(|error| error.to_string()))
        .clone()
        .map_err(MediaProducerError::VideoDecode)
}

struct RgbaVideoPipeline {
    pipeline: gst::Pipeline,
    sink: gst_app::AppSink,
}

impl RgbaVideoPipeline {
    /// Build the pipeline for `uri` and start it decoding.
    fn play(uri: &str) -> Result<Self, MediaProducerError> {
        let video = build_rgba_video_pipeline(uri)?;
        video
            .pipeline
            .set_state(gst::State::Playing)
            .map_err(|error| MediaProducerError::VideoDecode(format!("{error:?}")))?;
        Ok(video)
    }

    /// The next decoded frame, or `None` at the end of the file.
    fn pull_frame(&self) -> Result<Option<DecodedMediaFrame>, MediaProducerError> {
        if let Some(sample) = self.sink.try_pull_sample(GST_FRAME_TIMEOUT) {
            return decoded_frame_from_sample(&sample).map(Some);
        }
        if self.sink.is_eos() {
            return Ok(None);
        }
        Err(MediaProducerError::VideoDecode(
            pipeline_error(&self.pipeline)
                .unwrap_or_else(|| "timed out waiting for a decoded frame".to_owned()),
        ))
    }
}

impl Drop for RgbaVideoPipeline {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn build_rgba_video_pipeline(uri: &str) -> Result<RgbaVideoPipeline, MediaProducerError> {
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGBA")
        .build();
    let pipeline = gst::Pipeline::new();
    let source = make_gst_element("uridecodebin")?;
    source.set_property("uri", uri);
    let convert = make_gst_element("videoconvert")?;
    let capsfilter = make_gst_element("capsfilter")?;
    capsfilter.set_property("caps", &caps);
    let sink = gst_app::AppSink::builder()
        .caps(&caps)
        .sync(false)
        .async_(false)
        .max_buffers(VIDEO_SINK_QUEUE_FRAMES)
        .enable_last_sample(false)
        .wait_on_eos(false)
        .build();
    let sink_element = sink.upcast_ref::<gst::Element>();

    pipeline
        .add_many([&source, &convert, &capsfilter, sink_element])
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;
    gst::Element::link_many([&convert, &capsfilter, sink_element])
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;
    link_uridecodebin_to_convert(&source, &convert)?;

    Ok(RgbaVideoPipeline { pipeline, sink })
}

fn make_gst_element(factory_name: &str) -> Result<gst::Element, MediaProducerError> {
    gst::ElementFactory::make(factory_name)
        .build()
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))
}

fn link_uridecodebin_to_convert(
    source: &gst::Element,
    convert: &gst::Element,
) -> Result<(), MediaProducerError> {
    let convert_sink_pad = convert
        .static_pad("sink")
        .ok_or_else(|| MediaProducerError::VideoDecode("videoconvert has no sink pad".into()))?;
    source.connect_pad_added(move |_source, src_pad| {
        if convert_sink_pad.is_linked() {
            return;
        }
        let Some(caps) = src_pad.current_caps() else {
            return;
        };
        let Some(structure) = caps.structure(0) else {
            return;
        };
        if !structure.name().starts_with("video/") {
            return;
        }
        let _ = src_pad.link(&convert_sink_pad);
    });
    Ok(())
}

fn run_live_stream_worker(
    uri: String,
    state: Arc<Mutex<LiveStreamState>>,
    shutdown: Arc<AtomicBool>,
) {
    if let Err(error) = ensure_gstreamer() {
        record_live_stream_error(&state, error.to_string());
        return;
    }
    let mut backoff = LiveStreamBackoff::default();
    while !shutdown.load(Ordering::Relaxed) {
        let frames_before = live_stream_frames_seen(&state);
        match pump_live_stream_once(&uri, &state, &shutdown) {
            Ok(LiveStreamPumpExit::Shutdown) => break,
            Ok(LiveStreamPumpExit::Retry) => {
                backoff.reset_if_frames_advanced(frames_before, &state);
                record_live_stream_error(&state, "live stream ended");
                if sleep_live_stream_backoff(backoff.next_delay(), &shutdown) {
                    break;
                }
            }
            Err(error) => {
                backoff.reset_if_frames_advanced(frames_before, &state);
                record_live_stream_error(&state, error.to_string());
                tracing::warn!(%uri, %error, "live media stream reconnecting");
                if sleep_live_stream_backoff(backoff.next_delay(), &shutdown) {
                    break;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveStreamPumpExit {
    Shutdown,
    Retry,
}

fn pump_live_stream_once(
    uri: &str,
    state: &Arc<Mutex<LiveStreamState>>,
    shutdown: &AtomicBool,
) -> Result<LiveStreamPumpExit, MediaProducerError> {
    let video = RgbaVideoPipeline::play(uri)?;
    pump_live_stream_samples(&video.pipeline, &video.sink, state, shutdown)
}

fn pump_live_stream_samples(
    pipeline: &gst::Pipeline,
    sink: &gst_app::AppSink,
    state: &Arc<Mutex<LiveStreamState>>,
    shutdown: &AtomicBool,
) -> Result<LiveStreamPumpExit, MediaProducerError> {
    let mut last_sample_at = Instant::now();
    loop {
        if shutdown.load(Ordering::Relaxed) {
            return Ok(LiveStreamPumpExit::Shutdown);
        }
        if let Some(sample) = sink.try_pull_sample(LIVE_STREAM_FRAME_TIMEOUT) {
            record_live_stream_frame(state, decoded_frame_from_sample(&sample)?);
            last_sample_at = Instant::now();
            continue;
        }
        if sink.is_eos() {
            return Ok(LiveStreamPumpExit::Retry);
        }
        if let Some(error) = pipeline_error(pipeline) {
            return Err(MediaProducerError::VideoDecode(error));
        }
        if last_sample_at.elapsed() >= LIVE_STREAM_STALL_TIMEOUT {
            return Err(MediaProducerError::VideoDecode(
                "timed out waiting for a live stream frame".to_owned(),
            ));
        }
    }
}

fn record_live_stream_frame(state: &Arc<Mutex<LiveStreamState>>, frame: DecodedMediaFrame) {
    if let Ok(mut state) = state.lock() {
        state.latest_frame = Some(frame);
        state.frames_seen = state.frames_seen.saturating_add(1);
        state.last_error = None;
    }
}

fn record_live_stream_error(state: &Arc<Mutex<LiveStreamState>>, reason: impl Into<String>) {
    if let Ok(mut state) = state.lock() {
        state.last_error = Some(reason.into());
    }
}

fn live_stream_frames_seen(state: &Arc<Mutex<LiveStreamState>>) -> usize {
    state.lock().map_or(0, |state| state.frames_seen)
}

fn sleep_live_stream_backoff(delay: Duration, shutdown: &AtomicBool) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if shutdown.load(Ordering::Relaxed) {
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
    fn reset_if_frames_advanced(
        &mut self,
        frames_before: usize,
        state: &Arc<Mutex<LiveStreamState>>,
    ) {
        if live_stream_frames_seen(state) > frames_before {
            self.failures = 0;
        }
    }

    fn next_delay(&mut self) -> Duration {
        let index = self
            .failures
            .min(LIVE_STREAM_RECONNECT_BACKOFF_MS.len().saturating_sub(1));
        self.failures = self.failures.saturating_add(1);
        Duration::from_millis(LIVE_STREAM_RECONNECT_BACKOFF_MS[index])
    }
}

fn pipeline_error(pipeline: &gst::Pipeline) -> Option<String> {
    let bus = pipeline.bus()?;
    while let Some(message) = bus.timed_pop(gst::ClockTime::ZERO) {
        if let gst::MessageView::Error(error) = message.view() {
            return Some(error.error().to_string());
        }
    }
    None
}

fn decoded_frame_from_sample(
    sample: &gst::Sample,
) -> Result<DecodedMediaFrame, MediaProducerError> {
    let caps = sample
        .caps()
        .ok_or_else(|| MediaProducerError::VideoDecode("decoded sample has no caps".into()))?;
    let info = gst_video::VideoInfo::from_caps(caps)
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;
    let buffer = sample
        .buffer()
        .ok_or_else(|| MediaProducerError::VideoDecode("decoded sample has no buffer".into()))?;
    let map = buffer
        .map_readable()
        .map_err(|error| MediaProducerError::VideoDecode(format!("{error:?}")))?;

    let canvas = canvas_from_rgba_sample(map.as_slice(), &info)?;
    let duration_us = buffer
        .duration()
        .map(clock_time_to_us)
        .unwrap_or(DEFAULT_FRAME_DURATION_US);
    Ok(DecodedMediaFrame {
        canvas,
        duration_us,
    })
}

fn canvas_from_rgba_sample(
    sample: &[u8],
    info: &gst_video::VideoInfo,
) -> Result<Canvas, MediaProducerError> {
    let width = usize::try_from(info.width())
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;
    let height = usize::try_from(info.height())
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;
    let stride =
        info.stride().first().copied().ok_or_else(|| {
            MediaProducerError::VideoDecode("decoded sample has no stride".into())
        })?;
    let stride = usize::try_from(stride)
        .map_err(|error| MediaProducerError::VideoDecode(error.to_string()))?;
    let row_len = width
        .checked_mul(4)
        .ok_or_else(|| MediaProducerError::VideoDecode("decoded frame row is too wide".into()))?;
    let required_len = stride.checked_mul(height).ok_or_else(|| {
        MediaProducerError::VideoDecode("decoded frame buffer is too large".into())
    })?;
    if sample.len() < required_len {
        return Err(MediaProducerError::VideoDecode(
            "decoded frame buffer is shorter than its caps".to_owned(),
        ));
    }

    let mut rgba = Vec::with_capacity(row_len * height);
    for row in sample.chunks(stride).take(height) {
        rgba.extend_from_slice(&row[..row_len]);
    }
    Ok(Canvas::from_vec(rgba, info.width(), info.height()))
}

fn clock_time_to_us(time: gst::ClockTime) -> u64 {
    time.nseconds().saturating_div(1_000).max(1)
}
