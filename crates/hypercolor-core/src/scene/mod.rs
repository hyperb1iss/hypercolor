//! Scene engine — scene lifecycle, transition planning, priority management,
//! and automation rule evaluation.
//!
//! This module is the orchestration layer that sits between the effect
//! pipeline and the event-driven automation system. It manages:
//!
//! - **The rig's zones**: one record per LED zone, shared by every scene.
//! - **Scene CRUD**: create, read, update, delete scenes.
//! - **Activation**: which scene each zone shows, via [`PriorityStack`].
//! - **The live scene**: what the rig shows, composed from the active scenes.
//! - **Transitions**: immutable activation plans via [`TransitionPlan`].
//! - **Automation**: rule evaluation via [`AutomationEngine`].

pub mod automation;
mod display_collisions;
mod layer_scope;
mod live;
pub mod partition;
pub mod priority;
mod rig;
pub mod screens;
pub mod transition;

pub use automation::AutomationEngine;
pub use layer_scope::{
    OutputMove, check_introduced_scope, first_lighting_effect, plan_layer_carry,
    replace_unscoped_layers,
};
pub use live::OwnerChange;
pub use priority::{PriorityStack, StackEntry, ZoneDials};
pub use rig::OutputPlacement;
pub use transition::{
    TransitionIdentity, TransitionPlan, TransitionScope, interpolate_color, interpolate_oklab,
    interpolate_srgb,
};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Result, bail};

use hypercolor_types::api::scene::LayerMove;
use hypercolor_types::control::ControlValue;
use hypercolor_types::device::DeviceId;
use hypercolor_types::effect::{ControlBinding, EffectId, EffectMetadata};
use hypercolor_types::layer::{BlendMode, LayerSource, SceneLayer, SceneLayerId};
use hypercolor_types::library::PresetId;
use hypercolor_types::scene::{
    ColorInterpolation, DisplayFaceTarget, EasingFunction, Scene, SceneId, SceneKind,
    SceneMutationMode, ScenePriority, TransitionSpec, UnassignedBehavior, Zone, ZoneId, ZoneRecord,
    ZoneRole,
};
use hypercolor_types::spatial::SpatialLayout;

use rig::{covered_zones, join_zones, zone_in};

/// The name the rig's primary zone is born with.
pub const DEFAULT_ZONE_NAME: &str = "Main";
/// The description the rig's primary zone is born with.
pub const DEFAULT_ZONE_DESCRIPTION: &str = "The rig's main zone.";

/// Snapshot metadata used by zone recipes. They never claim rig settings
/// or stand-alone display faces, even when they cover the primary zone.
pub const ZONE_ONLY: &str = "hypercolor.zone_only";

/// Error variants for precondition-checked layer mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerMutationError {
    /// No scene exists with the requested id.
    SceneMissing,
    /// The active scene exists but no zone with the given id.
    ZoneMissing,
    /// The zone exists but no layer with the given id.
    LayerMissing { layer_id: SceneLayerId },
    /// The requested layer id already exists in the zone.
    DuplicateLayer { layer_id: SceneLayerId },
    /// The internal layer-stack generation is stale.
    Stale { expected: u64, current: u64 },
    /// The supplied layer payload violates layer-stack invariants.
    InvalidLayer { errors: Vec<String> },
    /// The requested insertion index is outside the current layer stack.
    InvalidIndex { index: usize, len: usize },
    /// The supplied order is not an exact permutation of current layer ids.
    InvalidOrder,
    /// The patch writes control keys an input binding already drives.
    ///
    /// A manual write the next sensor resolution would silently
    /// overwrite is an error, not a race. The caller either drops the
    /// key or clears its binding in the same request.
    ControlBound { keys: Vec<String> },
    /// The layer's scope introduces an output its zone does not hold.
    ///
    /// Only ids a request brings in are checked. An id carried over from
    /// the layer being replaced may name an output that has left the zone.
    ScopeOutputMissing {
        layer_id: SceneLayerId,
        output: String,
    },
    /// A replayed layer move no longer matches the stack: the layer is
    /// not at the slot the move names, or its scope has changed since.
    LayerMoveStale { layer_id: SceneLayerId },
    /// A replayed layer move changes a scope, a zone, or the order of a stack
    /// in a way the outputs its edit moves between zones do not account for.
    LayerMoveUnrelated { layer_id: SceneLayerId },
}

/// Error variants for structural render-zone mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneMutationError {
    /// No scene exists with the requested id.
    SceneMissing,
    /// No zone exists with the requested id.
    ZoneMissing,
    /// No device zone exists with the requested id.
    OutputMissing,
    /// The scene that holds the look or the screen being edited is
    /// snapshot-locked. No edit of what an LED zone is gets this answer, and
    /// neither does a live zone's power or brightness.
    SnapshotLocked,
    /// The requested mutation is invalid for the zone's role.
    InvalidRole { role: ZoneRole },
    /// A placement update carried an output set that does not match the
    /// zone's stored outputs. Adds and drops route through the device
    /// assignment endpoints, not the layout endpoint.
    LayoutOutputMismatch,
    /// Another LED zone of the rig already has this name, compared
    /// case-insensitively after trimming.
    DuplicateName {
        /// The requested name, trimmed.
        name: String,
        /// The zone that already holds it.
        holder: ZoneId,
    },
}

/// Presentation fields that can be patched without touching effects,
/// layers, or device assignment.
#[derive(Debug, Clone, Default)]
pub struct ZoneMetaPatch {
    pub audio: Option<hypercolor_types::scene::ZoneAudio>,
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub color: Option<Option<String>>,
    pub brightness: Option<f32>,
    pub enabled: Option<bool>,
    pub make_primary: Option<bool>,
    /// Move the zone to this position in the rig's zone order, clamped
    /// to the last slot.
    pub index: Option<usize>,
}

// ── SceneManager ────────────────────────────────────────────────────────

/// Immutable resolved scene plan consumed by the render thread.
///
/// The generation and every field in this value describe one admitted
/// control-plane state. Per-frame clocks and transition progress belong
/// to the renderer and are deliberately absent.
#[derive(Debug, Clone)]
pub struct ScenePlanSnapshot {
    pub generation: u64,
    pub active_scene_id: Option<SceneId>,
    pub active_scene_name: Option<String>,
    pub transition: Option<TransitionPlan>,
    pub zones: Arc<[Zone]>,
    pub zones_revision: u64,
    pub unassigned_behavior: hypercolor_types::scene::UnassignedBehavior,
}

