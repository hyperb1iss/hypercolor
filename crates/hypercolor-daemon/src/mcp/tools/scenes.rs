//! Scene-related MCP tools and live-tree mutations.

use serde_json::{Value, json};

use super::zones::{
    ZoneMatch, edited_zone, requested_zones, resolve_zone, zone_include_schema, zones_schema,
};
use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::app_state::AppState;
use crate::domain::effect::guest::EffectAuthor;
use crate::domain::scene::{
    ActivateScene, CreateScene, DeactivateScene, SnapshotScene, activate_scene_fenced,
    create_scene, deactivate_scene, snapshot_scene,
};
use crate::domain::scene_tree::{ClearScene, PatchLayerControls};
use crate::domain::{DomainError, DomainErrorDetails, MutationContext};
use crate::mcp::results::{
    ActivateSceneResult, AdjustControlsResult, CreateSceneResult, SceneListItem, SceneListResult,
};
use crate::mcp::selector::SelectorCandidate;
use crate::resource_summary::{named_scenes, scene_summary};
use hypercolor_types::api::scene::{PatchControlsRequest, SceneDocument, SceneFence};
use hypercolor_types::api::scenes::{ActivatedSceneRef, SceneSummary};
use hypercolor_types::control::control_value_json_schema;
use hypercolor_types::scene::{SceneKind, SceneMutationMode};

// ── Tool Definitions ──────────────────────────────────────────────────────

pub(super) fn build_activate_scene() -> ToolDefinition {
    ToolDefinition {
        name: "activate_scene".into(),
        title: "Activate Scene".into(),
        description: "Activate a saved lighting scene. It changes the zones it covers, or the ones named in zones, and leaves every other zone as it is. Activate Default to take saved scenes off.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Scene ID, exact name, or unique name substring"
                },
                "transition_ms": {
                    "type": "integer",
                    "description": "Crossfade transition duration in milliseconds",
                    "default": 1000,
                    "minimum": 0,
                    "maximum": 10000
                },
                "zones": zones_schema("Activate the scene for these of the zones it covers, each a zone ID or exact name. Omit to change every zone it covers"),
                "revision": {"type":"integer", "minimum":0, "description":"Revision returned with run_epoch by compose_scene or inspect_zone"},
                "run_epoch": {"type":"string", "minLength":1, "description":"Daemon run paired with revision"}
            },
            "required": ["name"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<ActivateSceneResult>(),
        read_only: false,
        destructive: true,
        idempotent: true,
    }
}

pub(super) fn build_list_scenes() -> ToolDefinition {
    ToolDefinition {
        name: "list_scenes".into(),
        title: "List Scenes".into(),
        description: "List all available lighting scenes with their names, descriptions, and activation state.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "enabled_only": {
                    "type": "boolean",
                    "description": "Only show enabled scenes",
                    "default": false
                }
            },
            "additionalProperties": false
        }),
        output_schema: output_schema::<SceneListResult>(),
        read_only: true,
        destructive: false,
        idempotent: true,
    }
}

