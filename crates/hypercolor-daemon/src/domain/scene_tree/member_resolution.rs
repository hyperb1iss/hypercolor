//! Which outputs a member assignment means.
//!
//! A request names a device and either its segments or exact outputs. A
//! segment that carries bound attachment components is several outputs,
//! one per component, each with its own id; a segment the scene drives
//! whole is one. Segment names and slot ids spell one channel two ways
//! (`Channel 2`, `channel-2`), so segments match by alias, never by exact
//! string, as long as the names agree on every character the alias drops
//! (see [`names_one_channel`](crate::domain::layout::names_one_channel)).

use hypercolor_types::api::scene::{AssignMembersRequest, ZoneMemberId};
use hypercolor_types::scene::Scene;
use hypercolor_types::spatial::{Output, OutputComponent, SpatialLayout};

use super::{DomainError, DomainErrorDetails, ResourceKind};
use crate::domain::layout::{names_one_channel, takes_whole_slot};

/// Resolve an assignment against the scene, falling back to the outputs
/// minted from the connected device.
///
/// By `outputs`, each id is the output the scene holds under it, else the
/// minted one. By `segments`, each segment is every output the scene holds
/// on it, plus every minted output on it that drives LEDs none of those
/// do. No segments means the device's lights, which must be one segment.
pub(super) fn resolve_members(
    scene: &Scene,
    request: &AssignMembersRequest,
    minted: Vec<Output>,
) -> Result<Vec<Output>, DomainError> {
    ensure_one_selection(&request.segments, &request.outputs)?;
    let held: Vec<&Output> = scene
        .zones
        .iter()
        .flat_map(|zone| zone.layout.zones.iter())
        .filter(|output| output.device_id == request.device_id)
        .collect();

    if !request.outputs.is_empty() {
        let outputs = outputs_by_id(&held, &minted, &request.device_id, &request.outputs)?;
        ensure_slots_not_held_whole(scene, &outputs)?;
        return Ok(outputs);
    }

    if request.segments.is_empty() {
        // "The whole device" means its lights. A screen is placed only by
        // naming its segment.
        let lights: Vec<&Output> = if held.is_empty() {
            minted
                .iter()
                .filter(|output| !hypercolor_core::spatial::is_display_zone(output))
                .collect()
        } else {
            held.clone()
        };
        let segments = distinct_segments(&lights);
        return match segments.as_slice() {
            [] => Err(DomainError::not_found(
                ResourceKind::Device,
                &request.device_id,
            )),
            [segment] => Ok(segment_outputs(&held, &minted, *segment)),
            // Omitting segments means "the whole device", which is only
            // unambiguous on single-segment hardware.
            _ => Err(DomainError::validation_details(
                "this device has more than one segment; name the segments to assign",
                DomainErrorDetails::Segments {
                    segments: segments
                        .iter()
                        .filter_map(|segment| segment.map(ToOwned::to_owned))
                        .collect(),
                },
            )),
        };
    }

    let mut outputs: Vec<Output> = Vec::new();
    for segment in &request.segments {
        let found = segment_outputs(&held, &minted, Some(segment.as_str()));
        if found.is_empty() {
            return Err(DomainError::not_found(
                ResourceKind::Device,
                format!("{}:{segment}", request.device_id),
            ));
        }
        for output in found {
            if !outputs.iter().any(|resolved| resolved.id == output.id) {
                outputs.push(output);
            }
        }
    }
    Ok(outputs)
}

/// The outputs to offer for a device a zone that follows the active layout
/// does not hold: the ones that layout already holds for the device, then
/// the minted ones for anything it holds nothing for, without the
/// whole-segment output of a slot whose components are on offer.
///
/// A light that left such a zone is still in the layout, under whatever id
/// that layout gave it. Assigning the device again means that output, so
/// the zone and the layout go on naming the segment once instead of
/// gaining a second, freshly minted output beside the first. A channel the
/// layout drives whole and that now carries bound components is offered as
/// its components, never as both.
pub(super) fn rig_outputs(
    layout: &SpatialLayout,
    device_id: &str,
    minted: Vec<Output>,
) -> Vec<Output> {
    let mut outputs: Vec<Output> = layout
        .zones
        .iter()
        .filter(|output| output.device_id == device_id)
        .cloned()
        .collect();
    for output in minted {
        if !outputs.iter().any(|held| same_output(held, &output)) {
            outputs.push(output);
        }
    }
    let component_slots: Vec<String> = outputs
        .iter()
        .filter(|output| !takes_whole_slot(output))
        .filter_map(|output| output.attachment.as_ref())
        .map(|attachment| attachment.slot_id.clone())
        .collect();
    outputs.retain(|output| {
        !takes_whole_slot(output)
            || !component_slots
                .iter()
                .any(|slot_id| on_segment(output, Some(slot_id.as_str())))
    });
    outputs
}

/// Refuse a request that names segments and exact outputs at once.
pub(super) fn ensure_one_selection(
    segments: &[String],
    outputs: &[ZoneMemberId],
) -> Result<(), DomainError> {
    if !segments.is_empty() && !outputs.is_empty() {
        return Err(DomainError::validation(
            "name either segments or outputs to assign, not both",
        ));
    }
    Ok(())
}

