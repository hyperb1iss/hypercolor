//! One partition for the rig, out of scenes that each carry their own.
//!
//! A scene document holds whole zones: an id, a name, members and a layout
//! next to the layers it shows. Scenes written while each one owned its
//! zones disagree about all four. [`adopt_partition`] picks the zones of one
//! scene as the rig's [`ZoneRecord`]s, finds which record each zone of every
//! other scene is ([`match_zones`]), and keeps that zone's look on it.
//!
//! Everything here is a pure function of its input. A set of scenes that
//! already agree comes back unchanged, so adopting twice is adopting once,
//! and what could not be kept is in the [`AdoptionReport`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use hypercolor_types::layer::SceneLayerId;
use hypercolor_types::scene::{
    Scene, SceneId, UnassignedBehavior, Zone, ZoneId, ZoneLook, ZoneRecord, ZoneRole,
};
use hypercolor_types::spatial::Output;
use uuid::Uuid;

use super::rig::{covered_zones, join_zones, zone_name_key};
use super::{StackEntry, screens};

/// Where [`adopt_partition`] keeps the Default scene in its working list.
const DEFAULT_SCENE: usize = 0;

/// A rig whose scenes all speak about the same zones.
#[derive(Debug, Clone, PartialEq)]
pub struct AdoptedRig {
    /// The rig's LED zones, in rig order. Ids, names and outputs are unique,
    /// and exactly one record is primary. Empty only when no scene holds an
    /// LED zone.
    pub records: Vec<ZoneRecord>,

    /// The Default scene, with a look for every record.
    pub default_scene: Scene,

    /// The named scenes, in the order they were given.
    pub named_scenes: Vec<Scene>,

    /// The scene stack, highest first: the active scene, unless it holds no
    /// zone at all, over the Default scene. Each covers every zone it holds a
    /// look for.
    pub stack: Vec<StackEntry>,

    /// The scene whose zones became the records.
    pub source: Option<SceneId>,

    /// What could not be kept as it was.
    pub report: AdoptionReport,
}

/// What a session says about the rig's scenes, over the rig's zones.
#[derive(Debug, Clone, PartialEq)]
pub struct AdoptedSession {
    /// See [`AdoptedRig::default_scene`].
    pub default_scene: Scene,

    /// See [`AdoptedRig::stack`].
    pub stack: Vec<StackEntry>,
}

/// Everything an adoption changed that a user could miss.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdoptionReport {
    /// Zones that are gone, ordered by scene id and zone id.
    pub dropped: Vec<DroppedZone>,
    /// Records that had to give up a name another record has.
    pub renamed: Vec<RenamedZone>,
    /// Scenes whose unassigned outputs fell back to a zone that is gone, and
    /// now turn off.
    pub fallbacks_cleared: Vec<SceneId>,
    /// The active scene, when no scene has its id. The Default scene is on
    /// screen in its place.
    pub missing_active_scene: Option<SceneId>,
}

impl AdoptionReport {
    /// Whether everything was kept as it was.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Add what a later step could not keep.
    pub fn append(&mut self, later: Self) {
        self.dropped.extend(later.dropped);
        self.renamed.extend(later.renamed);
        self.fallbacks_cleared.extend(later.fallbacks_cleared);
        self.missing_active_scene = self.missing_active_scene.or(later.missing_active_scene);
    }
}

/// A scene's zone whose look has no record to live on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedZone {
    pub scene_id: SceneId,
    pub scene_name: String,
    pub zone_id: ZoneId,
    pub zone_name: String,
    /// Layers the zone held.
    pub layers: usize,
    /// How many of them followed their outputs into another zone's look.
    pub layers_kept: usize,
    /// Outputs the zone held.
    pub members: usize,
    pub reason: DropReason,
}

/// Why a zone was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// No record shares the zone's id, role, name, or half its outputs.
    NoRecord,
    /// The zone is this record, but another zone of its scene is a closer
    /// match for it.
    RecordTaken(ZoneId),
    /// The scene stores an earlier display zone for the same screen.
    ScreenTaken,
}

/// A record whose name another record already had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedZone {
    pub zone_id: ZoneId,
    pub from: String,
    pub to: String,
}

