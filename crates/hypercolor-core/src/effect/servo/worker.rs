//! Shared Servo worker thread lifecycle and runtime.
//!
//! Servo initializes process-global options exactly once; recreating the
//! runtime after a shutdown panics inside servo. Hypercolor therefore
//! keeps one worker alive for the entire daemon lifetime while creating
//! and destroying effect sessions on switch. The [`ServoCircuitBreaker`]
//! gates retries for soft failures so a flaky effect load can't
//! permanently knock HTML effects offline, while the legacy "poison
//! forever" path still applies to fatal conditions (channel disconnect,
//! thread exit).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use base::generic_channel::GenericCallback;
use dpi::PhysicalSize;
use hypercolor_types::canvas::Canvas;
use reqwest::Url;
use servo::profile_traits::mem::MemoryReportResult;
use servo::{
    JSValue, JavaScriptEvaluationError, Preferences, RenderingContext, Servo, ServoBuilder,
    WebView, WebViewBuilder,
};
#[cfg(feature = "servo-gpu-import")]
use tracing::warn;
use tracing::{debug, info, trace};

use super::delegate::{HypercolorWebViewDelegate, PagelessLoads};
#[cfg(feature = "servo-gpu-import")]
use super::gpu_import_backend::{
    ServoFrameUnavailable, ServoGpuImportBackend, ServoGpuImportSessionContext,
    classify_failure as classify_servo_gpu_import_error,
    failure_detail as servo_gpu_import_failure_detail,
    failure_is_transient as servo_gpu_import_failure_is_transient,
    failure_should_clear_importer as servo_gpu_import_failure_should_clear_importer,
    record_imported_frame,
};
use super::home_page::{CONNECTION_POLICY, ChosenPage, RefusedDocument};
use super::memory::ServoMemoryReportSnapshot;
use super::page_access::PageAccess;
#[cfg(feature = "servo-gpu-import")]
use super::telemetry::record_servo_gpu_import_failure;
use super::telemetry::{
    record_servo_cpu_render_frame, record_servo_destroy_wait, record_servo_gpu_render_frame,
    record_servo_render_queue_wait,
};
use super::worker_client::{
    PageBusy, ServoFramePayload, ServoProducerRole, ServoRenderMode, ServoSessionId,
    ServoWorkerClientSharedState, WORKER_READY_TIMEOUT, WorkerCommand,
};
use crate::effect::console::EffectConsoleSource;
use crate::effect::home_access::Answers;
use crate::effect::servo_bootstrap::{ServoPlatformHost, ServoRenderingContextHandle};
use crate::effect::traits::EffectRenderOutput;
#[cfg(feature = "servo-gpu-import")]
use crate::effect::traits::ImportedEffectFrame;

mod console;
mod frame_clock;
mod frame_updates;
mod readback;
mod runtime_html;
mod scheduler;
mod shared;
mod wake;

pub(super) use console::remap_console_message;
use console::{
    find_initialization_failure_message, format_console_message, summarize_console_messages,
};
use frame_clock::{FrameClockRenderingContext, ServoFrameClock};
use frame_updates::{combined_script, render_update_preview};
use readback::read_framebuffer_into_canvas;
pub(super) use runtime_html::{
    cleanup_runtime_html_path, effect_is_audio_reactive, prepare_runtime_html_source,
};
use scheduler::{PendingRenderCommand, ScheduledServoWork, ServoWorkerScheduler};
pub(crate) use shared::home_answers_changed;
#[cfg(test)]
use shared::shared_worker_acquisition_allowed;
#[cfg(test)]
pub(super) use shared::{
    ServoWorker, install_poisoned_shared_worker, install_running_shared_worker,
    reset_shared_servo_worker_state, shared_worker_is_vacant, shutdown_shared_servo_worker,
};
pub(super) use shared::{
    acquire_servo_worker, poison_shared_servo_worker_if_fatal, servo_worker_is_fatal_error,
};
pub use shared::{
    servo_memory_report_snapshot, servo_runtime_poison_reason, shutdown_servo_runtime,
};
pub(super) use wake::ServoWakeSignal;
use wake::{ServoEventLoopWaker, WakingSender};

/// How long a page may take to load by itself. Pages that load together share
/// the clock, see [`ServoWorkerRuntime::charge_loads`].
const LOAD_TIMEOUT: Duration = Duration::from_secs(5);
const URL_LOAD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a page gets to run a script of ours. Every other page waits
/// meanwhile, except for the script that asks whether a page is busy.
const SCRIPT_TIMEOUT: Duration = Duration::from_millis(250);
/// Longest a tick waits for an animating page to publish its pending frame.
/// The cap bounds the cost of a tick where the page draws nothing.
const ANIMATION_FRAME_GRACE: Duration = Duration::from_millis(2);
/// Consecutive fruitless waits after which a session stops waiting for
/// animation frames, until the page publishes one on its own again.
const ANIMATION_FRAME_MISS_LIMIT: u32 = 3;
/// Longest a tick waits for Servo to paint a page it just loaded or showed.
/// Only a page that draws nothing waits this long, once each time.
const UNPAINTED_PAGE_GRACE: Duration = Duration::from_millis(100);
pub(super) const HARD_STALL_TIMEOUT: Duration = Duration::from_millis(500);
pub(super) const RECENT_CONSOLE_SAMPLE_SIZE: usize = 6;
const SCHEDULER_DRAIN_LIMIT: usize = 64;
const JS_TIMER_MIN_DURATION_MS: u64 = 4;
const MAX_SERVO_READBACK_RETIREES: usize = 8;
const STATIC_CANVAS_REUSE_NO_READY_FRAMES: u32 = 2;
const TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES: u64 = 2;

/// Per-frame Servo render timings, split by stage. All durations in
/// microseconds; the shared `_us` suffix is deliberate.
#[allow(
    clippy::struct_field_names,
    reason = "every field is a duration in microseconds; the suffix is the unit"
)]
#[derive(Debug, Clone, Copy, Default)]
struct ServoRenderStageTimings {
    evaluate_scripts_us: u64,
    event_loop_us: u64,
    frame_wait_us: u64,
    paint_us: u64,
    readback_us: u64,
    total_us: u64,
}

fn install_rustls_provider() {
    if let Err(error) = rustls::crypto::aws_lc_rs::default_provider().install_default() {
        trace!(?error, "Rustls provider already initialized or unavailable");
    }
}

fn file_url_for_path(path: &Path) -> Result<Url> {
    let canonical_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Url::from_file_path(&canonical_path).map_err(|()| {
        anyhow!(
            "failed to convert '{}' to file:// URL",
            canonical_path.display()
        )
    })
}

