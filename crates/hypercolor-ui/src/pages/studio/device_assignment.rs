//! Leptos-free assignment of a zone's members to their physical devices.
//!
//! A multi-segment controller contributes several members. The Studio
//! device pane shows each physical device once per zone, so this module
//! collapses those members by `device_id` and resolves display names
//! against the device registry. It also derives the Unassigned group:
//! devices the scene assigns to no zone at all.
//!
//! Deliberately free of `leptos` so the contract is exercisable from
//! `tests/studio_device_assignment_tests.rs`.

use std::collections::HashSet;

use crate::api::ZoneResource;
use crate::components::device_card::identity::offline_device_name;
use hypercolor_types::spatial::Output;

/// Device-registry metadata the grouping needs. The caller builds this
/// from `DeviceSummary`, keeping this module free of `crate::` paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceMeta {
    /// `DeviceSummary.layout_device_id` — the key a `Output.device_id`
    /// is matched against.
    pub layout_device_id: String,
    /// Display name from the device registry.
    pub name: String,
    /// LED count across the whole device.
    pub total_leds: u32,
    /// Segments that are screens rather than LEDs. Their members carry a
    /// pixel grid, which is not an LED count.
    pub display_segments: Vec<String>,
}

/// One physical device's presence within a single zone — the unit the
/// device pane renders as a card or a compact row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneDeviceRow {
    /// Backend device id (`"<backend>:<id>"`) shared by these outputs.
    pub device_id: String,
    /// Display name from the registry, or the one the device's saved
    /// outputs give it when it is not there (offline or removed).
    pub name: String,
    /// LEDs across this device's placed members within this zone. A
    /// screen member counts none.
    pub led_count: u32,
    /// Member count. A multi-segment controller contributes more than one.
    pub member_count: usize,
    /// Whether `device_id` resolved to a known registry device.
    pub resolved: bool,
    /// For an Unassigned row that stands for part of a device: the
    /// segments adding it claims. Empty for a row that is the whole
    /// device.
    pub segments: Vec<String>,
}

/// Group a zone's canonical members by `device_id`, one row per physical
/// device in first-seen member order. Placements provide LED counts when
/// present; names resolve against `devices`.
#[must_use]
pub fn device_rows_for_zone(zone: &ZoneResource, devices: &[DeviceMeta]) -> Vec<ZoneDeviceRow> {
    let mut rows: Vec<ZoneDeviceRow> = Vec::new();
    for member in &zone.members {
        let screen = devices.iter().any(|device| {
            device.layout_device_id == member.device_id
                && member
                    .segment
                    .as_ref()
                    .is_some_and(|segment| device.display_segments.contains(segment))
        });
        let leds = zone
            .layout
            .as_ref()
            .and_then(|layout| {
                layout
                    .placements
                    .iter()
                    .find(|placement| placement.member == member.id)
            })
            .filter(|_| !screen)
            .map_or(0, |placement| placement.topology.led_count());
        if let Some(row) = rows
            .iter_mut()
            .find(|row| row.device_id == member.device_id)
        {
            row.led_count = row.led_count.saturating_add(leds);
            row.member_count += 1;
        } else {
            rows.push(resolve_row(
                &member.device_id,
                leds,
                devices,
                zone.members
                    .iter()
                    .filter(|other| other.device_id == member.device_id)
                    .map(|other| (other.name.as_str(), other.segment.as_deref())),
            ));
        }
    }
    rows
}

/// The segments an assignment names.
///
/// `asked` is what the move itself names: one channel, or a screen on its
/// own. When it names none the whole device is meant. To the daemon an
/// assignment that names no segment means the device's lights and leaves
/// a screen where it is, so a device with a screen is assigned by naming
/// every segment in `all`, given as `(name, is a screen)`. A device
/// without one keeps the short form.
#[must_use]
pub fn assignment_segments(asked: &[String], all: &[(&str, bool)]) -> Vec<String> {
    if !asked.is_empty() {
        return asked.to_vec();
    }
    if !all.iter().any(|(_, screen)| *screen) {
        return Vec::new();
    }
    all.iter().map(|(name, _)| (*name).to_owned()).collect()
}

