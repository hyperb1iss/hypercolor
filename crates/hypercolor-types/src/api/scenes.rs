//! Scene API contracts — `/api/v1/scenes/*`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::api::envelope::ListResponse;
use crate::api::scene::{
    SceneDocument, SideEffectOutcome, ZoneLayoutResource, ZoneMember, tri_state,
};
use crate::identity::LayoutId;
use crate::layer::{
    BlendMode, LayerAdjust, LayerBinding, LayerScope, LayerSource, LayerTransform, SceneLayer,
    SceneLayerId,
};
use crate::scene::{
    DisplayFaceTarget, SceneId, SceneKind, SceneMutationMode, ScenePriority, TransitionSpec,
    UnassignedBehavior, ZoneAudio, ZoneId, ZoneRole,
};

/// Response for `GET /api/v1/scenes`.
pub type SceneListResponse = ListResponse<SceneSummary>;

/// One saved scene as listed by `GET /api/v1/scenes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SceneSummary {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Whether the scene participates in activation. Defaults true for
    /// daemons that predate the field.
    #[serde(default = "default_scene_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub priority: u8,
    /// Live vs snapshot-locked. Lets scene pickers mark locked scenes
    /// without inferring lock state from the live scene kind.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub mutation_mode: SceneMutationMode,
    /// Named layout the scene applies on activation, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_id: Option<LayoutId>,
    /// Brightness applied on activation, when the scene sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_brightness: Option<f32>,
    /// The lighting zones the scene has a look for. Activating it changes
    /// these and leaves every other zone alone.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub covers: Vec<ZoneId>,
    /// The lighting zones that show this scene now. Empty when it is not
    /// active, or when scenes above it own every zone it covers.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub active_zones: Vec<ZoneId>,
}

/// Response for `DELETE /api/v1/scenes/{id}`.
///
/// `id` echoes the identifier the caller sent, which may be a scene name
/// rather than the resolved id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DeleteSceneResponse {
    pub id: String,
    pub deleted: bool,
}

/// Response for `POST /api/v1/scenes/{id}/activate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ActivateSceneResponse {
    pub scene: ActivatedSceneRef,
    pub activated: bool,
    pub layout: SceneLayoutActivationOutcome,
    pub brightness: SideEffectOutcome,
}

/// Request for `POST /api/v1/scenes/{id}/activate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ActivateSceneRequest {
    /// Override the scene's authored transition duration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_ms: Option<u64>,
    /// Activate the scene for these of the zones it covers, each an id or
    /// an exact name. Every other zone stays as it is, the ones this scene is
    /// already on in included. Omitted claims every zone it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zones: Option<Vec<String>>,
}

/// Post-commit outcome for a scene's optional named layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SceneLayoutActivationOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_id: Option<LayoutId>,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The scene an activation resolved to, by id and name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ActivatedSceneRef {
    pub id: String,
    pub name: String,
}

/// Request body for `POST /api/v1/scenes`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CreateSceneRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub mutation_mode: Option<SceneMutationMode>,
    /// The zones the scene covers, each an id or an exact name. Omitted
    /// covers every zone of the rig. The scene starts with nothing in them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zones: Option<Vec<String>>,
}

/// Request body for `POST /api/v1/scenes/snapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SnapshotSceneRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Save what these zones show, each an id or an exact name. Omitted
    /// saves the whole rig. The screens no zone places, the active layout,
    /// and the unassigned-output policy are saved with the primary zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zones: Option<Vec<String>>,
}

/// Whole-document replacement body for `PUT /api/v1/scenes/{id}`.
///
/// Accepts the [`SceneDocument`] a `GET` returned, edited in place. A zone
/// left out of `zones` is one the scene stops covering. The
/// server-owned fields it echoes are checked rather than written: `id`,
/// `kind`, and `is_default` must match the stored scene, and `revision`
/// is an optimistic-concurrency precondition with the same meaning as
/// `If-Match`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplaceSceneRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub id: Option<SceneId>,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub kind: SceneKind,
    /// Echo of the read-only default-scene flag. Must match the stored
    /// scene when present; it can never be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    /// The scene `revision` this replacement was built from. When
    /// present, a stale value is refused with `412 precondition_failed`,
    /// exactly as a stale `If-Match` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// Echo of the daemon run the read came from. Together with
    /// `revision` it is the body's fence: a document read in another
    /// daemon run is refused with `412 precondition_failed` whatever its
    /// revision. Without `revision` it is not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_epoch: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub unassigned_behavior: UnassignedBehavior,
    #[serde(default)]
    pub layout_id: Option<LayoutId>,
    #[serde(default)]
    pub activation_brightness: Option<f32>,
    #[cfg_attr(feature = "schema", schema(value_type = Object))]
    pub transition: TransitionSpec,
    #[cfg_attr(feature = "schema", schema(value_type = u8))]
    pub priority: ScenePriority,
    pub enabled: bool,
    #[serde(default)]
    pub metadata: HashMap<String, String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub mutation_mode: SceneMutationMode,
    #[serde(default)]
    pub zones: Vec<ReplaceZoneRequest>,
}