fn trimmed_servo_preferences() -> Preferences {
    Preferences {
        js_timers_minimum_duration: JS_TIMER_MIN_DURATION_MS,
        // Workshop effects require WebGL + OffscreenCanvas composition.
        dom_webgl2_enabled: true,
        dom_offscreen_canvas_enabled: true,
        // Off by default upstream, but it renders correctly at both canonical
        // face sizes (servo_css_probe_tests), so face CSS previewed in a
        // browser keeps its backdrop layers here.
        layout_css_backdrop_filter_enabled: true,
        // Hypercolor effects render a single offscreen document; parallel CSS
        // parsing and extra style workers are wasted overhead here.
        dom_parallel_css_parsing_enabled: false,
        layout_style_sharing_cache_enabled: false,
        layout_threads: 1,
        // Keep Servo's task pools small for the single-effect embedder case.
        thread_pool_async_runtime_workers_max: 1,
        thread_pool_workers_max: 1,
        thread_pool_webrender_workers_max: 1,
        // Servo 0.5 disables incremental SpiderMonkey GC after upstream found
        // timing-dependent memory corruption. Keep the safety invariant local.
        js_mem_gc_incremental_enabled: false,
        js_mem_gc_empty_chunk_count_min: 0,
        js_mem_gc_high_frequency_heap_growth_max: 150,
        js_mem_gc_high_frequency_heap_growth_min: 120,
        js_mem_gc_high_frequency_high_limit_mb: 128,
        js_mem_gc_high_frequency_low_limit_mb: 64,
        js_mem_gc_low_frequency_heap_growth: 120,
        // A page that comes from the cache opens no connection, and the
        // connection policy could not tell where its host leads.
        network_http_cache_disabled: true,
        // Servo takes these from the environment by default. Through a proxy
        // the only address left to check is the proxy's, so pages connect
        // directly.
        network_http_proxy_uri: String::new(),
        network_https_proxy_uri: String::new(),
        // Disable subsystems Hypercolor does not use.
        devtools_server_enabled: false,
        dom_gamepad_enabled: false,
        dom_indexeddb_enabled: false,
        dom_serviceworker_enabled: false,
        dom_sharedworker_enabled: false,
        dom_webgpu_enabled: false,
        dom_webrtc_enabled: false,
        dom_webrtc_transceiver_enabled: false,
        dom_webxr_enabled: false,
        dom_webxr_glwindow_enabled: false,
        dom_webxr_hands_enabled: false,
        dom_webxr_openxr_enabled: false,
        dom_worklet_enabled: false,
        media_glvideo_enabled: false,
        shell_background_color_rgba: [0.0, 0.0, 0.0, 0.0],
        ..Preferences::default()
    }
}

fn can_reuse_cached_canvas(
    frame_ready: bool,
    update_count: usize,
    consecutive_no_ready_frames: u32,
    cached: Option<&Canvas>,
    width: u32,
    height: u32,
) -> bool {
    !frame_ready
        && update_count == 0
        && consecutive_no_ready_frames >= STATIC_CANVAS_REUSE_NO_READY_FRAMES
        && cached.is_some_and(|cached| cached.width() == width && cached.height() == height)
}

fn should_reuse_cached_canvas_after_transparent_readback(
    renders_since_load: u64,
    cached: Option<&Canvas>,
    candidate: &Canvas,
    width: u32,
    height: u32,
) -> bool {
    renders_since_load <= TRANSPARENT_READBACK_STARTUP_GRACE_FRAMES
        && cached.is_some_and(|cached| {
            cached.width() == width && cached.height() == height && canvas_has_visible_alpha(cached)
        })
        && candidate.width() == width
        && candidate.height() == height
        && canvas_is_fully_transparent(candidate)
}

#[cfg(feature = "servo-gpu-import")]
fn can_reuse_cached_gpu_frame(
    reuse_cached_on_no_ready: bool,
    frame_ready: bool,
    consecutive_no_ready_frames: u32,
    cached_width: u32,
    cached_height: u32,
    width: u32,
    height: u32,
) -> bool {
    reuse_cached_on_no_ready
        && !frame_ready
        && consecutive_no_ready_frames >= STATIC_CANVAS_REUSE_NO_READY_FRAMES
        && cached_width == width
        && cached_height == height
}

fn canvas_has_visible_alpha(canvas: &Canvas) -> bool {
    canvas
        .as_rgba_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 0)
}

fn canvas_is_fully_transparent(canvas: &Canvas) -> bool {
    canvas
        .as_rgba_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[3] == 0)
}

fn elapsed_micros(start: Instant) -> u64 {
    start.elapsed().as_micros().try_into().unwrap_or(u64::MAX)
}

/// Servo throttles a webview while it is hidden: every pipeline in it stops
/// animations and runs timers at a heavily limited rate, and paint leaves
/// it out of the display list until it is shown again. A parked page is
/// never read back, so hiding it is the throttle. The first render after it
/// is shown waits in [`ServoWorkerRuntime::await_painted_page`].
fn apply_webview_throttle(webview: &WebView, throttled: bool) {
    if throttled {
        webview.hide();
    } else {
        webview.show();
    }
}

fn log_servo_render_stage_timings(
    session_id: ServoSessionId,
    width: u32,
    height: u32,
    update_count: usize,
    update_bytes: usize,
    frame_ready: bool,
    emitted_cpu_frame: bool,
    reused_cached_canvas: bool,
    timings: ServoRenderStageTimings,
) {
    if emitted_cpu_frame {
        record_servo_cpu_render_frame(
            timings.evaluate_scripts_us,
            timings.event_loop_us,
            timings.paint_us,
            timings.readback_us,
            timings.total_us,
            reused_cached_canvas,
        );
    } else {
        record_servo_gpu_render_frame(
            timings.evaluate_scripts_us,
            timings.event_loop_us,
            timings.paint_us,
            timings.total_us,
        );
    }
    trace!(
        ?session_id,
        width,
        height,
        update_count,
        update_bytes,
        frame_ready,
        emitted_cpu_frame,
        reused_cached_canvas,
        evaluate_scripts_us = timings.evaluate_scripts_us,
        event_loop_us = timings.event_loop_us,
        frame_wait_us = timings.frame_wait_us,
        paint_us = timings.paint_us,
        readback_us = timings.readback_us,
        total_us = timings.total_us,
        "Servo render stage timings"
    );
}

/// Where the result of a script lands while Servo's event loop spins.
type ScriptResult = Rc<RefCell<Option<Result<JSValue, JavaScriptEvaluationError>>>>;

/// A load that somebody waits for. The worker serves the other sessions
/// meanwhile and holds back the work for this one.
struct PendingLoad {
    step: LoadStep,
    time_left: Duration,
    response_tx: SyncSender<Result<()>>,
}

/// What a session waits for, with what it takes to go on afterwards.
enum LoadStep {
    /// The blank document of a new session.
    Open,
    Effect {
        url: Url,
    },
    /// A web page, for as long as `wanted` is there.
    Web {
        url: Url,
        page: Arc<ChosenPage>,
        wanted: Weak<()>,
    },
    /// Whether a script keeps the page busy, and why the page did not load if
    /// that is what raised the question. A page answers between two scripts,
    /// even if the answer is an error.
    AskIfBusy {
        answer: ScriptResult,
        load_error: Option<anyhow::Error>,
    },
}

impl LoadStep {
    const fn time_limit(&self) -> Duration {
        match self {
            Self::Open => WORKER_READY_TIMEOUT,
            Self::Effect { .. } => LOAD_TIMEOUT,
            Self::Web { .. } => URL_LOAD_TIMEOUT,
            Self::AskIfBusy { .. } => SCRIPT_TIMEOUT,
        }
    }
}

struct ServoSession {
    webview: Option<WebView>,
    rendering_context: Rc<dyn RenderingContext>,
    /// Starts Servo frames for this session's painter on each render tick.
    frame_clock: Rc<ServoFrameClock>,
    /// Consecutive ticks whose animation-frame wait timed out.
    animation_frame_misses: u32,
    delegate: Rc<HypercolorWebViewDelegate>,
    pending_load: Option<PendingLoad>,
    loaded_html_path: Option<PathBuf>,
    /// The web page in the webview. `None` for an effect.
    chosen_page: Option<Arc<ChosenPage>>,
    script_buffer: String,
    readback_buffers: ServoReadbackBuffers,
    #[cfg(feature = "servo-gpu-import")]
    gpu_import: ServoGpuImportBackend,
    loaded_at: Option<Instant>,
    renders_since_load: u64,
    /// Most recent successful readback, retained so ticks where Servo has
    /// nothing new to composite can skip `read_to_image` entirely. Cloning a
    /// `Canvas` is an Arc refcount bump (zero-copy), so repeated reuse costs
    /// nothing beyond the flag check.
    last_canvas: Option<Canvas>,
    consecutive_no_ready_frames: u32,
    /// The page loaded or was hidden since the last render tick, so Servo may
    /// still be painting a scene without it.
    page_unpainted: bool,
    /// Mirror of the webview's throttle state so render ticks only pay the
    /// embedder show or hide call when the state actually changes.
    throttled: bool,
}