/// Central scene lifecycle manager.
///
/// Owns the rig's zones, the scene store, the priority stack, and immutable
/// transition plans. Render-local frame state owns clocks and transition
/// progress.
#[derive(Debug, Clone)]
pub struct SceneManager {
    /// The rig's LED zones, in the rig's order.
    zones: Vec<ZoneRecord>,

    /// All registered scenes, keyed by [`SceneId`]. Each zone a scene covers
    /// is its look joined with a copy of the zone's record; see [`rig`].
    scenes: HashMap<SceneId, Scene>,

    /// The active scenes and the zones each one claims.
    priority_stack: PriorityStack,

    /// What the stack resolves to; see [`Self::active_scene`].
    live: Option<Arc<Scene>>,

    /// Most recently admitted transition plan (if any).
    transition_plan: Option<TransitionPlan>,

    /// Identity source for immutable transition plans.
    transition_epoch: u64,

    /// Cached active zones for cheap frame snapshot reads.
    resolved_zones: Arc<[Zone]>,

    /// Monotonic revision for the active render-zone cache.
    resolved_zones_revision: u64,

    /// Runtime-only default face zones, keyed by display device. Merged
    /// into the active render zones whenever the active scene has no
    /// assigned display zone for that device; never written into scenes.
    default_display_zones: Vec<Zone>,

    /// Every known screen, by the layout device id its output carries.
    /// Runtime state: it says which outputs are screens the engine can
    /// drive and at what size, and is never written into a scene.
    screen_surfaces: screens::ScreenSurfaces,

    /// Screens whose output left a scene's zone while their device was
    /// not known, with the layers that wait for them. Runtime state: it
    /// lasts until the device is seen or the daemon stops.
    waiting_screens: HashMap<SceneId, Vec<screens::WaitingScreen>>,

    /// The stacks each scene has had as outputs moved between zones, so that
    /// moving them back restores it. Runtime state.
    stack_histories: HashMap<SceneId, layer_scope::StackHistory>,

    /// The outputs a membership edit moves between zones, from the plan of
    /// its layer moves until they are applied.
    moving_outputs: Option<Vec<OutputMove>>,
}

impl SceneManager {
    /// Create a new scene manager with no zones and no scenes.
    #[must_use]
    pub fn new() -> Self {
        Self {
            zones: Vec::new(),
            scenes: HashMap::new(),
            priority_stack: PriorityStack::new(),
            live: None,
            transition_plan: None,
            transition_epoch: 0,
            resolved_zones: Arc::default(),
            resolved_zones_revision: 0,
            default_display_zones: Vec::new(),
            screen_surfaces: screens::ScreenSurfaces::new(),
            waiting_screens: HashMap::new(),
            stack_histories: HashMap::new(),
            moving_outputs: None,
        }
    }

    #[must_use]
    pub fn with_default() -> Self {
        Self::with_default_layout(empty_default_spatial_layout())
    }

    /// Create a manager for a rig with one zone, which has this layout, and
    /// the Default scene on it.
    #[must_use]
    pub fn with_default_layout(layout: SpatialLayout) -> Self {
        let mut manager = Self::new();
        let primary = default_primary_zone(layout);
        manager.zones = vec![primary.record()];
        let default = Scene {
            id: SceneId::DEFAULT,
            name: "Default".to_owned(),
            description: Some("Auto-managed default scene.".to_owned()),
            zones: vec![primary],
            zones_revision: 0,
            transition: TransitionSpec {
                duration_ms: 1_000,
                easing: EasingFunction::Linear,
                color_interpolation: ColorInterpolation::Oklab,
            },
            priority: ScenePriority::AMBIENT,
            enabled: true,
            metadata: HashMap::new(),
            unassigned_behavior: hypercolor_types::scene::UnassignedBehavior::Off,
            layout_id: None,
            activation_brightness: None,
            kind: SceneKind::Ephemeral,
            mutation_mode: SceneMutationMode::Live,
        };
        manager.priority_stack.push(StackEntry {
            scene_id: default.id,
            priority: default.priority,
            coverage: BTreeSet::new(),
            screens: true,
            dials: BTreeMap::new(),
        });
        manager.scenes.insert(default.id, default);
        manager.refresh();
        manager
    }

    // ── CRUD ────────────────────────────────────────────────────────

    /// Register a new scene.
    ///
    /// The scene contributes what it shows. What each of its LED zones is,
    /// and their order, is written from the rig, and a display zone takes
    /// its screen's id.
    ///
    /// # Errors
    ///
    /// Refuses an id that is taken, an LED zone the rig does not have, and
    /// anything [`Scene::validate`] does.
    pub fn create(&mut self, scene: Scene) -> Result<()> {
        if self.scenes.contains_key(&scene.id) {
            bail!("scene already exists: {}", scene.id);
        }
        let scene = self.admit(scene)?;
        self.scenes.insert(scene.id, scene);
        Ok(())
    }

    /// Bring a scene from outside into the rig's terms.
    fn admit(&self, mut scene: Scene) -> Result<Scene> {
        let mut seen = HashSet::new();
        for zone in scene.zones.iter().filter(|zone| zone.is_led_zone()) {
            if !self.zones.iter().any(|record| record.id == zone.id) {
                bail!(
                    "scene '{}' names zone '{}' ({}), which this rig does not have",
                    scene.name,
                    zone.name,
                    zone.id
                );
            }
            if !seen.insert(zone.id) {
                bail!("scene '{}' names zone {} twice", scene.name, zone.id);
            }
        }
        screens::adopt_screen_zone_ids(&mut scene);
        scene.zones = join_zones(&self.zones, &scene.zones, scene.id.is_default());
        if let Err(errors) = scene.validate() {
            bail!("scene '{}' is invalid: {}", scene.name, errors.join("; "));
        }
        Ok(scene)
    }

    /// Retrieve a stored scene by ID. For what the rig shows under the
    /// active scene's id, see [`Self::addressed_scene`].
    #[must_use]
    pub fn get(&self, id: &SceneId) -> Option<&Scene> {
        self.scenes.get(id)
    }

    /// List all registered scenes.
    #[must_use]
    pub fn list(&self) -> Vec<&Scene> {
        self.scenes.values().collect()
    }

