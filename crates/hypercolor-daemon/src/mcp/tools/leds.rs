//! Inspect the RGB bytes queued for one physical output.

use hypercolor_core::device::manager::QueuedLedFrame;
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::ToSchema;

use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::canvas_capture::{FRESH_FRAME_TIMEOUT, MAX_CAPTURE_FRAMES};
use crate::domain::DomainError;
use crate::mcp::selector::{self, SelectorCandidate};

pub(super) fn build_capture_leds() -> ToolDefinition {
    ToolDefinition {
        name: "capture_leds".into(),
        title: "Capture LED Output".into(),
        description: "Read a device's latest queued RGB bytes in LED order, after sampling and brightness, before driver encoding or suppression. This cannot confirm delivery. Bursts sample subsequent queue changes and can skip updates or end early on a quiet queue. min_rgb and max_rgb are channel extremes per LED. toggles counts transitions between black and lit per LED.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "device": {
                    "type": "string",
                    "description": "Device ID, exact name, or unique name substring"
                },
                "frames": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_CAPTURE_FRAMES,
                    "default": 1
                }
            },
            "required": ["device"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<LedCapture>(),
        read_only: true,
        destructive: false,
        idempotent: false,
    }
}

#[derive(Serialize, ToSchema)]
struct LedCapture {
    device_id: String,
    name: String,
    queue_generation: u64,
    frames: Vec<LedFrame>,
    min_rgb: Vec<[u8; 3]>,
    max_rgb: Vec<[u8; 3]>,
    toggles: Vec<u32>,
}

#[derive(Serialize, ToSchema)]
struct LedFrame {
    sequence: u64,
    /// Milliseconds since this payload was queued, measured at the end of the burst.
    age_ms: u64,
    cached_reassertion: bool,
    rgb: Vec<[u8; 3]>,
}

pub(super) async fn handle_capture_leds_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let query = params["device"]
        .as_str()
        .ok_or_else(|| ToolError::MissingParam("device".into()))?;
    let candidates = state
        .device_registry
        .list()
        .await
        .into_iter()
        .map(|device| {
            SelectorCandidate::named(
                device.info.id.to_string(),
                device.info.name.clone(),
                device.info,
            )
        })
        .collect();
    let info = selector::resolve(query, candidates)
        .map_err(|error| ToolError::selector("device", error))?;
    let mut reader = state.domains.output.subscribe_led_output(&info).await?;
    let mut burst = Vec::new();
    for _ in 0..params["frames"].as_u64().unwrap_or(1) {
        let Ok(Some(frame)) = tokio::time::timeout(FRESH_FRAME_TIMEOUT, reader.next_frame()).await
        else {
            break;
        };
        burst.push(frame);
    }
    serialize_result(summarize(info.id.to_string(), info.name, burst)?)
}

fn summarize(
    device_id: String,
    name: String,
    burst: Vec<QueuedLedFrame>,
) -> Result<LedCapture, DomainError> {
    let Some(first) = burst.first() else {
        return Err(DomainError::service_unavailable("No LED payload available"));
    };
    let queue_generation = first.id.queue_generation;
    let mut min_rgb = first.colors.clone();
    let mut max_rgb = min_rgb.clone();
    let mut toggles = vec![0; min_rgb.len()];
    let mut frames = Vec::<LedFrame>::with_capacity(burst.len());
    let now = std::time::Instant::now();
    for frame in burst {
        if frame.id.queue_generation != queue_generation || frame.colors.len() != min_rgb.len() {
            return Err(DomainError::conflict(
                "LED output changed shape or restarted during capture",
            ));
        }
        if let Some(previous) = frames.last() {
            for (idx, color) in frame.colors.iter().enumerate() {
                for (channel, &value) in color.iter().enumerate() {
                    min_rgb[idx][channel] = min_rgb[idx][channel].min(value);
                    max_rgb[idx][channel] = max_rgb[idx][channel].max(value);
                }
                toggles[idx] += u32::from((previous.rgb[idx] == [0; 3]) != (*color == [0; 3]));
            }
        }
        frames.push(LedFrame {
            sequence: frame.id.sequence,
            age_ms: u64::try_from(now.saturating_duration_since(frame.produced_at).as_millis())
                .unwrap_or(u64::MAX),
            cached_reassertion: frame.cached_reassertion,
            rgb: frame.colors,
        });
    }
    Ok(LedCapture {
        device_id,
        name,
        queue_generation,
        frames,
        min_rgb,
        max_rgb,
        toggles,
    })
}
