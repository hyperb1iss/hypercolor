//! The effects a reconcile starts.
//!
//! A pass renders the time since the last one, and passes can be skipped in
//! between. An effect that runs on is owed all of that time. One that starts
//! with the pass was not there for it, and begins with the pass's own frame.

use std::collections::{HashMap, HashSet};

use hypercolor_core::spatial::LayerFraming;
use hypercolor_types::effect::EffectId;
use hypercolor_types::layer::{LayerSource, SceneLayer};
use hypercolor_types::scene::{Zone, ZoneId};

use super::super::layer_runtime::LayerRuntimeKey;

/// What decides that a layer has to start over: the effect it runs and the
/// size it renders at.
pub(super) type Running = HashMap<LayerRuntimeKey, (Option<EffectId>, (u32, u32))>;

#[derive(Default)]
pub(super) struct EffectStarts {
    running: Running,
    starting: HashSet<LayerRuntimeKey>,
    /// How long the frame in progress is, while the pass may be owed more.
    frame_secs: Option<f32>,
}

impl EffectStarts {
    pub(super) fn prepare(zones: &[Zone]) -> Running {
        zones
            .iter()
            .filter(|zone| zone.enabled)
            .flat_map(|zone| zone.layers.iter().map(move |layer| (zone, layer)))
            .filter(|(_, layer)| layer.enabled)
            .filter_map(|(zone, layer)| {
                let canvas = (zone.layout.canvas_width, zone.layout.canvas_height);
                let extent = LayerFraming::of(zone, layer).render_extent(canvas)?;
                let effect = match &layer.source {
                    LayerSource::Effect { effect_id, .. } => Some(*effect_id),
                    _ => None,
                };
                Some((LayerRuntimeKey::new(zone.id, layer.id), (effect, extent)))
            })
            .collect()
    }

    /// Take the layers of a reconcile. One that no pass has rendered since an
    /// earlier reconcile is still starting.
    pub(super) fn commit(&mut self, running: Running) {
        let starting = running
            .iter()
            .filter(|(key, effect)| {
                self.starting.contains(*key) || self.running.get(*key) != Some(*effect)
            })
            .map(|(key, _)| *key)
            .collect();
        self.running = running;
        self.starting = starting;
    }

    pub(super) fn clear(&mut self) {
        self.running.clear();
        self.starting.clear();
    }

    pub(super) fn begin_pass(&mut self, frame_secs: f32) {
        self.frame_secs = Some(frame_secs);
    }

    pub(super) fn end_pass(&mut self) {
        self.frame_secs = None;
        self.starting.clear();
    }

    /// The time `layer` renders in a pass that covers `pass_secs`.
    pub(super) fn layer_secs(&self, zone: ZoneId, layer: &SceneLayer, pass_secs: f32) -> f32 {
        self.frame_secs
            .filter(|_| {
                self.starting
                    .contains(&LayerRuntimeKey::new(zone, layer.id))
            })
            .unwrap_or(pass_secs)
    }
}