/// Give a set of scenes one partition.
///
/// # Whose zones become the records
///
/// The scene on screen is the active one, or the Default scene when none is
/// active or the active id names no scene. Its zones are what the user sees,
/// so they win, with two exceptions:
///
/// - When every zone of the scene on screen is already a zone of the Default
///   scene, the Default scene's zones are the records. A scene may cover
///   part of the rig, and the zones it leaves out still exist.
/// - A scene that divides its outputs between zones wins over one that keeps
///   them all in one zone, if its zones can hold everything the scene on
///   screen lights. The single zone of an undivided scene is a copy of the
///   active layout, not a partition anyone made, and taking it would drop
///   the zones of every scene that has some. The Default scene is asked
///   first, then the named scene that holds the most outputs.
///
/// When the records come from another scene, the one on screen keeps showing
/// what it shows ([`place_outputs_of`]), and its one zone's look is copied
/// to every record that holds outputs it lit.
///
/// # What every scene keeps
///
/// See [`adopt_old_scene`]. The Default scene also gets an empty look for
/// each record it has none for, so every zone always resolves to something.
#[must_use]
pub fn adopt_partition(
    default_scene: Scene,
    active_scene_id: Option<SceneId>,
    named_scenes: Vec<Scene>,
) -> AdoptedRig {
    let mut report = AdoptionReport::default();
    let mut scenes = named_scenes;
    scenes.insert(DEFAULT_SCENE, default_scene);

    let on_screen = active_scene_id.map_or(DEFAULT_SCENE, |active| {
        scenes
            .iter()
            .position(|scene| scene.id == active)
            .unwrap_or_else(|| {
                report.missing_active_scene = Some(active);
                DEFAULT_SCENE
            })
    });
    let preferred = if adds_no_zone(&scenes[on_screen], &scenes[DEFAULT_SCENE]) {
        DEFAULT_SCENE
    } else {
        on_screen
    };
    let (source, records) = partition_source(&scenes, preferred, on_screen).unzip();
    let mut records: Vec<ZoneRecord> = records.unwrap_or_default();
    report.renamed = make_names_unique(&mut records);

    if source != Some(preferred) {
        divide_along(&records, &mut scenes[on_screen]);
    }
    for scene in &mut scenes {
        adopt_old_scene(&records, scene, &mut report);
    }
    let default_scene = &mut scenes[DEFAULT_SCENE];
    default_scene.zones = join_zones(&records, &default_scene.zones, true);
    let active = (on_screen != DEFAULT_SCENE).then(|| &scenes[on_screen]);
    let stack = stack_of(active, &scenes[DEFAULT_SCENE]);
    report
        .dropped
        .sort_by_key(|zone| (zone.scene_id.0, zone.zone_id));
    report.fallbacks_cleared.sort_by_key(|scene_id| scene_id.0);
    AdoptedRig {
        source: source.map(|source| scenes[source].id),
        records,
        default_scene: scenes.remove(DEFAULT_SCENE),
        named_scenes: scenes,
        stack,
        report,
    }
}

/// Bring the Default scene and the stack to a partition the named scenes
/// already share.
///
/// [`adopt_partition`] writes two things a store keeps apart: the records
/// with the named scenes, and the session. This is the second from the
/// first, so a session that was not rewritten with its scenes still comes
/// out as it would have then.
#[must_use]
pub fn adopt_session(
    records: &[ZoneRecord],
    mut default_scene: Scene,
    active_scene_id: Option<SceneId>,
    named_scenes: &[Scene],
    report: &mut AdoptionReport,
) -> AdoptedSession {
    let active = active_scene_id
        .filter(|active| *active != default_scene.id)
        .and_then(|id| {
            let active = named_scenes.iter().find(|scene| scene.id == id);
            if active.is_none() {
                report.missing_active_scene = Some(id);
            }
            active
        });
    if active.is_none() && holding_zones(&default_scene) < 2 {
        divide_along(records, &mut default_scene);
    }
    adopt_scene(records, &mut default_scene, report);
    default_scene.zones = join_zones(records, &default_scene.zones, true);
    AdoptedSession {
        stack: stack_of(active, &default_scene),
        default_scene,
    }
}

/// [`adopt_scene`], for a scene from when each carried its own zones.
///
/// Such a scene took the whole rig when it was activated, and left dark what
/// it did not hold. So one that had no LED zone, or keeps none, gets an empty
/// look for every record.
pub fn adopt_old_scene(records: &[ZoneRecord], scene: &mut Scene, report: &mut AdoptionReport) {
    adopt_scene(records, scene, report);
    if led_zones(scene).next().is_none() {
        scene.zones = join_zones(records, &scene.zones, true);
    }
}

