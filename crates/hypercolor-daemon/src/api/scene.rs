//! `/api/v1/scene` — the live scene tree (Spec 78 §1).
//!
//! One resource, always present: the active scene with its zones, their
//! member device segments, and their layer stacks. Every mutation here
//! routes through `SceneMutation`/`commit_scene`, so this module is a
//! transport adapter and nothing more — it parses, calls one service,
//! and renders the canonical envelope.
//!
//! Concurrency is one token. `GET /scene` serves the commit generation,
//! qualified by the daemon run, as `ETag` (`"<run_epoch>:<revision>"`);
//! structural mutations honor an optional `If-Match` against it and
//! answer 412 with the current fence. Control-value writes
//! take no token at all: the layer-identity lifecycle (§1.4) already
//! fences staleness, because a replaced layer answers 404 rather than
//! absorbing a patch meant for the effect it replaced.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{FromRequest, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use hypercolor_types::api::envelope::ListResponse;
use hypercolor_types::api::scene::{
    AssignMembersRequest, ClearSceneRequest, CreateLayerRequest, CreateZoneRequest,
    DeactivateSceneRequest, PatchControlsRequest, PatchZoneRequest, ReorderLayersRequest,
    ReplaceLayerRequest, SceneFence, ScenePatchRequest, ZoneLayoutRequest, ZoneMemberId,
};
use hypercolor_types::layer::{SceneLayer, SceneLayerId};
use hypercolor_types::scene::{ZoneId, ZoneRole};

use crate::api::envelope;
use crate::api::extract::{ApiJson, ApiPath, buffer_request};
use crate::api::scenes::resolve_scene_id;
use crate::app_state::AppState;
use crate::domain::scene::DeactivateScene;
use crate::domain::scene_tree::{
    AssignMembers, ClearScene, LayerScopeEdit, PatchLayerControls, PatchScene, ReplaceLayer,
    TreeWritten, ZoneWritten,
};
use crate::domain::zone_selector::{ZoneMatch, requested_zones, select_zone};
use crate::domain::{DomainError, MutationContext, ResourceKind, scene_tree};

// ── Scene document ───────────────────────────────────────────────────────

/// `GET /api/v1/scene` — the full live document.
pub async fn get_scene(State(state): State<Arc<AppState>>) -> Response {
    match scene_tree::read_document(&state.domains.scene_tree).await {
        Ok(document) => {
            let revision = document.revision;
            with_revision(
                state.scene_manager.run_epoch(),
                envelope::ok(document),
                revision,
            )
        }
        Err(error) => error.into_response(),
    }
}

/// `PATCH /api/v1/scene` — scene-level fields.
pub async fn patch_scene(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ScenePatchRequest>,
) -> Response {
    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };
    tree_response(
        state.scene_manager.run_epoch(),
        scene_tree::patch_scene(
            &state.domains.scene_tree,
            PatchScene {
                name: body.name,
                unassigned_behavior: body.unassigned_behavior,
                fence: expected,
            },
        )
        .await,
    )
}

/// `POST /api/v1/scene/deactivate`: take a scene off, everywhere or in some
/// zones.
pub async fn deactivate_scene(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let fence = match parse_if_match(request.headers()) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };
    let request = match deactivate_request(request).await {
        Ok(request) => request,
        Err(error) => return error.into_response(),
    };
    let scene_id = match &request.scene {
        Some(scene) => match resolve_scene_id(&state.scene_manager.snapshot().await, scene) {
            Some(scene_id) => Some(scene_id),
            None => return DomainError::not_found(ResourceKind::Scene, scene).into_response(),
        },
        None => None,
    };
    let zones = match requested_zones(&state.domains.scene_tree, request.zones.as_deref()).await {
        Ok(zones) => zones,
        Err(error) => return error.into_response(),
    };
    let command = DeactivateScene {
        fence,
        scene_id,
        zones,
    };
    if let Err(error) =
        crate::domain::scene::deactivate_scene(&state.domains.scene_library, command).await
    {
        return error.into_response();
    }
    get_scene(State(state)).await
}

