//! Atomic, reversible membership edits without replacing scene content.
//!
//! Outputs move, and the scoped layers that name them move with them. A
//! forward edit lets the engine decide which layers follow and reports
//! each one in the receipt; a replay hands those moves back, reversed or
//! not, and gets exactly them, so an undo puts every layer back at its
//! slot with its scope.

use std::collections::HashSet;

use hypercolor_core::scene::{LayerMutationError, OutputMove};
use hypercolor_types::api::scene::{
    EditMembersRequest, EditMembersResponse, LayerMove, MemberAssignmentTarget, MemberEdit,
    MemberState, SceneFence,
};
use hypercolor_types::spatial::{LedTopology, NormalizedPosition};

use super::member_resolution::{
    drive_same_leds, ensure_one_selection, ensure_slots_not_held_whole, on_segment,
};
use super::{
    DomainError, DomainErrorDetails, Output, OutputPlacement, ResourceKind, Scene,
    SceneTreeContext, ZoneId, ZoneRole, active_scene, check_scene_fence, ensure_live_zone_mutable,
    followed_primary_zone, live_scene_document, member_placement, mint_missing_outputs,
    reconcile_member_exclusions, rig_outputs, zone_layout_error,
};
use crate::domain::layout::names_one_channel;

/// Commit only the named memberships, preserving all unrelated scene data.
///
/// An output that arrives in, or moves within, a primary zone that follows
/// the active layout is written to that layout in the same commit, stored
/// and published, so the next rebuild of the zone from the layout keeps
/// it. A screen that leaves such a zone leaves the layout the same way. A
/// light that leaves stays in the layout, forward or replayed: the layout
/// is the rig, and an undo of an assignment is the same request as an
/// unassignment, so neither takes a light out of it.
///
/// # Errors
/// Rejects stale revisions, another active scene, mismatched preconditions,
/// duplicate output identities, display zones, invalid geometry, and layer
/// moves that no longer match the stacks, before committing. On a zone that
/// follows the active layout, also a layout the edit leaves invalid and a
/// layout store that will not persist, with nothing committed.
pub async fn edit_members(
    ctx: &SceneTreeContext,
    request: EditMembersRequest,
    fence: SceneFence,
) -> Result<EditMembersResponse, DomainError> {
    // The layout store write and the scene commit it belongs to finish
    // together even when the caller goes away between them.
    let ctx = ctx.clone();
    crate::audit_log::spawn_attributed(
        async move { edit_members_workflow(&ctx, request, fence).await },
    )
    .await
    .map_err(|error| {
        DomainError::Internal(anyhow::anyhow!("membership edit workflow failed: {error}"))
    })?
}

