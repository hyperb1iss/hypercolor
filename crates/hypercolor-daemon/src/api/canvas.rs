//! Canvas endpoints — `/api/v1/canvas/*`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::api::extract::{ApiPath, ApiQuery};
use crate::app_state::AppState;
use crate::canvas_capture::{
    CanvasCaptureRequest, CanvasImageFormat, CapturedCanvasFrame, capture_canvas, capture_zone,
};
use crate::domain::{DomainError, ResourceKind};

/// Encoding and output size of a canvas or zone still.
#[derive(Debug, Clone, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CanvasFrameQuery {
    /// Image encoding: `jpeg` (default) or `png`.
    #[serde(default)]
    pub format: CanvasImageFormat,
    /// Output width in pixels. Omit or pass 0 for the canvas width; set only
    /// one side to keep the canvas aspect ratio. Never upscales.
    #[serde(default)]
    pub width: u32,
    /// Output height in pixels, with the same rules as `width`.
    #[serde(default)]
    pub height: u32,
}

/// `GET /api/v1/canvas/frame` — one still of the composed effect canvas.
///
/// Waits briefly for a frame rendered after the request so the image reflects
/// the current scene. `X-Canvas-Fresh: 0` marks the latest available preview
/// when no new full-size frame arrived in time.
pub async fn get_canvas_frame(
    State(state): State<Arc<AppState>>,
    ApiQuery(query): ApiQuery<CanvasFrameQuery>,
) -> Response {
    let request = CanvasCaptureRequest {
        width: query.width,
        height: query.height,
        ..CanvasCaptureRequest::single(query.format)
    };
    match capture_canvas(&state.preview_runtime, request).await {
        Ok(mut frames) => match frames.pop() {
            Some(frame) => canvas_frame_response(frame),
            None => {
                DomainError::service_unavailable("Canvas capture returned no frame").into_response()
            }
        },
        Err(error) => error.into_response(),
    }
}

/// Capture a still image of one live zone, with a content validator for camera clients.
///
/// # Errors
///
/// Returns a missing-zone error for unknown IDs, a validation error for oversized
/// dimensions, or service unavailable when the zone has no published preview.
pub async fn get_zone_frame(
    State(state): State<Arc<AppState>>,
    ApiPath(raw_zone): ApiPath<String>,
    ApiQuery(query): ApiQuery<CanvasFrameQuery>,
    headers: HeaderMap,
) -> Result<Response, DomainError> {
    let zone = super::scene::resolve_zone_id(&state, &raw_zone).await?;
    let (scene, native_extent) = state
        .scene_manager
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
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone))?;
    let frame = capture_zone(
        &state.preview_runtime,
        scene,
        zone,
        native_extent,
        CanvasCaptureRequest {
            width: query.width,
            height: query.height,
            ..CanvasCaptureRequest::single(query.format)
        },
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        let etag = format!("\"{}\"", crate::effect_covers::sha256_hex(&frame.bytes));
        let mut response = if super::if_none_match_names(&headers, &etag) {
            StatusCode::NOT_MODIFIED.into_response()
        } else {
            (
                [(header::CONTENT_TYPE, frame.format.mime_type())],
                frame.bytes,
            )
                .into_response()
        };
        response.headers_mut().insert(
            header::ETAG,
            HeaderValue::from_str(&etag).expect("quoted SHA-256 is a valid ETag"),
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        response
    })
    .await
    .map_err(|error| DomainError::Internal(error.into()))
}

fn canvas_frame_response(frame: CapturedCanvasFrame) -> Response {
    let mut response = (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static(frame.format.mime_type()),
        )],
        frame.bytes,
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert("X-Canvas-Frame-Number", frame.frame_number.into());
    headers.insert("X-Canvas-Timestamp-Ms", frame.timestamp_ms.into());
    headers.insert("X-Canvas-Width", frame.width.into());
    headers.insert("X-Canvas-Height", frame.height.into());
    headers.insert("X-Canvas-Source-Width", frame.source_width.into());
    headers.insert("X-Canvas-Source-Height", frame.source_height.into());
    headers.insert(
        "X-Canvas-Fresh",
        HeaderValue::from_static(if frame.fresh { "1" } else { "0" }),
    );
    response
}
