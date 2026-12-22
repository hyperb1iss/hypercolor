//! The live scene tree — `/api/v1/scene` (Spec 78 §1, §2.3).
//!
//! One model on the wire: the active scene's zones, each with its
//! member device segments and its layer stack. These types are the
//! REST adapter's vocabulary for `SceneMutation`/`commit_scene`; they
//! carry no behavior of their own.
//!
//! Layer identity is contractual (Spec 78 §1.4): every layer id is
//! minted at creation, replacement mints a fresh id, and only control
//! patches and reorders mutate in place. The document carries one wire
//! version, the commit generation `revision`, beside the `run_epoch`
//! that names the daemon run the revision belongs to. Together they are
//! served as an epoch-qualified `ETag` ([`SceneFence`]) and honored via
//! optional `If-Match` on structural mutations (§1.6).
//!
//! OpenAPI derives are available behind the crate's `schema` feature. The
//! daemon enables that feature and registers these types through its
//! `utoipa-axum` catalog (Spec 78 §7.2).

use std::collections::BTreeMap;
use std::collections::HashMap;

use crate::api::envelope::ListResponse;
use crate::control::ControlValue;
use crate::effect::EffectId;
use crate::identity::LayoutId;
use crate::layer::{
    BlendMode, LayerAdjust, LayerBinding, LayerScope, LayerSource, LayerTransform, SceneLayer,
    SceneLayerId,
};
use crate::library::PresetId;
use crate::scene::{
    DisplayFaceTarget, SceneId, SceneKind, SceneMutationMode, ScenePriority, TransitionSpec,
    UnassignedBehavior, ZoneAudio, ZoneId, ZoneRole,
};
use crate::spatial::{LedTopology, NormalizedPosition, Orientation};
use serde::{Deserialize, Serialize};

/// A scene revision fence as it travels in `ETag` and `If-Match`.
///
/// The daemon serves `"<run_epoch>:<revision>"`, for example
/// `"0b6f2b57-6e0c-4d7c-9a51-7c1d1f0e2a10:1798012345678901"`: the run epoch
/// (a lowercase hyphenated UUID, compared by equality only) and the
/// revision within that run, joined by a colon, as one strong entity tag.
/// Sent back as `If-Match`, it passes only when both the run
/// and the revision are current, so a fence from an earlier daemon run is
/// always stale. A bare numeric fence (`"42"` or `42`) is still accepted
/// for older clients and checks the revision alone; only the
/// epoch-qualified form is safe across daemon restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneFence {
    /// The run the revision belongs to; `None` for a bare numeric fence.
    pub run_epoch: Option<String>,
    /// The scene revision within that run.
    pub revision: u64,
}

/// Why a string is not a scene fence.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a scene fence is \"<run_epoch>:<revision>\" or a bare revision: {0}")]
pub struct SceneFenceParseError(String);

impl SceneFence {
    /// The fence for `revision` in the run named `run_epoch`.
    #[must_use]
    pub fn new(run_epoch: impl Into<String>, revision: u64) -> Self {
        Self {
            run_epoch: Some(run_epoch.into()),
            revision,
        }
    }

    /// A bare numeric fence, which checks the revision alone.
    #[must_use]
    pub const fn revision_only(revision: u64) -> Self {
        Self {
            run_epoch: None,
            revision,
        }
    }

    /// The quoted entity tag the daemon serves as `ETag`.
    #[must_use]
    pub fn to_etag(&self) -> String {
        match &self.run_epoch {
            Some(run_epoch) => format!("\"{run_epoch}:{}\"", self.revision),
            None => format!("\"{}\"", self.revision),
        }
    }

