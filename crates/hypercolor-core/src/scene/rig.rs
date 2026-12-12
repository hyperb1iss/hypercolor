//! The rig's zones: one record per LED zone, the same in every scene.
//!
//! [`SceneManager`] owns the records and is the only thing that changes one.
//! A scene stores what it shows in each zone it covers, joined with a copy
//! of the zone's record. [`join_zones`] is the only writer of that copy, and
//! every record edit ends by running it over every scene, so no two scenes
//! can disagree about what a zone is or which outputs it holds.

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Result, bail, ensure};

use hypercolor_types::api::scene::LayerMove;
use hypercolor_types::scene::{Scene, SceneId, Zone, ZoneId, ZoneLook, ZoneRecord, ZoneRole};
use hypercolor_types::spatial::{NormalizedPosition, Output, SpatialLayout};

use super::layer_scope::{self, OutputMove, StackHistory, plan_layer_carry};
use super::screens::ScreenSurfaces;
use super::{
    SceneManager, ZoneDials, ZoneMetaPatch, ZoneMutationError, bump_zones_revision, screens,
};

/// How [`SceneManager::assign_output_to_zone`] places an output that lands in a
/// zone it did not previously belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputPlacement {
    /// Drop the output into the target zone's next grid slot, discarding
    /// whatever geometry it arrived with.
    AutoGrid,

    /// Keep the caller's position, size, rotation, and scale. Only
    /// `display_order` is reassigned, so the output stacks predictably
    /// against whatever the zone already holds.
    Preserve,
}

pub(super) fn zone_in(scene: &Scene, zone_id: ZoneId) -> Option<&Zone> {
    scene.zones.iter().find(|zone| zone.id == zone_id)
}

pub(super) fn zone_in_mut(scene: &mut Scene, zone_id: ZoneId) -> Option<&mut Zone> {
    scene.zones.iter_mut().find(|zone| zone.id == zone_id)
}

/// The LED zones a scene holds a look for.
pub(super) fn covered_zones(scene: &Scene) -> BTreeSet<ZoneId> {
    scene
        .zones
        .iter()
        .filter(|zone| zone.is_led_zone())
        .map(|zone| zone.id)
        .collect()
}

/// Join a scene's looks with the rig: every zone the scene covers, as the
/// rig describes it and in the rig's order, then the scene's display zones.
/// A look for a zone the rig no longer has is dropped. With `every_zone`, a
/// zone the scene has no look for gets an empty one.
pub(super) fn join_zones(rig: &[ZoneRecord], zones: &[Zone], every_zone: bool) -> Vec<Zone> {
    rig.iter()
        .filter_map(|record| {
            zones
                .iter()
                .find(|zone| zone.id == record.id)
                .map(Zone::look)
                .or_else(|| every_zone.then(ZoneLook::default))
                .map(|look| record.with_look(look))
        })
        .chain(zones.iter().filter(|zone| !zone.is_led_zone()).cloned())
        .collect()
}

/// Whether two zone lists hold the same zones in the same order with the
/// same roles, members, and placements.
fn same_structure(left: &[Zone], right: &[Zone]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.id == right.id
                && left.audio == right.audio
                && left.role == right.role
                && left.layout == right.layout
        })
}

/// The form two zone names are compared in.
pub(super) fn zone_name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn validate_partition(records: &[ZoneRecord]) -> Result<()> {
    let mut ids = HashSet::new();
    let mut names = HashMap::new();
    let mut outputs = HashMap::new();
    for record in records {
        let name = record.name.as_str();
        ensure!(
            record.role != ZoneRole::Display,
            "zone '{name}' is a screen's, and screens belong to scenes"
        );
        ensure!(ids.insert(record.id), "two zones have id {}", record.id);
        if let Some(holder) = names.insert(zone_name_key(name), name) {
            bail!("zones '{holder}' and '{name}' have the same name");
        }
        for output in &record.layout.zones {
            if let Some(holder) = outputs.insert(output.id.as_str(), name) {
                bail!(
                    "output '{}' is claimed by both '{holder}' and '{name}'",
                    output.id
                );
            }
        }
    }
    let primaries = records
        .iter()
        .filter(|record| record.role == ZoneRole::Primary)
        .count();
    ensure!(
        records.is_empty() || primaries == 1,
        "a rig has one primary zone, not {primaries}"
    );
    Ok(())
}

