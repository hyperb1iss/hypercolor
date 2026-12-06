use std::collections::HashMap;
use std::sync::Arc;

use hypercolor_types::device::DeviceId;
use hypercolor_types::scene::{UnassignedBehavior, Zone};

use super::BackendManager;
use super::routing::is_unassigned_output_id;

#[derive(Default)]
pub(super) struct DeviceOutputBrightness {
    overrides: HashMap<DeviceId, f32>,
    generation: u64,
}

impl DeviceOutputBrightness {
    pub(super) fn set(&mut self, device_id: DeviceId, brightness: f32) {
        let normalized = brightness.clamp(0.0, 1.0);
        let changed = if normalized >= 0.999 {
            self.overrides.remove(&device_id).is_some()
        } else {
            self.overrides
                .insert(device_id, normalized)
                .is_none_or(|previous| previous.to_bits() != normalized.to_bits())
        };
        if changed {
            self.generation = self.generation.saturating_add(1);
        }
    }

    pub(super) fn value(&self, device_id: DeviceId) -> f32 {
        self.overrides.get(&device_id).copied().unwrap_or(1.0)
    }

    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }
}

/// The brightness each scene zone applies to the outputs it owns, keyed by
/// output id.
///
/// Every LED zone output has an entry, full brightness included, so a
/// crossfade can tell an output both scenes hold from one only the old or
/// only the new scene holds. The router multiplies the factor into the
/// same linear-light term as the master and device brightness, so a zone
/// at 0.5 dims its outputs exactly as a master brightness of 0.5 would,
/// and a zone at 1.0 encodes exactly as it would with no table at all.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneZoneBrightness {
    by_output: HashMap<String, f32>,
    /// The factor for outputs no zone holds. They show the fallback zone's
    /// picture when the scene names one, so they take its brightness too.
    unassigned: f32,
}

impl Default for SceneZoneBrightness {
    fn default() -> Self {
        Self {
            by_output: HashMap::new(),
            unassigned: 1.0,
        }
    }
}

impl SceneZoneBrightness {
    /// Collect the factor of every LED zone output in `zones`, and the
    /// factor `unassigned` paints the outputs no zone holds with. Display
    /// zones are left out: a screen's frames reach it through the display
    /// output path, never through the LED router.
    #[must_use]
    pub fn from_zones(zones: &[Zone], unassigned: &UnassignedBehavior) -> Self {
        let led_zones = || zones.iter().filter(|zone| zone.display_target.is_none());
        let by_output = led_zones()
            .flat_map(|zone| {
                let brightness = zone.brightness.clamp(0.0, 1.0);
                zone.layout
                    .zones
                    .iter()
                    .map(move |output| (output.id.clone(), brightness))
            })
            .collect();
        let unassigned = match unassigned {
            UnassignedBehavior::Fallback(zone_id) => led_zones()
                .find(|zone| zone.id == *zone_id)
                .map_or(1.0, |zone| zone.brightness.clamp(0.0, 1.0)),
            UnassignedBehavior::Off | UnassignedBehavior::Hold => 1.0,
        };
        Self {
            by_output,
            unassigned,
        }
    }

    /// The factor the zone owning `output_id` applies, 1.0 when none does.
    #[must_use]
    pub fn get(&self, output_id: &str) -> f32 {
        self.by_output.get(output_id).copied().unwrap_or(1.0)
    }

    /// The factor for the outputs no zone holds.
    #[must_use]
    pub const fn unassigned(&self) -> f32 {
        self.unassigned
    }

    /// Whether every output routes at full brightness.
    #[must_use]
    pub fn is_full_brightness(&self) -> bool {
        self.unassigned >= 1.0 && self.by_output.values().all(|factor| *factor >= 1.0)
    }

