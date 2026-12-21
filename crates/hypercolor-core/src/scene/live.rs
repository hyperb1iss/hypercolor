//! Which scene each zone shows, and the live scene those answers add up to.
//!
//! Every activation has an entry in the [`PriorityStack`] that says which
//! zones it claims. A zone shows the look of the highest entry that covers
//! it, and that entry's scene owns the zone. The live scene is the active
//! scene's identity over every zone of the rig, each with the look of its
//! owner.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{Result, anyhow, bail, ensure};

use hypercolor_types::device::DeviceId;
use hypercolor_types::scene::{
    Scene, SceneId, ScenePriority, TransitionSpec, Zone, ZoneId, ZoneRole,
};

use super::rig::{covered_zones, zone_in, zone_in_mut};
use super::transition::ZoneFade;
use super::{
    PriorityStack, SceneManager, ScenePlanSnapshot, StackEntry, TransitionPlan, ZoneDials, screens,
};

/// The zones a change of the stack handed from one scene to another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerChange {
    /// Every zone whose owner changed, in rig order.
    pub zones: Vec<ZoneId>,
    /// Whether the primary zone is one of them, so that another scene now
    /// speaks for unassigned outputs and unplaced screens.
    pub primary: bool,
}

/// Whether an entry has anything to show: a zone it covers, or a screen its
/// scene stores a display zone for.
fn speaks(entry: &StackEntry, scene: &Scene) -> bool {
    scene.id.is_default()
        || !entry.coverage.is_empty()
        || (entry.screens && scene.zones.iter().any(|zone| !zone.is_led_zone()))
}

impl SceneManager {
    // ── Activation ──────────────────────────────────────────────────

    /// Activate a scene for every zone it holds a look for.
    ///
    /// The scene goes to the top of its priority in all of them, as it was
    /// saved, wherever it was active before. `transition_override` takes the
    /// place of the scene's own transition.
    ///
    /// Activating the Default scene takes off every scene a user put on.
    ///
    /// # Errors
    ///
    /// Refuses an unknown scene, and one that covers no zone and stores no
    /// screen: it would be active and change nothing.
    pub fn activate(
        &mut self,
        id: &SceneId,
        transition_override: Option<TransitionSpec>,
    ) -> Result<OwnerChange> {
        let coverage = covered_zones(self.stored(id)?);
        self.claim(id, coverage, true, transition_override)
    }

    /// Activate a scene for some of the zones it holds a look for. Every other
    /// zone stays as it is: the scenes in it, their order, and its dials. That
    /// goes for a zone this scene is already active in, over or beneath
    /// another.
    ///
    /// The display zones the scene stores come along when the primary zone is
    /// among `zones`, or when `zones` is all the scene covers. Otherwise they
    /// stay where they are: with the activation that brought them, or off.
    ///
    /// # Errors
    ///
    /// As [`Self::activate`], and refuses a zone the scene has no look for.
    pub fn activate_zones(
        &mut self,
        id: &SceneId,
        zones: &[ZoneId],
        transition_override: Option<TransitionSpec>,
    ) -> Result<OwnerChange> {
        let scene = self.stored(id)?;
        ensure!(!zones.is_empty(), "no zone of '{}' was named", scene.name);
        let held = covered_zones(scene);
        if let Some(zone_id) = zones.iter().find(|id| !held.contains(id)) {
            bail!("scene '{}' has no look for zone {zone_id}", scene.name);
        }
        let coverage = zones.iter().copied().collect::<BTreeSet<_>>();
        let screens = coverage == held
            || self
                .zones
                .iter()
                .any(|zone| zone.role == ZoneRole::Primary && coverage.contains(&zone.id));
        self.claim(id, coverage, screens, transition_override)
    }

