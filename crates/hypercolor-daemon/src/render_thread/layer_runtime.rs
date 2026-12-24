use std::collections::{HashMap, HashSet};

use hypercolor_types::event::{HypercolorEvent, LayerHealth};
use hypercolor_types::layer::SceneLayerId;
use hypercolor_types::scene::{SceneId, Zone, ZoneId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LayerRuntimeKey {
    pub(crate) zone_id: ZoneId,
    pub(crate) layer_id: SceneLayerId,
}

impl LayerRuntimeKey {
    pub(crate) const fn new(zone_id: ZoneId, layer_id: SceneLayerId) -> Self {
        Self { zone_id, layer_id }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LayerRuntimeState {
    scene_id: SceneId,
    health: LayerHealth,
}

#[derive(Debug, Clone)]
struct PendingLayerHealthEvent {
    scene_id: SceneId,
    key: LayerRuntimeKey,
    health: LayerHealth,
    /// The effect error behind a layer that just failed.
    effect_error: Option<HypercolorEvent>,
}

#[derive(Debug, Default)]
pub(crate) struct LayerRuntimeRegistry {
    states: HashMap<LayerRuntimeKey, LayerRuntimeState>,
    pending: Vec<PendingLayerHealthEvent>,
}

pub(crate) struct PreparedLayerRuntimeRegistry {
    states: HashMap<LayerRuntimeKey, LayerRuntimeState>,
    pending: Vec<PendingLayerHealthEvent>,
}

impl LayerRuntimeRegistry {
    pub(crate) fn prepare_reconcile(
        &self,
        active_scene_id: Option<SceneId>,
        zones: &[Zone],
    ) -> Result<PreparedLayerRuntimeRegistry, std::collections::TryReserveError> {
        let scene_id = active_scene_id.unwrap_or(SceneId::DEFAULT);
        let active_keys = active_layer_keys(zones);
        let mut states = HashMap::new();
        states.try_reserve(active_keys.len())?;
        for (key, state) in &self.states {
            if active_keys.contains(key) && state.scene_id == scene_id {
                states.insert(*key, state.clone());
            }
        }
        let mut pending = Vec::new();
        pending.try_reserve(self.pending.len())?;
        pending.extend(
            self.pending
                .iter()
                .filter(|event| active_keys.contains(&event.key) && event.scene_id == scene_id)
                .cloned(),
        );
        Ok(PreparedLayerRuntimeRegistry { states, pending })
    }

    pub(crate) fn commit_reconcile(&mut self, prepared: PreparedLayerRuntimeRegistry) {
        self.states = prepared.states;
        self.pending = prepared.pending;
    }

    pub(crate) fn clear(&mut self) {
        self.states.clear();
        self.pending.clear();
    }

    pub(crate) fn note_health(
        &mut self,
        active_scene_id: Option<SceneId>,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        health: LayerHealth,
    ) {
        self.note_effect_health(active_scene_id, zone_id, layer_id, health, || None);
    }

    /// Record a layer's health and, when it changed, the effect error to
    /// publish with it. A layer that stays failed publishes neither again.
    pub(crate) fn note_effect_health(
        &mut self,
        active_scene_id: Option<SceneId>,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        health: LayerHealth,
        effect_error: impl FnOnce() -> Option<HypercolorEvent>,
    ) {
        let scene_id = active_scene_id.unwrap_or(SceneId::DEFAULT);
        let key = LayerRuntimeKey::new(zone_id, layer_id);
        if self
            .states
            .get(&key)
            .is_some_and(|state| state.scene_id == scene_id && state.health == health)
        {
            return;
        }

        self.states.insert(
            key,
            LayerRuntimeState {
                scene_id,
                health: health.clone(),
            },
        );
        self.pending
            .retain(|event| event.scene_id != scene_id || event.key != key);
        self.pending.push(PendingLayerHealthEvent {
            scene_id,
            key,
            health,
            effect_error: effect_error(),
        });
    }

    pub(crate) fn drain_events(&mut self) -> Vec<HypercolorEvent> {
        self.pending
            .drain(..)
            .flat_map(|event| {
                let health = HypercolorEvent::LayerHealthChanged {
                    scene_id: event.scene_id,
                    zone_id: event.key.zone_id,
                    layer_id: event.key.layer_id,
                    health: event.health,
                };
                std::iter::once(health).chain(event.effect_error)
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.states.len()
    }

    #[cfg(test)]
    pub(crate) fn health(&self, key: LayerRuntimeKey) -> Option<&LayerHealth> {
        self.states.get(&key).map(|state| &state.health)
    }
}

fn active_layer_keys(zones: &[Zone]) -> HashSet<LayerRuntimeKey> {
    zones
        .iter()
        .filter(|zone| zone.enabled)
        .flat_map(|zone| {
            zone.layers
                .iter()
                .filter(|layer| layer.enabled)
                .map(|layer| LayerRuntimeKey::new(zone.id, layer.id))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use hypercolor_types::effect::EffectId;
    use hypercolor_types::layer::SceneLayer;
    use hypercolor_types::spatial::{EdgeBehavior, SamplingMode, SpatialLayout};
    use uuid::Uuid;

    use super::*;

    fn sample_zone() -> Zone {
        let effect_id = EffectId::from(Uuid::now_v7());
        Zone {
            audio: hypercolor_types::scene::ZoneAudio::Rig,
            id: ZoneId::new(),
            name: "Layer Runtime".into(),
            description: None,
            layers: vec![SceneLayer::from_effect(
                SceneLayerId::new(),
                effect_id,
                HashMap::new(),
                HashMap::new(),
                None,
            )],
            layout: SpatialLayout {
                id: "layer-runtime".into(),
                name: "Layer Runtime".into(),
                description: None,
                canvas_width: 4,
                canvas_height: 4,
                zones: Vec::new(),
                default_sampling_mode: SamplingMode::Bilinear,
                default_edge_behavior: EdgeBehavior::Clamp,
                version: 1,
            },
            brightness: 1.0,
            enabled: true,
            color: None,
            display_target: None,
            role: hypercolor_types::scene::ZoneRole::Custom,
            controls_version: 0,
            layers_version: 0,
        }
    }

    #[test]
    fn layer_health_events_coalesce_per_layer() {
        let zone = sample_zone();
        let layer_id = zone.layers[0].id;
        let mut registry = LayerRuntimeRegistry::default();

        registry.note_health(
            Some(SceneId::DEFAULT),
            zone.id,
            layer_id,
            LayerHealth::Loading,
        );
        registry.note_health(
            Some(SceneId::DEFAULT),
            zone.id,
            layer_id,
            LayerHealth::Active,
        );

        let events = registry.drain_events();

        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            HypercolorEvent::LayerHealthChanged {
                health: LayerHealth::Active,
                ..
            }
        ));
    }

    #[test]
    fn unchanged_layer_health_does_not_emit_again() {
        let zone = sample_zone();
        let layer_id = zone.layers[0].id;
        let mut registry = LayerRuntimeRegistry::default();

        registry.note_health(
            Some(SceneId::DEFAULT),
            zone.id,
            layer_id,
            LayerHealth::Active,
        );
        assert_eq!(registry.drain_events().len(), 1);
        registry.note_health(
            Some(SceneId::DEFAULT),
            zone.id,
            layer_id,
            LayerHealth::Active,
        );

        assert!(registry.drain_events().is_empty());
    }

    #[test]
    fn removed_layers_clear_runtime_state() {
        let zone = sample_zone();
        let key = LayerRuntimeKey::new(zone.id, zone.layers[0].id);
        let mut registry = LayerRuntimeRegistry::default();
        registry.note_health(
            Some(SceneId::DEFAULT),
            key.zone_id,
            key.layer_id,
            LayerHealth::Active,
        );

        let prepared = registry
            .prepare_reconcile(Some(SceneId::DEFAULT), &[])
            .expect("empty layer runtime should prepare");
        registry.commit_reconcile(prepared);

        assert_eq!(registry.len(), 0);
        assert_eq!(registry.health(key), None);
    }
}
