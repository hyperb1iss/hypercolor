//! Leptos-free rules behind the Studio zone tab strip.
//!
//! Which tabs fit and which fold into the overflow menu, where a reordered
//! zone lands in the scene's full zone order, how the keyboard moves
//! between tabs, which zones may be deleted, and how identical screen
//! names are told apart. Kept free of `leptos` so the contract is
//! exercised from `tests/studio_tab_model_tests.rs`.

use hypercolor_types::scene::ZoneRole;

use crate::api::{ApiError, SceneSummary, ZoneResource};
use crate::zones::surface::zone_display_name;

/// Why a zone cannot be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteBlock {
    /// The primary zone is permanent.
    Primary,
    /// The rig keeps at least one LED zone.
    LastZone,
    /// The zone is not an LED zone of the rig.
    Missing,
}

impl DeleteBlock {
    /// Plain-words reason, shown on the disabled menu item.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Primary => "The main zone can't be deleted",
            Self::LastZone => "The last zone can't be deleted",
            Self::Missing => "This zone is no longer there",
        }
    }
}

/// Whether the LED zone `zone_id` may be deleted.
///
/// # Errors
/// Returns the [`DeleteBlock`] that forbids the delete.
pub fn deletable(zones: &[ZoneResource], zone_id: &str) -> Result<(), DeleteBlock> {
    let led_zones = zones
        .iter()
        .filter(|zone| zone.role != ZoneRole::Display)
        .count();
    let zone = zones
        .iter()
        .find(|zone| zone.role != ZoneRole::Display && zone.id.to_string() == zone_id)
        .ok_or(DeleteBlock::Missing)?;
    if zone.role == ZoneRole::Primary {
        Err(DeleteBlock::Primary)
    } else if led_zones <= 1 {
        Err(DeleteBlock::LastZone)
    } else {
        Ok(())
    }
}

/// Distinct physical devices a zone claims outputs from.
#[must_use]
pub fn zone_device_count(zone: &ZoneResource) -> usize {
    let mut seen: Vec<&str> = Vec::new();
    for member in &zone.members {
        if !seen.contains(&member.device_id.as_str()) {
            seen.push(member.device_id.as_str());
        }
    }
    seen.len()
}

/// The confirmation shown before deleting a zone that takes something with
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletePrompt {
    /// The question: "Delete 'Keyboard'?"
    pub title: String,
    /// The consequence: "1 device becomes unassigned. 2 saved scenes lose
    /// what they show here."
    pub detail: String,
}

/// The confirmation for deleting a zone, or `None` when nothing goes with
/// it and it deletes straight away (with undo). `scene_count` is how many
/// saved scenes cover the zone: their layers for it go too, and an undo
/// brings back only what the zone shows now.
#[must_use]
pub fn delete_prompt(
    zone_name: &str,
    device_count: usize,
    scene_count: usize,
) -> Option<DeletePrompt> {
    let devices = match device_count {
        0 => None,
        1 => Some("1 device becomes unassigned.".to_owned()),
        count => Some(format!("{count} devices become unassigned.")),
    };
    let scenes = match scene_count {
        0 => None,
        1 => Some("1 saved scene loses what it shows here.".to_owned()),
        count => Some(format!("{count} saved scenes lose what they show here.")),
    };
    let losses: Vec<String> = devices.into_iter().chain(scenes).collect();
    (!losses.is_empty()).then(|| DeletePrompt {
        title: format!("Delete \u{2018}{zone_name}\u{2019}?"),
        detail: losses.join(" "),
    })
}

/// [`delete_prompt`] for the zone `zone_id` of `zones`, against the saved
/// scenes `scenes`. `None` as well for a zone that is gone.
#[must_use]
pub fn zone_delete_prompt(
    zones: &[ZoneResource],
    scenes: &[SceneSummary],
    zone_id: &str,
) -> Option<DeletePrompt> {
    let zone = zones.iter().find(|zone| zone.id.to_string() == zone_id)?;
    let covering = scenes
        .iter()
        .filter(|scene| scene.covers.contains(&zone.id))
        .count();
    delete_prompt(
        &zone_display_name(&zone.name, zone.role),
        zone_device_count(zone),
        covering,
    )
}

/// What to ask before deleting a zone after all: `now` is what goes with it
/// as the rig and the library are at this moment, and `asked` what the person
/// agreed to. `None` when there is nothing to ask that they were not asked.
#[must_use]
pub fn ask_again(asked: Option<&DeletePrompt>, now: Option<DeletePrompt>) -> Option<DeletePrompt> {
    now.filter(|now| asked != Some(now))
}