    /// Parse an `ETag` or `If-Match` value: the epoch-qualified form or a
    /// bare revision, quoted or not. Both parts are read exactly as the
    /// daemon serves them: the epoch is a lowercase hyphenated UUID and the
    /// revision is plain decimal, so a sign or a leading zero is refused
    /// rather than read as some other revision, and a list such as
    /// `run:1,run:2` can never pass as one epoch. Weak tags, `*` and lists
    /// are not fences.
    ///
    /// # Errors
    ///
    /// [`SceneFenceParseError`] when the value is neither form.
    pub fn parse(value: &str) -> Result<Self, SceneFenceParseError> {
        let trimmed = value.trim();
        let tag = trimmed
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
            .unwrap_or(trimmed);
        let invalid = || SceneFenceParseError(trimmed.to_owned());
        let (run_epoch, revision) = match tag.rsplit_once(':') {
            Some((run_epoch, revision)) => (Some(run_epoch), revision),
            None => (None, tag),
        };
        if run_epoch.is_some_and(|run_epoch| !is_run_epoch(run_epoch)) {
            return Err(invalid());
        }
        let revision = decimal_revision(revision).ok_or_else(invalid)?;
        Ok(Self {
            run_epoch: run_epoch.map(str::to_owned),
            revision,
        })
    }
}

impl From<u64> for SceneFence {
    fn from(revision: u64) -> Self {
        Self::revision_only(revision)
    }
}

/// A run epoch written the one way the daemon mints it: a lowercase
/// hyphenated UUID, `8-4-4-4-12` hex digits.
fn is_run_epoch(epoch: &str) -> bool {
    epoch.len() == 36
        && epoch.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}

/// A revision written the one way [`SceneFence::to_etag`] writes it: ASCII
/// digits, no sign, no leading zero, within `u64`.
fn decimal_revision(digits: &str) -> Option<u64> {
    let canonical = !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && (digits.len() == 1 || !digits.starts_with('0'));
    if canonical { digits.parse().ok() } else { None }
}

/// The `GET /scene` document: the full live tree.
///
/// Always present — an active scene always exists (Spec 78 §1.1), so
/// there is no idle sentinel and no all-optional shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SceneDocument {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub id: SceneId,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub kind: SceneKind,
    /// Whether this is the auto-managed default scene, which cannot be
    /// renamed or deleted.
    pub is_default: bool,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub unassigned_behavior: UnassignedBehavior,
    /// The named spatial layout this scene references, if any
    /// (Spec 78 §3.2). Activation applies it; a dangling reference is
    /// kept and skipped with a warning event.
    #[serde(default)]
    pub layout_id: Option<LayoutId>,
    #[serde(default)]
    pub activation_brightness: Option<f32>,
    #[serde(default = "default_scene_transition")]
    #[cfg_attr(feature = "schema", schema(value_type = Object))]
    pub transition: TransitionSpec,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = u8))]
    pub priority: ScenePriority,
    #[serde(default = "default_scene_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub metadata: HashMap<String, String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub mutation_mode: SceneMutationMode,
    /// The commit generation, strictly increasing within a daemon run
    /// (Spec 78 §1.6). Served with `run_epoch` as the epoch-qualified
    /// `ETag`, `"<run_epoch>:<revision>"`; see [`SceneFence`].
    pub revision: u64,
    /// Opaque identity of the daemon run `revision` belongs to, also
    /// served on every response as the `hypercolor-run-epoch` header.
    /// Compare by equality only: a change means the daemon restarted.
    /// A fence that names another run is always stale. Empty from daemons
    /// that predate it.
    #[serde(default)]
    pub run_epoch: String,
    /// Every authored zone with its full stack, declaration order.
    pub zones: Vec<ZoneResource>,
}

fn default_scene_transition() -> TransitionSpec {
    TransitionSpec {
        duration_ms: 1000,
        easing: crate::scene::EasingFunction::Linear,
        color_interpolation: crate::scene::ColorInterpolation::Oklab,
    }
}

const fn default_scene_enabled() -> bool {
    true
}

