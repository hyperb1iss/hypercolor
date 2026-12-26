//! Per-device display worker event loop.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::anyhow;
use tokio::sync::{RwLock, watch};
use tokio::task::JoinHandle;
use tracing::{trace, warn};

use hypercolor_core::bus::{CanvasFrame, DisplayZoneFrame};
use hypercolor_core::device::DisplayOutputLane;
use hypercolor_types::device::{DeviceId, DisplayFrameFormat, OwnedDisplayFramePayload};
use hypercolor_types::session::OffOutputBehavior;

use super::encode::{
    DisplayEncodeState, display_brightness_factor, encode_canvas_frame,
    encode_cropped_backdrop_frame, encode_face_backdrop_blend, encode_finalized_canvas_frame,
    encode_finalized_yuv420_frame,
};
use super::render::display_viewport_signature;
use super::{
    DISPLAY_ERROR_WARN_INTERVAL, DisplayGeometry, DisplaySourceIdentity, DisplayTarget,
    DisplayViewportSignature, DisplayWorkerConfigSignature, DisplayWorkerFrameSet,
    DisplayWorkerFrameSource,
};
use crate::deadline::advance_deadline;
use crate::display_frames::{DisplayFrameRuntime, DisplayFrameSnapshot};
use crate::output_power::OutputPowerState;

const DISPLAY_WORKER_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(250);

async fn publish_display_frame_snapshot(
    display_frames: &Arc<RwLock<DisplayFrameRuntime>>,
    device_id: DeviceId,
    geometry: &DisplayGeometry,
    jpeg: Arc<Vec<u8>>,
) {
    display_frames.write().await.set_frame_with_next_number(
        device_id,
        DisplayFrameSnapshot {
            jpeg_data: jpeg,
            width: geometry.width,
            height: geometry.height,
            circular: geometry.circular,
            frame_number: 0,
            captured_at: SystemTime::now(),
        },
    );
}

fn preview_jpeg_for_payload(
    payload: &Arc<OwnedDisplayFramePayload>,
    raw_preview: Option<Arc<Vec<u8>>>,
) -> Option<Arc<Vec<u8>>> {
    match payload.format {
        DisplayFrameFormat::Jpeg => Some(Arc::clone(&payload.data)),
        DisplayFrameFormat::Rgb => raw_preview,
    }
}

pub(super) struct DisplayWorkerHandle {
    tx: watch::Sender<Option<DisplayWorkerFrameSet>>,
    join_handle: JoinHandle<()>,
    output_lane: DisplayOutputLane,
    pub config_signature: DisplayWorkerConfigSignature,
}

enum DisplayWake {
    Fresh,
    StaticHold,
}

impl DisplayWake {
    async fn at_deadline(
        mut self,
        rx: &mut watch::Receiver<Option<DisplayWorkerFrameSet>>,
        deadline: Instant,
    ) -> Result<Option<DisplayWorkerFrameSet>, watch::error::RecvError> {
        while Instant::now() < deadline {
            tokio::select! {
                changed = rx.changed() => {
                    changed?;
                    self = Self::Fresh;
                }
                () = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => break,
            }
        }
        // The timer can win alongside an unread update. Take one snapshot
        // here so the worker only clones the frame it will actually use.
        let latest = rx.borrow_and_update();
        if matches!(self, Self::Fresh) || latest.has_changed() {
            Ok(latest.clone())
        } else {
            Ok(None)
        }
    }
}

#[derive(Clone)]
struct CapturedDisplaySource {
    identity: DisplaySourceIdentity,
    content_hash: Option<u64>,
}

#[derive(Clone)]
enum CapturedDisplayFrameSource {
    Backdrop(CapturedDisplaySource),
    Direct(CapturedDisplaySource),
    Face {
        backdrop_source: Option<CapturedDisplaySource>,
        face_source: CapturedDisplaySource,
        blend_mode: hypercolor_types::layer::BlendMode,
        opacity_bits: u32,
    },
}