/// The optional body of a deactivation. The route answered requests before
/// it read one, and many clients name a content type on every request, so an
/// empty body is absent whatever its type. One that is not empty has to be
/// JSON and say so: taken for absent, a request to take one scene off would
/// take off whichever is on top.
async fn deactivate_request(request: Request) -> Result<DeactivateSceneRequest, DomainError> {
    let (parts, body) = buffer_request(request).await?;
    if body.is_empty() {
        return Ok(DeactivateSceneRequest::default());
    }
    let request = Request::from_parts(parts, Body::from(body));
    let ApiJson(body) =
        <ApiJson<DeactivateSceneRequest> as FromRequest<()>>::from_request(request, &()).await?;
    Ok(body)
}

/// `POST /api/v1/scene/clear` — empty one zone's stack, or every one.
pub async fn clear_scene(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<ApiJson<ClearSceneRequest>>,
) -> Response {
    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };
    let zone = body.and_then(|ApiJson(body)| body.zone);
    tree_response(
        state.scene_manager.run_epoch(),
        scene_tree::clear_scene(
            &state.domains.scene_tree,
            ClearScene {
                zone,
                fence: expected,
            },
        )
        .await,
    )
}

// ── Zones ────────────────────────────────────────────────────────────────

/// `GET /api/v1/scene/zones` — every zone of the live scene, summarized.
pub async fn list_zones(State(state): State<Arc<AppState>>) -> Response {
    match scene_tree::list_zones(&state.domains.scene_tree).await {
        Ok((zones, revision)) => with_revision(
            state.scene_manager.run_epoch(),
            envelope::ok(ListResponse::complete(zones)),
            revision,
        ),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/v1/scene/zones` — create a zone.
pub async fn create_zone(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<CreateZoneRequest>,
) -> Response {
    // Primary and Display zones are minted by the engine — a primary
    // when a scene is created, a display when a face is assigned — so
    // the only role this route can honor is the custom one it makes.
    if !matches!(body.role, None | Some(ZoneRole::Custom)) {
        return DomainError::validation_field(
            "role",
            "only custom zones are created through this route; \
             a primary zone is seeded with the scene and a display zone \
             is created by assigning a face",
        )
        .into_response();
    }

    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };

    let canvas = {
        let spatial = state.spatial_engine.snapshot();
        let layout = spatial.layout();
        (layout.canvas_width, layout.canvas_height)
    };

    let created = crate::domain::zone::create_zone(
        &state.domains.scene,
        crate::domain::zone::CreateZone {
            name: body.name,
            color: body.color,
            fallback_canvas: canvas,
            fence: expected,
        },
    )
    .await;

    match created {
        Ok(written) => {
            let revision = written.commit.revision();
            with_revision(
                state.scene_manager.run_epoch(),
                (
                    StatusCode::CREATED,
                    envelope::ok(scene_tree::zone_resource(&written.zone, written.scene)),
                )
                    .into_response(),
                revision,
            )
        }
        Err(error) => error.into_response(),
    }
}

/// `GET /api/v1/scene/zones/{zone}` — one zone resource.
pub async fn get_zone(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    match scene_tree::read_zone(&state.domains.scene_tree, zone_id).await {
        Ok((resource, revision)) => with_revision(
            state.scene_manager.run_epoch(),
            envelope::ok(resource),
            revision,
        ),
        Err(error) => error.into_response(),
    }
}

/// `PATCH /api/v1/scene/zones/{zone}` — name and structural fields.
pub async fn patch_zone(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<PatchZoneRequest>,
) -> Response {
    let (zone_id, expected) = match zone_request(&state, &zone, &headers).await {
        Ok(parts) => parts,
        Err(error) => return error.into_response(),
    };

    match crate::domain::zone::update_zone(
        &state.domains.scene,
        crate::domain::zone::UpdateZone {
            zone_id,
            patch: hypercolor_core::scene::ZoneMetaPatch {
                audio: body.audio,
                name: body.name,
                description: None,
                color: body.color,
                brightness: body.brightness,
                enabled: body.enabled,
                make_primary: None,
                index: body.index,
            },
            fence: expected,
        },
    )
    .await
    {
        Ok(updated) => with_revision(
            state.scene_manager.run_epoch(),
            envelope::ok(scene_tree::zone_resource(&updated.zone, updated.scene)),
            updated.revision,
        ),
        Err(error) => error.into_response(),
    }
}

/// `DELETE /api/v1/scene/zones/{zone}` — remove a zone.
pub async fn delete_zone(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
    headers: HeaderMap,
) -> Response {
    let (zone_id, expected) = match zone_request(&state, &zone, &headers).await {
        Ok(parts) => parts,
        Err(error) => return error.into_response(),
    };

    match crate::domain::zone::delete_zone(
        &state.domains.scene,
        crate::domain::zone::DeleteZone {
            zone_id,
            fence: expected,
        },
    )
    .await
    {
        // The scene and the views of its screens as this removal committed
        // them, at the revision it committed, never a later writer's state.
        Ok(removed) => {
            let revision = removed.commit.revision();
            with_revision(
                state.scene_manager.run_epoch(),
                envelope::ok(
                    removed
                        .tree
                        .document(revision, state.scene_manager.run_epoch()),
                ),
                revision,
            )
        }
        Err(error) => error.into_response(),
    }
}

/// `PUT /api/v1/scene/zones/{zone}/layout` — reposition the members.
pub async fn put_zone_layout(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ZoneLayoutRequest>,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };

    written_response(
        state.scene_manager.run_epoch(),
        scene_tree::set_zone_layout(
            &state.domains.scene_tree,
            zone_id,
            body.placements,
            expected,
        )
        .await,
    )
}

/// `POST /api/v1/scene/zones/{zone}/members` — assign device segments.
pub async fn assign_members(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<AssignMembersRequest>,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };

    written_response(
        state.scene_manager.run_epoch(),
        scene_tree::assign_members(
            &state.domains.scene_tree,
            AssignMembers {
                zone_id,
                request: body,
                fence: expected,
            },
        )
        .await,
    )
}

/// `DELETE /api/v1/scene/zones/{zone}/members/{member}` — unassign one.
pub async fn unassign_member(
    State(state): State<Arc<AppState>>,
    ApiPath((zone, member)): ApiPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };

    written_response(
        state.scene_manager.run_epoch(),
        scene_tree::unassign_member(
            &state.domains.scene_tree,
            zone_id,
            &ZoneMemberId(member),
            expected,
        )
        .await,
    )
}

// ── Layers ───────────────────────────────────────────────────────────────

/// `POST /api/v1/scene/members/edit` applies a reversible membership transaction.
pub async fn edit_members(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<hypercolor_types::api::scene::EditMembersRequest>,
) -> Response {
    let expected = match parse_if_match(&headers) {
        Ok(Some(expected)) => expected,
        Ok(None) => {
            return DomainError::validation("If-Match is required for membership edits")
                .into_response();
        }
        Err(error) => return error.into_response(),
    };
    match scene_tree::edit_members(&state.domains.scene_tree, body, expected).await {
        Ok(outcome) => {
            let revision = outcome.document.revision;
            with_revision(
                state.scene_manager.run_epoch(),
                envelope::ok(outcome),
                revision,
            )
        }
        Err(error) => error.into_response(),
    }
}

/// `GET /api/v1/scene/zones/{zone}/layers` — the zone's stack.
pub async fn list_layers(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    match scene_tree::read_zone(&state.domains.scene_tree, zone_id).await {
        Ok((resource, revision)) => {
            let total = resource.layers.len() as u64;
            with_revision(
                state.scene_manager.run_epoch(),
                envelope::ok(ListResponse {
                    items: resource.layers,
                    total,
                    page: None,
                }),
                revision,
            )
        }
        Err(error) => error.into_response(),
    }
}

/// `POST /api/v1/scene/zones/{zone}/layers` — append a layer.
pub async fn create_layer(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<CreateLayerRequest>,
) -> Response {
    let (zone_id, expected) = match zone_request(&state, &zone, &headers).await {
        Ok(parts) => parts,
        Err(error) => return error.into_response(),
    };
    let layer = match build_layer(body) {
        Ok(layer) => layer,
        Err(error) => return error.into_response(),
    };
    let inserted =
        crate::domain::layer::insert_layer(&state.domains.effects, zone_id, layer, None, expected)
            .await;

    match inserted {
        Ok(Ok(written)) => {
            let revision = written.commit.revision();
            with_revision(
                state.scene_manager.run_epoch(),
                (StatusCode::CREATED, envelope::ok(written.resource())).into_response(),
                revision,
            )
        }
        Ok(Err(error)) => scene_tree::layer_error(error, zone_id, None).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `PATCH /api/v1/scene/zones/{zone}/layers/order` — reorder the stack.
pub async fn reorder_layers(
    State(state): State<Arc<AppState>>,
    ApiPath(zone): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ReorderLayersRequest>,
) -> Response {
    let (zone_id, expected) = match zone_request(&state, &zone, &headers).await {
        Ok(parts) => parts,
        Err(error) => return error.into_response(),
    };

    layer_stack_response(
        state.scene_manager.run_epoch(),
        crate::domain::layer::reorder_layers(&state.domains.scene, zone_id, body.order, expected)
            .await,
        zone_id,
    )
}

/// `PUT /api/v1/scene/zones/{zone}/layers/{layer}` — whole-layer replace.
///
/// Replacement is creation: the response carries a layer id the caller
/// has never seen, and the id it addressed is gone (Spec 78 §1.4).
pub async fn replace_layer(
    State(state): State<Arc<AppState>>,
    ApiPath((zone, layer)): ApiPath<(String, String)>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ReplaceLayerRequest>,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    let layer_id = match parse_layer_id(&layer) {
        Ok(layer_id) => layer_id,
        Err(error) => return error.into_response(),
    };
    let expected = match parse_if_match(&headers) {
        Ok(expected) => expected,
        Err(error) => return error.into_response(),
    };
    let scope = match body.scope.clone() {
        None => LayerScopeEdit::Keep,
        Some(None) => LayerScopeEdit::Clear,
        Some(Some(scope)) => LayerScopeEdit::Set(scope),
    };
    let replacement = match build_layer(body.into()) {
        Ok(layer) => layer,
        Err(error) => return error.into_response(),
    };
    written_response(
        state.scene_manager.run_epoch(),
        scene_tree::replace_layer(
            &state.domains.scene_tree,
            ReplaceLayer {
                zone_id,
                layer_id,
                layer: replacement,
                scope,
                fence: expected,
            },
        )
        .await,
    )
}

/// `DELETE /api/v1/scene/zones/{zone}/layers/{layer}` — drop a layer.
pub async fn delete_layer(
    State(state): State<Arc<AppState>>,
    ApiPath((zone, layer)): ApiPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let (zone_id, expected) = match zone_request(&state, &zone, &headers).await {
        Ok(parts) => parts,
        Err(error) => return error.into_response(),
    };
    let layer_id = match parse_layer_id(&layer) {
        Ok(layer_id) => layer_id,
        Err(error) => return error.into_response(),
    };

    layer_stack_response(
        state.scene_manager.run_epoch(),
        crate::domain::layer::remove_layer(&state.domains.scene, zone_id, layer_id, expected).await,
        zone_id,
    )
}

/// `PATCH /api/v1/scene/zones/{zone}/layers/{layer}/controls` — the one
/// control-patch shape, unguarded by contract (Spec 78 §1.6).
pub async fn patch_layer_controls(
    State(state): State<Arc<AppState>>,
    ApiPath((zone, layer)): ApiPath<(String, String)>,
    ApiJson(body): ApiJson<PatchControlsRequest>,
) -> Response {
    let zone_id = match resolve_zone_id(&state, &zone).await {
        Ok(zone_id) => zone_id,
        Err(error) => return error.into_response(),
    };
    let layer_id = match parse_layer_id(&layer) {
        Ok(layer_id) => layer_id,
        Err(error) => return error.into_response(),
    };

    let values = body.values.into_iter().collect::<HashMap<_, _>>();
    written_response(
        state.scene_manager.run_epoch(),
        scene_tree::patch_layer_controls(
            &state.domains.scene_tree,
            PatchLayerControls {
                zone_id,
                layer_id,
                values,
                clear_bindings: body.clear_bindings,
                fence: None,
            },
            MutationContext::api(),
        )
        .await,
    )
}

// ── Adapter plumbing ─────────────────────────────────────────────────────

fn tree_response(run_epoch: &str, result: Result<TreeWritten, DomainError>) -> Response {
    match result {
        Ok(written) => {
            let revision = written.document.revision;
            with_revision(run_epoch, envelope::ok(written.document), revision)
        }
        Err(error) => error.into_response(),
    }
}

fn written_response(run_epoch: &str, result: Result<ZoneWritten, DomainError>) -> Response {
    match result {
        Ok(written) => with_revision(run_epoch, envelope::ok(written.zone), written.revision),
        Err(error) => error.into_response(),
    }
}

fn layer_stack_response(
    run_epoch: &str,
    result: Result<crate::domain::layer::LayerResult, DomainError>,
    zone_id: ZoneId,
) -> Response {
    match result {
        Ok(Ok(written)) => {
            let revision = written.commit.revision();
            with_revision(run_epoch, envelope::ok(written.resource()), revision)
        }
        Ok(Err(error)) => scene_tree::layer_error(error, zone_id, None).into_response(),
        Err(error) => error.into_response(),
    }
}

/// Attach the one wire version, epoch-qualified, so every answer tells the
/// caller exactly what to send back as `If-Match` on its next guarded
/// write: `"<run_epoch>:<revision>"` ([`SceneFence`]).
pub(crate) fn with_revision(run_epoch: &str, response: Response, revision: u64) -> Response {
    let mut response = response;
    if let Ok(value) = HeaderValue::from_str(&SceneFence::new(run_epoch, revision).to_etag()) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

/// Parse the optional structural precondition.
///
/// The fence is `"<run_epoch>:<revision>"` as served in `ETag`, or a bare
/// revision from an older client, which checks the revision alone. The
/// domain checks both parts against the commit candidate, so a refusal
/// the request would earn without the header (an unknown effect or
/// scene) still wins over a stale fence. `*` means "any current state",
/// which is what a caller sends when it wants the write to land
/// regardless, so it reads as no precondition. A list, whether
/// comma-joined or split over several `If-Match` lines, is malformed:
/// the daemon serves one tag and checks one.
pub(crate) fn parse_if_match(headers: &HeaderMap) -> Result<Option<SceneFence>, DomainError> {
    let mut lines = headers.get_all(header::IF_MATCH).iter();
    let Some(value) = lines.next() else {
        return Ok(None);
    };
    if lines.next().is_some() {
        return Err(DomainError::malformed(
            "If-Match must be one scene fence, not a list",
        ));
    }
    let raw = value
        .to_str()
        .map_err(|_| DomainError::malformed("If-Match must be ASCII"))?
        .trim();
    if raw == "*" {
        return Ok(None);
    }
    SceneFence::parse(raw).map(Some).map_err(|_| {
        DomainError::malformed(
            "If-Match must be a scene fence: \"<run_epoch>:<revision>\" or a bare revision",
        )
    })
}

/// The two transport details every zone-scoped mutation parses before
/// the domain resolves the active scene from its commit candidate.
async fn zone_request(
    state: &AppState,
    zone: &str,
    headers: &HeaderMap,
) -> Result<(ZoneId, Option<SceneFence>), DomainError> {
    let zone_id = resolve_zone_id(state, zone).await?;
    let expected = parse_if_match(headers)?;
    Ok((zone_id, expected))
}

/// The zone a `{zone}` path segment means: an id when it parses as one, or
/// else the lighting zone of exactly that name.
pub(super) async fn resolve_zone_id(state: &AppState, raw: &str) -> Result<ZoneId, DomainError> {
    if let Ok(id) = raw.parse::<uuid::Uuid>() {
        return Ok(ZoneId(id));
    }
    let document = scene_tree::read_document(&state.domains.scene_tree).await?;
    select_zone(raw, &document.zones, ZoneMatch::Exact)
        .map(|zone| zone.id)
        .map_err(|_| DomainError::not_found(ResourceKind::Zone, raw))
}

fn parse_layer_id(raw: &str) -> Result<SceneLayerId, DomainError> {
    raw.parse::<uuid::Uuid>()
        .map(SceneLayerId::from_uuid)
        .map_err(|_| DomainError::not_found(ResourceKind::Layer, raw))
}

/// Turn a creation request into a validated layer carrying a freshly
/// minted id (Spec 78 §1.4).
fn build_layer(request: CreateLayerRequest) -> Result<SceneLayer, DomainError> {
    let layer = SceneLayer {
        id: SceneLayerId::new(),
        name: request.name,
        source: request.source,
        blend: request.blend.unwrap_or_default(),
        opacity: request.opacity.unwrap_or(1.0),
        transform: request.transform.unwrap_or_default(),
        adjust: request.adjust.unwrap_or_default(),
        bindings: request.bindings.unwrap_or_default(),
        enabled: request.enabled.unwrap_or(true),
        scope: request.scope,
    }
    .normalized();
    layer.validate().map_err(|errors| {
        DomainError::validation_details(
            "Layer payload is invalid",
            serde_json::json!({ "errors": errors }),
        )
    })?;
    Ok(layer)
}
