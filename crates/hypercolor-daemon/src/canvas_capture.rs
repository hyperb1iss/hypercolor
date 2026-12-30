//! One-shot captures of the composed effect canvas.
//!
//! The canvas lane only publishes while something subscribes to it, so a
//! capture registers its own full-resolution demand, waits for a frame the
//! render thread produced after that registration, and encodes it as a
//! standalone image. Dropping the receiver withdraws the demand, so a capture
//! leaves no standing preview cost behind.

use std::time::Duration;

use hypercolor_core::bus::CanvasFrame;
use hypercolor_types::scene::{SceneId, ZoneId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::api::ws::{CanvasStillFormat, encode_canvas_still};
use crate::domain::scene::SceneService;
use crate::domain::{DomainError, ResourceKind};
use crate::preview_runtime::{
    PreviewFrameReceiver, PreviewPixelFormat, PreviewRuntime, PreviewStreamDemand,
    ZonePreviewSelection,
};

/// Most frames one capture may return.
pub const MAX_CAPTURE_FRAMES: u32 = 8;
/// Longest pause a burst may leave between frames.
pub const MAX_CAPTURE_INTERVAL: Duration = Duration::from_secs(2);
/// Largest output side a capture accepts.
pub const MAX_CAPTURE_DIMENSION: u32 = 4096;
/// How long a capture waits for a newly rendered frame before it settles for
/// the latest published one and reports it as not fresh.
pub const FRESH_FRAME_TIMEOUT: Duration = Duration::from_millis(1500);

/// Publication rate the capture asks for while it waits, so the first fresh
/// frame lands within one render tick instead of one preview tick.
const CAPTURE_DEMAND_FPS: u32 = 60;

/// Image encoding for a canvas capture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasImageFormat {
    /// Baseline JPEG: small, slightly soft on hard color edges.
    #[default]
    Jpeg,
    /// Lossless PNG: exact pixel values, several times larger.
    Png,
}

impl CanvasImageFormat {
    /// MIME type of the encoded bytes.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }

    const fn still_format(self) -> CanvasStillFormat {
        match self {
            Self::Jpeg => CanvasStillFormat::Jpeg,
            Self::Png => CanvasStillFormat::Png,
        }
    }
}

/// What one capture should return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasCaptureRequest {
    /// Frame count, `1..=MAX_CAPTURE_FRAMES`.
    pub frames: u32,
    /// Pause between burst frames; ignored for a single frame.
    pub interval: Duration,
    /// Output width in pixels; `0` keeps the canvas width.
    pub width: u32,
    /// Output height in pixels; `0` keeps the canvas height.
    pub height: u32,
    /// Image encoding.
    pub format: CanvasImageFormat,
}

impl CanvasCaptureRequest {
    /// One full-resolution frame in the given encoding.
    #[must_use]
    pub const fn single(format: CanvasImageFormat) -> Self {
        Self {
            frames: 1,
            interval: Duration::ZERO,
            width: 0,
            height: 0,
            format,
        }
    }

    fn validate(&self) -> Result<(), DomainError> {
        if !(1..=MAX_CAPTURE_FRAMES).contains(&self.frames) {
            return Err(DomainError::validation_field(
                "frames",
                format!("frames must be between 1 and {MAX_CAPTURE_FRAMES}"),
            ));
        }
        if self.interval > MAX_CAPTURE_INTERVAL {
            return Err(DomainError::validation_field(
                "interval_ms",
                format!(
                    "interval_ms must be at most {}",
                    MAX_CAPTURE_INTERVAL.as_millis()
                ),
            ));
        }
        for (field, value) in [("width", self.width), ("height", self.height)] {
            if value > MAX_CAPTURE_DIMENSION {
                return Err(DomainError::validation_field(
                    field,
                    format!("{field} must be at most {MAX_CAPTURE_DIMENSION}"),
                ));
            }
        }
        Ok(())
    }
}

