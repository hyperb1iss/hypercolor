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
use std::time::Duration;

use hypercolor_types::canvas::Canvas;
use hypercolor_types::layer::{LoopMode, MediaPlayback};
use hypercolor_worker_retention::{retain_worker, spawn_worker};

use super::MediaProducerError;
use super::source::{DecodedMediaFrame, FrameSource, RunSize};

/// The most a run may decode to and still be held whole.
const PREDECODE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;
/// The most frames a run may hold and still be held whole.
const PREDECODE_MAX_FRAMES: usize = 16_384;
/// What a streamed run keeps decoded ahead of its playhead.
const STREAM_WINDOW_BYTES: u64 = 64 * 1024 * 1024;
/// The frame on screen and the one after it, whatever they weigh.
const STREAM_WINDOW_MIN_FRAMES: usize = 2;
const STREAM_WINDOW_MAX_FRAMES: usize = 32;
/// How long the layer steering a streamed run may go without drawing it
/// before another layer that draws it takes over.
const STEERING_HANDOVER: Duration = Duration::from_secs(1);

/// What a worker opened: frames it already holds, or a source to pull them
/// from.
pub(super) enum Opened {
    Frames(Vec<DecodedMediaFrame>),
    Source(Box<dyn FrameSource>),
}

/// Explicit positions read the exact frame. A display tick samples a
/// streamed animation at the nearest unit its format can represent.
#[derive(Clone, Copy)]
pub(super) enum FrameTime {
    Position(Duration),
    Deadline(Duration),
}

impl FrameTime {
    fn elapsed(self) -> Duration {
        match self {
            Self::Position(elapsed) | Self::Deadline(elapsed) => elapsed,
        }
    }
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

