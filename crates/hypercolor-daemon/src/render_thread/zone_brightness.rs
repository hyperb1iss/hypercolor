//! The zone brightness the render thread hands the LED router each frame.

use std::sync::Arc;

use hypercolor_core::device::SceneZoneBrightness;

use super::scene_snapshot::SceneRuntimeSnapshot;
use super::unassigned_output::unassigned_behavior_generation;

#[cfg(test)]
mod tests;

/// The brightness the active scene's zones apply to their outputs.
///
/// The scene's own table is rebuilt only when its resolved zones, their
/// layout previews, or its unassigned behavior change, so a steady frame
/// hands the router the table it already compiled. Activation swaps the
/// resolved zones to the new scene at once while colors blend for the
/// transition's duration, so during a transition the router gets the
/// crossfade from the factors it showed when the transition began to the
/// new scene's, by the same eased progress the colors use.
#[derive(Default)]
pub(crate) struct SceneZoneBrightnessCache {
    key: Option<(u64, u64, u64)>,
    /// The active scene's own factors.
    target: Arc<SceneZoneBrightness>,
    /// The factors handed to the router on the latest frame.
    shown: Arc<SceneZoneBrightness>,
    fade: Option<ZoneBrightnessFade>,
}

struct ZoneBrightnessFade {
    epoch: u64,
    /// The factors the router showed when the transition began.
    from: Arc<SceneZoneBrightness>,
    /// The target `differs` was judged against, and whether a crossfade to
    /// it routes any output differently from the target alone.
    judged: Arc<SceneZoneBrightness>,
    differs: bool,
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
            self.target = Arc::new(SceneZoneBrightness::from_zones(
                &scene_runtime.resolved_zones,
                &scene_runtime.unassigned_behavior,
            ));
            self.key = Some(key);
        }

        let Some(transition) = scene_runtime.active_transition.as_ref() else {
            self.fade = None;
            if !Arc::ptr_eq(&self.shown, &self.target) {
                self.shown = Arc::clone(&self.target);
            }
            return &self.shown;
        };

        if self
            .fade
            .as_ref()
            .is_none_or(|fade| fade.epoch != transition.epoch)
        {
            self.fade = Some(ZoneBrightnessFade {
                epoch: transition.epoch,
                from: Arc::clone(&self.shown),
                judged: Arc::clone(&self.target),
                differs: SceneZoneBrightness::crossfade_differs(&self.shown, &self.target),
            });
        }
        let Some(fade) = self.fade.as_mut() else {
            return &self.shown;
        };
        if !Arc::ptr_eq(&fade.judged, &self.target) {
            fade.judged = Arc::clone(&self.target);
            fade.differs = SceneZoneBrightness::crossfade_differs(&fade.from, &self.target);
        }
        self.shown = if fade.differs {
            Arc::new(SceneZoneBrightness::crossfade(
                &fade.from,
                &self.target,
                transition.eased_progress,
            ))
        } else {
            Arc::clone(&self.target)
        };
        &self.shown
    }
}
