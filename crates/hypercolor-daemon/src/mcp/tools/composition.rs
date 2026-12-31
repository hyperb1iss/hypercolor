//! Prepare a multi-zone scene without interrupting live output.
use hypercolor_types::api::scenes::{ComposeSceneRequest, ComposedScene};
use hypercolor_types::scene::SceneId;
use serde_json::Value;

use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::domain::effect::guest::EffectAuthor;

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Composition {
    #[serde(flatten)]
    scene: ComposedScene,
    #[serde(skip_serializing_if = "Option::is_none")]
    cleanup_token: Option<String>,
}

pub(super) fn build_compose_scene() -> ToolDefinition {
    ToolDefinition {
        name: "compose_scene".into(),
        title: "Compose Scene".into(),
        description: "Branch the current look without interrupting playback. Name the zones to copy. Optionally replace their whole-zone layers with an exact effect name/id, palette role or hex color, keeping scoped overlays. Power and brightness (0 to 100) carry over unless specified. Use mutation_mode=live for livecoding, snapshot (default) to lock the look. Preview first, then save with preview=false and the preview's revision and run_epoch. Keep cleanup_token and activate the returned scene_id when ready.".into(),
        input_schema: output_schema::<ComposeSceneRequest>(),
        output_schema: output_schema::<Composition>(),
        read_only: false,
        destructive: false,
        idempotent: false,
    }
}

pub(super) async fn handle_compose_scene(
    author: EffectAuthor,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let request =
        serde_json::from_value(params.clone()).map_err(|error| ToolError::InvalidParam {
            param: "composition".into(),
            reason: error.to_string(),
        })?;
    let scene = crate::domain::scene::compose_scene(&state.domains.scene_library, request).await?;
    let cleanup_token = scene
        .scene_id
        .as_deref()
        .map(|id| {
            let id = SceneId(id.parse().expect("composition returns a scene UUID"));
            super::experiments::scene_token(author, id, state)
        })
        .transpose()?;
    serialize_result(Composition {
        scene,
        cleanup_token,
    })
}
