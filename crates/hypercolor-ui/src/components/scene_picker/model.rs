//! Leptos-free rules behind the scene picker and the phone's scene list.
//!
//! Several scenes can be on at once, each in its own zones. A row says
//! which zones its scene is for when that is only some of them, where the
//! scene is on, and what it offers for the zone being edited. A rig with
//! one zone reads none of that: its rows are a plain choice of one scene.

use std::collections::{BTreeSet, HashSet};

use hypercolor_types::scene::{SceneKind, SceneMutationMode};

use crate::api;
use crate::label_utils::join_names;
use crate::zones::surface::{Surface, surfaces_from_zones};

/// How many zone dots a row draws before it counts the rest.
pub const MAX_DOTS: usize = 5;

/// A zone as a scene row and a checklist draw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneMark {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

impl From<&Surface> for ZoneMark {
    fn from(zone: &Surface) -> Self {
        Self {
            id: zone.id.clone(),
            name: zone.name.clone(),
            color: zone.color.clone(),
        }
    }
}

/// The names of `zones` in a sentence: "Desk and Shelf".
#[must_use]
pub fn zone_names(zones: &[ZoneMark]) -> String {
    join_names(
        &zones
            .iter()
            .map(|zone| zone.name.as_str())
            .collect::<Vec<_>>(),
    )
}

/// "This zone only" on a row: the zone it changes, and what it sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThisZoneOnly {
    pub zone: ZoneMark,
    /// The zones the scene is on in afterwards, in rig order. A request
    /// replaces the zones a scene has, so the ones that show it already go
    /// along and nothing but `zone` changes.
    pub zones: Vec<String>,
}

/// One scene in the list. `id` is `None` for the Default row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneRow {
    /// Saved scene id, or `None` for the Default row.
    pub id: Option<String>,
    /// User-facing name.
    pub label: String,
    /// Locked scenes carry a lock glyph; they can still be put on.
    pub locked: bool,
    /// Whether this is the scene put on last, which the trigger names.
    pub top: bool,
    /// Whether the scene is on in every zone it covers, so choosing it
    /// again would change nothing.
    pub settled: bool,
    /// The zones that show it, in rig order. Empty on a rig with one zone.
    pub shown: Vec<ZoneMark>,
    /// The zones a scene for part of the rig covers, in rig order. Empty
    /// for one that covers the whole rig.
    pub dots: Vec<ZoneMark>,
    /// Where the scene is on, in words, when the check alone does not say.
    pub on_words: Option<String>,
    /// What "This zone only" does, when the row offers it.
    pub this_zone: Option<ThisZoneOnly>,
}

impl SceneRow {
    /// The row's identity in a list: the scene id, empty for Default. The
    /// same token [`api::SceneSwitch::scene_token`] reports.
    #[must_use]
    pub fn token(&self) -> &str {
        self.id.as_deref().unwrap_or_default()
    }

    /// Whether the scene is on anywhere.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.top || !self.shown.is_empty()
    }

    /// `aria-checked`: "mixed" for a scene that is on in some of the zones
    /// it covers.
    #[must_use]
    pub fn checked(&self) -> &'static str {
        if self.settled {
            "true"
        } else if self.is_on() {
            "mixed"
        } else {
            "false"
        }
    }

    /// The zones the row can take its scene off. Default is on beneath
    /// every scene and comes off nowhere.
    #[must_use]
    pub fn removable(&self) -> &[ZoneMark] {
        if self.id.is_some() { &self.shown } else { &[] }
    }

    /// The zones `dots` stands for, in words for the hover title and for
    /// screen readers.
    #[must_use]
    pub fn dots_words(&self) -> Option<String> {
        (!self.dots.is_empty()).then(|| format!("Changes {} only", zone_names(&self.dots)))
    }

    /// What choosing the row asks for: the scene in every zone it covers,
    /// or nothing while it is on in all of them.
    #[must_use]
    pub fn choose(&self) -> Option<api::SceneSwitch> {
        (!self.settled).then(|| api::SceneSwitch::PutOn {
            scene: self.id.clone(),
            zones: None,
        })
    }

    /// What "This zone only" asks for.
    #[must_use]
    pub fn choose_this_zone(&self) -> Option<api::SceneSwitch> {
        self.this_zone.as_ref().map(|only| api::SceneSwitch::PutOn {
            scene: self.id.clone(),
            zones: Some(only.zones.clone()),
        })
    }

    /// What taking the scene off `zones` asks for. Only zones that show it
    /// now count: a request names zones and not the scene, so a zone that
    /// has moved on would lose another scene.
    #[must_use]
    pub fn take_off(&self, zones: &BTreeSet<String>) -> Option<api::SceneSwitch> {
        let scene = self.id.clone()?;
        let zones = ticked_zones(&self.shown, zones);
        (!zones.is_empty()).then_some(api::SceneSwitch::TakeOff { scene, zones })
    }
}

