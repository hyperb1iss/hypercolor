//! Effect-related API types and fetch functions.

use std::collections::HashMap;
use std::future::Future;

use hypercolor_types::api::scene::{
    ApplyEffectResponse, ClearSceneRequest, ReplaceLayerRequest, SceneDocument, ZoneResource,
};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::ControlDefinition;
use hypercolor_types::layer::LayerSource;
use hypercolor_types::scene::ZoneRole;
use web_sys::File;

use super::http_transport::HttpMethod;
use super::{ApiError, ApiResult, client};
use crate::control_surface_api::{path_segment, query_value};

// ── Types ───────────────────────────────────────────────────────────────────

pub use hypercolor_types::api::effects::{
    EffectCapabilitySet, EffectDetailResponse, EffectListResponse, EffectNetworkAccess,
    EffectPresetListResponse, EffectPresetOrigin, EffectPresetSummary, EffectSummary,
    InstalledEffectResponse, SetEffectNetworkAccessRequest, SetWebViewportHomeAddressRequest,
    WebViewportHomeAddresses,
};
pub use hypercolor_types::api::scene::ApplyEffectRequest;

/// UI projection of the top effect layer in the live scene.
#[derive(Debug, Clone, PartialEq)]
pub struct PrimaryEffectView {
    pub id: String,
    pub zone_id: String,
    pub layer_id: String,
    pub name: String,
    pub controls: Vec<ControlDefinition>,
    pub control_values: HashMap<String, ControlValue>,
    pub active_preset_id: Option<String>,
    pub scene_revision: u64,
}

/// Definition fields that a live control patch cannot change.
#[derive(Debug, Clone, PartialEq)]
pub struct PrimaryEffectMetadata {
    pub id: String,
    pub name: String,
    pub controls: Vec<ControlDefinition>,
}

impl From<&PrimaryEffectView> for PrimaryEffectMetadata {
    fn from(view: &PrimaryEffectView) -> Self {
        Self {
            id: view.id.clone(),
            name: view.name.clone(),
            controls: view.controls.clone(),
        }
    }
}

/// Immutable identity of one effect layer observed or created by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectLayerTarget {
    pub effect_id: String,
    pub zone_id: String,
    pub layer_id: String,
}

impl EffectLayerTarget {
    #[must_use]
    pub fn session_key(&self) -> String {
        format!("{}:{}", self.zone_id, self.layer_id)
    }

    #[must_use]
    pub fn session_ids(key: &str) -> Option<(&str, &str)> {
        key.split_once(':')
    }
}

impl PrimaryEffectView {
    #[must_use]
    pub fn target(&self) -> EffectLayerTarget {
        EffectLayerTarget {
            effect_id: self.id.clone(),
            zone_id: self.zone_id.clone(),
            layer_id: self.layer_id.clone(),
        }
    }
}

// ── Fetch Functions ─────────────────────────────────────────────────────────

/// Fetch all registered effects. A cover stays a daemon route, which a
/// media site resolves through [`crate::media::use_media_source`].
pub async fn fetch_effects() -> ApiResult<Vec<EffectSummary>> {
    let list: EffectListResponse = client::fetch_json("/api/v1/effects").await?;
    Ok(list.items)
}

/// Project the primary zone's top effect layer from the live scene tree.
pub async fn fetch_primary_effect_view() -> ApiResult<Option<PrimaryEffectView>> {
    fetch_primary_effect_view_with_metadata(None).await
}

/// Reconcile live controls while reusing an unchanged effect's definition.
/// Callers invalidate metadata for structural changes and reconnects.
pub async fn fetch_primary_effect_view_with_metadata(
    metadata: Option<PrimaryEffectMetadata>,
) -> ApiResult<Option<PrimaryEffectView>> {
    let scene: SceneDocument = client::fetch_json("/api/v1/scene").await?;
    primary_effect_view_from_scene(&scene, metadata).await
}