    fn index_at(&self, playback: &MediaPlayback, elapsed: Duration) -> usize {
        if self.frames.len() <= 1 || self.total_duration_us == 0 {
            return 0;
        }

        let advanced_us =
            u64::try_from(playback_time(elapsed, playback).as_micros()).unwrap_or(u64::MAX);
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
/// the time that passes between draws and never passes the newest decoded
/// frame: a decoder that falls behind slows the run instead of skipping it.
///
/// Every layer that draws the run is shown the same frame. One of them
/// steers: its playback says where the run starts, how fast it goes, and
/// whether it loops. Layers that disagree would otherwise restart the run
/// against each other on every draw.
#[derive(Debug, Default)]
struct Stream {
    window: VecDeque<DecodedMediaFrame>,
    /// How long the front frame has been on screen.
    front_shown: Duration,
    /// Sample a fresh run at the center of its first time unit. This rounds
    /// the playhead to the source clock without rounding individual ticks.
    half_unit: Duration,
    /// The layer that steers the run, and when it last drew. Its draws are
    /// what move the playhead.
    steered_by: Option<(u64, Duration)>,
    /// Whether the run starts over at its end. A streamed run cannot play
    /// backward, so ping-pong loops forward. It does not loop until a layer
    /// asks, so a run shorter than the window is not decoded twice for a
    /// layer that plays it once.
    looping: bool,
    start_offset_us: u64,
    /// The start offset changed; the worker starts the run over from it.
    restart: bool,
    /// The next decoded frame takes the place of the window.
    replace_window: bool,
    /// The run is starting from an offset and has shown nothing yet. The
    /// frames decoded before the offset was known stay hidden.
    seeking: bool,
    shown: bool,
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
        if self.window.len() < STREAM_WINDOW_MIN_FRAMES {
            return true;
        }
        if self.window.len() >= STREAM_WINDOW_MAX_FRAMES {
            return false;
        }
        let held = self
            .window
            .iter()
            .map(DecodedMediaFrame::byte_len)
            .fold(0_u64, u64::saturating_add);
        held < STREAM_WINDOW_BYTES
    }

    /// Move the playhead to `elapsed` and answer the frame it is on, and
    /// whether the worker has something new to do.
    fn present(
        &mut self,
        consumer: u64,
        playback: &MediaPlayback,
        time: FrameTime,
    ) -> (Option<Canvas>, bool) {
        let elapsed = time.elapsed();
        let mut wake = false;
        let steering = match self.steered_by {
            Some((steering, drew_at)) if steering == consumer => Some(drew_at),
            Some((_, drew_at)) if elapsed.abs_diff(drew_at) <= STEERING_HANDOVER => {
                // Another layer steers, and this one is shown its frame.
                let shown = (!self.seeking)
                    .then(|| self.window.front())
                    .flatten()
                    .map(|front| front.canvas.clone());
                return (shown, false);
            }
            _ => None,
        };
        self.steered_by = Some((consumer, elapsed));
        let looping = playback.loop_mode != LoopMode::None;
        if looping != self.looping {
            self.looping = looping;
            wake = true;
        }
        let start_offset_us = seconds_to_us(playback.start_offset_secs);
        if start_offset_us != self.start_offset_us {
            self.start_offset_us = start_offset_us;
            self.restart = true;
            self.seeking = !self.shown;
            wake = true;
        }
        let Some(front) = self.window.front().filter(|_| !self.seeking) else {
            return (None, wake);
        };
        let phase = match time {
            FrameTime::Deadline(_) => self.half_unit,
            FrameTime::Position(_) => Duration::ZERO,
        };
        let duration = Duration::from_micros(front.duration_us.max(1));
        if !self.shown && self.start_offset_us == 0 {
            self.front_shown = phase;
        } else if self.front_shown >= duration {
            // The decoder fell behind. The successor gets a fresh tick
            // even when several frames arrived between draws.
            self.front_shown = duration + phase;
        } else if self.shown
            && let Some(drew_at) = steering
        {
            let passed = elapsed.saturating_sub(drew_at);
            self.front_shown = self
                .front_shown
                .saturating_add(playback_time(passed, playback));
        }
        while self.window.len() > 1
            && let Some(front) = self.window.front()
            && let Some(remaining) = self
                .front_shown
                .checked_sub(Duration::from_micros(front.duration_us.max(1)))
        {
            self.front_shown = remaining;
            self.retired.extend(self.window.pop_front());
            wake = true;
        }
        let Some(front) = self.window.front() else {
            return (None, wake);
        };
        // The newest frame holds until the next one is decoded, which is
        // then due at once.
        self.front_shown = self
            .front_shown
            .min(Duration::from_micros(front.duration_us.max(1)));
        self.shown = true;
        (Some(front.canvas.clone()), wake)
    }

    /// Add a decoded frame. `lead_us` is how far into the frame a run that
    /// starts over at an offset begins.
    fn push(&mut self, frame: DecodedMediaFrame, lead_us: u64) {
        if std::mem::take(&mut self.replace_window) {
            self.retired.extend(self.window.drain(..));
            self.front_shown = Duration::from_micros(lead_us);
            self.seeking = false;
            self.shown = false;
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
                let _settled = FailOnPanic(&worker_shared);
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
    pub(super) fn frame(
        &self,
        consumer: u64,
        playback: &MediaPlayback,
        time: FrameTime,
    ) -> Option<Canvas> {
        let mut state = self.shared.lock();
        match &mut state.content {
            Content::Loading | Content::Failed(_) => None,
            Content::Whole(timeline) => timeline
                .frames
                .get(timeline.index_at(playback, time.elapsed()))
                .map(|frame| frame.canvas.clone()),
            Content::Stream(stream) => {
                let (canvas, wake) = stream.present(consumer, playback, time);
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
            Content::Stream(stream) => !stream.window.is_empty() && !stream.seeking,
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

/// Settles a producer whose decoder panicked, so that nothing waits on it
/// for good.
struct FailOnPanic<'a>(&'a Shared);

impl Drop for FailOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            fail(
                self.0,
                MediaProducerError::Worker("the decoder stopped unexpectedly".to_owned()),
            );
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

    // A run is held whole only when its source says up front that it fits.
    // One that does not say is streamed from its first frame.
    let mut held = Vec::new();
    if source.run_size().is_some_and(fits_whole) {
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
            // The source decoded to more than it said. What is held plays
            // from the window and the rest streams behind it.
            if held_bytes > PREDECODE_BUDGET_BYTES || held.len() > PREDECODE_MAX_FRAMES {
                break;
            }
        }
    }
    stream(shared, source.as_mut(), held)
}

fn fits_whole(run: RunSize) -> bool {
    run.bytes <= PREDECODE_BUDGET_BYTES
        && usize::try_from(run.frames).is_ok_and(|frames| frames <= PREDECODE_MAX_FRAMES)
}

/// What the worker does next for a streamed run.
enum Step {
    Decode,
    /// Start the run over, skipping this far into it.
    StartOver {
        skip_us: u64,
    },
    /// Nothing but frames to free.
    Free,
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
        half_unit: source.delay_unit() / 2,
        frames_decoded: held.len(),
        window: VecDeque::from(held),
        ..Stream::default()
    }));

    let mut skip_us = 0_u64;
    // The last frame passed over while skipping to a start offset, shown if
    // a run that does not loop ends before the offset is reached.
    let mut skipped: Option<DecodedMediaFrame> = None;
    loop {
        let (step, retired) = {
            let mut state = shared.lock();
            loop {
                if state.shutdown {
                    return Ok(());
                }
                let Content::Stream(stream) = &mut state.content else {
                    return Ok(());
                };
                // Frames are freed with the lock let go, and before any
                // wait, so a full window never keeps them alive.
                let retired = stream.take_retired();
                if !retired.is_empty() {
                    break (Step::Free, retired);
                }
                if std::mem::take(&mut stream.restart) {
                    let stale = stream.window.len().min(1);
                    stream.retired.extend(stream.window.drain(stale..));
                    stream.replace_window = true;
                    stream.ended = false;
                    break (
                        Step::StartOver {
                            skip_us: stream.start_offset_us,
                        },
                        Vec::new(),
                    );
                }
                if stream.ended && stream.looping {
                    stream.ended = false;
                    break (Step::StartOver { skip_us: 0 }, Vec::new());
                }
                if !stream.ended && stream.has_room() {
                    break (Step::Decode, Vec::new());
                }
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        drop(retired);
        match step {
            Step::Free => continue,
            Step::StartOver { skip_us: skip } => {
                source.rewind()?;
                run_frames = 0;
                run_duration_us = 0;
                skip_us = skip;
                skipped = None;
                continue;
            }
            Step::Decode => {}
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
            let looping = stream.looping;
            if !looping && let Some(frame) = skipped.take() {
                // An offset past the end of a run that plays once holds on
                // its last frame.
                stream.push(frame, 0);
            }
            stream.ended = !looping;
            drop(state);
            shared.changed.notify_all();
            if looping {
                // An offset longer than the run wraps around it.
                skip_us %= run_duration_us.max(1);
                skipped = None;
                source.rewind()?;
                run_frames = 0;
                run_duration_us = 0;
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
        let lead_us = std::mem::take(&mut skip_us);
        skipped = None;
        let mut state = shared.lock();
        if let Content::Stream(stream) = &mut state.content {
            stream.frames_decoded = stream.frames_decoded.saturating_add(1);
            stream.push(frame, lead_us);
        }
        drop(state);
        shared.changed.notify_all();
    }
}

fn playback_time(elapsed: Duration, playback: &MediaPlayback) -> Duration {
    if !playback.auto_play {
        return Duration::ZERO;
    }
    if !playback.speed.is_finite() || playback.speed == 1.0 {
        return elapsed;
    }
    Duration::try_from_secs_f64(elapsed.as_secs_f64() * f64::from(playback.speed.max(0.0)))
        .unwrap_or(Duration::MAX)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffered_successor_after_a_stall_gets_its_own_tick() {
        let mut stream = Stream::default();
        let playback = MediaPlayback::default();
        let tick = Duration::from_nanos(16_666_666);
        let frames = [0, 1, 2, 3].map(|_| DecodedMediaFrame {
            canvas: Canvas::new(1, 1),
            duration_us: 16_666,
        });
        let present = |s: &mut Stream, step| {
            s.present(0, &playback, FrameTime::Deadline(tick * step))
                .0
                .expect("decoded frame")
                .storage_identity()
        };
        stream.push(frames[0].clone(), 0);
        assert_eq!(present(&mut stream, 0), frames[0].canvas.storage_identity());
        assert_eq!(present(&mut stream, 3), frames[0].canvas.storage_identity());
        stream.window.extend(frames[1..].iter().cloned());
        assert_eq!(present(&mut stream, 4), frames[1].canvas.storage_identity());
        assert_eq!(present(&mut stream, 5), frames[2].canvas.storage_identity());
    }

    #[test]
    fn a_buffered_stream_matches_the_timeline_at_render_deadlines() {
        let tick = Duration::from_nanos(16_666_666);
        for (fps, speed, rate) in [
            (60, 1.0, 60),
            (30, 1.0, 30),
            (24, 1.0, 24),
            (30, 2.0, 60),
            (60, 0.5, 30),
        ] {
            let playback = MediaPlayback {
                speed,
                ..MediaPlayback::default()
            };
            let timeline = Timeline::new(
                (0..STREAM_WINDOW_MAX_FRAMES)
                    .map(|_| DecodedMediaFrame {
                        canvas: Canvas::new(1, 1),
                        duration_us: 1_000_000 / fps,
                    })
                    .collect(),
            );
            let mut stream = Stream {
                window: timeline.frames.clone().into(),
                ..Stream::default()
            };

            for step in 0..STREAM_WINDOW_MAX_FRAMES {
                let elapsed = tick * u32::try_from(step).expect("a window fits u32");
                let expected = step * rate / 60;
                assert_eq!(timeline.index_at(&playback, elapsed), expected);
                let (canvas, _) = stream.present(0, &playback, FrameTime::Deadline(elapsed));
                assert_eq!(
                    canvas.expect("buffered frame").storage_identity(),
                    timeline.frames[expected].canvas.storage_identity(),
                    "{fps} fps at {speed}x on tick {step}"
                );
            }
        }
    }
}
