//! Zone domain services (Spec 76 §2.2, §2.3).
//!
//! A zone is the rig's: creating, renaming, reordering, or deleting one is
//! true in every scene, and no scene's lock refuses it. Its power and
//! brightness are the live zone's, whatever scene owns it.
//!
//! These mutations commit through the same scene transaction boundary as the
//! canonical live tree API, and answer with the live scene resolved from the
//! same candidate they validate and commit.

use hypercolor_core::scene::{ZoneMetaPatch, ZoneMutationError};
use hypercolor_types::api::scene::{SceneFence, ZoneSceneRef};
use hypercolor_types::scene::{SceneId, Zone, ZoneId, ZoneRole};

use crate::domain::commit::{SceneCommit, SceneRevision};
use crate::domain::context::SceneContext;
use crate::domain::scene::SceneMutation;
use crate::domain::scene_tree::{LiveTree, check_scene_fence};
use crate::domain::{DomainError, DomainErrorDetails, ResourceKind};

// ── Commands ─────────────────────────────────────────────────────────────

/// Add a custom zone to the rig.
#[derive(Debug, Clone)]
pub struct CreateZone {
    /// The zone's name. Must not be blank.
    pub name: String,
    /// Optional swatch for the Studio zone tree.
    pub color: Option<String>,
    /// Canvas dimensions the new zone's empty layout inherits.
    pub fallback_canvas: (u32, u32),
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

/// Patch a zone's presentation metadata and its place in the zone order.
#[derive(Debug, Clone)]
pub struct UpdateZone {
    /// Which zone to patch.
    pub zone_id: ZoneId,
    /// The fields to change; `None` fields keep their current values.
    pub patch: ZoneMetaPatch,
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

/// Remove a custom zone from the rig, and every scene's look for it.
#[derive(Debug, Clone)]
pub struct DeleteZone {
    /// Which zone to remove.
    pub zone_id: ZoneId,
    /// The scene fence the caller last saw, when it sent one.
    pub fence: Option<SceneFence>,
}

// ── Outcomes ─────────────────────────────────────────────────────────────

/// The outcome of a mutation that reports one zone.
#[derive(Debug)]
pub struct ZoneWritten {
    /// The zone as it now stands.
    pub zone: Zone,
    /// The scene the zone shows.
    pub scene: Option<ZoneSceneRef>,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// The outcome of patching a zone.
#[derive(Debug)]
pub struct ZoneUpdated {
    /// The zone as it now stands.
    pub zone: Zone,
    /// The zone as it stood in the scene this patch was applied to, so a
    /// caller reporting a change reports its true predecessor even when
    /// writes race.
    pub previous: Zone,
    /// The scene the zone shows.
    pub scene: Option<ZoneSceneRef>,
    /// The scene revision the zone stands at.
    pub revision: SceneRevision,
    /// The commit receipt, or `None` when the patch matched what the
    /// scene already held and so committed nothing.
    pub commit: Option<SceneCommit>,
}

/// The outcome of removing a zone.
#[derive(Debug)]
pub struct ZoneRemoved {
    /// The zone that was removed.
    pub zone: Zone,
    /// The live scene as this removal committed it.
    pub tree: LiveTree,
    /// The commit receipt.
    pub commit: SceneCommit,
}

// ── Services ─────────────────────────────────────────────────────────────

/// Add a custom zone to the rig.
///
/// # Errors
///
/// [`DomainError::Validation`] for a blank name,
/// [`DomainError::Conflict`] for a name another LED zone already has or a
/// concurrent scene mutation, and [`DomainError::PreconditionFailed`] for a
/// stale scene revision.
pub async fn create_zone(
    ctx: &SceneContext,
    command: CreateZone,
) -> Result<ZoneWritten, DomainError> {
    if command.name.trim().is_empty() {
        return Err(DomainError::validation_field(
            "name",
            "zone name must not be empty",
        ));
    }

    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.live_scene_id()?;
    check_scene_fence(&mutation, command.fence.as_ref())?;

    let zone_id = mutation
        .create_zone(
            scene_id,
            command.name,
            command.color,
            command.fallback_canvas,
        )
        .map_err(|error| zone_error(error, scene_id, None, None))?;
    let zone = zone_in_scene(&mutation, scene_id, zone_id)?;
    let scene = mutation.zone_scene(&zone);

    let commit = ctx.commit(mutation).await?;
    settle_zone_mutation(ctx).await;

    Ok(ZoneWritten {
        zone,
        scene,
        commit,
    })
}

/// Patch a zone's presentation metadata and its place in the zone order.
///
/// All fields land in one commit. A patch that leaves every zone as it
/// was, such as a move to the slot the zone already holds, commits
/// nothing: the revision stays put and no event is published.
///
/// # Errors
///
/// As [`create_zone`], plus [`DomainError::NotFound`] for an unknown
/// zone.
pub async fn update_zone(
    ctx: &SceneContext,
    command: UpdateZone,
) -> Result<ZoneUpdated, DomainError> {
    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.live_scene_id()?;
    check_scene_fence(&mutation, command.fence.as_ref())?;
    crate::domain::scene_tree::ensure_live_zone_mutable(&mutation, command.zone_id)?;

    let before = scene_zones(&mutation, scene_id).cloned();
    let previous = zone_in_scene(&mutation, scene_id, command.zone_id)?;
    let zone = mutation
        .update_zone_meta(scene_id, command.zone_id, command.patch)
        .map_err(|error| zone_error(error, scene_id, Some(command.zone_id), None))?;
    let scene = mutation.zone_scene(&zone);
    if scene_zones(&mutation, scene_id) == before.as_ref() {
        return Ok(ZoneUpdated {
            zone,
            previous,
            scene,
            revision: mutation.base_revision(),
            commit: None,
        });
    }

    let commit = ctx.commit(mutation).await?;
    settle_zone_mutation(ctx).await;

    Ok(ZoneUpdated {
        zone,
        previous,
        scene,
        revision: commit.revision(),
        commit: Some(commit),
    })
}

/// Remove a custom zone from a scene, dropping the layout exclusions it
/// owned.
///
/// # Errors
///
/// As [`update_zone`], plus [`DomainError::Conflict`] when the zone's
/// role forbids deletion through this path. When it is the last custom zone,
/// also an active layout that will not persist, with nothing committed.
pub async fn delete_zone(
    ctx: &SceneContext,
    command: DeleteZone,
) -> Result<ZoneRemoved, DomainError> {
    // The layout store write and the scene commit it belongs to finish
    // together even when the caller goes away between them.
    let ctx = ctx.clone();
    crate::audit_log::spawn_attributed(async move { delete_zone_workflow(&ctx, command).await })
        .await
        .map_err(|error| {
            DomainError::Internal(anyhow::anyhow!("zone deletion workflow failed: {error}"))
        })?
}

async fn delete_zone_workflow(
    ctx: &SceneContext,
    command: DeleteZone,
) -> Result<ZoneRemoved, DomainError> {
    // Taken before the zones are read, so the active layout cannot be
    // replaced between that read and the commit that may write it.
    let layout_guard = ctx.layout().acquire_update_guard().await;
    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.live_scene_id()?;
    check_scene_fence(&mutation, command.fence.as_ref())?;
    crate::domain::scene_tree::ensure_live_zone_mutable(&mutation, command.zone_id)?;

    let zone = zone_in_scene(&mutation, scene_id, command.zone_id)?;
    let absent = ctx
        .layout()
        .absent_screen_surfaces(ctx.layout_runtime(), &zone.layout.zones)
        .await;
    mutation
        .delete_zone(scene_id, command.zone_id, &absent)
        .map_err(|error| zone_error(error, scene_id, Some(command.zone_id), None))?;
    mutation.settle_screens();
    let tree = LiveTree::of(mutation.scenes())?;

    let commit = ctx
        .layout()
        .commit_followed_zone_under_guard(&layout_guard, mutation, &zone, ctx.layout_runtime())
        .await?;
    // Connectivity convergence takes the guard itself.
    drop(layout_guard);
    settle_zone_mutation(ctx).await;
    ctx.layout()
        .remove_zone_auto_exclusions(command.zone_id)
        .await;

    Ok(ZoneRemoved { zone, tree, commit })
}

// ── Shared steps ─────────────────────────────────────────────────────────

/// Everything a structural zone change implies once it is committed:
/// the session snapshot records the new partition, and a device that
/// just entered or left the active scene reconnects or releases.
async fn settle_zone_mutation(ctx: &SceneContext) {
    ctx.save_runtime_session().await;
    ctx.layout()
        .sync_runtime_connectivity(ctx.layout_runtime())
        .await;
}

fn scene_zones(mutation: &SceneMutation, scene_id: SceneId) -> Option<&Vec<Zone>> {
    mutation
        .scenes()
        .addressed_scene(&scene_id)
        .map(|scene| &scene.zones)
}

fn zone_in_scene(
    mutation: &SceneMutation,
    scene_id: SceneId,
    zone_id: ZoneId,
) -> Result<Zone, DomainError> {
    mutation
        .scenes()
        .addressed_scene(&scene_id)
        .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, scene_id))?
        .zones
        .iter()
        .find(|zone| zone.id == zone_id)
        .cloned()
        .ok_or_else(|| DomainError::not_found(ResourceKind::Zone, zone_id))
}

/// Project a structural mutation refusal onto the domain error set.
fn zone_error(
    error: ZoneMutationError,
    scene_id: SceneId,
    zone_id: Option<ZoneId>,
    output_id: Option<&str>,
) -> DomainError {
    match error {
        ZoneMutationError::SceneMissing => DomainError::not_found(ResourceKind::Scene, scene_id),
        ZoneMutationError::ZoneMissing => DomainError::not_found(
            ResourceKind::Zone,
            zone_id.map_or_else(|| "unknown".to_owned(), |id| id.to_string()),
        ),
        ZoneMutationError::OutputMissing => {
            DomainError::not_found(ResourceKind::Device, output_id.unwrap_or("unknown"))
        }
        ZoneMutationError::SnapshotLocked => {
            DomainError::conflict("Snapshot scene cannot be structurally edited")
        }
        ZoneMutationError::InvalidRole {
            role: ZoneRole::Primary,
        } => {
            DomainError::conflict("Primary zone cannot be deleted through the custom zone endpoint")
        }
        ZoneMutationError::InvalidRole {
            role: ZoneRole::Display,
        } => {
            DomainError::conflict("Display zone cannot be deleted through the custom zone endpoint")
        }
        ZoneMutationError::InvalidRole { .. } => {
            DomainError::conflict("Zone role does not support this mutation")
        }
        ZoneMutationError::LayoutOutputMismatch => DomainError::validation(
            "Zone layout must carry exactly the zone's current outputs; \
             add or remove outputs through the device endpoints",
        ),
        ZoneMutationError::DuplicateName { name, holder } => duplicate_zone_name(&name, holder),
    }
}

/// Refuse a zone name another LED zone already has, naming the zone that
/// holds it.
pub(crate) fn duplicate_zone_name(name: &str, holder: ZoneId) -> DomainError {
    DomainError::conflict_details(
        format!(
            "Another zone is already named '{name}'; \
             zone names are compared without case or surrounding spaces"
        ),
        DomainErrorDetails::Zone { zone_id: holder },
    )
}