/// Project authoritative controls from a shared scene, fetching only its definition.
pub async fn primary_effect_view_from_scene(
    scene: &SceneDocument,
    metadata: Option<PrimaryEffectMetadata>,
) -> ApiResult<Option<PrimaryEffectView>> {
    let Some((zone_id, layer_id, effect_id, values, _, preset_id)) = effect_target(scene) else {
        return Ok(None);
    };
    let metadata = match metadata.filter(|metadata| metadata.id == effect_id) {
        Some(metadata) => metadata,
        None => {
            let detail = fetch_effect_detail(&effect_id).await?;
            PrimaryEffectMetadata {
                id: effect_id.clone(),
                name: detail.name,
                controls: detail.controls,
            }
        }
    };
    Ok(Some(PrimaryEffectView {
        id: effect_id,
        zone_id,
        layer_id,
        name: metadata.name,
        controls: metadata.controls,
        control_values: values,
        active_preset_id: preset_id,
        scene_revision: scene.revision,
    }))
}

/// Fetch detailed metadata for one effect.
pub async fn fetch_effect_detail(id: &str) -> ApiResult<EffectDetailResponse> {
    client::fetch_json(&format!("/api/v1/effects/{}", path_segment(id))).await
}

/// Fetch the bundled and saved preset stack for one effect.
pub async fn fetch_effect_presets(id: &str) -> ApiResult<Vec<EffectPresetSummary>> {
    let response: EffectPresetListResponse =
        client::fetch_json(&format!("/api/v1/effects/{}/presets", path_segment(id))).await?;
    Ok(response.items)
}

/// Apply a bundled or saved preset to an effect and optional render zone.
pub async fn apply_effect_preset(
    effect_id: &str,
    preset_id: &str,
    zone_id: Option<&str>,
    fence: &client::Fence,
) -> ApiResult<EffectLayerTarget> {
    let path = format!(
        "/api/v1/effects/{}/presets/{}/apply",
        path_segment(effect_id),
        path_segment(preset_id)
    );
    let zone = zone_id
        .map(|zone_id| {
            uuid::Uuid::parse_str(zone_id)
                .map(hypercolor_types::scene::ZoneId)
                .map_err(|_| ApiError::Serialize("Target zone must be a UUID".to_owned()))
        })
        .transpose()?;
    let body = ApplyEffectRequest {
        zone,
        ..ApplyEffectRequest::default()
    };
    apply_effect_preset_with(effect_id, fence, move |fence| async move {
        client::send_json_versioned::<_, ApplyEffectResponse>(
            HttpMethod::Post,
            &path,
            Some(&body),
            Some(&fence),
        )
        .await
    })
    .await
}

async fn apply_effect_preset_with<Send, SendFuture>(
    effect_id: &str,
    fence: &client::Fence,
    send: Send,
) -> ApiResult<EffectLayerTarget>
where
    Send: FnOnce(client::Fence) -> SendFuture,
    SendFuture: Future<Output = ApiResult<client::MutationOutcome<ApplyEffectResponse>>>,
{
    match send(fence.clone()).await? {
        client::MutationOutcome::Applied(response) => {
            effect_target_from_apply(effect_id, &response)
        }
        client::MutationOutcome::Stale { current } => Err(ApiError::precondition_failed(format!(
            "Scene changed from revision {} to {current} before preset apply",
            fence.revision
        ))),
    }
}

/// Apply an effect by ID or name. Pass `None` for a bare start; pass
/// `Some(body)` to deliver preferences atomically.
pub async fn apply_effect(
    id: &str,
    body: Option<&ApplyEffectRequest>,
) -> ApiResult<EffectLayerTarget> {
    let path = format!("/api/v1/effects/{}/apply", path_segment(id));
    let body = body.cloned().unwrap_or_default();
    apply_effect_with(id, || async {
        client::post_json::<_, ApplyEffectResponse>(&path, &body).await
    })
    .await
}

async fn apply_effect_with<Send, SendFuture>(
    effect_id: &str,
    send: Send,
) -> ApiResult<EffectLayerTarget>
where
    Send: FnOnce() -> SendFuture,
    SendFuture: Future<Output = ApiResult<ApplyEffectResponse>>,
{
    let response = send().await?;
    effect_target_from_apply(effect_id, &response)
}

/// Stop the currently active effect.
pub async fn stop_effect() -> ApiResult<()> {
    client::post_json_discard("/api/v1/scene/clear", &ClearSceneRequest::default()).await
}

