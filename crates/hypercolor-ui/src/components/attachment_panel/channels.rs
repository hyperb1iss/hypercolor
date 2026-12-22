//! What a device's channels are called, which of them take components, and
//! which are worth showing before the rest. Pure, so it is unit-tested.

use std::collections::HashMap;

use hypercolor_types::api::devices::SegmentSummary;
use hypercolor_types::attachment::ComponentSlot;
use hypercolor_types::spatial::Output;

use crate::api::{ComponentBindingSummary, DeviceSummary};
use crate::components::device_card::{
    DeviceClass, TopologyShapeKind, classify_device, topology_shape_kind,
};
use crate::layout_utils::channel_name_matches_slot_alias;

/// A list this long or shorter is shown whole.
const SHORT_LIST: usize = 6;

/// One channel of a device, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub slot: ComponentSlot,
    /// The hardware part behind the slot, which is what gets flashed.
    pub segment_id: Option<String>,
    pub shape: TopologyShapeKind,
    /// The driver's name for it, tidied.
    pub name: String,
    /// Whether strips, fans, and the like are plugged into it.
    pub takes_components: bool,
    /// How many components are set up on it now.
    pub components: usize,
}

/// A name without the serial number some hardware puts after it:
/// "iCUE LINK H-Series AIO (0242EC0E0018B364036A7A0100)".
#[must_use]
pub fn tidy_channel_name(name: &str) -> String {
    let name = name.trim();
    let bare = name.rsplit_once(" (").and_then(|(head, tail)| {
        let inside = tail.strip_suffix(')')?;
        (inside.len() >= 12 && inside.chars().all(|c| c.is_ascii_hexdigit())).then_some(head)
    });
    bare.unwrap_or(name).trim().to_owned()
}

/// A library component's name without the light count at its end, which the
/// row shows on its own.
#[must_use]
pub fn component_name(name: &str) -> &str {
    name.rsplit_once(" - ")
        .filter(|(_, tail)| {
            let mut words = tail.split_whitespace();
            words.next().is_some_and(|n| n.parse::<u32>().is_ok())
                && words.next().is_some_and(|unit| {
                    unit.eq_ignore_ascii_case("led") || unit.eq_ignore_ascii_case("leds")
                })
                && words.next().is_none()
        })
        .map_or(name, |(head, _)| head)
}

/// Names drivers give the one part of a device that is all one piece.
const WHOLE_DEVICE: [&str; 2] = ["main", "grid"];

/// Whether a device's lights are built in, so nothing can be plugged in.
fn has_fixed_lights(device: &DeviceSummary) -> bool {
    match classify_device(device) {
        DeviceClass::Keyboard
        | DeviceClass::Mouse
        | DeviceClass::Audio
        | DeviceClass::Display
        | DeviceClass::Memory
        | DeviceClass::SmartLight => true,
        // A controller lights whatever is wired to it. One with a single
        // output calls it "Main" too, and somebody plugged that in.
        DeviceClass::Hub
        | DeviceClass::Controller
        | DeviceClass::NetworkController
        | DeviceClass::Motherboard => false,
        DeviceClass::Other => matches!(
            device.segments.as_slice(),
            [only] if WHOLE_DEVICE.contains(&only.name.to_lowercase().as_str())
        ),
    }
}

fn segment_of<'a>(
    slot: &ComponentSlot,
    segments: &'a [SegmentSummary],
) -> Option<&'a SegmentSummary> {
    segments.iter().find(|segment| {
        channel_name_matches_slot_alias(Some(&slot.id), Some(&segment.id))
            || channel_name_matches_slot_alias(Some(&slot.id), Some(&segment.name))
            || channel_name_matches_slot_alias(Some(&slot.name), Some(&segment.name))
    })
}

/// The channels worth listing for `device`, in the hardware's order. A slot
/// without a light, such as a screen, is not one.
#[must_use]
pub fn device_channels(
    device: &DeviceSummary,
    slots: &[ComponentSlot],
    bindings: &[ComponentBindingSummary],
) -> Vec<Channel> {
    let fixed = has_fixed_lights(device);
    let channels = slots
        .iter()
        .filter(|slot| slot.led_count > 0)
        .map(|slot| {
            let segment = segment_of(slot, &device.segments);
            let components = bindings
                .iter()
                .filter(|binding| binding.slot_id == slot.id)
                .map(|binding| usize::try_from(binding.instances.max(1)).unwrap_or(1))
                .sum();
            let shape = segment.map_or(TopologyShapeKind::Strip, |segment| {
                topology_shape_kind(&segment.topology)
            });
            Channel {
                slot: slot.clone(),
                segment_id: segment.map(|segment| segment.id.clone()),
                shape,
                name: tidy_channel_name(&slot.name),
                takes_components: components > 0
                    || (!fixed && slot.led_count > 1 && shape != TopologyShapeKind::Point),
                components,
            }
        })
        .collect::<Vec<_>>();
    // One built-in part is the device itself, and its Identify already
    // flashes it.
    if let [only] = channels.as_slice()
        && !only.takes_components
    {
        return Vec::new();
    }
    channels
}

/// Which channels to show before "Show more": all of a short list, else the
/// ones in use, else the first few.
#[must_use]
pub fn shown_first(channels: &[Channel]) -> Vec<bool> {
    if channels.len() <= SHORT_LIST {
        return vec![true; channels.len()];
    }
    if channels.iter().any(|channel| channel.components > 0) {
        return channels
            .iter()
            .map(|channel| channel.components > 0)
            .collect();
    }
    (0..channels.len())
        .map(|index| index < SHORT_LIST)
        .collect()
}

/// Names the active layout gives a device's channels, by slot id. An output
/// that stands for one component on a channel is named for the component,
/// so it does not name the channel.
#[must_use]
pub fn layout_channel_names(
    outputs: &[Output],
    layout_device_id: &str,
    device_name: &str,
) -> HashMap<String, String> {
    outputs
        .iter()
        .filter(|output| output.device_id == layout_device_id && output.attachment.is_none())
        .filter_map(|output| {
            let slot = output.zone_name.clone()?;
            // A placed output starts out as "Device · Channel". Without the
            // separator the device's name is part of a longer one.
            let own = output.name.strip_prefix(device_name).and_then(|rest| {
                if rest.is_empty() {
                    return Some(rest);
                }
                rest.strip_prefix(" \u{b7} ")
                    .or_else(|| rest.strip_prefix(": "))
            });
            let name = tidy_channel_name(own.unwrap_or(&output.name));
            (!name.is_empty()).then_some((slot, name))
        })
        .collect()
}