/// What a scene shows in one zone, in a whole-scene replacement.
///
/// `layers`, `brightness`, and `enabled` are written. The zone itself is the
/// rig's, so `name`, `description`, `role`, `audio`, `color`, `members`, and `layout`
/// are accepted as a read-back document carries them and ignored; the zone
/// routes change them. `id` says which zone, and without one the rig's zone
/// of that `name` is meant. A zone the rig does not have is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplaceZoneRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub id: Option<ZoneId>,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub role: ZoneRole,
    #[serde(default)]
    pub audio: ZoneAudio,
    pub enabled: bool,
    pub brightness: f32,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Object>))]
    pub display_target: Option<DisplayFaceTarget>,
    #[serde(default)]
    pub members: Vec<ZoneMember>,
    #[serde(default)]
    pub layout: Option<ZoneLayoutResource>,
    #[serde(default)]
    pub layers: Vec<ReplaceSceneLayerRequest>,
    /// Echo of a screen view's origin. A zone that carries it, or whose id
    /// is a screen's view id, is a view and not stored content: the
    /// replacement skips it, and the screen's layers are taken from the
    /// zone that places the screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_of: Option<crate::api::scene::ZoneViewOf>,
    /// Echo of the scene a read-back zone shows. The live document can list
    /// zones that show other scenes than the one the path names, and a
    /// document with such a zone is refused: send back what
    /// `GET /scenes/{id}` answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<crate::api::scene::ZoneSceneRef>,
}

/// One layer of a zone in a whole-scene replacement.
///
/// A layer that carries an `id` replaces the stored layer with that id;
/// one without is new. `scope` has three states: leaving it out keeps the
/// stored layer's scope, `null` applies the layer to its whole zone, and
/// a value sets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplaceSceneLayerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<SceneLayerId>,
    #[serde(default)]
    pub name: Option<String>,
    pub source: LayerSource,
    #[serde(default)]
    pub blend: BlendMode,
    #[serde(default = "default_layer_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub transform: LayerTransform,
    #[serde(default)]
    pub adjust: LayerAdjust,
    #[serde(default)]
    pub bindings: Vec<LayerBinding>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Tri-state, with the meaning it has on a single-layer replace:
    /// missing keeps the scope of the stored layer this one names by `id`
    /// (a new layer has none), `null` applies the layer to its whole zone,
    /// a value sets it.
    ///
    /// A read-back document echoes each scoped layer's scope, so sending
    /// it back unchanged changes nothing, and a client that drops the
    /// field cannot widen a layer. Because a whole-zone layer reads back
    /// with no `scope` key, removing the key does not clear a scope; send
    /// `null`. Ids the stored layer's scope already held are accepted as
    /// they are; any other id must be a member of the zone.
    #[serde(
        default,
        deserialize_with = "tri_state",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(feature = "schema", schema(value_type = Option<LayerScope>))]
    #[allow(
        clippy::option_option,
        reason = "the double Option IS the tri-state wire pattern: missing = keep, null = clear, value = set"
    )]
    pub scope: Option<Option<LayerScope>>,
}

impl From<&SceneDocument> for ReplaceSceneRequest {
    fn from(document: &SceneDocument) -> Self {
        Self {
            id: Some(document.id),
            name: document.name.clone(),
            description: document.description.clone(),
            kind: document.kind,
            is_default: Some(document.is_default),
            revision: Some(document.revision),
            run_epoch: (!document.run_epoch.is_empty()).then(|| document.run_epoch.clone()),
            unassigned_behavior: document.unassigned_behavior.clone(),
            layout_id: document.layout_id.clone(),
            activation_brightness: document.activation_brightness,
            transition: document.transition.clone(),
            priority: document.priority,
            enabled: document.enabled,
            metadata: document.metadata.clone(),
            mutation_mode: document.mutation_mode,
            zones: document
                .zones
                .iter()
                .map(ReplaceZoneRequest::from)
                .collect(),
        }
    }
}

