//! The live scene tree's domain services (Spec 78 §1).
//!
//! `/scene` is a view of one thing — the active scene — so everything
//! here reads or mutates the live tree and nothing takes a scene id.
//! The projection turns the engine's `Scene`/`Zone` into the wire
//! vocabulary (`SceneDocument`, `ZoneResource`, `ZoneMember`), and the
//! services below cover the mutations the pre-existing zone and layer
//! services do not: the combined scene patch, the clear gesture, the
//! device-and-segment member assignment, and whole-layer replacement,
//! which mints a fresh id rather than writing in place (§1.4).
//!
//! One wire version governs the tree: the commit generation
//! ([`SceneCommit::revision`](super::commit::SceneCommit::revision)),
//! served with its run as an epoch-qualified `ETag` ([`SceneFence`]) and
//! checked by [`check_scene_fence`]. The
//! per-subresource counters the engine keeps (`zones_revision`,
//! `layers_version`, `controls_version`) stay internal bookkeeping and
//! never reach this surface.

use std::collections::HashMap;

use hypercolor_types::api::scene::{
    AssignMembersRequest, MemberPlacement, SceneDocument, SceneFence, ZoneEffectSummary,
    ZoneLayoutResource, ZoneMember, ZoneMemberId, ZoneResource, ZoneSceneRef, ZoneSummary,
    ZoneViewOf,
};
use hypercolor_types::control::ControlValue;
use hypercolor_types::layer::{LayerScope, LayerSource, SceneLayer, SceneLayerId};
use hypercolor_types::scene::{
    Scene, SceneId, UnassignedBehavior, Zone, ZoneId, ZoneRecord, ZoneRole,
};
use hypercolor_types::spatial::{Output, SpatialLayout};

use hypercolor_core::scene::SceneManager;
use hypercolor_core::scene::screens::ScreenView;
use hypercolor_core::scene::{LayerMutationError, OutputPlacement, first_lighting_effect};

use crate::domain::commit::SceneCommit;
use crate::domain::context::SceneContext;
use crate::domain::effect::EffectContext;
use crate::domain::layout::LayoutContext;
use crate::domain::output::OutputContext;
use crate::domain::scene::{LayoutSceneReceipt, SceneMutation, scene_locked};
use crate::domain::screen;
use crate::domain::{DomainError, DomainErrorDetails, MutationContext, ResourceKind};
use crate::scene_transactions::LayoutUpdateGuard;

mod member_edits;
pub use member_edits::edit_members;

/// Live scene-tree authority shared by REST and MCP adapters.
#[derive(Clone)]
pub struct SceneTreeContext {
    scene: SceneContext,
    effects: EffectContext,
    layout: LayoutContext,
    output: OutputContext,
}

impl SceneTreeContext {
    pub(crate) fn new(
        scene: SceneContext,
        effects: EffectContext,
        layout: LayoutContext,
        output: OutputContext,
    ) -> Self {
        Self {
            scene,
            effects,
            layout,
            output,
        }
    }
}

// ── Projection ───────────────────────────────────────────────────────────

/// Read the live tree as the `GET /scene` document.
///
/// An active scene always exists (Spec 78 §1.1), so the only failure
/// this can report is an engine that lost its default scene, which the
/// invariant forbids. The document and its `revision` are projected
/// under one scene read lock, so the revision always names the commit
/// that produced exactly these contents.
///
/// # Errors
///
/// [`DomainError::NotFound`] when no scene is active, which the
/// always-a-default invariant makes unreachable in practice.
pub async fn read_document(ctx: &SceneTreeContext) -> Result<SceneDocument, DomainError> {
    let run_epoch = ctx.scene.run_epoch();
    ctx.scene
        .read_with_revision(|manager, revision| {
            LiveTree::of(manager).map(|tree| tree.document(revision, run_epoch))
        })
        .await
}

/// Read one zone of the live tree with the revision it stands at, both
/// taken under one scene read lock.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown zone or a missing active
/// scene.
pub async fn read_zone(
    ctx: &SceneTreeContext,
    zone_id: ZoneId,
) -> Result<(ZoneResource, u64), DomainError> {
    ctx.scene
        .read_with_revision(|manager, revision| {
            let scene = manager
                .active_scene()
                .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))?;
            scene
                .zones
                .iter()
                .find(|zone| zone.id == zone_id)
                .map(|zone| zone_resource(zone, zone_scene(manager, zone)))
                .or_else(|| {
                    let device_id = manager.screen_of_view(&scene.id, zone_id)?;
                    let view = manager.screen_view(&scene.id, device_id)?;
                    Some(view_resource(manager, &view))
                })
                .map(|zone| (zone, revision))
                .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))
        })
        .await
}

/// Summarize every zone of the live tree, with the revision they stand at.
///
/// The zones are the ones `GET /scene` carries, in the same order: the
/// scene's own zones, then one view per screen the scene stores no
/// display zone for. Each zone's effect is its effect layer, the one
/// status reads and control patches address, named from the catalog; an
/// effect the catalog no longer knows is left out rather than named with
/// a guess.
///
/// # Errors
///
/// [`DomainError::NotFound`] when no scene is active, which the
/// always-a-default invariant makes unreachable in practice.
pub async fn list_zones(ctx: &SceneTreeContext) -> Result<(Vec<ZoneSummary>, u64), DomainError> {
    let (rows, revision) = ctx
        .scene
        .read_with_revision(|manager, revision| {
            let scene = manager
                .active_scene()
                .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))?;
            let views = manager.screen_views(&scene.id);
            let rows = scene
                .zones
                .iter()
                .chain(views.iter().map(|view| &view.zone))
                .map(|zone| {
                    (
                        zone_summary(zone, zone_scene(manager, zone)),
                        zone.effect_layer().and_then(SceneLayer::effect_id),
                    )
                })
                .collect::<Vec<_>>();
            Ok::<_, DomainError>((rows, revision))
        })
        .await?;

    let mut summaries = Vec::with_capacity(rows.len());
    for (mut summary, effect_id) in rows {
        if let Some(effect_id) = effect_id {
            summary.effect =
                ctx.effects
                    .metadata(effect_id)
                    .await
                    .map(|metadata| ZoneEffectSummary {
                        id: effect_id,
                        name: metadata.name,
                    });
        }
        summaries.push(summary);
    }
    Ok((summaries, revision))
}

/// One zone's summary row, before its effect is named.
fn zone_summary(zone: &Zone, scene: Option<ZoneSceneRef>) -> ZoneSummary {
    ZoneSummary {
        id: zone.id,
        name: zone.name.clone(),
        color: zone.color.clone(),
        role: zone.role,
        enabled: zone.enabled,
        brightness: zone.brightness,
        member_count: zone.layout.zones.len(),
        effect: None,
        scene,
    }
}

