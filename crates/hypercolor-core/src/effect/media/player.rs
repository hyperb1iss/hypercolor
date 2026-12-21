//! Decodes media on a worker and hands the frame for a moment to whoever
//! draws it.
//!
//! Nothing here decodes on the caller's thread. A run that fits the
//! predecode budget is decoded whole, then read by position. A longer one is
//! streamed: the worker stays a few frames ahead of the playhead and frames
//! behind it are let go, so memory is a window, not the run.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use hypercolor_types::canvas::Canvas;
use hypercolor_types::layer::{LoopMode, MediaPlayback};
use hypercolor_worker_retention::{retain_worker, spawn_worker};

use super::MediaProducerError;
use super::source::{DecodedMediaFrame, FrameSource};

/// The most a run may decode to and still be held whole.
const PREDECODE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;
/// The most frames a run may hold and still be held whole.
const PREDECODE_MAX_FRAMES: usize = 16_384;
/// What a streamed run keeps decoded ahead of its playhead.
const STREAM_WINDOW_BYTES: u64 = 64 * 1024 * 1024;
const STREAM_WINDOW_MIN_FRAMES: usize = 3;
const STREAM_WINDOW_MAX_FRAMES: usize = 32;

/// What a worker opened: frames it already holds, or a source to pull them
/// from.
pub(super) enum Opened {
    Frames(Vec<DecodedMediaFrame>),
    Source(Box<dyn FrameSource>),
}

/// A run held whole, read by position.
#[derive(Debug)]
struct Timeline {
    frames: Vec<DecodedMediaFrame>,
    total_duration_us: u64,
}

impl Timeline {
    fn new(frames: Vec<DecodedMediaFrame>) -> Self {
        let total_duration_us = frames
            .iter()
            .map(|frame| frame.duration_us.max(1))
            .fold(0_u64, u64::saturating_add);
        Self {
            frames,
            total_duration_us,
        }
    }

    fn index_at(&self, playback: &MediaPlayback, elapsed_ms: u64) -> usize {
        if self.frames.len() <= 1 || self.total_duration_us == 0 {
            return 0;
        }

        let advanced_us = if playback.auto_play {
            millis_to_scaled_us(elapsed_ms, playback_speed(playback))
        } else {
            0
        };
        let playback_us = seconds_to_us(playback.start_offset_secs).saturating_add(advanced_us);

        match playback.loop_mode {
            LoopMode::None => {
                self.index_for_elapsed_us(playback_us.min(self.total_duration_us.saturating_sub(1)))
            }
            LoopMode::Loop => self.index_for_elapsed_us(playback_us % self.total_duration_us),
            LoopMode::PingPong => {
                let cycle_us = self.total_duration_us.saturating_mul(2);
                let phase_us = playback_us % cycle_us;
                if phase_us < self.total_duration_us {
                    self.index_for_elapsed_us(phase_us)
                } else {
                    let reverse_us = self
                        .total_duration_us
                        .saturating_sub(1)
                        .saturating_sub(phase_us - self.total_duration_us);
                    self.index_for_elapsed_us(reverse_us)
                }
            }
        }
    }

    fn index_for_elapsed_us(&self, elapsed_us: u64) -> usize {
        let mut cursor_us = 0_u64;
        for (index, frame) in self.frames.iter().enumerate() {
            cursor_us = cursor_us.saturating_add(frame.duration_us.max(1));
            if elapsed_us < cursor_us {
                return index;
            }
        }
        self.frames.len().saturating_sub(1)
    }
}

/// A run too long to hold, played from a window of decoded frames.
///
/// The front of the window is the frame on screen. The playhead moves by
/// the time that passes between draws, so it has one position however many
/// layers draw the run, and it never passes the newest decoded frame: a
/// decoder that falls behind slows the run instead of skipping it.
#[derive(Debug, Default)]
struct Stream {
    window: VecDeque<DecodedMediaFrame>,
    /// How long the front frame has been on screen.
    front_shown_us: u64,
    last_elapsed_ms: Option<u64>,
    /// Whether the run starts over at its end. A streamed run cannot play
    /// backward, so ping-pong loops forward.
    looping: bool,
    start_offset_us: u64,
    /// The start offset changed; the worker starts the run over from it.
    restart: bool,
    /// The next decoded frame takes the place of the window.
    replace_window: bool,
    /// The run reached its end and does not loop.
    ended: bool,
    /// Frames the playhead has passed, kept for the worker to free. The
    /// newest stays one step longer, while whoever drew it may still hold
    /// it, so that freeing a frame's pixels is never the drawing thread's
    /// work.
    retired: Vec<DecodedMediaFrame>,
    /// Frames and length of one whole run, once one has been decoded.
    run: Option<(usize, u64)>,
    frames_decoded: usize,
    error: Option<MediaProducerError>,
}