pub(super) fn build_create_scene() -> ToolDefinition {
    ToolDefinition {
        name: "create_scene".into(),
        title: "Create Scene".into(),
        description: "Create an empty scene with current zone brightness and power. Activating it blanks those zones. To keep the current look or stage a new effect before activation, use compose_scene with mutation_mode=live.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Human-readable scene name"
                },
                "description": {
                    "type": "string",
                    "description": "What this scene does"
                },
                "enabled": {
                    "type": "boolean",
                    "description": "Whether the scene may be activated",
                    "default": true
                },
                "mutation_mode": {
                    "type": "string",
                    "enum": ["live", "snapshot"],
                    "description": "live: edits made while the scene is active are saved into it. snapshot: the scene is locked, so layer and control edits are refused and a new effect or color takes the zone from it",
                    "default": "live"
                },
                "zones": zones_schema("The zones the scene covers, each a zone ID or exact name. Omit to cover every zone")
            },
            "required": ["name"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<CreateSceneResult>(),
        read_only: false,
        destructive: false,
        idempotent: false,
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct SnapshotResult {
    #[serde(flatten)]
    scene: SceneSummary,
    cleanup_token: String,
}

pub(super) fn build_snapshot_scene() -> ToolDefinition {
    ToolDefinition {
        name: "snapshot_scene".into(),
        title: "Snapshot Scene".into(),
        description: "Save the current look of the selected zones as a new locked scene without activating it. Omit zones to capture the whole rig. Keep the returned id to activate it later.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "pattern": "\\S", "description": "Name for the saved scene" },
                "description": { "type": "string", "description": "What this scene captures" },
                "zones": zones_schema("Capture only these zones by ID or exact name")
            },
            "required": ["name"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<SnapshotResult>(),
        read_only: false,
        destructive: false,
        idempotent: false,
    }
}

pub(super) fn build_deactivate_scene() -> ToolDefinition {
    ToolDefinition {
        name: "deactivate_scene".into(),
        title: "Deactivate Named Scene".into(),
        description: "Take only the named scene off, revealing the scenes beneath it. Keeps newer scenes in place. Omit zones to remove this scene everywhere. Returns the current live scene.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "pattern": "\\S", "description": "Saved scene ID or exact name" },
                "zones": zones_schema("Take this scene off only these zones by ID or exact name"),
                "revision": {"type":"integer", "minimum":0, "description":"Revision returned with run_epoch by inspect_zone"},
                "run_epoch": {"type":"string", "minLength":1, "description":"Daemon run paired with revision"}
            },
            "required": ["name"],
            "additionalProperties": false
        }),
        output_schema: output_schema::<SceneDocument>(),
        read_only: false,
        destructive: false,
        idempotent: true,
    }
}

pub(super) fn build_clear_zone() -> ToolDefinition {
    ToolDefinition {
        name: "clear_zone".into(),
        title: "Clear Scene Zone".into(),
        description: "Clear one non-display zone's layer stack by ID, exact name, or unique name substring. Omit zone to clear every non-display zone and quiesce output.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "zone": {
                    "type": "string",
                    "description": "Optional zone ID, exact name, or unique name substring"
                }
            },
            "additionalProperties": false
        }),
        output_schema: output_schema::<SceneDocument>(),
        read_only: false,
        destructive: true,
        idempotent: true,
    }
}

pub(super) fn build_adjust_controls() -> ToolDefinition {
    let control_value_schema = control_value_json_schema();
    ToolDefinition {
        name: "adjust_controls".into(),
        title: "Adjust Layer Controls".into(),
        description: "Atomically patch typed control values and clear bindings on one live scene layer. Zones and named layers accept IDs, exact names, or unique name substrings; unnamed layers require their ID.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "zone": {
                    "type": "string",
                    "description": "Zone ID, exact name, or unique name substring"
                },
                "layer": {
                    "type": "string",
                    "description": "Layer ID, exact name, or unique name substring"
                },
                "include": zone_include_schema(),
                "values": {
                    "type": "object",
                    "description": "Canonical typed ControlValue entries keyed by control ID",
                    "default": {},
                    "additionalProperties": { "$ref": "#/$defs/controlValue" }
                },
                "clear_bindings": {
                    "type": "array",
                    "description": "Control bindings to remove in the same atomic commit",
                    "default": [],
                    "items": { "type": "string" }
                }
            },
            "required": ["zone", "layer"],
            "additionalProperties": false,
            "$defs": {
                "controlValue": control_value_schema
            }
        }),
        output_schema: output_schema::<AdjustControlsResult>(),
        read_only: false,
        destructive: false,
        idempotent: true,
    }
}

// ── Handlers ──────────────────────────────────────────────────────────────

fn requested_fence(params: &Value) -> Result<Option<SceneFence>, ToolError> {
    match (params.get("run_epoch"), params.get("revision")) {
        (None, None) => Ok(None),
        (Some(epoch), Some(revision))
            if let (Some(epoch), Some(revision)) = (epoch.as_str(), revision.as_u64()) =>
        {
            Ok(Some(SceneFence::new(epoch, revision)))
        }
        _ => Err(ToolError::InvalidParam {
            param: "revision".into(),
            reason: "supply run_epoch and revision together".into(),
        }),
    }
}

