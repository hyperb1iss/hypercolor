//! Zone addressing shared by every MCP tool that takes a `zone` or `zones`.

use hypercolor_types::api::scene::{SceneDocument, ZoneResource};
use hypercolor_types::scene::ZoneId;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::{ToolDefinition, ToolError, effects, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::domain::zone_selector::{ZoneCandidate, ZoneSelectorError, select_zone, select_zones};
use crate::mcp::results::{
    EditedZone, InspectZoneResult, ZoneControlResult, ZoneDelivery, ZoneRef,
};
use crate::mcp::selector::{SelectorCandidateDetail, SelectorError};

/// [`ZoneMatch::Partial`] is kept for the tools that accepted a unique part
/// of a name before every tool could address a zone by name: `add_layer`,
/// `clear_zone`, and `adjust_controls`.
pub(super) use crate::domain::zone_selector::ZoneMatch;

/// Resolve a `zone` argument against the live scene's lighting zones; see
/// [`select_zone`].
pub(super) fn resolve_zone(
    query: &str,
    document: &SceneDocument,
    mode: ZoneMatch,
) -> Result<ZoneResource, ToolError> {
    select_zone(query, &document.zones, mode)
        .cloned()
        .map_err(|error| zone_error("zone", error))
}

/// The zone a call's optional `zone` argument names exactly, resolved
/// against the live scene, or `None` when the call names none.
pub(super) async fn requested_zone(
    params: &Value,
    state: &AppState,
) -> Result<Option<ZoneResource>, ToolError> {
    let Some(query) = params.get("zone").and_then(Value::as_str) else {
        return Ok(None);
    };
    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    resolve_zone(query, &document, ZoneMatch::Exact).map(Some)
}

/// The zones a call's optional `zones` argument names exactly, resolved
/// against the live scene, or `None` when the call names none.
pub(super) async fn requested_zones(
    params: &Value,
    state: &AppState,
) -> Result<Option<Vec<ZoneId>>, ToolError> {
    let Some(queries) = params.get("zones").and_then(Value::as_array) else {
        return Ok(None);
    };
    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    select_zones(queries.iter().filter_map(Value::as_str), &document.zones)
        .map(Some)
        .map_err(|error| zone_error("zones", error))
}

/// The JSON schema of an optional `zones` argument.
pub(super) fn zones_schema(description: &str) -> Value {
    serde_json::json!({
        "type": "array",
        "description": description,
        "minItems": 1,
        "items": { "type": "string" }
    })
}

pub(super) fn zone_include_schema() -> Value {
    json!({
        "type": "array",
        "description": "Zone details to return alongside the layer stack. Omit for a compact reply.",
        "items": { "type": "string", "enum": ["members", "layout"] },
        "default": []
    })
}

pub(super) fn edited_zone(zone: ZoneResource, params: &Value) -> EditedZone {
    let includes = |key: &str| {
        params["include"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item == key))
    };
    EditedZone {
        id: zone.id.to_string(),
        name: zone.name,
        description: zone.description,
        audio: zone.audio,
        color: zone.color,
        display_target: zone.display_target,
        role: zone.role,
        enabled: zone.enabled,
        brightness: zone.brightness,
        scene: zone.scene,
        layers: zone.layers,
        members: includes("members").then_some(zone.members),
        layout: zone.layout.filter(|_| includes("layout")),
    }
}

fn zone_error(param: &'static str, error: ZoneSelectorError) -> ToolError {
    let message = error.to_string();
    let details = |candidates: Vec<ZoneCandidate>| {
        candidates
            .into_iter()
            .map(|zone| SelectorCandidateDetail {
                id: zone.id.to_string(),
                name: Some(zone.name),
            })
            .collect()
    };
    let (selector, suggestion) = match error {
        ZoneSelectorError::NoMatch {
            query,
            candidates,
            suggestion,
        } => (
            SelectorError::NoMatch {
                query,
                candidates: details(candidates),
            },
            suggestion,
        ),
        ZoneSelectorError::Ambiguous { query, candidates } => (
            SelectorError::Ambiguous {
                query,
                candidates: details(candidates),
            },
            None,
        ),
        ZoneSelectorError::Screen { .. } => {
            return ToolError::InvalidParam {
                param: param.into(),
                reason: format!("{message}; screens take their content through set_display_face"),
            };
        }
    };
    ToolError::ZoneSelector {
        param,
        message,
        selector,
        suggestion,
    }
}

impl ZoneRef {
    pub(super) fn of(zone: &hypercolor_types::scene::Zone) -> Self {
        Self {
            id: zone.id.to_string(),
            name: zone.name.clone(),
        }
    }
}

