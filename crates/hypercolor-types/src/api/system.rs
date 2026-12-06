//! System API contracts for daemon identity, operational status, and inputs.

use serde::{Deserialize, Serialize};

use crate::scheduling::CpuScheduling;

pub mod audit;
pub mod conflicts;
pub mod gpu_timing;
pub mod openrgb;
pub use audit::*;
pub use conflicts::*;
pub use gpu_timing::*;
pub use openrgb::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemStatus {
    pub running: bool,
    pub version: String,
    pub config_path: String,
    pub data_dir: String,
    pub cache_dir: String,
    pub uptime_seconds: u64,
    pub device_count: usize,
    pub effect_count: usize,
    pub scene_count: usize,
    pub active_effect: Option<String>,
    pub active_scene: Option<String>,
    pub active_scene_snapshot_locked: bool,
    pub global_brightness: u8,
    pub audio_available: bool,
    pub capture_available: bool,
    pub screen_capture_capacity: ScreenCaptureCapacityStatus,
    pub input: InputStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub macos_daemon_ownership: Option<MacosDaemonOwnershipStatus>,
    pub compositor_acceleration: RenderAccelerationStatus,
    pub render_loop: RenderLoopStatus,
    /// Supervised render thread health. Absent from older daemons.
    #[serde(default)]
    pub render_supervision: RenderSupervisionStatus,
    /// CPU scheduling of the daemon's main thread, which every render and
    /// worker thread inherits. Absent where the platform does not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_scheduling: Option<CpuScheduling>,
    pub session_performance: SessionPerformanceStatus,
    pub latest_frame: Option<LatestFrameStatus>,
    pub effect_health: EffectHealthStatus,
    pub preview_runtime: PreviewRuntimeStatus,
    pub event_bus_subscribers: usize,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SessionPerformanceStatus {
    pub input_stage: LatencyPercentilesStatus,
    pub full_frame_cpu_copies: FullFrameCopySessionStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct LatencyPercentilesStatus {
    pub sample_count: u64,
    pub avg_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cumulative_histogram: Option<LatencyHistogramStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct LatencyHistogramStatus {
    pub bucket_width_us: u32,
    pub overflow_bucket_index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_frame_token: Option<u64>,
    pub buckets: Vec<LatencyHistogramBucketStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct LatencyHistogramBucketStatus {
    pub bucket_index: u32,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct FullFrameCopySessionStatus {
    pub count: u64,
    pub frames: u64,
    pub bytes: u64,
}

/// Installed byte fences for transactional screen publication admission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ScreenCaptureCapacityStatus {
    pub admission_enforced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical_transition_byte_capacity: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical_transition_backend_capacity: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical_reserved_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical_available_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steady_total_byte_budget: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steady_total_backend_capacity: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steady_publication_byte_budget: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition_publication_backend_capacity: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_retained_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_peak_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_weighted_work_units_per_frame: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_weighted_work_units_per_second: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_parallel_capacity_per_second: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_serial_capacity_per_second: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_worker_count: Option<u64>,
}

impl ScreenCaptureCapacityStatus {
    /// Build a status snapshot for hosts without enforced capture capacity.
    #[must_use]
    pub const fn without_capacity(admission_enforced: bool) -> Self {
        Self {
            admission_enforced,
            physical_transition_byte_capacity: None,
            physical_transition_backend_capacity: None,
            physical_reserved_bytes: None,
            physical_available_bytes: None,
            steady_total_byte_budget: None,
            steady_total_backend_capacity: None,
            steady_publication_byte_budget: None,
            transition_publication_backend_capacity: None,
            analysis_width: None,
            analysis_height: None,
            analysis_retained_bytes: None,
            analysis_peak_bytes: None,
            analysis_weighted_work_units_per_frame: None,
            analysis_weighted_work_units_per_second: None,
            analysis_parallel_capacity_per_second: None,
            analysis_serial_capacity_per_second: None,
            analysis_worker_count: None,
        }
    }
}

/// Host keyboard/mouse capture health, for consent and remediation UX.
///
/// `enabled` is the consent config gate. `host_capturing` is true when a
/// host backend is actively reading device nodes. `devices_denied` counts
/// input nodes present but unreadable (udev rules missing), the signal
/// that distinguishes "input is off" from "input is on but blocked".
///
/// `degraded` carries the failures the counters cannot express. Windows has no
/// per-device denial to count: either the process has a visible window station
/// and sees input, or it does not, and that is a session-level fact rather than
/// a per-node one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct InputStatus {
    pub enabled: bool,
    pub host_capture_registered: bool,
    pub host_capturing: bool,
    pub devices_opened: usize,
    pub devices_denied: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<String>,
    pub backends: Vec<String>,
    pub source_graph_generation: u64,
    pub sources: Vec<InputSourceStatus>,
}

/// Structured source issue safe for operational status surfaces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct InputSourceIssueStatus {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
    pub retryable: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MacosCapabilityOwner {
    AppSidecar,
    App,
    LaunchdService,
    HomebrewService,
    Broker,
    #[default]
    Standalone,
}

impl MacosCapabilityOwner {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AppSidecar => "app_sidecar",
            Self::App => "app",
            Self::LaunchdService => "launchd_service",
            Self::HomebrewService => "homebrew_service",
            Self::Broker => "broker",
            Self::Standalone => "standalone",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MacosDaemonOwnerConflictStatus {
    pub active: MacosCapabilityOwner,
    pub contender: MacosCapabilityOwner,
    pub observed_at_ms: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MacosDaemonHandoverPhase {
    #[default]
    Prepared,
    AutostartsConfigured,
    StopRequested,
    OutgoingOwnerStopped,
    AwaitingGuardRelease,
    GuardReleased,
    StartRequested,
    RequestedOwnerStarted,
    CommitPending,
    Committed,
    RollbackPending,
    RollbackAutostartsRestored,
    RollbackStopRequested,
    RollbackOwnerStopped,
    RollbackAwaitingGuardRelease,
    RollbackGuardReleased,
    RollbackStartRequested,
    PriorOwnerStarted,
    RollbackCommitPending,
    RolledBack,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MacosDaemonOwnerRecoveryRequiredStatus {
    pub requested_owner: MacosCapabilityOwner,
    pub prior_owner: MacosCapabilityOwner,
    pub phase: MacosDaemonHandoverPhase,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MacosDaemonOwnershipStatus {
    pub active_owner: MacosCapabilityOwner,
    pub owner_epoch: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<MacosDaemonOwnerConflictStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_required: Option<MacosDaemonOwnerRecoveryRequiredStatus>,
}

/// Lock-free lifecycle and freshness status for one input source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "source policy and lifecycle flags are independent diagnostics"
)]
pub struct InputSourceStatus {
    pub source_id: String,
    pub kind: String,
    pub backend: String,
    pub configured: bool,
    pub consented: bool,
    pub demanded: bool,
    pub active_consumer_count: usize,
    pub state: String,
    pub freshness: String,
    pub source_graph_generation: u64,
    pub session_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sample_age_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness_remaining_ms: Option<u64>,
    pub resource_count: usize,
    pub denied_resource_count: usize,
    /// Effective issue, with freshness taking precedence while stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<InputSourceIssueStatus>,
    /// User-action issue kept distinct from lifecycle and freshness failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_issue: Option<InputSourceIssueStatus>,
    /// Bounded, display-safe backend diagnostics for settings surfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<crate::source_status::SourceDiagnosticsEnvelope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle_issue: Option<InputSourceIssueStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freshness_issue: Option<InputSourceIssueStatus>,
    pub retired: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RenderLoopStatus {
    pub state: String,
    pub fps_tier: String,
    pub target_fps: u32,
    pub ceiling_fps: u32,
    pub capacity_fps: f64,
    pub delivered_fps: f64,
    pub actual_fps: f64,
    pub consecutive_misses: u32,
    pub total_frames: u64,
    /// Whether anything consumes rendered frames, and why the loop parked
    /// when nothing does. Absent from older daemons.
    #[serde(default)]
    pub output_demand: RenderOutputDemandStatus,
}

/// Output demand: what consumes the render loop's frames.
///
/// The render loop renders only while something consumes its output: a
/// connected device, a display, a preview or canvas stream, a capture, or
/// an explicit demand hold. With none of those it parks, renders nothing,
/// and resumes at its current tier the moment a consumer appears.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RenderOutputDemandStatus {
    /// Whether the render loop is parked because nothing consumes its frames.
    pub parked: bool,
    /// Why the render loop is producing no frames, when it is parked.
    /// `no_output_consumers` while parked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_reason: Option<String>,
    /// How long the loop has been parked, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_ms: Option<u64>,
    /// Connected devices that receive frames. Simulated displays count only
    /// while previewed, through `demand_holds`.
    pub output_devices: u32,
    /// Live receivers on the frame, canvas, preview, spectrum, and per-zone
    /// canvas streams, including in-flight canvas captures.
    pub stream_receivers: u32,
    /// Stream and diagnostic consumers of host input events, which the
    /// render loop republishes.
    pub input_event_streams: u32,
    /// Explicit demand holds, such as display output for previewed
    /// simulated displays.
    pub demand_holds: u32,
    /// How many times the loop has parked since the daemon started.
    pub parks_total: u64,
    /// What last woke the loop from a park: `output_consumer`,
    /// `scene_transaction`, `producer_state`, or `render_loop_state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_wake_reason: Option<String>,
}

/// Health and recovery state of the supervised render thread.
///
/// The render thread restarts its pipeline in-process after a panic or an
/// error exit, within a bounded budget, and the daemon exits so its
/// service manager restarts it once that budget runs out or the compositor
/// GPU device is lost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RenderSupervisionStatus {
    /// `not_started`, `starting`, `running`, `restarting`, `terminating`,
    /// or `stopped`.
    pub phase: String,
    /// In-process pipeline restarts since the daemon started.
    pub restarts_total: u64,
    /// Failures since the pipeline last ran past its stable uptime.
    pub consecutive_failures: u32,
    /// Restarts the budget allows within its window.
    pub max_restarts: u32,
    /// Milliseconds since the render loop last completed a frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_frame_age_ms: Option<u64>,
    /// The latest render failure in this daemon run, or else the one the
    /// previous run recorded in the state directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<RenderFailureStatus>,
    /// Uncaptured wgpu errors and device losses since the daemon started.
    #[serde(default)]
    pub gpu_errors: GpuErrorStatus,
}

/// One render failure, as the supervisor recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RenderFailureStatus {
    /// `panic`, `input_pump_terminated`, `input_pump_restart_failed`,
    /// `pipeline_rebuild_failed`, or `gpu_device_lost`.
    pub kind: String,
    /// The panic message or error chain. Empty when the caller may not
    /// read private diagnostics.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// RFC 3339 UTC time of the failure.
    pub occurred_at: String,
    /// `restart`, `terminate_process`, `daemon_stopping`, `process_abort`,
    /// or `awaiting_supervisor`.
    pub action: String,
    /// Restarts counted in the budget window by this failure.
    pub restart_attempt: u32,
    /// Whether this daemon run recorded the failure, as opposed to an
    /// earlier run whose record survived in the state directory.
    pub current_process: bool,
}

/// Uncaptured wgpu errors and device losses since the daemon started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GpuErrorStatus {
    pub validation_errors: u64,
    pub out_of_memory_errors: u64,
    pub internal_errors: u64,
    pub device_lost: u64,
    /// `device: kind: message` of the most recent one. Absent when there
    /// was none, or when the caller may not read private diagnostics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RenderAccelerationStatus {
    pub requested_mode: String,
    pub effective_mode: String,
    pub fallback_reason: Option<String>,
    pub servo_gpu_import_mode: String,
    pub servo_gpu_import_attempting: bool,
    pub gpu_probe: Option<GpuCompositorProbeStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GpuCompositorProbeStatus {
    pub adapter_name: String,
    pub adapter_device_type: String,
    pub backend: String,
    pub texture_format: String,
    pub max_texture_dimension_2d: u32,
    pub max_storage_textures_per_shader_stage: u32,
    pub software_adapter_reason: Option<String>,
    pub servo_gpu_import_backend_compatible: bool,
    pub servo_gpu_import_backend_reason: Option<String>,
    pub linux_servo_gpu_import_backend_compatible: bool,
    pub linux_servo_gpu_import_backend_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct LatestFrameStatus {
    pub frame_token: u64,
    pub compositor_backend: String,
    pub output_frame_source: String,
    pub output_reuses_published_frame: bool,
    pub output_brightness_bits: u32,
    pub output_brightness_generation: u64,
    pub output_routing_signature: u64,
    pub output_zone_shape_signature: u64,
    pub output_unassigned_behavior_generation: u64,
    pub devices_written: u32,
    pub total_leds: u32,
    pub gpu_zone_sampling: bool,
    /// Scene zones whose LEDs sample their own zone texture on the GPU; the
    /// `gpu_sample_*` flags say whether this frame's sample landed. Zero
    /// when the frame sampled no per-zone set (a single-zone scene, or the
    /// CPU backend). Absent from older daemons.
    #[serde(default)]
    pub gpu_sampled_zone_count: u32,
    /// Scene zones whose LEDs sampled a CPU-backed zone frame on the CPU.
    /// Zero when the frame sampled no per-zone set. Absent from older
    /// daemons.
    #[serde(default)]
    pub cpu_sampled_zone_count: u32,
    /// Scene zones with no frame to sample, whose LEDs held their published
    /// colors or went black. Zero when the frame sampled no per-zone set.
    /// Absent from older daemons.
    #[serde(default)]
    pub held_zone_count: u32,
    /// Texture passes the GPU sampler encoded for the frame's LEDs: one per
    /// sampled zone texture, plus one when unassigned fallback outputs ride
    /// along. Zero when the sample cache answered or nothing dispatched.
    /// Absent from older daemons.
    #[serde(default)]
    pub gpu_sampling_passes: u32,
    /// Scene zones whose layers matched their held frame, so they skipped
    /// composing this frame. Absent from older daemons.
    #[serde(default)]
    pub zone_composition_skips: u32,
    pub gpu_sample_deferred: bool,
    pub gpu_sample_stale: bool,
    pub gpu_sample_retry_hit: bool,
    pub gpu_sample_queue_saturated: bool,
    pub gpu_sample_wait_blocked: bool,
    pub gpu_sample_cpu_fallback: bool,
    pub preview_surface: bool,
    pub scene_canvas_forced_surface: bool,
    pub cpu_readback_skipped: bool,
    pub gpu_readback_failed: bool,
    pub total_ms: f64,
    pub wake_late_ms: f64,
    pub jitter_ms: f64,
    pub frame_age_ms: f64,
    pub input_sampling_ms: f64,
    pub producer_ms: f64,
    pub producer_render_ms: f64,
    #[serde(rename = "producer_preview_compose_ms")]
    pub producer_scene_compose_ms: f64,
    pub composition_ms: f64,
    pub effect_rendering_ms: f64,
    pub spatial_sampling_ms: f64,
    pub device_output_ms: f64,
    pub preview_postprocess_ms: f64,
    pub event_bus_ms: f64,
    pub coordination_overhead_ms: f64,
    pub publish_frame_data_ms: f64,
    pub publish_zone_canvas_ms: f64,
    pub publish_preview_ms: f64,
    pub publish_events_ms: f64,
    pub logical_layer_count: u32,
    pub render_zone_count: u32,
    pub full_frame_copy_count: u32,
    pub full_frame_copy_kb: f64,
    pub producer_full_frame_copy_count: u32,
    pub producer_full_frame_copy_kb: f64,
    pub producer_full_frame_copy_reason: Option<String>,
    pub publication_full_frame_copy_count: u32,
    pub publication_full_frame_copy_kb: f64,
    pub publication_full_frame_copy_reason: Option<String>,
    pub output_errors: u32,
    pub render_surfaces: RenderSurfaceStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RenderSurfaceStatus {
    pub canvas_receivers: u32,
    pub scene_pool_slot_count: u32,
    pub scene_pool_free_slots: u32,
    pub scene_pool_published_slots: u32,
    pub scene_pool_dequeued_slots: u32,
    pub direct_pool_slot_count: u32,
    pub direct_pool_free_slots: u32,
    pub direct_pool_published_slots: u32,
    pub direct_pool_dequeued_slots: u32,
    pub preview_pool_slot_count: u32,
    pub preview_pool_free_slots: u32,
    pub preview_pool_published_slots: u32,
    pub preview_pool_dequeued_slots: u32,
    pub compositor_pool_slot_count: u32,
    pub compositor_pool_free_slots: u32,
    pub compositor_pool_published_slots: u32,
    pub compositor_pool_dequeued_slots: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct EffectHealthStatus {
    #[serde(default)]
    pub gpu_pass_timings: GpuPassTimingsStatus,
    #[serde(default)]
    pub gpu_transfers: GpuTransferStatus,
    pub errors_total: u64,
    pub fallbacks_applied_total: u64,
    pub producer_gpu_readback_failures_total: u64,
    pub servo_soft_stalls_total: u64,
    pub servo_breaker_opens_total: u64,
    pub servo_session_creates_total: u64,
    pub servo_session_create_failures_total: u64,
    pub servo_session_create_wait_total_ms: f64,
    pub servo_session_create_wait_max_ms: f64,
    pub servo_page_loads_total: u64,
    pub servo_page_load_failures_total: u64,
    pub servo_page_load_wait_total_ms: f64,
    pub servo_page_load_wait_max_ms: f64,
    pub servo_detached_destroys_total: u64,
    pub servo_detached_destroy_failures_total: u64,
    pub servo_render_requests_total: u64,
    pub servo_render_queue_wait_total_ms: f64,
    pub servo_render_queue_wait_max_ms: f64,
    pub servo_render_scene_requests_total: u64,
    pub servo_render_scene_queue_wait_total_ms: f64,
    pub servo_render_scene_queue_wait_max_ms: f64,
    pub servo_render_display_requests_total: u64,
    pub servo_render_display_queue_wait_total_ms: f64,
    pub servo_render_display_queue_wait_max_ms: f64,
    pub servo_render_cpu_frames_total: u64,
    pub servo_render_cached_frames_total: u64,
    pub servo_render_gpu_frames_total: u64,
    pub servo_gpu_import_failures_total: u64,
    pub servo_gpu_import_fallbacks_total: u64,
    pub servo_gpu_import_fallback_reason: Option<String>,
    pub servo_gpu_import_windows_sync_mode: Option<String>,
    pub servo_gpu_import_stale_frame_total: u64,
    pub servo_gpu_import_adapter_mismatch_total: u64,
    pub servo_gpu_import_slot_count: u64,
    pub servo_gpu_import_pending_slots: u64,
    pub servo_gpu_import_pending_slots_max: u64,
    pub servo_gpu_import_completed_slots: u64,
    pub servo_gpu_import_available_slots: u64,
    pub servo_gpu_import_available_slots_min: u64,
    pub servo_gpu_import_oldest_pending_age_max_ms: f64,
    pub servo_gpu_import_blit_total_ms: f64,
    pub servo_gpu_import_blit_max_ms: f64,
    pub servo_gpu_import_sync_total_ms: f64,
    pub servo_gpu_import_sync_max_ms: f64,
    pub servo_gpu_import_total_ms: f64,
    pub servo_gpu_import_max_ms: f64,
    pub producer_cpu_frames_total: u64,
    pub producer_gpu_frames_total: u64,
    pub producer_gpu_cpu_materialization_blocked_total: u64,
    pub sparkleflinger_gpu_source_upload_skipped_total: u64,
    pub sparkleflinger_media_texture_allocations_total: u64,
    pub sparkleflinger_media_texture_upload_bytes_total: u64,
    pub sparkleflinger_display_finalize_rgba_attempts_total: u64,
    pub sparkleflinger_display_finalize_yuv_attempts_total: u64,
    pub sparkleflinger_display_finalize_successes_total: u64,
    pub sparkleflinger_display_finalize_misses_total: u64,
    pub sparkleflinger_display_finalize_latches_total: u64,
    pub sparkleflinger_display_finalize_blocking_wait_total_ms: f64,
    pub sparkleflinger_display_finalize_blocking_wait_max_ms: f64,
    pub sparkleflinger_display_finalize_surface_reallocs_total: u64,
    pub servo_render_evaluate_scripts_total_ms: f64,
    pub servo_render_evaluate_scripts_max_ms: f64,
    pub servo_render_event_loop_total_ms: f64,
    pub servo_render_event_loop_max_ms: f64,
    pub servo_render_paint_total_ms: f64,
    pub servo_render_paint_max_ms: f64,
    pub servo_render_readback_total_ms: f64,
    pub servo_render_readback_max_ms: f64,
    pub servo_render_frame_total_ms: f64,
    pub servo_render_frame_max_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PreviewRuntimeStatus {
    pub canvas_receivers: u32,
    pub scene_canvas_receivers: u32,
    pub screen_canvas_receivers: u32,
    pub zone_preview_receivers: u32,
    pub canvas_frames_published: u64,
    pub scene_canvas_frames_published: u64,
    pub screen_canvas_frames_published: u64,
    pub zone_preview_frames_published: u64,
    pub latest_canvas_frame_number: u32,
    pub latest_scene_canvas_frame_number: u32,
    pub latest_screen_canvas_frame_number: u32,
    pub latest_zone_preview_frame_number: u32,
    pub canvas_demand: PreviewDemandStatus,
    pub scene_canvas_demand: PreviewDemandStatus,
    pub screen_canvas_demand: PreviewDemandStatus,
    pub zone_preview_demand: PreviewDemandStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PreviewDemandStatus {
    pub subscribers: u32,
    pub max_fps: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub any_full_resolution: bool,
    pub any_rgb: bool,
    pub any_rgba: bool,
    pub any_jpeg: bool,
}

/// `/health` status reported while the daemon is still starting.
///
/// A starting daemon answers `503` with this status and a
/// [`DaemonStartupProgress`]; `200` is reserved for a fully ready daemon.
pub const HEALTH_STATUS_STARTING: &str = "starting";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub uptime_seconds: u64,
    pub checks: HealthChecks,
    /// Startup progress, present only while `status` is `starting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<DaemonStartupProgress>,
}

/// How far a starting daemon has come, reported by `/health` before the
/// full API is served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DaemonStartupProgress {
    /// The phase startup is currently in.
    pub phase: DaemonStartupPhase,
    /// Monotonic counter that advances every time startup completes a unit
    /// of work: entering a phase, or finishing a step inside one (such as
    /// compiling one compositor pipeline). A client compares successive
    /// values to tell a slow startup from a stuck one.
    pub sequence: u64,
    /// The step inside the phase that is running right now, when startup
    /// reports one. It names the work that has not finished yet, so a
    /// startup that stops advancing points at the step it is stuck in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Coarse daemon startup phases, in the order the daemon enters them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DaemonStartupPhase {
    /// Validating configuration and opening state history and the audit log.
    Initializing,
    /// Resolving compositor acceleration, including GPU device creation.
    ProbingGpu,
    /// Resolving the server and launcher identity, creating the event bus,
    /// and starting the daemon ownership watch.
    ResolvingIdentity,
    /// Opening the user asset library.
    OpeningAssetLibrary,
    /// Registering builtin effects and scanning HTML effect directories,
    /// one step per directory listing and per effect file.
    ScanningEffects,
    /// Loading persisted stores and running their migrations.
    LoadingStores,
    /// Registering the enabled device backends.
    RegisteringBackends,
    /// Starting input sources and restoring the runtime session.
    StartingInputs,
    /// Spawning the render thread, which builds the compositor pipelines.
    StartingRenderThread,
    /// Starting previews, display output, background workers, and extensions,
    /// one step per extension start hook.
    StartingServices,
    /// Assembling the API router and running API-ready extension hooks.
    PreparingApi,
    /// A phase reported by a newer daemon that this client does not know.
    #[serde(other)]
    Unknown,
}

impl DaemonStartupPhase {
    /// Stable wire name of the phase.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Initializing => "initializing",
            Self::ProbingGpu => "probing_gpu",
            Self::ResolvingIdentity => "resolving_identity",
            Self::OpeningAssetLibrary => "opening_asset_library",
            Self::ScanningEffects => "scanning_effects",
            Self::LoadingStores => "loading_stores",
            Self::RegisteringBackends => "registering_backends",
            Self::StartingInputs => "starting_inputs",
            Self::StartingRenderThread => "starting_render_thread",
            Self::StartingServices => "starting_services",
            Self::PreparingApi => "preparing_api",
            Self::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for DaemonStartupPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct HealthChecks {
    pub render_loop: String,
    pub device_backends: String,
    pub event_bus: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ServerInfo {
    pub instance_id: String,
    pub instance_name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_session_id: Option<String>,
    pub device_count: usize,
    pub auth_required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SystemResource {
    pub identity: ServerInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<SystemStatus>,
}
/// One selectable audio input source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub description: String,
}

/// The audio input inventory plus the configured selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct AudioDevicesResponse {
    pub devices: Vec<AudioDeviceInfo>,
    pub current: String,
}