impl ServoSession {
    /// How the pending load ended, or `None` while it goes on.
    fn load_outcome(&self, session_id: ServoSessionId) -> Option<Result<()>> {
        let load = self.pending_load.as_ref()?;
        let is_late = load.time_left.is_zero();
        let expected_url = match &load.step {
            LoadStep::Open => None,
            LoadStep::Effect { url } => Some(url.as_str()),
            LoadStep::Web { wanted, .. } if wanted.strong_count() == 0 => {
                return Some(Err(anyhow!("nobody waits for this page any more")));
            }
            LoadStep::Web { url, .. } => Some(url.as_str()),
            LoadStep::AskIfBusy { answer, .. } if answer.borrow().is_some() => {
                return Some(Ok(()));
            }
            LoadStep::AskIfBusy { .. } => return is_late.then(|| Err(PageBusy.into())),
        };

        let current_url = self.delegate.last_url();
        if self.delegate.is_page_loaded()
            && load_completion_url_matches(expected_url, current_url.as_deref())
        {
            self.delegate.take_page_loaded();
            debug!(
                ?session_id,
                current_url = current_url.as_deref().unwrap_or("<unknown>"),
                "Servo page load completed"
            );
            return Some(Ok(()));
        }
        if let Some(refusal) = self.delegate.refused_document() {
            return Some(Err(anyhow!(
                "the page leads to an address it may not open: {refusal}"
            )));
        }
        is_late.then(|| {
            let current_url = current_url.unwrap_or_else(|| "<unknown>".to_owned());
            let mut message = format!(
                "timed out waiting for Servo page load completion (expected_url={expected_url:?}, current_url={current_url})"
            );
            let recent_console = summarize_console_messages(
                &self
                    .delegate
                    .recent_console_messages(RECENT_CONSOLE_SAMPLE_SIZE),
                self.loaded_html_path.as_deref(),
            );
            if !recent_console.is_empty() {
                let _ = write!(message, "; recent console: {}", recent_console.join(" | "));
            }
            Err(anyhow!(message))
        })
    }

    /// Answer whoever waits for this page. A reply that is dropped instead
    /// reads as a dead worker, which ends every HTML effect.
    fn abandon_load(&mut self, reason: &'static str) {
        if let Some(load) = self.pending_load.take() {
            let _ = load.response_tx.send(Err(anyhow!(reason)));
        }
    }
}

#[derive(Default)]
struct ServoReadbackBuffers {
    retired_canvases: VecDeque<Canvas>,
}

impl ServoReadbackBuffers {
    fn take_buffer(&mut self, len: usize) -> Vec<u8> {
        let mut retained = VecDeque::with_capacity(self.retired_canvases.len());
        let mut reusable = None;

        while let Some(canvas) = self.retired_canvases.pop_front() {
            if reusable.is_none() && canvas.shared_ref_count() == 1 && canvas.rgba_len() == len {
                let (pixels, _copied) = canvas.into_rgba_bytes_with_copy_info();
                reusable = Some(pixels);
                continue;
            }

            if retained.len() < MAX_SERVO_READBACK_RETIREES {
                retained.push_back(canvas);
            }
        }

        self.retired_canvases = retained;
        reusable.unwrap_or_else(|| vec![0_u8; len])
    }

    fn retire_canvas(&mut self, canvas: Canvas) {
        self.retired_canvases.push_back(canvas);
        while self.retired_canvases.len() > MAX_SERVO_READBACK_RETIREES {
            self.retired_canvases.pop_front();
        }
    }
}

struct ServoWorkerRuntime {
    sessions: HashMap<ServoSessionId, ServoSession>,
    servo: Servo,
    platform: ServoPlatformHost,
    wake_signal: Arc<ServoWakeSignal>,
    /// When the pages that load last paid for their time.
    loads_charged_at: Instant,
}

