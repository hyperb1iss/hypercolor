//! A stateless MCP client proves creation by returning a private receipt.
//! Receipts stay out of scene metadata, catalog reads and backups.

use std::collections::HashMap;
use std::sync::Mutex;

use hypercolor_types::api::scene::SceneFence;
use hypercolor_types::scene::SceneId;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::domain::effect::guest::EffectAuthor;
use crate::domain::scene::delete_scene;

#[derive(Default)]
pub(crate) struct Experiments(Mutex<HashMap<Uuid, (EffectAuthor, SceneId)>>);

impl Experiments {
    pub(super) fn scene(&self, author: EffectAuthor, id: SceneId) -> String {
        let token = Uuid::new_v4();
        self.0
            .lock()
            .expect("experiment receipts")
            .insert(token, (author, id));
        token.to_string()
    }

    fn resolve(&self, author: EffectAuthor, key: Uuid) -> Option<SceneId> {
        let receipts = self.0.lock().expect("experiment receipts");
        let (creator, id) = receipts.get(&key)?;
        (*creator == author).then_some(*id)
    }
}

pub(super) fn parse_token(token: &str) -> Result<Uuid, ToolError> {
    Uuid::parse_str(token).map_err(|_| ToolError::Conflict("Invalid cleanup token".into()))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Removed {
    removed_id: String,
}

pub(super) fn build_cleanup() -> ToolDefinition {
    ToolDefinition {
        name: "cleanup".into(),
        title: "Remove an Experiment".into(),
        description: "Delete one scene or HTML effect using its private cleanup_token from this daemon run. Deactivate the scene first, remove it, then remove the unused effect. An ID or name cannot authorize deletion.".into(),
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
    let removed_id = if let Some(id) = state.experiments.resolve(author, key) {
        let (active, revision) = state
            .scene_manager
            .read_with_revision(|manager, revision| {
                (manager.priority_stack().contains(&id), revision)
            })
            .await;
        if active {
            return Err(ToolError::Conflict(
                "Deactivate this scene before removing it".into(),
            ));
        }
        delete_scene(
            &state.domains.scene_library,
            id,
            Some(SceneFence::revision_only(revision)),
        )
        .await?;
        state
            .experiments
            .0
            .lock()
            .expect("experiment receipts")
            .remove(&key);
        id.to_string()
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
