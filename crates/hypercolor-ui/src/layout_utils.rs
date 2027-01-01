//! Shared layout output helpers: display names, attachment slot matching,
//! and identify targets for the outputs in a zone layout.

use std::collections::{HashMap, HashSet};

use crate::api;
use crate::channel_names;
use crate::layout_geometry;
pub use hypercolor_types::attachment::{
    channel_name_matches_slot_alias, slot_id_matches_channel_name,
};
use hypercolor_types::spatial::{Output, SpatialLayout};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputIdentifyTarget {
    Segment {
        device_id: String,
        segment: String,
    },
    Attachment {
        device_id: String,
        slot_id: String,
        binding_index: Option<usize>,
        instance: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveOutputDisplay {
    pub label: String,
    pub default_label: String,
    pub identify_target: Option<OutputIdentifyTarget>,
}

pub fn prefixed_channel_display_name(device_name: &str, channel_name: &str) -> String {
    if channel_name.eq_ignore_ascii_case(device_name) {
        device_name.to_owned()
    } else {
        format!("{device_name} · {channel_name}")
    }
}

pub fn effective_zone_display(
    zone: &Output,
    devices: &[api::DeviceSummary],
    attachment_profiles: &HashMap<String, api::DeviceComponentsResponse>,
) -> EffectiveOutputDisplay {
    let Some(device) = devices
        .iter()
        .find(|device| device.layout_device_id == zone.device_id)
    else {
        return EffectiveOutputDisplay {
            label: zone.name.clone(),
            default_label: zone.name.clone(),
            identify_target: None,
        };
    };

    if let Some(attachment) = zone.attachment.as_ref() {
        return effective_attachment_zone_display(zone, device, attachment, attachment_profiles);
    }

    effective_device_output_display(zone, device)
}

/// The pixel resolution of the display surface `zone` draws, from the
/// device segment the daemon tags with a `Display` topology hint. `None`
/// for LED outputs: a keyboard's matrix counts LEDs, not pixels.
#[must_use]
pub fn display_resolution(zone: &Output, devices: &[api::DeviceSummary]) -> Option<(u32, u32)> {
    let device = devices
        .iter()
        .find(|device| device.layout_device_id == zone.device_id)?;
    match resolve_device_segment_summary(device, zone.zone_name.as_deref())?.topology_hint {
        Some(api::SegmentTopologySummary::Display { width, height, .. }) => Some((width, height)),
        _ => None,
    }
}

pub fn effective_device_name(
    layout_device_id: &str,
    devices: &[api::DeviceSummary],
) -> Option<String> {
    devices
        .iter()
        .find(|device| device.layout_device_id == layout_device_id)
        .map(|device| device.name.clone())
}

pub fn effective_slot_name(
    layout_device_id: &str,
    slot_alias: &str,
    devices: &[api::DeviceSummary],
) -> Option<String> {
    let (device, zone) = device_segment(layout_device_id, slot_alias, devices)?;
    Some(channel_names::effective_channel_name(device, zone))
}

/// The channel `slot_alias` names on a device, with the device it is on.
#[must_use]
pub fn device_segment<'a>(
    layout_device_id: &str,
    slot_alias: &str,
    devices: &'a [api::DeviceSummary],
) -> Option<(&'a api::DeviceSummary, &'a api::SegmentSummary)> {
    let device = devices
        .iter()
        .find(|device| device.layout_device_id == layout_device_id)?;
    let segment = resolve_device_segment_summary(device, Some(slot_alias))?;
    Some((device, segment))
}

/// Whether a device's rail card lists its channels as rows. A device with
/// one channel is its card, and the card's name is the output's.
#[must_use]
pub fn card_lists_channels(channel_count: usize) -> bool {
    channel_count > 1
}

/// What the device rail calls an output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RailOutputName {
    /// The row's text: the channel on a card that lists channels, else
    /// the card's own name.
    pub name: String,
    /// The card the row sits under, when `name` is a channel's.
    pub card: Option<String>,
}

impl RailOutputName {
    /// The same row with its device called `title`, which is what every page
    /// shows for it.
    #[must_use]
    pub fn titled(self, title: Option<String>) -> Self {
        match (title, self.card) {
            (Some(title), Some(_)) => Self {
                card: Some(title),
                ..self
            },
            (Some(title), None) => Self {
                name: title,
                card: None,
            },
            (None, card) => Self { card, ..self },
        }
    }
}