impl ServoWorkerRuntime {
    #[allow(
        clippy::unnecessary_wraps,
        reason = "signature matches fallible construction used elsewhere in the worker; collapsing would force call-site churn"
    )]
    fn new() -> Result<Self> {
        install_rustls_provider();

        // Servo refuses every connection until this is set.
        net::guarded_connect::set_connection_policy(CONNECTION_POLICY);

        let wake_signal = Arc::new(ServoWakeSignal::default());
        let servo = ServoBuilder::default()
            .preferences(trimmed_servo_preferences())
            .event_loop_waker(Box::new(ServoEventLoopWaker::new(Arc::clone(&wake_signal))))
            .build();
        servo.set_delegate(Rc::new(PagelessLoads));
        Ok(Self {
            sessions: HashMap::new(),
            servo,
            platform: ServoPlatformHost::select(),
            wake_signal,
            loads_charged_at: Instant::now(),
        })
    }

    fn run(
        mut self,
        command_rx: Receiver<WorkerCommand>,
        client_state: Arc<ServoWorkerClientSharedState>,
    ) {
        let mut scheduler = ServoWorkerScheduler::default();
        client_state.set_wake_signal(Arc::clone(&self.wake_signal));

        loop {
            client_state.note_progress();
            let mut drained_to_empty = false;
            for _ in 0..SCHEDULER_DRAIN_LIMIT {
                match command_rx.try_recv() {
                    Ok(command) => {
                        client_state.note_command_dequeued(&command);
                        scheduler.push(command);
                    }
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                        drained_to_empty = true;
                        break;
                    }
                }
            }
            if drained_to_empty {
                for session_id in client_state.take_deferred_destroys() {
                    let (response_tx, _response_rx) = mpsc::sync_channel(1);
                    scheduler.push(WorkerCommand::DestroySession {
                        session_id,
                        response_tx,
                    });
                }
                if let Some(response_tx) = client_state.take_deferred_shutdown() {
                    scheduler.push(WorkerCommand::Shutdown { response_tx });
                }
            }

            self.advance_loads();

            let Some(work) = scheduler.next(|session_id| self.is_loading(session_id)) else {
                if !drained_to_empty {
                    continue;
                }
                if let Some(deadline) = self.next_load_deadline() {
                    self.wake_signal.wait_for_work(deadline);
                } else if let Ok(command) = command_rx.recv() {
                    client_state.note_command_dequeued(&command);
                    scheduler.push(command);
                } else {
                    break;
                }
                continue;
            };

            match work {
                ScheduledServoWork::Command(WorkerCommand::CreateSession {
                    session_id,
                    producer_role,
                    width,
                    height,
                    response_tx,
                }) => {
                    let opening = self.create_session(session_id, producer_role, width, height);
                    self.await_load(session_id, opening, response_tx);
                }
                ScheduledServoWork::Command(WorkerCommand::Load {
                    session_id,
                    html_path,
                    access,
                    console,
                    width,
                    height,
                    response_tx,
                }) => {
                    let loading =
                        self.load_effect(session_id, &html_path, access, console, width, height);
                    self.await_load(session_id, loading, response_tx);
                }
                ScheduledServoWork::Command(WorkerCommand::LoadUrl {
                    session_id,
                    url,
                    answers,
                    wanted,
                    width,
                    height,
                    response_tx,
                }) => {
                    let loading = if wanted.strong_count() == 0 {
                        Err(anyhow!("nobody waits for this page any more"))
                    } else {
                        self.load_url(session_id, &url, answers, wanted, width, height)
                    };
                    self.await_load(session_id, loading, response_tx);
                }
                ScheduledServoWork::Command(WorkerCommand::CheckPageBusy {
                    session_id,
                    response_tx,
                }) => {
                    let asking = self.ask_if_busy(session_id, None);
                    self.await_load(session_id, asking, response_tx);
                }
                ScheduledServoWork::Render(PendingRenderCommand {
                    session_id,
                    producer_role,
                    scripts,
                    frame_payloads,
                    width,
                    height,
                    mode,
                    submitted_at,
                    started,
                    response_tx,
                }) => {
                    // The submitter's stall clock starts here, not at
                    // submission: time spent behind other sessions' work
                    // is queue wait, and a render that never started
                    // cannot be the one that wedged the worker.
                    let started_at = started.mark();
                    record_servo_render_queue_wait(
                        producer_role,
                        started_at.saturating_duration_since(submitted_at),
                    );
                    let result = self.render_frame(
                        session_id,
                        &scripts,
                        &frame_payloads,
                        width,
                        height,
                        mode,
                    );
                    let _ = response_tx.send(result);
                }
                ScheduledServoWork::Command(WorkerCommand::DestroySession {
                    session_id,
                    response_tx,
                }) => {
                    let destroy_started = Instant::now();
                    let result = self.destroy_session(session_id);
                    record_servo_destroy_wait(destroy_started.elapsed());
                    let _ = response_tx.send(result);
                }
                ScheduledServoWork::Command(WorkerCommand::SetThrottled {
                    session_id,
                    throttled,
                }) => {
                    if let Err(error) = self.set_webview_throttled(session_id, throttled) {
                        debug!(?session_id, throttled, %error, "Skipped Servo webview throttle");
                    } else {
                        // Deliver the throttle to the page's script thread now
                        // rather than on the next render, which may be far off.
                        self.servo.spin_event_loop();
                    }
                }
                ScheduledServoWork::Command(WorkerCommand::HomeAnswersChanged) => {}
                ScheduledServoWork::Command(WorkerCommand::MemoryReport { response_tx }) => {
                    let result = self.memory_report();
                    let _ = response_tx.send(result);
                }
                ScheduledServoWork::Command(WorkerCommand::Shutdown { response_tx }) => {
                    let _ = response_tx.send(());
                    break;
                }
                ScheduledServoWork::Command(WorkerCommand::Render { .. }) => {
                    unreachable!("render commands are normalized into scheduled render work")
                }
            }
        }

        let Self {
            mut sessions,
            servo,
            ..
        } = self;
        for session in sessions.values_mut() {
            session.abandon_load("the Servo worker stopped while the page was loading");
        }
        drop(sessions);
        drop(servo);
    }

    fn create_session(
        &mut self,
        session_id: ServoSessionId,
        producer_role: ServoProducerRole,
        width: u32,
        height: u32,
    ) -> Result<LoadStep> {
        debug!(
            ?session_id,
            producer_role = producer_role.as_str(),
            width,
            height,
            "Creating Servo session"
        );
        if self.sessions.contains_key(&session_id) {
            bail!("Servo session {session_id:?} already exists");
        }

        #[cfg(feature = "servo-gpu-import")]
        let mut rendering_context_handle = self.create_rendering_context(width, height)?;
        #[cfg(not(feature = "servo-gpu-import"))]
        let rendering_context_handle = self.create_rendering_context(width, height)?;
        let frame_clock = Rc::new(ServoFrameClock::default());
        let rendering_context: Rc<dyn RenderingContext> = Rc::new(FrameClockRenderingContext::new(
            rendering_context_handle.rendering_context.clone(),
            Rc::clone(&frame_clock),
        ));
        #[cfg(feature = "servo-gpu-import")]
        let gpu_import = ServoGpuImportBackend::new(&mut rendering_context_handle);
        rendering_context.make_current().map_err(|error| {
            anyhow!("failed to make Servo rendering context current: {error:?}")
        })?;
        let delegate = Rc::new(HypercolorWebViewDelegate::new());
        let url = Url::parse("about:blank").context("failed to parse about:blank URL")?;
        let webview = Self::build_webview(
            &self.servo,
            Rc::clone(&rendering_context),
            delegate.clone(),
            url,
        );

        self.sessions.insert(
            session_id,
            ServoSession {
                webview: Some(webview),
                rendering_context,
                frame_clock,
                animation_frame_misses: 0,
                delegate,
                pending_load: None,
                loaded_html_path: None,
                chosen_page: None,
                script_buffer: String::new(),
                readback_buffers: ServoReadbackBuffers::default(),
                #[cfg(feature = "servo-gpu-import")]
                gpu_import,
                loaded_at: None,
                renders_since_load: 0,
                last_canvas: None,
                consecutive_no_ready_frames: 0,
                page_unpainted: true,
                // `build_webview` constructs the webview throttled.
                throttled: true,
            },
        );

        Ok(LoadStep::Open)
    }

    fn create_rendering_context(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<ServoRenderingContextHandle> {
        self.platform.create_rendering_context(width, height)
    }

    fn build_webview(
        servo: &Servo,
        rendering_context: Rc<dyn RenderingContext>,
        delegate: Rc<HypercolorWebViewDelegate>,
        url: Url,
    ) -> WebView {
        let webview = WebViewBuilder::new(servo, rendering_context)
            .delegate(delegate)
            .url(url)
            .build();
        apply_webview_throttle(&webview, true);
        webview
    }

    fn session(&self, session_id: ServoSessionId) -> Result<&ServoSession> {
        self.sessions
            .get(&session_id)
            .ok_or_else(|| anyhow!("Servo session {session_id:?} is not initialized"))
    }

    fn session_mut(&mut self, session_id: ServoSessionId) -> Result<&mut ServoSession> {
        self.sessions
            .get_mut(&session_id)
            .ok_or_else(|| anyhow!("Servo session {session_id:?} is not initialized"))
    }

    fn make_session_rendering_context_current(&self, session_id: ServoSessionId) -> Result<()> {
        let session = self.session(session_id)?;
        session
            .rendering_context
            .make_current()
            .map_err(|error| anyhow!("failed to make Servo GL context current: {error:?}"))?;
        session.rendering_context.prepare_for_rendering();
        Ok(())
    }

    fn active_webview(&self, session_id: ServoSessionId) -> Result<&WebView> {
        self.session(session_id)?
            .webview
            .as_ref()
            .ok_or_else(|| anyhow!("Servo webview is not initialized"))
    }

    /// Apply a webview throttle state, skipping the embedder call when the
    /// session is already in that state.
    fn set_webview_throttled(&mut self, session_id: ServoSessionId, throttled: bool) -> Result<()> {
        let session = self.session_mut(session_id)?;
        if session.throttled == throttled {
            return Ok(());
        }
        let webview = session
            .webview
            .as_ref()
            .ok_or_else(|| anyhow!("Servo webview is not initialized"))?;
        apply_webview_throttle(webview, throttled);
        session.throttled = throttled;
        session.page_unpainted |= throttled;
        Ok(())
    }

    /// Close every page that was opened with an answer the owner has taken
    /// back since. Its viewport finds that out by itself.
    fn close_withdrawn_pages(&mut self) {
        let withdrawn: Vec<ServoSessionId> = self
            .sessions
            .iter()
            .filter(|(_, session)| {
                session
                    .chosen_page
                    .as_ref()
                    .is_some_and(|page| page.lost_an_answer())
            })
            .map(|(session_id, _)| *session_id)
            .collect();
        for session_id in withdrawn {
            info!(
                ?session_id,
                "Closing a web page the owner no longer allows from home"
            );
            let _ = self.destroy_session(session_id);
        }
    }

    fn is_loading(&self, session_id: ServoSessionId) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(|session| session.pending_load.is_some())
    }

    /// The time limits of the pages that load.
    fn load_limits(&mut self) -> impl Iterator<Item = &mut Duration> {
        self.sessions
            .values_mut()
            .filter_map(|session| Some(&mut session.pending_load.as_mut()?.time_left))
    }

    /// When the next page runs out of time if nothing else happens.
    fn next_load_deadline(&mut self) -> Option<Instant> {
        let loads = u32::try_from(self.load_limits().count()).unwrap_or(u32::MAX);
        let shortest = self.load_limits().min()?;
        Some(Instant::now() + shortest.saturating_mul(loads))
    }

    /// Take the time since the last call off the limits of the pages that load,
    /// in equal shares. They compete for the same processor, so a page that
    /// would load in time by itself must not fail because of the others. No
    /// page waits longer than if they had taken turns.
    fn charge_loads(&mut self) {
        let now = Instant::now();
        let passed = now.duration_since(self.loads_charged_at);
        self.loads_charged_at = now;
        let loads = u32::try_from(self.load_limits().count()).unwrap_or(u32::MAX);
        for time_left in self.load_limits() {
            *time_left = time_left.saturating_sub(passed / loads);
        }
    }

    /// Reply once the load that started is over, or now if none did.
    fn await_load(
        &mut self,
        session_id: ServoSessionId,
        started: Result<LoadStep>,
        response_tx: SyncSender<Result<()>>,
    ) {
        self.charge_loads();
        match started.and_then(|step| Ok((step, self.session_mut(session_id)?))) {
            Ok((step, session)) => {
                session.pending_load = Some(PendingLoad {
                    time_left: step.time_limit(),
                    step,
                    response_tx,
                });
            }
            Err(error) => {
                let _ = response_tx.send(Err(error));
            }
        }
    }

    /// Let the pages that load get further, and finish those that are done.
    fn advance_loads(&mut self) {
        if self.load_limits().next().is_some() {
            self.servo.spin_event_loop();
        }
        // Before any load ends, so that it still pays its share of this spin.
        self.charge_loads();
        self.close_withdrawn_pages();
        let ended: Vec<_> = self
            .sessions
            .iter_mut()
            .filter_map(|(session_id, session)| {
                let outcome = session.load_outcome(*session_id)?;
                Some((*session_id, session.pending_load.take()?, outcome))
            })
            .collect();
        for (session_id, load, outcome) in ended {
            self.finish_load(session_id, load, outcome);
        }
    }

    fn finish_load(&mut self, session_id: ServoSessionId, load: PendingLoad, outcome: Result<()>) {
        let result = match load.step {
            LoadStep::Open => {
                if outcome.is_ok() {
                    debug!(?session_id, "Servo session ready");
                    #[cfg(feature = "servo-gpu-import")]
                    if let Ok(session) = self.session(session_id) {
                        session.gpu_import.trace_native_surface(session_id);
                    }
                } else {
                    let _ = self.destroy_session(session_id);
                }
                outcome
            }
            LoadStep::Effect { url } => outcome
                .context("failed to load Servo effect page")
                .and_then(|()| self.finish_effect(session_id, &url)),
            // Servo shows an error page of its own for an address it could not
            // reach, and calls that loaded.
            LoadStep::Web { url, page, .. } => match (page.refused_document(), outcome) {
                (Some(RefusedDocument::ByPage(refusal)), _) => Err(refusal.into()),
                (Some(RefusedDocument::ByOthers(address)), _) => Err(anyhow!(
                    "the page leads to an address it may not open: {address}"
                )),
                (None, Ok(())) => self.finish_url(session_id, &url),
                (None, Err(error)) => {
                    let asking = self.ask_if_busy(session_id, Some(error));
                    return self.await_load(session_id, asking, load.response_tx);
                }
            },
            LoadStep::AskIfBusy {
                load_error: None, ..
            } => outcome,
            LoadStep::AskIfBusy {
                load_error: Some(error),
                ..
            } => {
                let error = match outcome {
                    Ok(()) => error,
                    Err(_) => error.context(PageBusy),
                };
                Err(error.context("failed to load Servo URL"))
            }
        };
        let _ = load.response_tx.send(result);
    }

    fn navigate_webview(&mut self, session_id: ServoSessionId, url: Url) -> Result<()> {
        {
            #[cfg(feature = "servo-gpu-import")]
            self.clear_gpu_importer(session_id);
            let session = self.session_mut(session_id)?;
            session.delegate.reset_navigation_state();
            session.script_buffer.clear();
            session.readback_buffers = ServoReadbackBuffers::default();
            #[cfg(feature = "servo-gpu-import")]
            {
                session.gpu_import.reset_retry_state();
            }
            session.loaded_at = None;
            session.renders_since_load = 0;
            session.last_canvas = None;
            session.consecutive_no_ready_frames = 0;
            session.animation_frame_misses = 0;
            session.page_unpainted = true;
        }
        self.active_webview(session_id)?.load(url);
        Ok(())
    }

    fn load_effect(
        &mut self,
        session_id: ServoSessionId,
        html_path: &Path,
        access: PageAccess,
        console: Option<EffectConsoleSource>,
        width: u32,
        height: u32,
    ) -> Result<LoadStep> {
        self.resize_if_needed(session_id, width, height)?;
        let url = file_url_for_path(html_path)?;
        let session = self.session_mut(session_id)?;
        session.loaded_html_path = Some(html_path.to_path_buf());
        session.delegate.set_console_source(console);
        session.delegate.set_access(access);
        debug!(
            ?session_id,
            url = %url,
            width,
            height,
            path = %html_path.display(),
            "Loading Servo effect page"
        );
        self.navigate_webview(session_id, url.clone())?;
        Ok(LoadStep::Effect { url })
    }

    fn finish_effect(&mut self, session_id: ServoSessionId, url: &Url) -> Result<()> {
        self.session_mut(session_id)?.loaded_at = Some(Instant::now());
        let recent_console_entries = self
            .session(session_id)?
            .delegate
            .recent_console_messages(RECENT_CONSOLE_SAMPLE_SIZE);
        let recent_console = summarize_console_messages(
            &recent_console_entries,
            self.session(session_id)?.loaded_html_path.as_deref(),
        );
        if !recent_console.is_empty() {
            debug!(
                url = %url,
                recent_console = ?recent_console,
                "Recent console output while loading Servo effect page"
            );
        }
        if let Some(message) = find_initialization_failure_message(&recent_console_entries) {
            let loaded_html_path = self.session(session_id)?.loaded_html_path.clone();
            bail!(
                "effect initialization failed: {}",
                format_console_message(message, loaded_html_path.as_deref())
            );
        }
        #[cfg(feature = "servo-gpu-import")]
        self.warm_gpu_importer_if_available(session_id);
        Ok(())
    }

    fn load_url(
        &mut self,
        session_id: ServoSessionId,
        url: &str,
        answers: Answers,
        wanted: Weak<()>,
        width: u32,
        height: u32,
    ) -> Result<LoadStep> {
        self.resize_if_needed(session_id, width, height)?;
        let parsed_url = Url::parse(url).with_context(|| format!("failed to parse URL '{url}'"))?;
        let page = ChosenPage::open(self.active_webview(session_id)?.id(), &parsed_url, answers);
        let session = self.session_mut(session_id)?;
        session.loaded_html_path = None;
        session.chosen_page = Some(Arc::clone(&page));
        // Arbitrary web pages are not effects; their console stays out of
        // the effect journal.
        session.delegate.set_console_source(None);
        session
            .delegate
            .set_access(PageAccess::Web(Arc::clone(&page)));
        debug!(url = %parsed_url, "Loading Servo URL");
        self.navigate_webview(session_id, parsed_url.clone())?;
        Ok(LoadStep::Web {
            url: parsed_url,
            page,
            wanted,
        })
    }

    fn finish_url(&mut self, session_id: ServoSessionId, url: &Url) -> Result<()> {
        self.session_mut(session_id)?.loaded_at = Some(Instant::now());
        let recent_console = summarize_console_messages(
            &self
                .session(session_id)?
                .delegate
                .recent_console_messages(RECENT_CONSOLE_SAMPLE_SIZE),
            None,
        );
        if !recent_console.is_empty() {
            debug!(
                url = %url,
                recent_console = ?recent_console,
                "Recent console output while loading Servo URL"
            );
        }
        Ok(())
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "callers invoke with `?` alongside other fallible session ops; keeping the Result keeps the dispatch uniform"
    )]
    fn destroy_session(&mut self, session_id: ServoSessionId) -> Result<()> {
        let Some(mut session) = self.sessions.remove(&session_id) else {
            return Ok(());
        };
        session.abandon_load("the page was closed while it was loading");
        debug!(
            ?session_id,
            loaded_html_path = session
                .loaded_html_path
                .as_deref()
                .map_or_else(String::new, |path| path.display().to_string()),
            renders_since_load = session.renders_since_load,
            "Destroying Servo session"
        );

        #[cfg(feature = "servo-gpu-import")]
        session.gpu_import.clear_importer();
        if let Some(webview) = session.webview.take() {
            drop(webview);
            self.servo.spin_event_loop();
        }

        // Closing the page can leave another session's context current, and its
        // framebuffer would be deleted in place of this one's.
        if let Err(error) = session.rendering_context.make_current() {
            debug!(
                ?session_id,
                ?error,
                "Closing a Servo session without its own context"
            );
        }
        drop(session);
        Ok(())
    }

    fn render_frame(
        &mut self,
        session_id: ServoSessionId,
        scripts: &[String],
        frame_payloads: &[ServoFramePayload],
        width: u32,
        height: u32,
        mode: ServoRenderMode,
    ) -> Result<EffectRenderOutput> {
        let update_count = scripts.len() + frame_payloads.len();
        let update_bytes = scripts.iter().map(String::len).sum::<usize>()
            + frame_payloads
                .iter()
                .map(ServoFramePayload::len)
                .sum::<usize>();
        {
            let frame_start = Instant::now();
            let mut timings = ServoRenderStageTimings::default();
            self.resize_if_needed(session_id, width, height)?;
            self.make_session_rendering_context_current(session_id)?;
            let renders_since_load = self
                .session(session_id)?
                .renders_since_load
                .saturating_add(1);
            self.session_mut(session_id)?.renders_since_load = renders_since_load;

            // Show a parked page before this tick's evaluations reach it. A
            // page that received them while still hidden could stay unpainted
            // after showing, and every later readback came back empty.
            self.set_webview_throttled(session_id, false)?;

            if update_count > 0 {
                let evaluate_scripts_start = Instant::now();
                self.evaluate_render_updates(session_id, scripts, frame_payloads)?;
                timings.evaluate_scripts_us = elapsed_micros(evaluate_scripts_start);
            }

            // Let timers/RAF advance after this tick's control/audio injection.
            // Starting the frame first releases any readiness Servo is holding
            // for the refresh driver, so this spin reports it on this tick.
            let event_loop_start = Instant::now();
            self.session(session_id)?.frame_clock.start_frame();
            self.servo.spin_event_loop();
            timings.event_loop_us = elapsed_micros(event_loop_start);
            let frame_wait_start = Instant::now();
            if std::mem::take(&mut self.session_mut(session_id)?.page_unpainted) {
                self.await_painted_page(session_id)?;
            }
            let frame_ready = self.await_animation_frame(session_id, update_count)?;
            timings.frame_wait_us = elapsed_micros(frame_wait_start);
            if frame_ready {
                trace!("Servo delegate signaled new frame");
            }
            let consecutive_no_ready_frames = {
                let session = self.session_mut(session_id)?;
                if frame_ready {
                    session.consecutive_no_ready_frames = 0;
                } else {
                    session.consecutive_no_ready_frames =
                        session.consecutive_no_ready_frames.saturating_add(1);
                }
                session.consecutive_no_ready_frames
            };

            // Fast path for settled static pages. One missed delegate signal
            // is not enough: Servo can repaint changed content without first
            // calling `notify_new_frame_ready`, and RAF-driven effects can
            // otherwise look like every other frame is duplicated.
            if can_reuse_cached_canvas(
                frame_ready,
                update_count,
                consecutive_no_ready_frames,
                self.session(session_id)?.last_canvas.as_ref(),
                width,
                height,
            ) {
                let cached = self
                    .session(session_id)?
                    .last_canvas
                    .as_ref()
                    .expect("cached canvas presence should match reuse check");
                timings.total_us = elapsed_micros(frame_start);
                log_servo_render_stage_timings(
                    session_id,
                    width,
                    height,
                    update_count,
                    update_bytes,
                    frame_ready,
                    true,
                    true,
                    timings,
                );
                return Ok(EffectRenderOutput::Cpu(cached.clone()));
            }

            #[cfg(feature = "servo-gpu-import")]
            if mode.prefers_gpu()
                && let Some(cached) = self.session(session_id)?.gpu_import.cached_frame()
                && can_reuse_cached_gpu_frame(
                    mode.reuse_cached_gpu_frame_on_no_ready(),
                    frame_ready,
                    consecutive_no_ready_frames,
                    cached.width,
                    cached.height,
                    width,
                    height,
                )
            {
                let cached = cached.clone();
                timings.total_us = elapsed_micros(frame_start);
                log_servo_render_stage_timings(
                    session_id,
                    width,
                    height,
                    update_count,
                    update_bytes,
                    frame_ready,
                    false,
                    true,
                    timings,
                );
                return Ok(EffectRenderOutput::Gpu(cached));
            }

            let output = render_servo_framebuffer(self, session_id, mode, &mut timings)?;
            let output = match output {
                EffectRenderOutput::Cpu(canvas) => {
                    let session = self.session_mut(session_id)?;
                    #[cfg(feature = "servo-gpu-import")]
                    {
                        session.gpu_import.clear_cached_frame();
                    }
                    if should_reuse_cached_canvas_after_transparent_readback(
                        renders_since_load,
                        session.last_canvas.as_ref(),
                        &canvas,
                        width,
                        height,
                    ) {
                        let cached = session
                            .last_canvas
                            .as_ref()
                            .expect("cached canvas presence should match reuse check")
                            .clone();
                        session.readback_buffers.retire_canvas(canvas);
                        timings.total_us = elapsed_micros(frame_start);
                        log_servo_render_stage_timings(
                            session_id,
                            width,
                            height,
                            update_count,
                            update_bytes,
                            frame_ready,
                            true,
                            true,
                            timings,
                        );
                        return Ok(EffectRenderOutput::Cpu(cached));
                    }
                    let output_canvas = canvas.clone();
                    if let Some(previous) = session.last_canvas.replace(canvas) {
                        session.readback_buffers.retire_canvas(previous);
                    }
                    EffectRenderOutput::Cpu(output_canvas)
                }
                #[cfg(feature = "servo-gpu-import")]
                EffectRenderOutput::Gpu(frame) => {
                    let session = self.session_mut(session_id)?;
                    session.gpu_import.store_frame(frame.clone());
                    EffectRenderOutput::Gpu(frame)
                }
                EffectRenderOutput::Pending => EffectRenderOutput::Pending,
            };
            let emitted_cpu_frame = output.as_cpu_canvas().is_some();
            timings.total_us = elapsed_micros(frame_start);
            log_servo_render_stage_timings(
                session_id,
                width,
                height,
                update_count,
                update_bytes,
                frame_ready,
                emitted_cpu_frame,
                false,
                timings,
            );
            Ok(output)
        }
    }

    fn memory_report(&mut self) -> Result<ServoMemoryReportSnapshot> {
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        // The report arrives on whichever Servo thread finishes it, outside
        // any embedder channel, so Servo never wakes the worker for it.
        let response_tx = WakingSender::new(response_tx, Arc::clone(&self.wake_signal));
        let callback = GenericCallback::new(move |result: Result<MemoryReportResult, _>| {
            let result = result
                .map(ServoMemoryReportSnapshot::from_servo_result)
                .map_err(|error| anyhow!("Servo memory report callback failed: {error:?}"));
            response_tx.send(result);
        })
        .map_err(|error| anyhow!("failed to create Servo memory report callback: {error}"))?;

        self.servo.create_memory_report(callback);

        let deadline = Instant::now() + WORKER_READY_TIMEOUT;
        loop {
            match response_rx.try_recv() {
                Ok(result) => return result,
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("Servo memory report callback disconnected");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }

            self.servo.spin_event_loop();
            if Instant::now() >= deadline {
                bail!(
                    "timed out waiting for Servo memory report callback after {}ms",
                    WORKER_READY_TIMEOUT.as_millis()
                );
            }
            self.wake_signal.wait_until(deadline);
        }
    }

    fn evaluate_render_updates(
        &mut self,
        session_id: ServoSessionId,
        scripts: &[String],
        frame_payloads: &[ServoFramePayload],
    ) -> Result<()> {
        if scripts.is_empty() && frame_payloads.is_empty() {
            return Ok(());
        }

        let mut script_buffer = {
            let session = self.session_mut(session_id)?;
            std::mem::take(&mut session.script_buffer)
        };
        combined_script(&mut script_buffer, scripts, frame_payloads);
        let result = self
            .evaluate_script(session_id, &script_buffer, SCRIPT_TIMEOUT)
            .with_context(|| {
                format!(
                    "failed to evaluate render updates: {}",
                    render_update_preview(scripts, frame_payloads)
                )
            });
        self.session_mut(session_id)?.script_buffer = script_buffer;
        result
    }

    /// Reports whether Servo has a new frame for this session, waiting
    /// briefly when an animating page still owes one.
    ///
    /// The previous paint asked the page for an animation frame, and the
    /// script thread tends to flush that rendering update when this tick's
    /// script evaluation reaches it, so the frame can land just after the
    /// evaluation returns. Painting before it arrives repeats the previous
    /// frame. Sessions whose page keeps drawing nothing stop waiting after
    /// [`ANIMATION_FRAME_MISS_LIMIT`] misses and re-arm once a frame shows up
    /// on its own.
    fn await_animation_frame(
        &mut self,
        session_id: ServoSessionId,
        update_count: usize,
    ) -> Result<bool> {
        if self.session(session_id)?.delegate.take_frame_ready() {
            self.session_mut(session_id)?.animation_frame_misses = 0;
            return Ok(true);
        }
        let should_wait = update_count > 0
            && self.session(session_id)?.animation_frame_misses < ANIMATION_FRAME_MISS_LIMIT
            && self.active_webview(session_id)?.animating();
        if !should_wait {
            return Ok(false);
        }

        let deadline = Instant::now() + ANIMATION_FRAME_GRACE;
        let frame_ready = loop {
            // Servo may have asked for another frame start during this
            // tick's spins; readiness stays withheld until it gets one.
            self.session(session_id)?.frame_clock.start_frame();
            self.wake_signal.wait_until(deadline);
            self.servo.spin_event_loop();
            if self.session(session_id)?.delegate.take_frame_ready() {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
        };
        let session = self.session_mut(session_id)?;
        session.animation_frame_misses = if frame_ready {
            0
        } else {
            session.animation_frame_misses.saturating_add(1)
        };
        Ok(frame_ready)
    }

    /// Wait until Servo paints the page this session just loaded or showed.
    ///
    /// Showing a page only queues a new scene. Until `WebRender` has built
    /// it, every paint draws the scene from before, which after a park or a
    /// first load is empty. A readiness report cannot tell the two apart,
    /// because hiding the page announced a frame as well, so this looks at
    /// the pixels: an empty scene leaves the framebuffer fully transparent. A
    /// page that draws nothing looks the same, so the wait has a limit.
    fn await_painted_page(&mut self, session_id: ServoSessionId) -> Result<()> {
        let started = Instant::now();
        // Each paint uses up whatever frame was ready, so the next report
        // announces a newer one.
        self.session(session_id)?.delegate.take_frame_ready();
        let mut painted = self.paint_shows_page(session_id)?;
        let mut paints = 1_u32;
        // The first paint of a session also compiles shaders, which can
        // outlast the limit, so only the waiting after it counts.
        let deadline = Instant::now() + UNPAINTED_PAGE_GRACE;
        while !painted && Instant::now() < deadline {
            self.session(session_id)?.frame_clock.start_frame();
            self.wake_signal.wait_until(deadline);
            self.servo.spin_event_loop();
            if self.session(session_id)?.delegate.take_frame_ready() {
                painted = self.paint_shows_page(session_id)?;
                paints += 1;
            }
        }
        trace!(
            ?session_id,
            painted,
            paints,
            waited_us = elapsed_micros(started),
            "Waited for Servo to paint a page it loaded or showed"
        );
        Ok(())
    }

    /// Paint the session and report whether anything reached its framebuffer.
    fn paint_shows_page(&mut self, session_id: ServoSessionId) -> Result<bool> {
        self.make_session_rendering_context_current(session_id)?;
        self.active_webview(session_id)?.paint();
        let session = self.session_mut(session_id)?;
        let size = session.rendering_context.size();
        let width = i32::try_from(size.width).context("canvas width overflow for Servo paint")?;
        let height =
            i32::try_from(size.height).context("canvas height overflow for Servo paint")?;
        let canvas = read_framebuffer_into_canvas(session, width, height)?;
        let painted = canvas_has_visible_alpha(&canvas);
        session.readback_buffers.retire_canvas(canvas);
        Ok(painted)
    }

    fn resize_if_needed(&self, session_id: ServoSessionId, width: u32, height: u32) -> Result<()> {
        let new_size = PhysicalSize::new(width, height);
        let session = self.session(session_id)?;
        if session.rendering_context.size() == new_size {
            return Ok(());
        }

        session.rendering_context.resize(new_size);
        self.active_webview(session_id)?.resize(new_size);
        Ok(())
    }

    fn evaluate_script(
        &mut self,
        session_id: ServoSessionId,
        script: &str,
        timeout: Duration,
    ) -> Result<()> {
        let result = self
            .run_script(session_id, script, timeout)?
            .ok_or_else(|| anyhow!("timed out waiting for JavaScript callback"))?;
        result.map(|_| ()).map_err(|error| {
            let session = self.session(session_id).ok();
            let recent_console = session.map_or_else(Vec::new, |session| {
                summarize_console_messages(
                    &session
                        .delegate
                        .recent_console_messages(RECENT_CONSOLE_SAMPLE_SIZE),
                    session.loaded_html_path.as_deref(),
                )
            });
            let mut message = format!("javascript evaluation failed: {error:?}");
            if !recent_console.is_empty() {
                let _ = write!(message, "; recent console: {}", recent_console.join(" | "));
            }
            anyhow!(message)
        })
    }

    /// Find out whether a script keeps the page busy, which `load_error` may
    /// come from.
    fn ask_if_busy(
        &self,
        session_id: ServoSessionId,
        load_error: Option<anyhow::Error>,
    ) -> Result<LoadStep> {
        Ok(LoadStep::AskIfBusy {
            answer: self.start_script(session_id, "0")?,
            load_error,
        })
    }

    fn start_script(&self, session_id: ServoSessionId, script: &str) -> Result<ScriptResult> {
        let result_slot = ScriptResult::default();
        let callback_slot = Rc::clone(&result_slot);
        self.active_webview(session_id)?
            .evaluate_javascript(script, move |result| {
                *callback_slot.borrow_mut() = Some(result);
            });
        Ok(result_slot)
    }

    /// Run a script and wait for its result, or for `None` at the timeout.
    fn run_script(
        &mut self,
        session_id: ServoSessionId,
        script: &str,
        timeout: Duration,
    ) -> Result<Option<Result<JSValue, JavaScriptEvaluationError>>> {
        let result_slot = self.start_script(session_id, script)?;
        let deadline = Instant::now() + timeout;
        loop {
            self.servo.spin_event_loop();
            let result = result_slot.borrow_mut().take();
            if result.is_some() || Instant::now() >= deadline {
                return Ok(result);
            }
            self.wake_signal.wait_until(deadline);
        }
    }
}

