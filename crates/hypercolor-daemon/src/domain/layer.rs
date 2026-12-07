//! Layer-stack domain services (Spec 76 §2.2, §2.3).
//!
//! Every zone owns an ordered layer stack, and each of these four
//! transactions moves it: insert, remove, reorder, and control patch.
//! All of them are persisted scene content guarded by the scene fence,
//! and all of them publish the same
//! pair of events — the zone change the compositor reacts to, and the
//! layer-stack change the Studio panel reacts to.
//!
//! A refusal the stack itself raises comes back as the inner `Err`
//! rather than as a [`DomainError`], because [`LayerMutationError`]
//! carries structure the canonical error set cannot express — the
//! per-field validation errors of a rejected layer payload, and the
//! index and length of an out-of-range insertion. Those stay domain
//! vocabulary and each transport renders them; the outer `Err` is
//! reserved for the errors every scene mutation shares.

use std::collections::HashMap;

use hypercolor_core::scene::LayerMutationError;
use hypercolor_types::api::scene::SceneFence;
use hypercolor_types::control::ControlValue;
use hypercolor_types::layer::{SceneLayer, SceneLayerId};
use hypercolor_types::scene::{Scene, SceneId, Zone, ZoneId};

use crate::domain::commit::SceneCommit;
use crate::domain::context::SceneContext;
use crate::domain::effect::EffectContext;
use crate::domain::scene::SceneMutation;
use crate::domain::screen;
use crate::domain::{DomainError, ResourceKind};

/// The outcome of a layer-stack mutation.
#[derive(Debug)]
pub struct LayerStackWritten {
    /// The zone changed by the mutation. For a write addressed to a
    /// screen's view, the view.
    pub zone: Zone,
    /// For a view, the zone that places the screen and the screen's
    /// output in it.
    pub view_of: Option<(ZoneId, String)>,
    /// The commit receipt.
    pub commit: SceneCommit,
}

/// A layer-stack mutation that either lands or is refused by the stack.
pub type LayerResult = Result<LayerStackWritten, LayerMutationError>;