    /// Replace a stored scene, which contributes what [`Self::create`] says.
    ///
    /// A zone left out is one the scene stops covering, except in the Default
    /// scene, where it gets an empty look. A scene that was active in all it
    /// covered still is; see [`PriorityStack::follow`].
    ///
    /// # Errors
    ///
    /// Refuses an unknown scene, a change of kind, a new name for the Default
    /// scene, and what [`Self::create`] refuses.
    pub fn update(&mut self, scene: Scene) -> Result<()> {
        let Some(existing) = self.scenes.get(&scene.id) else {
            bail!("scene not found: {}", scene.id);
        };
        if existing.kind != scene.kind {
            bail!("scene kind cannot be changed");
        }
        if scene.id.is_default() && scene.name != existing.name {
            bail!("default scene cannot be renamed");
        }
        let scene = self.admit(scene)?;
        self.priority_stack
            .follow(&scene.id, &covered_zones(existing), &covered_zones(&scene));
        self.scenes.insert(scene.id, scene);
        self.refresh();
        Ok(())
    }

    /// Delete a scene by ID. If it was active, each zone it owned goes to
    /// the next scene that covers it. Returns an error if the scene does not
    /// exist.
    pub fn delete(&mut self, id: &SceneId) -> Result<Scene> {
        if id.is_default() {
            bail!("cannot delete default scene");
        }

        let scene = self
            .scenes
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!("scene not found: {id}"))?;

        self.waiting_screens.remove(id);
        self.refresh();