/// Reset one observed effect layer to its defaults. `scope` says whether
/// the daemon is one the replace may name the layer's scope to.
pub async fn reset_effect_controls(
    target: &EffectLayerTarget,
    fence: &client::Fence,
    scope: super::ScopeField,
) -> ApiResult<EffectLayerTarget> {
    let scene: SceneDocument = client::fetch_json("/api/v1/scene").await?;
    if client::Fence::of(&scene) != *fence {
        return Err(ApiError::precondition_failed(format!(
            "Scene changed from revision {} to {} before controls reset",
            fence.revision, scene.revision
        )));
    }
    let zone = scene
        .zones
        .iter()
        .find(|zone| zone.id.to_string() == target.zone_id)
        .ok_or_else(|| {
            ApiError::Parse("The observed effect zone is no longer present".to_owned())
        })?;
    let layer = zone
        .layers
        .iter()
        .find(|layer| layer.id.to_string() == target.layer_id)
        .ok_or_else(|| {
            ApiError::Parse("The observed effect layer is no longer present".to_owned())
        })?;
    let LayerSource::Effect {
        effect_id,
        control_bindings,
        ..
    } = &layer.source
    else {
        return Err(ApiError::Parse(
            "The observed layer no longer runs an effect".to_owned(),
        ));
    };
    if effect_id.to_string() != target.effect_id {
        return Err(ApiError::Parse(
            "The observed layer no longer runs the requested effect".to_owned(),
        ));
    }
    let detail = fetch_effect_detail(&effect_id.to_string()).await?;
    let values: std::collections::HashMap<_, _> = detail
        .controls
        .into_iter()
        .map(|control| (control.control_id().to_owned(), control.default_value))
        .collect();
    let outcome = client::send_json_versioned::<_, ZoneResource>(
        HttpMethod::Put,
        &format!("/api/v1/scene/zones/{}/layers/{}", zone.id, layer.id),
        Some(&ReplaceLayerRequest {
            source: LayerSource::Effect {
                effect_id: *effect_id,
                controls: values,
                control_bindings: control_bindings.clone(),
                preset_id: None,
            },
            ..super::update_request_from_layer(layer, scope)
        }),
        Some(fence),
    )
    .await?;
    match outcome {
        client::MutationOutcome::Applied(zone) => effect_target_from_zone(&target.effect_id, &zone),
        client::MutationOutcome::Stale { current } => Err(ApiError::precondition_failed(format!(
            "Scene changed from revision {} to {current} before controls reset",
            fence.revision
        ))),
    }
}

type EffectTarget = (
    String,
    String,
    String,
    HashMap<String, ControlValue>,
    Vec<String>,
    Option<String>,
);

/// The effect the scene is playing: the primary zone's, else the first
/// other zone of lights that has one. A screen's face is never it. A
/// screen no zone places keeps its face in a zone of its own, and what
/// one panel shows is not what the rig is playing.
fn effect_target(scene: &SceneDocument) -> Option<EffectTarget> {
    scene
        .zones
        .iter()
        .find(|zone| zone.role == ZoneRole::Primary)
        .and_then(effect_target_in_zone)
        .or_else(|| {
            scene
                .zones
                .iter()
                .filter(|zone| zone.role != ZoneRole::Display)
                .find_map(effect_target_in_zone)
        })
}

fn effect_target_in_zone(
    zone: &hypercolor_types::api::scene::ZoneResource,
) -> Option<EffectTarget> {
    super::zone_effect_layer(&zone.layers).and_then(|layer| {
        let LayerSource::Effect {
            effect_id: current_effect_id,
            controls,
            control_bindings,
            preset_id,
        } = &layer.source
        else {
            return None;
        };
        Some((
            zone.id.to_string(),
            layer.id.to_string(),
            current_effect_id.to_string(),
            controls.clone(),
            control_bindings.keys().cloned().collect(),
            preset_id.map(|preset| preset.to_string()),
        ))
    })
}

fn effect_target_from_apply(
    effect_id: &str,
    response: &ApplyEffectResponse,
) -> ApiResult<EffectLayerTarget> {
    effect_target_from_zone(effect_id, &response.zone)
}