/// Insert a layer into a zone's stack.
///
/// # Errors
///
/// [`DomainError::Conflict`] when the scene that owns the zone is locked or
/// a concurrent scene mutation lands first.
pub async fn insert_layer(
    effects: &EffectContext,
    zone_id: ZoneId,
    mut layer: SceneLayer,
    index: Option<usize>,
    fence: Option<SceneFence>,
) -> Result<LayerResult, DomainError> {
    let _effect_admission = effects
        .admit_layer_sources(std::iter::once(&mut layer.source))
        .await?;
    let ctx = effects.scene_context();
    let media_admission = ctx.media_admission_for_layer(&layer).await;
    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.editable_zone(zone_id, "creating a layer")?;
    crate::domain::scene_tree::check_scene_fence(&mutation, fence.as_ref())?;
    if let Some(view) = screen::view_target(&mutation, zone_id) {
        view.create_layer(&mut mutation, layer)?;
        if let Some(media_admission) = media_admission {
            media_admission.validate(live_scene(&mutation)?)?;
        }
        return finish_view(ctx, mutation, view).await;
    }
    crate::domain::scene_tree::ensure_live_layer_stack_mutable(&mutation, zone_id)?;
    let zone = match mutation.insert_layer(scene_id, zone_id, layer, index, None) {
        Ok(zone) => zone,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if let Some(media_admission) = media_admission {
        media_admission.validate(live_scene(&mutation)?)?;
    }
    finish(ctx, mutation, zone).await
}

/// Drop one layer out of a zone's stack.
///
/// # Errors
///
/// As [`insert_layer`].
pub async fn remove_layer(
    ctx: &SceneContext,
    zone_id: ZoneId,
    layer_id: SceneLayerId,
    fence: Option<SceneFence>,
) -> Result<LayerResult, DomainError> {
    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.editable_zone(zone_id, "deleting a layer")?;
    crate::domain::scene_tree::check_scene_fence(&mutation, fence.as_ref())?;
    if let Some(view) = screen::view_target(&mutation, zone_id) {
        view.delete_layer(&mut mutation, layer_id)?;
        return finish_view(ctx, mutation, view).await;
    }
    crate::domain::scene_tree::ensure_live_layer_stack_mutable(&mutation, zone_id)?;
    let zone = match mutation.remove_layer(scene_id, zone_id, layer_id, None) {
        Ok(zone) => zone,
        Err(refusal) => return Ok(Err(refusal)),
    };
    finish(ctx, mutation, zone).await
}

/// Rewrite a zone's layer order.
///
/// # Errors
///
/// As [`insert_layer`].
pub async fn reorder_layers(
    ctx: &SceneContext,
    zone_id: ZoneId,
    layer_ids: Vec<SceneLayerId>,
    fence: Option<SceneFence>,
) -> Result<LayerResult, DomainError> {
    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.editable_zone(zone_id, "reordering layers")?;
    crate::domain::scene_tree::check_scene_fence(&mutation, fence.as_ref())?;
    if let Some(view) = screen::view_target(&mutation, zone_id) {
        view.reorder_layers(&mut mutation, &layer_ids)?;
        return finish_view(ctx, mutation, view).await;
    }
    crate::domain::scene_tree::ensure_live_layer_stack_mutable(&mutation, zone_id)?;
    let zone = match mutation.reorder_layers(scene_id, zone_id, layer_ids, None) {
        Ok(zone) => zone,
        Err(refusal) => return Ok(Err(refusal)),
    };
    finish(ctx, mutation, zone).await
}

/// What the rig shows once the mutation commits, which is what its media
/// producers have to keep up with.
fn live_scene(mutation: &SceneMutation) -> Result<&Scene, DomainError> {
    mutation
        .scenes()
        .active_scene()
        .ok_or_else(|| DomainError::not_found(ResourceKind::Scene, "active"))
}

pub(crate) async fn validate_candidate_media_admission(
    ctx: &SceneContext,
    mutation: &SceneMutation,
    scene_id: SceneId,
) -> Result<(), DomainError> {
    let scene = mutation
        .scenes()
        .get(&scene_id)
        .ok_or_else(|| DomainError::not_found(crate::domain::ResourceKind::Scene, scene_id))?;
    ctx.media_admission_context().await.validate(scene)
}

/// Merge control overrides into one effect layer.
///
/// # Errors
///
/// As [`insert_layer`].
pub async fn patch_layer_controls(
    ctx: &SceneContext,
    zone_id: ZoneId,
    layer_id: SceneLayerId,
    controls: HashMap<String, ControlValue>,
    fence: Option<SceneFence>,
) -> Result<LayerResult, DomainError> {
    let mut mutation = ctx.begin_mutation().await;
    let scene_id = mutation.editable_zone(zone_id, "patching layer controls")?;
    crate::domain::scene_tree::check_scene_fence(&mutation, fence.as_ref())?;
    crate::domain::scene_tree::ensure_live_layer_stack_mutable(&mutation, zone_id)?;
    let zone = match mutation.patch_layer_controls(scene_id, zone_id, layer_id, controls, None) {
        Ok(zone) => zone,
        Err(refusal) => return Ok(Err(refusal)),
    };
    finish(ctx, mutation, zone).await
}

/// Record both events every layer mutation publishes, commit, and record
/// the new stack in the session snapshot.
async fn finish(
    ctx: &SceneContext,
    mut mutation: SceneMutation,
    zone: Zone,
) -> Result<LayerResult, DomainError> {
    // The write may have made a stored display zone convertible, and the
    // answer is the zone as the commit leaves it.
    let (zone, view_of) = mutation.settled_zone(zone);
    let commit = ctx.commit(mutation).await?;
    ctx.save_runtime_session().await;

    Ok(Ok(LayerStackWritten {
        zone,
        view_of,
        commit,
    }))
}

/// Commit a write addressed to a screen's view and answer with the view.
async fn finish_view(
    ctx: &SceneContext,
    mutation: SceneMutation,
    view: screen::ViewTarget,
) -> Result<LayerResult, DomainError> {
    let written = view.view(&mutation)?;
    let commit = ctx.commit(mutation).await?;
    ctx.save_runtime_session().await;

    Ok(Ok(LayerStackWritten {
        zone: written.zone,
        view_of: written.owner,
        commit,
    }))
}

impl LayerStackWritten {
    /// The written zone as the wire resource.
    #[must_use]
    pub fn resource(&self) -> hypercolor_types::api::scene::ZoneResource {
        crate::domain::scene_tree::screen_zone_resource(&self.zone, self.view_of.as_ref())
    }
}