pub(super) async fn handle_activate_scene_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::MissingParam("name".into()))?;

    let transition_ms = params
        .get("transition_ms")
        .and_then(Value::as_u64)
        .unwrap_or(1000);
    let scene = {
        let scene_manager = state.scene_manager.snapshot().await;
        let candidates = scene_manager
            .list()
            .into_iter()
            .map(|scene| {
                SelectorCandidate::named(scene.id.to_string(), scene.name.clone(), scene.clone())
            })
            .collect();
        crate::mcp::selector::resolve(name, candidates)
            .map_err(|error| ToolError::selector("name", error))?
    };

    let activated = activate_scene_fenced(
        &state.domains.scene_library,
        ActivateScene {
            scene_id: scene.id,
            zones: requested_zones(params, state).await?,
            transition_ms: Some(transition_ms),
        },
        requested_fence(params)?,
    )
    .await
    .map_err(|error| match error {
        // Every argument is fine; the rig cannot show this much media.
        DomainError::Validation {
            message,
            details: Some(DomainErrorDetails::MediaAdmission(_)),
            ..
        } => ToolError::Conflict(message),
        error => error.into(),
    })?;

    serialize_result(ActivateSceneResult {
        activated: true,
        scene: ActivatedSceneRef {
            id: activated.scene_id.to_string(),
            name: activated.scene_name,
        },
        transition_ms,
    })
}

pub(super) async fn handle_snapshot_scene_with_state(
    author: EffectAuthor,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let created = snapshot_scene(
        &state.domains.scene_library,
        SnapshotScene {
            name: params["name"]
                .as_str()
                .ok_or_else(|| ToolError::MissingParam("name".into()))?
                .to_owned(),
            description: params
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned),
            zones: requested_zones(params, state).await?,
        },
    )
    .await?;
    serialize_result(SnapshotResult {
        scene: scene_summary(&created.scene, &state.scene_manager.snapshot().await),
        cleanup_token: super::experiments::scene_token(author, created.scene.id, state)?,
    })
}

pub(super) async fn handle_deactivate_scene_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let name = params["name"]
        .as_str()
        .ok_or_else(|| ToolError::MissingParam("name".into()))?;
    let candidates = state
        .scene_manager
        .snapshot()
        .await
        .list()
        .into_iter()
        .filter(|scene| scene.kind == SceneKind::Named)
        .map(|scene| SelectorCandidate::named(scene.id.to_string(), scene.name.clone(), scene.id))
        .collect();
    let scene_id = crate::mcp::selector::resolve_exact(name, candidates)
        .map_err(|error| ToolError::selector("name", error))?;
    deactivate_scene(
        &state.domains.scene_library,
        DeactivateScene {
            fence: requested_fence(params)?,
            scene_id: Some(scene_id),
            zones: requested_zones(params, state).await?,
        },
    )
    .await?;
    serialize_result(crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?)
}

pub(super) async fn handle_clear_zone_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let Some(zone) = params.get("zone") else {
        let written = crate::domain::scene_tree::clear_scene(
            &state.domains.scene_tree,
            ClearScene {
                zone: None,
                fence: None,
            },
        )
        .await?;
        return serialize_result(written.document);
    };
    let Value::String(query) = zone else {
        return Err(ToolError::InvalidParam {
            param: "zone".into(),
            reason: "must be a string".into(),
        });
    };

    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    let revision = document.revision;
    let zone = resolve_zone(query, &document, ZoneMatch::Partial)?;
    let zone_id = zone.id;

    let written = retry_resolved_scene_target(
        revision,
        || refresh_zone_revision(state, &zone),
        |expected_revision| async move {
            crate::domain::scene_tree::clear_scene(
                &state.domains.scene_tree,
                ClearScene {
                    zone: Some(zone_id),
                    fence: Some(SceneFence::revision_only(expected_revision)),
                },
            )
            .await
        },
    )
    .await?;
    serialize_result(written.document)
}

