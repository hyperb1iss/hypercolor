//! Zone addressing shared by every MCP tool that takes a `zone`.

use hypercolor_types::api::scene::{SceneDocument, ZoneResource};
use hypercolor_types::scene::ZoneRole;
use serde_json::Value;

use super::ToolError;
use crate::app_state::AppState;
use crate::mcp::results::ZoneRef;
use crate::mcp::selector::{SelectorCandidateDetail, SelectorError};

/// How a `zone` argument may name a zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ZoneMatch {
    /// An exact id, or an exact name in any case. A part of a name is
    /// refused with a suggestion, so a stored call never drifts to another
    /// zone when the one it named is renamed or deleted.
    Exact,
    /// The shared selector order, which also accepts a unique part of a
    /// name. Kept for the tools that accepted one before zones could be
    /// addressed by name: `add_layer`, `clear_zone`, and `adjust_controls`.
    Selector,
}

/// Resolve a `zone` argument against the live scene's lighting zones.
///
/// Both modes try an exact id, then an exact name compared case-insensitively
/// with both sides trimmed. [`ZoneMatch::Selector`] then accepts a unique
/// part of a name; [`ZoneMatch::Exact`] only names it as a suggestion.
/// Display zones are never picked, since every screen has one and several
/// share a name; one named exactly is refused with that reason. Failures
/// list the lighting zones in scene order.
pub(super) fn resolve_zone(
    query: &str,
    document: &SceneDocument,
    mode: ZoneMatch,
) -> Result<ZoneResource, ToolError> {
    let trimmed = query.trim();
    let key = name_key(trimmed);
    let (lighting, screens): (Vec<&ZoneResource>, Vec<&ZoneResource>) = document
        .zones
        .iter()
        .partition(|zone| zone.role != ZoneRole::Display);

    if let Some(zone) = lighting.iter().find(|zone| zone.id.to_string() == trimmed) {
        return Ok((*zone).clone());
    }
    let named = lighting
        .iter()
        .copied()
        .filter(|zone| name_key(&zone.name) == key)
        .collect::<Vec<_>>();
    if let Some(zone) = single(trimmed, &named)? {
        return Ok(zone.clone());
    }
    if let Some(screen) = screens
        .iter()
        .find(|zone| zone.id.to_string() == trimmed || name_key(&zone.name) == key)
    {
        return Err(ToolError::InvalidParam {
            param: "zone".into(),
            reason: format!(
                "'{}' is a screen's display zone, not a lighting zone; screens take their content through set_display_face",
                screen.name
            ),
        });
    }

    let partial = if key.is_empty() {
        Vec::new()
    } else {
        lighting
            .iter()
            .copied()
            .filter(|zone| name_key(&zone.name).contains(&key))
            .collect::<Vec<_>>()
    };
    let suggestion = match (mode, partial.as_slice()) {
        (ZoneMatch::Selector, _) => {
            if let Some(zone) = single(trimmed, &partial)? {
                return Ok(zone.clone());
            }
            None
        }
        (ZoneMatch::Exact, [zone]) => Some(zone.name.clone()),
        (ZoneMatch::Exact, _) => None,
    };
    Err(ToolError::zone(
        SelectorError::NoMatch {
            query: trimmed.to_owned(),
            candidates: details(&lighting),
        },
        suggestion,
    ))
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

/// The one zone in `matches`, `None` when there are none, or an ambiguity
/// naming them in scene order.
fn single<'a>(
    query: &str,
    matches: &[&'a ZoneResource],
) -> Result<Option<&'a ZoneResource>, ToolError> {
    match matches {
        [] => Ok(None),
        [zone] => Ok(Some(*zone)),
        many => Err(ToolError::zone(
            SelectorError::Ambiguous {
                query: query.to_owned(),
                candidates: details(many),
            },
            None,
        )),
    }
}

fn details(zones: &[&ZoneResource]) -> Vec<SelectorCandidateDetail> {
    zones
        .iter()
        .map(|zone| SelectorCandidateDetail {
            id: zone.id.to_string(),
            name: Some(zone.name.clone()),
        })
        .collect()
}

/// A zone name as uniqueness compares it: trimmed, in one case.
fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl ZoneRef {
    pub(super) fn of(zone: &hypercolor_types::scene::Zone) -> Self {
        Self {
            id: zone.id.to_string(),
            name: zone.name.clone(),
        }
    }
}