/// The layer of `zone` a write answered with it left playing `effect_id`.
pub fn effect_target_from_zone(
    effect_id: &str,
    zone: &ZoneResource,
) -> ApiResult<EffectLayerTarget> {
    let layer = super::zone_layer_playing(&zone.layers, effect_id).ok_or_else(|| {
        ApiError::Parse("Effect apply response did not contain the created layer".to_owned())
    })?;
    Ok(EffectLayerTarget {
        effect_id: effect_id.to_owned(),
        zone_id: zone.id.to_string(),
        layer_id: layer.id.to_string(),
    })
}

/// Save the owner's answer to an effect that asks for network access.
pub async fn set_effect_network_access(
    id: &str,
    answer: &SetEffectNetworkAccessRequest,
) -> ApiResult<EffectNetworkAccess> {
    let url = format!("/api/v1/effects/{}/network-access", path_segment(id));
    client::put_json(&url, answer).await
}

/// Fetch which addresses at home a web viewport for `site` may show, and the
/// one it is refused.
pub async fn fetch_web_viewport_home_addresses(site: &str) -> ApiResult<WebViewportHomeAddresses> {
    let url = format!(
        "/api/v1/web-viewport/home-addresses?url={}",
        query_value(site)
    );
    client::fetch_json(&url).await
}

/// Save the owner's answer about one address at home.
pub async fn set_web_viewport_home_address(
    answer: &SetWebViewportHomeAddressRequest,
) -> ApiResult<WebViewportHomeAddresses> {
    client::put_json("/api/v1/web-viewport/home-addresses", answer).await
}

