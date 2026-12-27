//! HAL-owned attachment profile rules for protocol-specific slot topology.

use hypercolor_types::attachment::{
    ComponentBinding, ComponentCategory, ComponentSlot, DeviceComponentProfile,
};
use hypercolor_types::device::{
    ConnectionType, DeviceInfo, DeviceTopologyHint, DriverTransportKind,
};

const PRISM_S_PROTOCOL_ID: &str = "prismrgb/prism-s";
const NOLLIE32_PROTOCOL_ID: &str = "nollie/nollie-32";
const NOLLIE32_NOS2_PROTOCOL_IDS: &[&str] = &["nollie/nollie-32-nos2", "nollie/nollie-32-nos2-alt"];

/// How drivers name the segment of an open ARGB header, before its number.
const HEADER_NAMES: &[&str] = &[
    "ARGB Channel ",
    "ARGB Header ",
    "Channel ",
    "D_LED",
    "External Channel",
];

/// Whether a segment is a header that anything can be plugged into.
///
/// Nothing may follow the number. "Channel 2 Hue 2 Strip 10 LED" is an
/// accessory its controller already identified.
fn is_open_header(segment_name: &str) -> bool {
    HEADER_NAMES
        .iter()
        .filter_map(|name| segment_name.strip_prefix(name))
        .any(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
}

#[must_use]
pub fn effective_attachment_slots(
    device: &DeviceInfo,
    bindings: &[ComponentBinding],
) -> Vec<ComponentSlot> {
    let mut slots = device.default_attachment_profile().slots;
    augment_generic_channel_categories(device, &mut slots);
    append_nollie32_cable_slots(device, &mut slots);
    normalize_prism_s_slot_offsets(device, bindings, &mut slots);
    normalize_nollie32_slot_offsets(device, bindings, &mut slots);
    slots
}

pub fn normalize_attachment_profile_slots(
    device: &DeviceInfo,
    profile: &mut DeviceComponentProfile,
) {
    augment_generic_channel_categories(device, &mut profile.slots);
    append_nollie32_cable_slots(device, &mut profile.slots);
    normalize_prism_s_slot_offsets(device, &profile.bindings, &mut profile.slots);
    normalize_nollie32_slot_offsets(device, &profile.bindings, &mut profile.slots);
}

/// Offer fan, AIO, heatsink, and ring templates on strip slots that are really
/// ARGB headers.
///
/// A controller with open headers (Nollie, Corsair Lighting Node, ASUS and
/// Gigabyte motherboards) reports each one as a strip because it cannot see
/// what is plugged in. The same is true one level up for any bridged
/// controller: the bridge relays whatever zone shape the external server
/// reports, and OpenRGB models hub channels as resizable strips. In both
/// cases the person wiring the rig knows a fan ring hangs off the header, so
/// the slot must accept fan-class templates or the only way to bind one is a
/// category-relabelled clone.
fn augment_generic_channel_categories(device: &DeviceInfo, slots: &mut [ComponentSlot]) {
    let bridged = device.origin.transport == DriverTransportKind::Bridge;
    // A Hue light strip can be called "Channel 3" as well.
    let has_headers = device.connection_type != ConnectionType::Network;
    for slot in slots.iter_mut().filter(|slot| {
        (bridged || has_headers && is_open_header(&slot.name))
            && slot
                .suggested_categories
                .contains(&ComponentCategory::Strip)
    }) {
        for category in [
            ComponentCategory::Fan,
            ComponentCategory::Aio,
            ComponentCategory::Heatsink,
            ComponentCategory::Ring,
        ] {
            if !slot.suggested_categories.contains(&category) {
                slot.suggested_categories.push(category);
            }
        }
    }
}

fn normalize_prism_s_slot_offsets(
    device: &DeviceInfo,
    bindings: &[ComponentBinding],
    slots: &mut [ComponentSlot],
) {
    if !has_protocol(device, PRISM_S_PROTOCOL_ID) {
        return;
    }

    let has_enabled_atx = bindings
        .iter()
        .any(|binding| binding.enabled && binding.slot_id == "atx-strimer");
    let has_enabled_gpu = bindings
        .iter()
        .any(|binding| binding.enabled && binding.slot_id == "gpu-strimer");

    if !has_enabled_gpu || has_enabled_atx {
        return;
    }

    if let Some(slot) = slots.iter_mut().find(|slot| slot.id == "gpu-strimer") {
        slot.led_start = 0;
    }
}

fn append_nollie32_cable_slots(device: &DeviceInfo, slots: &mut Vec<ComponentSlot>) {
    if !is_nollie32_protocol(device) {
        return;
    }

    let main_leds = device
        .segments
        .iter()
        .filter(|segment| matches!(segment.topology, DeviceTopologyHint::Strip))
        .map(|segment| segment.led_count)
        .sum::<u32>();

    if !slots.iter().any(|slot| slot.id == "atx-strimer") {
        slots.push(ComponentSlot {
            id: "atx-strimer".to_owned(),
            name: "ATX Strimer".to_owned(),
            led_start: main_leds,
            led_count: 120,
            suggested_categories: vec![ComponentCategory::Strimer, ComponentCategory::Matrix],
            allowed_templates: vec!["lian-li-atx-strimer".to_owned()],
            allow_custom: true,
        });
    }

    if !slots.iter().any(|slot| slot.id == "gpu-strimer") {
        slots.push(ComponentSlot {
            id: "gpu-strimer".to_owned(),
            name: "GPU Strimer".to_owned(),
            led_start: main_leds.saturating_add(120),
            led_count: 162,
            suggested_categories: vec![ComponentCategory::Strimer, ComponentCategory::Matrix],
            allowed_templates: vec![
                "lian-li-gpu-strimer-4x27".to_owned(),
                "lian-li-gpu-strimer-6x27".to_owned(),
            ],
            allow_custom: true,
        });
    }
}

fn normalize_nollie32_slot_offsets(
    device: &DeviceInfo,
    bindings: &[ComponentBinding],
    slots: &mut [ComponentSlot],
) {
    if !is_nollie32_protocol(device) {
        return;
    }

    let main_leds = device
        .segments
        .iter()
        .filter(|segment| matches!(segment.topology, DeviceTopologyHint::Strip))
        .map(|segment| segment.led_count)
        .sum::<u32>();
    let has_enabled_atx = bindings
        .iter()
        .any(|binding| binding.enabled && binding.slot_id == "atx-strimer");

    if let Some(slot) = slots.iter_mut().find(|slot| slot.id == "atx-strimer") {
        slot.led_start = main_leds;
    }
    if let Some(slot) = slots.iter_mut().find(|slot| slot.id == "gpu-strimer") {
        slot.led_start = if has_enabled_atx {
            main_leds.saturating_add(120)
        } else {
            main_leds
        };
    }
}

fn has_protocol(device: &DeviceInfo, protocol_id: &str) -> bool {
    device.origin.protocol_id.as_deref() == Some(protocol_id)
}

fn is_nollie32_protocol(device: &DeviceInfo) -> bool {
    has_protocol(device, NOLLIE32_PROTOCOL_ID)
        || device
            .origin
            .protocol_id
            .as_deref()
            .is_some_and(|value| NOLLIE32_NOS2_PROTOCOL_IDS.contains(&value))
}