        Ok(scene)
    }

    /// Number of registered scenes.
    #[must_use]
    pub fn scene_count(&self) -> usize {
        self.scenes.len()
    }

    /// Replace effect identities throughout authored and runtime-only scene state.
    ///
    /// The render-zone revision advances even when only an inactive scene
    /// changed, fencing prepared layout publications captured before the
    /// identity rewrite.
    pub fn remap_effect_ids(&mut self, migrations: &HashMap<EffectId, EffectId>) -> usize {
        let mut migrated = 0;
        for scene in self.scenes.values_mut() {
            let mut scene_changed = false;
            for zone in &mut scene.zones {
                let zone_migrated = remap_zone_effect_ids(zone, migrations);
                if zone_migrated > 0 {
                    zone.layers_version = zone.layers_version.saturating_add(1);
                    scene_changed = true;
                    migrated += zone_migrated;
                }
            }
            if scene_changed {
                bump_zones_revision(scene);
            }
        }
        for zone in &mut self.default_display_zones {
            let zone_migrated = remap_zone_effect_ids(zone, migrations);
            if zone_migrated > 0 {
                zone.layers_version = zone.layers_version.saturating_add(1);
                migrated += zone_migrated;
            }
        }
        self.refresh();
        self.invalidate_resolved_zones();
        migrated
    }

    /// Replace persisted layout and physical device identities throughout
    /// authored and runtime-only scene state.
    ///
    /// The render-zone revision advances even when only an inactive scene
    /// changed, fencing prepared layout publications captured before the
    /// identity rewrite.
    ///
    /// When a retargeted display zone lands on a display that already has
    /// a display zone, the pair collapses to one: the zone carrying layers
    /// survives, then the one whose layers were assigned most recently,
    /// then the retargeted zone.
    pub fn remap_device_bindings(
        &mut self,
        layout_device_ids: &HashMap<String, String>,
        physical_device_ids: &HashMap<DeviceId, DeviceId>,
    ) -> usize {
        let mut migrated = self
            .zones
            .iter_mut()
            .map(|record| remap_layout_device_ids(&mut record.layout, layout_device_ids))
            .sum::<usize>();
        for scene in self.scenes.values_mut() {
            let retargeted =
                display_collisions::retargeted_display_zones(&scene.zones, physical_device_ids);
            let mut scene_migrated = scene
                .zones
                .iter_mut()
                .filter(|zone| !zone.is_led_zone())
                .map(|zone| {
                    remap_zone_device_bindings(zone, layout_device_ids, physical_device_ids)
                })
                .sum::<usize>();
            scene_migrated +=
                display_collisions::collapse_retargeted_display_zones(scene, &retargeted);
            // A screen's zone goes by its device, so what was set on it since
            // the activation goes with it.
            for (from, to) in screens::adopt_screen_zone_ids(scene) {
                for entry in self.priority_stack.of_mut(&scene.id) {
                    if let Some(dials) = entry.dials.remove(&from) {
                        entry.dials.insert(to, dials);
                    }
                }
            }
            if scene_migrated > 0 {
                bump_zones_revision(scene);
                migrated += scene_migrated;
            }
        }
        let retargeted_defaults = display_collisions::retargeted_display_zones(
            &self.default_display_zones,
            physical_device_ids,
        );
        migrated += self
            .default_display_zones
            .iter_mut()
            .map(|zone| remap_zone_device_bindings(zone, layout_device_ids, physical_device_ids))
            .sum::<usize>();
        migrated += display_collisions::drop_retargeted_default_duplicates(
            &mut self.default_display_zones,
            &retargeted_defaults,
        );
        if migrated > 0 {
            self.publish_records();
            self.invalidate_resolved_zones();
        }
        migrated
    }

    // ── Looks ───────────────────────────────────────────────────────

    /// Apply an effect to the primary zone, in the scene that owns it. A rig
    /// with no zone gets a primary zone with `full_scope_layout` first.
    pub fn upsert_primary_zone(
        &mut self,
        effect: &EffectMetadata,
        controls: HashMap<String, ControlValue>,
        active_preset_id: Option<PresetId>,
        full_scope_layout: SpatialLayout,
    ) -> Result<&Zone> {
        if self.active_scene_id().is_none() {
            bail!("no active scene");
        }
        if self.zones.is_empty() {
            self.add_zone(default_primary_zone(full_scope_layout).record());
        }
        let primary = self
            .zones
            .iter()
            .find(|zone| zone.role == ZoneRole::Primary)
            .map(|zone| zone.id)
            .ok_or_else(|| anyhow::anyhow!("the rig has no primary zone"))?;
        self.apply_effect_to_zone(primary, effect, controls, active_preset_id)
    }

    /// Choose what outputs that belong to no zone do under a scene. For the
    /// active scene's id that is the scene that owns the primary zone, since
    /// it speaks for them.
    ///
    /// # Errors
    ///
    /// Refuses a missing or locked scene, and a fallback that is not an LED
    /// zone of the rig.
    pub fn set_unassigned_behavior(
        &mut self,
        scene_id: &SceneId,
        behavior: UnassignedBehavior,
    ) -> Result<UnassignedBehavior, ZoneMutationError> {
        let live = self.active_scene_id() == Some(scene_id);
        let speaker = self.rig_owner().filter(|_| live).unwrap_or(*scene_id);
        self.ensure_unlocked(speaker)?;
        if let UnassignedBehavior::Fallback(zone_id) = behavior
            && !self.zones.iter().any(|zone| zone.id == zone_id)
        {
            return Err(ZoneMutationError::ZoneMissing);
        }
        if let Some(scene) = self.scenes.get_mut(&speaker) {
            scene.unassigned_behavior = behavior.clone();
            bump_zones_revision(scene);
        }
        self.refresh();
        if live {
            self.invalidate_resolved_zones();
        }
        Ok(behavior)
    }

    pub fn patch_display_zone_target(
        &mut self,
        zone_id: ZoneId,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
    ) -> Option<&Zone> {
        let zone = self.live_look_mut(zone_id)?;
        let current_target = zone.display_target.clone()?;
        let mut next_target = DisplayFaceTarget {
            blend_mode: blend_mode.unwrap_or(current_target.blend_mode),
            device_id: current_target.device_id,
            opacity: opacity.unwrap_or(current_target.opacity),
        }
        .normalized();
        if !next_target.clone().blends_with_effect() {
            next_target.opacity = 1.0;
        }
        zone.display_target = Some(next_target);
        self.refresh();
        zone_in(self.active_scene()?, zone_id)
    }

    /// Insert a new layer into a zone's stack.
    ///
    /// # Errors
    ///
    /// Beside the stack's own refusals,
    /// [`LayerMutationError::ScopeOutputMissing`] when the layer's scope
    /// names an output the zone does not currently hold.
    pub fn insert_zone_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer: SceneLayer,
        index: Option<usize>,
        expected_version: Option<u64>,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        self.mutate_zone_layers(scene_id, zone_id, expected_version, |zone| {
            if zone.layers.iter().any(|existing| existing.id == layer.id) {
                return Err(LayerMutationError::DuplicateLayer { layer_id: layer.id });
            }
            let layer = layer.normalized();
            if let Err(errors) = layer.validate() {
                return Err(LayerMutationError::InvalidLayer { errors });
            }
            layer_scope::check_introduced_scope(zone, &layer, None)?;
            if let Some(index) = index {
                if index > zone.layers.len() {
                    return Err(LayerMutationError::InvalidIndex {
                        index,
                        len: zone.layers.len(),
                    });
                }
                zone.layers.insert(index, layer);
            } else {
                zone.layers.push(layer);
            }
            Ok(())
        })
    }

    /// Replace one layer in place, keeping its slot in the stack.
    ///
    /// The replacement's scope is taken as given. Ids the replaced layer's
    /// scope already held are carried without a membership check, so a
    /// layer whose output has left the zone can still be edited; any other
    /// id must be a current output of the zone.
    ///
    /// # Errors
    ///
    /// [`LayerMutationError::LayerMissing`] for an unknown layer,
    /// [`LayerMutationError::ScopeOutputMissing`] for a newly named output
    /// the zone does not hold, and the stack's usual refusals.
    pub fn replace_zone_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        layer: SceneLayer,
        expected_version: Option<u64>,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        self.mutate_zone_layers(scene_id, zone_id, expected_version, |zone| {
            let Some(index) = zone.layers.iter().position(|layer| layer.id == layer_id) else {
                return Err(LayerMutationError::LayerMissing { layer_id });
            };
            if layer.id != layer_id && zone.layers.iter().any(|existing| existing.id == layer.id) {
                return Err(LayerMutationError::DuplicateLayer { layer_id: layer.id });
            }
            let layer = layer.normalized();
            if let Err(errors) = layer.validate() {
                return Err(LayerMutationError::InvalidLayer { errors });
            }
            layer_scope::check_introduced_scope(zone, &layer, zone.layers[index].scope.as_ref())?;
            zone.layers[index] = layer;
            Ok(())
        })
    }

    /// Replace a zone's whole-zone layers with one layer, keeping every
    /// scoped layer above it: the same rule an effect apply follows, for
    /// callers that bring their own base layer.
    ///
    /// # Errors
    ///
    /// Refuses a missing target, an invalid or scoped base layer, and an
    /// id a kept layer already uses, before changing the stack.
    pub fn replace_zone_base_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        base: SceneLayer,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        if base.scope.is_some() {
            return Err(LayerMutationError::InvalidLayer {
                errors: vec!["a zone's base layer applies to the whole zone".to_owned()],
            });
        }
        base.validate()
            .map_err(|errors| LayerMutationError::InvalidLayer { errors })?;
        self.mutate_zone_layers(scene_id, zone_id, None, |zone| {
            if zone
                .layers
                .iter()
                .any(|kept| kept.scope.is_some() && kept.id == base.id)
            {
                return Err(LayerMutationError::DuplicateLayer { layer_id: base.id });
            }
            layer_scope::replace_unscoped_layers(zone, base);
            Ok(())
        })
    }

    /// Apply the layer moves of a membership edit, planned or replayed from a
    /// receipt, after that edit's outputs have moved. Then every scene that
    /// had its outputs where they are now gets the stacks it had, unless it
    /// is a live-mode scene on show in all its zones: that one takes exactly
    /// the moves given.
    ///
    /// Returns the moves that describe the stacks as they ended up, which is
    /// the receipt that reverses the edit.
    ///
    /// # Errors
    ///
    /// [`LayerMutationError::LayerMoveStale`] when a layer is not at the
    /// slot its move names with the scope it names, or when the two zones of
    /// a move belong to different scenes, between which no layer moves,
    /// [`LayerMutationError::ScopeOutputMissing`] when a move introduces a
    /// scope id its destination does not hold,
    /// [`LayerMutationError::LayerMoveUnrelated`] when a move is not about
    /// the outputs [`Self::plan_output_moves`] was last given, and the
    /// stack's refusals for an unknown zone, a repeated layer, or an index
    /// out of range. Nothing changes when any move is refused.
    pub fn apply_layer_moves(
        &mut self,
        scene_id: SceneId,
        moves: &[LayerMove],
    ) -> Result<Vec<LayerMove>, LayerMutationError> {
        let scene = self
            .addressed_scene(&scene_id)
            .ok_or(LayerMutationError::SceneMissing)?;
        layer_scope::validate_layer_moves(scene, moves)?;
        for moved in moves {
            let [from, to] =
                [moved.from, moved.to].map(|slot| self.look_scene(scene_id, slot.zone_id));
            if from != to {
                return Err(LayerMutationError::LayerMoveStale {
                    layer_id: moved.layer_id,
                });
            }
        }
        if let Some(outputs) = &self.moving_outputs {
            layer_scope::check_related(scene, moves, outputs)?;
        }
        let moves = self.finish_output_moves(scene_id, moves.to_vec());
        self.refresh();
        Ok(moves)
    }

    pub fn remove_zone_layer(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        expected_version: Option<u64>,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        self.mutate_zone_layers(scene_id, zone_id, expected_version, |zone| {
            let Some(index) = zone.layers.iter().position(|layer| layer.id == layer_id) else {
                return Err(LayerMutationError::LayerMissing { layer_id });
            };
            zone.layers.remove(index);
            Ok(())
        })
    }

    pub fn reorder_zone_layers(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_ids: Vec<SceneLayerId>,
        expected_version: Option<u64>,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        self.mutate_zone_layers(scene_id, zone_id, expected_version, |zone| {
            let current_ids = zone
                .layers
                .iter()
                .map(|layer| layer.id)
                .collect::<HashSet<_>>();
            let requested_ids = layer_ids.iter().copied().collect::<HashSet<_>>();
            if current_ids.len() != zone.layers.len()
                || requested_ids.len() != layer_ids.len()
                || current_ids != requested_ids
            {
                return Err(LayerMutationError::InvalidOrder);
            }

            let mut layers_by_id = zone
                .layers
                .drain(..)
                .map(|layer| (layer.id, layer))
                .collect::<HashMap<_, _>>();
            zone.layers = layer_ids
                .into_iter()
                .map(|layer_id| {
                    layers_by_id
                        .remove(&layer_id)
                        .expect("layer order was validated as an exact permutation")
                })
                .collect();
            Ok(())
        })
    }

    pub fn patch_zone_layer_effect_controls(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        updates: HashMap<String, ControlValue>,
        expected_version: Option<u64>,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        self.mutate_zone_layers(scene_id, zone_id, expected_version, |zone| {
            let Some(layer) = zone.layers.iter_mut().find(|layer| layer.id == layer_id) else {
                return Err(LayerMutationError::LayerMissing { layer_id });
            };
            let LayerSource::Effect { controls, .. } = &mut layer.source else {
                return Err(LayerMutationError::InvalidLayer {
                    errors: vec![format!("layer {layer_id} is not an effect layer")],
                });
            };
            controls.extend(updates);
            Ok(())
        })
    }

    /// Write control values and remove named input bindings in one
    /// mutation (Spec 78 §1.6).
    ///
    /// The two halves are inseparable: a value write to a bound key is
    /// refused with [`LayerMutationError::ControlBound`] unless the same
    /// request clears that binding, so a caller recovering from the
    /// refusal never leaves the layer half-written.
    ///
    /// # Errors
    ///
    /// [`LayerMutationError::ControlBound`] when a written key keeps a
    /// binding this request does not clear, plus the usual missing
    /// scene, zone, layer, and stale-version refusals.
    pub fn patch_zone_layer_controls_and_bindings(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        layer_id: SceneLayerId,
        updates: HashMap<String, ControlValue>,
        clear_bindings: &[String],
        expected_version: Option<u64>,
    ) -> Result<(&Zone, u64), LayerMutationError> {
        self.mutate_zone_layers(scene_id, zone_id, expected_version, |zone| {
            let Some(layer) = zone.layers.iter_mut().find(|layer| layer.id == layer_id) else {
                return Err(LayerMutationError::LayerMissing { layer_id });
            };
            let LayerSource::Effect {
                controls,
                control_bindings,
                ..
            } = &mut layer.source
            else {
                return Err(LayerMutationError::InvalidLayer {
                    errors: vec![format!("layer {layer_id} is not an effect layer")],
                });
            };

            let mut bound: Vec<String> = updates
                .keys()
                .filter(|key| {
                    control_bindings.contains_key(*key)
                        && !clear_bindings.iter().any(|cleared| cleared == *key)
                })
                .cloned()
                .collect();
            if !bound.is_empty() {
                bound.sort();
                return Err(LayerMutationError::ControlBound { keys: bound });
            }

            for key in clear_bindings {
                control_bindings.remove(key);
            }
            controls.extend(updates);
            Ok(())
        })
    }

    #[must_use]
    pub fn remove_display_zones_for_device(&mut self, device_id: DeviceId) -> Vec<(SceneId, Zone)> {
        let removed = self
            .scene_ids()
            .into_iter()
            .filter_map(|id| Some((id, self.take_display_zone(id, device_id)?)))
            .collect::<Vec<_>>();
        if !removed.is_empty() {
            self.refresh();
        }
        removed
    }

    fn take_display_zone(&mut self, scene_id: SceneId, device_id: DeviceId) -> Option<Zone> {
        let scene = self.scenes.get_mut(&scene_id)?;
        let zone_id = scene.display_zone_for(device_id)?.id;
        let index = scene.zones.iter().position(|zone| zone.id == zone_id)?;
        bump_zones_revision(scene);
        Some(scene.zones.remove(index))
    }

    pub fn patch_zone_controls(
        &mut self,
        zone_id: ZoneId,
        updates: HashMap<String, ControlValue>,
    ) -> Option<&Zone> {
        let zone = self.live_look_mut(zone_id)?;
        let mut effect_layers = zone.layers.iter().enumerate().filter_map(|(index, layer)| {
            matches!(layer.source, LayerSource::Effect { .. }).then_some(index)
        });
        let index = effect_layers.next()?;
        if effect_layers.next().is_some() {
            return None;
        }
        let LayerSource::Effect { controls, .. } = &mut zone.layers[index].source else {
            unreachable!("selected layer must be an effect layer");
        };
        controls.extend(updates);
        zone.layers_version = zone.layers_version.saturating_add(1);
        zone.controls_version = zone.controls_version.saturating_add(1);
        self.refresh();
        zone_in(self.active_scene()?, zone_id)
    }

    /// Apply an effect to a zone, in the scene that owns it. Sets the
    /// zone's effect, controls, and preset, and turns it on. The zone must
    /// already exist: an effect apply never creates one.
    pub fn apply_effect_to_zone(
        &mut self,
        zone_id: ZoneId,
        effect: &EffectMetadata,
        controls: HashMap<String, ControlValue>,
        active_preset_id: Option<PresetId>,
    ) -> Result<&Zone> {
        let zone = self
            .live_look_mut(zone_id)
            .ok_or_else(|| anyhow::anyhow!("zone {zone_id:?} is not in the live scene"))?;
        if zone.role == ZoneRole::Display {
            anyhow::bail!("zone {zone_id:?} is a display face, not an LED zone");
        }
        let control_bindings = carried_control_bindings(zone, effect.id);
        replace_effect_layer_stack(
            zone,
            effect.id,
            controls,
            control_bindings,
            active_preset_id,
        );
        zone.enabled = true;
        // Preserve the internal control generation for compatibility
        // observers. Wire clients are fenced by the replacement's new
        // immutable layer id and the scene document revision.
        zone.controls_version = zone.controls_version.saturating_add(1);
        self.refresh();
        self.active_scene()
            .and_then(|scene| zone_in(scene, zone_id))
            .ok_or_else(|| anyhow::anyhow!("zone vanished after effect apply"))
    }

    /// Stop a zone's lighting: remove every layer except those whose
    /// scope names only screens the zone currently holds, so a screen's
    /// face survives the stop gesture the way a display zone's does. A
    /// scope that also names an LED output, or an output that has left the
    /// zone, marks the layer as lighting and it is removed. The exception
    /// is a face waiting for its device: its screen left before the device
    /// was known, so its scope names no output, and it is kept.
    pub fn clear_zone_effect(&mut self, zone_id: ZoneId) -> Option<&Zone> {
        let owner = self.zone_owner(zone_id)?;
        let waiting = self
            .waiting_screens
            .get(&owner)
            .into_iter()
            .flatten()
            .filter(|screen| screen.held.zone_id == zone_id)
            .flat_map(|screen| screen.layers.iter().copied())
            .collect::<Vec<_>>();
        let zone = self.live_look_mut(zone_id)?;
        if layer_scope::clear_lighting_layers(zone, &waiting) {
            zone.layers_version = zone.layers_version.saturating_add(1);
        }
        // Keep the internal generation aligned with the cleared source.
        zone.controls_version = zone.controls_version.saturating_add(1);
        self.refresh();
        zone_in(self.active_scene()?, zone_id)
    }

    /// Edit a zone's stack in the named scene, or in the scene that owns the
    /// zone when the named scene is the active one.
    fn mutate_zone_layers<F>(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        expected_version: Option<u64>,
        mutate: F,
    ) -> Result<(&Zone, u64), LayerMutationError>
    where
        F: FnOnce(&mut Zone) -> Result<(), LayerMutationError>,
    {
        if !self.scenes.contains_key(&scene_id) {
            return Err(LayerMutationError::SceneMissing);
        }
        let zone = self
            .look_mut(scene_id, zone_id)
            .ok_or(LayerMutationError::ZoneMissing)?;
        if let Some(expected) = expected_version
            && expected != zone.layers_version
        {
            return Err(LayerMutationError::Stale {
                expected,
                current: zone.layers_version,
            });
        }

        mutate(zone)?;
        zone.layers_version = zone.layers_version.saturating_add(1);
        let new_version = zone.layers_version;

        self.refresh();
        let current = self
            .addressed_scene(&scene_id)
            .and_then(|scene| zone_in(scene, zone_id))
            .ok_or(LayerMutationError::ZoneMissing)?;
        Ok((current, new_version))
    }

    // ── Screens ─────────────────────────────────────────────────────

    /// Replace the table of known screens. Returns whether it changed.
    pub fn set_screen_surfaces(&mut self, surfaces: screens::ScreenSurfaces) -> bool {
        if self.screen_surfaces == surfaces {
            return false;
        }
        self.screen_surfaces = surfaces;
        self.refresh();
        true
    }

    /// Every known screen, by the layout device id its output carries.
    #[must_use]
    pub fn screen_surfaces(&self) -> &screens::ScreenSurfaces {
        &self.screen_surfaces
    }

    /// Where a screen's stack lives in the live scene.
    #[must_use]
    pub fn active_screen_stack(&self, device_id: DeviceId) -> Option<screens::ScreenStack<'_>> {
        self.active_scene()
            .map(|scene| screens::screen_stack(scene, &self.screen_surfaces, device_id))
    }

    /// The view of one known screen in a scene.
    #[must_use]
    pub fn screen_view(
        &self,
        scene_id: &SceneId,
        device_id: DeviceId,
    ) -> Option<screens::ScreenView> {
        let scene = self.addressed_scene(scene_id)?;
        screens::screen_view(scene, &self.screen_surfaces, device_id)
    }

    /// The views a scene lists. See [`screens::screen_views`].
    #[must_use]
    pub fn screen_views(&self, scene_id: &SceneId) -> Vec<screens::ScreenView> {
        self.addressed_scene(scene_id)
            .map_or_else(Vec::new, |scene| {
                screens::screen_views(scene, &self.screen_surfaces)
            })
    }

    /// The screen a zone id is the view of, when it is one.
    #[must_use]
    pub fn screen_of_view(&self, scene_id: &SceneId, zone_id: ZoneId) -> Option<DeviceId> {
        let scene = self.addressed_scene(scene_id)?;
        screens::known_screens(&self.screen_surfaces)
            .into_iter()
            .map(|surface| surface.device_id)
            .filter(|device_id| scene.display_zone_for(*device_id).is_none())
            .find(|device_id| screens::screen_zone_id(*device_id) == zone_id)
    }

    /// Rewrite a scene's stored display zones into screen layers where the
    /// result is exact. See [`screens::convert_legacy_display_zones`].
    pub fn convert_legacy_display_zones(
        &mut self,
        scene_id: &SceneId,
    ) -> screens::ScreenConversion {
        let Some(scene) = self.scenes.get_mut(scene_id) else {
            return screens::ScreenConversion::default();
        };
        let report = screens::convert_legacy_display_zones(scene, &self.screen_surfaces);
        if report.changed() {
            self.refresh();
        }
        report
    }

    /// The outputs the rig's zones hold, to settle a write against. Empty
    /// when no zone places a screen.
    #[must_use]
    pub fn screen_placements(&self) -> screens::ScreenPlacements {
        let held = screens::screen_placements(&self.zones);
        if held.screens.is_empty() {
            return screens::ScreenPlacements::default();
        }
        held
    }

    /// Put every known screen's stack where its placement says it belongs,
    /// given the outputs the rig held before the write being settled. See
    /// [`screens::settle_screens`].
    ///
    /// The active scenes are settled on every write. A write that moved a
    /// screen is settled in every scene, since it moved in all of them. The
    /// report lists what changed in the scenes that show somewhere.
    ///
    /// A screen whose output left while its device was unknown is kept
    /// here and offered again on every later settle, so a face dropped by
    /// a realign before its device was discovered is stored for it as soon
    /// as the device is.
    pub fn settle_screens(
        &mut self,
        held_before: &screens::ScreenPlacements,
    ) -> screens::ScreenSettle {
        let moved = screens::screen_placements(&self.zones).screens != held_before.screens;
        let showing = self
            .zones
            .iter()
            .filter_map(|zone| self.zone_owner(zone.id))
            .chain(self.active_scene_id().copied())
            .collect::<HashSet<_>>();
        let mut settled = screens::ScreenSettle::default();
        for id in self.scene_ids() {
            let waiting = self.waiting_screens.remove(&id).unwrap_or_default();
            if !moved && waiting.is_empty() && !self.priority_stack.contains(&id) {
                continue;
            }
            let Some(scene) = self.scenes.get_mut(&id) else {
                continue;
            };
            let report = screens::settle_screens(
                scene,
                &self.zones,
                &self.screen_surfaces,
                held_before,
                &waiting,
            );
            if !report.waiting.is_empty() {
                self.waiting_screens.insert(id, report.waiting.clone());
            }
            settled.absorb(report, showing.contains(&id));
        }
        if settled.changed() {
            self.refresh();
        }
        settled
    }

    /// Make sure a scene stores a display zone for a known screen, and
    /// return its id. For the active scene's id that is the scene
    /// [`Self::screen_owner`] names.
    ///
    /// This is the stack of a screen that no zone places: with no output
    /// to scope a layer to, its layers are stored as a display zone, the
    /// spelling every build has read. The zone takes the screen's view id,
    /// so a client that addressed the empty view keeps the same zone, and
    /// conversion later keeps the same renderer.
    ///
    /// # Errors
    ///
    /// Refuses a missing or snapshot-locked scene, and
    /// [`ZoneMutationError::OutputMissing`] for a device that is not a
    /// known screen.
    pub fn ensure_display_zone(
        &mut self,
        scene_id: &SceneId,
        device_id: DeviceId,
    ) -> Result<ZoneId, ZoneMutationError> {
        let surface = self
            .screen_surfaces
            .values()
            .find(|surface| surface.device_id == device_id)
            .cloned()
            .ok_or(ZoneMutationError::OutputMissing)?;
        let holder = self.screen_scene(*scene_id, device_id);
        self.ensure_unlocked(holder)?;
        let scene = self
            .scenes
            .get_mut(&holder)
            .ok_or(ZoneMutationError::SceneMissing)?;
        if let Some(zone) = scene.display_zone_for(device_id) {
            return Ok(zone.id);
        }
        let zone = screens::stored_display_zone(&surface);
        let zone_id = zone.id;
        scene.zones.push(zone);
        bump_zones_revision(scene);
        self.refresh();
        Ok(zone_id)
    }

    /// The stored scene that a write naming `scene_id` and a screen lands in.
    fn screen_scene(&self, scene_id: SceneId, device_id: DeviceId) -> SceneId {
        self.screen_owner(device_id)
            .filter(|_| self.active_scene_id() == Some(&scene_id))
            .unwrap_or(scene_id)
    }

    /// Make one face the whole stack of a scene's stored display zone,
    /// creating the zone when the scene has none for the screen. Input
    /// bindings carry over when the face is the one already there.
    ///
    /// # Errors
    ///
    /// As [`Self::ensure_display_zone`].
    pub fn write_display_zone_face(
        &mut self,
        scene_id: &SceneId,
        device_id: DeviceId,
        effect: &EffectMetadata,
        controls: HashMap<String, ControlValue>,
        target: DisplayFaceTarget,
    ) -> Result<&Zone, ZoneMutationError> {
        let zone_id = self.ensure_display_zone(scene_id, device_id)?;
        let zone = self
            .look_mut(*scene_id, zone_id)
            .ok_or(ZoneMutationError::ZoneMissing)?;
        let control_bindings = carried_control_bindings(zone, effect.id);
        replace_effect_layer_stack(zone, effect.id, controls, control_bindings, None);
        zone.display_target = Some(screens::normalize_face_target(target));
        zone.enabled = true;
        zone.controls_version = zone.controls_version.saturating_add(1);
        zone.layers_version = zone.layers_version.saturating_add(1);
        self.refresh();
        self.addressed_scene(scene_id)
            .and_then(|scene| zone_in(scene, zone_id))
            .ok_or(ZoneMutationError::ZoneMissing)
    }

    /// Remove a scene's stored display zone for one device. For the active
    /// scene's id that is the zone the screen shows.
    pub fn remove_legacy_display_zone(
        &mut self,
        scene_id: &SceneId,
        device_id: DeviceId,
    ) -> Option<Zone> {
        let holder = self.screen_scene(*scene_id, device_id);
        let removed = self.take_display_zone(holder, device_id)?;
        self.refresh();
        Some(removed)
    }

    /// Rewrite one zone's layer stack in place.
    ///
    /// This is the door for writes that are about one screen and have to
    /// touch the zone that places it: the closure edits the stack, and the
    /// result is checked for duplicate ids and invalid layers before it
    /// stands. Scope ids are not re-checked; the screen adapters only
    /// write ids the zone already holds.
    ///
    /// # Errors
    ///
    /// The closure's own refusal, or [`LayerMutationError::InvalidLayer`]
    /// when the edited stack is not valid. Nothing changes on a refusal.
    pub fn edit_zone_layers<T>(
        &mut self,
        scene_id: SceneId,
        zone_id: ZoneId,
        edit: impl FnOnce(&mut Zone) -> Result<T, LayerMutationError>,
    ) -> Result<T, LayerMutationError> {
        let mut outcome = None;
        self.mutate_zone_layers(scene_id, zone_id, None, |zone| {
            let mut candidate = zone.clone();
            let value = edit(&mut candidate)?;
            for layer in &mut candidate.layers {
                *layer = layer.normalized();
            }
            candidate
                .validate_layers()
                .map_err(|errors| LayerMutationError::InvalidLayer { errors })?;
            zone.layers = candidate.layers;
            outcome = Some(value);
            Ok(())
        })?;
        outcome.ok_or(LayerMutationError::ZoneMissing)
    }

    // ── Default display faces (spec 69 §3.6) ───────────────────────

    /// Install or update the runtime default face zone for a display.
    ///
    /// The zone's identity is keyed by its display target's device; updates
    /// keep the existing [`ZoneId`] so effect slots stay stable. The zone
    /// only reaches the active render zones while the active scene has no
    /// assigned display zone for the same device.
    pub fn set_default_display_zone(&mut self, mut zone: Zone) {
        let Some(device_id) = zone.display_target.as_ref().map(|target| target.device_id) else {
            return;
        };
        if let Some(existing) = self.default_display_zones.iter_mut().find(|zone| {
            zone.display_target
                .as_ref()
                .is_some_and(|target| target.device_id == device_id)
        }) {
            zone.id = existing.id;
            *existing = zone;
        } else {
            self.default_display_zones.push(zone);
        }
        self.refresh();
    }

    /// Remove the runtime default face zone for a display, if present.
    pub fn remove_default_display_zone(&mut self, device_id: DeviceId) -> bool {
        let before = self.default_display_zones.len();
        self.default_display_zones.retain(|zone| {
            zone.display_target
                .as_ref()
                .is_none_or(|target| target.device_id != device_id)
        });
        let removed = self.default_display_zones.len() != before;
        if removed {
            self.refresh();
        }
        removed
    }

    /// Every runtime default face zone, in insertion order.
    ///
    /// A default hidden behind an assigned display zone never reaches
    /// the resolved render zones, so a caller comparing scene state
    /// for concurrent modification has to read the set directly.
    #[must_use]
    pub fn default_display_zones(&self) -> &[Zone] {
        &self.default_display_zones
    }

    /// The runtime default face zone registered for a display, if any.
    #[must_use]
    pub fn default_display_zone_for(&self, device_id: DeviceId) -> Option<&Zone> {
        self.default_display_zones.iter().find(|zone| {
            zone.display_target
                .as_ref()
                .is_some_and(|target| target.device_id == device_id)
        })
    }
}