/// The live scene as a manager holds it, ready for the revision its commit
/// gets: what a read of the tree and every tree mutation answer with.
#[derive(Debug)]
pub struct LiveTree {
    scene: Scene,
    zones: Vec<ZoneResource>,
}

impl LiveTree {
    /// Read the live scene: its own zones, each naming the scene that owns
    /// it, then one `Display` view per connected screen it stores no display
    /// zone for, so a screen stays listed whether or not it has layers.
    ///
    /// # Errors
    ///
    /// [`DomainError::NotFound`] when no scene is active.
    pub fn of(manager: &SceneManager) -> Result<Self, DomainError> {
        let scene = manager
            .active_scene()
            .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))?;
        let mut zones = scene
            .zones
            .iter()
            .map(|zone| zone_resource(zone, zone_scene(manager, zone)))
            .collect::<Vec<_>>();
        zones.extend(
            manager
                .screen_views(&scene.id)
                .iter()
                .map(|view| view_resource(manager, view)),
        );
        Ok(Self {
            scene: scene.clone(),
            zones,
        })
    }

    /// The wire document, at the revision of the commit that installed it.
    #[must_use]
    pub fn document(self, revision: u64, run_epoch: &str) -> SceneDocument {
        document_of(&self.scene, self.zones, revision, run_epoch)
    }
}

/// Project a stored scene plus the commit generation it stands at, and the
/// run that generation belongs to, onto the wire document.
#[must_use]
pub fn scene_document(scene: &Scene, revision: u64, run_epoch: &str) -> SceneDocument {
    let zones = scene
        .zones
        .iter()
        .map(|zone| zone_resource(zone, Some(scene_ref(scene))))
        .collect();
    document_of(scene, zones, revision, run_epoch)
}

fn document_of(
    scene: &Scene,
    zones: Vec<ZoneResource>,
    revision: u64,
    run_epoch: &str,
) -> SceneDocument {
    SceneDocument {
        id: scene.id,
        name: scene.name.clone(),
        description: scene.description.clone(),
        kind: scene.kind,
        is_default: scene.id.is_default(),
        unassigned_behavior: scene.unassigned_behavior.clone(),
        layout_id: scene.layout_id.clone(),
        activation_brightness: scene.activation_brightness,
        transition: scene.transition.clone(),
        priority: scene.priority,
        enabled: scene.enabled,
        metadata: scene.metadata.clone(),
        mutation_mode: scene.mutation_mode,
        revision,
        run_epoch: run_epoch.to_owned(),
        zones,
    }
}

/// A scene as the zones that show it name it.
fn scene_ref(scene: &Scene) -> ZoneSceneRef {
    ZoneSceneRef {
        id: scene.id,
        name: scene.name.clone(),
        mutation_mode: scene.mutation_mode,
    }
}

/// The scene a zone of the live scene shows: the one that owns the zone, or
/// for a screen the one that says what it shows.
pub(crate) fn zone_scene(manager: &SceneManager, zone: &Zone) -> Option<ZoneSceneRef> {
    let owner = match &zone.display_target {
        Some(target) => manager.screen_owner(target.device_id),
        None => manager.zone_owner(zone.id),
    };
    owner.and_then(|id| manager.get(&id)).map(scene_ref)
}

/// Project one zone, and the scene it shows, onto the wire resource.
///
/// The layer stack is the authored stack read by the renderer, so a
/// client patches the id the daemon actually addresses.
#[must_use]
pub fn zone_resource(zone: &Zone, scene: Option<ZoneSceneRef>) -> ZoneResource {
    ZoneResource {
        audio: zone.audio,
        id: zone.id,
        name: zone.name.clone(),
        description: zone.description.clone(),
        role: zone.role,
        enabled: zone.enabled,
        brightness: zone.brightness,
        color: zone.color.clone(),
        display_target: zone.display_target.clone(),
        members: zone.layout.zones.iter().map(zone_member).collect(),
        layout: zone_layout_resource(zone),
        layers: zone.layers.clone(),
        view_of: None,
        scene,
    }
}

/// Project a screen's view, or its stored display zone, onto the wire
/// resource. `owner` is the zone that places the screen and the screen's
/// output in it, which a view names in `view_of`.
#[must_use]
pub fn screen_zone_resource(
    zone: &Zone,
    owner: Option<&(ZoneId, String)>,
    scene: Option<ZoneSceneRef>,
) -> ZoneResource {
    ZoneResource {
        view_of: owner.map(|(zone, member)| ZoneViewOf {
            zone: *zone,
            member: ZoneMemberId(member.clone()),
        }),
        ..zone_resource(zone, scene)
    }
}

fn view_resource(manager: &SceneManager, view: &ScreenView) -> ZoneResource {
    let scene = zone_scene(manager, &view.zone);
    screen_zone_resource(&view.zone, view.owner.as_ref(), scene)
}

fn zone_member(output: &Output) -> ZoneMember {
    ZoneMember {
        id: ZoneMemberId(output.id.clone()),
        device_id: output.device_id.clone(),
        segment: output.zone_name.clone(),
        name: output.name.clone(),
    }
}

fn member_placement(output: &Output) -> MemberPlacement {
    MemberPlacement {
        member: ZoneMemberId(output.id.clone()),
        position: output.position,
        size: output.size,
        rotation: output.rotation,
        scale: output.scale,
        orientation: output.orientation,
        topology: output.topology.clone(),
        shape: output.shape.clone(),
    }
}

/// A zone with no members overrides nothing, so it reads back as
/// `None` rather than an empty placement list.
fn zone_layout_resource(zone: &Zone) -> Option<ZoneLayoutResource> {
    if zone.layout.zones.is_empty() {
        return None;
    }
    Some(ZoneLayoutResource {
        placements: zone.layout.zones.iter().map(member_placement).collect(),
    })
}

// ── Concurrency ──────────────────────────────────────────────────────────

/// Refuse a mutation whose caller last saw a different tree.
///
/// The fence is the commit generation qualified by the daemon run that
/// minted it, so one value covers every structural write anywhere in
/// the tree (Spec 78 §1.6) and a fence from another run is stale however
/// its revision compares. A bare fence (no run) checks the revision
/// alone. The check runs here, against the commit candidate, for every
/// adapter alike. A control write passes `None`: value writes are
/// unguarded by contract, fenced instead by layer identity.
///
/// # Errors
///
/// [`DomainError::PreconditionFailed`] carrying the current fence.
pub fn check_scene_fence(
    mutation: &SceneMutation,
    fence: Option<&SceneFence>,
) -> Result<(), DomainError> {
    let Some(fence) = fence else {
        return Ok(());
    };
    let current = mutation.base_revision();
    let run_epoch = mutation.run_epoch();
    let same_run = fence
        .run_epoch
        .as_deref()
        .is_none_or(|epoch| epoch == run_epoch);
    if same_run && fence.revision == current {
        return Ok(());
    }
    Err(DomainError::PreconditionFailed {
        resource: ResourceKind::Scene,
        expected: fence.revision,
        current,
        expected_epoch: fence.run_epoch.as_deref().map(std::sync::Arc::from),
        current_epoch: Some(std::sync::Arc::from(run_epoch)),
    })
}