#[derive(Clone)]
struct DisplayFrameInputState {
    source: CapturedDisplayFrameSource,
    brightness_factor: u16,
    backlight: Option<u8>,
    geometry: DisplayGeometry,
    /// The viewport the worker applies, and whether the backdrop under it
    /// arrived already cropped.
    viewport: Option<(DisplayViewportSignature, bool)>,
}

impl CapturedDisplayFrameSource {
    fn matches(&self, source: &DisplayWorkerFrameSource) -> bool {
        match (self, source) {
            (Self::Backdrop(captured), DisplayWorkerFrameSource::Backdrop { frame, .. }) => {
                display_source_matches(Some(captured), Some(frame))
            }
            (Self::Direct(captured), DisplayWorkerFrameSource::Direct(frame)) => {
                display_zone_source_matches(Some(captured), Some(frame))
            }
            (
                Self::Face {
                    backdrop_source,
                    face_source,
                    blend_mode,
                    opacity_bits,
                },
                DisplayWorkerFrameSource::Face {
                    backdrop_frame,
                    face_frame,
                    blend_mode: current_blend_mode,
                    opacity,
                    ..
                },
            ) => {
                display_source_matches(backdrop_source.as_ref(), backdrop_frame.as_ref())
                    && display_source_matches(Some(face_source), Some(face_frame))
                    && blend_mode == current_blend_mode
                    && *opacity_bits == opacity.to_bits()
            }
            _ => false,
        }
    }

    fn capture(source: &DisplayWorkerFrameSource) -> Self {
        match source {
            DisplayWorkerFrameSource::Backdrop { frame, .. } => Self::Backdrop(
                capture_display_source(Some(frame))
                    .expect("display worker should only capture a valid backdrop frame"),
            ),
            DisplayWorkerFrameSource::Direct(frame) => Self::Direct(
                capture_display_zone_source(Some(frame))
                    .expect("display worker should only capture a valid direct frame"),
            ),
            DisplayWorkerFrameSource::Face {
                backdrop_frame,
                face_frame,
                blend_mode,
                opacity,
                ..
            } => Self::Face {
                backdrop_source: capture_display_source(backdrop_frame.as_ref()),
                face_source: capture_display_source(Some(face_frame))
                    .expect("display worker should only capture a valid face frame"),
                blend_mode: *blend_mode,
                opacity_bits: opacity.to_bits(),
            },
        }
    }
}

impl DisplayFrameInputState {
    fn matches(&self, frames: &DisplayWorkerFrameSet, target: &DisplayTarget) -> bool {
        self.source.matches(&frames.source)
            && self.brightness_factor == display_brightness_factor(target.pixel_brightness())
            && self.backlight == target.backlight_level(frames)
            && self.geometry == target.geometry
            && self.viewport == source_viewport_signature(&frames.source)
    }

    fn capture(frames: &DisplayWorkerFrameSet, target: &DisplayTarget) -> Self {
        Self {
            source: CapturedDisplayFrameSource::capture(&frames.source),
            brightness_factor: display_brightness_factor(target.pixel_brightness()),
            backlight: target.backlight_level(frames),
            geometry: target.geometry,
            viewport: source_viewport_signature(&frames.source),
        }
    }
}

/// The viewport the worker applies to a frame, when it applies one, with
/// whether the backdrop it applies to arrived already cropped. A frame
/// finalized for the panel has had its viewport applied already.
fn source_viewport_signature(
    source: &DisplayWorkerFrameSource,
) -> Option<(DisplayViewportSignature, bool)> {
    match source {
        DisplayWorkerFrameSource::Backdrop {
            viewport, cropped, ..
        } => Some((display_viewport_signature(viewport), *cropped)),
        DisplayWorkerFrameSource::Face {
            viewport,
            backdrop_cropped,
            ..
        } => Some((display_viewport_signature(viewport), *backdrop_cropped)),
        DisplayWorkerFrameSource::Direct(frame) => match frame.as_ref() {
            DisplayZoneFrame::Backdrop(backdrop) => Some((
                display_viewport_signature(&backdrop.viewport),
                backdrop.cropped,
            )),
            DisplayZoneFrame::Canvas(_)
            | DisplayZoneFrame::Yuv420(_)
            | DisplayZoneFrame::Dark(_) => None,
        },
    }
}

