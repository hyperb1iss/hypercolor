//! Which scene a zone or a screen shows, and what that scene's lock keeps.
//!
//! Zones belong to the rig and several scenes can be on at once, each in
//! its own zones. So a lock is a fact about a zone: it comes from the scene
//! that zone shows, never from the scene that was put on last. A screen
//! reads its own from the zone the live document lists for it, which may
//! name another scene than the zone that places the screen.
//!
//! A locked scene keeps its layers and controls as they were saved. The
//! rest goes on working: power, brightness, picking an effect or a preset,
//! and everything about the zone itself (its name, color, devices, and
//! layout), which no scene holds. Kept Leptos-free for tests.

use hypercolor_types::api::scene::{SceneDocument, ZoneResource, ZoneSceneRef};
use hypercolor_types::api::scenes::SceneSummary;
use hypercolor_types::scene::{SceneId, SceneMutationMode, ScenePriority, ZoneRole};

use super::surface::{Surface, multi_led_zone};

/// Whether a scene keeps its layers and controls as they were saved.
#[must_use]
pub fn scene_locked(scene: &ZoneSceneRef) -> bool {
    scene.mutation_mode == SceneMutationMode::Snapshot
}

/// The name a scene goes by. The scene that is always on beneath the saved
/// ones is "Default" whatever it is stored as.
#[must_use]
pub fn scene_label(scene: &ZoneSceneRef) -> &str {
    if scene.id.is_default() {
        "Default"
    } else {
        &scene.name
    }
}

/// Whether the scene `shown` is known to outrank what a person puts on.
/// Default takes no zone from it.
#[must_use]
pub fn outranks_default(scenes: &[SceneSummary], shown: &ZoneSceneRef) -> bool {
    listed(scenes, shown).is_some_and(|scene| scene.priority > ScenePriority::USER.0)
}

/// Whether putting Default on is known to take the scene `shown` off. A
/// scene the list does not hold yet could be one that stays.
#[must_use]
pub fn yields_to_default(scenes: &[SceneSummary], shown: &ZoneSceneRef) -> bool {
    listed(scenes, shown).is_some_and(|scene| scene.priority <= ScenePriority::USER.0)
}

fn listed<'a>(scenes: &'a [SceneSummary], shown: &ZoneSceneRef) -> Option<&'a SceneSummary> {
    let id = shown.id.to_string();
    scenes.iter().find(|scene| scene.id == id)
}

impl Surface {
    /// The locked scene this zone shows, if the scene it shows is locked.
    #[must_use]
    pub fn locked_scene(&self) -> Option<&ZoneSceneRef> {
        self.scene.as_ref().filter(|scene| scene_locked(scene))
    }

    /// The name of the scene this zone shows, when that is not the scene
    /// the scene picker names. `None` on a rig with one zone, which has no
    /// zone to tell apart from the rest.
    #[must_use]
    pub fn other_scene<'a>(&'a self, live: Option<&SceneDocument>) -> Option<&'a str> {
        other_scene(self.scene.as_ref(), live)
    }
}

fn other_scene<'a>(
    shown: Option<&'a ZoneSceneRef>,
    live: Option<&SceneDocument>,
) -> Option<&'a str> {
    let live = live?;
    shown
        .filter(|scene| scene.id != live.id && multi_led_zone(&live.zones))
        .map(scene_label)
}

/// Something a person may do to a zone or a screen, or to what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneEdit {
    /// Add, change, reorder, retarget, or delete a layer. A screen's face
    /// is a layer.
    Layers,
    /// Change an effect's or a face's controls.
    Controls,
    /// Put an effect's controls back to its defaults, which replaces its
    /// layer. "Default" among the presets is this, and not a preset.
    ResetControls,
    /// Remove everything the zone shows.
    Clear,
    /// Change what devices in no zone do. The scene in the primary zone
    /// says, so this is judged by that zone.
    UnassignedDevices,
    /// Pick another effect. The locked scene lets go of the zone.
    Effect,
    /// Pick a preset, which applies its effect again.
    Preset,
    Power,
    Brightness,
    /// The zone's own name, color, place, devices, or layout.
    Zone,
}

/// Why `edit` is refused in a zone or on a screen that shows `shown`, in
/// words, or `None` when it goes through. The one place that says what a
/// lock refuses: everything that offers an edit asks here.
#[must_use]
pub fn refusal(edit: SceneEdit, shown: Option<&ZoneSceneRef>) -> Option<String> {
    let name = scene_label(shown.filter(|scene| scene_locked(scene))?);
    match edit {
        SceneEdit::Layers | SceneEdit::Controls | SceneEdit::ResetControls | SceneEdit::Clear => {
            Some(format!(
                "{name} is locked. Its layers and controls can't be changed."
            ))
        }
        SceneEdit::UnassignedDevices => Some(format!(
            "{name} is locked. What it does with unassigned devices can't be changed."
        )),
        SceneEdit::Effect
        | SceneEdit::Preset
        | SceneEdit::Power
        | SceneEdit::Brightness
        | SceneEdit::Zone => None,
    }
}

/// What an edit of a zone is made under: the scene it goes to, and why that
/// scene refuses it, when it does.
///
/// An edit under way (a drag, a name being typed, a value not sent yet)
/// belongs to the terms it was begun under. A zone can go to another scene
/// meanwhile, and that scene can hold a copy of the same layer under the same
/// id, so nothing but the scene tells the two apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditTerms {
    pub scene: Option<SceneId>,
    pub refusal: Option<String>,
}

impl EditTerms {
    /// The terms for `edit` in a zone or on a screen that shows `shown`.
    #[must_use]
    pub fn of(edit: SceneEdit, shown: Option<&ZoneSceneRef>) -> Self {
        Self {
            scene: shown.map(|scene| scene.id),
            refusal: refusal(edit, shown),
        }
    }