/// The layout a zone takes from a new active layout, when it differs from
/// the one it has. A zone that follows the active layout takes it whole. Any
/// other keeps its own placements and takes the canvas.
fn aligned_layout(
    current: &SpatialLayout,
    active: &SpatialLayout,
    follows: bool,
) -> Option<SpatialLayout> {
    if follows {
        return (current != active).then(|| active.clone());
    }
    let canvas = (active.canvas_width, active.canvas_height);
    ((current.canvas_width, current.canvas_height) != canvas).then(|| SpatialLayout {
        canvas_width: canvas.0,
        canvas_height: canvas.1,
        ..current.clone()
    })
}

/// Carry a look's layer scopes to the outputs its zone's next layout holds
/// for the same device segments.
fn follow_layout(look: &mut Zone, next: &SpatialLayout) {
    if screens::follow_outputs(look, &next.zones) {
        look.layers_version = look.layers_version.saturating_add(1);
    }
}

/// Take placement and visual fields from `request`, keyed by output id.
///
/// Identity and hardware binding stay as stored, so no request can re-bind
/// hardware or rewrite LED topology. The request's output order is adopted:
/// it is the canvas tie-breaker for equal `display_order` and drives ordered
/// routing, so a reorder is a placement edit. The layout's own identity is
/// kept too.
fn merge_placements(
    stored: &mut SpatialLayout,
    request: SpatialLayout,
) -> Result<(), ZoneMutationError> {
    let ids = |layout: &SpatialLayout| {
        layout
            .zones
            .iter()
            .map(|output| output.id.clone())
            .collect::<HashSet<_>>()
    };
    let requested = ids(&request);
    if requested.len() != request.zones.len() || requested != ids(stored) {
        return Err(ZoneMutationError::LayoutOutputMismatch);
    }
    let mut held = stored
        .zones
        .drain(..)
        .map(|output| (output.id.clone(), output))
        .collect::<HashMap<_, _>>();
    stored.zones = request
        .zones
        .into_iter()
        .filter_map(|incoming| {
            let mut merged = held.remove(&incoming.id)?;
            merged.name = incoming.name;
            merged.position = incoming.position;
            merged.size = incoming.size;
            merged.rotation = incoming.rotation;
            merged.scale = incoming.scale;
            merged.display_order = incoming.display_order;
            merged.orientation = incoming.orientation;
            merged.shape = incoming.shape;
            merged.shape_preset = incoming.shape_preset;
            merged.sampling_mode = incoming.sampling_mode;
            merged.edge_behavior = incoming.edge_behavior;
            merged.brightness = incoming.brightness;
            Some(merged)
        })
        .collect();
    stored.default_sampling_mode = request.default_sampling_mode;
    stored.default_edge_behavior = request.default_edge_behavior;
    Ok(())
}

fn empty_zone_layout(zone_id: ZoneId, canvas_width: u32, canvas_height: u32) -> SpatialLayout {
    SpatialLayout {
        id: format!("zone-{zone_id}"),
        name: "Zone Layout".to_owned(),
        description: None,
        canvas_width,
        canvas_height,
        zones: Vec::new(),
        default_sampling_mode: hypercolor_types::spatial::SamplingMode::Bilinear,
        default_edge_behavior: hypercolor_types::spatial::EdgeBehavior::Clamp,
        version: 1,
    }
}

/// Place a freshly assigned output at a modest default size, cascaded by
/// its slot in the target zone so successive adds neither stack on one
/// spot nor blanket the whole canvas. `size` is a normalized extent and
/// `position` is the box center, so a 0.2 x 0.15 box centered inside the
/// canvas stays small and movable; the user repositions from there.
fn reset_output_placement(output: &mut Output, slot: usize) {
    const COLS: usize = 5;
    let col = (slot % COLS) as f32;
    let row = (slot / COLS) as f32;
    let x = (0.2 + col * 0.15).min(0.9);
    let y = (0.2 + row * 0.2).clamp(0.1, 0.9);
    output.position = NormalizedPosition::new(x, y);
    output.size = NormalizedPosition::new(0.2, 0.15);
    output.rotation = 0.0;
    output.scale = 1.0;
}

