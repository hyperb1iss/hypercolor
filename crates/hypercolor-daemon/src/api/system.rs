//! System endpoints — `/api/v1/status`, `/health`.
//!
//! Provides daemon status overview and a lightweight health check
//! for monitoring and load balancer probes.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use hypercolor_core::engine::RenderLoopState;
use hypercolor_core::input::{DataSourceKind, InputData};
use hypercolor_types::api::system::{
    FullFrameCopySessionStatus, HealthChecks, HealthResponse, LatencyHistogramBucketStatus,
    LatencyHistogramStatus, LatencyPercentilesStatus, RenderLoopStatus,
    ScreenCaptureCapacityStatus, ServerInfo, SessionPerformanceStatus, SystemResource,
    SystemStatus,
};
use hypercolor_types::sensor::SystemSnapshot;

use crate::api::envelope;
use crate::api::security::RequestAuthContext;
use crate::app_state::AppState;
use crate::domain::output::brightness_percent;
use crate::domain::{DomainError, ResourceKind};

use hypercolor_core::config::ConfigManager;

mod audio;
mod metrics;

use crate::domain::input_status::{input_status_snapshot_with_privacy, macos_daemon_ownership};
pub(crate) use audio::{capture_input_available, enumerate_audio_input_devices};
pub use audio::{list_audio_devices, should_offer_named_audio_device};
use metrics::{
    effect_health_status, latest_frame_status, paced_fps, preview_runtime_status,
    render_acceleration_status, round_1, round_2,
};

use crate::api::extract::{ApiPath, ApiQuery, ApiRequestExtension};
#[cfg(test)]
use crate::domain::input_status::input_source_status;
#[cfg(test)]
mod tests;

const DEFAULT_CONFIG_FILE_NAME: &str = "hypercolor.toml";

/// Entries `GET /system/audit` returns when the query names no limit.
const DEFAULT_AUDIT_LIMIT: usize = 100;

/// `GET /api/v1/system/audit`: recent state-changing requests, newest
/// first, from the daemon's persistent audit trail.
pub async fn get_audit_log(
    State(state): State<Arc<AppState>>,
    ApiQuery(query): ApiQuery<hypercolor_types::api::system::AuditLogQuery>,
) -> Response {
    let limit = query
        .limit
        .map_or(DEFAULT_AUDIT_LIMIT, |limit| limit as usize)
        .clamp(1, crate::audit_log::MAX_QUERY_LIMIT);
    let items = match state.audit_log.clone() {
        None => Vec::new(),
        Some(log) => match tokio::task::spawn_blocking(move || log.recent(limit)).await {
            Ok(Ok(items)) => items,
            Ok(Err(error)) => {
                return DomainError::Internal(
                    anyhow::Error::new(error).context("failed to read the audit log"),
                )
                .into_response();
            }
            Err(error) => {
                return DomainError::Internal(
                    anyhow::Error::new(error).context("audit log reader failed"),
                )
                .into_response();
            }
        },
    };
    envelope::ok(hypercolor_types::api::envelope::ListResponse {
        total: items.len() as u64,
        items,
        page: None,
    })
}

/// Read OpenRGB installation, endpoint, and device coverage state.
pub async fn get_openrgb_status(State(state): State<Arc<AppState>>) -> Response {
    envelope::ok(crate::domain::openrgb_setup::openrgb_status(&state.domains.devices).await)
}

/// Read the latest scan for RGB software that competes for devices.
pub async fn get_software_conflicts(State(state): State<Arc<AppState>>) -> Response {
    envelope::ok(state.domains.devices.software_conflicts().status())
}

/// Scan for competing RGB software now and return what it found.
pub async fn scan_software_conflicts(State(state): State<Arc<AppState>>) -> Response {
    let store = state.domains.devices.software_conflicts();
    crate::software_conflicts::scan_now(&store).await;
    envelope::ok(store.status())
}
/// What this daemon's scene surface can do, for a client that may be
/// talking to an older one. A client hides the control a missing entry
/// gates.
const SCENE_CAPABILITIES: &[&str] = &[
    "multi-zone-sampling",
    "zone-crud",
    "zone-device-assignment",
    "zone-layout-edit",
    "zone-preview-frames",
    "zone-frame-still",
    "scene-unassigned-behavior-write",
    "layer-scope",
    "screen-layers",
];

// ── Handlers ─────────────────────────────────────────────────────────────