async fn edit_members_workflow(
    ctx: &SceneTreeContext,
    mut request: EditMembersRequest,
    fence: SceneFence,
) -> Result<EditMembersResponse, DomainError> {
    if request.changes.is_empty() == request.assignment.is_none() {
        return Err(DomainError::validation(
            "provide either an assignment target or explicit membership changes",
        ));
    }
    if request.assignment.is_some() && request.layer_moves.is_some() {
        return Err(DomainError::validation(
            "layer moves replay a receipt and travel with explicit membership changes",
        ));
    }
    let minted = if let Some(assignment) = &request.assignment {
        ensure_one_selection(&assignment.segments, &assignment.outputs)?;
        mint_missing_outputs(ctx, &assignment.device_id).await?
    } else {
        Vec::new()
    };
    // Taken before the scene is read, so the active layout a following
    // primary zone is written through to cannot be replaced, and no scene
    // can be activated against it, between that read and the commit.
    let layout_guard = ctx.layout.acquire_update_guard().await;
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, Some(&fence))?;
    let scene_id = mutation.active_scene_for_runtime_mutation("editing zone memberships")?;
    if scene_id != request.scene_id {
        return Err(DomainError::conflict("the active scene changed"));
    }
    let previous = active_scene(&mutation)?;
    if let Some(assignment) = request.assignment {
        ensure_live_zone_mutable(&mutation, assignment.zone_id)?;
        let minted = if followed_primary_zone(&previous) == Some(assignment.zone_id) {
            rig_outputs(&ctx.layout.current(), &assignment.device_id, minted)
        } else {
            minted
        };
        request.changes = assignment_changes(&previous, &assignment, minted)?;
        if request.changes.is_empty() {
            return Ok(EditMembersResponse {
                document: live_scene_document(
                    &previous,
                    &mutation.scenes().screen_views(&previous.id),
                    mutation.base_revision(),
                    ctx.scene.run_epoch(),
                ),
                changes: Vec::new(),
                layer_moves: Vec::new(),
            });
        }
    }
    let mut changes = Vec::with_capacity(request.changes.len());
    let mut ids = HashSet::new();
    for change in request.changes {
        let state = change
            .before
            .as_ref()
            .or(change.after.as_ref())
            .ok_or_else(|| {
                DomainError::validation("membership edit must have a before or after state")
            })?;
        let id = state.output.id.clone();
        if !ids.insert(id.clone()) {
            return Err(DomainError::validation(
                "an output may only appear once per edit",
            ));
        }
        let actual = find_state(&previous, &id);
        match (&change.before, &actual) {
            (None, None) => {}
            (Some(expected), Some(actual)) if same_public_state(expected, actual) => {}
            _ => {
                return Err(DomainError::conflict(
                    "output membership or placement changed",
                ));
            }
        }
        if let Some(before) = &actual {
            ensure_live_zone_mutable(&mutation, before.zone_id)?;
        }
        let after = change
            .after
            .map(|mut after| {
                if after.output.id != id {
                    return Err(DomainError::validation(
                        "membership edits cannot replace output identity",
                    ));
                }
                ensure_live_zone_mutable(&mutation, after.zone_id)?;
                if let Some(before) = &actual {
                    if before.output.device_id != after.output.device_id
                        || before.output.zone_name != after.output.zone_name
                        || before.output.topology != after.output.topology
                    {
                        return Err(DomainError::validation(
                            "membership edits cannot change hardware bindings",
                        ));
                    }
                    let requested = after.output;
                    after.output = before.output.clone();
                    after.output.position = requested.position;
                    after.output.size = requested.size;
                    after.output.rotation = requested.rotation;
                    after.output.scale = requested.scale;
                    after.output.orientation = requested.orientation;
                }
                validate_output(&after.output)?;
                after.output.led_positions =
                    hypercolor_core::spatial::generate_positions(&after.output.topology);
                Ok(after)
            })
            .transpose()?;
        changes.push(MemberEdit {
            before: actual,
            after,
        });
    }

    // A replay names its layer moves. A forward edit plans them here, from
    // the zones as they stand, against everything the edit moves at once.
    let layer_moves = if let Some(replayed) = request.layer_moves {
        for moved in &replayed {
            ensure_live_zone_mutable(&mutation, moved.from.zone_id)?;
            ensure_live_zone_mutable(&mutation, moved.to.zone_id)?;
        }
        // Scopes are stored sorted and unique. Normalizing here makes
        // the moves this edit reports the moves it committed, so the
        // receipt reverses cleanly however the request spelled them.
        replayed
            .into_iter()
            .map(|moved| LayerMove {
                scope_before: moved.scope_before.normalized(),
                scope_after: moved.scope_after.normalized(),
                ..moved
            })
            .collect()
    } else {
        mutation.plan_output_moves(scene_id, &output_moves(&changes))
    };

    // Remove the complete touched set first, allowing a move between zones
    // without a temporary duplicate device/segment binding.
    for change in &changes {
        if let Some(before) = &change.before {
            mutation
                .unassign_output(scene_id, &before.output.id)
                .map_err(|_| {
                    DomainError::conflict("output disappeared while editing memberships")
                })?;
        }
    }
    for change in &changes {
        if let Some(after) = &change.after {
            mutation
                .assign_output(
                    scene_id,
                    after.zone_id,
                    after.output.clone(),
                    OutputPlacement::Preserve,
                )
                .map_err(|_| DomainError::not_found(ResourceKind::Zone, after.zone_id))?;
        }
    }
    let candidate = active_scene(&mutation)?;
    // Restore authored ordering as well as placement. Each final insertion
    // index is interpreted against the complete final output list.
    for zone in &candidate.zones {
        let mut inserted: Vec<_> = changes
            .iter()
            .filter_map(|change| change.after.as_ref())
            .filter(|after| after.zone_id == zone.id)
            .collect();
        if inserted.is_empty() {
            continue;
        }
        inserted.sort_by_key(|after| after.index);
        let mut layout = zone.layout.clone();
        layout.zones.retain(|output| !ids.contains(&output.id));
        for after in inserted {
            let index = after.index.min(layout.zones.len());
            layout.zones.insert(index, after.output.clone());
        }
        mutation
            .set_zone_layout(scene_id, zone.id, layout)
            .map_err(|error| zone_layout_error(error, zone.id))?;
    }
    mutation
        .apply_layer_moves(scene_id, &layer_moves)
        .map_err(layer_move_error)?;
    // The edit answers with the scene, so the screens are settled before
    // it is read: a screen that gained its output holds its stored face as
    // layers, and one that lost it holds its layers as a stored zone.
    mutation.settle_screens();
    for zone_id in changes
        .iter()
        .flat_map(|change| {
            change
                .before
                .iter()
                .chain(change.after.iter())
                .map(|state| state.zone_id)
        })
        .chain(
            layer_moves
                .iter()
                .flat_map(|moved| [moved.from.zone_id, moved.to.zone_id]),
        )
        .collect::<HashSet<_>>()
    {
        mutation.retire_zone_preview(scene_id, zone_id);
    }
    let committed = active_scene(&mutation)?;
    for change in &mut changes {
        if let Some(after) = &change.after {
            change.after = find_state(&committed, &after.output.id);
        }
    }
    let views = mutation.scenes().screen_views(&committed.id);
    let commit = match followed_primary_zone(&previous) {
        Some(zone_id) => {
            let (left, placed) = layout_edit(&changes, zone_id);
            ctx.layout
                .commit_member_edit_under_guard(&layout_guard, mutation, &left, &placed)
                .await?
        }
        None => ctx.scene.commit(mutation).await?,
    };
    // Connectivity convergence takes the guard itself.
    drop(layout_guard);
    ctx.scene.save_runtime_session().await;
    ctx.layout
        .sync_runtime_connectivity(ctx.scene.layout_runtime())
        .await;
    reconcile_member_exclusions(ctx, scene_id, &previous.zones).await;
    Ok(EditMembersResponse {
        document: live_scene_document(&committed, &views, commit.revision(), ctx.scene.run_epoch()),
        changes,
        layer_moves,
    })
}