fn display_source_matches(
    captured: Option<&CapturedDisplaySource>,
    source: Option<&Arc<CanvasFrame>>,
) -> bool {
    match (captured, source) {
        (None, None) => true,
        (Some(captured), Some(source)) => {
            let source_identity = display_source_identity(source.as_ref());
            captured.identity == source_identity || display_source_content_matches(captured, source)
        }
        _ => false,
    }
}

fn display_zone_source_matches(
    captured: Option<&CapturedDisplaySource>,
    source: Option<&Arc<DisplayZoneFrame>>,
) -> bool {
    match (captured, source) {
        (None, None) => true,
        (Some(captured), Some(source)) => {
            let source_identity = display_zone_source_identity(source.as_ref());
            captured.identity == source_identity
                || display_zone_source_content_matches(captured, source.as_ref())
        }
        _ => false,
    }
}

fn capture_display_source(source: Option<&Arc<CanvasFrame>>) -> Option<CapturedDisplaySource> {
    source.map(|source| {
        let identity = display_source_identity(source.as_ref());
        CapturedDisplaySource {
            identity,
            content_hash: should_hash_display_source_identity(identity)
                .then(|| display_source_content_hash(source.as_ref())),
        }
    })
}

fn capture_display_zone_source(
    source: Option<&Arc<DisplayZoneFrame>>,
) -> Option<CapturedDisplaySource> {
    source.map(|source| {
        let identity = display_zone_source_identity(source.as_ref());
        CapturedDisplaySource {
            identity,
            content_hash: should_hash_display_source_identity(identity)
                .then(|| display_zone_source_content_hash(source.as_ref())),
        }
    })
}

pub(super) fn display_source_identity(source: &CanvasFrame) -> DisplaySourceIdentity {
    DisplaySourceIdentity::Rgba {
        generation: source.surface().generation(),
        storage: source.surface().storage_identity(),
        width: source.width,
        height: source.height,
    }
}

pub(super) fn display_zone_source_identity(source: &DisplayZoneFrame) -> DisplaySourceIdentity {
    match source {
        DisplayZoneFrame::Canvas(source) | DisplayZoneFrame::Dark(source) => {
            display_source_identity(source)
        }
        DisplayZoneFrame::Backdrop(source) => display_source_identity(&source.frame),
        DisplayZoneFrame::Yuv420(source) => DisplaySourceIdentity::Yuv420 {
            storage: source.storage_identity(),
            width: source.width,
            height: source.height,
        },
    }
}

fn display_source_content_matches(captured: &CapturedDisplaySource, source: &CanvasFrame) -> bool {
    if !should_hash_display_source_identity(captured.identity) {
        return false;
    }

    let Some(captured_hash) = captured.content_hash else {
        return false;
    };
    let source_identity = display_source_identity(source);
    display_source_identity_size(captured.identity) == display_source_identity_size(source_identity)
        && should_hash_display_source_identity(source_identity)
        && captured_hash == display_source_content_hash(source)
}

fn display_zone_source_content_matches(
    captured: &CapturedDisplaySource,
    source: &DisplayZoneFrame,
) -> bool {
    match source {
        DisplayZoneFrame::Canvas(source) | DisplayZoneFrame::Dark(source) => {
            display_source_content_matches(captured, source)
        }
        DisplayZoneFrame::Backdrop(source) => {
            display_source_content_matches(captured, &source.frame)
        }
        DisplayZoneFrame::Yuv420(_) => false,
    }
}

const fn display_source_identity_size(identity: DisplaySourceIdentity) -> (u32, u32) {
    match identity {
        DisplaySourceIdentity::Rgba { width, height, .. }
        | DisplaySourceIdentity::Yuv420 { width, height, .. } => (width, height),
    }
}