impl SceneManager {
    /// The rig's LED zones, in the rig's order.
    #[must_use]
    pub fn zone_records(&self) -> &[ZoneRecord] {
        &self.zones
    }

    /// Replace the rig's LED zones.
    ///
    /// Every scene loses its look for a zone that is gone, and the Default
    /// scene gets an empty look for a zone it has none for. This is how a
    /// partition enters the manager whole, at startup and on import.
    ///
    /// # Errors
    ///
    /// Refuses a partition with a display zone, a repeated id, two zones
    /// whose names match ignoring case and surrounding space, an output in
    /// more than one place, or anything but one primary zone. An empty
    /// partition is valid.
    pub fn restore_partition(&mut self, records: Vec<ZoneRecord>) -> Result<()> {
        validate_partition(&records)?;
        self.zones = records;
        self.publish_records();
        Ok(())
    }

    /// The primary zone's record, while the zone follows the active spatial
    /// layout, which it does for as long as it is the rig's only LED zone.
    ///
    /// Layout publications and effect applies rewrite such a zone from the
    /// active layout, so a placement that should last belongs in that layout
    /// too. Deleting the last custom zone starts the following, and the
    /// layout this then returns has to be written to the active layout in
    /// the same commit, or the next publication puts back members and
    /// placements from before the rig was split.
    #[must_use]
    pub fn followed_primary_zone(&self) -> Option<&ZoneRecord> {
        match self.zones.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    /// Write the rig's records into every scene's copy of them, and rebuild
    /// what is derived from the scenes. Every record edit ends here.
    pub(super) fn publish_records(&mut self) {
        for scene in self.scenes.values_mut() {
            let zones = join_zones(&self.zones, &scene.zones, scene.id.is_default());
            if !same_structure(&zones, &scene.zones) {
                bump_zones_revision(scene);
            }
            scene.zones = zones;
        }
        self.refresh();
    }

    /// Add a zone to the rig, with the looks [`Self::create_zone`] describes.
    pub(super) fn add_zone(&mut self, record: ZoneRecord) {
        let owner = self.rig_owner().filter(|id| !id.is_default());
        let primary = self.primary_zone();
        if let Some(scene) = owner.and_then(|id| self.scenes.get_mut(&id))
            && !scene.blocks_runtime_mutation()
        {
            scene.zones.push(record.with_look(ZoneLook::default()));
            bump_zones_revision(scene);
            // The entry that speaks for the rig speaks for its new zone.
            if let Some(entry) = self
                .priority_stack
                .of_mut(&scene.id)
                .find(|entry| primary.is_none_or(|id| entry.coverage.contains(&id)))
            {
                entry.coverage.insert(record.id);
            }
        }
        self.zones.push(record);
        self.publish_records();
    }

    /// Refuse `name` for an LED zone when another one, other than `except`,
    /// already has it. Display zones are named after their device, so several
    /// can share a name and none of them takes one from an LED zone.
    fn ensure_zone_name_free(
        &self,
        name: &str,
        except: Option<ZoneId>,
    ) -> Result<(), ZoneMutationError> {
        let key = zone_name_key(name);
        match self
            .zones
            .iter()
            .find(|zone| Some(zone.id) != except && zone_name_key(&zone.name) == key)
        {
            Some(holder) => Err(ZoneMutationError::DuplicateName {
                name: name.trim().to_owned(),
                holder: holder.id,
            }),
            None => Ok(()),
        }
    }

    /// Create an empty LED zone in the rig. `scene_id` names the scene the
    /// request came through.
    ///
    /// The Default scene gets an empty look for it, and so does the scene
    /// that owns the primary zone, unless that one is locked: a zone built
    /// while a scene is on screen is built in that scene. No other scene
    /// covers it.
    ///
    /// The zone takes the canvas its siblings share, which every layout
    /// publication keeps on the active layout's canvas. Reading it from the
    /// rig, rather than from a size the caller sampled earlier, keeps a
    /// resize that lands between the two from leaving the new zone behind.
    /// On a rig with no zone it takes `fallback_canvas`, and is the primary.
    ///
    /// # Errors
    ///
    /// Refuses a missing scene and a name another LED zone has.
    pub fn create_zone(
        &mut self,
        scene_id: &SceneId,
        name: String,
        color: Option<String>,
        fallback_canvas: (u32, u32),
    ) -> Result<ZoneId, ZoneMutationError> {
        self.addressed_scene(scene_id)
            .ok_or(ZoneMutationError::SceneMissing)?;
        self.ensure_zone_name_free(&name, None)?;
        let (role, (width, height)) = match self.zones.first() {
            Some(zone) => (
                ZoneRole::Custom,
                (zone.layout.canvas_width, zone.layout.canvas_height),
            ),
            None => (ZoneRole::Primary, fallback_canvas),
        };
        let id = ZoneId::new();
        self.add_zone(ZoneRecord {
            audio: hypercolor_types::scene::ZoneAudio::Rig,
            id,
            name,
            description: None,
            color,
            role,
            layout: empty_zone_layout(id, width, height),
        });
        Ok(id)
    }

    /// Delete a custom zone from the rig, and every scene's look for it.
    ///
    /// Its outputs belong to no zone afterwards. Its lighting goes with it.
    /// Its screens are unplaced, and an unplaced screen keeps its stack in a
    /// stored display zone, in every scene that had a face for it. `absent`
    /// says which device each panel of the zone is, by the layout device id
    /// its output carries, when the device has not been seen yet: a stored
    /// face belongs to a device, and the deletion is the last to know which.
    ///
    /// When this was the last custom zone, the primary zone follows the
    /// active layout from here on: see [`Self::followed_primary_zone`].
    ///
    /// # Errors
    ///
    /// Refuses a missing scene or zone, and any zone that is not custom.
    pub fn delete_zone(
        &mut self,
        scene_id: &SceneId,
        zone_id: ZoneId,
        absent: &ScreenSurfaces,
    ) -> Result<(), ZoneMutationError> {
        let role = self.addressed_zone(scene_id, zone_id)?.role;
        if role != ZoneRole::Custom {
            return Err(ZoneMutationError::InvalidRole { role });
        }
        let mut surfaces = absent.clone();
        surfaces.extend(self.screen_surfaces.clone());
        self.zones.retain(|record| record.id != zone_id);
        for scene in self.scenes.values_mut() {
            let Some(look) = zone_in(scene, zone_id) else {
                continue;
            };
            let faces = screens::stored_faces_of(look, &surfaces, |device_id| {
                scene.display_zone_for(device_id).is_some()
                    || screens::rig_places(&self.zones, &surfaces, device_id)
            });
            scene.zones.extend(faces);
        }
        self.publish_records();
        Ok(())
    }

    /// Patch a zone's name, description, color, role, and place in the zone
    /// order, which are the rig's, and its brightness and power, which are
    /// the look's.
    ///
    /// The look edited is the one in the named scene, or in the scene that
    /// owns the zone when the named scene is the active one. When that owner
    /// is locked, the live zone's power and brightness are kept on its stack
    /// entry and its look stays as saved; see [`ZoneDials`]. A display zone is
    /// the scene's content whole, so it has no role to change and no place in
    /// the rig's order.
    ///
    /// # Errors
    ///
    /// [`ZoneMutationError::SnapshotLocked`] when the patch relabels a locked
    /// scene's display zone, or turns power or brightness in a locked scene
    /// that is not the active one, [`ZoneMutationError::DuplicateName`] for a rename onto
    /// another LED zone's name, [`ZoneMutationError::InvalidRole`] for a
    /// display zone asked to be primary or to move, and the usual missing
    /// scene and zone. Nothing changes on a refusal.
    pub fn update_zone_meta(
        &mut self,
        scene_id: &SceneId,
        zone_id: ZoneId,
        patch: ZoneMetaPatch,
    ) -> Result<Zone, ZoneMutationError> {
        self.addressed_zone(scene_id, zone_id)?;
        let record = self.zones.iter().position(|record| record.id == zone_id);
        let holder = self.look_scene(*scene_id, zone_id);
        let live = self.active_scene_id() == Some(scene_id);
        let turns_dials = patch.brightness.is_some() || patch.enabled.is_some();
        let edits_record = patch.audio.is_some()
            || patch.name.is_some()
            || patch.description.is_some()
            || patch.color.is_some();
        let locked = self.ensure_unlocked(holder);
        if (record.is_none() && edits_record) || (turns_dials && !live) {
            locked.clone()?;
        }
        if record.is_none() && (patch.make_primary == Some(true) || patch.index.is_some()) {
            return Err(ZoneMutationError::InvalidRole {
                role: ZoneRole::Display,
            });
        }
        if record.is_some()
            && let Some(name) = patch.name.as_deref()
        {
            self.ensure_zone_name_free(name, Some(zone_id))?;
        }

        let turned = ZoneDials {
            brightness: patch.brightness.map(|value| value.clamp(0.0, 1.0)),
            enabled: patch.enabled,
        };
        if locked.is_ok() {
            if let Some(look) = self.look_mut(*scene_id, zone_id) {
                turned.turn(look);
            }
        } else if turns_dials {
            self.turn_dials(zone_id, turned);
        }
        let (name, description, color, audio) = if let Some(index) = record {
            if patch.make_primary == Some(true) {
                for zone in &mut self.zones {
                    zone.role = if zone.id == zone_id {
                        ZoneRole::Primary
                    } else {
                        ZoneRole::Custom
                    };
                }
            }
            let index = match patch.index {
                Some(slot) => {
                    let zone = self.zones.remove(index);
                    let slot = slot.min(self.zones.len());
                    self.zones.insert(slot, zone);
                    slot
                }
                None => index,
            };
            let zone = &mut self.zones[index];
            (
                &mut zone.name,
                &mut zone.description,
                &mut zone.color,
                &mut zone.audio,
            )
        } else {
            let zone = self
                .look_mut(*scene_id, zone_id)
                .ok_or(ZoneMutationError::ZoneMissing)?;
            (
                &mut zone.name,
                &mut zone.description,
                &mut zone.color,
                &mut zone.audio,
            )
        };
        if let Some(next) = patch.audio {
            *audio = next;
        }
        if let Some(next) = patch.name {
            *name = next;
        }
        if let Some(next) = patch.description {
            *description = next;
        }
        if let Some(next) = patch.color {
            *color = next;
        }
        self.publish_records();
        self.addressed_zone(scene_id, zone_id).cloned()
    }

    /// Move one output into a zone. See [`Self::assign_outputs_to_zone`].
    pub fn assign_output_to_zone(
        &mut self,
        scene_id: &SceneId,
        zone_id: ZoneId,
        output: Output,
        placement: OutputPlacement,
    ) -> Result<Vec<LayerMove>, ZoneMutationError> {
        self.assign_outputs_to_zone(scene_id, zone_id, vec![output], placement)
    }

    /// Move a set of outputs into a zone of the rig as one membership edit.
    ///
    /// Scoped layers follow their outputs in every scene: every layer of a
    /// zone that loses outputs is handled against the whole set leaving it,
    /// as [`plan_layer_carry`] describes, so a device moved with all its
    /// outputs keeps a layer scoped to them. Returns each layer that moved
    /// or was narrowed in the named scene, which for the active scene's id
    /// is the live scene.
    ///
    /// # Errors
    ///
    /// Refuses a missing scene and a zone the rig does not have.
    pub fn assign_outputs_to_zone(
        &mut self,
        scene_id: &SceneId,
        zone_id: ZoneId,
        outputs: Vec<Output>,
        placement: OutputPlacement,
    ) -> Result<Vec<LayerMove>, ZoneMutationError> {
        self.addressed_scene(scene_id)
            .ok_or(ZoneMutationError::SceneMissing)?;
        let target = self
            .zones
            .iter()
            .position(|record| record.id == zone_id)
            .ok_or(ZoneMutationError::ZoneMissing)?;
        let holds = |record: &ZoneRecord, output_id: &str| {
            record.layout.zones.iter().any(|held| held.id == output_id)
        };
        let moves = outputs
            .iter()
            .filter_map(|output| {
                let from = self.zones.iter().find(|zone| holds(zone, &output.id))?;
                (from.id != zone_id).then(|| OutputMove {
                    output_id: output.id.clone(),
                    from: from.id,
                    to: zone_id,
                })
            })
            .collect::<Vec<_>>();
        // Outputs that come from no zone take no layer along, and an edit
        // that lifted them first has its own plan open.
        let planned = (!moves.is_empty()).then(|| self.plan_output_moves(*scene_id, &moves));

        for mut output in outputs {
            let members = &mut self.zones[target].layout.zones;
            if let Some(held) = members.iter_mut().find(|held| held.id == output.id) {
                *held = output;
                continue;
            }
            let slot = members.len();
            if placement == OutputPlacement::AutoGrid {
                reset_output_placement(&mut output, slot);
            }
            output.display_order = i32::try_from(slot).unwrap_or(0);
            for zone in &mut self.zones {
                zone.layout.zones.retain(|held| held.id != output.id);
            }
            self.zones[target].layout.zones.push(output);
        }
        let layer_moves = planned.map(|planned| self.finish_output_moves(*scene_id, planned));
        self.publish_records();
        Ok(layer_moves.unwrap_or_default())
    }

    /// Take an output out of the zone that holds it.
    ///
    /// # Errors
    ///
    /// Refuses a missing scene and an output no zone holds.
    pub fn unassign_output(
        &mut self,
        scene_id: &SceneId,
        output_id: &str,
    ) -> Result<(), ZoneMutationError> {
        self.addressed_scene(scene_id)
            .ok_or(ZoneMutationError::SceneMissing)?;
        let members = self
            .zones
            .iter_mut()
            .map(|zone| &mut zone.layout.zones)
            .find(|members| members.iter().any(|output| output.id == output_id))
            .ok_or(ZoneMutationError::OutputMissing)?;
        members.retain(|output| output.id != output_id);
        self.publish_records();
        Ok(())
    }

    /// Apply a placement-only update to a zone's [`SpatialLayout`].
    ///
    /// This is a placement *merge*, never a replace. The request may
    /// move, resize, rotate, restyle, or reorder the outputs the zone
    /// already owns and may retune its sampling defaults, but it can
    /// neither add nor drop an output nor re-bind one to different
    /// hardware. Adds and drops route through the device assignment
    /// endpoints (§8); topology and component binding route through device
    /// and component config.
    ///
    /// An LED zone's layout is the rig's, and its canvas follows the active
    /// layout's. A display zone's is the scene's, canvas included.
    ///
    /// # Errors
    ///
    /// [`ZoneMutationError::LayoutOutputMismatch`] when the request's output
    /// ids are not exactly the zone's, [`ZoneMutationError::SnapshotLocked`]
    /// for a display zone of a locked scene, and the usual missing scene and
    /// zone.
    pub fn update_zone_layout(
        &mut self,
        scene_id: &SceneId,
        zone_id: ZoneId,
        layout: SpatialLayout,
    ) -> Result<Zone, ZoneMutationError> {
        self.addressed_zone(scene_id, zone_id)?;
        if let Some(record) = self.zones.iter_mut().find(|record| record.id == zone_id) {
            merge_placements(&mut record.layout, layout)?;
        } else {
            let holder = self.look_scene(*scene_id, zone_id);
            self.ensure_unlocked(holder)?;
            let canvas = (layout.canvas_width, layout.canvas_height);
            let zone = self
                .look_mut(*scene_id, zone_id)
                .ok_or(ZoneMutationError::ZoneMissing)?;
            merge_placements(&mut zone.layout, layout)?;
            (zone.layout.canvas_width, zone.layout.canvas_height) = canvas;
            if let Some(scene) = self.scenes.get_mut(&holder) {
                bump_zones_revision(scene);
            }
        }
        self.publish_records();
        self.addressed_zone(scene_id, zone_id).cloned()
    }

    /// Align the rig's LED zones with a new active layout.
    ///
    /// A primary zone that follows the active layout takes it whole, and
    /// every scene's layers for the zone follow their device segments to the
    /// outputs the layout names them by. Once the rig has a custom zone every
    /// zone keeps its own placements, but its canvas follows the layout's, so
    /// a resolution change reaches every zone and no zone keeps a shape of
    /// its own. Display zones are left alone: they render at their face's
    /// size.
    ///
    /// Returns `true` if any zone's layout changed.
    pub fn sync_primary_zone_layout(&mut self, layout: &SpatialLayout) -> bool {
        let follows = self.followed_primary_zone().is_some();
        let mut changed = false;
        for record in &mut self.zones {
            let Some(next) = aligned_layout(&record.layout, layout, follows) else {
                continue;
            };
            self.scenes
                .values_mut()
                .filter_map(|scene| zone_in_mut(scene, record.id))
                .for_each(|look| follow_layout(look, &next));
            record.layout = next;
            changed = true;
        }
        if changed {
            self.publish_records();
        }
        changed
    }

    /// Build the active render zones that would result from synchronizing the
    /// primary layout, without changing scene state.
    #[must_use]
    pub fn resolved_zones_for_primary_layout(
        &self,
        layout: &SpatialLayout,
    ) -> (std::sync::Arc<[Zone]>, u64) {
        let follows = self.followed_primary_zone().is_some();
        let mut changed = false;
        let zones = self
            .resolved_zones
            .iter()
            .cloned()
            .map(|mut zone| {
                if zone.is_led_zone()
                    && let Some(next) = aligned_layout(&zone.layout, layout, follows)
                {
                    follow_layout(&mut zone, &next);
                    zone.layout = next;
                    changed = true;
                }
                zone
            })
            .collect::<Vec<_>>();
        if changed {
            (zones.into(), self.resolved_zones_revision.saturating_add(1))
        } else {
            (self.resolved_zones(), self.resolved_zones_revision)
        }
    }

    /// Plan the scoped layers that follow a set of output moves in the named
    /// scene, to apply with [`Self::apply_layer_moves`] once the outputs have
    /// moved. Every membership edit plans here, so each one treats a shared
    /// face the same way: a screen that moves away from screens it shares a
    /// layer with is given its own copy first, and the plan carries the copy
    /// with it.
    ///
    /// The outputs move in every scene, so their layers do too. The returned
    /// plan covers the layers that stay on show in the named scene, which for
    /// the active scene's id is the live scene. Every other one is carried
    /// here, at once, to the top of the stack it lands in: those of looks the
    /// named scene does not show, and those that go from a look it shows to
    /// one it does not.
    ///
    /// A layer of a look that is not shown moves whole or not at all. One
    /// that would lose some of its outputs keeps the whole scope, and the ids
    /// it no longer reaches are dormant until their outputs return: nobody is
    /// there to see the scope shrink, and no receipt would widen it again.
    /// Once the outputs have moved, [`Self::apply_layer_moves`] puts back the
    /// stacks of every scene that had its outputs where they are then.
    ///
    /// The plan's slots count none of the layers carried here. An edit that
    /// replays a receipt therefore plans too, for the sake of those layers,
    /// and applies the receipt in place of the plan.
    pub fn plan_output_moves(&mut self, scene_id: SceneId, moves: &[OutputMove]) -> Vec<LayerMove> {
        let mut plan = Vec::new();
        self.moving_outputs = Some(moves.to_vec());
        if moves.is_empty() {
            return plan;
        }
        self.remember_stacks();
        for id in self.scene_ids() {
            let shown = self
                .zones
                .iter()
                .map(|zone| zone.id)
                .filter(|zone_id| self.look_scene(scene_id, *zone_id) == id)
                .collect::<HashSet<_>>();
            let is_shown = |moved: &LayerMove| {
                shown.contains(&moved.from.zone_id) && shown.contains(&moved.to.zone_id)
            };
            let Some(scene) = self.scenes.get_mut(&id) else {
                continue;
            };
            screens::split_shared_layers(scene, moves);
            let mut carries = plan_layer_carry(scene, moves);
            if !carries.iter().all(is_shown) {
                carries.retain(|moved| !is_shown(moved) && moved.from.zone_id != moved.to.zone_id);
                layer_scope::execute_layer_moves(scene, &carries);
                let carried = std::mem::replace(&mut carries, plan_layer_carry(scene, moves));
                carries.retain(is_shown);
                let moves_to = |moved: &LayerMove, zone_id: ZoneId| {
                    moved.from.zone_id != zone_id && moved.to.zone_id == zone_id
                };
                for moved in &mut carries {
                    let zone_id = moved.to.zone_id;
                    if moves_to(moved, zone_id) {
                        moved.to.index -= carried
                            .iter()
                            .filter(|landed| moves_to(landed, zone_id))
                            .count();
                    }
                }
            }
            plan.extend(carries);
        }
        self.refresh();
        plan
    }

    /// Take note of every scene's stacks before outputs move between zones.
    fn remember_stacks(&mut self) {
        let mut known = std::mem::take(&mut self.stack_histories);
        self.stack_histories = self
            .scenes
            .iter()
            .map(|(id, scene)| {
                let history = StackHistory::resume(known.remove(id), scene, &self.zones);
                (*id, history)
            })
            .collect();
    }

    /// Run layer moves that are known to fit, each in the scene whose looks
    /// it names, and settle every scene's stacks; see
    /// [`Self::apply_layer_moves`] and [`StackHistory`].
    pub(super) fn finish_output_moves(
        &mut self,
        scene_id: SceneId,
        mut moves: Vec<LayerMove>,
    ) -> Vec<LayerMove> {
        self.execute_layer_moves(scene_id, &moves);
        if self
            .moving_outputs
            .take()
            .is_none_or(|outputs| outputs.is_empty())
        {
            return moves;
        }
        let mut histories = std::mem::take(&mut self.stack_histories);
        for (id, history) in &mut histories {
            let on_show = |zone: &Zone| self.look_scene(scene_id, zone.id) == *id;
            let Some(scene) = self.scenes.get(id) else {
                continue;
            };
            let takes_the_moves = !scene.blocks_runtime_mutation()
                && scene
                    .zones
                    .iter()
                    .filter(|zone| zone.is_led_zone())
                    .all(on_show);
            if let Some(scene) = self.scenes.get_mut(id) {
                history.settle(scene, &self.zones, !takes_the_moves);
            }
        }
        self.stack_histories = histories;
        moves.retain(|moved| {
            let zone_id = moved.to.zone_id;
            self.scenes
                .get(&self.look_scene(scene_id, zone_id))
                .and_then(|scene| zone_in(scene, zone_id)?.layers.get(moved.to.index))
                .is_some_and(|layer| {
                    layer.id == moved.layer_id && layer.scope.as_ref() == Some(&moved.scope_after)
                })
        });
        moves
    }

    fn execute_layer_moves(&mut self, scene_id: SceneId, moves: &[LayerMove]) {
        for id in self.scene_ids() {
            let held = moves
                .iter()
                .filter(|moved| self.look_scene(scene_id, moved.from.zone_id) == id)
                .cloned()
                .collect::<Vec<_>>();
            if !held.is_empty()
                && let Some(scene) = self.scenes.get_mut(&id)
            {
                layer_scope::execute_layer_moves(scene, &held);
            }
        }
    }

    /// Every scene's id, in an order that does not change between runs.
    pub(super) fn scene_ids(&self) -> Vec<SceneId> {
        let mut ids = self.scenes.keys().copied().collect::<Vec<_>>();
        ids.sort_by_key(|id| id.0);
        ids
    }

    fn addressed_zone(
        &self,
        scene_id: &SceneId,
        zone_id: ZoneId,
    ) -> Result<&Zone, ZoneMutationError> {
        let scene = self
            .addressed_scene(scene_id)
            .ok_or(ZoneMutationError::SceneMissing)?;
        zone_in(scene, zone_id).ok_or(ZoneMutationError::ZoneMissing)
    }

    pub(super) fn ensure_unlocked(&self, scene_id: SceneId) -> Result<(), ZoneMutationError> {
        let scene = self
            .scenes
            .get(&scene_id)
            .ok_or(ZoneMutationError::SceneMissing)?;
        if scene.blocks_runtime_mutation() {
            return Err(ZoneMutationError::SnapshotLocked);
        }
        Ok(())
    }
}