    fn claim(
        &mut self,
        id: &SceneId,
        coverage: BTreeSet<ZoneId>,
        screens: bool,
        transition_override: Option<TransitionSpec>,
    ) -> Result<OwnerChange> {
        let scene = self.stored(id)?;
        let spec = transition_override.unwrap_or_else(|| scene.transition.clone());
        let entry = StackEntry {
            scene_id: *id,
            priority: scene.priority,
            coverage,
            screens,
            dials: BTreeMap::new(),
        };
        ensure!(
            speaks(&entry, scene),
            "scene '{}' covers no zone of this rig",
            scene.name
        );
        // A stored screen starts over with the screens, or with the zone that
        // places it.
        let shown = scene
            .zones
            .iter()
            .filter(|zone| {
                zone.display_target.as_ref().is_some_and(|target| {
                    entry.screens
                        || self
                            .speaking_zone(self.active_scene(), target.device_id)
                            .is_some_and(|id| entry.coverage.contains(&id))
                })
            })
            .map(|zone| zone.id)
            .collect::<BTreeSet<_>>();

        let from = self.active_scene_id().copied();
        let change = self.restack(|stack| {
            // The Default scene is on always, beneath every other, so putting
            // it on takes the zones from the scenes that are over it. One
            // that outranks what a user puts on keeps them.
            if entry.scene_id.is_default() {
                stack.retain_mut(|held| {
                    if !held.scene_id.is_default() && held.priority <= ScenePriority::USER {
                        held.coverage.retain(|id| !entry.coverage.contains(id));
                        held.screens &= !entry.screens;
                    }
                    true
                });
            } else {
                for held in stack.of_mut(&entry.scene_id) {
                    held.dials.retain(|id, _| !shown.contains(id));
                }
                stack.push(entry);
            }
        });
        // An activation that takes no zone has nothing to fade, and leaves a
        // fade in progress alone.
        if let Some(from) = from
            && spec.duration_ms > 0
            && !change.zones.is_empty()
        {
            self.fade(&change, from, *id, spec);
        }
        Ok(change)
    }

    /// Fade the zones a change handed over, beside the ones that still fade
    /// from before it. Without this a change shows its zones at once: they
    /// left every standing fade when it was made.
    fn fade(&mut self, change: &OwnerChange, from: SceneId, to: SceneId, spec: TransitionSpec) {
        self.transition_epoch = self.transition_epoch.saturating_add(1);
        let epoch = self.transition_epoch;
        let standing = self.transition_plan.take().map(|plan| plan.fades);
        let handed = self
            .zones
            .iter()
            .filter(|zone| change.zones.contains(&zone.id))
            .filter_map(|zone| {
                Some(ZoneFade {
                    zone: zone.id,
                    owner: self.led_owner(zone.id)?,
                    epoch,
                    primary: zone.role == ZoneRole::Primary,
                })
            });
        let fades = standing.iter().flat_map(|fades| fades.iter().copied());
        let plan = TransitionPlan::new(epoch, from, to, spec, fades.chain(handed));
        self.transition_plan = Some(plan);
    }

    /// Deactivate the active scene. See [`Self::deactivate`].
    pub fn deactivate_current(&mut self) -> OwnerChange {
        match self.active_scene_id().copied() {
            Some(id) => self.deactivate(&id),
            None => OwnerChange::default(),
        }
    }

    /// Take a scene off at once, in every zone and off its screens. Each zone
    /// it owned goes to the next entry that covers it. The Default scene is
    /// never deactivated.
    pub fn deactivate(&mut self, id: &SceneId) -> OwnerChange {
        if id.is_default() {
            return OwnerChange::default();
        }
        self.restack(|stack| {
            stack.remove(id);
        })
    }

    /// Stop an active scene from covering some zones, whether it owns them or
    /// is beneath another scene there. Each goes to the next entry that
    /// covers it. The stored scene keeps its looks, and an entry leaves the
    /// stack once it has nothing left to show. The Default scene covers every
    /// zone always and releases none.
    pub fn release_zones(&mut self, id: &SceneId, zones: &[ZoneId]) -> OwnerChange {
        self.restack(|stack| {
            for entry in stack.of_mut(id) {
                entry.coverage.retain(|zone_id| !zones.contains(zone_id));
            }
        })
    }

    /// Release a zone from each locked scene that owns it, one beneath the
    /// other, until its owner can be written to. A request that replaces a
    /// zone's content does this first, so a locked scene stops speaking for
    /// the zone and is not rewritten. The Default scene is never locked.
    ///
    /// Only the content is being replaced, so the zone keeps the power and
    /// brightness it has, and not those of the scene it falls to.
    pub fn open_zone(&mut self, zone_id: ZoneId) -> OwnerChange {
        let dials = self
            .active_scene()
            .and_then(|live| zone_in(live, zone_id))
            .map(|zone| ZoneDials {
                brightness: Some(zone.brightness),
                enabled: Some(zone.enabled),
            });
        let mut change = OwnerChange::default();
        while let Some(owner) = self.led_owner(zone_id)
            && self.ensure_unlocked(owner).is_err()
        {
            change = self.release_zones(&owner, &[zone_id]);
        }
        if !change.zones.is_empty()
            && let Some(dials) = dials
            && let Some(look) = self.live_look_mut(zone_id)
        {
            dials.turn(look);
            self.refresh();
        }
        change
    }

    /// Every active scene and what it covers, highest first. These entries
    /// are what [`Self::restore_stack`] takes.
    #[must_use]
    pub fn priority_stack(&self) -> &PriorityStack {
        &self.priority_stack
    }