/// Order a zone's device rows for display: connected devices first, then
/// case-insensitively by name, with offline (unresolved) rows sunk to the
/// bottom. A stable sort so the pane reads in a predictable, repeatable
/// order rather than raw layout sequence.
pub fn sort_device_rows(rows: &mut [ZoneDeviceRow]) {
    rows.sort_by(|a, b| {
        b.resolved
            .cmp(&a.resolved)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
}

/// Rows for what the scene places in no zone: the Unassigned group.
/// Every registry device that has LEDs or a screen and has no member
/// anywhere in the scene, and then every screen no zone places whose
/// device has other outputs placed. That screen is a row of its own,
/// since adding it must not move the lights that are already somewhere.
#[must_use]
pub fn unassigned_device_rows(
    zones: &[ZoneResource],
    devices: &[DeviceMeta],
) -> Vec<ZoneDeviceRow> {
    let placed: HashSet<&str> = zones
        .iter()
        .flat_map(|zone| zone.members.iter())
        .map(|member| member.device_id.as_str())
        .collect();
    let whole = devices
        .iter()
        .filter(|device| device.total_leds > 0 || !device.display_segments.is_empty())
        .filter(|device| !placed.contains(device.layout_device_id.as_str()))
        .map(|device| ZoneDeviceRow {
            device_id: device.layout_device_id.clone(),
            name: device.name.clone(),
            led_count: device.total_leds,
            member_count: 0,
            resolved: true,
            segments: Vec::new(),
        });
    let screens = devices
        .iter()
        .filter(|device| placed.contains(device.layout_device_id.as_str()))
        .filter_map(|device| {
            let unplaced: Vec<String> = device
                .display_segments
                .iter()
                .filter(|segment| {
                    !zones
                        .iter()
                        .flat_map(|zone| zone.members.iter())
                        .any(|member| {
                            member.device_id == device.layout_device_id
                                && member.segment.as_ref() == Some(*segment)
                        })
                })
                .cloned()
                .collect();
            (!unplaced.is_empty()).then(|| ZoneDeviceRow {
                device_id: device.layout_device_id.clone(),
                name: device.name.clone(),
                led_count: 0,
                member_count: 0,
                resolved: true,
                segments: unplaced,
            })
        });
    whole.chain(screens).collect()
}

/// Saved layout controllers absent from both the registry and scene tree.
/// Preserve offline placements while making their owners removable in Studio.
/// An unavailable registry is not evidence that a controller is offline.
#[must_use]
pub fn saved_only_device_rows(
    zones: &[ZoneResource],
    devices: Option<&[DeviceMeta]>,
    outputs: &[Output],
) -> Vec<ZoneDeviceRow> {
    let Some(devices) = devices else {
        return Vec::new();
    };
    let represented: HashSet<&str> = devices
        .iter()
        .map(|device| device.layout_device_id.as_str())
        .chain(
            zones
                .iter()
                .flat_map(|zone| zone.members.iter())
                .map(|member| member.device_id.as_str()),
        )
        .collect();
    let mut rows: Vec<ZoneDeviceRow> = Vec::new();
    for output in outputs {
        if represented.contains(output.device_id.as_str()) {
            continue;
        }
        if let Some(row) = rows
            .iter_mut()
            .find(|row| row.device_id == output.device_id)
        {
            row.member_count += 1;
            row.led_count = row.led_count.saturating_add(output.topology.led_count());
        } else {
            rows.push(resolve_row(
                &output.device_id,
                output.topology.led_count(),
                devices,
                outputs
                    .iter()
                    .filter(|other| other.device_id == output.device_id)
                    .map(|other| (other.name.as_str(), other.zone_name.as_deref())),
            ));
        }
    }
    rows
}

/// Build a fresh row for a device's first member, resolving its id against
/// the registry, or naming it by `outputs`, the name and channel of every
/// saved output of it. Callers fold in any further members of the same device.
fn resolve_row<'a>(
    device_id: &str,
    led_count: u32,
    devices: &[DeviceMeta],
    outputs: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> ZoneDeviceRow {
    let meta = devices
        .iter()
        .find(|device| device.layout_device_id == device_id);
    ZoneDeviceRow {
        device_id: device_id.to_owned(),
        name: meta.map_or_else(
            || offline_device_name(device_id, outputs),
            |device| device.name.clone(),
        ),
        led_count,
        member_count: 1,
        resolved: meta.is_some(),
        segments: Vec::new(),
    }
}
