//! Render engine — the frame pipeline orchestrator.
//!
//! This module contains the [`RenderLoop`] which drives the core render
//! pipeline, and the [`FpsController`] which manages adaptive frame rate
//! tiers. Together they form the heartbeat of the Hypercolor engine.
//!
//! The render loop sequences five pipeline stages within a frame budget:
//!
//! ```text
//! Input Sampling → Effect Render → Spatial Sample → Device Push → Bus Publish
//!     (1.0ms)         (8.0ms)        (0.5ms)         (2.0ms)       (0.1ms)
//! ```
//!
//! The [`FpsController`] automatically adjusts the target frame rate across
//! five tiers (10/20/30/45/60 fps) based on measured performance, downshifting
//! quickly on overruns and upshifting slowly when sustained headroom is detected.

mod fps;

pub use fps::{FpsController, FpsTier, FrameStats, TierTransitionConfig};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tracing::{debug, info, trace};

use crate::bus::HypercolorBus;
use hypercolor_types::event::HypercolorEvent;

// ── Render Loop State ────────────────────────────────────────────────────────

/// Lifecycle states for the render loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderLoopState {
    /// The loop has been created but not yet started.
    Created,

    /// Actively rendering frames at the current FPS tier.
    Running,

    /// Rendering is paused — last frame held on devices.
    Paused,

    /// The loop has been stopped and will not produce more frames.
    Stopped,
}

impl std::fmt::Display for RenderLoopState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Created => write!(f, "created"),
            Self::Running => write!(f, "running"),
            Self::Paused => write!(f, "paused"),
            Self::Stopped => write!(f, "stopped"),
        }
    }
}

// ── Frame Timing ─────────────────────────────────────────────────────────────

/// Accumulated timing statistics across the render loop's lifetime.
#[derive(Debug, Clone, Copy)]
pub struct RenderLoopStats {
    /// Total frames rendered.
    pub total_frames: u64,

    /// Current FPS tier.
    pub tier: FpsTier,

    /// Current runtime ceiling for automatic upshifts.
    pub max_tier: FpsTier,

    /// EWMA-smoothed frame time.
    pub avg_frame_time: Duration,

    /// Consecutive budget misses in the current window.
    pub consecutive_misses: u32,

    /// Current loop state.
    pub state: RenderLoopState,
}

// ── Render Loop ──────────────────────────────────────────────────────────────

/// The main render loop orchestrator.
///
/// Owns the [`FpsController`] for timing and tier management, and provides
/// the frame pipeline structure. The render loop is designed to run on a
/// dedicated OS thread, calling [`tick`](Self::tick) in a tight loop.
///
/// The loop itself is decoupled from the actual rendering — it provides
/// the timing skeleton. Callers drive it by:
///
/// 1. Calling [`tick`](Self::tick) each iteration
/// 2. Performing their render work
/// 3. Calling [`frame_complete`](Self::frame_complete) to finalize timing
///
/// The `running` flag is atomic and can be used to signal stop from
/// any thread.
pub struct RenderLoop {
    /// Adaptive frame rate controller.
    fps_controller: FpsController,

    /// Discrete tier transitions share the event stream with other state changes.
    event_bus: Option<Arc<HypercolorBus>>,
    published_fps: u32,
    fps_revision: u64,

    /// Atomic stop signal, shareable across threads.
    running: Arc<AtomicBool>,

    /// Current lifecycle state.
    state: RenderLoopState,

    /// Increments whenever a live render loop enters the paused state.
    pause_generation: u64,

    /// Wall-clock instant the current span excluded from elapsed time
    /// began, while the loop is paused or parked.
    held_since: Option<Instant>,

    /// Whether the loop is parked: running, but rendering nothing because
    /// nothing consumes its frames.
    parked: bool,

    /// Total wall-clock time excluded from render elapsed time.
    held_duration: Duration,

    /// Monotonically increasing frame counter.
    frame_number: u64,

    /// When the loop was started (for elapsed time tracking).
    start_time: Option<Instant>,
}

impl RenderLoop {
    /// Create a new render loop targeting the given FPS.
    ///
    /// Resolves the FPS value to the nearest [`FpsTier`]. The loop starts
    /// in the [`Created`](RenderLoopState::Created) state — call
    /// [`start`](Self::start) to begin.
    #[must_use]
    pub fn new(fps: u32) -> Self {
        let tier = FpsTier::from_fps(fps);
        info!(target_fps = fps, resolved_tier = %tier, "Render loop created");
        let mut fps_controller = FpsController::new(tier);
        fps_controller.set_max_tier(tier);
        Self {
            fps_controller,
            event_bus: None,
            published_fps: tier.fps(),
            fps_revision: 0,
            running: Arc::new(AtomicBool::new(false)),
            state: RenderLoopState::Created,
            pause_generation: 0,
            held_since: None,
            parked: false,
            held_duration: Duration::ZERO,
            frame_number: 0,
            start_time: None,
        }
    }