#[cfg(feature = "servo-gpu-import")]
impl ServoWorkerRuntime {
    fn warm_gpu_importer_if_available(&mut self, session_id: ServoSessionId) {
        if let Ok(session) = self.session_mut(session_id) {
            let size = session.rendering_context.size();
            session
                .gpu_import
                .warm_if_available(size.width, size.height);
        }
    }

    fn import_gpu_frame(
        &mut self,
        session_id: ServoSessionId,
        width: u32,
        height: u32,
    ) -> Result<ImportedEffectFrame> {
        let (loaded_html_path, loaded_at, renders_since_load) = {
            let session = self.session(session_id)?;
            (
                session.loaded_html_path.clone(),
                session.loaded_at,
                session.renders_since_load,
            )
        };
        let context = ServoGpuImportSessionContext {
            session_id,
            loaded_html_path: loaded_html_path.as_deref(),
            loaded_at,
            renders_since_load,
        };
        self.session_mut(session_id)?
            .gpu_import
            .import_frame(context, width, height)
    }

    fn clear_gpu_importer(&mut self, session_id: ServoSessionId) {
        if let Ok(session) = self.session_mut(session_id) {
            session.gpu_import.clear_importer();
        }
    }
}

#[cfg(feature = "servo-gpu-import")]
fn present_after_gpu_import_skip(runtime: &ServoWorkerRuntime, session_id: ServoSessionId) {
    if let Ok(session) = runtime.session(session_id) {
        if let Err(error) = session.rendering_context.make_current() {
            debug!(
                ?error,
                "Servo present skipped because context could not be made current"
            );
            return;
        }
        session.rendering_context.present();
    }
}

