//! Prepare a multi-zone scene without interrupting live output.
use hypercolor_types::api::scenes::{ComposeSceneRequest, ComposedScene};
use serde_json::Value;

use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::app_state::AppState;

pub(super) fn build_compose_scene() -> ToolDefinition {
    ToolDefinition {
        name: "compose_scene".into(),
        title: "Compose Scene".into(),
        description: "Design a look for named lighting zones. Preview by default. Each zone takes one palette role, RGB hex color or exact effect name/id, or keeps its layers. Brightness is 0 to 100. Omitted power and brightness stay as they are. Save with preview=false and the preview's revision and run_epoch. Activate the returned scene_id separately when ready.".into(),
        input_schema: output_schema::<ComposeSceneRequest>(),
        output_schema: output_schema::<ComposedScene>(),
        read_only: false,
        destructive: false,
        idempotent: false,
    }
}

pub(super) async fn handle_compose_scene(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let request =
        serde_json::from_value(params.clone()).map_err(|error| ToolError::InvalidParam {
            param: "composition".into(),
            reason: error.to_string(),
        })?;
    serialize_result(
        crate::domain::scene::compose_scene(&state.domains.scene_library, request).await?,
    )
}