/// The rail's name for `zone`, for surfaces that have no room for the
/// stored one. `None` when the rail has nothing shorter to offer: an
/// unknown device, a component output, a channel the device no longer
/// reports, or a stored name somebody chose.
#[must_use]
pub fn rail_output_name(zone: &Output, devices: &[api::DeviceSummary]) -> Option<RailOutputName> {
    if zone.attachment.is_some() {
        return None;
    }
    let device = devices
        .iter()
        .find(|device| device.layout_device_id == zone.device_id)?;
    let segment = resolve_device_segment_summary(device, zone.zone_name.as_deref())?;
    let channel = channel_names::effective_channel_name(device, segment);
    let generated = zone.name == device.name
        || [channel.as_str(), segment.name.as_str()]
            .into_iter()
            .any(|channel| device_before_channel(&zone.name, channel).is_some());
    if !generated {
        return None;
    }
    Some(if card_lists_channels(device.segments.len()) {
        RailOutputName {
            name: channel,
            card: Some(device.name.clone()),
        }
    } else {
        RailOutputName {
            name: device.name.clone(),
            card: None,
        }
    })
}

/// The names a normalized search for `query` knows an output by: the one it
/// is saved under, and the one the rail shows for it.
///
/// Saved names nobody chose repeat the device's. A search the device's own
/// name answers is for the device, so there a saved name the rail shortens
/// is left out: it would single out the outputs that repeat the device's.
#[must_use]
pub fn searched_output_names(
    output: &Output,
    devices: &[api::DeviceSummary],
    query: &str,
) -> Vec<String> {
    let Some(rail) = rail_output_name(output, devices) else {
        return vec![output.name.clone()];
    };
    let names_device = devices.iter().any(|device| {
        device.layout_device_id == output.device_id && device.name.to_lowercase().contains(query)
    });
    if names_device {
        vec![rail.name]
    } else {
        vec![rail.name, output.name.clone()]
    }
}

/// The device part of a generated output name, which is `channel` behind the
/// device's name: `Device: Channel` from the daemon's auto layout,
/// `Device · Channel` from this UI. Empty when `name` is `channel` alone, and
/// `None` when it is neither. The prefix is not compared with the device's
/// current name, which may have changed since.
#[must_use]
pub fn device_before_channel<'a>(name: &'a str, channel: &str) -> Option<&'a str> {
    let (prefix, suffix) = name.split_at_checked(name.len().checked_sub(channel.len())?)?;
    if !suffix.eq_ignore_ascii_case(channel) {
        return None;
    }
    if prefix.is_empty() {
        return Some(prefix);
    }
    prefix
        .strip_suffix(": ")
        .or_else(|| prefix.strip_suffix(" · "))
}

pub fn sync_device_display_name_in_layout(
    layout: &mut SpatialLayout,
    layout_device_id: &str,
    previous_name: &str,
    new_name: &str,
) -> bool {
    if previous_name == new_name {
        return false;
    }

    let previous_prefix = format!("{previous_name} · ");
    let mut changed = false;

    for zone in &mut layout.zones {
        if zone.device_id != layout_device_id || zone.attachment.is_some() {
            continue;
        }

        if zone.name == previous_name {
            zone.name.clone_from(&new_name.to_owned());
            changed = true;
            continue;
        }

        if let Some(suffix) = zone.name.strip_prefix(&previous_prefix) {
            zone.name = format!("{new_name} · {suffix}");
            changed = true;
        }
    }

    changed
}

pub fn apply_slot_display_names_to_seeded_attachment_layout(
    seeded: &mut layout_geometry::SeededAttachmentLayout,
    _device_name: &str,
    slot_display_names: &std::collections::HashMap<String, String>,
) {
    if slot_display_names.is_empty() {
        return;
    }

    for zone in &mut seeded.zones {
        let slot_id = zone
            .attachment
            .as_ref()
            .map(|attachment| attachment.slot_id.as_str())
            .or(zone.zone_name.as_deref());
        if let Some(display_name) = slot_id.and_then(|id| slot_display_names.get(id)) {
            zone.name.clone_from(display_name);
        }
    }
}