    /// Create a render loop with a specific tier and transition config.
    #[must_use]
    pub fn with_config(tier: FpsTier, config: TierTransitionConfig) -> Self {
        info!(tier = %tier, "Render loop created with custom config");
        Self {
            fps_controller: FpsController::with_config(tier, config),
            event_bus: None,
            published_fps: tier.fps(),
            fps_revision: 0,
            running: Arc::new(AtomicBool::new(false)),
            state: RenderLoopState::Created,
            pause_generation: 0,
            held_since: None,
            parked: false,
            held_duration: Duration::ZERO,
            frame_number: 0,
            start_time: None,
        }
    }

    /// Publish subsequent manual and adaptive FPS transitions on `event_bus`.
    /// The current tier is supplied by the initial status snapshot.
    #[must_use]
    pub fn with_event_bus(mut self, event_bus: Arc<HypercolorBus>) -> Self {
        self.published_fps = self.fps_controller.tier().fps();
        self.event_bus = Some(event_bus);
        self
    }

    /// Transition the loop to the running state.
    pub fn start(&mut self) {
        if self.state == RenderLoopState::Stopped {
            debug!("Cannot start a stopped render loop — create a new one");
            return;
        }
        self.running.store(true, Ordering::Release);
        self.state = RenderLoopState::Running;
        self.start_time = Some(Instant::now());
        self.held_since = None;
        self.parked = false;
        self.held_duration = Duration::ZERO;
        info!(tier = %self.fps_controller.tier(), "Render loop started");
    }