/// Where a reordered zone lands among the other LED zones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReorderTarget {
    /// Immediately before this LED zone.
    Before(String),
    /// After the last LED zone.
    AfterLast,
}

/// The target for nudging `moving` one tab left (`delta < 0`) or right
/// (`delta > 0`). `None` at either edge, where the move is a no-op.
#[must_use]
pub fn nudge_target(led_ids: &[String], moving: &str, delta: isize) -> Option<ReorderTarget> {
    let position = led_ids.iter().position(|id| id == moving)?;
    let next = position.checked_add_signed(delta)?;
    if next >= led_ids.len() || next == position {
        return None;
    }
    let others: Vec<&String> = led_ids.iter().filter(|id| *id != moving).collect();
    Some(others.get(next).map_or(ReorderTarget::AfterLast, |id| {
        ReorderTarget::Before((*id).clone())
    }))
}

/// The `PatchZoneRequest::index` that realizes `target` for `moving`.
///
/// `order` is the scene's FULL zone list as `(zone id, is an LED zone)`
/// pairs, Screens included. The daemon removes the zone and reinserts it
/// at the index, so the index is computed against the list without it.
/// `None` when either zone is unknown or the move changes nothing.
#[must_use]
pub fn full_zone_index(
    order: &[(&str, bool)],
    moving: &str,
    target: &ReorderTarget,
) -> Option<usize> {
    let current = order.iter().position(|(id, _)| *id == moving)?;
    let without: Vec<&(&str, bool)> = order.iter().filter(|(id, _)| *id != moving).collect();
    let index = match target {
        ReorderTarget::Before(anchor) => without.iter().position(|(id, _)| *id == anchor)?,
        ReorderTarget::AfterLast => without
            .iter()
            .rposition(|(_, is_led)| *is_led)
            .map_or(0, |last| last + 1),
    };
    (index != current).then_some(index)
}

/// [`full_zone_index`] over the scene's zone resources.
#[must_use]
pub fn zone_move_index(
    zones: &[ZoneResource],
    moving: &str,
    target: &ReorderTarget,
) -> Option<usize> {
    let ids: Vec<String> = zones.iter().map(|zone| zone.id.to_string()).collect();
    let order: Vec<(&str, bool)> = zones
        .iter()
        .zip(&ids)
        .map(|(zone, id)| (id.as_str(), zone.role != ZoneRole::Display))
        .collect();
    full_zone_index(&order, moving, target)
}

/// How many tab centers sit left of `pointer_x`: the insertion slot a drag
/// release points at, among the tabs other than the dragged one.
#[must_use]
pub fn drop_slot(pointer_x: f64, centers: &[f64]) -> usize {
    centers.iter().filter(|center| **center < pointer_x).count()
}

/// The reorder a tab drag describes. `visible` is the rendered tab order
/// (overflowed tabs absent), `slot` the insertion point among the visible
/// tabs other than `dragged`, and `led_ids` every LED zone in order.
/// A drop past the last visible tab lands right after it, ahead of any
/// tabs folded into the overflow menu.
#[must_use]
pub fn drag_target(
    visible: &[String],
    dragged: &str,
    slot: usize,
    led_ids: &[String],
) -> Option<ReorderTarget> {
    let others: Vec<&String> = visible.iter().filter(|id| *id != dragged).collect();
    if let Some(anchor) = others.get(slot) {
        return Some(ReorderTarget::Before((*anchor).clone()));
    }
    let last = others.last()?;
    let rest: Vec<&String> = led_ids.iter().filter(|id| *id != dragged).collect();
    let after_last = rest.iter().position(|id| id == last)? + 1;
    Some(rest.get(after_last).map_or(ReorderTarget::AfterLast, |id| {
        ReorderTarget::Before((*id).clone())
    }))
}

/// How many zone tabs fit in `available` pixels before the tail folds
/// into an overflow button `more_button` wide. Never below one, so the
/// active tab always shows.
#[must_use]
pub fn fit_tab_count(
    available: f64,
    count: usize,
    min_tab: f64,
    gap: f64,
    more_button: f64,
) -> usize {
    if count == 0 {
        return 0;
    }
    let step = min_tab + gap;
    let all = count as f64 * step - gap;
    if all <= available {
        return count;
    }
    // Each kept tab costs its width plus the gap after it, the last of
    // those gaps separating it from the overflow button.
    let room = (available - more_button).max(0.0);
    let fit = (room / step).floor() as usize;
    fit.clamp(1, count.saturating_sub(1).max(1))
}