/// One zone inside a scene document.
///
/// The zone itself is the rig's: its id, name, description, role, color,
/// members, and layout are the same under every scene. Its layers,
/// brightness, and power are what `scene` shows in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneResource {
    #[serde(default)]
    pub audio: ZoneAudio,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub id: ZoneId,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub role: ZoneRole,
    pub enabled: bool,
    pub brightness: f32,
    #[serde(default)]
    pub color: Option<String>,
    /// Present on Display-role zones only.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Object>))]
    pub display_target: Option<DisplayFaceTarget>,
    /// Device segments assigned to this zone, addressed by membership
    /// id (Spec 78 §1.2) — never by device-scoped segment name.
    pub members: Vec<ZoneMember>,
    /// The zone-scoped layout override, when one exists; `None` means
    /// the scene or global layout applies. The read-back for
    /// `PUT .../layout`.
    #[serde(default)]
    pub layout: Option<ZoneLayoutResource>,
    /// The authored bottom-to-top layer stack. Layers are the real,
    /// addressable unit: clients patch the layer id they read here.
    pub layers: Vec<SceneLayer>,
    /// Present on a `display` zone that is a view of a screen: the zone
    /// that places the screen and the screen's membership in it. The
    /// view's layers are that zone's layers scoped to the screen. Absent
    /// on every other zone, on a stored display zone, and on the view of a
    /// screen no zone places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_of: Option<ZoneViewOf>,
    /// The scene the zone shows. In the live document that is the scene
    /// that owns the zone, and zones of one document may have different
    /// owners; in a stored scene's document it is that scene. Absent from
    /// daemons that predate it, and on a face no scene assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<ZoneSceneRef>,
}

/// The scene a zone shows, with what a client needs to know whether the
/// zone is locked.
///
/// Under `snapshot`, edits of the zone's layers and controls are refused,
/// and its power and brightness still turn without rewriting the scene. An
/// effect or color always lands: the scene lets go of the zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneSceneRef {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub id: SceneId,
    pub name: String,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub mutation_mode: SceneMutationMode,
}

/// Response for `GET /api/v1/scene/zones`.
pub type ZoneListResponse = ListResponse<ZoneSummary>;

/// One zone of the live scene as `GET /scene/zones` lists it: what a
/// remote control needs to show and drive the zone, without its layer
/// stack or layout. The list holds the zones `GET /scene` carries, in the
/// same order, display zones included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneSummary {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub id: ZoneId,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub role: ZoneRole,
    pub enabled: bool,
    pub brightness: f32,
    /// How many device segments the zone holds.
    pub member_count: usize,
    /// The zone's effect: its topmost effect layer that covers the whole
    /// zone, the layer status reports and control patches address, whether
    /// or not that layer is enabled. `None` when it has none, or when the
    /// effect catalog no longer knows that effect.
    #[serde(default)]
    pub effect: Option<ZoneEffectSummary>,
    /// The scene that owns the zone. Absent from daemons that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<ZoneSceneRef>,
}

/// A zone's effect, as its summary names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneEffectSummary {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub id: EffectId,
    pub name: String,
}

/// Where a screen's view comes from: the zone that places the screen and
/// the screen's membership in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneViewOf {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub zone: ZoneId,
    pub member: ZoneMemberId,
}

/// The zone-scoped layout on the wire — the same shape written by
/// `PUT .../layout` and read back on the zone resource. Compact by
/// design: member placements only, no computed LED data, and no
/// device-internal vocabulary (Spec 78 §5.1). Vec order is z-order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneLayoutResource {
    pub placements: Vec<MemberPlacement>,
}

/// One member's spatial placement inside its zone's layout.
///
/// Deliberately tolerant of unknown fields: this shape is dual-use
/// (request body and zone-resource read-back), and the response-side
/// client-tolerance convention wins for embedded resources. The
/// strict envelope around it still rejects unknown top-level fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct MemberPlacement {
    pub member: ZoneMemberId,
    /// Center on the canvas, normalized `[0.0, 1.0]`.
    pub position: NormalizedPosition,
    /// Dimensions, normalized relative to canvas size.
    pub size: NormalizedPosition,
    #[serde(default)]
    pub rotation: f32,
    #[serde(default = "default_placement_scale")]
    pub scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<Orientation>,
    pub topology: LedTopology,
    /// Physical outline supplied by the device. Layout edits preserve it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(read_only))]
    pub shape: Option<crate::spatial::ZoneShape>,
}

