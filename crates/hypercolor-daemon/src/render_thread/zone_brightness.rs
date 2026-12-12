//! The zone brightness the render thread hands the LED router each frame.

use std::sync::Arc;

use hypercolor_core::device::SceneZoneBrightness;

use super::scene_snapshot::SceneRuntimeSnapshot;
use super::unassigned_output::unassigned_behavior_generation;

#[cfg(test)]
mod tests;

/// The brightness the active scene's zones apply to their outputs, rebuilt
/// only when the scene's resolved zones, their layout previews, or its
/// unassigned behavior change, so a steady frame hands the router the table
/// it already compiled. A transition fades each LED's brightness with its
/// color in the router.
#[derive(Default)]
pub(crate) struct SceneZoneBrightnessCache {
    key: Option<(u64, u64, u64)>,
    table: Arc<SceneZoneBrightness>,
}

impl SceneZoneBrightnessCache {
    /// The factors for this frame.
    pub(crate) fn table(
        &mut self,
        scene_runtime: &SceneRuntimeSnapshot,
    ) -> &Arc<SceneZoneBrightness> {
        let key = (
            scene_runtime.resolved_zones_revision,
            scene_runtime.zone_layout_preview_generation,
            unassigned_behavior_generation(&scene_runtime.unassigned_behavior),
        );
        if self.key != Some(key) {
            self.table = Arc::new(SceneZoneBrightness::from_zones(
                &scene_runtime.resolved_zones,
                &scene_runtime.unassigned_behavior,
            ));
            self.key = Some(key);
        }
        &self.table
    }
}