    /// Replace the stack with the entries of an earlier one, highest first.
    ///
    /// A scene or a zone that is gone since is left out, and the Default
    /// scene is beneath the rest whether or not it was listed.
    pub fn restore_stack(&mut self, entries: Vec<StackEntry>) -> OwnerChange {
        let default = self.scenes.get(&SceneId::DEFAULT).map(|scene| StackEntry {
            scene_id: scene.id,
            priority: scene.priority,
            coverage: BTreeSet::new(),
            screens: true,
            dials: BTreeMap::new(),
        });
        self.transition_plan = None;
        self.restack(|stack| {
            *stack = PriorityStack::new();
            for entry in default.into_iter().chain(entries.into_iter().rev()) {
                stack.push(entry);
            }
        })
    }

    /// Change the stack, rebuild what it resolves to, and report the zones
    /// that changed hands.
    fn restack(&mut self, change: impl FnOnce(&mut PriorityStack)) -> OwnerChange {
        let owners = |manager: &Self| {
            manager
                .zones
                .iter()
                .map(|zone| manager.led_owner(zone.id))
                .collect::<Vec<_>>()
        };
        let before = owners(self);
        change(&mut self.priority_stack);
        self.refresh();
        let mut handed = OwnerChange::default();
        for ((zone, was), now) in self.zones.iter().zip(before).zip(owners(self)) {
            if was != now {
                handed.zones.push(zone.id);
                handed.primary |= zone.role == ZoneRole::Primary;
            }
        }
        handed
    }

    /// Get the latest immutable transition plan, if activation requested one.
    #[must_use]
    pub fn transition_plan(&self) -> Option<&TransitionPlan> {
        self.transition_plan.as_ref()
    }

    // ── Ownership ───────────────────────────────────────────────────

    /// The scene whose look a zone of the live scene shows, which is where a
    /// live edit to the zone lands.
    #[must_use]
    pub fn zone_owner(&self, zone_id: ZoneId) -> Option<SceneId> {
        self.led_owner(zone_id).or_else(|| {
            let target = zone_in(self.active_scene()?, zone_id)?
                .display_target
                .as_ref()?;
            self.screen_owner(target.device_id)
        })
    }

    /// The scene that says what a screen shows, which is where a live edit
    /// to the screen lands: the scene of the highest entry that brings a
    /// display zone for it or covers the zone that speaks for it. That is the
    /// zone that places the screen, or the primary zone when none does.
    #[must_use]
    pub fn screen_owner(&self, device_id: DeviceId) -> Option<SceneId> {
        let index = self.screen_entry(self.active_scene()?, device_id)?;
        Some(self.priority_stack.entries()[index].scene_id)
    }

    /// The place in the stack of the entry that says what a screen shows.
    fn screen_entry(&self, live: &Scene, device_id: DeviceId) -> Option<usize> {
        let speaker = self.speaking_zone(Some(live), device_id);
        self.priority_stack.entries().iter().position(|entry| {
            if !self.can_own_rig(entry.scene_id) {
                return false;
            }
            speaker.is_none_or(|zone_id| entry.coverage.contains(&zone_id))
                || entry.screens
                    && self
                        .scenes
                        .get(&entry.scene_id)
                        .is_some_and(|scene| scene.display_zone_for(device_id).is_some())
        })
    }

    /// The zone that places a screen, or the primary zone when none does.
    fn speaking_zone(&self, live: Option<&Scene>, device_id: DeviceId) -> Option<ZoneId> {
        live.and_then(|live| screens::screen_placement(live, &self.screen_surfaces, device_id))
            .map(|(zone, _)| zone.id)
            .or_else(|| self.primary_zone())
    }

    pub(super) fn primary_zone(&self) -> Option<ZoneId> {
        self.zones
            .iter()
            .find(|zone| zone.role == ZoneRole::Primary)
            .map(|zone| zone.id)
    }

    fn led_owner(&self, zone_id: ZoneId) -> Option<SceneId> {
        self.priority_stack
            .entries()
            .iter()
            .find(|entry| entry.coverage.contains(&zone_id))
            .map(|entry| entry.scene_id)
    }

    fn can_own_rig(&self, id: SceneId) -> bool {
        id.is_default()
            || !self.scenes.get(&id).is_some_and(|scene| {
                scene.blocks_runtime_mutation()
                    && scene
                        .metadata
                        .get(super::ZONE_ONLY)
                        .is_some_and(|v| v == "true")
            })
    }