fn default_placement_scale() -> f32 {
    1.0
}

/// A zone membership's identity — wire-transparent, unique within its
/// zone, which is all its zone-scoped route needs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(transparent)]
pub struct ZoneMemberId(pub String);

impl std::fmt::Display for ZoneMemberId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One zone membership: a device segment's assignment, with its own
/// identity (Spec 78 §1.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ZoneMember {
    /// The resource identity for `DELETE .../members/{member}`; unique
    /// within the zone.
    pub id: ZoneMemberId,
    /// Backend device identifier (`"<backend>:<device_id>"`).
    pub device_id: String,
    /// The device segment this membership assigns. `None` for
    /// single-segment devices.
    #[serde(default)]
    pub segment: Option<String>,
    /// Human-readable name carried from the layout output.
    pub name: String,
}

/// `PATCH /scene` — scene-level fields only (Spec 78 §1.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ScenePatchRequest {
    /// Rename; rejected for the default scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub unassigned_behavior: Option<UnassignedBehavior>,
}

/// `POST /scene/clear` — the "stop" gesture (Spec 78 §1.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ClearSceneRequest {
    /// Clear one non-display zone's stack; omitted clears every non-display zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub zone: Option<ZoneId>,
}

/// `POST /scene/deactivate`: take a scene off, everywhere or in some zones.
/// Each zone goes back to the scene beneath.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DeactivateSceneRequest {
    /// The scene to take off, an id or a name, whether it is on top or
    /// beneath another. A zone it is not on in stays as it is. Omitted means
    /// the active scene, or with `zones` the scene each of them shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// The zones to take it off, each an id or an exact name. Omitted means
    /// everywhere it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zones: Option<Vec<String>>,
}

/// `POST /scene/zones` — create a zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CreateZoneRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub role: Option<ZoneRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// `PATCH /scene/zones/{zone}` — name and structural fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PatchZoneRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<ZoneAudio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f32>,
    /// Tri-state: missing leaves the color, `null` clears it, a value
    /// sets it.
    #[serde(
        default,
        deserialize_with = "tri_state",
        skip_serializing_if = "Option::is_none"
    )]
    #[allow(
        clippy::option_option,
        reason = "the double Option IS the tri-state wire pattern: missing = leave, null = clear, value = set"
    )]
    pub color: Option<Option<String>>,
    /// Move the zone to this position in the scene's zone order, clamped
    /// to the last slot. Zone order is Studio's tab order and the paint
    /// order of the scene preview projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

/// Decode a tri-state field: beside `#[serde(default)]`, a missing key
/// stays `None`, an explicit `null` is `Some(None)`, and a value is
/// `Some(Some(value))`.
#[allow(
    clippy::option_option,
    reason = "the double Option IS the tri-state wire pattern"
)]
pub(crate) fn tri_state<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// `PUT /scene/zones/{zone}/layout` — zone-scoped spatial override,
/// in the same compact shape the zone resource reads back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ZoneLayoutRequest {
    pub placements: Vec<MemberPlacement>,
}

/// `POST /scene/zones/{zone}/members` — assign device segments.
///
/// The request names a device and its segments; the response's zone
/// resource carries the minted membership ids (Spec 78 §1.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AssignMembersRequest {
    pub device_id: String,
    /// Segment names to assign; empty assigns the whole device on
    /// single-segment hardware.
    #[serde(default)]
    pub segments: Vec<String>,
}

/// `POST /scene/zones/{zone}/layers`: append a layer to the stack.
///
/// The server mints the layer id (Spec 78 §1.4); the response's zone
/// resource carries it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CreateLayerRequest {
    pub source: LayerSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<LayerTransform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<LayerAdjust>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bindings: Option<Vec<LayerBinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// The zone's outputs the layer applies to, by member id. Omitted, the
    /// layer applies to the whole zone. Every id must be a current member
    /// of the zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<LayerScope>,
}