    /// Whether an edit begun under these terms can still be made under `now`:
    /// it goes to the same scene, and the scene takes it.
    #[must_use]
    pub fn stand(&self, now: &Self) -> bool {
        self.scene == now.scene && now.refusal.is_none()
    }
}

/// The scene whose look the zone `zone_id` shows, which is where an edit to
/// it lands. Not the scene put on last, which can be on in other zones. A
/// daemon that names no scene by zone has one scene for all of them.
#[must_use]
pub fn look_scene(live: &SceneDocument, zone_id: &str) -> SceneId {
    zone_scene(&live.zones, zone_id).map_or(live.id, |scene| scene.id)
}

/// The scene the zone `zone_id` shows. A display zone names the scene that
/// says what its screen shows.
#[must_use]
pub fn zone_scene<'a>(zones: &'a [ZoneResource], zone_id: &str) -> Option<&'a ZoneSceneRef> {
    zones
        .iter()
        .find(|zone| zone.id.to_string() == zone_id)?
        .scene
        .as_ref()
}

/// The scene the primary zone shows, which also says what belongs to no
/// zone.
#[must_use]
pub fn primary_scene(zones: &[ZoneResource]) -> Option<&ZoneSceneRef> {
    zones
        .iter()
        .find(|zone| zone.role == ZoneRole::Primary)?
        .scene
        .as_ref()
}

/// The scene that says what the screen `device_id` shows. `None` when the
/// rig does not list the screen, or no scene gives it anything.
#[must_use]
pub fn screen_scene<'a>(zones: &'a [ZoneResource], device_id: &str) -> Option<&'a ZoneSceneRef> {
    zones
        .iter()
        .find(|zone| {
            zone.display_target
                .as_ref()
                .is_some_and(|target| target.device_id.to_string() == device_id)
        })?
        .scene
        .as_ref()
}

/// The one scene to name for several screens edited together: a locked one
/// if any of them shows it, because it refuses the edit, else the scene
/// they all show. `None` when they show different scenes and none is
/// locked.
#[must_use]
pub fn screens_scene<'a>(
    zones: &'a [ZoneResource],
    device_ids: &[String],
) -> Option<&'a ZoneSceneRef> {
    let shown: Vec<&ZoneSceneRef> = device_ids
        .iter()
        .filter_map(|device_id| screen_scene(zones, device_id))
        .collect();
    let first = *shown.first()?;
    shown
        .iter()
        .copied()
        .find(|scene| scene_locked(scene))
        .or_else(|| shown.iter().all(|scene| *scene == first).then_some(first))
}

/// What an editor says about the scene its layers belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneNote {
    pub name: String,
    /// Whether the scene is another than the one the scene picker names.
    pub other: bool,
    /// Why its layers and controls can't be edited, when they can't.
    pub refusal: Option<String>,
}

impl SceneNote {
    /// The note in full, for its hover title and for screen readers.
    #[must_use]
    pub fn title(&self) -> String {
        self.refusal
            .clone()
            .unwrap_or_else(|| format!("Shows {}", self.name))
    }
}

/// The note beside a zone or a screen being edited, when there is one to
/// make: it shows another scene than the one the picker names, or the
/// scene it shows is locked.
#[must_use]
pub fn scene_note(shown: Option<&ZoneSceneRef>, live: Option<&SceneDocument>) -> Option<SceneNote> {
    let scene = shown?;
    let note = SceneNote {
        name: scene_label(scene).to_owned(),
        other: other_scene(shown, live).is_some(),
        refusal: refusal(SceneEdit::Layers, shown),
    };
    (note.other || note.refusal.is_some()).then_some(note)
}

/// [`scene_note`] for screens selected together. A face saved with its
/// screen (`kept`) comes from no scene, so of that only a lock is worth
/// saying: it refuses a face of the scene's own.
#[must_use]
pub fn screens_note(live: &SceneDocument, device_ids: &[String], kept: bool) -> Option<SceneNote> {
    let note = scene_note(screens_scene(&live.zones, device_ids), Some(live))?;
    let note = SceneNote {
        other: note.other && !kept,
        ..note
    };
    (note.other || note.refusal.is_some()).then_some(note)
}

/// What the Effects page says when the zone it edits shows a locked scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockNotice {
    /// The locked scene's name, which opens the sentence.
    pub scene: String,
    /// The rest of it: what is refused, and what is not.
    pub detail: String,
    /// The button that returns the zone to Default. `None` for a scene that
    /// Default takes no zone from.
    pub action: Option<String>,
    /// The one zone the button frees.
    pub zone_id: String,
}

/// The notice for the zone being edited, or `None` while the scene it shows
/// can be edited, whatever else is on. A rig with one zone reads no zone in
/// it. `scenes` is the library, which says what outranks Default.
#[must_use]
pub fn lock_notice(
    target: Option<&Surface>,
    multi_zone: bool,
    scenes: &[SceneSummary],
) -> Option<LockNotice> {
    let zone = target?;
    let shown = zone.locked_scene()?;
    let scene = scene_label(shown).to_owned();
    let (off, action) = if multi_zone {
        (
            format!("off {}", zone.name),
            format!("Return {} to Default", zone.name),
        )
    } else {
        ("off".to_owned(), "Return to Default".to_owned())
    };
    Some(LockNotice {
        scene,
        detail: format!(
            " is locked, so its layers and controls can't be changed. Picking an effect or a \
             preset still works, and takes the scene {off}."
        ),
        action: yields_to_default(scenes, shown).then_some(action),
        zone_id: zone.id.clone(),
    })
}