pub(super) fn build_inspect_zone() -> ToolDefinition {
    ToolDefinition {
        name: "inspect_zone".into(),
        title: "Inspect Zone".into(),
        description: "Read one zone's members, layers and controls, scene revision, and global power. Brightness values are fractions (0-1). Preview add_layer targets with outputs. Device queue counters cover the entire device and cannot confirm a lamp changed. Missing samples mean unknown delivery.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "zone": { "type": "string", "description": "Lighting zone ID or exact name" },
                "outputs": effects::outputs_schema()
            },
            "required": ["zone"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<InspectZoneResult>(),
        read_only: true,
        destructive: false,
        idempotent: true,
    }
}

pub(super) async fn handle_inspect_zone_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let query = params["zone"]
        .as_str()
        .ok_or_else(|| ToolError::MissingParam("zone".into()))?;
    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    let zone = resolve_zone(query, &document, ZoneMatch::Exact)?;
    let selected_outputs = match params["outputs"].as_array() {
        Some(queries) => effects::resolve_scope(state, &zone, queries).await?.outputs,
        None => zone
            .members
            .iter()
            .map(|member| member.id.0.clone())
            .collect(),
    };
    let metrics = state.device_metrics.load();
    let (delivery, unobserved_outputs) = delivery_for_outputs(&zone, &selected_outputs, &metrics);
    let (released_devices, pending_devices) = state
        .domains
        .layout
        .release_status(&state.domains.devices.discovery_runtime(), &zone)
        .await;
    serialize_result(InspectZoneResult {
        released_devices,
        pending_devices,
        run_epoch: document.run_epoch,
        revision: document.revision,
        zone,
        global_output: crate::domain::output::get_output(&state.domains.output),
        selected_outputs,
        sampled_at_ms: (metrics.taken_at_ms > 0).then_some(metrics.taken_at_ms),
        delivery,
        unobserved_outputs,
    })
}

/// Match only the layout bindings present when the device was sampled.
/// A device can drive several logical outputs, even across zones.
fn delivery_for_outputs(
    zone: &ZoneResource,
    selected: &[String],
    metrics: &crate::device_metrics::DeviceMetricsSnapshot,
) -> (Vec<ZoneDelivery>, Vec<String>) {
    let mut unobserved = selected.iter().cloned().collect::<BTreeSet<_>>();
    let mut by_device = BTreeMap::<&str, Vec<&str>>::new();
    for member in &zone.members {
        if unobserved.contains(&member.id.0) {
            by_device
                .entry(&member.device_id)
                .or_default()
                .push(&member.id.0);
        }
    }
    let mut delivery = Vec::new();
    for item in &metrics.items {
        let outputs = item
            .mapped_layout_ids
            .iter()
            .filter_map(|id| by_device.get(id.as_str()))
            .flatten()
            .copied()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if outputs.is_empty() {
            continue;
        }
        for output in &outputs {
            unobserved.remove(output);
        }
        delivery.push(ZoneDelivery {
            device_id: item.id.to_string(),
            backend_id: item.backend_id.clone(),
            outputs,
            queue_generation: item.queue_generation,
            worker_finished: item.worker_finished,
            transport_completed: item.transport_completed,
            transport_failed: item.transport_failed,
            transport_declined: item.transport_declined,
            last_sent_ago_ms: item.last_sent_ago_ms,
            last_error: item.last_error.clone(),
        });
    }
    (delivery, unobserved.into_iter().collect())
}

pub(super) fn build_set_zone_control() -> ToolDefinition {
    ToolDefinition {
        name: "set_zone_control".into(),
        title: "Set Zone Control".into(),
        description: "Release whole network lighting controllers to vendor apps for this daemon run, or reclaim them. Shared or partially assigned controllers cannot be released. USB and disabled devices stay untouched. Reclaim by the original zone after a move. The response describes Hypercolor's control policy and cannot confirm vendor app state.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "zone": { "type": "string", "description": "Lighting zone ID or exact name" },
                "owner": { "type": "string", "enum": ["vendor", "hypercolor"] }
            },
            "required": ["zone", "owner"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<ZoneControlResult>(),
        read_only: false,
        destructive: false,
        idempotent: true,
    }
}

pub(super) async fn handle_set_zone_control_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let query = params["zone"]
        .as_str()
        .ok_or_else(|| ToolError::MissingParam("zone".into()))?;
    let owner = params["owner"]
        .as_str()
        .ok_or_else(|| ToolError::MissingParam("owner".into()))?;
    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    let zone = resolve_zone(query, &document, ZoneMatch::Exact)?;
    let (changed_devices, released_devices) = state
        .domains
        .layout
        .set_zone_control(
            state.domains.devices.discovery_runtime(),
            state.domains.output.clone(),
            document,
            zone.clone(),
            owner == "vendor",
        )
        .await?;
    serialize_result(ZoneControlResult {
        zone: ZoneRef {
            id: zone.id.to_string(),
            name: zone.name,
        },
        owner: owner.into(),
        changed_devices,
        released_devices,
        global_output: crate::domain::output::get_output(&state.domains.output),
    })
}