#[must_use]
pub fn default_primary_zone(layout: SpatialLayout) -> Zone {
    Zone {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: DEFAULT_ZONE_NAME.to_owned(),
        description: Some(DEFAULT_ZONE_DESCRIPTION.to_owned()),
        layers: Vec::new(),
        layout,
        brightness: 1.0,
        enabled: true,
        color: None,
        display_target: None,
        role: ZoneRole::Primary,
        controls_version: 0,
        layers_version: 0,
    }
}

fn bump_zones_revision(scene: &mut Scene) {
    scene.zones_revision = scene.zones_revision.saturating_add(1);
}

fn remap_zone_effect_ids(zone: &mut Zone, migrations: &HashMap<EffectId, EffectId>) -> usize {
    zone.layers
        .iter_mut()
        .map(|layer| match &mut layer.source {
            LayerSource::Effect { effect_id, .. } => {
                let Some(canonical_id) = migrations.get(effect_id).copied() else {
                    return 0;
                };
                *effect_id = canonical_id;
                1
            }
            LayerSource::Media { .. }
            | LayerSource::ScreenRegion { .. }
            | LayerSource::WebViewport { .. }
            | LayerSource::ColorFill { .. } => 0,
        })
        .sum()
}

fn remap_layout_device_ids(
    layout: &mut SpatialLayout,
    layout_device_ids: &HashMap<String, String>,
) -> usize {
    let mut migrated = 0;
    for output in &mut layout.zones {
        if let Some(canonical) = layout_device_ids.get(&output.device_id) {
            output.device_id.clone_from(canonical);
            migrated += 1;
        }
    }
    migrated
}

