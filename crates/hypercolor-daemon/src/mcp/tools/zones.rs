//! Zone addressing shared by every MCP tool that takes a `zone`.

use hypercolor_types::api::scene::{SceneDocument, ZoneResource};
use hypercolor_types::scene::ZoneRole;
use serde_json::Value;

use super::ToolError;
use crate::app_state::AppState;
use crate::mcp::results::ZoneRef;
use crate::mcp::selector::SelectorCandidate;

/// Resolve a `zone` argument against the live scene's lighting zones.
///
/// Every tool resolves zones here, with the shared selector policy: an
/// exact id, then an exact name in any case, then a unique name
/// substring, after trimming. A miss lists the lighting zones as the
/// candidates. Display zones are never candidates, since every screen has
/// one and several screens share a name; a query that names one exactly is
/// refused with that reason instead of reported as unknown.
pub(super) fn resolve_zone(
    query: &str,
    document: &SceneDocument,
) -> Result<ZoneResource, ToolError> {
    let trimmed = query.trim();
    let lowercase = trimmed.to_lowercase();
    let names_exactly = |zone: &ZoneResource| {
        zone.id.to_string() == trimmed || zone.name.to_lowercase() == lowercase
    };
    let (lighting, screens): (Vec<&ZoneResource>, Vec<&ZoneResource>) = document
        .zones
        .iter()
        .partition(|zone| zone.role != ZoneRole::Display);

    if !lighting.iter().any(|zone| names_exactly(zone))
        && let Some(screen) = screens.iter().find(|zone| names_exactly(zone))
    {
        return Err(ToolError::InvalidParam {
            param: "zone".into(),
            reason: format!(
                "'{}' is a screen's display zone; screens take their content through set_display_face",
                screen.name
            ),
        });
    }

    let candidates = lighting
        .into_iter()
        .map(|zone| SelectorCandidate::named(zone.id.to_string(), zone.name.clone(), zone.clone()))
        .collect();
    crate::mcp::selector::resolve(query, candidates)
        .map_err(|error| ToolError::selector("zone", error))
}

/// The zone a call's optional `zone` argument names, resolved against the
/// live scene, or `None` when the call names none.
pub(super) async fn requested_zone(
    params: &Value,
    state: &AppState,
) -> Result<Option<ZoneResource>, ToolError> {
    let Some(query) = params.get("zone").and_then(Value::as_str) else {
        return Ok(None);
    };
    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    resolve_zone(query, &document).map(Some)
}

impl ZoneRef {
    pub(super) fn of(zone: &hypercolor_types::scene::Zone) -> Self {
        Self {
            id: zone.id.to_string(),
            name: zone.name.clone(),
        }
    }
}