/// One encoded canvas frame.
#[derive(Debug, Clone)]
pub struct CapturedCanvasFrame {
    /// Render frame counter of the captured canvas.
    pub frame_number: u32,
    /// Daemon-relative timestamp of the captured canvas, in milliseconds.
    pub timestamp_ms: u32,
    /// Encoded image width.
    pub width: u32,
    /// Encoded image height.
    pub height: u32,
    /// Canvas width the frame was rendered at.
    pub source_width: u32,
    /// Canvas height the frame was rendered at.
    pub source_height: u32,
    /// Whether a full-size frame arrived after the capture began. If the
    /// renderer goes quiet the last available preview can be stale.
    pub fresh: bool,
    /// Encoding of [`Self::bytes`].
    pub format: CanvasImageFormat,
    /// Encoded image file.
    pub bytes: Vec<u8>,
}

/// Capture one frame or a short burst of the composed canvas.
///
/// A burst stops early at the first stale frame, because a render thread
/// that stopped publishing would only repeat it.
///
/// # Errors
///
/// Returns a validation error for out-of-range requests, and
/// `ServiceUnavailable` when no canvas frame has been rendered at all.
pub async fn capture_canvas(
    preview: &PreviewRuntime,
    request: CanvasCaptureRequest,
) -> Result<Vec<CapturedCanvasFrame>, DomainError> {
    request.validate()?;

    let mut receiver = preview.internal_canvas_receiver(PreviewStreamDemand {
        fps: CAPTURE_DEMAND_FPS,
        format: PreviewPixelFormat::Rgba,
        width: 0,
        height: 0,
    });
    // Everything published before the capture began is stale. Marking once,
    // rather than before each wait, keeps a frame the renderer published
    // during a burst's interval sleep counted as fresh.
    drop(receiver.borrow_and_update());

    let mut captured = Vec::with_capacity(usize::try_from(request.frames).unwrap_or(1));
    for index in 0..request.frames {
        if index > 0 && !request.interval.is_zero() {
            tokio::time::sleep(request.interval).await;
        }
        let (frame, fresh) = next_frame(preview, &mut receiver).await;
        if frame.width == 0 || frame.height == 0 {
            return Err(DomainError::service_unavailable(
                "No canvas frame has been rendered yet; apply an effect and capture again",
            ));
        }
        captured.push(encode(frame, fresh, &request).await?);
        if !fresh {
            break;
        }
    }
    Ok(captured)
}