impl Stream {
    fn has_room(&self) -> bool {
        let Some(front) = self.window.front() else {
            return true;
        };
        let by_bytes = STREAM_WINDOW_BYTES / front.byte_len().max(1);
        let capacity = usize::try_from(by_bytes)
            .unwrap_or(STREAM_WINDOW_MAX_FRAMES)
            .clamp(STREAM_WINDOW_MIN_FRAMES, STREAM_WINDOW_MAX_FRAMES);
        self.window.len() < capacity
    }

    /// Move the playhead to `elapsed_ms` and answer the frame it is on, and
    /// whether the worker has something new to do.
    fn present(&mut self, playback: &MediaPlayback, elapsed_ms: u64) -> (Option<Canvas>, bool) {
        let mut wake = false;
        // Layers that draw the same run share its playhead. The first to
        // draw at each moment steers it, so two that disagree on where the
        // run starts do not restart it against each other.
        if self.last_elapsed_ms != Some(elapsed_ms) {
            let looping = playback.loop_mode != LoopMode::None;
            if looping != self.looping {
                self.looping = looping;
                wake = true;
            }
            let start_offset_us = seconds_to_us(playback.start_offset_secs);
            if start_offset_us != self.start_offset_us {
                self.start_offset_us = start_offset_us;
                self.restart = true;
                wake = true;
            }
        }

        let passed_ms = self
            .last_elapsed_ms
            .replace(elapsed_ms)
            .map_or(0, |last| elapsed_ms.saturating_sub(last));
        if playback.auto_play {
            self.front_shown_us = self
                .front_shown_us
                .saturating_add(millis_to_scaled_us(passed_ms, playback_speed(playback)));
        }
        while self.window.len() > 1
            && let Some(front) = self.window.front()
            && self.front_shown_us >= front.duration_us.max(1)
        {
            self.front_shown_us -= front.duration_us.max(1);
            self.retired.extend(self.window.pop_front());
            wake = true;
        }
        let Some(front) = self.window.front() else {
            return (None, wake);
        };
        // The newest frame holds until the next one is decoded, which is
        // then due at once.
        self.front_shown_us = self.front_shown_us.min(front.duration_us.max(1));
        (Some(front.canvas.clone()), wake)
    }

    fn push(&mut self, frame: DecodedMediaFrame) {
        if std::mem::take(&mut self.replace_window) {
            self.retired.extend(self.window.drain(..));
            self.front_shown_us = 0;
        }
        self.window.push_back(frame);
    }

    /// The retired frames nobody draws any more.
    fn take_retired(&mut self) -> Vec<DecodedMediaFrame> {
        let keep = self.retired.len().saturating_sub(1);
        self.retired.drain(..keep).collect()
    }
}

#[derive(Debug)]
enum Content {
    Loading,
    Failed(MediaProducerError),
    Whole(Timeline),
    Stream(Stream),
}

#[derive(Debug)]
struct State {
    content: Content,
    shutdown: bool,
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    /// Wakes the worker when the window has room and a waiting loader when
    /// the content settles.
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn settle(&self, content: Content) {
        self.lock().content = content;
        self.changed.notify_all();
    }
}