/// What an edit changes in the layout `zone_id` follows: the ids of the
/// outputs that left the zone, and each output that arrived in it or moved
/// within it, with its index there. An output the edit names and leaves
/// where it was is no change.
fn layout_edit(changes: &[MemberEdit], zone_id: ZoneId) -> (Vec<String>, Vec<(usize, Output)>) {
    let held = |state: &Option<MemberState>| {
        state
            .as_ref()
            .filter(|state| state.zone_id == zone_id)
            .cloned()
    };
    let mut left = Vec::new();
    let mut placed = Vec::new();
    for change in changes {
        match (held(&change.before), held(&change.after)) {
            (Some(before), Some(after))
                if member_placement(&before.output) == member_placement(&after.output) => {}
            (_, Some(after)) => placed.push((after.index, after.output)),
            (Some(before), None) => left.push(before.output.id),
            (None, None) => {}
        }
    }
    (left, placed)
}

/// The outputs an edit moves from one zone to another. An output that only
/// joins or only leaves the scene moves no layer: its scope ids wait for it.
fn output_moves(changes: &[MemberEdit]) -> Vec<OutputMove> {
    changes
        .iter()
        .filter_map(|change| {
            let before = change.before.as_ref()?;
            let after = change.after.as_ref()?;
            (before.zone_id != after.zone_id).then(|| OutputMove {
                output_id: before.output.id.clone(),
                from: before.zone_id,
                to: after.zone_id,
            })
        })
        .collect()
}

/// A replayed layer move that no longer fits the stacks is a conflict, the
/// same answer a membership precondition gets; a move that was never valid
/// is the caller's error.
fn layer_move_error(error: LayerMutationError) -> DomainError {
    match error {
        LayerMutationError::ZoneMissing => {
            DomainError::conflict("a layer move names a zone this scene no longer holds")
        }
        LayerMutationError::LayerMoveStale { layer_id }
        | LayerMutationError::DuplicateLayer { layer_id }
        | LayerMutationError::LayerMissing { layer_id } => DomainError::conflict(format!(
            "layer {layer_id} is no longer where the membership receipt left it"
        )),
        LayerMutationError::InvalidLayer { errors } => DomainError::validation_details(
            "a layer move carries an invalid scope",
            DomainErrorDetails::Errors { errors },
        ),
        LayerMutationError::InvalidIndex { index, len } => DomainError::validation(format!(
            "layer move index {index} is out of range for a stack of {len}, or names a slot twice"
        )),
        LayerMutationError::ScopeOutputMissing { output, .. } => DomainError::validation_details(
            "a layer move may only widen a scope to outputs its zone holds",
            DomainErrorDetails::UnknownMember {
                unknown_member: output,
            },
        ),
        other => DomainError::Internal(anyhow::anyhow!("layer move refused: {other:?}")),
    }
}