    /// Signal the loop to stop. Safe to call from any thread via the
    /// shared [`stop_handle`](Self::stop_handle).
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        self.state = RenderLoopState::Stopped;
        info!(total_frames = self.frame_number, "Render loop stopped");
    }

    /// Returns `true` if the loop is in the running state.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire) && self.state == RenderLoopState::Running
    }

    /// Returns the current loop state.
    #[must_use]
    pub fn state(&self) -> RenderLoopState {
        self.state
    }

    /// Returns the number of completed transitions into the paused state.
    #[must_use]
    pub fn pause_generation(&self) -> u64 {
        self.pause_generation
    }

    /// Pause rendering. Devices hold the last frame.
    pub fn pause(&mut self) {
        if self.state == RenderLoopState::Running {
            self.state = RenderLoopState::Paused;
            self.pause_generation = self.pause_generation.wrapping_add(1);
            self.begin_hold();
            debug!("Render loop paused");
        }
    }

    /// Resume from paused state.
    pub fn resume(&mut self) {
        if self.state == RenderLoopState::Paused {
            if !self.parked {
                self.end_hold();
            }
            self.state = RenderLoopState::Running;
            debug!("Render loop resumed");
        }
    }

    /// Park a running loop that renders nothing because nothing consumes
    /// its frames.
    ///
    /// Parked time is excluded from [`elapsed`](Self::elapsed) the way
    /// paused time is, so time-driven layers continue from where they
    /// stopped instead of jumping by the parked span. The lifecycle state
    /// stays [`Running`](RenderLoopState::Running).
    pub fn park(&mut self) {
        if self.state == RenderLoopState::Running && !self.parked {
            self.parked = true;
            self.begin_hold();
        }
    }

    /// Leave a park started by [`park`](Self::park).
    pub fn unpark(&mut self) {
        if self.parked {
            self.parked = false;
            if self.state != RenderLoopState::Paused {
                self.end_hold();
            }
        }
    }

    /// Whether the loop is parked.
    #[must_use]
    pub fn is_parked(&self) -> bool {
        self.parked
    }

    fn begin_hold(&mut self) {
        self.held_since.get_or_insert_with(Instant::now);
    }

    fn end_hold(&mut self) {
        if let Some(held_since) = self.held_since.take() {
            self.held_duration += held_since.elapsed();
        }
    }

    /// Get an `Arc<AtomicBool>` handle that can be used to stop the loop
    /// from another thread.
    #[must_use]
    pub fn stop_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.running)
    }

    /// Begin a new frame. Call this at the top of each loop iteration.
    ///
    /// Returns `false` if the loop is not running (caller should skip
    /// the frame).
    pub fn tick(&mut self) -> bool {
        if !self.is_running() {
            return false;
        }
        self.fps_controller.begin_frame();
        true
    }

    /// Finalize the current frame. Updates timing stats and checks for
    /// automatic tier transitions.
    ///
    /// Returns the [`FrameStats`] for this frame, including the recommended
    /// sleep duration before the next frame. Returns `None` if no frame
    /// was in progress.
    pub fn frame_complete(&mut self) -> Option<FrameStats> {
        self.frame_complete_with_max_tier(None)
    }

    /// Drop the frame begun by [`tick`](Self::tick) without completing it.
    ///
    /// The frame never rendered, so it records no timing, feeds no tier
    /// decision, and does not advance [`frame_number`](Self::frame_number).
    pub fn abandon_frame(&mut self) {
        self.fps_controller.abandon_frame();
    }

    /// Finalize the current frame and optionally apply a new runtime ceiling
    /// before evaluating automatic tier transitions for the next frame.
    pub fn frame_complete_with_max_tier(
        &mut self,
        max_tier: Option<FpsTier>,
    ) -> Option<FrameStats> {
        let stats = self.fps_controller.end_frame()?;
        self.frame_number += 1;

        trace!(
            frame = self.frame_number,
            frame_time_us = stats.frame_time.as_micros(),
            budget_exceeded = stats.budget_exceeded,
            tier = %stats.tier,
        );

        if let Some(max_tier) = max_tier
            && self.fps_controller.max_tier() != max_tier
        {
            let old_tier = self.fps_controller.tier();
            if let Some(new_tier) = self.fps_controller.set_max_tier(max_tier) {
                info!(
                    old_tier = %old_tier,
                    new_tier = %new_tier,
                    consecutive_misses = stats.consecutive_misses,
                    reason = "ceiling",
                    "FPS tier transition"
                );
            }
        }

        // Check for automatic tier transitions
        let old_tier = self.fps_controller.tier();
        if let Some(new_tier) = self.fps_controller.maybe_transition() {
            info!(
                old_tier = %old_tier,
                new_tier = %new_tier,
                consecutive_misses = stats.consecutive_misses,
                reason = if new_tier < old_tier { "budget_misses" } else { "headroom" },
                "FPS tier transition"
            );
        }

        self.publish_fps_change();

        Some(stats)
    }

    /// Current frame number (monotonically increasing).
    #[must_use]
    pub fn frame_number(&self) -> u64 {
        self.frame_number
    }

    /// Active render time since the loop was started.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.elapsed_at(Instant::now())
    }

    /// Active time at a frame deadline in the current run interval.
    ///
    /// Pauses and parking suspend this clock. Capture the deadline under
    /// the tick lock and rebase it on resume. Completed holds are counted
    /// in full, so deadlines from a previous run interval are invalid.
    #[must_use]
    pub fn elapsed_at(&self, deadline: Instant) -> Duration {
        self.start_time.map_or(Duration::ZERO, |started_at| {
            let end = self.held_since.map_or(deadline, |held| held.min(deadline));
            end.saturating_duration_since(started_at)
                .saturating_sub(self.held_duration)
        })
    }

    /// Reference to the FPS controller for direct inspection or config changes.
    #[must_use]
    pub fn fps_controller(&self) -> &FpsController {
        &self.fps_controller
    }

    /// Mutable reference to the FPS controller.
    pub fn fps_controller_mut(&mut self) -> &mut FpsController {
        &mut self.fps_controller
    }

    /// Collect a snapshot of current render loop statistics.
    #[must_use]
    pub fn stats(&self) -> RenderLoopStats {
        RenderLoopStats {
            total_frames: self.frame_number,
            tier: self.fps_controller.tier(),
            max_tier: self.fps_controller.max_tier(),
            avg_frame_time: self.fps_controller.ewma_frame_time(),
            consecutive_misses: self.fps_controller.consecutive_misses(),
            state: self.state,
        }
    }

    /// Force a tier change on the FPS controller.
    pub fn set_tier(&mut self, tier: FpsTier) {
        info!(new_tier = %tier, "Manual FPS tier override");
        self.fps_controller.set_tier(tier);
        self.publish_fps_change();
    }

    fn publish_fps_change(&mut self) {
        let new_target = self.fps_controller.tier().fps();
        let old_target = std::mem::replace(&mut self.published_fps, new_target);
        if old_target == new_target {
            return;
        }
        self.fps_revision = self.fps_revision.saturating_add(1);
        if let Some(event_bus) = &self.event_bus {
            let frame_seconds = self.fps_controller.ewma_frame_time().as_secs_f32();
            event_bus.publish(HypercolorEvent::FpsChanged {
                old_target,
                new_target,
                measured: frame_seconds.recip().min(new_target as f32),
                revision: self.fps_revision,
            });
        }
    }

    /// Revision of the current target, for ordering snapshots and queued events.
    #[must_use]
    pub const fn fps_revision(&self) -> u64 {
        self.fps_revision
    }

    /// Target frame interval for the current tier.
    #[must_use]
    pub fn target_interval(&self) -> Duration {
        self.fps_controller.target_interval()
    }
}

impl std::fmt::Debug for RenderLoop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderLoop")
            .field("state", &self.state)
            .field("pause_generation", &self.pause_generation)
            .field("held_since", &self.held_since)
            .field("parked", &self.parked)
            .field("held_duration", &self.held_duration)
            .field("frame_number", &self.frame_number)
            .field("running", &self.running.load(Ordering::Relaxed))
            .field("start_time", &self.start_time)
            .field("fps_controller", &self.fps_controller)
            .field("event_bus", &self.event_bus.as_ref().map(|_| "attached"))
            .field("published_fps", &self.published_fps)
            .field("fps_revision", &self.fps_revision)
            .finish()
    }
}
