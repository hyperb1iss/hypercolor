//! Zone addressing shared by every MCP tool that takes a `zone` or `zones`.

use hypercolor_types::api::scene::{SceneDocument, ZoneResource};
use hypercolor_types::scene::ZoneId;
use serde_json::Value;

use super::ToolError;
use crate::app_state::AppState;
use crate::domain::zone_selector::{ZoneCandidate, ZoneSelectorError, select_zone};
use crate::mcp::results::ZoneRef;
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
    queries
        .iter()
        .filter_map(Value::as_str)
        .map(|query| {
            select_zone(query, &document.zones, ZoneMatch::Exact)
                .map(|zone| zone.id)
                .map_err(|error| zone_error("zones", error))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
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