/// Rewrite one scene's zones as looks over `records`.
///
/// - A zone [`match_zones`] finds a record for keeps its layers, brightness
///   and power there. Its name, members and layout are the record's. A layer
///   scoped to an output the record does not hold stays, dormant, and wakes
///   if the output joins the zone.
/// - A zone with no record is dropped and reported. A layer of it that was
///   showing on outputs one record now holds moves to the top of the scene's
///   look for that record, as a scoped layer does when its outputs are moved
///   between zones.
/// - A stored display zone passes through under its screen's id. Where a
///   scene stores two for one screen, the first is the one readers see, and
///   it stays.
/// - Unassigned outputs that fell back to one of the scene's zones fall back
///   to the same zone under its new id, and turn off when it is gone.
///
/// The scene then lists its LED zones in rig order, with its screens after
/// them.
pub fn adopt_scene(records: &[ZoneRecord], scene: &mut Scene, report: &mut AdoptionReport) {
    let (zones, stored_screens): (Vec<_>, Vec<_>) = std::mem::take(&mut scene.zones)
        .into_iter()
        .partition(Zone::is_led_zone);
    let matches = match_zones(records, &zones);
    let mut new_ids = HashMap::new();
    let mut looks = HashMap::new();
    let mut unmatched = Vec::new();
    for (mut zone, matched) in zones.into_iter().zip(matches) {
        if let Some(record) = matched.map(|index| &records[index]) {
            screens::follow_outputs(&mut zone, &record.layout.zones);
            new_ids.insert(zone.id, record.id);
            looks.insert(record.id, zone.look());
        } else {
            unmatched.push(zone);
        }
    }

    unmatched.sort_by_key(|zone| zone.id);
    for zone in unmatched {
        let reason = records
            .iter()
            .filter_map(|record| Some((claim(record, &zone)?, record.id)))
            .min()
            .map_or(DropReason::NoRecord, |(_, taken)| {
                DropReason::RecordTaken(taken)
            });
        let mut dropped = dropped_zone(scene, &zone, reason);
        dropped.layers_kept = carry_scoped_layers(records, &mut looks, zone);
        report.dropped.push(dropped);
    }
    scene.zones = records
        .iter()
        .filter_map(|record| Some(record.with_look(looks.remove(&record.id)?)))
        .collect();

    let mut screens_kept = HashSet::new();
    for mut zone in stored_screens {
        if let Some(device_id) = zone.display_target.as_ref().map(|target| target.device_id) {
            let id = screens::screen_zone_id(device_id);
            new_ids.insert(zone.id, id);
            if !screens_kept.insert(device_id) {
                report
                    .dropped
                    .push(dropped_zone(scene, &zone, DropReason::ScreenTaken));
                continue;
            }
            zone.id = id;
        }
        scene.zones.push(zone);
    }

    if let UnassignedBehavior::Fallback(zone_id) = &mut scene.unassigned_behavior {
        if let Some(new_id) = new_ids.get(zone_id) {
            *zone_id = *new_id;
        } else if !records.iter().any(|record| record.id == *zone_id) {
            scene.unassigned_behavior = UnassignedBehavior::Off;
            report.fallbacks_cleared.push(scene.id);
        }
    }
}

/// Which record each of one scene's zones is, as an index into `records`.
///
/// A zone is the record that has its id, else the primary record if it is
/// the scene's primary zone, else the record with its name, else the record
/// that holds the most of its outputs and at least half of them. Every match
/// by an earlier rule is made before any match by a later one, each record
/// is taken once, and two zones that want one record by the same rule are
/// decided by the outputs they share with it and then by id. So the order of
/// the zones and of the records does not matter.
///
/// Display zones have no record and match nothing.
#[must_use]
pub fn match_zones(records: &[ZoneRecord], zones: &[Zone]) -> Vec<Option<usize>> {
    let mut claims = Vec::new();
    for (zone_index, zone) in zones.iter().enumerate() {
        for (record_index, record) in records.iter().enumerate() {
            if let Some(claim) = claim(record, zone) {
                claims.push((claim, zone.id, record.id, zone_index, record_index));
            }
        }
    }
    claims.sort_unstable();

    let mut matches = vec![None; zones.len()];
    let mut taken = vec![false; records.len()];
    for (.., zone_index, record_index) in claims {
        if matches[zone_index].is_none() && !taken[record_index] {
            matches[zone_index] = Some(record_index);
            taken[record_index] = true;
        }
    }
    matches
}

/// Why a zone could be a record, best reason first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Likeness {
    Id,
    Primary,
    Name,
    Outputs,
}