fn should_hash_display_source_identity(identity: DisplaySourceIdentity) -> bool {
    matches!(identity, DisplaySourceIdentity::Rgba { generation: 0, .. })
}

fn display_source_content_hash(source: &CanvasFrame) -> u64 {
    source.surface().content_digest()
}

fn display_zone_source_content_hash(source: &DisplayZoneFrame) -> u64 {
    match source {
        DisplayZoneFrame::Canvas(source) | DisplayZoneFrame::Dark(source) => {
            display_source_content_hash(source)
        }
        DisplayZoneFrame::Backdrop(source) => display_source_content_hash(&source.frame),
        DisplayZoneFrame::Yuv420(source) => source.storage_identity().id,
    }
}

impl DisplayWorkerHandle {
    #[allow(
        clippy::too_many_arguments,
        reason = "worker spawn plumbs every shared subsystem it consumes"
    )]
    pub fn spawn(
        target: Arc<DisplayTarget>,
        output_lane: DisplayOutputLane,
        power_state: watch::Receiver<OutputPowerState>,
        static_hold_refresh_interval: Duration,
        display_frames: Arc<RwLock<DisplayFrameRuntime>>,
        predecessor: Option<JoinHandle<()>>,
    ) -> Self {
        let (tx, rx) = watch::channel(None::<DisplayWorkerFrameSet>);
        let worker_backend_id = target.backend_id.clone();
        let worker_device_id = target.device_id;
        let config_signature = target.worker_config_signature();
        let worker = run_display_worker(
            output_lane.clone(),
            worker_backend_id,
            worker_device_id,
            target.as_ref().clone(),
            rx,
            power_state,
            static_hold_refresh_interval,
            display_frames,
        );
        let join_handle = tokio::spawn(async move {
            // The worker this one replaces may still be encoding a frame.
            // Written after this one's first, it would leave the panel on
            // the old settings, or lit when it was just turned off.
            if let Some(predecessor) = predecessor {
                let _ = predecessor.await;
            }
            worker.await;
        });

        Self {
            tx,
            join_handle,
            output_lane,
            config_signature,
        }
    }

    pub fn push(&self, frames: DisplayWorkerFrameSet) {
        self.tx.send_replace(Some(frames));
    }

    pub(super) fn lane_is_active(&self) -> bool {
        self.output_lane.is_active()
    }

    pub async fn shutdown(self) {
        drop(self.tx);
        let mut join_handle = self.join_handle;
        tokio::select! {
            result = &mut join_handle => {
                if let Err(error) = result {
                    warn!(error = %error, "display worker task failed during shutdown");
                }
            }
            () = tokio::time::sleep(DISPLAY_WORKER_SHUTDOWN_TIMEOUT) => {
                join_handle.abort();
                let _ = join_handle.await;
                warn!("aborted display worker after shutdown timeout");
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "display worker is a self-contained event loop"
)]
#[allow(
    clippy::too_many_arguments,
    reason = "display worker borrows every subsystem it drives"
)]
async fn run_display_worker(
    output_lane: DisplayOutputLane,
    backend_key: String,
    device_id: DeviceId,
    target: DisplayTarget,
    mut rx: watch::Receiver<Option<DisplayWorkerFrameSet>>,
    mut power_state: watch::Receiver<OutputPowerState>,
    static_hold_refresh_interval: Duration,
    display_frames: Arc<RwLock<DisplayFrameRuntime>>,
) {
    let target_fps = target.target_fps;
    let send_interval = target_interval_for_fps(target_fps);
    let mut next_send_at = Instant::now();
    let mut last_warned_at = None::<Instant>;
    let mut last_delivered_input = None::<DisplayFrameInputState>;
    let mut next_hold_refresh_at = None::<Instant>;
    let mut encode_state = match DisplayEncodeState::new() {
        Ok(mut state) => {
            state.max_frame_len = target.max_frame_len;
            state
        }
        Err(error) => {
            warn!(
                backend_id = %backend_key,
                device_id = %device_id,
                error = %error,
                "display worker failed to initialize encoder state"
            );
            return;
        }
    };
    let mut pending = None;
    let mut delivered_frame_number = 0_u64;
    let mut last_delivered_payload = None::<Arc<OwnedDisplayFramePayload>>;
    let mut last_delivered_preview_jpeg = None::<Arc<Vec<u8>>>;
    // Whether a screen that shows nothing has been sent its black frame.
    // Until it has, nothing is skipped: the panel may still be lit.
    let mut dark_delivered = false;
    // Whether the panel refused a black frame. No later frame need come
    // from a screen that shows nothing, so it goes out at the next refresh.
    let mut dark_owed = false;

    loop {
        if pending.is_none() {
            if let Some(wake_deadline) = next_hold_refresh_at {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        pending = Some(DisplayWake::Fresh);
                    }
                    changed = power_state.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let _ = power_state.borrow_and_update();
                    }
                        () = tokio::time::sleep_until(tokio::time::Instant::from_std(wake_deadline)) => {
                        if (dark_owed || should_refresh_static_hold(&power_state))
                            && last_delivered_payload.is_some()
                        {
                            pending = Some(DisplayWake::StaticHold);
                        }
                    }
                }
            } else {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        pending = Some(DisplayWake::Fresh);
                    }
                    changed = power_state.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let _ = power_state.borrow_and_update();
                    }
                }
            }
            // Metadata-only publications can be skipped at the write deadline.
            // They must not keep pushing a static refresh into the future.
            if !matches!(pending, Some(DisplayWake::Fresh)) {
                next_hold_refresh_at = static_hold_refresh_deadline(
                    dark_owed || should_refresh_static_hold(&power_state),
                    last_delivered_payload.is_some(),
                    static_hold_refresh_interval,
                );
            }
            continue;
        }

        let Some(wake) = pending.take() else {
            continue;
        };
        let Ok(frames) = wake.at_deadline(&mut rx, next_send_at).await else {
            break;
        };

        let Some(frames) = frames else {
            if let Some(payload) = last_delivered_payload.as_ref() {
                if let Some(preview_jpeg) =
                    preview_jpeg_for_payload(payload, last_delivered_preview_jpeg.clone())
                {
                    publish_display_frame_snapshot(
                        &display_frames,
                        device_id,
                        &target.geometry,
                        preview_jpeg,
                    )
                    .await;
                }
                record_display_write_attempt(&display_frames).await;
                match output_lane.write(Arc::clone(payload)).await {
                    Ok(()) => {
                        record_display_write_success(&display_frames).await;
                        delivered_frame_number = delivered_frame_number.saturating_add(1);
                        dark_delivered |= dark_owed;
                        dark_owed = false;
                    }
                    Err(error) => {
                        record_display_write_failure(&display_frames).await;
                        maybe_warn_display_error(&mut last_warned_at, &target, &error);
                    }
                }
            }
            next_hold_refresh_at = static_hold_refresh_deadline(
                dark_owed || should_refresh_static_hold(&power_state),
                last_delivered_payload.is_some(),
                static_hold_refresh_interval,
            );
            continue;
        };

        let shows_nothing = target.shows_nothing(&frames);
        let input_matches = last_delivered_input
            .as_ref()
            .is_some_and(|previous| previous.matches(&frames, &target));
        if shows_nothing && dark_delivered {
            trace!(
                device = %target.name,
                backend_id = %backend_key,
                device_id = %device_id,
                target_fps,
                "skipping dark display frame"
            );
            continue;
        }
        if input_matches && !shows_nothing {
            trace!(
                device = %target.name,
                backend_id = %backend_key,
                device_id = %device_id,
                target_fps,
                "skipping unchanged display frame"
            );
            continue;
        }
        let encode_source = frames.source.clone();
        let geometry = target.geometry;
        let brightness = target.pixel_brightness();
        let frame_format = target.frame_format;
        let include_preview_jpeg = target.frame_format == DisplayFrameFormat::Jpeg
            || display_frames.read().await.has_subscriber(device_id);
        let encode_started = Instant::now();
        let encode_result = tokio::task::spawn_blocking(move || {
            let mut encode_state = encode_state;
            // A frame finalized for the panel carries the brightness it was
            // finalized at, and a lane can still hold one from before the
            // panel was turned down. A screen that shows nothing gets black
            // whatever arrived.
            let encoded = if shows_nothing {
                super::encode::encode_black_frame(
                    &geometry,
                    frame_format,
                    include_preview_jpeg,
                    &mut encode_state,
                )
            } else {
                encode_source_frame(
                    encode_source,
                    &geometry,
                    brightness,
                    frame_format,
                    include_preview_jpeg,
                    &mut encode_state,
                )
            };
            (encode_state, encoded)
        })
        .await;
        let encoded = match encode_result {
            Ok((returned_state, Ok(encoded))) => {
                encode_state = returned_state;
                record_display_encode_success(
                    &display_frames,
                    encode_started.elapsed(),
                    encoded.data.len(),
                )
                .await;
                encoded
            }
            Ok((returned_state, Err(error))) => {
                encode_state = returned_state;
                record_display_encode_failure(&display_frames, encode_started.elapsed()).await;
                maybe_warn_display_error(&mut last_warned_at, &target, &error);
                continue;
            }
            Err(error) => {
                record_display_encode_failure(&display_frames, encode_started.elapsed()).await;
                match DisplayEncodeState::new() {
                    Ok(mut state) => {
                        state.max_frame_len = target.max_frame_len;
                        encode_state = state;
                    }
                    Err(init_error) => {
                        warn!(
                            backend_id = %backend_key,
                            device_id = %device_id,
                            error = %init_error,
                            "display worker could not recover encoder state after a blocking-task failure"
                        );
                        break;
                    }
                }
                maybe_warn_display_error(
                    &mut last_warned_at,
                    &target,
                    &anyhow!("display encode worker failed: {error}"),
                );
                continue;
            }
        };

        let payload_data = Arc::new(encoded.data);
        let payload = Arc::new(OwnedDisplayFramePayload {
            format: encoded.format,
            width: target.geometry.width,
            height: target.geometry.height,
            data: Arc::clone(&payload_data),
            backlight: target.backlight_level(&frames),
        });
        let preview_jpeg = match payload.format {
            DisplayFrameFormat::Jpeg => Some(Arc::clone(&payload_data)),
            DisplayFrameFormat::Rgb => encoded.preview_jpeg.map(Arc::new),
        };
        if let Some(preview_jpeg) = preview_jpeg.as_ref() {
            publish_display_frame_snapshot(
                &display_frames,
                device_id,
                &target.geometry,
                Arc::clone(preview_jpeg),
            )
            .await;
        }
        record_display_write_attempt(&display_frames).await;
        let write_result = output_lane.write(Arc::clone(&payload)).await;
        if let Some(interval) = send_interval {
            next_send_at = advance_deadline(next_send_at, interval, Instant::now());
        }
        let display_format = payload.format;
        let display_bytes = payload.data.len();
        let previous_payload = last_delivered_payload.replace(Arc::clone(&payload));
        let previous_preview_jpeg =
            std::mem::replace(&mut last_delivered_preview_jpeg, preview_jpeg);
        recycle_display_payload_buffers(previous_payload, previous_preview_jpeg, &mut encode_state);
        dark_owed = shows_nothing && write_result.is_err();
        next_hold_refresh_at = static_hold_refresh_deadline(
            dark_owed || should_refresh_static_hold(&power_state),
            last_delivered_payload.is_some(),
            static_hold_refresh_interval,
        );
        if let Err(error) = write_result {
            record_display_write_failure(&display_frames).await;
            maybe_warn_display_error(&mut last_warned_at, &target, &error);
            // Part of the frame may have reached the panel, so nothing is
            // known to be on it.
            dark_delivered = false;
            last_delivered_input = None;
            continue;
        }
        record_display_write_success(&display_frames).await;
        dark_delivered = shows_nothing;
        last_delivered_input = Some(DisplayFrameInputState::capture(&frames, &target));
        delivered_frame_number = delivered_frame_number.saturating_add(1);

        trace!(
            device = %target.name,
            backend_id = %backend_key,
            device_id = %device_id,
            display_format = %display_format,
            display_bytes,
            target_fps,
            "display frame delivered"
        );
    }
}