// ── Commands ─────────────────────────────────────────────────────────────

/// Patch the live scene's own fields (Spec 78 §1.2).
#[derive(Debug, Clone, Default)]
pub struct PatchScene {
    /// Rename; refused for the auto-managed default scene.
    pub name: Option<String>,
    /// What unclaimed outputs should render.
    pub unassigned_behavior: Option<UnassignedBehavior>,
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

/// Stop the lighting of one non-display zone or every non-display zone.
///
/// A layer stays only when every output its scope names is a screen the
/// zone currently holds; anything else is lighting and is removed.
#[derive(Debug, Clone, Default)]
pub struct ClearScene {
    /// Which non-display zone to clear; `None` clears every non-display zone.
    pub zone: Option<ZoneId>,
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

/// Assign one device's segments to a zone (Spec 78 §1.2).
#[derive(Debug, Clone)]
pub struct AssignMembers {
    /// Which zone receives the segments.
    pub zone_id: ZoneId,
    /// The device and segments to assign.
    pub request: AssignMembersRequest,
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

/// What a layer replacement does with the scope of the layer it replaces.
///
/// A client that predates layer scope replaces a layer by sending back the
/// fields it knows, so saying nothing has to mean "leave the scope alone":
/// the default keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LayerScopeEdit {
    /// Carry the replaced layer's scope over unchanged.
    #[default]
    Keep,
    /// Apply the replacement to the whole zone.
    Clear,
    /// Limit the replacement to these outputs. Ids the replaced layer's
    /// scope did not hold must be current outputs of the zone.
    Set(LayerScope),
}

/// Replace one layer, minting a fresh identity (Spec 78 §1.4).
#[derive(Debug, Clone)]
pub struct ReplaceLayer {
    /// Which zone owns the stack.
    pub zone_id: ZoneId,
    /// Which layer is being replaced.
    pub layer_id: SceneLayerId,
    /// The replacement, already validated and carrying its new id. Its
    /// own `scope` is ignored in favor of [`Self::scope`].
    pub layer: SceneLayer,
    /// What becomes of the replaced layer's scope.
    pub scope: LayerScopeEdit,
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

/// Write control values and drop named bindings on one layer
/// (Spec 78 §1.6).
#[derive(Debug, Clone)]
pub struct PatchLayerControls {
    /// Which zone owns the layer.
    pub zone_id: ZoneId,
    /// Which layer to patch.
    pub layer_id: SceneLayerId,
    /// The values to write.
    pub values: HashMap<String, ControlValue>,
    /// Bindings to remove in the same commit.
    pub clear_bindings: Vec<String>,
    /// The scene fence an adapter resolved names against, when it did so.
    pub fence: Option<SceneFence>,
}

/// What a tree mutation reports back.
#[derive(Debug)]
pub struct TreeWritten {
    /// The live document as it now stands.
    pub document: SceneDocument,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// What a zone-scoped mutation reports back.
#[derive(Debug)]
pub struct ZoneWritten {
    /// The zone as it now stands.
    pub zone: ZoneResource,
    /// The scene revision after the mutation.
    pub revision: u64,
    /// The commit receipt.
    pub commit: SceneCommit,
}

// ── Services ─────────────────────────────────────────────────────────────

/// Patch the live scene's name and unassigned-output policy.
///
/// Both fields land in one commit, so a caller that changes both reads
/// one revision back rather than racing its own two writes.
///
/// # Errors
///
/// [`DomainError::Validation`] for a blank name, a rename of the default
/// scene, or a fallback the rig has no zone for,
/// [`DomainError::Conflict`] when the active scene is locked against a
/// rename, or the scene that owns the primary zone against a new policy,
/// [`DomainError::PreconditionFailed`] for a stale
/// revision, and the commit path's own refusals.
pub async fn patch_scene(
    ctx: &SceneTreeContext,
    command: PatchScene,
) -> Result<TreeWritten, DomainError> {
    if let Some(name) = &command.name
        && name.trim().is_empty()
    {
        return Err(DomainError::validation_field(
            "name",
            "scene name must not be empty",
        ));
    }

    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, command.fence.as_ref())?;
    let scene_id = mutation.live_scene_id()?;

    if let Some(name) = command.name {
        if scene_id.is_default() {
            return Err(DomainError::validation_field(
                "name",
                "the default scene cannot be renamed",
            ));
        }
        // The name is the active scene's own, so this edits the stored scene
        // and not the live one, which other scenes have zones in.
        let mut scene = mutation
            .scenes()
            .get(&scene_id)
            .cloned()
            .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, scene_id))?;
        if scene.blocks_runtime_mutation() {
            return Err(scene_locked(&scene, "renaming it"));
        }
        scene.name = name;
        mutation.update_scene(scene)?;
    }

    if let Some(behavior) = command.unassigned_behavior {
        mutation.editable_rig("changing what unassigned outputs do")?;
        mutation
            .set_unassigned_behavior(scene_id, behavior)
            .map_err(|_| {
                DomainError::validation_field(
                    "unassigned_behavior",
                    "the fallback must be a lighting zone of this rig",
                )
            })?;
    }

    // The commit installs exactly this candidate, so the reply is the
    // state this write produced at the revision it produced, whatever
    // commits after it.
    let committed = LiveTree::of(mutation.scenes())?;
    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;
    Ok(TreeWritten {
        document: committed.document(commit.revision(), ctx.scene.run_epoch()),
        commit,
    })
}

/// Stop one non-display zone's lighting, or every non-display zone's.
///
/// Every layer goes except those whose scope names only screens the zone
/// currently holds: a face is not lighting, and it survives the stop
/// gesture the way a display zone's does. A scope that also names an LED
/// output, or an output that has left the zone, is lighting; so a face
/// whose screen has been unassigned is removed with the rest. Clearing
/// every non-display zone also quiesces output. Clearing
/// one zone leaves the rest rendering and therefore leaves output alone.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown zone,
/// [`DomainError::PreconditionFailed`] for a stale revision, and the
/// commit path's own refusals.
pub async fn clear_scene(
    ctx: &SceneTreeContext,
    command: ClearScene,
) -> Result<TreeWritten, DomainError> {
    let effect_refs = if command.zone.is_none() {
        super::effect::effect_ref_index(&ctx.effects).await
    } else {
        HashMap::new()
    };
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, command.fence.as_ref())?;