pub async fn upload_effect(file: File) -> ApiResult<InstalledEffectResponse> {
    let part = client::multipart_file_part("file", &file).await?;
    let response = client::send_multipart("/api/v1/effects/install", vec![part]).await?;

    if !(200..300).contains(&response.status) {
        let status = response.status;
        let payload = serde_json::from_slice::<serde_json::Value>(&response.body).ok();
        let detail_errors = payload
            .as_ref()
            .and_then(|value| value["error"]["details"]["errors"].as_array())
            .map(|errors| {
                errors
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .filter(|joined| !joined.is_empty());
        let message = detail_errors
            .or_else(|| {
                payload
                    .as_ref()
                    .and_then(|value| value["error"]["message"].as_str())
                    .map(str::to_owned)
            })
            .filter(|message| !message.is_empty());
        return Err(ApiError::http(status, message));
    }

    client::parse_envelope(&response)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    use hypercolor_types::api::scene::{
        ApplyEffectResponse, SceneDocument, SideEffectOutcome, TransitionType,
    };

    use super::{apply_effect_preset_with, apply_effect_with, effect_target};
    use crate::api::{ApiResult, MutationOutcome};

    struct SuspendedApply {
        response: Option<ApplyEffectResponse>,
        observed_layer: Rc<RefCell<String>>,
        next_layer: String,
        suspended: bool,
    }

    impl Future for SuspendedApply {
        type Output = ApiResult<ApplyEffectResponse>;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if !self.suspended {
                self.suspended = true;
                self.observed_layer.replace(self.next_layer.clone());
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            Poll::Ready(Ok(self.response.take().expect("response is returned once")))
        }
    }

    struct SuspendedPresetApply {
        apply: SuspendedApply,
    }

    impl Future for SuspendedPresetApply {
        type Output = ApiResult<MutationOutcome<ApplyEffectResponse>>;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            match Pin::new(&mut self.get_mut().apply).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(response)) => Poll::Ready(Ok(MutationOutcome::Applied(response))),
                Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            }
        }
    }

    fn apply_response(effect_id: &str, layer_ids: &[&str]) -> ApplyEffectResponse {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "name": "live",
            "kind": "ephemeral",
            "is_default": true,
            "revision": 2,
            "zones": [{
                "id": "00000000-0000-0000-0000-000000000002",
                "name": "primary",
                "role": "primary",
                "enabled": true,
                "brightness": 1.0,
                "members": [],
                "layers": layer_ids.iter().map(|layer_id| serde_json::json!({
                    "id": layer_id,
                    "source": {"type": "effect", "effect_id": effect_id, "controls": {}}
                })).collect::<Vec<_>>()
            }]
        }))
        .expect("apply response fixture should deserialize");
        ApplyEffectResponse {
            zone: scene.zones[0].clone(),
            transition: TransitionType::Cut,
            output: SideEffectOutcome::applied(),
        }
    }

    /// A scene of three zones, each with the effect named for it, if any.
    fn scene_playing(
        primary: Option<&str>,
        custom: Option<&str>,
        display: Option<&str>,
    ) -> SceneDocument {
        let zone = |id: u8, role: &str, effect: Option<&str>| {
            serde_json::json!({
                "id": format!("00000000-0000-0000-0000-0000000000{id:02}"),
                "name": role,
                "role": role,
                "enabled": true,
                "brightness": 1.0,
                "members": [],
                "layers": effect.iter().map(|effect_id| serde_json::json!({
                    "id": format!("00000000-0000-0000-0000-0000000001{id:02}"),
                    "source": {"type": "effect", "effect_id": effect_id, "controls": {}}
                })).collect::<Vec<_>>()
            })
        };
        serde_json::from_value(serde_json::json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "name": "live",
            "kind": "ephemeral",
            "is_default": true,
            "revision": 2,
            "zones": [
                zone(4, "display", display),
                zone(2, "primary", primary),
                zone(3, "custom", custom),
            ]
        }))
        .expect("scene fixture should deserialize")
    }

    #[test]
    fn a_screens_stored_face_is_never_what_the_scene_is_playing() {
        let lighting = "00000000-0000-0000-0000-00000000000a";
        let other = "00000000-0000-0000-0000-00000000000b";
        let face = "00000000-0000-0000-0000-00000000000c";
        let playing = |scene: &SceneDocument| effect_target(scene).map(|target| target.2);

        // The primary zone's effect leads, and another zone of lights
        // stands in when it has none.
        assert_eq!(
            playing(&scene_playing(Some(lighting), Some(other), Some(face))).as_deref(),
            Some(lighting)
        );
        assert_eq!(
            playing(&scene_playing(None, Some(other), Some(face))).as_deref(),
            Some(other)
        );
        // With no lighting anywhere nothing is playing, whatever a
        // screen is showing.
        assert_eq!(playing(&scene_playing(None, None, Some(face))), None);
    }

    fn poll_twice<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        assert!(matches!(future.as_mut().poll(&mut context), Poll::Pending));
        let Poll::Ready(output) = future.as_mut().poll(&mut context) else {
            panic!("suspended request should resolve on its second poll");
        };
        output
    }

    #[test]
    fn direct_same_effect_reapply_returns_the_new_layer_identity() {
        let effect = "00000000-0000-0000-0000-00000000000a";
        let old_layer = "00000000-0000-0000-0000-000000000003";
        let new_layer = "00000000-0000-0000-0000-000000000004";
        let observed_layer = Rc::new(RefCell::new(old_layer.to_owned()));
        let request_observed_layer = Rc::clone(&observed_layer);
        let result = poll_twice(apply_effect_with(effect, move || SuspendedApply {
            response: Some(apply_response(effect, &[old_layer, new_layer])),
            observed_layer: request_observed_layer,
            next_layer: new_layer.to_owned(),
            suspended: false,
        }))
        .expect("same-effect reapply should return its layer target");

        assert_eq!(observed_layer.borrow().as_str(), new_layer);
        assert_eq!(result.effect_id, effect);
        assert_eq!(result.layer_id, new_layer);
    }

    #[test]
    fn preset_same_effect_apply_returns_the_replacement_layer_identity() {
        let effect = "00000000-0000-0000-0000-00000000000a";
        let old_layer = "00000000-0000-0000-0000-000000000003";
        let new_layer = "00000000-0000-0000-0000-000000000004";
        let observed_layer = Rc::new(RefCell::new(old_layer.to_owned()));
        let request_observed_layer = Rc::clone(&observed_layer);
        let fence = crate::api::Fence {
            revision: 7,
            run: "run-a".to_owned(),
        };
        let result = poll_twice(apply_effect_preset_with(effect, &fence, move |_| {
            SuspendedPresetApply {
                apply: SuspendedApply {
                    response: Some(apply_response(effect, &[old_layer, new_layer])),
                    observed_layer: request_observed_layer,
                    next_layer: new_layer.to_owned(),
                    suspended: false,
                },
            }
        }))
        .expect("preset apply should return its replacement target");

        assert_eq!(observed_layer.borrow().as_str(), new_layer);
        assert_eq!(result.effect_id, effect);
        assert_eq!(result.layer_id, new_layer);
    }
}