/// Encode what a lane handed over, each kind of source by its own path.
fn encode_source_frame(
    source: DisplayWorkerFrameSource,
    geometry: &DisplayGeometry,
    brightness: f32,
    frame_format: DisplayFrameFormat,
    include_preview_jpeg: bool,
    encode_state: &mut DisplayEncodeState,
) -> anyhow::Result<super::encode::EncodedDisplayFrame> {
    match source {
        DisplayWorkerFrameSource::Backdrop {
            frame,
            viewport,
            cropped,
        } => {
            if cropped {
                encode_cropped_backdrop_frame(
                    frame.as_ref(),
                    geometry,
                    brightness,
                    frame_format,
                    include_preview_jpeg,
                    encode_state,
                )
            } else {
                encode_canvas_frame(
                    frame.as_ref(),
                    &viewport,
                    geometry,
                    brightness,
                    frame_format,
                    include_preview_jpeg,
                    encode_state,
                )
            }
        }
        DisplayWorkerFrameSource::Direct(frame) => match frame.as_ref() {
            DisplayZoneFrame::Canvas(frame) | DisplayZoneFrame::Dark(frame) => {
                encode_finalized_canvas_frame(
                    frame,
                    geometry,
                    frame_format,
                    include_preview_jpeg,
                    encode_state,
                )
            }
            DisplayZoneFrame::Yuv420(frame) => encode_finalized_yuv420_frame(
                frame,
                frame_format,
                include_preview_jpeg,
                encode_state,
            ),
            DisplayZoneFrame::Backdrop(backdrop) => encode_canvas_frame(
                &backdrop.frame,
                &backdrop.viewport,
                geometry,
                brightness,
                frame_format,
                include_preview_jpeg,
                encode_state,
            ),
        },
        DisplayWorkerFrameSource::Face {
            backdrop_frame,
            backdrop_cropped,
            face_frame,
            viewport,
            blend_mode,
            opacity,
        } => encode_face_backdrop_blend(
            backdrop_frame.as_deref(),
            backdrop_cropped,
            face_frame.as_ref(),
            &viewport,
            geometry,
            brightness,
            blend_mode,
            opacity,
            frame_format,
            include_preview_jpeg,
            encode_state,
        ),
    }
}