    let targets: Vec<ZoneId> = match command.zone {
        Some(zone_id) => {
            let scene = active_scene(&mutation)?;
            let role = scene
                .zones
                .iter()
                .find(|zone| zone.id == zone_id)
                .map(|zone| zone.role)
                .or_else(|| screen::view_target(&mutation, zone_id).map(|_| ZoneRole::Display))
                .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))?;
            if role == ZoneRole::Display {
                return Err(DomainError::validation(
                    "display zones carry a face, which is cleared through \
                     DELETE /displays/{id}/face",
                ));
            }
            vec![zone_id]
        }
        None => active_scene(&mutation)?
            .zones
            .iter()
            .filter(|zone| zone.role != ZoneRole::Display)
            .map(|zone| zone.id)
            .collect(),
    };

    let stopped_effects = if command.zone.is_none() {
        active_scene(&mutation)?
            .zones
            .iter()
            .filter(|zone| zone.role != ZoneRole::Display)
            .filter_map(|zone| {
                first_lighting_effect(zone)
                    .and_then(|effect_id| effect_refs.get(&effect_id).cloned())
                    .map(|effect| (zone.id, effect))
            })
            .collect::<HashMap<_, _>>()
    } else {
        HashMap::new()
    };

    for zone_id in &targets {
        mutation.editable_zone(*zone_id, "clearing its zone")?;
    }
    for zone_id in targets {
        mutation.clear_zone_effect(
            zone_id,
            stopped_effects.get(&zone_id).cloned(),
            hypercolor_types::event::EffectStopReason::Stopped,
        );
    }

    let committed = LiveTree::of(mutation.scenes())?;
    let commit = ctx.scene.commit(mutation).await?;
    if command.zone.is_none() {
        ctx.output.quiesce_after_effect_stop().await;
    }
    ctx.scene.save_runtime_session().await;

    Ok(TreeWritten {
        document: committed.document(commit.revision(), ctx.scene.run_epoch()),
        commit,
    })
}

/// Replace one layer with a freshly identified one.
///
/// Replacement is creation (Spec 78 §1.4): the old layer is removed and
/// the new one takes its slot, so the caller's next control patch either
/// names the id this returns or 404s.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown zone or layer,
/// [`DomainError::Validation`] for an invalid layer payload or a scope
/// that newly names an output the zone does not hold,
/// [`DomainError::PreconditionFailed`] for a stale revision.
pub async fn replace_layer(
    ctx: &SceneTreeContext,
    mut command: ReplaceLayer,
) -> Result<ZoneWritten, DomainError> {
    let _effect_admission = ctx
        .effects
        .admit_layer_sources(std::iter::once(&mut command.layer.source))
        .await?;
    let media_admission = ctx.scene.media_admission_for_layer(&command.layer).await;
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, command.fence.as_ref())?;
    let scene_id = mutation.editable_zone(command.zone_id, "replacing a layer")?;
    if let Some(view) = screen::view_target(&mutation, command.zone_id) {
        // A view's target is fixed: the replacement stays on this screen
        // whatever the request says about scope.
        view.replace_layer(&mut mutation, command.layer_id, command.layer)?;
        if let Some(media_admission) = media_admission {
            media_admission.admit(mutation.live_scene()?)?;
        }
        return finish_view_mutation(ctx, mutation, view).await;
    }
    ensure_live_layer_stack_mutable(&mutation, command.zone_id)?;

    let replaced_scope = mutation
        .scenes()
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == command.zone_id))
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, command.zone_id))?
        .layers
        .iter()
        .find(|layer| layer.id == command.layer_id)
        .ok_or_else(|| DomainError::not_found(ResourceKind::Layer, command.layer_id))?
        .scope
        .clone();
    command.layer.scope = match command.scope {
        LayerScopeEdit::Keep => replaced_scope,
        LayerScopeEdit::Clear => None,
        LayerScopeEdit::Set(scope) => Some(scope),
    };

    let zone = mutation
        .replace_layer(scene_id, command.zone_id, command.layer_id, command.layer)
        .map_err(|error| layer_error(error, command.zone_id, Some(command.layer_id)))?;
    if let Some(media_admission) = media_admission {
        media_admission.admit(mutation.live_scene()?)?;
    }

    finish_layer_mutation(ctx, mutation, zone).await
}

/// Write control values and drop named bindings on one layer.
///
/// The REST contract stays unguarded: a patch addressing a replaced layer
/// 404s rather than landing on the newer effect. Name-resolving adapters may
/// carry the revision of their selector snapshot to keep resolution and
/// mutation atomic (Spec 78 §1.6).
///
/// # Errors
///
/// [`DomainError::ControlBound`] when a written key keeps a binding the
/// request does not clear, [`DomainError::NotFound`] for an unknown zone
/// or layer.
pub async fn patch_layer_controls(
    ctx: &SceneTreeContext,
    command: PatchLayerControls,
    meta: MutationContext,
) -> Result<ZoneWritten, DomainError> {
    if command.values.is_empty() && command.clear_bindings.is_empty() {
        return Err(DomainError::validation(
            "a control patch must carry values, bindings to clear, or both",
        ));
    }

    loop {
        let mut mutation = ctx.scene.begin_mutation().await;
        check_scene_fence(&mutation, command.fence.as_ref())?;
        let scene_id = mutation.editable_zone(command.zone_id, "patching layer controls")?;
        // A patch through a screen's view lands on that screen's own copy
        // of the layer, in the zone that places the screen.
        let view = screen::view_target(&mutation, command.zone_id);
        let (zone_id, layer_id) = if let Some(view) = view {
            view.own_layer(
                &mut mutation,
                command.layer_id,
                hypercolor_types::event::LayerStackChangeKind::ControlsPatched,
            )?
        } else {
            ensure_live_layer_stack_mutable(&mutation, command.zone_id)?;
            (command.zone_id, command.layer_id)
        };
        let normalized =
            normalize_against_layer(ctx, &mutation, zone_id, layer_id, command.values.clone())
                .await?;
        let zone = mutation
            .patch_layer_controls_and_bindings(
                scene_id,
                zone_id,
                layer_id,
                normalized.values,
                &command.clear_bindings,
                None,
                meta.trigger.clone(),
                &normalized.previous,
            )
            .map_err(|error| layer_error(error, command.zone_id, Some(command.layer_id)))?;

        let finished = match view {
            Some(view) => finish_view_mutation(ctx, mutation, view).await,
            None => finish_layer_mutation(ctx, mutation, zone).await,
        };
        match finished {
            Err(error) if scene_commit_was_superseded(&error) => {}
            outcome => return outcome,
        }
    }
}