pub(super) async fn handle_adjust_controls_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let zone_query = params
        .get("zone")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::MissingParam("zone".into()))?;
    let layer_query = params
        .get("layer")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::MissingParam("layer".into()))?;

    let patch: PatchControlsRequest = serde_json::from_value(json!({
        "values": params.get("values").cloned().unwrap_or_else(|| json!({})),
        "clear_bindings": params
            .get("clear_bindings")
            .cloned()
            .unwrap_or_else(|| json!([])),
    }))
    .map_err(|error| ToolError::InvalidParam {
        param: "values".into(),
        reason: error.to_string(),
    })?;

    let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree).await?;
    let revision = document.revision;
    let zone = resolve_zone(zone_query, &document, ZoneMatch::Partial)?;
    let layer = resolve_layer(layer_query, &zone)?;
    let zone_id = zone.id;
    let layer_id = layer.id;

    let written = retry_resolved_scene_target(
        revision,
        || refresh_zone_revision(state, &zone),
        |expected_revision| {
            let values = patch.values.clone().into_iter().collect();
            let clear_bindings = patch.clear_bindings.clone();
            async move {
                crate::domain::scene_tree::patch_layer_controls(
                    &state.domains.scene_tree,
                    PatchLayerControls {
                        zone_id,
                        layer_id,
                        values,
                        clear_bindings,
                        fence: Some(SceneFence::revision_only(expected_revision)),
                    },
                    MutationContext::mcp(),
                )
                .await
            }
        },
    )
    .await?;
    serialize_result(AdjustControlsResult {
        zone: edited_zone(written.zone, params),
        run_epoch: document.run_epoch,
        revision: written.revision,
    })
}

fn resolve_layer(
    query: &str,
    zone: &hypercolor_types::api::scene::ZoneResource,
) -> Result<hypercolor_types::layer::SceneLayer, ToolError> {
    let candidates = zone
        .layers
        .iter()
        .cloned()
        .map(|layer| match layer.name.clone() {
            Some(name) => SelectorCandidate::named(layer.id.to_string(), name, layer),
            None => SelectorCandidate::unnamed(layer.id.to_string(), layer),
        })
        .collect();
    crate::mcp::selector::resolve(query, candidates)
        .map_err(|error| ToolError::selector("layer", error))
}

// A live copy preserves layer IDs, so a change of owner can redirect an
// otherwise valid retry into the original scene.
pub(super) async fn refresh_zone_revision(
    state: &AppState,
    zone: &hypercolor_types::api::scene::ZoneResource,
) -> Result<u64, DomainError> {
    state
        .scene_manager
        .read_with_revision(|manager, revision| {
            if manager.zone_owner(zone.id) != zone.scene.as_ref().map(|scene| scene.id) {
                return Err(DomainError::conflict(
                    "The zone now shows a different scene",
                ));
            }
            Ok(revision)
        })
        .await
}

/// Run a fenced mutation against ids resolved from one read of the scene,
/// refreshing the fence and trying again whenever another writer lands
/// first. The ids are never re-resolved, so a target that was replaced
/// under the same name fails instead of being mistaken for the old one.
pub(super) async fn retry_resolved_scene_target<T, ReadRevision, ReadFuture, Mutate, MutateFuture>(
    mut revision: u64,
    mut read_revision: ReadRevision,
    mut mutate: Mutate,
) -> Result<T, DomainError>
where
    ReadRevision: FnMut() -> ReadFuture,
    ReadFuture: std::future::Future<Output = Result<u64, DomainError>>,
    Mutate: FnMut(u64) -> MutateFuture,
    MutateFuture: std::future::Future<Output = Result<T, DomainError>>,
{
    loop {
        match mutate(revision).await {
            Err(error) if scene_snapshot_was_superseded(&error) => {
                revision = read_revision().await?;
            }
            outcome => return outcome,
        }
    }
}

fn scene_snapshot_was_superseded(error: &DomainError) -> bool {
    matches!(error, DomainError::PreconditionFailed { .. })
}