fn target_interval_for_fps(target_fps: u32) -> Option<Duration> {
    if target_fps == 0 {
        return None;
    }

    Some(Duration::from_secs_f64(1.0 / f64::from(target_fps)))
}

async fn record_display_write_attempt(display_frames: &Arc<RwLock<DisplayFrameRuntime>>) {
    display_frames.write().await.record_write_attempt(false);
}

fn recycle_display_payload_buffers(
    payload: Option<Arc<OwnedDisplayFramePayload>>,
    preview_jpeg: Option<Arc<Vec<u8>>>,
    encode_state: &mut DisplayEncodeState,
) {
    let Some(payload) = payload else {
        return;
    };

    match payload.format {
        DisplayFrameFormat::Jpeg => drop(preview_jpeg),
        DisplayFrameFormat::Rgb => {
            recycle_arc_vec_buffer(preview_jpeg, &mut encode_state.jpeg_buffer);
        }
    }

    let Ok(payload) = Arc::try_unwrap(payload) else {
        return;
    };
    match payload.format {
        DisplayFrameFormat::Jpeg => {
            recycle_arc_vec_buffer(Some(payload.data), &mut encode_state.jpeg_buffer);
        }
        DisplayFrameFormat::Rgb => {
            recycle_arc_vec_buffer(Some(payload.data), &mut encode_state.rgb_buffer);
        }
    }
}