/// How strong a zone's claim to a record is, the strongest first: the
/// reason, then how many outputs the two share.
fn claim(record: &ZoneRecord, zone: &Zone) -> Option<(Likeness, Reverse<usize>)> {
    if !zone.is_led_zone() {
        return None;
    }
    let members = &zone.layout.zones;
    let shared = shared_outputs(members, &record.layout.zones);
    let likeness = if zone.id == record.id {
        Likeness::Id
    } else if zone.role == ZoneRole::Primary && record.role == ZoneRole::Primary {
        Likeness::Primary
    } else if zone_name_key(&zone.name) == zone_name_key(&record.name) {
        Likeness::Name
    } else if shared > 0 && shared * 2 >= members.len() {
        Likeness::Outputs
    } else {
        return None;
    };
    Some((likeness, Reverse(shared)))
}

/// How many of `members` are among `held`.
fn shared_outputs(members: &[Output], held: &[Output]) -> usize {
    let same =
        |member: &Output, output: &Output| member.id == output.id || member.shares_leds(output);
    members
        .iter()
        .filter(|member| held.iter().any(|output| same(member, output)))
        .count()
}

/// Whether the outputs `held` have every LED of `output` between them.
///
/// An output that is no component has its whole segment, and nothing here
/// says how long that is: its samples are stretched over it. So only another
/// such output is sure to have all of it.
fn hold_all_leds(held: &[&Output], output: &Output) -> bool {
    let Some(mut runs) = held
        .iter()
        .filter(|held| held.shares_segment(output))
        .map(|held| held.led_run())
        .collect::<Option<Vec<_>>>()
    else {
        return true;
    };
    let Some(wanted) = output.led_run() else {
        return false;
    };
    runs.sort_unstable_by_key(|run| run.start);
    let held_to = runs.iter().fold(wanted.start, |held_to, run| {
        if run.start <= held_to {
            held_to.max(run.end)
        } else {
            held_to
        }
    });
    !runs.is_empty() && held_to >= wanted.end
}

fn led_zones(scene: &Scene) -> impl Iterator<Item = &Zone> {
    scene.zones.iter().filter(|zone| zone.is_led_zone())
}

/// How many of a scene's LED zones hold outputs.
fn holding_zones(scene: &Scene) -> usize {
    led_zones(scene)
        .filter(|zone| !zone.layout.zones.is_empty())
        .count()
}

/// The stack an activation of the whole of `active` leaves over the Default
/// scene, highest first.
fn stack_of(active: Option<&Scene>, default_scene: &Scene) -> Vec<StackEntry> {
    active
        .filter(|scene| !scene.zones.is_empty())
        .into_iter()
        .chain([default_scene])
        .map(|scene| StackEntry {
            scene_id: scene.id,
            priority: scene.priority,
            coverage: covered_zones(scene),
            screens: true,
            dials: BTreeMap::new(),
        })
        .collect()
}

/// Whether `other` already has every LED zone of `scene`, exactly.
fn adds_no_zone(scene: &Scene, other: &Scene) -> bool {
    led_zones(scene).all(|zone| {
        led_zones(other)
            .find(|candidate| candidate.id == zone.id)
            .is_some_and(|candidate| candidate.record() == zone.record())
    })
}

/// The scene whose zones become the records, and those: the first that
/// divides outputs between two zones, else the first that holds any output,
/// else the first with an LED zone. `preferred` is asked first, then the
/// Default scene, then the named scenes by how much of the rig they know.
/// One whose zones cannot hold what the scene `on_screen` lights is passed
/// over, which the scene on screen itself never is.
fn partition_source(
    scenes: &[Scene],
    preferred: usize,
    on_screen: usize,
) -> Option<(usize, Vec<ZoneRecord>)> {
    let mut named = (DEFAULT_SCENE + 1..scenes.len()).collect::<Vec<_>>();
    named.sort_by_key(|index| {
        let scene = &scenes[*index];
        let outputs = led_zones(scene).map(|zone| zone.layout.zones.len()).sum();
        let zones = holding_zones(scene);
        Reverse::<(usize, usize, u64, Reverse<Uuid>)>((
            outputs,
            zones,
            scene.zones_revision,
            Reverse(scene.id.0),
        ))
    });
    let order = [preferred, DEFAULT_SCENE].into_iter().chain(named);
    [2, 1, 0].into_iter().find_map(|least| {
        order
            .clone()
            .filter(|index| {
                led_zones(&scenes[*index]).next().is_some()
                    && holding_zones(&scenes[*index]) >= least
            })
            .find_map(|index| {
                let mut records = records_of(&scenes[index]);
                place_outputs_of(&mut records, &scenes[on_screen]).then_some((index, records))
            })
    })
}