/// Assign a device's segments to a zone.
///
/// A segment the scene already holds is moved out of whatever zone owns
/// it; a segment the scene has never seen is minted from the connected
/// device through the same auto-layout factory discovery uses, so a
/// hand-assigned output is shaped exactly like a discovered one. The
/// segments move as one edit, so a layer scoped to all of them follows
/// them into the zone.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown zone, an unknown device, or
/// a segment neither the scene nor the device knows;
/// [`DomainError::PreconditionFailed`] for a stale revision. On a primary
/// zone that follows the active layout, also what
/// [`commit_membership`] refuses, with nothing committed.
pub async fn assign_members(
    ctx: &SceneTreeContext,
    command: AssignMembers,
) -> Result<ZoneWritten, DomainError> {
    let ctx = ctx.clone();
    membership_workflow(async move { assign_members_workflow(&ctx, command).await }).await
}

async fn assign_members_workflow(
    ctx: &SceneTreeContext,
    command: AssignMembers,
) -> Result<ZoneWritten, DomainError> {
    let minted = mint_missing_outputs(ctx, &command.request).await?;

    let layout_guard = ctx.layout.acquire_update_guard().await;
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, command.fence.as_ref())?;
    let scene_id = mutation.live_scene_id()?;
    ensure_live_zone_mutable(&mutation, command.zone_id)?;

    let scene = active_scene(&mutation)?;
    if !scene.zones.iter().any(|zone| zone.id == command.zone_id) {
        return Err(DomainError::not_found(ResourceKind::Zone, command.zone_id));
    }
    let follows_active_layout = followed_primary_zone(&mutation) == Some(command.zone_id);
    let minted = if follows_active_layout {
        rig_outputs(&ctx.layout.current(), &command.request.device_id, minted)
    } else {
        minted
    };
    let previous = mutation.scenes().zone_records().to_vec();
    let outputs = resolve_members(&scene, &command.request, minted)?;
    // The outputs this write brings into the zone. One the zone already
    // holds stays where it is, which is no change.
    let arriving: Vec<String> = outputs
        .iter()
        .filter(|output| {
            !scene.zones.iter().any(|zone| {
                zone.id == command.zone_id
                    && zone.layout.zones.iter().any(|held| held.id == output.id)
            })
        })
        .map(|output| output.id.clone())
        .collect();

    mutation
        .assign_outputs(
            scene_id,
            command.zone_id,
            outputs,
            OutputPlacement::Preserve,
        )
        .map_err(|_| DomainError::not_found(ResourceKind::Zone, command.zone_id))?;

    let zone = zone_in_candidate(&mutation, command.zone_id)?;
    // The arrivals as the zone now holds them, each at its index.
    let placed = zone
        .layout
        .zones
        .iter()
        .enumerate()
        .filter(|(_, output)| arriving.contains(&output.id))
        .map(|(index, output)| (index, output.clone()))
        .collect();
    commit_membership(
        ctx,
        layout_guard,
        mutation,
        &previous,
        zone,
        Vec::new(),
        placed,
    )
    .await
}

/// Drop one membership out of the zone that holds it.
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown zone or a membership that
/// zone does not hold, [`DomainError::PreconditionFailed`] for a stale
/// revision. On a primary zone that follows the active layout, also what
/// [`commit_membership`] refuses, with nothing committed.
pub async fn unassign_member(
    ctx: &SceneTreeContext,
    zone_id: ZoneId,
    member: &ZoneMemberId,
    fence: Option<SceneFence>,
) -> Result<ZoneWritten, DomainError> {
    let ctx = ctx.clone();
    let member = member.clone();
    membership_workflow(
        async move { unassign_member_workflow(&ctx, zone_id, &member, fence).await },
    )
    .await
}

async fn unassign_member_workflow(
    ctx: &SceneTreeContext,
    zone_id: ZoneId,
    member: &ZoneMemberId,
    fence: Option<SceneFence>,
) -> Result<ZoneWritten, DomainError> {
    let layout_guard = ctx.layout.acquire_update_guard().await;
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, fence.as_ref())?;
    let scene_id = mutation.live_scene_id()?;
    ensure_live_zone_mutable(&mutation, zone_id)?;

    let scene = active_scene(&mutation)?;
    let zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == zone_id)
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))?;
    if !zone.layout.zones.iter().any(|output| output.id == member.0) {
        return Err(DomainError::not_found(ResourceKind::Device, &member.0));
    }
    let previous = mutation.scenes().zone_records().to_vec();
    mutation
        .unassign_output(scene_id, &member.0)
        .map_err(|_| DomainError::not_found(ResourceKind::Device, &member.0))?;

    let zone = zone_in_candidate(&mutation, zone_id)?;
    let left = vec![member.0.clone()];
    commit_membership(
        ctx,
        layout_guard,
        mutation,
        &previous,
        zone,
        left,
        Vec::new(),
    )
    .await
}

/// Run a membership write to completion even when its caller goes away:
/// the layout store write and the scene commit it belongs to finish
/// together.
async fn membership_workflow(
    workflow: impl Future<Output = Result<ZoneWritten, DomainError>> + Send + 'static,
) -> Result<ZoneWritten, DomainError> {
    crate::audit_log::spawn_attributed(workflow)
        .await
        .map_err(|error| {
            DomainError::Internal(anyhow::anyhow!("membership workflow failed: {error}"))
        })?
}

/// Commit a write that changed which outputs `zone` holds, and answer with
/// the zone.
///
/// When `zone` is the primary zone and follows the active layout, the
/// outputs `placed` in it, each at its index, are written to that layout in
/// the same commit, and a screen that `left` it leaves the layout (see
/// [`LayoutContext::commit_member_edit_under_guard`], which keeps a light
/// that left in the rig). Any other zone keeps its members itself.
/// `previous` is the rig's zones as the write found them, and the guard was
/// taken before that read.
///
/// # Errors
///
/// The refusal of the scene commit, and on a zone that follows the active
/// layout a layout the write leaves invalid or a layout store that will
/// not persist, each with nothing committed.
async fn commit_membership(
    ctx: &SceneTreeContext,
    layout_guard: LayoutUpdateGuard,
    mut mutation: SceneMutation,
    previous: &[ZoneRecord],
    zone: Zone,
    left: Vec<String>,
    placed: Vec<(usize, Output)>,
) -> Result<ZoneWritten, DomainError> {
    let follows_active_layout = followed_primary_zone(&mutation) == Some(zone.id);
    let zone = mutation.settled_resource(zone);
    let commit = commit_member_changes(
        ctx,
        &layout_guard,
        mutation,
        previous,
        follows_active_layout.then_some((left, placed)),
    )
    .await?;
    // Connectivity convergence takes the guard itself.
    drop(layout_guard);
    ctx.scene.save_runtime_session().await;
    ctx.layout
        .sync_runtime_connectivity(ctx.scene.layout_runtime())
        .await;
    reconcile_member_exclusions(ctx, previous).await;
    Ok(ZoneWritten {
        zone,
        revision: commit.revision(),
        commit,
    })
}