/// `PUT /scene/zones/{zone}/layers/{layer}`: whole-layer replace.
///
/// Replacement is creation: every successful `PUT` mints a fresh layer
/// id, same effect or not (Spec 78 §1.4). The request shape is the
/// creation shape, except that an omitted `scope` keeps the replaced
/// layer's; the path names the layer being replaced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReplaceLayerRequest {
    pub source: LayerSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<LayerTransform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<LayerAdjust>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bindings: Option<Vec<LayerBinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Tri-state: missing keeps the replaced layer's scope, `null` applies
    /// the replacement to the whole zone, a value sets it.
    ///
    /// Missing keeps the scope so a client that predates the field, and
    /// replaces a layer by sending back the fields it knows, cannot widen
    /// a scoped layer. Ids the replaced layer's scope already held are
    /// accepted even when their output has left the zone; any other id
    /// must be a current member.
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

impl From<ReplaceLayerRequest> for CreateLayerRequest {
    /// The layer the replacement describes when nothing is replaced: a
    /// scope the request does not set is no scope.
    fn from(request: ReplaceLayerRequest) -> Self {
        Self {
            source: request.source,
            name: request.name,
            blend: request.blend,
            opacity: request.opacity,
            transform: request.transform,
            adjust: request.adjust,
            bindings: request.bindings,
            enabled: request.enabled,
            scope: request.scope.flatten(),
        }
    }
}

/// `PATCH /scene/zones/{zone}/layers/order` — reorder the stack.
///
/// `order` names every layer in the zone exactly once, bottom to top;
/// anything else is a validation error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReorderLayersRequest {
    pub order: Vec<SceneLayerId>,
}

/// The one control-patch shape, used verbatim at every scope: layer
/// controls, display face controls, control-surface values
/// (Spec 78 §5.7).
///
/// `clear_bindings` is meaningful only where bindings exist (layers);
/// other scopes reject a non-empty list with a validation error. A
/// patch naming a control key with an active input binding is rejected
/// 409 `control_bound` unless the same request clears that binding —
/// removal and the accompanying values land in one atomic commit
/// (Spec 78 §1.6).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PatchControlsRequest {
    #[serde(default)]
    pub values: BTreeMap<String, ControlValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clear_bindings: Vec<String>,
}

/// The closed transition vocabulary (Spec 78 §2.3).
///
/// Grows when the engine does; the request field does not accept
/// aspirational values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransitionType {
    /// Immediate switch — the only transition the engine performs.
    #[default]
    Cut,
}

/// `POST /effects/{id}/apply` — the sugar request (Spec 78 §2.3).
///
/// Replaces the target zone's layer stack with a single new layer
/// running this effect; a projection of the same `SceneMutation` a
/// layer-stack replacement performs, never a second code path.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ApplyEffectRequest {
    /// A specific zone never resumes globally paused output. Omit to start
    /// playback on the primary zone, creating it when the scene has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub zone: Option<ZoneId>,
    /// Zone brightness, from 0 to 1. Omit to preserve its current brightness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(minimum = 0, maximum = 1))]
    pub brightness: Option<f32>,
    /// Set false to prepare the new effect with this zone switched off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<BTreeMap<String, ControlValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<PresetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionType>,
}

/// One post-commit side-effect outcome (Spec 78 §2.3, §3.2): the
/// commit stands, the outcome says whether the side effect landed,
/// and a failure carries its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SideEffectOutcome {
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl SideEffectOutcome {
    /// The side effect landed.
    #[must_use]
    pub fn applied() -> Self {
        Self {
            applied: true,
            message: None,
        }
    }

    /// The side effect failed after the commit; the reason rides in
    /// the 200.
    #[must_use]
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            applied: false,
            message: Some(message.into()),
        }
    }
}

