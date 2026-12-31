//! A stateless MCP client proves creation by returning a private receipt.

use hypercolor_types::api::scene::SceneFence;
use hypercolor_types::scene::SceneId;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::domain::effect::guest::EffectAuthor;
use crate::domain::scene::delete_scene;

pub(super) fn parse_token(token: &str) -> Result<Uuid, ToolError> {
    Uuid::parse_str(token).map_err(|_| ToolError::Conflict("Invalid cleanup token".into()))
}

/// The token for a scene this tool call just made.
pub(super) fn scene_token(
    author: EffectAuthor,
    id: SceneId,
    state: &AppState,
) -> Result<String, ToolError> {
    state
        .scene_manager
        .creation_token(author, id)
        .map(|token| token.to_string())
        .ok_or_else(|| ToolError::Conflict("The new scene was already deleted".into()))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Removed {
    removed_id: String,
}

pub(super) fn build_cleanup() -> ToolDefinition {
    ToolDefinition {
        name: "cleanup".into(),
        title: "Remove an Experiment".into(),
        description: "Delete one scene or HTML effect using its private cleanup_token from this daemon run. Deactivate the scene first, remove it, then remove the unused effect. A scene or page someone else has changed since is theirs to delete. An ID or name cannot authorize deletion.".into(),
        input_schema: json!({
            "type":"object", "additionalProperties":false,
            "properties":{"cleanup_token":{"type":"string","format":"uuid"}},
            "required":["cleanup_token"]
        }),
        output_schema: output_schema::<Removed>(),
        read_only: false,
        destructive: true,
        idempotent: false,
    }
}

pub(super) async fn cleanup(
    author: EffectAuthor,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let token = params["cleanup_token"]
        .as_str()
        .ok_or_else(|| ToolError::MissingParam("cleanup_token".into()))?;
    let key = parse_token(token)?;
    let removed_id = if let Some(scene) = state.scene_manager.made_scene(author, key).await {
        if !scene.untouched {
            return Err(ToolError::Conflict(
                "Someone else has changed this scene since you last did, so it is theirs to delete"
                    .into(),
            ));
        }
        if scene.active {
            return Err(ToolError::Conflict(
                "Deactivate this scene before removing it".into(),
            ));
        }
        delete_scene(
            &state.domains.scene_library,
            scene.id,
            Some(SceneFence::revision_only(scene.revision)),
        )
        .await?;
        scene.id.to_string()
    } else {
        let effects = &state.domains.effects;
        let page = effects.page_receipt(author, key).await?;
        effects
            .uninstall_page(&page, state.library_store().as_ref())
            .await?;
        page.id.to_string()
    };
    serialize_result(Removed { removed_id })
}
