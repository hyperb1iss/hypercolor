//! Scene endpoints — `/api/v1/scenes/*`.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};

use hypercolor_core::scene::SceneManager;
use hypercolor_types::scene::{SceneId, SceneKind};

use crate::api::envelope;
use crate::api::extract::{ApiJson, ApiPath};
use crate::app_state::AppState;
use crate::domain::zone_selector::requested_zones;
use crate::domain::{DomainError, ResourceKind};
use crate::resource_summary::scene_summary;

// ── Request / Response Types ─────────────────────────────────────────────

// Wire contracts live in hypercolor-types::api::scenes — shared with the
// web UI and the TUI.
pub use hypercolor_types::api::scenes::{
    ActivateSceneRequest, ActivateSceneResponse, ActivatedSceneRef, CreateSceneRequest,
    DeleteSceneResponse, ReplaceSceneRequest, SceneListResponse, SceneSummary,
    SnapshotSceneRequest,
};

// ── Handlers ─────────────────────────────────────────────────────────────

/// `GET /api/v1/scenes` — List all scenes.
pub async fn list_scenes(State(state): State<Arc<AppState>>) -> Response {
    let manager = state.scene_manager.snapshot().await;
    let scenes = manager.list();

    let items: Vec<SceneSummary> = scenes
        .iter()
        .filter(|scene| scene.kind != SceneKind::Ephemeral)
        .map(|scene| scene_summary(scene, &manager))
        .collect();

    let total = items.len();
    envelope::ok(SceneListResponse {
        items,
        total: u64::try_from(total).expect("scene count fits in u64"),
        page: None,
    })
}