/// `GET /api/v1/status` — Full system status overview.
#[utoipa::path(
    get,
    path = "/api/v1/status",
    responses(
        (
            status = 200,
            description = "Full daemon status overview",
            body = crate::api::envelope::ApiResponse<SystemStatus>
        )
    ),
    tag = "system"
)]
pub async fn get_status(State(state): State<Arc<AppState>>) -> Response {
    envelope::ok(system_status_with_privacy(state, true).await)
}

async fn system_status_with_privacy(
    state: Arc<AppState>,
    include_private_diagnostics: bool,
) -> SystemStatus {
    let device_count = state.device_registry.len().await;
    let effect_count = state.domains.effects.len().await;
    let subscribers = state.event_bus.subscriber_count();

    // Query the active scene for its primary effect name.
    let active_effect = state
        .domains
        .effects
        .active_primary_effect()
        .await
        .map(|(_, effect)| effect.name);
    let (active_scene, active_scene_snapshot_locked, scene_count) = state
        .scene_manager
        .read_with(|scene_manager| {
            let (active, locked) = scene_manager.active_scene().map_or((None, false), |scene| {
                (Some(scene.name.clone()), scene.blocks_runtime_mutation())
            });
            (
                active,
                locked,
                crate::resource_summary::named_scenes(scene_manager).count(),
            )
        })
        .await;

    let (performance, input_time_histogram) = {
        let performance = state.performance.read().await;
        (
            performance.snapshot(),
            performance.input_time_histogram_snapshot(),
        )
    };

    let output_demand = performance.output_demand.status();

    // Query the live render loop for timing data.
    let (render_loop_status, render_elapsed_ms) = {
        let rl = state.render_loop.read().await;
        let snapshot = rl.stats();
        // Frame timestamps use render time, which stops while the loop is
        // paused or parked, so frame age is measured on the same clock.
        let render_elapsed_ms = rl.elapsed().as_secs_f64() * 1000.0;
        let capacity_fps = if snapshot.state == RenderLoopState::Running {
            round_1(paced_fps(
                snapshot.avg_frame_time.as_secs_f64(),
                snapshot.tier.fps(),
            ))
        } else {
            0.0
        };
        // A parked loop delivers no frames; `output_demand` says why.
        let delivering = snapshot.state == RenderLoopState::Running && !output_demand.parked;
        let status = RenderLoopStatus {
            state: snapshot.state.to_string(),
            fps_tier: snapshot.tier.to_string(),
            target_fps: snapshot.tier.fps(),
            ceiling_fps: snapshot.max_tier.fps(),
            capacity_fps,
            delivered_fps: if delivering {
                round_1(performance.delivered_fps)
            } else {
                0.0
            },
            actual_fps: if delivering { capacity_fps } else { 0.0 },
            consecutive_misses: snapshot.consecutive_misses,
            total_frames: snapshot.total_frames,
            output_demand,
        };
        (status, render_elapsed_ms)
    };
    let running = render_loop_is_operational(render_loop_status.state.as_str());
    let latest_frame = if render_loop_status.state == "running" {
        performance
            .latest_frame
            .as_ref()
            .map(|frame| latest_frame_status(frame, render_elapsed_ms))
    } else {
        None
    };
    let session_performance = SessionPerformanceStatus {
        input_stage: LatencyPercentilesStatus {
            sample_count: performance.input_time_sample_count,
            avg_ms: round_2(performance.input_time.avg_ms),
            p95_ms: round_2(performance.input_time.p95_ms),
            p99_ms: round_2(performance.input_time.p99_ms),
            max_ms: round_2(performance.input_time.max_ms),
            cumulative_histogram: Some(LatencyHistogramStatus {
                bucket_width_us: input_time_histogram.bucket_width_us,
                overflow_bucket_index: input_time_histogram.overflow_bucket_index,
                snapshot_frame_token: performance
                    .latest_frame
                    .as_ref()
                    .map(|frame| frame.timeline.frame_token),
                buckets: input_time_histogram
                    .buckets
                    .into_iter()
                    .map(|bucket| LatencyHistogramBucketStatus {
                        bucket_index: bucket.bucket_index,
                        count: bucket.count,
                    })
                    .collect(),
            }),
        },
        full_frame_cpu_copies: FullFrameCopySessionStatus {
            count: performance.full_frame_copy_count_total,
            frames: performance.full_frame_copy_frames_total,
            bytes: performance.full_frame_copy_bytes_total,
        },
    };
    let effect_health = effect_health_status(performance.effect_health, &state.render_acceleration);
    let preview_runtime = preview_runtime_status(&state.preview_runtime);

    let input_status = input_status_snapshot_with_privacy(
        &state.domains.platform,
        &state.input_publication_demands,
        include_private_diagnostics,
    );
    let audio_available = input_status.sources.iter().any(|source| {
        source.kind == "audio"
            && !source.retired
            && !matches!(source.state.as_str(), "unavailable" | "failed")
    });
    let screen_capture_capacity = {
        let capacity_snapshot = state.screen_capacity_status.snapshot();
        let policy = capacity_snapshot.policy();
        if policy.capacity_enforced() {
            let resource_snapshot = capacity_snapshot.physical();
            let resource_capacity = resource_snapshot.capacity();
            let total_capacity = policy.total_capacity();
            let publication_capacity = policy.publication_capacity();
            ScreenCaptureCapacityStatus {
                admission_enforced: true,
                physical_transition_byte_capacity: Some(resource_capacity.byte_budget()),
                physical_transition_backend_capacity: Some(resource_capacity.backend_capacity()),
                physical_reserved_bytes: Some(resource_snapshot.reserved_bytes()),
                physical_available_bytes: Some(resource_snapshot.available_bytes()),
                steady_total_byte_budget: Some(total_capacity.byte_budget()),
                steady_total_backend_capacity: Some(total_capacity.backend_capacity()),
                steady_publication_byte_budget: Some(publication_capacity.byte_budget()),
                transition_publication_backend_capacity: Some(
                    publication_capacity.backend_capacity(),
                ),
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
        } else {
            ScreenCaptureCapacityStatus::without_capacity(false)
        }
    };

    let uptime_seconds = state.start_time.elapsed().as_secs();
    let config_path = config_path(&state).display().to_string();
    let data_dir = ConfigManager::data_dir().display().to_string();
    let cache_dir = ConfigManager::cache_dir().display().to_string();
    let macos_daemon_ownership = state
        .macos_daemon_ownership
        .load_full()
        .as_deref()
        .map(macos_daemon_ownership);

    SystemStatus {
        running,
        version: state.server_identity.version.clone(),
        config_path,
        data_dir,
        cache_dir,
        uptime_seconds,
        device_count,
        effect_count,
        scene_count,
        active_effect,
        active_scene,
        active_scene_snapshot_locked,
        global_brightness: brightness_percent(state.output_power.global_brightness()),
        audio_available,
        capture_available: capture_input_available(),
        screen_capture_capacity,
        input: input_status,
        macos_daemon_ownership,
        compositor_acceleration: render_acceleration_status(&state.render_acceleration),
        render_loop: render_loop_status,
        render_supervision: state
            .domains
            .output
            .render_supervision()
            .snapshot()
            .status(include_private_diagnostics),
        cpu_scheduling: (state.capabilities.cpu_scheduling)(),
        session_performance,
        latest_frame,
        effect_health,
        preview_runtime,
        event_bus_subscribers: subscribers,
        capabilities: SCENE_CAPABILITIES
            .iter()
            .map(|capability| (*capability).to_owned())
            .chain(
                state
                    .extensions
                    .contains::<crate::release_notifications::ReleaseNotifications>()
                    .then(|| "oss-release-notifications".to_owned()),
            )
            .collect(),
    }
}

/// `GET /api/v1/system` -- Public identity with authorized daemon status.
pub(crate) async fn get_system(
    State(state): State<Arc<AppState>>,
    ApiRequestExtension(auth_context): ApiRequestExtension<RequestAuthContext>,
) -> Response {
    let identity = server_info(&state).await;
    let status = if auth_context.can_read_system_status() {
        Some(
            system_status_with_privacy(Arc::clone(&state), auth_context.can_protected_control())
                .await,
        )
    } else {
        None
    };

    envelope::ok(SystemResource { identity, status })
}

/// `GET /api/v1/system/sensors` — Latest system sensor snapshot.
pub async fn get_sensors(State(state): State<Arc<AppState>>) -> Response {
    envelope::ok(latest_sensor_snapshot(&state).as_ref().clone())
}

/// `GET /api/v1/system/sensors/{label}` — Resolve one named sensor.
// Axum handlers return futures even when their current state access is synchronous.
#[allow(clippy::unused_async)]
pub async fn get_sensor(
    State(state): State<Arc<AppState>>,
    ApiPath(label): ApiPath<String>,
) -> Response {
    let snapshot = latest_sensor_snapshot(&state);
    if let Some(reading) = snapshot.reading(&label) {
        return envelope::ok(reading);
    }

    DomainError::not_found(ResourceKind::Sensor, &label).into_response()
}

/// `GET /api/v1/server` — Lightweight server identity for discovery probes.
#[utoipa::path(
    get,
    path = "/api/v1/server",
    responses(
        (
            status = 200,
            description = "Lightweight server identity for discovery probes",
            body = crate::api::envelope::ApiResponse<ServerInfo>
        )
    ),
    tag = "system"
)]
pub async fn get_server(State(state): State<Arc<AppState>>) -> Response {
    envelope::ok(server_info(&state).await)
}