    /// The highest scene on the primary zone that takes responsibility for
    /// the rig. A zone-only snapshot leaves that job with the scene beneath.
    #[must_use]
    pub fn rig_owner(&self) -> Option<SceneId> {
        let primary = self.primary_zone();
        self.priority_stack
            .entries()
            .iter()
            .find(|entry| {
                primary.is_none_or(|id| entry.coverage.contains(&id))
                    && self.can_own_rig(entry.scene_id)
            })
            .map(|entry| entry.scene_id)
    }

    /// The stored scene that a write naming `scene_id` and `zone_id` lands
    /// in: the zone's owner when the write names the active scene, because
    /// that is a live edit, and the named scene otherwise.
    pub(super) fn look_scene(&self, scene_id: SceneId, zone_id: ZoneId) -> SceneId {
        if self.active_scene_id() == Some(&scene_id) {
            self.zone_owner(zone_id).unwrap_or(scene_id)
        } else {
            scene_id
        }
    }

    /// The look of a zone in the scene [`Self::look_scene`] names.
    pub(super) fn look_mut(&mut self, scene_id: SceneId, zone_id: ZoneId) -> Option<&mut Zone> {
        let holder = self.look_scene(scene_id, zone_id);
        zone_in_mut(self.scenes.get_mut(&holder)?, zone_id)
    }

    /// The look a zone of the live scene shows, in the scene that owns it.
    pub(super) fn live_look_mut(&mut self, zone_id: ZoneId) -> Option<&mut Zone> {
        let owner = self.zone_owner(zone_id)?;
        zone_in_mut(self.scenes.get_mut(&owner)?, zone_id)
    }

    // ── The live scene ──────────────────────────────────────────────

    /// The active scene's id: the top of the stack.
    #[must_use]
    pub fn active_scene_id(&self) -> Option<&SceneId> {
        self.priority_stack.peek().map(|entry| &entry.scene_id)
    }

    /// The live scene: the active scene's identity and settings over every
    /// zone of the rig, each with the look of the scene that owns it, under
    /// the dials a locked scene's entry keeps. When one scene owns the whole
    /// rig, this is that scene.
    ///
    /// What unassigned outputs do, the named layout, and the activation
    /// brightness are about the rig, so they come from the scene that owns
    /// the primary zone.
    #[must_use]
    pub fn active_scene(&self) -> Option<&Scene> {
        self.live.as_deref()
    }

    /// The scene a request that names `id` is about: the live scene for the
    /// active scene's id, the stored scene otherwise.
    #[must_use]
    pub fn addressed_scene(&self, id: &SceneId) -> Option<&Scene> {
        self.active_scene()
            .filter(|live| live.id == *id)
            .or_else(|| self.scenes.get(id))
    }