/// `POST /effects/{id}/apply` — the sugar response: the updated zone
/// resource carrying the new layer's id, and the applied transition.
///
/// Post-commit side-effect failures (power wake) are reported inside a
/// 200 per Spec 78 §2.3; repair goes through the side effect's own
/// route (`PATCH /output`), never a blind re-apply, because apply
/// mints a fresh layer id and is deliberately not idempotent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ApplyEffectResponse {
    pub zone: ZoneResource,
    pub transition: TransitionType,
    /// The post-commit power-wake outcome.
    pub output: SideEffectOutcome,
}

/// One output's complete authored state for reversible membership edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MemberState {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub zone_id: ZoneId,
    pub output: crate::spatial::Output,
    /// Position in the owning zone's ordered output list.
    pub index: usize,
}

/// An atomic add, move, placement change, or removal of one output.
///
/// Preconditions compare membership identity and public placement fields.
/// The response replaces both sides with complete authoritative snapshots,
/// preserving fields absent from the scene document for later restoration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MemberEdit {
    pub before: Option<MemberState>,
    pub after: Option<MemberState>,
}

/// A layer's place in a scene: the zone that owns it and its position in
/// that zone's bottom-to-top stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LayerSlot {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub zone_id: ZoneId,
    pub index: usize,
}

/// One scoped layer a membership edit carried with its outputs, or
/// narrowed because some of them left.
///
/// `from.index` is the layer's position before the edit and `to.index`
/// its position after it. A layer whose outputs all moved changes zone
/// and keeps its scope; a layer that lost only some of them keeps its
/// zone and loses those ids. [`Self::reversed`] is the record that undoes
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LayerMove {
    pub layer_id: SceneLayerId,
    pub from: LayerSlot,
    pub to: LayerSlot,
    pub scope_before: LayerScope,
    pub scope_after: LayerScope,
}

impl LayerMove {
    /// The move that puts the layer back where this one found it.
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self {
            layer_id: self.layer_id,
            from: self.to,
            to: self.from,
            scope_before: self.scope_after.clone(),
            scope_after: self.scope_before.clone(),
        }
    }
}

/// `POST /scene/members/edit`: one revision-fenced membership transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct EditMembersRequest {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub scene_id: SceneId,
    #[serde(default)]
    pub changes: Vec<MemberEdit>,
    /// Resolve a forward assignment from canonical device layout metadata.
    /// Mutually exclusive with explicit changes, which replay saved receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<MemberAssignmentTarget>,
    /// The scoped layers to move with the outputs, replayed from a
    /// receipt's `layer_moves` beside its `changes`.
    ///
    /// Omitted, the daemon decides which scoped layers follow the moved
    /// outputs. Present, exactly these moves are applied and nothing else
    /// is carried, so replaying a receipt's reversed moves restores each
    /// layer's zone, stack position, and scope. A move that does not follow
    /// an output these `changes` move between zones is refused. Only valid
    /// with explicit `changes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_moves: Option<Vec<LayerMove>>,
}

/// Device segments to assign using daemon-owned layout construction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MemberAssignmentTarget {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub zone_id: ZoneId,
    pub device_id: String,
    /// Empty selects every light segment, including all attachment instances.
    /// A screen is placed only by naming its segment.
    #[serde(default)]
    pub segments: Vec<String>,
    /// Optional seeded geometry for newly minted outputs, keyed by segment.
    #[serde(default)]
    pub placements: Vec<MemberPlacementHint>,
}

/// Placement-only seed; device binding and topology remain daemon-owned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MemberPlacementHint {
    #[serde(default)]
    pub segment: Option<String>,
    pub position: NormalizedPosition,
    pub size: NormalizedPosition,
    #[serde(default)]
    pub rotation: f32,
    #[serde(default = "default_placement_scale")]
    pub scale: f32,
    #[serde(default)]
    pub orientation: Option<Orientation>,
}

/// Committed scene and reversible, canonical membership changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct EditMembersResponse {
    pub document: SceneDocument,
    pub changes: Vec<MemberEdit>,
    /// Every scoped layer the edit moved or narrowed, in the order a
    /// replay applies them.
    #[serde(default)]
    pub layer_moves: Vec<LayerMove>,
}