/// The decoded content of one media source and the worker that fills it.
#[derive(Debug)]
pub(super) struct Player {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Player {
    /// Start decoding what `open` opens, on a worker of its own.
    pub(super) fn spawn(
        open: impl FnOnce() -> Result<Opened, MediaProducerError> + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                content: Content::Loading,
                shutdown: false,
            }),
            changed: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let worker = spawn_worker(
            thread::Builder::new().name("hypercolor-media-decode".to_owned()),
            move || {
                if let Err(error) = open().and_then(|opened| decode(&worker_shared, opened)) {
                    fail(&worker_shared, error);
                }
                release_on_shutdown(&worker_shared);
            },
        );
        let worker = match worker {
            Ok(worker) => Some(worker),
            Err(error) => {
                shared.settle(Content::Failed(MediaProducerError::Worker(
                    error.to_string(),
                )));
                None
            }
        };
        Self {
            shared,
            worker: Mutex::new(worker),
        }
    }

    #[cfg(feature = "media-video")]
    pub(super) fn failed(error: MediaProducerError) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    content: Content::Failed(error),
                    shutdown: false,
                }),
                changed: Condvar::new(),
            }),
            worker: Mutex::new(None),
        }
    }

    /// Block until there is a frame to draw or the source has failed.
    pub(super) fn wait_loaded(&self) -> Result<(), MediaProducerError> {
        let mut state = self.shared.lock();
        loop {
            match &state.content {
                Content::Loading => {}
                Content::Failed(error) => return Err(error.clone()),
                Content::Whole(_) => return Ok(()),
                Content::Stream(stream) => {
                    if !stream.window.is_empty() {
                        return Ok(());
                    }
                    if let Some(error) = &stream.error {
                        return Err(error.clone());
                    }
                }
            }
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The frame for this moment of `playback`, once there is one.
    pub(super) fn frame(&self, playback: &MediaPlayback, elapsed_ms: u64) -> Option<Canvas> {
        let mut state = self.shared.lock();
        match &mut state.content {
            Content::Loading | Content::Failed(_) => None,
            Content::Whole(timeline) => timeline
                .frames
                .get(timeline.index_at(playback, elapsed_ms))
                .map(|frame| frame.canvas.clone()),
            Content::Stream(stream) => {
                let (canvas, wake) = stream.present(playback, elapsed_ms);
                drop(state);
                if wake {
                    self.shared.changed.notify_all();
                }
                canvas
            }
        }
    }

    pub(super) fn has_frame(&self) -> bool {
        match &self.shared.lock().content {
            Content::Loading | Content::Failed(_) => false,
            Content::Whole(timeline) => !timeline.frames.is_empty(),
            Content::Stream(stream) => !stream.window.is_empty(),
        }
    }

    pub(super) fn error(&self) -> Option<String> {
        match &self.shared.lock().content {
            Content::Failed(error) => Some(error.to_string()),
            Content::Stream(stream) => stream.error.as_ref().map(ToString::to_string),
            Content::Loading | Content::Whole(_) => None,
        }
    }

    /// Whether the run is streamed from a window instead of held whole.
    pub(super) fn is_streaming(&self) -> bool {
        matches!(self.shared.lock().content, Content::Stream(_))
    }

    /// Frames in one run. A streamed run counts what it has decoded until
    /// it has been through once.
    pub(super) fn frame_count(&self) -> usize {
        match &self.shared.lock().content {
            Content::Loading | Content::Failed(_) => 0,
            Content::Whole(timeline) => timeline.frames.len(),
            Content::Stream(stream) => stream
                .run
                .map_or(stream.frames_decoded, |(frames, _)| frames),
        }
    }

    /// Length of one run, or zero while a streamed run has yet to finish
    /// its first.
    pub(super) fn total_duration_us(&self) -> u64 {
        match &self.shared.lock().content {
            Content::Loading | Content::Failed(_) => 0,
            Content::Whole(timeline) => timeline.total_duration_us,
            Content::Stream(stream) => stream.run.map_or(0, |(_, duration_us)| duration_us),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.changed.notify_all();
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // A decode in flight finishes on its own time; whoever drops a
        // producer does not wait for it.
        if let Some(worker) = worker {
            retain_worker(worker, "media decode worker");
        }
    }
}

/// Hold what was decoded until the producer is dropped, then free it here.
/// A run held whole is hundreds of megabytes, and whoever drops the producer
/// is drawing a frame.
fn release_on_shutdown(shared: &Shared) {
    let mut state = shared.lock();
    while !state.shutdown {
        state = shared
            .changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
    let content = std::mem::replace(&mut state.content, Content::Loading);
    drop(state);
    drop(content);
}

fn fail(shared: &Shared, error: MediaProducerError) {
    let mut state = shared.lock();
    match &mut state.content {
        // A run that was playing keeps the frame it stopped on.
        Content::Stream(stream) => stream.error = Some(error),
        content => *content = Content::Failed(error),
    }
    drop(state);
    shared.changed.notify_all();
}

fn decode(shared: &Shared, opened: Opened) -> Result<(), MediaProducerError> {
    let mut source = match opened {
        Opened::Frames(frames) => {
            if frames.is_empty() {
                return Err(MediaProducerError::EmptySequence);
            }
            shared.settle(Content::Whole(Timeline::new(frames)));
            return Ok(());
        }
        Opened::Source(source) => source,
    };

    // A source that cannot say what it decodes to is held until it has
    // outgrown the budget, then streamed from what is held.
    let mut held = Vec::new();
    if source
        .decoded_bytes()
        .is_none_or(|bytes| bytes <= PREDECODE_BUDGET_BYTES)
    {
        let mut held_bytes = 0_u64;
        loop {
            if shared.lock().shutdown {
                return Ok(());
            }
            let Some(frame) = source.next_frame()? else {
                if held.is_empty() {
                    return Err(MediaProducerError::EmptySequence);
                }
                shared.settle(Content::Whole(Timeline::new(held)));
                return Ok(());
            };
            held_bytes = held_bytes.saturating_add(frame.byte_len());
            held.push(frame);
            if held_bytes > PREDECODE_BUDGET_BYTES || held.len() > PREDECODE_MAX_FRAMES {
                break;
            }
        }
    }
    stream(shared, source.as_mut(), held)
}

/// What the worker does next for a streamed run.
enum Step {
    Decode,
    /// Start the run over, skipping this far into it.
    StartOver {
        skip_us: u64,
    },
}

fn stream(
    shared: &Shared,
    source: &mut dyn FrameSource,
    held: Vec<DecodedMediaFrame>,
) -> Result<(), MediaProducerError> {
    let mut run_frames = held.len();
    let mut run_duration_us = held
        .iter()
        .map(|frame| frame.duration_us.max(1))
        .fold(0_u64, u64::saturating_add);
    shared.settle(Content::Stream(Stream {
        frames_decoded: held.len(),
        window: VecDeque::from(held),
        looping: true,
        ..Stream::default()
    }));

    let mut skip_us = 0_u64;
    // The last frame passed over while skipping to a start offset, shown if
    // the run ends before the offset is reached.
    let mut skipped: Option<DecodedMediaFrame> = None;
    loop {
        let mut retired = Vec::new();
        let step = {
            let mut state = shared.lock();
            loop {
                if state.shutdown {
                    return Ok(());
                }
                let Content::Stream(stream) = &mut state.content else {
                    return Ok(());
                };
                retired.extend(stream.take_retired());
                if std::mem::take(&mut stream.restart) {
                    let stale = stream.window.len().min(1);
                    stream.retired.extend(stream.window.drain(stale..));
                    stream.replace_window = true;
                    stream.ended = false;
                    break Step::StartOver {
                        skip_us: stream.start_offset_us,
                    };
                }
                if stream.ended && stream.looping {
                    stream.ended = false;
                    break Step::StartOver { skip_us: 0 };
                }
                if !stream.ended && stream.has_room() {
                    break Step::Decode;
                }
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        drop(retired);
        if let Step::StartOver { skip_us: skip } = step {
            source.rewind()?;
            run_frames = 0;
            run_duration_us = 0;
            skip_us = skip;
            skipped = None;
            continue;
        }

        let Some(frame) = source.next_frame()? else {
            if run_frames == 0 {
                return Err(MediaProducerError::EmptySequence);
            }
            let mut state = shared.lock();
            let Content::Stream(stream) = &mut state.content else {
                return Ok(());
            };
            stream.run = Some((run_frames, run_duration_us));
            if let Some(frame) = skipped.take() {
                stream.push(frame);
            }
            let looping = stream.looping;
            stream.ended = !looping;
            drop(state);
            shared.changed.notify_all();
            if looping {
                source.rewind()?;
                run_frames = 0;
                run_duration_us = 0;
                skip_us = 0;
            }
            continue;
        };

        let duration_us = frame.duration_us.max(1);
        run_frames += 1;
        run_duration_us = run_duration_us.saturating_add(duration_us);
        if skip_us >= duration_us {
            skip_us -= duration_us;
            skipped = Some(frame);
            continue;
        }
        skip_us = 0;
        skipped = None;
        let mut state = shared.lock();
        if let Content::Stream(stream) = &mut state.content {
            stream.frames_decoded = stream.frames_decoded.saturating_add(1);
            stream.push(frame);
        }
        drop(state);
        shared.changed.notify_all();
    }
}

fn playback_speed(playback: &MediaPlayback) -> f32 {
    if playback.speed.is_finite() {
        playback.speed.max(0.0)
    } else {
        1.0
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "media playback maps bounded start offsets into integer microseconds"
)]
fn seconds_to_us(seconds: f32) -> u64 {
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1_000_000.0).round().max(0.0) as u64
    } else {
        0
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "scaled media time maps through saturating float-to-integer conversion"
)]
fn millis_to_scaled_us(elapsed_ms: u64, speed: f32) -> u64 {
    (elapsed_ms as f64 * f64::from(speed) * 1_000.0)
        .round()
        .max(0.0) as u64
}