fn recycle_arc_vec_buffer(buffer: Option<Arc<Vec<u8>>>, target: &mut Vec<u8>) {
    let Some(buffer) = buffer else {
        return;
    };
    let Ok(mut buffer) = Arc::try_unwrap(buffer) else {
        return;
    };
    buffer.clear();
    if buffer.capacity() > target.capacity() {
        *target = buffer;
    }
}

async fn record_display_encode_success(
    display_frames: &Arc<RwLock<DisplayFrameRuntime>>,
    elapsed: Duration,
    encoded_bytes: usize,
) {
    display_frames
        .write()
        .await
        .record_encode_success(elapsed, encoded_bytes);
}

async fn record_display_encode_failure(
    display_frames: &Arc<RwLock<DisplayFrameRuntime>>,
    elapsed: Duration,
) {
    display_frames.write().await.record_encode_failure(elapsed);
}

async fn record_display_write_success(display_frames: &Arc<RwLock<DisplayFrameRuntime>>) {
    display_frames.write().await.record_write_success();
}

async fn record_display_write_failure(display_frames: &Arc<RwLock<DisplayFrameRuntime>>) {
    display_frames.write().await.record_write_failure();
}

fn should_refresh_static_hold(power_state: &watch::Receiver<OutputPowerState>) -> bool {
    let state = *power_state.borrow();
    state.sleeping() && state.effective_off_output_behavior() == OffOutputBehavior::Static
}