/// The outputs `ids` name, held ones first, each once.
///
/// # Errors
///
/// [`DomainError::NotFound`] naming `device:id` for an id neither the scene
/// nor the device knows.
pub(super) fn outputs_by_id(
    held: &[&Output],
    minted: &[Output],
    device_id: &str,
    ids: &[ZoneMemberId],
) -> Result<Vec<Output>, DomainError> {
    let mut outputs: Vec<Output> = Vec::with_capacity(ids.len());
    for id in ids {
        if outputs.iter().any(|output| output.id == id.0) {
            continue;
        }
        let output = held
            .iter()
            .find(|output| output.id == id.0)
            .map(|output| (*output).clone())
            .or_else(|| minted.iter().find(|output| output.id == id.0).cloned())
            .ok_or_else(|| {
                DomainError::not_found(ResourceKind::Device, format!("{device_id}:{id}"))
            })?;
        outputs.push(output);
    }
    Ok(outputs)
}

/// Refuse a component whose channel another output of the scene drives
/// whole: the two would drive the same LEDs from two places.
///
/// # Errors
///
/// [`DomainError::Validation`] naming the member that holds the channel.
pub(super) fn ensure_slots_not_held_whole(
    scene: &Scene,
    outputs: &[Output],
) -> Result<(), DomainError> {
    for output in outputs {
        let Some(attachment) = output.attachment.as_ref() else {
            continue;
        };
        if let Some(whole) = scene
            .zones
            .iter()
            .flat_map(|zone| zone.layout.zones.iter())
            .find(|held| {
                held.id != output.id
                    && held.device_id == output.device_id
                    && takes_whole_slot(held)
                    && on_segment(held, Some(attachment.slot_id.as_str()))
            })
        {
            return Err(DomainError::validation_details(
                "the scene drives this component's whole channel through another member; \
                 unassign that member first",
                DomainErrorDetails::Member {
                    member: whole.id.clone(),
                },
            ));
        }
    }
    Ok(())
}

/// Whether `output` is on `segment` (see [`names_one_channel`]).
pub(super) fn on_segment(output: &Output, segment: Option<&str>) -> bool {
    names_one_channel(output.zone_name.as_deref(), segment)
}

/// Whether two outputs of one device drive any LED in common: one id, or
/// one segment where either takes all of it or their component spans meet.
/// A held output that does keeps a minted one out.
pub(super) fn drive_same_leds(held: &Output, minted: &Output) -> bool {
    if held.id == minted.id {
        return true;
    }
    if held.device_id != minted.device_id
        || !names_one_channel(held.zone_name.as_deref(), minted.zone_name.as_deref())
    {
        return false;
    }
    match (&held.attachment, &minted.attachment) {
        (Some(held), Some(minted)) => spans_meet(held, minted),
        _ => true,
    }
}

/// Whether two outputs stand for the same thing: one id, one segment both
/// take whole, or one component span. A whole segment and its components
/// are different outputs of one channel.
fn same_output(held: &Output, minted: &Output) -> bool {
    if held.id == minted.id {
        return true;
    }
    if held.device_id != minted.device_id
        || !names_one_channel(held.zone_name.as_deref(), minted.zone_name.as_deref())
    {
        return false;
    }
    match (&held.attachment, &minted.attachment) {
        (None, None) => true,
        (Some(held), Some(minted)) => spans_meet(held, minted),
        _ => false,
    }
}

/// Whether two components of one segment share an LED. A component whose
/// span is unknown takes the whole segment, so it meets every other.
fn spans_meet(left: &OutputComponent, right: &OutputComponent) -> bool {
    match (
        left.led_start,
        left.led_count,
        right.led_start,
        right.led_count,
    ) {
        (Some(left_start), Some(left_count), Some(right_start), Some(right_count)) => {
            left_start < right_start.saturating_add(right_count)
                && right_start < left_start.saturating_add(left_count)
        }
        _ => true,
    }
}

/// Every output on `segment`: the ones the scene holds, then each minted
/// one that drives LEDs none of the outputs before it does.
fn segment_outputs(held: &[&Output], minted: &[Output], segment: Option<&str>) -> Vec<Output> {
    let mut outputs: Vec<Output> = held
        .iter()
        .filter(|output| on_segment(output, segment))
        .map(|output| (*output).clone())
        .collect();
    for output in minted.iter().filter(|output| on_segment(output, segment)) {
        if !outputs.iter().any(|held| drive_same_leds(held, output)) {
            outputs.push(output.clone());
        }
    }
    outputs
}

/// The distinct segments `outputs` sit on, in order, each spelled the way
/// it first appears.
fn distinct_segments<'a>(outputs: &[&'a Output]) -> Vec<Option<&'a str>> {
    let mut segments: Vec<Option<&str>> = Vec::new();
    for output in outputs {
        let segment = output.zone_name.as_deref();
        if !segments
            .iter()
            .any(|known| names_one_channel(*known, segment))
        {
            segments.push(segment);
        }
    }
    segments
}