    /// The factors `progress` of the way through a crossfade from `from`
    /// to `to`, by the same eased progress the colors blend with.
    ///
    /// An output both scenes hold moves from its old factor to its new
    /// one. An output only the old scene holds keeps its old factor while
    /// its color fades out, and one only the new scene holds takes its new
    /// factor while its color fades in, so neither flashes brighter than
    /// either scene ever showed it.
    #[must_use]
    pub fn crossfade(from: &Self, to: &Self, progress: f32) -> Self {
        let progress = progress.clamp(0.0, 1.0);
        let lerp = |start: f32, end: f32| (end - start).mul_add(progress, start);
        let mut by_output = to
            .by_output
            .iter()
            .map(|(output_id, &end)| {
                let factor = from
                    .by_output
                    .get(output_id)
                    .map_or(end, |&start| lerp(start, end));
                (output_id.clone(), factor)
            })
            .collect::<HashMap<_, _>>();
        for (output_id, &start) in &from.by_output {
            by_output.entry(output_id.clone()).or_insert(start);
        }
        Self {
            by_output,
            unassigned: lerp(from.unassigned, to.unassigned),
        }
    }

    /// Whether a crossfade from `from` to `to` routes any output at a
    /// factor other than the one `to` alone gives it. When it does not,
    /// the fade can hand the router `to` as it is.
    #[must_use]
    pub fn crossfade_differs(from: &Self, to: &Self) -> bool {
        !from.agrees_with(to)
    }

    /// Whether the router would route every output at the same factor
    /// under either table, whichever outputs each one lists.
    #[must_use]
    pub fn routes_like(&self, other: &Self) -> bool {
        self.agrees_with(other) && other.agrees_with(self)
    }

    /// Whether every factor this table lists, and its unassigned factor,
    /// is the one `other` gives the same output.
    fn agrees_with(&self, other: &Self) -> bool {
        self.unassigned.to_bits() == other.unassigned.to_bits()
            && self
                .by_output
                .iter()
                .all(|(output_id, factor)| factor.to_bits() == other.get(output_id).to_bits())
    }
}

#[derive(Default)]
pub(super) struct SceneZoneBrightnessState {
    table: Arc<SceneZoneBrightness>,
    generation: u64,
}

impl SceneZoneBrightnessState {
    /// Adopt `table`, advancing the generation only when its factors
    /// differ from the ones already held. The pointer check keeps a frame
    /// that hands back the cached table from comparing any contents.
    fn set(&mut self, table: &Arc<SceneZoneBrightness>) {
        if Arc::ptr_eq(&self.table, table) {
            return;
        }
        let changed = !self.table.routes_like(table);
        self.table = Arc::clone(table);
        if changed {
            self.generation = self.generation.saturating_add(1);
        }
    }

    /// The factor for the output `output_id` names: its zone's, or the
    /// fallback factor for a transient output no zone holds. The zone comes
    /// first because an authored id may look like a transient one.
    pub(super) fn factor(&self, output_id: &str) -> f32 {
        match self.table.by_output.get(output_id) {
            Some(&factor) => factor,
            None if is_unassigned_output_id(output_id) => self.table.unassigned(),
            None => 1.0,
        }
    }

    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }
}

impl BackendManager {
    /// Configure software output brightness for a physical device.
    pub fn set_device_output_brightness(&mut self, device_id: DeviceId, brightness: f32) {
        self.output_brightness.set(device_id, brightness);
    }

    /// Read the configured software output brightness for a physical device.
    #[must_use]
    pub fn device_output_brightness(&self, device_id: DeviceId) -> f32 {
        self.output_brightness.value(device_id)
    }

    /// Monotonic generation for software output-brightness state changes.
    #[must_use]
    pub const fn output_brightness_generation(&self) -> u64 {
        self.output_brightness.generation()
    }

    /// Set the brightness the active scene's zones apply to their outputs.
    ///
    /// The factors are compiled into the routing plan, so a frame pays
    /// nothing for them; a table whose factors differ from the current
    /// ones rebuilds the plan once and changes the routed output
    /// signature. Only [`write_frame_with_brightness`] applies them, the
    /// same path that applies the master brightness.
    ///
    /// [`write_frame_with_brightness`]: Self::write_frame_with_brightness
    pub fn set_scene_zone_brightness(&mut self, table: &Arc<SceneZoneBrightness>) {
        self.scene_zone_brightness.set(table);
    }
}