/// Where a scene is on, in words. Up to two zones are named, more are
/// counted.
fn on_words(shown: &[ZoneMark], rig: usize) -> Option<String> {
    match shown {
        [] => None,
        _ if shown.len() == rig => Some("On in every zone".to_owned()),
        [_] | [_, _] => Some(format!("On in {}", zone_names(shown))),
        _ => Some(format!("On in {} zones", shown.len())),
    }
}

/// The saved scene the picker names, if any. The Default scene reports
/// `None`; the Default row stands for it.
#[must_use]
pub fn active_saved_scene_id(active: Option<&api::SceneDocument>) -> Option<String> {
    active
        .filter(|scene| scene.kind != SceneKind::Ephemeral)
        .map(|scene| scene.id.to_string())
}

/// The name the trigger shows: the saved scene put on last, or "Default"
/// while no saved scene is on.
#[must_use]
pub fn active_scene_label(active: Option<&api::SceneDocument>) -> String {
    active
        .filter(|scene| scene.kind != SceneKind::Ephemeral)
        .map_or_else(|| "Default".to_owned(), |scene| scene.name.clone())
}

/// Whether the trigger wears the lock: the zone being edited shows the
/// scene the trigger names, and that scene is locked. A lock on a scene
/// that is on elsewhere says nothing about this zone.
#[must_use]
pub fn trigger_locked(active: Option<&api::SceneDocument>, target: Option<&Surface>) -> bool {
    active.is_some_and(|live| {
        target
            .and_then(Surface::locked_scene)
            .is_some_and(|scene| scene.id == live.id)
    })
}

/// The list rows: Default first, always, then every saved scene in list
/// order. A scene the list does not know yet (a fresh activation racing
/// the list refetch) is folded in after Default, so the scene the trigger
/// names always has a row.
///
/// `focused` is the zone being edited. Which zones show a scene is read
/// from the live document, as the trigger and the locks are, so the rows
/// never disagree with them while the list catches up.
#[must_use]
pub fn scene_rows(
    scenes: &[api::SceneSummary],
    active: Option<&api::SceneDocument>,
    focused: Option<&str>,
) -> Vec<SceneRow> {
    let zones = active.map_or_else(Vec::new, |live| surfaces_from_zones(&live.zones));
    let marks: Vec<ZoneMark> = zones.iter().map(ZoneMark::from).collect();
    let top_id = active_saved_scene_id(active);

    // `covers` is `None` for a scene that covers every zone there is.
    let row = |id: Option<&str>, label: &str, locked: bool, covers: Option<HashSet<String>>| {
        let top = top_id.as_deref() == id;
        let plain = SceneRow {
            id: id.map(str::to_owned),
            label: label.to_owned(),
            locked,
            top,
            settled: top,
            ..SceneRow::default()
        };
        if marks.len() < 2 {
            return plain;
        }
        let among = |held: &dyn Fn(&Surface) -> bool| -> Vec<ZoneMark> {
            zones
                .iter()
                .filter(|zone| held(zone))
                .map(ZoneMark::from)
                .collect()
        };
        let shown = among(&|zone| {
            zone.scene.as_ref().is_some_and(|scene| match id {
                Some(id) => scene.id.to_string() == id,
                None => scene.id.is_default(),
            })
        });
        let covered = match covers {
            Some(covers) => among(&|zone| covers.contains(&zone.id)),
            None => marks.clone(),
        };
        let in_list = |list: &[ZoneMark], zone_id: &str| list.iter().any(|zone| zone.id == zone_id);
        let this_zone = focused
            .filter(|_| covered.len() > 1)
            .and_then(|focused| covered.iter().find(|zone| zone.id == focused))
            .filter(|zone| !in_list(&shown, &zone.id))
            .map(|zone| ThisZoneOnly {
                zone: zone.clone(),
                zones: marks
                    .iter()
                    // Default is on beneath the rest already, wherever it
                    // shows, so it is asked for the one zone.
                    .filter(|mark| {
                        mark.id == zone.id || (id.is_some() && in_list(&shown, &mark.id))
                    })
                    .map(|mark| mark.id.clone())
                    .collect(),
            });
        let settled = if covered.is_empty() {
            top
        } else {
            covered.iter().all(|zone| in_list(&shown, &zone.id))
        };
        let on_words =
            on_words(&shown, marks.len()).filter(|_| id.is_some() || shown.len() < marks.len());
        SceneRow {
            settled,
            on_words,
            dots: if covered.len() < marks.len() {
                covered
            } else {
                Vec::new()
            },
            shown,
            this_zone,
            ..plain
        }
    };

    let mut rows = Vec::with_capacity(scenes.len() + 1);
    rows.push(row(None, "Default", false, None));
    if let Some(live) = active.filter(|live| {
        live.kind != SceneKind::Ephemeral
            && !scenes.iter().any(|listed| listed.id == live.id.to_string())
    }) {
        // What it covers is not known yet; the zones that show it are.
        let id = live.id.to_string();
        let covers = zones
            .iter()
            .filter(|zone| zone.scene.as_ref().is_some_and(|scene| scene.id == live.id))
            .map(|zone| zone.id.clone())
            .collect();
        let locked = live.mutation_mode == SceneMutationMode::Snapshot;
        rows.push(row(Some(&id), &live.name, locked, Some(covers)));
    }
    rows.extend(scenes.iter().map(|scene| {
        row(
            Some(&scene.id),
            &scene.name,
            scene.mutation_mode == SceneMutationMode::Snapshot,
            Some(scene.covers.iter().map(ToString::to_string).collect()),
        )
    }));
    rows
}