/// Reposition a zone's members from the compact placement contract.
///
/// The request carries placements only; hardware bindings and LED
/// topology come from what the zone already stores, so a layout write
/// can never rebind a device (Spec 78 §1.2).
///
/// # Errors
///
/// [`DomainError::NotFound`] for an unknown zone,
/// [`DomainError::Validation`] when the placements are not exactly the
/// zone's current members, [`DomainError::PreconditionFailed`] for a
/// stale revision. On a primary zone that follows the active layout,
/// the layout store or publication failure that refused the save, with
/// the zone put back as it was.
pub async fn set_zone_layout(
    ctx: &SceneTreeContext,
    zone_id: ZoneId,
    placements: Vec<MemberPlacement>,
    fence: Option<SceneFence>,
) -> Result<ZoneWritten, DomainError> {
    // The zone write and the active-layout write it may imply finish
    // together even when the caller goes away between them.
    let ctx = ctx.clone();
    crate::audit_log::spawn_attributed(async move {
        set_zone_layout_workflow(&ctx, zone_id, placements, fence).await
    })
    .await
    .map_err(|error| {
        DomainError::Internal(anyhow::anyhow!("zone layout workflow failed: {error}"))
    })?
}

async fn set_zone_layout_workflow(
    ctx: &SceneTreeContext,
    zone_id: ZoneId,
    placements: Vec<MemberPlacement>,
    fence: Option<SceneFence>,
) -> Result<ZoneWritten, DomainError> {
    // Taken before the zone is read, so the active layout a following
    // primary zone mirrors cannot be replaced between its read and its
    // republication.
    let layout_guard = ctx.layout.acquire_update_guard().await;
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, fence.as_ref())?;
    let scene_id = mutation.live_scene_id()?;
    ensure_live_zone_mutable(&mutation, zone_id)?;

    let scene = active_scene(&mutation)?;
    let stored_zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == zone_id)
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))?;
    let follows_active_layout = followed_primary_zone(&mutation) == Some(zone_id);
    let previous_layout = stored_zone.layout.clone();
    let layout = layout_from_placements(&previous_layout, placements)?;
    let zone = mutation
        .set_zone_layout(scene_id, zone_id, layout)
        .map_err(|error| zone_layout_error(error, zone_id))?;
    let saved_layout = follows_active_layout.then(|| zone.layout.clone());

    let mut written = finish_zone_mutation(ctx, mutation, scene_id, zone).await?;
    let Some(saved_layout) = saved_layout else {
        return Ok(written);
    };

    let runtime = ctx.scene.layout_runtime();
    let mirrored = match ctx
        .layout
        .mirror_primary_zone_save_under_guard(
            &layout_guard,
            &previous_layout.zones,
            &saved_layout.zones,
            runtime,
        )
        .await
    {
        Ok(mirrored) => mirrored,
        Err(refusal) => {
            let error = undo_zone_layout_save(
                ctx,
                scene_id,
                zone_id,
                &saved_layout,
                previous_layout,
                refusal,
            )
            .await;
            return Err(error);
        }
    };
    if let Some((zone, revision)) = mirrored
        .scene_commit
        .as_ref()
        .and_then(|receipt| synced_zone(receipt, scene_id, &written.zone))
    {
        written.zone = zone;
        written.revision = revision;
    }
    drop(layout_guard);
    if mirrored.published {
        ctx.layout.converge_persisted_update(runtime).await;
    }
    Ok(written)
}

/// The followed primary zone as the layout publication's own scene commit
/// left it, with that commit's revision, both read from the receipt the
/// publication took under the write lock that admitted it.
///
/// The publication syncs the active layout back into the zone, so the
/// Save's reply is the zone after that sync. Other commits may land
/// between the zone write and the publication; the receipt is still the
/// publication's own, never inferred from the live revision.
fn synced_zone(
    receipt: &LayoutSceneReceipt,
    scene_id: SceneId,
    saved: &ZoneResource,
) -> Option<(ZoneResource, u64)> {
    if receipt.scene_id != Some(scene_id) {
        return None;
    }
    receipt
        .followed_zones
        .iter()
        .find(|zone| zone.id == saved.id)
        .map(|zone| (zone_resource(zone, saved.scene.clone()), receipt.revision))
}

/// Put back a zone's pre-save layout after the active layout refused the
/// save, which would otherwise revert at the next rebuild of the zone. A
/// zone something else rewrote since is left alone. Answers with the
/// refusal, or with an error naming both failures when the restore fails.
async fn undo_zone_layout_save(
    ctx: &SceneTreeContext,
    scene_id: SceneId,
    zone_id: ZoneId,
    saved: &SpatialLayout,
    previous: SpatialLayout,
    refusal: DomainError,
) -> DomainError {
    let restored = ctx
        .scene
        .commit_retrying(|mutation| {
            let still_saved = mutation
                .scenes()
                .zone_records()
                .iter()
                .any(|zone| zone.id == zone_id && zone.layout == *saved);
            if !still_saved {
                return Ok(None);
            }
            mutation
                .set_zone_layout(scene_id, zone_id, previous.clone())
                .map_err(|error| zone_layout_error(error, zone_id))?;
            Ok(Some(()))
        })
        .await;
    match restored {
        Ok(Some(_)) => {
            ctx.scene.save_runtime_session().await;
            refusal
        }
        Ok(None) => refusal,
        Err(error) => DomainError::Internal(anyhow::anyhow!(
            "the zone layout was saved but the active layout refused it ({refusal}); \
             restoring the zone failed: {error}"
        )),
    }
}

// ── Shared steps ─────────────────────────────────────────────────────────

async fn finish_zone_mutation(
    ctx: &SceneTreeContext,
    mut mutation: SceneMutation,
    _scene_id: SceneId,
    zone: Zone,
) -> Result<ZoneWritten, DomainError> {
    let zone = mutation.settled_resource(zone);
    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;
    Ok(ZoneWritten {
        zone,
        revision: commit.revision(),
        commit,
    })
}

async fn finish_layer_mutation(
    ctx: &SceneTreeContext,
    mut mutation: SceneMutation,
    zone: Zone,
) -> Result<ZoneWritten, DomainError> {
    let zone = mutation.settled_resource(zone);
    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;
    Ok(ZoneWritten {
        zone,
        revision: commit.revision(),
        commit,
    })
}

/// Commit a write addressed to a screen's view and answer with the view.
async fn finish_view_mutation(
    ctx: &SceneTreeContext,
    mutation: SceneMutation,
    view: screen::ViewTarget,
) -> Result<ZoneWritten, DomainError> {
    let zone = view_resource(mutation.scenes(), &view.view(&mutation)?);
    let commit = ctx.scene.commit(mutation).await?;
    ctx.scene.save_runtime_session().await;
    Ok(ZoneWritten {
        zone,
        revision: commit.revision(),
        commit,
    })
}