async fn server_info(state: &AppState) -> ServerInfo {
    ServerInfo {
        instance_id: state.server_identity.instance_id.clone(),
        instance_name: state.server_identity.instance_name.clone(),
        version: state.server_identity.version.clone(),
        server_session_id: state.server_session_id.clone(),
        device_count: state.device_registry.len().await,
        auth_required: state.security_state.security_enabled(),
    }
}

/// `GET /health` — Lightweight health check (no envelope).
pub async fn health_check(State(state): State<Arc<AppState>>) -> Response {
    let uptime_seconds = state.start_time.elapsed().as_secs();
    let render_loop = {
        let render_loop = state.render_loop.read().await;
        render_loop_health(render_loop.stats().state).to_owned()
    };
    let device_count = state.device_registry.len().await;
    let device_backends = {
        let backend_manager = state.backend_manager.lock().await;
        backend_health(backend_manager.backend_count(), device_count).to_owned()
    };
    let event_bus = event_bus_health(&state.event_bus).to_owned();
    let checks = HealthChecks {
        render_loop,
        device_backends,
        event_bus,
    };

    let health = overall_health(&checks);
    // The served identity, not this crate's version: builds that extend the
    // daemon report their own release version there, and install proofs
    // compare this field with `/api/v1/system` identity.
    let resp = HealthResponse {
        status: health.to_owned(),
        version: state.server_identity.version.clone(),
        uptime_seconds,
        checks,
        startup: None,
    };

    let status = match health {
        "healthy" => axum::http::StatusCode::OK,
        _ => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    };

    (status, axum::Json(resp)).into_response()
}