/// A scene's LED zones as records, with the rig's invariants made true.
///
/// A scene that validates already has them, except for a missing primary
/// zone. The zone with the most outputs becomes primary then, because the
/// primary zone speaks for the rig. An output two zones hold stays with a
/// custom zone over the primary one, which holds what no other zone claims,
/// and with the earlier of two custom zones.
fn records_of(scene: &Scene) -> Vec<ZoneRecord> {
    let mut seen = HashSet::new();
    let mut records = led_zones(scene)
        .filter(|zone| seen.insert(zone.id))
        .map(Zone::record)
        .collect::<Vec<_>>();
    let primary = records
        .iter()
        .position(|record| record.role == ZoneRole::Primary)
        .or_else(|| {
            (0..records.len())
                .max_by_key(|index| (records[*index].layout.zones.len(), Reverse(*index)))
        });
    for (index, record) in records.iter_mut().enumerate() {
        record.role = if Some(index) == primary {
            ZoneRole::Primary
        } else {
            ZoneRole::Custom
        };
    }
    let mut claimed = HashSet::new();
    for role in [ZoneRole::Custom, ZoneRole::Primary] {
        for record in records.iter_mut().filter(|record| record.role == role) {
            record
                .layout
                .zones
                .retain(|output| claimed.insert(output.id.clone()));
        }
    }
    records
}

/// Number every record whose name an earlier one already has, skipping the
/// numbers other records use.
fn make_names_unique(records: &mut [ZoneRecord]) -> Vec<RenamedZone> {
    let mut names = records
        .iter()
        .map(|record| zone_name_key(&record.name))
        .collect::<HashSet<_>>();
    let mut seen = HashSet::new();
    let mut renamed = Vec::new();
    for record in records {
        if seen.insert(zone_name_key(&record.name)) {
            continue;
        }
        let base = record.name.trim();
        let mut number = 2;
        let mut name = format!("{base} {number}");
        while !names.insert(zone_name_key(&name)) {
            number += 1;
            name = format!("{base} {number}");
        }
        renamed.push(RenamedZone {
            zone_id: record.id,
            from: std::mem::replace(&mut record.name, name.clone()),
            to: name,
        });
    }
    renamed
}

/// Make the records hold every LED `scene` lights, and return whether they
/// can.
///
/// An output a record has under the same id keeps its zone there, with the
/// LEDs it has in `scene`. An output whose LEDs no record has joins the
/// primary one, where the scene placed it. Neither is possible where an
/// output the scene does not know has some of the same LEDs. Nor can an
/// output that a layer is scoped to be part of a longer one, where the layer
/// would have to leave the rest of it dark.
fn place_outputs_of(records: &mut [ZoneRecord], scene: &Scene) -> bool {
    let lit = led_zones(scene)
        .flat_map(|zone| &zone.layout.zones)
        .collect::<Vec<_>>();
    let named = |id: &str| lit.iter().find(|output| output.id == id).copied();
    let mut placed = Vec::new();
    for held in records
        .iter_mut()
        .flat_map(|record| &mut record.layout.zones)
    {
        if let Some(output) = named(&held.id)
            && !(held.shares_segment(output) && held.led_run() == output.led_run())
        {
            held.clone_from(output);
            placed.push(output);
        }
    }

    let held = records
        .iter()
        .flat_map(|record| &record.layout.zones)
        .collect::<Vec<_>>();
    let (renamed, missing): (Vec<_>, Vec<_>) = lit
        .iter()
        .copied()
        .filter(|output| held.iter().all(|held| held.id != output.id))
        .partition(|output| hold_all_leds(&held, output));
    let scoped = |output: &&&Output| {
        led_zones(scene)
            .flat_map(|zone| &zone.layers)
            .filter_map(|layer| layer.scope.as_ref())
            .any(|scope| scope.contains(&output.id))
    };
    if renamed.iter().filter(scoped).any(|output| {
        held.iter()
            .filter(|held| held.shares_leds(output))
            .any(|held| !hold_all_leds(&[output], held))
    }) {
        return false;
    }
    placed.extend(&missing);
    if held
        .iter()
        .filter(|held| named(&held.id).is_none())
        .any(|held| placed.iter().any(|output| held.shares_leds(output)))
    {
        return false;
    }
    let missing = missing.into_iter().cloned().collect::<Vec<_>>();
    if let Some(primary) = records
        .iter_mut()
        .find(|record| record.role == ZoneRole::Primary)
    {
        for output in missing {
            if primary.layout.zones.iter().all(|held| held.id != output.id) {
                primary.layout.zones.push(output);
            }
        }
    }
    true
}