/// The rig's primary zone, when it follows the active layout: the zone
/// every realign rebuilds from that layout, so a write that should last
/// there has to reach the layout too.
fn followed_primary_zone(mutation: &SceneMutation) -> Option<ZoneId> {
    mutation
        .scenes()
        .followed_primary_zone()
        .map(|zone| zone.id)
}

fn active_scene(mutation: &SceneMutation) -> Result<Scene, DomainError> {
    mutation
        .scenes()
        .active_scene()
        .cloned()
        .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))
}

pub(crate) fn ensure_live_zone_mutable(
    mutation: &SceneMutation,
    zone_id: ZoneId,
) -> Result<(), DomainError> {
    let role = mutation
        .scenes()
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == zone_id))
        .map(|zone| zone.role)
        .or_else(|| screen::view_target(mutation, zone_id).map(|_| ZoneRole::Display))
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))?;
    if role == ZoneRole::Display {
        return Err(DomainError::validation(
            "display zones are managed through the display face API",
        ));
    }
    Ok(())
}

/// Ensure a live scene owns the addressed layer stack.
///
/// Display-zone structure stays exclusive to the display domain, but its
/// authored layers use the same live-tree contract as every other surface.
pub(crate) fn ensure_live_layer_stack_mutable(
    mutation: &SceneMutation,
    zone_id: ZoneId,
) -> Result<(), DomainError> {
    mutation
        .scenes()
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == zone_id))
        .map(|_| ())
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))
}

fn zone_in_candidate(mutation: &SceneMutation, zone_id: ZoneId) -> Result<Zone, DomainError> {
    mutation
        .scenes()
        .active_scene()
        .and_then(|scene| scene.zones.iter().find(|zone| zone.id == zone_id).cloned())
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))
}

/// Project a zone-layout refusal onto the canonical error set.
fn zone_layout_error(
    error: hypercolor_core::scene::ZoneMutationError,
    zone_id: ZoneId,
) -> DomainError {
    use hypercolor_core::scene::ZoneMutationError;
    match error {
        ZoneMutationError::SceneMissing => DomainError::not_found(ResourceKind::Scene, "active"),
        ZoneMutationError::ZoneMissing => DomainError::not_found(ResourceKind::Zone, zone_id),
        ZoneMutationError::OutputMissing => DomainError::not_found(ResourceKind::Device, "member"),
        ZoneMutationError::SnapshotLocked => {
            DomainError::conflict("Snapshot scene cannot be structurally edited")
        }
        ZoneMutationError::InvalidRole { .. } => {
            DomainError::conflict("Zone role does not support this mutation")
        }
        ZoneMutationError::LayoutOutputMismatch => DomainError::validation(
            "layout placements must name exactly the zone's current members, each once",
        ),
        ZoneMutationError::DuplicateName { name, holder } => {
            crate::domain::zone::duplicate_zone_name(&name, holder)
        }
    }
}

/// Project a layer-stack refusal onto the canonical error set.
pub(crate) fn layer_error(
    error: LayerMutationError,
    zone_id: ZoneId,
    layer_id: Option<SceneLayerId>,
) -> DomainError {
    match error {
        LayerMutationError::SceneMissing => DomainError::not_found(ResourceKind::Scene, "active"),
        LayerMutationError::ZoneMissing => DomainError::not_found(ResourceKind::Zone, zone_id),
        LayerMutationError::LayerMissing { layer_id } => {
            DomainError::not_found(ResourceKind::Layer, layer_id)
        }
        LayerMutationError::DuplicateLayer { layer_id } => {
            DomainError::validation(format!("Layer already exists: {layer_id}"))
        }
        // The engine's per-zone layer counter, not a scene fence: labelled
        // as the zone's so it never serves as the scene's `ETag`.
        LayerMutationError::Stale { expected, current } => DomainError::PreconditionFailed {
            resource: ResourceKind::Zone,
            expected,
            current,
            expected_epoch: None,
            current_epoch: None,
        },
        LayerMutationError::InvalidLayer { errors } => DomainError::validation_details(
            "Layer payload is invalid",
            DomainErrorDetails::Errors { errors },
        ),
        LayerMutationError::InvalidIndex { index, len } => DomainError::validation(format!(
            "Layer index {index} is out of range for stack length {len}"
        )),
        LayerMutationError::InvalidOrder => DomainError::validation(
            "order must name every layer in the zone exactly once, bottom to top",
        ),
        LayerMutationError::ControlBound { keys } => {
            let _ = layer_id;
            DomainError::ControlBound { keys }
        }
        LayerMutationError::ScopeOutputMissing { output, .. } => DomainError::validation_details(
            "a layer's scope may only name outputs its zone holds",
            DomainErrorDetails::UnknownMember {
                unknown_member: output,
            },
        ),
        LayerMutationError::LayerMoveStale { layer_id } => DomainError::conflict(format!(
            "layer {layer_id} is no longer where the membership receipt left it"
        )),
        LayerMutationError::LayerMoveUnrelated { layer_id } => DomainError::validation_details(
            "a layer move may only follow the outputs its edit moves between zones",
            DomainErrorDetails::Layer { layer_id },
        ),
    }
}

/// Range-check and coerce control values against the effect the target
/// layer runs, so a junk key or an out-of-range value is refused rather
/// than persisted into the scene and handed to the renderer.
///
/// A layer whose effect the registry does not know keeps the caller's
/// values as written: the schema is what validates, and without one
/// there is nothing to validate against.
struct NormalizedLayerControls {
    values: HashMap<String, ControlValue>,
    previous: HashMap<String, ControlValue>,
    _admission: Option<super::effect::EffectMutationAdmission>,
}

async fn normalize_against_layer(
    ctx: &SceneTreeContext,
    mutation: &SceneMutation,
    zone_id: ZoneId,
    layer_id: SceneLayerId,
    values: HashMap<String, ControlValue>,
) -> Result<NormalizedLayerControls, DomainError> {
    let effect = {
        let scene = mutation
            .scenes()
            .active_scene()
            .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))?;
        let zone = scene
            .zones
            .iter()
            .find(|zone| zone.id == zone_id)
            .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))?;
        zone.layers
            .iter()
            .find(|layer| layer.id == layer_id)
            .cloned()
            .ok_or_else(|| DomainError::not_found(ResourceKind::Layer, layer_id))
            .map(|layer| match layer.source {
                LayerSource::Effect {
                    effect_id,
                    controls,
                    ..
                } => Some((effect_id, controls)),
                _ => None,
            })?
    };

    let Some((effect_id, layer_controls)) = effect else {
        return Ok(NormalizedLayerControls {
            values,
            previous: HashMap::new(),
            _admission: None,
        });
    };
    let admitted = ctx
        .effects
        .admit_current_controls(effect_id, &values)
        .await?;
    let (metadata, values, admission) = admitted.into_parts();
    let mut previous = super::effect::default_control_values(&metadata);
    previous.extend(layer_controls);

    Ok(NormalizedLayerControls {
        values,
        previous,
        _admission: Some(admission),
    })
}