impl From<&crate::api::scene::ZoneResource> for ReplaceZoneRequest {
    fn from(zone: &crate::api::scene::ZoneResource) -> Self {
        Self {
            id: Some(zone.id),
            name: zone.name.clone(),
            description: zone.description.clone(),
            role: zone.role,
            audio: zone.audio,
            enabled: zone.enabled,
            brightness: zone.brightness,
            color: zone.color.clone(),
            display_target: zone.display_target.clone(),
            members: zone.members.clone(),
            layout: zone.layout.clone(),
            layers: zone
                .layers
                .iter()
                .map(ReplaceSceneLayerRequest::from)
                .collect(),
            view_of: zone.view_of.clone(),
            scene: zone.scene.clone(),
        }
    }
}

impl From<&SceneLayer> for ReplaceSceneLayerRequest {
    fn from(layer: &SceneLayer) -> Self {
        Self {
            id: Some(layer.id),
            name: layer.name.clone(),
            source: layer.source.clone(),
            blend: layer.blend,
            opacity: layer.opacity,
            transform: layer.transform,
            adjust: layer.adjust,
            bindings: layer.bindings.clone(),
            enabled: layer.enabled,
            scope: layer.scope.clone().map(Some),
        }
    }
}

/// Hard media-producer caps a scene is measured against.
///
/// Rides the canonical error envelope's `error.details` when a scene
/// exceeds them, beside the counts and the offending layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MediaProducerCaps {
    /// How many distinct video assets a scene may drive at once.
    pub video: usize,
    /// How many distinct livestream assets a scene may drive at once.
    pub livestream: usize,
}

/// What a scene candidate actually asks of the media producers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MediaProducerCounts {
    /// Distinct video assets the scene drives.
    pub video: usize,
    /// Distinct livestream assets the scene drives.
    pub livestream: usize,
}

/// One layer that contributes to a media-producer count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MediaLayerDetail {
    /// The zone holding the layer.
    pub zone_id: String,
    /// That zone's name, so a client can name it without a second read.
    pub zone_name: String,
    /// The layer itself.
    pub layer_id: String,
    /// That layer's name, when the layer carries one.
    #[serde(default)]
    pub layer_name: Option<String>,
    /// The media asset the layer sources.
    pub asset_id: String,
    /// The asset's MIME type, which decides which cap it counts against.
    pub mime_type: String,
}

/// The layers behind each media-producer count, grouped by producer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MediaProducerLayers {
    /// Layers counting against the video cap.
    pub video: Vec<MediaLayerDetail>,
    /// Layers counting against the livestream cap.
    pub livestream: Vec<MediaLayerDetail>,
}

const fn default_layer_opacity() -> f32 {
    1.0
}

const fn default_true() -> bool {
    true
}

const fn default_scene_enabled() -> bool {
    true
}

/// Design a scene off the live stack. A preview never adds a library entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ComposeSceneRequest {
    pub name: String,
    /// Save a locked snapshot by default. Choose live to edit the new look
    /// in place after activation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>, pattern = "^(live|snapshot)$"))]
    pub mutation_mode: Option<SceneMutationMode>,
    /// Omit or set true to inspect the result before saving.
    #[serde(default = "default_scene_enabled")]
    pub preview: bool,
    /// Hex colors by fixture role, for example key, fill and accent.
    #[serde(default)]
    pub palette: std::collections::BTreeMap<String, String>,
    pub zones: Vec<ComposeZone>,
    /// Bind a save to the daemon run and revision returned by the preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_epoch: Option<String>,
}

/// A zone can keep its content or take one role, color or effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ComposeZone {
    pub zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(maximum = 100))]
    pub brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// Resolved targets. Only a save returns a scene id for activation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComposedScene {
    pub name: String,
    pub preview: bool,
    pub revision: u64,
    pub run_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_id: Option<String>,
    pub zones: Vec<ComposedZone>,
}

/// The resolved state and number of outputs a scene would address.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComposedZone {
    pub id: String,
    pub name: String,
    pub member_count: usize,
    pub brightness: u8,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
}