pub(super) async fn handle_list_scenes_with_state(
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let enabled_only = params
        .get("enabled_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let scene_manager = state.scene_manager.snapshot().await;
    let active_scene_id = scene_manager.active_scene_id().copied();
    let scenes = named_scenes(&scene_manager)
        .filter(|scene| !enabled_only || scene.enabled)
        .map(|scene| SceneListItem {
            summary: scene_summary(scene, &scene_manager),
            active: Some(scene.id) == active_scene_id,
        })
        .collect::<Vec<_>>();

    let total = scenes.len();
    serialize_result(SceneListResult { scenes, total })
}

pub(super) async fn handle_create_scene_with_state(
    author: EffectAuthor,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::MissingParam("name".into()))?;
    let enabled = params
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mutation_mode = match params.get("mutation_mode").and_then(Value::as_str) {
        Some("snapshot") => SceneMutationMode::Snapshot,
        Some("live") | None => SceneMutationMode::Live,
        Some(other) => {
            return Err(ToolError::InvalidParam {
                param: "mutation_mode".into(),
                reason: format!("unsupported mutation mode: {other}"),
            });
        }
    };

    let created = create_scene(
        &state.domains.scene_library,
        CreateScene {
            name: name.to_owned(),
            description: params
                .get("description")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            enabled: Some(enabled),
            mutation_mode: Some(mutation_mode),
            zones: requested_zones(params, state).await?,
            metadata: std::collections::HashMap::default(),
        },
    )
    .await?;

    serialize_result(CreateSceneResult {
        cleanup_token: super::experiments::scene_token(author, created.scene.id, state)?,
        scene_id: created.scene.id.to_string(),
        name: created.scene.name,
        enabled: created.scene.enabled,
        mutation_mode: created.scene.mutation_mode,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::future::ready;
    use std::rc::Rc;

    use hypercolor_types::api::scene::SceneDocument;
    use serde_json::json;

    use super::{ZoneMatch, resolve_layer, resolve_zone, retry_resolved_scene_target};
    use crate::domain::{DomainError, ResourceKind};

    #[tokio::test]
    async fn a_retry_cannot_follow_an_overlay_into_another_scene() {
        let state = crate::app_state::AppState::new();
        let document = crate::domain::scene_tree::read_document(&state.domains.scene_tree)
            .await
            .expect("live scene");
        let mut zone = document.zones.into_iter().next().expect("default zone");
        super::refresh_zone_revision(&state, &zone)
            .await
            .expect("same owner");
        zone.scene.as_mut().expect("owner").id = hypercolor_types::scene::SceneId::new();
        assert!(super::refresh_zone_revision(&state, &zone).await.is_err());
    }

    fn scene_document(
        revision: u64,
        zone_id: &str,
        zone_name: &str,
        layer_id: &str,
        layer_name: &str,
    ) -> SceneDocument {
        serde_json::from_value(json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "name": "live",
            "kind": "ephemeral",
            "is_default": true,
            "revision": revision,
            "zones": [{
                "id": zone_id,
                "name": zone_name,
                "role": "primary",
                "enabled": true,
                "brightness": 1.0,
                "members": [],
                "layers": [{
                    "id": layer_id,
                    "name": layer_name,
                    "source": {
                        "type": "effect",
                        "effect_id": "00000000-0000-0000-0000-00000000000a",
                        "controls": {}
                    }
                }]
            }]
        }))
        .expect("scene fixture should deserialize")
    }

    #[tokio::test]
    async fn clear_retry_keeps_the_zone_id_resolved_before_same_name_replacement() {
        let old_zone = "00000000-0000-0000-0000-000000000010";
        let new_zone = "00000000-0000-0000-0000-000000000020";
        let initial = scene_document(
            1,
            old_zone,
            "Desk",
            "00000000-0000-0000-0000-000000000011",
            "Glow",
        );
        let replacement = Rc::new(scene_document(
            2,
            new_zone,
            "Desk",
            "00000000-0000-0000-0000-000000000021",
            "Glow",
        ));
        let target = resolve_zone("desk", &initial, ZoneMatch::Partial)
            .expect("initial zone selector should resolve")
            .id;
        let attempts = Rc::new(RefCell::new(Vec::new()));
        let mutation_count = Rc::new(Cell::new(0_u8));

        let error = retry_resolved_scene_target(
            initial.revision,
            {
                let replacement = Rc::clone(&replacement);
                move || {
                    assert_eq!(
                        resolve_zone("desk", &replacement, ZoneMatch::Partial)
                            .expect("replacement selector should resolve")
                            .id
                            .to_string(),
                        new_zone
                    );
                    ready(Ok(replacement.revision))
                }
            },
            {
                let attempts = Rc::clone(&attempts);
                let mutation_count = Rc::clone(&mutation_count);
                move |revision| {
                    attempts.borrow_mut().push((target, revision));
                    let result: Result<(), DomainError> =
                        if mutation_count.replace(mutation_count.get() + 1) == 0 {
                            Err(DomainError::PreconditionFailed {
                                resource: ResourceKind::Scene,
                                expected: 1,
                                current: 2,
                                expected_epoch: None,
                                current_epoch: None,
                            })
                        } else {
                            Err(DomainError::not_found(ResourceKind::Zone, target))
                        };
                    ready(result)
                }
            },
        )
        .await
        .expect_err("the retired zone ID must fail instead of clearing its replacement");

        assert!(matches!(error, DomainError::NotFound { .. }));
        assert_eq!(
            attempts
                .borrow()
                .iter()
                .map(|(zone, revision)| (zone.to_string(), *revision))
                .collect::<Vec<_>>(),
            [(old_zone.to_owned(), 1), (old_zone.to_owned(), 2)]
        );
    }

    #[tokio::test]
    async fn control_retry_keeps_the_layer_id_resolved_before_same_name_replacement() {
        let zone_id = "00000000-0000-0000-0000-000000000010";
        let old_layer = "00000000-0000-0000-0000-000000000011";
        let new_layer = "00000000-0000-0000-0000-000000000012";
        let initial = scene_document(1, zone_id, "Desk", old_layer, "Glow");
        let replacement = Rc::new(scene_document(2, zone_id, "Desk", new_layer, "Glow"));
        let zone = resolve_zone("desk", &initial, ZoneMatch::Partial)
            .expect("zone selector should resolve");
        let target = resolve_layer("glow", &zone)
            .expect("initial layer selector should resolve")
            .id;
        let attempts = Rc::new(RefCell::new(Vec::new()));
        let mutation_count = Rc::new(Cell::new(0_u8));

        let error = retry_resolved_scene_target(
            initial.revision,
            {
                let replacement = Rc::clone(&replacement);
                move || {
                    let zone = resolve_zone("desk", &replacement, ZoneMatch::Partial)
                        .expect("replacement zone selector should resolve");
                    assert_eq!(
                        resolve_layer("glow", &zone)
                            .expect("replacement layer selector should resolve")
                            .id
                            .to_string(),
                        new_layer
                    );
                    ready(Ok(replacement.revision))
                }
            },
            {
                let attempts = Rc::clone(&attempts);
                let mutation_count = Rc::clone(&mutation_count);
                move |revision| {
                    attempts.borrow_mut().push((target, revision));
                    let result: Result<(), DomainError> =
                        if mutation_count.replace(mutation_count.get() + 1) == 0 {
                            Err(DomainError::PreconditionFailed {
                                resource: ResourceKind::Scene,
                                expected: 1,
                                current: 2,
                                expected_epoch: None,
                                current_epoch: None,
                            })
                        } else {
                            Err(DomainError::not_found(ResourceKind::Layer, target))
                        };
                    ready(result)
                }
            },
        )
        .await
        .expect_err("the retired layer ID must fail instead of patching its replacement");

        assert!(matches!(error, DomainError::NotFound { .. }));
        assert_eq!(
            attempts
                .borrow()
                .iter()
                .map(|(layer, revision)| (layer.to_string(), *revision))
                .collect::<Vec<_>>(),
            [(old_layer.to_owned(), 1), (old_layer.to_owned(), 2)]
        );
    }
}
