//! Shared channel/slot display-name overrides stored in localStorage.

use hypercolor_types::attachment::slugify_slot_id;

use crate::api::{DeviceSummary, SegmentSummary};
use crate::storage;

fn ls_channel_key(device_id: &str, slot_id: &str) -> String {
    format!("hc-channel-name-{device_id}-{slot_id}")
}

pub fn load_channel_name(device_id: &str, slot_id: &str) -> Option<String> {
    storage::get(&ls_channel_key(device_id, slot_id))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// What a device's channel is called: the name its owner gave it, else its
/// own.
///
/// The Devices page saves a name under the channel's slot, whose id is the
/// slug of the channel's own name. Two channels with one slug cannot be told
/// apart that way, so neither takes a name saved for a slot.
#[must_use]
pub fn effective_channel_name(device: &DeviceSummary, channel: &SegmentSummary) -> String {
    let by_slot = || {
        let slot_id = slugify_slot_id(&channel.name);
        let sharing = device
            .segments
            .iter()
            .filter(|other| slugify_slot_id(&other.name) == slot_id)
            .count();
        (sharing <= 1)
            .then(|| load_channel_name(&device.id, &slot_id))
            .flatten()
    };
    load_channel_name(&device.id, &channel.id)
        .or_else(by_slot)
        .unwrap_or_else(|| channel.name.clone())
}

pub fn save_channel_name(device_id: &str, slot_id: &str, default_name: &str, name: &str) {
    let key = ls_channel_key(device_id, slot_id);
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == default_name {
        storage::remove(&key);
    } else {
        storage::set(&key, trimmed);
    }
}