pub fn sync_channel_display_name_in_layout(
    layout: &mut SpatialLayout,
    layout_device_id: &str,
    device_name: &str,
    slot_id: &str,
    default_display_name: &str,
    previous_display_name: &str,
    new_display_name: &str,
) -> bool {
    let expected_old_names = [
        prefixed_channel_display_name(device_name, default_display_name),
        prefixed_channel_display_name(device_name, previous_display_name),
    ]
    .into_iter()
    .collect::<HashSet<_>>();
    let new_layout_name = prefixed_channel_display_name(device_name, new_display_name);

    let mut changed = false;

    for zone in &mut layout.zones {
        if zone.device_id != layout_device_id || zone.attachment.is_some() {
            continue;
        }
        if !channel_name_matches_slot_alias(zone.zone_name.as_deref(), Some(slot_id)) {
            continue;
        }
        if expected_old_names.contains(zone.name.as_str()) {
            zone.name.clone_from(&new_layout_name);
            changed = true;
        }
    }

    changed
}

fn effective_device_output_display(
    zone: &Output,
    device: &api::DeviceSummary,
) -> EffectiveOutputDisplay {
    let matched_zone = resolve_device_segment_summary(device, zone.zone_name.as_deref());
    let identify_target = matched_zone.map(|matched_zone| OutputIdentifyTarget::Segment {
        device_id: device.id.clone(),
        segment: matched_zone.id.clone(),
    });

    let Some(slot_alias) = zone.zone_name.as_deref() else {
        let label = if zone.name == device.name {
            device.name.clone()
        } else {
            zone.name.clone()
        };
        return EffectiveOutputDisplay {
            default_label: device.name.clone(),
            label,
            identify_target,
        };
    };

    let channel_label = matched_zone.map_or_else(
        || slot_alias.to_owned(),
        |matched_zone| channel_names::effective_channel_name(device, matched_zone),
    );
    let raw_channel_label = matched_zone.map_or_else(
        || slot_alias.to_owned(),
        |matched_zone| matched_zone.name.clone(),
    );
    let default_label = prefixed_channel_display_name(&device.name, &channel_label);
    let raw_default_label = prefixed_channel_display_name(&device.name, &raw_channel_label);
    let old_suffix_matches = zone.name.rsplit_once(" · ").is_some_and(|(_, suffix)| {
        suffix.eq_ignore_ascii_case(&channel_label)
            || suffix.eq_ignore_ascii_case(&raw_channel_label)
    });
    let label =
        if zone.name == default_label || zone.name == raw_default_label || old_suffix_matches {
            default_label.clone()
        } else {
            zone.name.clone()
        };

    EffectiveOutputDisplay {
        label,
        default_label,
        identify_target,
    }
}

fn effective_attachment_zone_display(
    zone: &Output,
    device: &api::DeviceSummary,
    attachment: &hypercolor_types::spatial::OutputComponent,
    attachment_profiles: &HashMap<String, api::DeviceComponentsResponse>,
) -> EffectiveOutputDisplay {
    let binding = attachment_profiles
        .get(&zone.device_id)
        .and_then(|profile| resolve_attachment_binding(profile, attachment));
    let label = binding.as_ref().and_then(|(binding_index, _)| {
        attachment_profiles
            .get(&zone.device_id)
            .and_then(|profile| {
                attachment_binding_display_name(profile, *binding_index, attachment.instance)
            })
    });
    let identify_target = Some(OutputIdentifyTarget::Attachment {
        device_id: device.id.clone(),
        slot_id: attachment.slot_id.clone(),
        binding_index: binding.as_ref().map(|(binding_index, _)| *binding_index),
        instance: Some(attachment.instance),
    });

    EffectiveOutputDisplay {
        label: label.clone().unwrap_or_else(|| zone.name.clone()),
        default_label: label.unwrap_or_else(|| zone.name.clone()),
        identify_target,
    }
}

fn resolve_device_segment_summary<'a>(
    device: &'a api::DeviceSummary,
    slot_alias: Option<&str>,
) -> Option<&'a api::SegmentSummary> {
    let slot_alias = slot_alias?;
    device.segments.iter().find(|zone| {
        zone.id == slot_alias || channel_name_matches_slot_alias(Some(slot_alias), Some(&zone.name))
    })
}

