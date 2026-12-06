use std::collections::HashMap;
use std::sync::Arc;

use hypercolor_types::device::DeviceId;
use hypercolor_types::scene::Zone;

use super::BackendManager;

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
/// Only zones below full brightness have entries, so a scene whose zones
/// all sit at 1.0 builds an empty table and routes exactly as it would
/// with no table at all. The router multiplies the factor into the same
/// linear-light term as the master and device brightness, so a zone at
/// 0.5 dims its outputs exactly as a master brightness of 0.5 would.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneZoneBrightness {
    by_output: HashMap<String, f32>,
}

impl SceneZoneBrightness {
    /// Collect the factor of every LED zone in `zones` below full
    /// brightness. Display zones are left out: a screen's frames reach it
    /// through the display output path, never through the LED router.
    #[must_use]
    pub fn from_zones(zones: &[Zone]) -> Self {
        let mut by_output = HashMap::new();
        for zone in zones.iter().filter(|zone| zone.display_target.is_none()) {
            let brightness = zone.brightness.clamp(0.0, 1.0);
            if brightness >= 1.0 {
                continue;
            }
            for output in &zone.layout.zones {
                by_output.insert(output.id.clone(), brightness);
            }
        }
        Self { by_output }
    }

    /// The factor the zone owning `output_id` applies, 1.0 when none does.
    #[must_use]
    pub fn get(&self, output_id: &str) -> f32 {
        self.by_output.get(output_id).copied().unwrap_or(1.0)
    }

    /// Whether every zone sits at full brightness.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_output.is_empty()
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
        let changed = *self.table != **table;
        self.table = Arc::clone(table);
        if changed {
            self.generation = self.generation.saturating_add(1);
        }
    }

    pub(super) fn get(&self, output_id: &str) -> f32 {
        self.table.get(output_id)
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