pub(super) fn scene_commit_was_superseded(error: &DomainError) -> bool {
    matches!(
        error,
        DomainError::Conflict {
            details: Some(DomainErrorDetails::SceneCommitSuperseded { .. }),
            ..
        }
    )
}

// ── Member resolution ────────────────────────────────────────────────────

type MemberLayoutEdit = (Vec<String>, Vec<(usize, Output)>);

/// Both assignment and receipt replay preserve hardware bindings for ids
/// already in the rig. Check additions against the final partition, so an
/// atomic replacement works and an old conflict never prevents its repair.
async fn commit_member_changes(
    ctx: &SceneTreeContext,
    guard: &LayoutUpdateGuard,
    mutation: SceneMutation,
    previous: &[ZoneRecord],
    layout_edit: Option<MemberLayoutEdit>,
) -> Result<SceneCommit, DomainError> {
    let routes = ctx.layout.output_routes(ctx.scene.layout_runtime()).await;
    super::layout::validate_placement_changes(
        &routes,
        previous.iter().flat_map(|zone| &zone.layout.zones),
        mutation
            .scenes()
            .zone_records()
            .iter()
            .flat_map(|zone| &zone.layout.zones),
    )?;
    if let Some((left, placed)) = layout_edit {
        ctx.layout
            .commit_member_edit_under_guard(guard, mutation, &left, &placed, &routes)
            .await
    } else {
        ctx.scene.commit(mutation).await
    }
}

/// Resolve the requested segments against the scene, falling back to
/// the outputs minted from the connected device.
fn resolve_members(
    scene: &Scene,
    request: &AssignMembersRequest,
    minted: Vec<Output>,
) -> Result<Vec<Output>, DomainError> {
    let held: Vec<&Output> = scene
        .zones
        .iter()
        .flat_map(|zone| zone.layout.zones.iter())
        .filter(|output| output.device_id == request.device_id)
        .collect();

    if request.segments.is_empty() {
        let candidates: Vec<Output> = if held.is_empty() {
            // "The whole device" means its lights. A screen is placed
            // only by naming its segment.
            minted
                .into_iter()
                .filter(|output| !hypercolor_core::spatial::is_display_zone(output))
                .collect()
        } else {
            held.into_iter().cloned().collect()
        };
        return match candidates.len() {
            0 => Err(DomainError::not_found(
                ResourceKind::Device,
                &request.device_id,
            )),
            1 => Ok(candidates),
            // Omitting segments means "the whole device", which is only
            // unambiguous on single-segment hardware.
            _ => Err(DomainError::validation_details(
                "this device has more than one segment; name the segments to assign",
                DomainErrorDetails::Segments {
                    segments: candidates
                        .iter()
                        .filter_map(|output| output.zone_name.clone())
                        .collect(),
                },
            )),
        };
    }

    request
        .segments
        .iter()
        .map(|segment| {
            held.iter()
                .find(|output| output.zone_name.as_deref() == Some(segment.as_str()))
                .map(|output| (*output).clone())
                .or_else(|| {
                    minted
                        .iter()
                        .find(|output| output.zone_name.as_deref() == Some(segment.as_str()))
                        .cloned()
                })
                .ok_or_else(|| {
                    DomainError::not_found(
                        ResourceKind::Device,
                        format!("{}:{segment}", request.device_id),
                    )
                })
        })
        .collect()
}

/// The outputs to offer for a device a zone that follows the active layout
/// does not hold: the ones that layout already holds for the device, then
/// the minted ones for segments it holds nothing for.
///
/// A light that left such a zone is still in the layout, under whatever id
/// that layout gave it. Assigning the device again means that output, so
/// the zone and the layout go on naming the segment once instead of
/// gaining a second, freshly minted output beside the first.
fn rig_outputs(layout: &SpatialLayout, device_id: &str, minted: Vec<Output>) -> Vec<Output> {
    let mut outputs: Vec<Output> = layout
        .zones
        .iter()
        .filter(|output| output.device_id == device_id)
        .cloned()
        .collect();
    let held: Vec<Option<String>> = outputs
        .iter()
        .map(|output| output.zone_name.clone())
        .collect();
    outputs.extend(
        minted
            .into_iter()
            .filter(|output| !held.contains(&output.zone_name)),
    );
    outputs
}

/// Build the outputs a connected device would contribute, its screens
/// among them, so a segment the scene has never held can still be
/// assigned.
///
/// A device that is not connected mints nothing; the caller then
/// reports whichever segment it could not resolve.
async fn mint_missing_outputs(
    ctx: &SceneTreeContext,
    request: &AssignMembersRequest,
) -> Result<Vec<Output>, DomainError> {
    Ok(ctx
        .layout
        .layout_outputs_for(ctx.scene.layout_runtime(), &request.device_id)
        .await)
}

/// Rebuild a zone's stored layout from the compact placement contract.
///
/// The placements must name exactly the zone's current members: adds
/// and drops route through the member endpoints, which is the same
/// fence the engine enforces one level down.
fn layout_from_placements(
    stored: &SpatialLayout,
    placements: Vec<MemberPlacement>,
) -> Result<SpatialLayout, DomainError> {
    let mut layout = stored.clone();
    let mut ordered = Vec::with_capacity(placements.len());

    for placement in placements {
        let Some(mut output) = stored
            .zones
            .iter()
            .find(|output| output.id == placement.member.0)
            .cloned()
        else {
            return Err(DomainError::validation_details(
                "layout placements must name exactly the zone's current members",
                DomainErrorDetails::UnknownMember {
                    unknown_member: placement.member.0,
                },
            ));
        };
        if placement.topology != output.topology {
            return Err(DomainError::validation_details(
                "layout placements cannot change a member's LED topology",
                DomainErrorDetails::Member {
                    member: placement.member.0,
                },
            ));
        }
        output.position = placement.position;
        output.size = placement.size;
        output.rotation = placement.rotation;
        output.scale = placement.scale;
        output.orientation = placement.orientation;
        ordered.push(output);
    }

    if ordered.len() != stored.zones.len() {
        return Err(DomainError::validation_details(
            "layout placements must name exactly the zone's current members",
            DomainErrorDetails::MemberCount {
                expected: stored.zones.len(),
                received: ordered.len(),
            },
        ));
    }

    layout.zones = ordered;
    Ok(layout)
}

/// Carry the discovery auto-sync exclusions across a membership edit,
/// the same way the structural zone services do.
async fn reconcile_member_exclusions(ctx: &SceneTreeContext, previous: &[ZoneRecord]) {
    let updated = ctx.scene.snapshot().await.zone_records().to_vec();
    ctx.layout
        .reconcile_zone_auto_exclusions(previous, &updated)
        .await;
}