fn remap_zone_device_bindings(
    zone: &mut Zone,
    layout_device_ids: &HashMap<String, String>,
    physical_device_ids: &HashMap<DeviceId, DeviceId>,
) -> usize {
    let mut migrated = remap_layout_device_ids(&mut zone.layout, layout_device_ids);
    if let Some(target) = zone.display_target.as_mut()
        && let Some(canonical) = physical_device_ids.get(&target.device_id)
    {
        target.device_id = *canonical;
        migrated += 1;
    }
    migrated
}

fn empty_default_spatial_layout() -> SpatialLayout {
    SpatialLayout {
        id: "default".to_owned(),
        name: "Default Layout".to_owned(),
        description: None,
        canvas_width: 640,
        canvas_height: 480,
        zones: Vec::new(),
        default_sampling_mode: hypercolor_types::spatial::SamplingMode::Bilinear,
        default_edge_behavior: hypercolor_types::spatial::EdgeBehavior::Clamp,
        version: 1,
    }
}

/// Replace a zone's whole-zone layers with a freshly identified effect
/// layer. Scoped layers stay above it: a keyboard's own layer or a
/// screen's face survives a change of base effect.
fn replace_effect_layer_stack(
    zone: &mut Zone,
    effect_id: EffectId,
    controls: HashMap<String, ControlValue>,
    control_bindings: HashMap<String, ControlBinding>,
    preset_id: Option<PresetId>,
) {
    layer_scope::replace_unscoped_layers(
        zone,
        SceneLayer::from_effect(
            SceneLayerId::new(),
            effect_id,
            controls,
            control_bindings,
            preset_id,
        ),
    );
    zone.layers_version = zone.layers_version.saturating_add(1);
}