fn static_hold_refresh_deadline(
    refreshes: bool,
    has_cached_payload: bool,
    refresh_interval: Duration,
) -> Option<Instant> {
    if !refreshes || !has_cached_payload {
        return None;
    }

    Instant::now().checked_add(refresh_interval)
}

fn maybe_warn_display_error<E: std::fmt::Display + ?Sized>(
    last_warned_at: &mut Option<Instant>,
    target: &DisplayTarget,
    error: &E,
) {
    let should_warn =
        last_warned_at.is_none_or(|last| last.elapsed() >= DISPLAY_ERROR_WARN_INTERVAL);
    if !should_warn {
        trace!(
            device = %target.name,
            backend_id = %target.backend_id,
            device_id = %target.device_id,
            error = %error,
            "suppressing repeated display write error"
        );
        return;
    }

    *last_warned_at = Some(Instant::now());
    warn!(
        device = %target.name,
        backend_id = %target.backend_id,
        device_id = %target.device_id,
        error = %error,
        "failed to push automatic display frame"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct(frame: &Arc<DisplayZoneFrame>) -> DisplayWorkerFrameSet {
        DisplayWorkerFrameSet {
            source: DisplayWorkerFrameSource::Direct(Arc::clone(frame)),
        }
    }

    #[tokio::test]
    async fn paced_write_samples_the_latest_frame_even_when_the_deadline_is_ready() {
        let first = Arc::new(DisplayZoneFrame::Canvas(CanvasFrame::empty()));
        let latest = Arc::new(DisplayZoneFrame::Canvas(CanvasFrame::empty()));
        for wake in [DisplayWake::Fresh, DisplayWake::StaticHold] {
            let (tx, mut rx) = watch::channel(Some(direct(&first)));
            let deadline = Instant::now();
            tx.send_replace(Some(direct(&latest)));
            let frame = wake
                .at_deadline(&mut rx, deadline)
                .await
                .expect("open worker");
            let Some(DisplayWorkerFrameSet {
                source: DisplayWorkerFrameSource::Direct(source),
            }) = frame
            else {
                panic!("expected the latest direct frame");
            };
            assert!(Arc::ptr_eq(&source, &latest));
            assert!(!rx.has_changed().expect("open worker"));
            assert!(matches!(
                DisplayWake::StaticHold.at_deadline(&mut rx, deadline).await,
                Ok(None)
            ));
        }
    }
}