fn find_state(scene: &Scene, id: &str) -> Option<MemberState> {
    scene.zones.iter().find_map(|zone| {
        zone.layout
            .zones
            .iter()
            .enumerate()
            .find(|(_, output)| output.id == id)
            .map(|(index, output)| MemberState {
                zone_id: zone.id,
                output: output.clone(),
                index,
            })
    })
}

fn same_public_state(expected: &MemberState, actual: &MemberState) -> bool {
    expected.zone_id == actual.zone_id
        && expected.index == actual.index
        && expected.output.id == actual.output.id
        && expected.output.device_id == actual.output.device_id
        && expected.output.zone_name == actual.output.zone_name
        && member_placement(&expected.output) == member_placement(&actual.output)
}

fn validate_output(output: &Output) -> Result<(), DomainError> {
    if output.id.trim().is_empty() || output.device_id.trim().is_empty() {
        return Err(DomainError::validation(
            "output and device identities must not be empty",
        ));
    }
    let values = [
        output.position.x,
        output.position.y,
        output.size.x,
        output.size.y,
        output.rotation,
        output.scale,
    ];
    if values.iter().any(|value| !value.is_finite())
        || output.size.x <= 0.0
        || output.size.y <= 0.0
        || output.scale <= 0.0
    {
        return Err(DomainError::validation(
            "output placement must be finite with positive size and scale",
        ));
    }
    validate_topology(&output.topology)?;
    super::super::layout::validate_output_sampling_radii(output)
}

fn validate_topology(topology: &LedTopology) -> Result<(), DomainError> {
    let overflow = || DomainError::validation("topology LED count exceeds its addressable range");
    let finite = |values: &[f32]| {
        if values.iter().all(|value| value.is_finite()) {
            Ok(())
        } else {
            Err(DomainError::validation(
                "topology coordinates must be finite",
            ))
        }
    };
    let count = match topology {
        LedTopology::Strip { count, .. } => *count,
        LedTopology::Ring {
            count, start_angle, ..
        } => {
            finite(&[*start_angle])?;
            *count
        }
        LedTopology::Matrix { width, height, .. } => {
            if *width == 0 || *height == 0 {
                return Err(DomainError::validation(
                    "matrix dimensions must be positive",
                ));
            }
            width.checked_mul(*height).ok_or_else(overflow)?
        }
        LedTopology::ConcentricRings { rings } => rings.iter().try_fold(0_u32, |total, ring| {
            finite(&[ring.radius, ring.start_angle])?;
            total.checked_add(ring.count).ok_or_else(overflow)
        })?,
        LedTopology::PerimeterLoop {
            top,
            right,
            bottom,
            left,
            ..
        } => [*top, *right, *bottom, *left]
            .into_iter()
            .try_fold(0_u32, |total, count| {
                total.checked_add(count).ok_or_else(overflow)
            })?,
        LedTopology::Point => 1,
        LedTopology::Custom { positions } => {
            for position in positions {
                finite(&[position.x, position.y])?;
            }
            u32::try_from(positions.len()).map_err(|_| overflow())?
        }
    };
    let bytes = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(size_of::<NormalizedPosition>()))
        .ok_or_else(overflow)?;
    isize::try_from(bytes).map_err(|_| overflow())?;
    Ok(())
}