/// Split the one zone that holds an undivided scene's outputs into a zone
/// per record that holds any of them, so each output keeps its layers.
///
/// One part is the zone itself with every layer under its own id: that of
/// the record that has the zone's id, whatever outputs it holds now, else the
/// primary record's if it has one. The others are copies without the layers
/// scoped to outputs they lack. A copied layer is a layer of its own, so it
/// gets an id of its own, derived from the record's and the original's.
fn divide_along(records: &[ZoneRecord], scene: &mut Scene) {
    let holds_outputs = |zone: &Zone| zone.is_led_zone() && !zone.layout.zones.is_empty();
    let Some(index) = scene.zones.iter().position(holds_outputs) else {
        return;
    };
    let whole = scene.zones.remove(index);
    let mut lit = records
        .iter()
        .filter(|record| {
            record.id == whole.id || shared_outputs(&record.layout.zones, &whole.layout.zones) > 0
        })
        .collect::<Vec<_>>();
    lit.sort_by_key(|record| (record.id != whole.id, record.role != ZoneRole::Primary));
    if let (UnassignedBehavior::Fallback(zone_id), Some(first)) =
        (&mut scene.unassigned_behavior, lit.first())
        && *zone_id == whole.id
    {
        *zone_id = first.id;
    }
    for (part, record) in lit.into_iter().enumerate() {
        let mut zone = whole.clone();
        zone.id = record.id;
        if part > 0 {
            let outputs = &record.layout.zones;
            screens::follow_outputs(&mut zone, outputs);
            zone.layers.retain(|layer| {
                layer
                    .scope
                    .as_ref()
                    .is_none_or(|scope| outputs.iter().any(|output| scope.contains(&output.id)))
            });
            for layer in &mut zone.layers {
                layer.id = SceneLayerId::from_uuid(Uuid::new_v5(
                    &record.id.0,
                    layer.id.as_uuid().as_bytes(),
                ));
            }
        }
        scene.zones.push(zone);
    }
}

/// Move the scoped layers of a zone that is going away to the looks of the
/// records that hold their outputs, and count them.
///
/// A layer moves when it was showing on one of the zone's outputs, every
/// output it names that is still in the rig is in one record, the scene has
/// a look for that record, and the look has no layer with its id. A layer of
/// a zone that was off arrives switched off.
fn carry_scoped_layers(
    records: &[ZoneRecord],
    looks: &mut HashMap<ZoneId, ZoneLook>,
    mut zone: Zone,
) -> usize {
    let dormant = zone
        .layers
        .iter()
        .filter(|layer| zone.layer_is_dormant(layer))
        .map(|layer| layer.id)
        .collect::<HashSet<_>>();
    zone.layers.retain(|layer| !dormant.contains(&layer.id));
    let rig = records
        .iter()
        .flat_map(|record| record.layout.zones.iter().cloned())
        .collect::<Vec<_>>();
    screens::follow_outputs(&mut zone, &rig);

    let mut kept = 0;
    for mut layer in zone.layers {
        let Some(scope) = &layer.scope else {
            continue;
        };
        let mut holders = records.iter().filter(|record| {
            record
                .layout
                .zones
                .iter()
                .any(|output| scope.contains(&output.id))
        });
        let (Some(holder), None) = (holders.next(), holders.next()) else {
            continue;
        };
        let Some(look) = looks
            .get_mut(&holder.id)
            .filter(|look| look.layers.iter().all(|held| held.id != layer.id))
        else {
            continue;
        };
        layer.enabled &= zone.enabled;
        look.layers.push(layer);
        kept += 1;
    }
    kept
}

fn dropped_zone(scene: &Scene, zone: &Zone, reason: DropReason) -> DroppedZone {
    DroppedZone {
        scene_id: scene.id,
        scene_name: scene.name.clone(),
        zone_id: zone.id,
        zone_name: zone.name.clone(),
        layers: zone.layers.len(),
        layers_kept: 0,
        members: zone.layout.zones.len(),
        reason,
    }
}