fn config_path(state: &AppState) -> PathBuf {
    state.config_manager.as_ref().map_or_else(
        || ConfigManager::config_dir().join(DEFAULT_CONFIG_FILE_NAME),
        |manager| manager.path().to_path_buf(),
    )
}

pub(crate) fn latest_sensor_snapshot(state: &AppState) -> Arc<SystemSnapshot> {
    state
        .input_manager()
        .input_graph_handle()
        .snapshot()
        .latest_data_source(DataSourceKind::Sensors)
        .and_then(|sample| match sample.as_ref() {
            InputData::Sensors(snapshot) => Some(Arc::clone(snapshot)),
            _ => None,
        })
        .unwrap_or_else(|| Arc::new(SystemSnapshot::empty()))
}

fn render_loop_health(state: RenderLoopState) -> &'static str {
    match state {
        RenderLoopState::Running => "ok",
        RenderLoopState::Created | RenderLoopState::Paused => "idle",
        RenderLoopState::Stopped => "degraded",
    }
}

fn backend_health(backend_count: usize, device_count: usize) -> &'static str {
    if backend_count == 0 && device_count > 0 {
        "degraded"
    } else if backend_count == 0 {
        "idle"
    } else {
        "ok"
    }
}

fn event_bus_health(bus: &hypercolor_core::bus::HypercolorBus) -> &'static str {
    if bus.subscriber_count() == 0
        && bus.frame_receiver_count() == 0
        && bus.spectrum_receiver_count() == 0
        && bus.canvas_receiver_count() == 0
    {
        "idle"
    } else {
        "ok"
    }
}

fn overall_health(checks: &HealthChecks) -> &'static str {
    if [
        checks.render_loop.as_str(),
        checks.device_backends.as_str(),
        checks.event_bus.as_str(),
    ]
    .contains(&"degraded")
    {
        "degraded"
    } else {
        "healthy"
    }
}

fn render_loop_is_operational(state: &str) -> bool {
    state != "stopped"
}