/// An action listed after the scenes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneAction {
    /// Make a scene from what is showing, or a blank one.
    New,
    /// Rename the saved scene the trigger names.
    Rename,
    /// Delete the saved scene the trigger names.
    Delete,
}

impl SceneAction {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::New => "New scene",
            Self::Rename => "Rename",
            Self::Delete => "Delete",
        }
    }
}

/// The actions after the scene list. New is always offered, so a rig
/// with nothing but Default can still make its first scene. Rename and
/// Delete act on the saved scene the trigger names and are absent while
/// that is Default.
#[must_use]
pub fn scene_actions(active: Option<&api::SceneDocument>) -> Vec<SceneAction> {
    if active_saved_scene_id(active).is_some() {
        vec![SceneAction::New, SceneAction::Rename, SceneAction::Delete]
    } else {
        vec![SceneAction::New]
    }
}

/// One stop of the menu's arrow keys. A row's offers follow the row, which
/// is named by its place in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Scene(usize),
    ThisZone(usize),
    TakeOff(usize),
    Action(SceneAction),
}

/// Every stop of the menu, in the order it is drawn.
#[must_use]
pub fn menu_items(rows: &[SceneRow], actions: &[SceneAction]) -> Vec<MenuItem> {
    rows.iter()
        .enumerate()
        .flat_map(|(index, row)| {
            [
                Some(MenuItem::Scene(index)),
                row.this_zone.as_ref().map(|_| MenuItem::ThisZone(index)),
                (!row.removable().is_empty()).then_some(MenuItem::TakeOff(index)),
            ]
        })
        .flatten()
        .chain(actions.iter().copied().map(MenuItem::Action))
        .collect()
}

/// The ticked zones of a checklist, in its order. A tick left on a zone
/// the list no longer holds counts for nothing.
#[must_use]
pub fn ticked_zones(zones: &[ZoneMark], ticked: &BTreeSet<String>) -> Vec<String> {
    zones
        .iter()
        .filter(|zone| ticked.contains(&zone.id))
        .map(|zone| zone.id.clone())
        .collect()
}

/// The ticks "Take off" starts with: the zone being edited when it shows
/// the scene, else every zone that does.
#[must_use]
pub fn take_off_ticks(shown: &[ZoneMark], focused: Option<&str>) -> BTreeSet<String> {
    shown
        .iter()
        .find(|zone| focused == Some(zone.id.as_str()))
        .map_or_else(
            || shown.iter().map(|zone| zone.id.clone()).collect(),
            |zone| BTreeSet::from([zone.id.clone()]),
        )
}

/// What a new scene starts from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NewSceneStart {
    /// A copy of what is showing now.
    #[default]
    Duplicate,
    /// Nothing in any of its zones.
    Blank,
}

/// No zone is ticked, so there is nothing to make a scene of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoZones;

/// The zones a new scene covers: the whole rig, or the ones ticked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneZones {
    /// Whether the checklist counts. Off is the whole rig.
    pub some: bool,
    pub ticked: BTreeSet<String>,
}

impl SceneZones {
    /// The whole rig, with the zone being edited ticked for whoever turns
    /// to the checklist.
    #[must_use]
    pub fn starting_at(focused: Option<&str>) -> Self {
        Self {
            some: false,
            ticked: focused.map(str::to_owned).into_iter().collect(),
        }
    }

    /// The `zones` a request carries: none for the whole rig, else the
    /// ticked zones in rig order. A rig with one zone has no checklist and
    /// always saves whole.
    ///
    /// # Errors
    /// [`NoZones`] when the checklist counts and nothing in it is ticked.
    pub fn request(&self, rig: &[ZoneMark]) -> Result<Option<Vec<String>>, NoZones> {
        if !self.some || rig.len() < 2 {
            return Ok(None);
        }
        let zones = ticked_zones(rig, &self.ticked);
        if zones.is_empty() {
            Err(NoZones)
        } else {
            Ok(Some(zones))
        }
    }

    /// What making the scene does, said under the choices.
    #[must_use]
    pub const fn describe(&self, start: NewSceneStart, multi_zone: bool) -> &'static str {
        match (start, multi_zone, self.some) {
            (NewSceneStart::Duplicate, false, _) => "Copies what is showing now.",
            (NewSceneStart::Blank, false, _) => "Starts with no effects.",
            (NewSceneStart::Duplicate, true, false) => "Copies what every zone shows now.",
            (NewSceneStart::Blank, true, false) => "Covers every zone, with no effects yet.",
            (NewSceneStart::Duplicate, true, true) => {
                "Copies what these zones show now. Other zones stay as they are when you put it on."
            }
            (NewSceneStart::Blank, true, true) => {
                "Covers these zones, with no effects yet. Other zones stay as they are when you put it on."
            }
        }
    }
}