fn resolve_attachment_binding<'a>(
    profile: &'a api::DeviceComponentsResponse,
    attachment: &hypercolor_types::spatial::OutputComponent,
) -> Option<(usize, &'a api::ComponentBindingSummary)> {
    let slot = profile
        .slots
        .iter()
        .find(|slot| slot.id == attachment.slot_id)?;

    let enabled_bindings = profile
        .bindings
        .iter()
        .enumerate()
        .filter(|(_, binding)| binding.slot_id == attachment.slot_id && binding.enabled)
        .collect::<Vec<_>>();

    let exact_led_match = attachment.led_start.and_then(|target_led_start| {
        enabled_bindings.iter().copied().find(|(_, binding)| {
            if binding.template_id != attachment.template_id {
                return false;
            }
            let instances = binding.instances.max(1);
            let template_led_count = binding.effective_led_count / instances;
            if template_led_count == 0 {
                return false;
            }

            let expected_led_start = slot
                .led_start
                .saturating_add(binding.led_offset)
                .saturating_add(attachment.instance.saturating_mul(template_led_count));
            let led_count_matches = attachment
                .led_count
                .is_none_or(|led_count| led_count == template_led_count);

            expected_led_start == target_led_start && led_count_matches
        })
    });
    if exact_led_match.is_some() {
        return exact_led_match;
    }

    let template_matches = enabled_bindings
        .iter()
        .copied()
        .filter(|(_, binding)| binding.template_id == attachment.template_id)
        .collect::<Vec<_>>();
    if template_matches.len() == 1 {
        return template_matches.into_iter().next();
    }

    enabled_bindings.into_iter().next()
}

fn attachment_binding_display_name(
    profile: &api::DeviceComponentsResponse,
    binding_index: usize,
    instance: u32,
) -> Option<String> {
    let slot_id = profile.bindings.get(binding_index)?.slot_id.clone();
    let mut slot_labels = profile
        .bindings
        .iter()
        .enumerate()
        .filter(|(_, binding)| binding.slot_id == slot_id && binding.enabled)
        .flat_map(|(current_index, binding)| {
            (0..binding.instances.max(1)).map(move |current_instance| {
                (
                    current_index,
                    current_instance,
                    attachment_binding_base_name(binding, current_instance),
                )
            })
        })
        .collect::<Vec<_>>();

    let mut totals = HashMap::<String, usize>::new();
    for (_, _, label) in &slot_labels {
        *totals.entry(label.clone()).or_insert(0) += 1;
    }

    let mut seen = HashMap::<String, usize>::new();
    for (current_index, current_instance, label) in &mut slot_labels {
        if totals.get(label).copied().unwrap_or_default() > 1 {
            let next = seen.entry(label.clone()).or_insert(0);
            *next += 1;
            *label = format!("{label} {next}");
        }

        if *current_index == binding_index && *current_instance == instance {
            return Some(label.clone());
        }
    }

    None
}

fn attachment_binding_base_name(binding: &api::ComponentBindingSummary, instance: u32) -> String {
    match binding.name.as_deref() {
        Some(name) if binding.instances > 1 => {
            format!("{name} - {} {}", binding.template_name, instance + 1)
        }
        Some(name) => name.to_owned(),
        None if binding.instances > 1 => format!("{} {}", binding.template_name, instance + 1),
        None => binding.template_name.clone(),
    }
}

pub fn replace_attachment_layout(
    layout: &mut SpatialLayout,
    device_id: &str,
    seeded: layout_geometry::SeededAttachmentLayout,
) {
    layout
        .zones
        .retain(|zone| !(zone.device_id == device_id && zone.attachment.is_some()));

    layout.zones.extend(seeded.zones);
}

/// Whether a component saved under `binding_slot_id` sits on the channel
/// that goes by `spellings`: its id, and the names the driver and the layout
/// give it. The name its owner gave it is not one of them, since a channel
/// can be called what another one is.
#[must_use]
pub fn attachment_binding_matches_slot_alias<'a>(
    binding_slot_id: &str,
    spellings: impl IntoIterator<Item = Option<&'a str>>,
) -> bool {
    spellings
        .into_iter()
        .flatten()
        .any(|spelling| slot_id_matches_channel_name(binding_slot_id, spelling))
}

pub fn suppressed_attachment_source_zone_ids(layout: &SpatialLayout) -> HashSet<String> {
    let attached_slots = layout
        .zones
        .iter()
        .filter_map(|zone| {
            let attachment = zone.attachment.as_ref()?;
            Some((zone.device_id.as_str(), attachment.slot_id.as_str()))
        })
        .collect::<Vec<_>>();

    layout
        .zones
        .iter()
        .filter_map(|zone| {
            let zone_name = zone.zone_name.as_deref()?;
            (zone.attachment.is_none()
                && attached_slots.iter().any(|(device_id, slot_id)| {
                    zone.device_id == *device_id && slot_id_matches_channel_name(slot_id, zone_name)
                }))
            .then(|| zone.id.clone())
        })
        .collect()
}
