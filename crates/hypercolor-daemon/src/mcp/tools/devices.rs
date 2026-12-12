//! Device-related MCP tools: `get_devices`, `set_brightness`.

use serde_json::{Value, json};

use super::zones::requested_zone;
use super::{ToolDefinition, ToolError, brightness_percent, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::domain::output;
use crate::domain::zone::{UpdateZone, update_zone};
use crate::mcp::results::{BrightnessResult, BrightnessScope, DeviceInventoryResult, ZoneRef};
use hypercolor_core::scene::ZoneMetaPatch;
use hypercolor_types::api::output::OutputPatchRequest;

// ── Tool Definitions ──────────────────────────────────────────────────────

pub(super) fn build_get_devices() -> ToolDefinition {
    ToolDefinition {
        name: "get_devices".into(),
        title: "List RGB Devices".into(),
        description: "Enumerate all known RGB devices with their connection status, driver origin, output backend, LED count, and zone configuration.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "status": {
                    "type": "string",
                    "enum": ["all", "connected", "disconnected"],
                    "default": "all",
                    "description": "Filter by connection status"
                },
                "driver_id": {
                    "type": "string",
                    "description": "Optional driver module id filter. Use ids reported by device origin metadata."
                },
                "backend_id": {
                    "type": "string",
                    "description": "Optional output backend id filter. Use ids reported by device origin metadata."
                }
            },
            "additionalProperties": false
        }),
        output_schema: output_schema::<DeviceInventoryResult>(),
        read_only: true,
        destructive: false,
        idempotent: true,
    }
}

pub(super) fn build_set_brightness() -> ToolDefinition {
    ToolDefinition {
        name: "set_brightness".into(),
        title: "Set Brightness".into(),
        description: "Set brightness as a percentage from 0 (off/dark) to 100 (maximum); the change is immediate. With `zone`, set that zone's own brightness; without it, set the global brightness every zone is scaled by.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "brightness": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 100,
                    "description": "Brightness percentage (0 = off, 100 = full brightness)"
                },
                "zone": {
                    "type": "string",
                    "description": "Zone ID, or its exact name in any case, as get_status or hypercolor://zones lists it. Omit to set global brightness."
                }
            },
            "required": ["brightness"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<BrightnessResult>(),
        read_only: false,
        destructive: false,
        idempotent: true,
    }
}

// ── Handlers ──────────────────────────────────────────────────────────────

pub(super) async fn handle_get_devices_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let filter = crate::mcp::payload::DeviceInventoryFilter::from_params(params);
    serialize_result(crate::mcp::payload::build_device_inventory_payload(state, filter).await)
}

pub(super) async fn handle_set_brightness_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let brightness = params
        .get("brightness")
        .and_then(Value::as_u64)
        .ok_or_else(|| ToolError::MissingParam("brightness".into()))?;

    if brightness > 100 {
        return Err(ToolError::InvalidParam {
            param: "brightness".into(),
            reason: "must be between 0 and 100".into(),
        });
    }

    let brightness_u16 = u16::try_from(brightness).unwrap_or(100);
    let normalized = f32::from(brightness_u16) / 100.0;

    if let Some(zone) = requested_zone(params, state).await? {
        let updated = update_zone(
            &state.domains.scene,
            UpdateZone {
                zone_id: zone.id,
                patch: ZoneMetaPatch {
                    brightness: Some(normalized),
                    ..ZoneMetaPatch::default()
                },
                fence: None,
            },
        )
        .await?;
        return serialize_result(BrightnessResult {
            brightness: brightness_percent(updated.zone.brightness),
            scope: BrightnessScope::Zone,
            previous_brightness: brightness_percent(updated.previous.brightness),
            zone: Some(ZoneRef::of(&updated.zone)),
        });
    }

    let outcome = output::patch_output(
        &state.domains.output,
        OutputPatchRequest {
            power: None,
            brightness: Some(normalized),
        },
    )
    .await?;

    serialize_result(BrightnessResult {
        brightness: brightness_percent(outcome.output.brightness),
        scope: BrightnessScope::Global,
        previous_brightness: brightness_percent(
            outcome
                .previous_brightness
                .expect("brightness patch must return its serialized predecessor"),
        ),
        zone: None,
    })
}