/// Split `count` tabs into the rendered ones and the overflowed tail. The
/// active tab always renders: when it falls in the tail it takes the last
/// visible slot, and the tab it displaces joins the overflow menu.
#[must_use]
pub fn split_overflow(
    count: usize,
    active: Option<usize>,
    visible: usize,
) -> (Vec<usize>, Vec<usize>) {
    if visible >= count {
        return ((0..count).collect(), Vec::new());
    }
    let visible = visible.max(1);
    let mut shown: Vec<usize> = (0..visible).collect();
    if let Some(active) = active.filter(|active| *active >= visible && *active < count)
        && let Some(slot) = shown.last_mut()
    {
        *slot = active;
    }
    let hidden = (0..count).filter(|index| !shown.contains(index)).collect();
    (shown, hidden)
}

/// A fresh zone's name: "New zone", then "New zone 2" and up, skipping any
/// name already in the scene (compared case-insensitively).
#[must_use]
pub fn next_zone_name(existing: &[&str]) -> String {
    let taken = |candidate: &str| {
        existing
            .iter()
            .any(|name| name.trim().eq_ignore_ascii_case(candidate))
    };
    if !taken("New zone") {
        return "New zone".to_owned();
    }
    (2_usize..)
        .map(|n| format!("New zone {n}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| "New zone".to_owned())
}

/// Labels for a scene's screens, in order, from the names they carry. A
/// unique name stands. Repeated names take an ordinal ("Lian Li LCD 2")
/// counted within the repeats.
#[must_use]
pub fn screen_labels(names: &[String]) -> Vec<String> {
    let base = |name: &String| name.trim().to_owned();
    names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let name = base(name);
            if names.iter().filter(|other| base(other) == name).count() < 2 {
                return name;
            }
            let ordinal = names[..=index]
                .iter()
                .filter(|other| base(other) == name)
                .count();
            format!("{name} {ordinal}")
        })
        .collect()
}

/// The toast for a zone write the daemon refused, in words: `what` is the
/// action ("Couldn't reorder zones"). A daemon that predates zone moves
/// rejects `index` as an unknown field, which gets its own explanation;
/// other request-shape rejections never surface serde's text.
#[must_use]
pub fn describe_zone_failure(what: &str, error: &ApiError) -> String {
    match error {
        ApiError::Http {
            message: Some(message),
            ..
        } if message.contains("unknown field `index`") => {
            "This installation can't reorder zones yet. Update Hypercolor to reorder.".to_owned()
        }
        ApiError::Http {
            message: Some(message),
            ..
        } if message.starts_with("Failed to deserialize") => {
            format!("{what}: Hypercolor didn't accept the request")
        }
        ApiError::Http {
            message: Some(message),
            ..
        } => format!("{what}: {}", message.trim_end_matches('.')),
        ApiError::Http { status, .. } => format!("{what} (HTTP {status})"),
        ApiError::Network(_) => format!("{what}: Hypercolor could not be reached"),
        ApiError::Parse(_) | ApiError::Serialize(_) => {
            format!("{what}: Hypercolor sent an unexpected reply")
        }
    }
}

/// Identity swatches offered by a tab's Color menu. Zone colors are data
/// the scene stores as hex; they tint a tab's dot and never its chrome.
pub const ZONE_COLOR_PRESETS: [(&str, &str); 8] = [
    ("Purple", "#e135ff"),
    ("Cyan", "#80ffea"),
    ("Coral", "#ff6ac1"),
    ("Green", "#50fa7b"),
    ("Yellow", "#f1fa8c"),
    ("Blue", "#82aaff"),
    ("Orange", "#ff9e64"),
    ("Red", "#ff6363"),
];

/// Whether a key pressed inside the zone menu's brightness slider is the
/// slider's rather than the menu's. Left and Right step the slider and
/// Page Up and Page Down take bigger steps; Up and Down, Home and End move
/// between menu items as they do everywhere else in the menu, except that
/// Shift with Up or Down is the slider's ten-step jump. Every key but Tab
/// typed into the slider's value field stays in the field.
#[must_use]
pub fn menu_slider_keeps_key(key: &str, shift: bool, in_text_entry: bool) -> bool {
    if in_text_entry {
        return key != "Tab";
    }
    matches!(key, "ArrowLeft" | "ArrowRight" | "PageUp" | "PageDown")
        || (shift && matches!(key, "ArrowUp" | "ArrowDown"))
}

/// Whether the zone menu offers Brightness. A lone LED zone's brightness
/// is the global brightness the sidebar already holds, so the item waits
/// for a second LED zone; screens do not count (Design 73).
#[must_use]
pub fn zone_menu_offers_brightness(zones: &[ZoneResource]) -> bool {
    crate::zones::surface::multi_led_zone(zones)
}