    fn compose_live(&self) -> Option<Scene> {
        let top = self.scenes.get(self.active_scene_id()?)?;
        let speaker = self
            .rig_owner()
            .and_then(|id| self.scenes.get(&id))
            .unwrap_or(top);
        let zones = self
            .zones
            .iter()
            .filter_map(|record| {
                let owner = self.led_owner(record.id)?;
                let look = zone_in(self.scenes.get(&owner)?, record.id)?;
                Some(self.dialed(owner, look))
            })
            .collect();
        let mut live = Scene {
            id: top.id,
            name: top.name.clone(),
            description: top.description.clone(),
            zones,
            zones_revision: top.zones_revision,
            transition: top.transition.clone(),
            priority: top.priority,
            enabled: top.enabled,
            metadata: top.metadata.clone(),
            unassigned_behavior: speaker.unassigned_behavior.clone(),
            layout_id: speaker.layout_id.clone(),
            activation_brightness: speaker.activation_brightness,
            kind: top.kind,
            mutation_mode: top.mutation_mode,
        };
        let screens = self
            .priority_stack
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| Some((index, self.scenes.get(&entry.scene_id)?)))
            .flat_map(|(index, scene)| scene.zones.iter().map(move |zone| (index, scene.id, zone)))
            .filter(|(index, _, zone)| {
                zone.display_target.as_ref().is_some_and(|target| {
                    self.screen_entry(&live, target.device_id) == Some(*index)
                })
            })
            .map(|(_, scene_id, zone)| self.dialed(scene_id, zone))
            .collect::<Vec<_>>();
        live.zones.extend(screens);
        Some(live)
    }

    /// An active scene's look as its dials show it.
    fn dialed(&self, scene_id: SceneId, look: &Zone) -> Zone {
        let mut zone = look.clone();
        if let Some(dials) = self
            .priority_stack
            .of(&scene_id)
            .find_map(|entry| entry.dials.get(&look.id))
        {
            dials.turn(&mut zone);
        }
        zone
    }

    /// Turn a zone of the live scene without writing to the scene that owns
    /// it. The dials are kept in the entry that shows the zone.
    pub(super) fn turn_dials(&mut self, zone_id: ZoneId, turned: ZoneDials) {
        let Some(owner) = self.zone_owner(zone_id) else {
            return;
        };
        let screen = self
            .active_scene()
            .and_then(|live| Some((live, zone_in(live, zone_id)?.display_target.as_ref()?)))
            .and_then(|(live, target)| self.screen_entry(live, target.device_id));
        let held = |entry: &StackEntry| {
            entry.scene_id == owner
                && (entry.coverage.contains(&zone_id) || entry.dials.contains_key(&zone_id))
        };
        let index = self.priority_stack.entries().iter().position(held);
        if let Some(entry) = index
            .or(screen)
            .and_then(|index| self.priority_stack.entry_mut(index))
        {
            let dials = entry.dials.entry(zone_id).or_default();
            dials.brightness = turned.brightness.or(dials.brightness);
            dials.enabled = turned.enabled.or(dials.enabled);
        }
    }

    /// Bring everything derived from the scenes, the rig, and the stack up
    /// to date. Every mutation ends here.
    ///
    /// An entry covers only zones its scene still holds a look for, and one
    /// with nothing left to show leaves the stack. The render list is the
    /// live scene lowered (see [`screens`]), then each kept face whose screen
    /// the live scene leaves alone.
    pub(super) fn refresh(&mut self) {
        let scenes = &self.scenes;
        self.priority_stack.retain_mut(|entry| {
            let Some(scene) = scenes.get(&entry.scene_id) else {
                return false;
            };
            let held = covered_zones(scene);
            if scene.id.is_default() {
                entry.coverage = held;
            } else {
                entry.coverage.retain(|zone_id| held.contains(zone_id));
            }
            if scene.blocks_runtime_mutation() {
                let coverage = &entry.coverage;
                entry.dials.retain(|zone_id, _| {
                    coverage.contains(zone_id)
                        || zone_in(scene, *zone_id).is_some_and(|zone| !zone.is_led_zone())
                });
            } else {
                entry.dials.clear();
            }
            speaks(entry, scene)
        });
        // However a zone changes hands, it leaves the fade it was in. The
        // rest of that fade goes on.
        self.transition_plan = self
            .transition_plan
            .take()
            .and_then(|plan| plan.standing(|fade| self.led_owner(fade.zone) == Some(fade.owner)));
        self.live = self.compose_live().map(Arc::new);

        let mut next = self
            .active_scene()
            .map(|live| screens::lower_zones(live, &self.screen_surfaces))
            .unwrap_or_default();
        next.extend(
            self.default_display_zones
                .iter()
                .filter(|face| {
                    face.display_target.as_ref().is_some_and(|target| {
                        !self
                            .active_screen_stack(target.device_id)
                            .is_some_and(|stack| stack.assigned() || stack.rendering())
                    })
                })
                .cloned(),
        );
        if *self.resolved_zones != *next {
            self.resolved_zones_revision = self.resolved_zones_revision.saturating_add(1);
        }
        self.resolved_zones = next.into();
    }

    /// Get the cached active zones for cheap frame snapshots.
    #[must_use]
    pub fn resolved_zones(&self) -> Arc<[Zone]> {
        Arc::clone(&self.resolved_zones)
    }

    /// Monotonic revision of the cached active zones.
    #[must_use]
    pub fn resolved_zones_revision(&self) -> u64 {
        self.resolved_zones_revision
    }

    /// Invalidate caches derived from the active zones when an
    /// external dependency changes without mutating the scene graph itself.
    pub fn invalidate_resolved_zones(&mut self) {
        self.resolved_zones_revision = self.resolved_zones_revision.saturating_add(1);
    }

    /// Capture one commit-stable resolved plan for lock-free frame work.
    #[must_use]
    pub fn plan_snapshot(&self, generation: u64) -> ScenePlanSnapshot {
        let live = self.active_scene();
        ScenePlanSnapshot {
            generation,
            active_scene_id: live.map(|scene| scene.id),
            active_scene_name: live.map(|scene| scene.name.clone()),
            transition: self.transition_plan.clone(),
            zones: self.resolved_zones(),
            zones_revision: self.resolved_zones_revision,
            unassigned_behavior: live
                .map(|scene| scene.unassigned_behavior.clone())
                .unwrap_or_default(),
        }
    }

    fn stored(&self, id: &SceneId) -> Result<&Scene> {
        self.scenes
            .get(id)
            .ok_or_else(|| anyhow!("scene not found: {id}"))
    }
}
