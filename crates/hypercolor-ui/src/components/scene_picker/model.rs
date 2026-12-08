//! Leptos-free rules behind the scene picker and the phone's scene list.
//!
//! Several scenes can be on at once, each in its own zones. A row says
//! which zones its scene is for when that is only some of them, where the
//! scene is on, and what it offers for the zone being edited. A rig with
//! one zone reads none of that: its rows are a plain choice of one scene.

use std::collections::{BTreeSet, HashSet};

use hypercolor_types::scene::{SceneKind, SceneMutationMode, ZoneRole};

use crate::api;
use crate::label_utils::join_names;
use crate::zones::shown::{outranks_default, scene_label, yields_to_default};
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
    /// The zone "This zone only" puts the scene on in, when the row offers
    /// it.
    pub this_zone: Option<ZoneMark>,
    /// Why choosing the row could change nothing, when it could not.
    pub unavailable: Option<String>,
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

    /// The line under the name: why the scene can't be put on, or where it
    /// is on.
    #[must_use]
    pub fn note(&self) -> Option<&str> {
        self.unavailable.as_deref().or(self.on_words.as_deref())
    }

    /// What choosing the row asks for: the scene in every zone it covers,
    /// or nothing while it is on in all of them or can't be put on.
    #[must_use]
    pub fn choose(&self) -> Option<api::SceneSwitch> {
        (!self.settled && self.unavailable.is_none()).then(|| api::SceneSwitch::PutOn {
            scene: self.id.clone(),
            zones: None,
        })
    }

    /// What "This zone only" asks for.
    #[must_use]
    pub fn choose_this_zone(&self) -> Option<api::SceneSwitch> {
        self.this_zone.as_ref().map(|zone| api::SceneSwitch::PutOn {
            scene: self.id.clone(),
            zones: Some(vec![zone.id.clone()]),
        })
    }

    /// What taking the scene off `zones` asks for, of those that show it.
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
/// `empty` names the saved scenes that hold nothing for this rig, and
/// `focused` the zone being edited. Which zones show a scene is read from
/// the live document, as the trigger and the locks are, so the rows never
/// disagree with them while the list catches up.
#[must_use]
pub fn scene_rows(
    scenes: &[api::SceneSummary],
    empty: &HashSet<String>,
    active: Option<&api::SceneDocument>,
    focused: Option<&str>,
) -> Vec<SceneRow> {
    let zones = active.map_or_else(Vec::new, |live| surfaces_from_zones(&live.zones));
    let marks: Vec<ZoneMark> = zones.iter().map(ZoneMark::from).collect();
    let top_id = active_saved_scene_id(active);
    let screen_taken = active.is_some_and(|live| {
        live.zones
            .iter()
            .filter(|zone| zone.role == ZoneRole::Display)
            .filter_map(|zone| zone.scene.as_ref())
            .any(|scene| !scene.id.is_default())
    });

    // `covers` is `None` for a scene that covers every zone there is.
    let row = |id: Option<&str>, label: &str, locked: bool, covers: Option<HashSet<String>>| {
        let top = top_id.as_deref() == id;
        let unavailable = match id {
            Some(id) => empty
                .contains(id)
                .then(|| "Has nothing to show on this rig".to_owned()),
            None => default_is_outranked(active, scenes),
        };
        let plain = SceneRow {
            id: id.map(str::to_owned),
            label: label.to_owned(),
            locked,
            top,
            settled: top,
            unavailable,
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
            .and_then(|focused| zones.iter().find(|zone| zone.id == focused))
            .filter(|zone| in_list(&covered, &zone.id) && !in_list(&shown, &zone.id))
            // Default takes no zone from a scene that outranks it.
            .filter(|zone| {
                let returns = |scene| yields_to_default(scenes, scene);
                id.is_some() || zone.scene.as_ref().is_some_and(returns)
            })
            .map(ZoneMark::from);
        let settled = if covered.is_empty() {
            top
        } else {
            // Default has the screens to take back as well.
            covered.iter().all(|zone| in_list(&shown, &zone.id)) && (id.is_some() || !screen_taken)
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

/// Why putting Default on could change nothing: every scene that is on, in a
/// zone or on a screen, outranks what a person puts on and stays.
fn default_is_outranked(
    active: Option<&api::SceneDocument>,
    scenes: &[api::SceneSummary],
) -> Option<String> {
    let mut on: Vec<&str> = Vec::new();
    for scene in active?.zones.iter().filter_map(|zone| zone.scene.as_ref()) {
        if scene.id.is_default() {
            continue;
        }
        if !outranks_default(scenes, scene) {
            return None;
        }
        if !on.contains(&scene_label(scene)) {
            on.push(scene_label(scene));
        }
    }
    let stay = if on.len() == 1 { "stays" } else { "stay" };
    (!on.is_empty()).then(|| format!("{} {stay} on over it", join_names(&on)))
}

/// Whether some zone shows the scene `token` names, so that it can come off.
#[must_use]
pub fn can_take_off(rows: &[SceneRow], token: &str) -> bool {
    rows.iter()
        .any(|row| row.token() == token && !row.removable().is_empty())
}

/// One stop of the menu's arrow keys, told apart by what it does: the scene
/// it acts on, by its row's token, and the zone it acts in. A list that
/// changes under the highlight never hands it to another action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    /// Put the scene on in every zone it covers.
    Scene(String),
    ThisZone {
        scene: String,
        zone: String,
    },
    TakeOff {
        scene: String,
        /// The one zone it comes off at once. `None` opens the checklist.
        zone: Option<String>,
    },
    /// Rename or delete the scene.
    Edit(String),
    /// Make a scene from what is showing, or a blank one.
    New,
}

impl MenuItem {
    /// The scene the item belongs to, by its row's token.
    #[must_use]
    pub fn scene(&self) -> Option<&str> {
        match self {
            Self::Scene(scene)
            | Self::ThisZone { scene, .. }
            | Self::TakeOff { scene, .. }
            | Self::Edit(scene) => Some(scene),
            Self::New => None,
        }
    }
}

impl SceneRow {
    /// "This zone only" as a stop of the menu, when the row offers it.
    #[must_use]
    pub fn this_zone_item(&self) -> Option<MenuItem> {
        self.this_zone.as_ref().map(|zone| MenuItem::ThisZone {
            scene: self.token().to_owned(),
            zone: zone.id.clone(),
        })
    }

    /// "Take off" as a stop of the menu, when the row offers it.
    #[must_use]
    pub fn take_off_item(&self) -> Option<MenuItem> {
        let zone = match self.removable() {
            [] => return None,
            [zone] => Some(zone.id.clone()),
            _ => None,
        };
        Some(MenuItem::TakeOff {
            scene: self.token().to_owned(),
            zone,
        })
    }

    /// Rename or delete as a stop of the menu. Default is nobody's to name.
    #[must_use]
    pub fn edit_item(&self) -> Option<MenuItem> {
        self.id.clone().map(MenuItem::Edit)
    }
}

/// Every stop of the menu, in the order it is drawn: each row with what it
/// offers, then "New scene", which is always there, so a rig with nothing
/// but Default can make its first scene.
#[must_use]
pub fn menu_items(rows: &[SceneRow]) -> Vec<MenuItem> {
    rows.iter()
        .flat_map(|row| {
            [
                Some(MenuItem::Scene(row.token().to_owned())),
                row.this_zone_item(),
                row.take_off_item(),
                row.edit_item(),
            ]
        })
        .flatten()
        .chain([MenuItem::New])
        .collect()
}

/// Where the highlight sits among `items`: on the action it was put on, or,
/// once that is gone, on the row the action belonged to.
#[must_use]
pub fn highlighted_at(highlighted: Option<&MenuItem>, items: &[MenuItem]) -> Option<usize> {
    let highlighted = highlighted?;
    let at = |item: &MenuItem| items.iter().position(|other| other == item);
    at(highlighted).or_else(|| at(&MenuItem::Scene(highlighted.scene()?.to_owned())))
}

/// What Enter does with the highlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press {
    Run(MenuItem),
    /// The action is gone. The highlight moves here and nothing runs:
    /// nobody has asked for this one.
    Moved(MenuItem),
    /// Nothing is highlighted.
    Nothing,
}

/// [`Press`] for the highlight among `items` as they are now.
#[must_use]
pub fn press(highlighted: Option<&MenuItem>, items: &[MenuItem]) -> Press {
    match highlighted_at(highlighted, items).map(|index| items[index].clone()) {
        Some(item) if Some(&item) == highlighted => Press::Run(item),
        Some(item) => Press::Moved(item),
        None => Press::Nothing,
    }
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

/// Why a checklist of zones can't be made a scene of yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZonesGap {
    NoneTicked,
    /// The rig has not been read, so nobody can say what its zones are.
    Unknown,
    /// A zone that was ticked has been deleted since.
    Gone,
}

impl ZonesGap {
    /// What the form says about it. An empty checklist speaks for itself.
    #[must_use]
    pub const fn words(self) -> Option<&'static str> {
        match self {
            Self::NoneTicked => None,
            Self::Unknown => Some("Your zones couldn't be read, so there are none to tick yet."),
            Self::Gone => Some("A zone you ticked has been deleted."),
        }
    }
}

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

    /// The `zones` a request carries: none for the whole rig, which only a
    /// person chooses, else the ticked zones in rig order. `rig` is `None`
    /// while the rig has not been read.
    ///
    /// # Errors
    /// [`ZonesGap`] when the checklist counts and does not say which zones.
    pub fn request(&self, rig: Option<&[ZoneMark]>) -> Result<Option<Vec<String>>, ZonesGap> {
        if !self.some {
            return Ok(None);
        }
        let zones = ticked_zones(rig.ok_or(ZonesGap::Unknown)?, &self.ticked);
        if zones.len() < self.ticked.len() {
            Err(ZonesGap::Gone)
        } else if zones.is_empty() {
            Err(ZonesGap::NoneTicked)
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