fn render_servo_framebuffer(
    runtime: &mut ServoWorkerRuntime,
    session_id: ServoSessionId,
    mode: ServoRenderMode,
    timings: &mut ServoRenderStageTimings,
) -> Result<EffectRenderOutput> {
    #[cfg(not(feature = "servo-gpu-import"))]
    let _ = mode;

    let paint_start = Instant::now();
    runtime.make_session_rendering_context_current(session_id)?;
    runtime.active_webview(session_id)?.paint();
    timings.paint_us = elapsed_micros(paint_start);

    let size = runtime.session(session_id)?.rendering_context.size();
    let width_i32 =
        i32::try_from(size.width).context("canvas width overflow for Servo readback")?;
    let height_i32 =
        i32::try_from(size.height).context("canvas height overflow for Servo readback")?;

    #[cfg(feature = "servo-gpu-import")]
    if mode.prefers_gpu() {
        let auto_import = matches!(
            super::servo_gpu_import_mode(),
            hypercolor_types::config::ServoGpuImportMode::Auto
        );
        let retry_delay = if auto_import {
            let now = Instant::now();
            runtime.session(session_id)?.gpu_import.retry_delay(now)
        } else {
            None
        };

        if let Some(retry_delay) = retry_delay {
            let retry_ms = duration_millis_u64(retry_delay);
            let session = runtime.session(session_id)?;
            trace!(
                ?session_id,
                retry_ms,
                page_age_ms = session
                    .loaded_at
                    .map(|loaded_at| duration_millis_u64(loaded_at.elapsed())),
                renders_since_load = session.renders_since_load,
                transient_failures = session.gpu_import.transient_failures(),
                "Servo GPU framebuffer import retry cooling down after transient failure"
            );
            present_after_gpu_import_skip(runtime, session_id);
            return Err(ServoFrameUnavailable::new(
                "transient_retry_cooldown",
                "gpu import retry is cooling down".to_owned(),
                retry_ms,
            )
            .into());
        }
        match import_servo_framebuffer_into_wgpu(runtime, session_id, size.width, size.height) {
            Ok(frame) => {
                let session = runtime.session_mut(session_id)?;
                session.gpu_import.note_success();
                record_imported_frame(&frame);
                super::servo_gpu_import_note_success();
                runtime.session(session_id)?.rendering_context.present();
                return Ok(EffectRenderOutput::Gpu(frame));
            }
            Err(error) => {
                if error.downcast_ref::<ServoFrameUnavailable>().is_some() {
                    present_after_gpu_import_skip(runtime, session_id);
                    return Err(error);
                }
                let reason = classify_servo_gpu_import_error(&error);
                let detail = servo_gpu_import_failure_detail(&error);
                let transient = servo_gpu_import_failure_is_transient(reason);
                let retry_ms = if transient && auto_import {
                    let session = runtime.session_mut(session_id)?;
                    Some(session.gpu_import.schedule_transient_retry())
                } else {
                    None
                };
                let cooldown_ms = if transient {
                    None
                } else {
                    super::servo_gpu_import_note_failure().map(duration_millis_u64)
                };

                if servo_gpu_import_failure_should_clear_importer(reason) {
                    runtime.clear_gpu_importer(session_id);
                }

                if transient && auto_import {
                    record_servo_gpu_import_failure(reason, false);
                    let session = runtime.session(session_id)?;
                    let page_age_ms = session
                        .loaded_at
                        .map(|loaded_at| duration_millis_u64(loaded_at.elapsed()));
                    debug!(
                        %error,
                        detail = detail.as_str(),
                        ?session_id,
                        reason = reason.as_str(),
                        width = size.width,
                        height = size.height,
                        retry_ms,
                        page_age_ms,
                        renders_since_load = session.renders_since_load,
                        transient_failures = session.gpu_import.transient_failures(),
                        has_cached_canvas = session.last_canvas.is_some(),
                        "Servo GPU framebuffer import hit transient GL state; deferring frame until retry"
                    );
                    present_after_gpu_import_skip(runtime, session_id);
                    return Err(ServoFrameUnavailable::new(
                        reason.as_str(),
                        detail,
                        retry_ms.expect("transient auto import failures should schedule retry"),
                    )
                    .into());
                }

                let allow_cpu_fallback = auto_import;
                record_servo_gpu_import_failure(reason, allow_cpu_fallback);

                if !allow_cpu_fallback {
                    warn!(
                        %error,
                        detail = detail.as_str(),
                        reason = reason.as_str(),
                        transient,
                        retry_ms,
                        cooldown_ms,
                        "Servo GPU framebuffer import failed; refusing CPU readback fallback"
                    );
                    present_after_gpu_import_skip(runtime, session_id);
                    return Err(error).context(
                        "Servo GPU framebuffer import failed without CPU readback fallback",
                    );
                }
                if transient {
                    debug!(
                        %error,
                        detail = detail.as_str(),
                        reason = reason.as_str(),
                        retry_ms,
                        "Servo GPU framebuffer import hit transient GL state; falling back to CPU readback"
                    );
                } else {
                    warn!(
                        %error,
                        detail = detail.as_str(),
                        reason = reason.as_str(),
                        cooldown_ms,
                        "Servo GPU framebuffer import failed; falling back to CPU readback"
                    );
                }
            }
        }
    }

    let readback_start = Instant::now();
    let canvas = {
        let session = runtime.session_mut(session_id)?;
        let canvas = read_framebuffer_into_canvas(session, width_i32, height_i32)?;
        session.rendering_context.present();
        canvas
    };
    timings.readback_us = elapsed_micros(readback_start);
    Ok(EffectRenderOutput::Cpu(canvas))
}

#[cfg(feature = "servo-gpu-import")]
fn import_servo_framebuffer_into_wgpu(
    runtime: &mut ServoWorkerRuntime,
    session_id: ServoSessionId,
    width: u32,
    height: u32,
) -> Result<ImportedEffectFrame> {
    runtime
        .import_gpu_frame(session_id, width, height)
        .context("failed to import Servo framebuffer into wgpu")
}

#[cfg(feature = "servo-gpu-import")]
fn duration_millis_u64(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

fn load_completion_url_matches(expected_url: Option<&str>, current_url: Option<&str>) -> bool {
    let Some(expected_url) = expected_url else {
        return true;
    };
    let Some(current_url) = current_url else {
        return false;
    };
    if current_url == expected_url {
        return true;
    }

    // Arbitrary webpages often redirect to canonical hosts, locale paths, or
    // consent/login URLs. Once the fresh webview reports a completed load on a
    // non-blank document, treat it as success instead of timing out forever on
    // an exact-URL mismatch.
    !current_url.eq_ignore_ascii_case("about:blank")
}

#[cfg(test)]
pub(super) mod test_support;

#[cfg(test)]
mod tests;