async fn zone_target(
    scenes: &SceneService,
    zone: ZoneId,
) -> Result<(SceneId, (u32, u32)), DomainError> {
    scenes
        .read_with(|manager| {
            let scene = manager.active_scene()?;
            let extent = |zone: &hypercolor_types::scene::Zone| {
                (zone.layout.canvas_width, zone.layout.canvas_height)
            };
            let dimensions = scene
                .zones
                .iter()
                .find(|candidate| candidate.id == zone)
                .map(extent)
                .or_else(|| {
                    let device = manager.screen_of_view(&scene.id, zone)?;
                    manager
                        .screen_view(&scene.id, device)
                        .map(|view| extent(&view.zone))
                })?;
            Some((scene.id, dimensions))
        })
        .await
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoneCaptureMode {
    /// A camera can revalidate a still from an active preview immediately.
    Camera,
    /// Wait for a publication after the request even if a viewer is active.
    Fresh,
}

/// Capture the selected zone while holding demand for that zone alone.
pub(crate) async fn capture_zone(
    preview: &PreviewRuntime,
    scenes: &SceneService,
    zone: ZoneId,
    mode: ZoneCaptureMode,
    request: CanvasCaptureRequest,
) -> Result<Vec<CapturedCanvasFrame>, DomainError> {
    request.validate()?;
    let (scene, native_extent) = zone_target(scenes, zone).await?;
    // A cached frame can outlive the last viewer if the render loop parks.
    // Keep the first new camera request subscribed until rendering wakes.
    let can_use_latest =
        mode == ZoneCaptureMode::Camera && preview.zone_preview_selection().includes(&zone);
    let mut receiver = preview.selected_zone_preview_receiver(
        ZonePreviewSelection::from_zone_ids([zone]),
        PreviewStreamDemand {
            fps: CAPTURE_DEMAND_FPS,
            format: PreviewPixelFormat::Rgba,
            width: 0,
            height: 0,
        },
    );
    let latest = |receiver: &mut crate::preview_runtime::ZonePreviewFrameReceiver| {
        receiver
            .borrow_and_update()
            .iter()
            .find(|item| item.scene_id == scene && item.zone_id == zone)
            .map(|item| item.frame.clone())
            .filter(|frame| frame.width > 0 && frame.height > 0)
    };
    let mut previous = latest(&mut receiver).map(|frame| frame.frame_number);
    let mut captured = Vec::new();
    for index in 0..request.frames {
        if index > 0 && !request.interval.is_zero() {
            tokio::time::sleep(request.interval).await;
        }
        let deadline = tokio::time::Instant::now() + FRESH_FRAME_TIMEOUT;
        let mut waiting = true;
        let (frame, fresh) = loop {
            if let Some(frame) = latest(&mut receiver) {
                // The GPU can retain a smaller readback while the native one
                // is staged. Another zone's publication may repeat ours.
                let native = frame.width >= native_extent.0 && frame.height >= native_extent.1;
                let fresh = native
                    && Some(frame.frame_number) != previous
                    && !preview.is_render_resume_frame(frame.frame_number);
                if fresh || (index == 0 && can_use_latest && native) || !waiting {
                    break (frame, fresh);
                }
            }
            if !waiting {
                return Err(DomainError::service_unavailable(
                    "No preview frame is available for this zone",
                ));
            }
            waiting = matches!(
                tokio::time::timeout_at(deadline, receiver.changed()).await,
                Ok(Ok(()))
            );
        };
        previous = Some(frame.frame_number);
        captured.push(encode(frame, fresh, &request).await?);
        if !fresh {
            break;
        }
    }
    Ok(captured)
}

/// Take the next frame the receiver has not seen yet, waiting for one when
/// necessary, and fall back to the latest published frame when none arrives
/// in time.
///
/// A capture of an idle daemon wakes a parked render loop. The first frame
/// after that wake still composes producer output requested before the
/// park, so the capture waits for the frame after it, which is rendered
/// from the capture's own request. A smaller preview already in flight
/// when the capture subscribed can also arrive during this wait.
async fn next_frame(
    preview: &PreviewRuntime,
    receiver: &mut PreviewFrameReceiver,
) -> (CanvasFrame, bool) {
    let deadline = tokio::time::Instant::now() + FRESH_FRAME_TIMEOUT;
    let mut published = false;
    loop {
        let changed = tokio::time::timeout_at(deadline, receiver.changed()).await;
        let frame = receiver.borrow_and_update().clone();
        if !matches!(changed, Ok(Ok(()))) {
            let fresh = published && !frame.is_reduced_preview();
            return (frame, fresh);
        }
        if frame.is_reduced_preview() {
            continue;
        }
        published = true;
        if !preview.is_render_resume_frame(frame.frame_number) {
            return (frame, true);
        }
    }
}

async fn encode(
    frame: CanvasFrame,
    fresh: bool,
    request: &CanvasCaptureRequest,
) -> Result<CapturedCanvasFrame, DomainError> {
    // Never upscale. A requested side at or past the source size is dropped,
    // so it follows the other side's aspect ratio, or the source size when
    // both are dropped.
    let width = if request.width >= frame.width {
        0
    } else {
        request.width
    };
    let height = if request.height >= frame.height {
        0
    } else {
        request.height
    };
    let format = request.format;
    tokio::task::spawn_blocking(move || {
        let still = encode_canvas_still(&frame, format.still_format(), width, height)?;
        Ok::<_, anyhow::Error>(CapturedCanvasFrame {
            frame_number: frame.frame_number,
            timestamp_ms: frame.timestamp_ms,
            width: still.width,
            height: still.height,
            source_width: frame.width,
            source_height: frame.height,
            fresh,
            format,
            bytes: still.bytes,
        })
    })
    .await
    .map_err(|error| DomainError::Internal(anyhow::anyhow!("canvas encode task failed: {error}")))?
    .map_err(DomainError::Internal)
}