/// `GET /api/v1/scenes/{id}` — Get a single scene.
pub async fn get_scene(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> Response {
    // One read lock for both, so the document never pairs one commit's
    // contents with a later commit's revision.
    let (manager, revision) = state.scene_manager.snapshot_with_revision().await;
    let Some(scene_id) = resolve_stored_scene_id(&manager, &id) else {
        return DomainError::not_found(ResourceKind::Scene, &id).into_response();
    };

    let Some(scene) = manager.get(&scene_id) else {
        return DomainError::not_found(ResourceKind::Scene, &id).into_response();
    };

    crate::api::scene::with_revision(
        state.scene_manager.run_epoch(),
        envelope::ok(crate::domain::scene_tree::scene_document(
            scene,
            revision,
            state.scene_manager.run_epoch(),
        )),
        revision,
    )
}

/// `POST /api/v1/scenes` — Create a new scene.
pub async fn create_scene(
    State(state): State<Arc<AppState>>,
    ApiJson(body): ApiJson<CreateSceneRequest>,
) -> Response {
    let zones = match requested_zones(&state.domains.scene_tree, body.zones.as_deref()).await {
        Ok(zones) => zones,
        Err(error) => return error.into_response(),
    };
    let created = match crate::domain::scene::create_scene(
        &state.domains.scene_library,
        crate::domain::scene::CreateScene {
            name: body.name,
            description: body.description,
            enabled: body.enabled,
            mutation_mode: body.mutation_mode,
            zones,
            metadata: HashMap::new(),
        },
    )
    .await
    {
        Ok(created) => created,
        Err(error) => return error.into_response(),
    };

    envelope::created(scene_summary(
        &created.scene,
        &state.scene_manager.snapshot().await,
    ))
}

/// `POST /api/v1/scenes/snapshot` — Save the current runtime scene.
pub async fn snapshot_scene(
    State(state): State<Arc<AppState>>,
    ApiJson(body): ApiJson<SnapshotSceneRequest>,
) -> Response {
    let zones = match requested_zones(&state.domains.scene_tree, body.zones.as_deref()).await {
        Ok(zones) => zones,
        Err(error) => return error.into_response(),
    };
    let created = match crate::domain::scene::snapshot_scene(
        &state.domains.scene_library,
        crate::domain::scene::SnapshotScene {
            name: body.name,
            description: body.description,
            zones,
        },
    )
    .await
    {
        Ok(created) => created,
        Err(error) => return error.into_response(),
    };

    envelope::created(scene_summary(
        &created.scene,
        &state.scene_manager.snapshot().await,
    ))
}

/// `PUT /api/v1/scenes/{id}` — Replace a complete stored scene document.
pub async fn update_scene(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ReplaceSceneRequest>,
) -> Response {
    let fence = match crate::api::scene::parse_if_match(&headers) {
        Ok(fence) => fence,
        Err(error) => return error.into_response(),
    };
    let manager = state.scene_manager.snapshot().await;
    let Some(scene_id) = resolve_stored_scene_id(&manager, &id) else {
        return DomainError::not_found(ResourceKind::Scene, &id).into_response();
    };

    let updated = match crate::domain::scene::replace_scene(
        &state.domains.scene_library,
        crate::domain::scene::ReplaceScene {
            scene_id,
            document: body,
            fence,
        },
    )
    .await
    {
        Ok(updated) => updated,
        // The service reports the resolved id; the caller gets back the
        // id it actually sent.
        Err(DomainError::NotFound {
            kind: ResourceKind::Scene,
            ..
        }) => {
            return DomainError::not_found(ResourceKind::Scene, &id).into_response();
        }
        Err(error) => return error.into_response(),
    };

    let revision = updated.commit.revision();
    crate::api::scene::with_revision(
        state.scene_manager.run_epoch(),
        envelope::ok(crate::domain::scene_tree::scene_document(
            &updated.scene,
            revision,
            state.scene_manager.run_epoch(),
        )),
        revision,
    )
}

/// `DELETE /api/v1/scenes/{id}` — Delete a scene.
pub async fn delete_scene(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
) -> Response {
    let fence = match crate::api::scene::parse_if_match(&headers) {
        Ok(fence) => fence,
        Err(error) => return error.into_response(),
    };
    let manager = state.scene_manager.snapshot().await;
    let Some(scene_id) = resolve_scene_id(&manager, &id) else {
        return DomainError::not_found(ResourceKind::Scene, &id).into_response();
    };

    if let Err(error) =
        crate::domain::scene::delete_scene(&state.domains.scene_library, scene_id, fence).await
    {
        return match error {
            // The service reports the resolved id; the caller gets back
            // the id it actually sent.
            DomainError::NotFound { .. } => {
                DomainError::not_found(ResourceKind::Scene, &id).into_response()
            }
            other => other.into_response(),
        };
    }

    envelope::ok(DeleteSceneResponse { id, deleted: true })
}

/// `POST /api/v1/scenes/{id}/activate` — Manually activate a scene.
pub async fn activate_scene(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
    body: Option<ApiJson<ActivateSceneRequest>>,
) -> Response {
    let fence = match crate::api::scene::parse_if_match(&headers) {
        Ok(fence) => fence,
        Err(error) => return error.into_response(),
    };
    let request = body.map(|ApiJson(body)| body).unwrap_or_default();
    let Some(scene_id) = resolve_scene_id(&state.scene_manager.snapshot().await, &id) else {
        return DomainError::not_found(ResourceKind::Scene, &id).into_response();
    };
    let zones = match requested_zones(&state.domains.scene_tree, request.zones.as_deref()).await {
        Ok(zones) => zones,
        Err(error) => return error.into_response(),
    };

    let activated = match crate::domain::scene::activate_scene_fenced(
        &state.domains.scene_library,
        crate::domain::scene::ActivateScene {
            scene_id,
            zones,
            transition_ms: request.transition_ms,
        },
        fence,
    )
    .await
    {
        Ok(activated) => activated,
        Err(error) => return error.into_response(),
    };

    envelope::ok(ActivateSceneResponse {
        scene: ActivatedSceneRef {
            id: activated.scene_id.to_string(),
            name: activated.scene_name,
        },
        activated: true,
        layout: activated.layout,
        brightness: activated.brightness,
    })
}

/// The scene a request means by an id or a name.
///
/// Names need not be unique. The exact spelling comes first, and any other
/// case only when a single scene answers to it.
pub(crate) fn resolve_scene_id(manager: &SceneManager, id_or_name: &str) -> Option<SceneId> {
    if id_or_name.eq_ignore_ascii_case("default") {
        return Some(SceneId::DEFAULT);
    }

    if let Ok(uuid) = id_or_name.parse::<uuid::Uuid>() {
        return Some(SceneId(uuid));
    }

    let scenes = manager.list();
    let only = |names_it: &dyn Fn(&str) -> bool| {
        let mut named = scenes.iter().filter(|scene| names_it(&scene.name));
        named.next().filter(|_| named.next().is_none())
    };
    only(&|name| name == id_or_name)
        .or_else(|| only(&|name| name.eq_ignore_ascii_case(id_or_name)))
        .map(|scene| scene.id)
}

fn resolve_stored_scene_id(manager: &SceneManager, id_or_name: &str) -> Option<SceneId> {
    resolve_scene_id(manager, id_or_name).filter(|scene_id| {
        manager
            .get(scene_id)
            .is_some_and(|scene| scene.kind == SceneKind::Named)
    })
}

/// Prepare a scene without changing live output.
pub async fn compose_scene(
    State(state): State<Arc<AppState>>,
    ApiJson(body): ApiJson<hypercolor_types::api::scenes::ComposeSceneRequest>,
) -> Response {
    match crate::domain::scene::compose_scene(&state.domains.scene_library, body).await {
        Ok(plan) => envelope::ok(plan),
        Err(error) => error.into_response(),
    }
}