/// The input bindings a re-applied effect keeps: those of the whole-zone
/// effect layer it replaces, when that layer runs the same effect.
fn carried_control_bindings(zone: &Zone, effect_id: EffectId) -> HashMap<String, ControlBinding> {
    match layer_scope::base_effect_layer(zone).map(|layer| &layer.source) {
        Some(LayerSource::Effect {
            effect_id: current,
            control_bindings,
            ..
        }) if *current == effect_id => control_bindings.clone(),
        _ => HashMap::new(),
    }
}

impl Default for SceneManager {
    fn default() -> Self {
        Self::new()
    }
}

// ── Scene Builder Helpers ───────────────────────────────────────────────

/// Create a minimal scene for testing and prototyping.
///
/// This is not part of the public API — it's a convenience for tests
/// and internal use.
#[must_use]
pub fn make_scene(name: &str) -> Scene {
    use hypercolor_types::scene::{ColorInterpolation, EasingFunction, TransitionSpec};

    Scene {
        id: SceneId::new(),
        name: name.to_string(),
        description: None,
        zones: Vec::new(),
        zones_revision: 0,
        transition: TransitionSpec {
            duration_ms: 1000,
            easing: EasingFunction::Linear,
            color_interpolation: ColorInterpolation::Oklab,
        },
        priority: ScenePriority::USER,
        enabled: true,
        metadata: HashMap::new(),
        unassigned_behavior: hypercolor_types::scene::UnassignedBehavior::Off,
        layout_id: None,
        activation_brightness: None,
        kind: SceneKind::Named,
        mutation_mode: SceneMutationMode::Live,
    }
}