fn assignment_changes(
    scene: &Scene,
    target: &MemberAssignmentTarget,
    mut minted: Vec<Output>,
) -> Result<Vec<MemberEdit>, DomainError> {
    ensure_one_selection(&target.segments, &target.outputs)?;
    let mut hinted_outputs = HashSet::new();
    let mut hinted_segments: Vec<Option<&str>> = Vec::new();
    for hint in &target.placements {
        let fresh = if let Some(output) = &hint.output {
            hinted_outputs.insert(output.0.as_str())
        } else {
            let segment = hint.segment.as_deref();
            let fresh = !hinted_segments
                .iter()
                .any(|hinted| names_one_channel(*hinted, segment));
            hinted_segments.push(segment);
            fresh
        };
        if !fresh {
            return Err(DomainError::validation(
                "placement hints must name each output or segment once",
            ));
        }
    }
    // A segment's hint seeds every output on it; an output's own hint wins.
    let hint_for = |output: &Output| {
        target
            .placements
            .iter()
            .find(|hint| hint.output.as_ref().is_some_and(|id| id.0 == output.id))
            .or_else(|| {
                target.placements.iter().find(|hint| {
                    hint.output.is_none() && on_segment(output, hint.segment.as_deref())
                })
            })
    };
    for output in &mut minted {
        if let Some(hint) = hint_for(output) {
            output.position = hint.position;
            output.size = hint.size;
            output.rotation = hint.rotation;
            output.scale = hint.scale;
            output.orientation = hint.orientation;
        }
    }
    let selected = |output: &Output| {
        output.device_id == target.device_id
            && if target.outputs.is_empty() {
                target.segments.is_empty()
                    || target
                        .segments
                        .iter()
                        .any(|segment| on_segment(output, Some(segment.as_str())))
            } else {
                target.outputs.iter().any(|id| id.0 == output.id)
            }
    };
    // Existing authored outputs take precedence over a generated one that
    // drives any of their LEDs. One segment can contain several
    // independently placed attachments, each its own output.
    let mut outputs: Vec<_> = scene
        .zones
        .iter()
        .filter(|zone| zone.role != ZoneRole::Display)
        .flat_map(|zone| zone.layout.zones.iter())
        .filter(|output| selected(output))
        .cloned()
        .collect();
    // An assignment that names no segment or output means the device's
    // lights, as it always has. A screen gets a box only when it is named,
    // so no caller finds a screen placed, a face converted, and a backdrop
    // cropped that it never asked for.
    let asked = |output: &Output| {
        !target.segments.is_empty()
            || !target.outputs.is_empty()
            || !hypercolor_core::spatial::is_display_zone(output)
    };
    // A screen given no place of its own lands on its device's lights
    // where this zone holds them, not where automatic layout would have
    // put a device nobody had moved.
    let lights: Vec<NormalizedPosition> = scene
        .zones
        .iter()
        .filter(|zone| zone.id == target.zone_id)
        .flat_map(|zone| zone.layout.zones.iter())
        .filter(|output| {
            output.device_id == target.device_id
                && !hypercolor_core::spatial::is_display_zone(output)
        })
        .map(|output| output.position)
        .collect();
    let on_lights = (!lights.is_empty()).then(|| {
        let count = f32::from(u16::try_from(lights.len()).unwrap_or(u16::MAX));
        NormalizedPosition::new(
            lights.iter().map(|position| position.x).sum::<f32>() / count,
            lights.iter().map(|position| position.y).sum::<f32>() / count,
        )
    });
    for mut output in minted {
        if !selected(&output)
            || !asked(&output)
            || outputs.iter().any(|held| drive_same_leds(held, &output))
        {
            continue;
        }
        if let Some(center) = on_lights
            && hypercolor_core::spatial::is_display_zone(&output)
            && hint_for(&output).is_none()
        {
            output.position = center;
        }
        outputs.push(output);
    }
    if let Some(missing) = target
        .outputs
        .iter()
        .find(|id| !outputs.iter().any(|output| output.id == id.0))
    {
        return Err(DomainError::not_found(
            ResourceKind::Device,
            format!("{}:{missing}", target.device_id),
        ));
    }
    if outputs.is_empty() {
        return Err(DomainError::not_found(
            ResourceKind::Device,
            &target.device_id,
        ));
    }
    if target.segments.iter().any(|segment| {
        !outputs
            .iter()
            .any(|output| on_segment(output, Some(segment.as_str())))
    }) {
        return Err(DomainError::validation(
            "assignment contains an unknown light segment",
        ));
    }
    if !target.outputs.is_empty() {
        ensure_slots_not_held_whole(scene, &outputs)?;
    }
    let mut index = scene
        .zones
        .iter()
        .find(|zone| zone.id == target.zone_id)
        .map_or(0, |zone| zone.layout.zones.len());
    Ok(outputs
        .into_iter()
        .filter_map(|output| {
            let before = find_state(scene, &output.id);
            if before
                .as_ref()
                .is_some_and(|before| before.zone_id == target.zone_id)
            {
                return None;
            }
            let after = MemberState {
                zone_id: target.zone_id,
                output,
                index,
            };
            index += 1;
            Some(MemberEdit {
                before,
                after: Some(after),
            })
        })
        .collect())
}
