//! The scene each step was made in, and what of a step that leaves to replay.
//!
//! A zone belongs to the rig and stays what it is when scenes change. What it
//! shows is a scene's, and zones can show different ones: a layer taken out
//! of the desk under Evening is Evening's, and putting it back while the desk
//! shows Default would write it into Default. So a step keeps the scene every
//! zone showed as it was made, and its layers, power, and brightness replay
//! only where that scene is still on and can be edited. Where zones are, what
//! they are called, and what is in them is true in every scene, and replays
//! whatever is on.
//!
//! That is all that ties history to a scene, so it outlives a switch: an edit
//! of the desk can be undone after another scene went on in the theater.

use std::collections::HashMap;

use hypercolor_types::api::scene::{LayerMove, PatchZoneRequest, ZoneResource, ZoneSceneRef};
use hypercolor_types::scene::ZoneRole;

use super::StudioEdit;
use super::layers::{AddedLayer, locate};
use crate::api;
use crate::label_utils::join_names;
use crate::zones::shown::{SceneEdit, refusal, scene_label, zone_scene};
use crate::zones::surface::{multi_led_zone, zone_display_name};

/// What a zone showed when a step was made. A screen can show no scene at
/// all, which is as much a thing to come back to as any scene is.
#[derive(Debug, Clone, PartialEq)]
pub enum Showed {
    Scene(ZoneSceneRef),
    NoScene,
}

impl Showed {
    #[must_use]
    pub fn of(scene: Option<&ZoneSceneRef>) -> Self {
        scene.map_or(Self::NoScene, |scene| Self::Scene(scene.clone()))
    }

    /// Whether a zone that shows `now` shows the same.
    #[must_use]
    pub fn still(&self, now: Option<&ZoneSceneRef>) -> bool {
        match (self, now) {
            (Self::Scene(then), Some(now)) => then.id == now.id,
            (Self::NoScene, None) => true,
            (Self::Scene(_), None) | (Self::NoScene, Some(_)) => false,
        }
    }
}

/// What each zone showed when a step was made, by zone id.
pub type MadeIn = HashMap<String, Showed>;

/// [`MadeIn`] for a step made among `zones` as they are.
#[must_use]
pub fn made_in(zones: &[ZoneResource]) -> MadeIn {
    zones
        .iter()
        .map(|zone| (zone.id.to_string(), Showed::of(zone.scene.as_ref())))
        .collect()
}

/// What an undo or redo of a step does, with the zones as they are.
#[derive(Debug, Clone, PartialEq)]
pub enum Replay {
    Go {
        /// The step, or what can be replayed of it.
        edit: StudioEdit,
        /// What was left out of it, in words.
        skipped: Option<String>,
    },
    /// Nothing of it can be replayed, for this reason.
    Drop(String),
}

/// What undoing (`redo` false) or redoing `edit` comes to in the live
/// `scene`, for a step made in the scenes `then`.
#[must_use]
pub fn replay_in(
    scene: &api::SceneDocument,
    then: &MadeIn,
    edit: StudioEdit,
    redo: bool,
) -> Replay {
    let zones = &scene.zones;
    let stopped = |zone_id: &str| stopped(zones, then.get(zone_id), zone_id);
    let whole = |edit| Replay::Go {
        edit,
        skipped: None,
    };
    match edit {
        StudioEdit::LayerScope { ref zone_id, .. }
        | StudioEdit::LayersReordered { ref zone_id, .. } => match stopped(zone_id) {
            Some(why) => Replay::Drop(why),
            None => whole(edit),
        },
        StudioEdit::LayerRemoved(ref removed) => {
            let made = then.get(&removed.zone_id);
            // Redone, the layer goes from wherever a move has carried it.
            let held = redo
                .then(|| locate(scene, &removed.zone_id, removed.layer.id))
                .flatten()
                .map_or_else(|| removed.zone_id.clone(), |(zone, _)| zone.id.to_string());
            match self::stopped(zones, made, &held) {
                Some(why) => Replay::Drop(why),
                None => whole(edit),
            }
        }
        StudioEdit::LayersAdded { name, layers } => {
            let mut kept = Vec::new();
            let mut skipped: Vec<(String, String)> = Vec::new();
            for added in layers {
                let zone_id = zone_to_write(scene, &added, redo);
                match self::stopped(zones, then.get(&added.zone_id), &zone_id) {
                    Some(why) => skipped.push((zone_name(zones, &zone_id), why)),
                    None => kept.push(added),
                }
            }
            match (kept.is_empty(), skipped.first()) {
                (true, Some((_, why))) => Replay::Drop(why.clone()),
                _ => Replay::Go {
                    edit: StudioEdit::LayersAdded { name, layers: kept },
                    skipped: skipped_words(&skipped),
                },
            }
        }
        StudioEdit::ZonePatched {
            zone_id,
            before,
            after,
        } => {
            let Some(why) = scene_left(zones, then.get(&zone_id), &zone_id) else {
                return whole(StudioEdit::ZonePatched {
                    zone_id,
                    before,
                    after,
                });
            };
            let (before, after) = (of_the_rig(before), of_the_rig(after));
            if after == PatchZoneRequest::default() {
                return Replay::Drop(why);
            }
            whole(StudioEdit::ZonePatched {
                zone_id,
                before,
                after,
            })
        }
        // The outputs move whatever is on. The layers that went with them
        // were those of the scenes on then; in others, which can hold copies
        // under the same ids, the daemon's own rule carries what there is.
        StudioEdit::Members {
            changes,
            layer_moves,
        } => whole(StudioEdit::Members {
            layer_moves: moves_in(zones, then, layer_moves),
            changes,
        }),
        StudioEdit::ZoneCreated {
            zone_id,
            name,
            color,
            filled,
            layer_moves,
        } => whole(StudioEdit::ZoneCreated {
            layer_moves: moves_in(zones, then, layer_moves),
            zone_id,
            name,
            color,
            filled,
        }),
        // A rebuilt zone gets its layers by the scene its record names.
        StudioEdit::Layout { .. } | StudioEdit::ZoneDeleted(_) | StudioEdit::Unresolved { .. } => {
            whole(edit)
        }
    }
}

/// Why something asked for while the zone `zone_id` showed `then` can't go
/// ahead any more: the zone shows something else now. A zone that was not
/// there then had nothing to leave.
pub(super) fn scene_left(
    zones: &[ZoneResource],
    then: Option<&Showed>,
    zone_id: &str,
) -> Option<String> {
    let then = then?;
    let zone = zones.iter().find(|zone| zone.id.to_string() == zone_id)?;
    if then.still(zone.scene.as_ref()) {
        return None;
    }
    let place = if multi_led_zone(zones) || zone.role == ZoneRole::Display {
        format!(" in {}", zone_display_name(&zone.name, zone.role))
    } else {
        String::new()
    };
    Some(match (then, &zone.scene) {
        (Showed::Scene(then), _) => format!("{} is no longer on{place}.", scene_label(then)),
        (Showed::NoScene, Some(now)) => {
            format!("{} has come on{place} since.", scene_label(now))
        }
        (Showed::NoScene, None) => return None,
    })
}

/// Why a layer of the scene `then` can't be written in the zone `zone_id`:
/// the zone shows another scene now, or that scene is locked.
fn stopped(zones: &[ZoneResource], then: Option<&Showed>, zone_id: &str) -> Option<String> {
    scene_left(zones, then, zone_id)
        .or_else(|| refusal(SceneEdit::Layers, zone_scene(zones, zone_id)))
}

/// The zone a replay of `added` writes to: a redo makes the layer where it
/// was made, and an undo removes it from wherever it sits.
fn zone_to_write(scene: &api::SceneDocument, added: &AddedLayer, redo: bool) -> String {
    (!redo)
        .then(|| locate(scene, &added.zone_id, added.layer.id))
        .flatten()
        .map_or_else(|| added.zone_id.clone(), |(zone, _)| zone.id.to_string())
}

fn zone_name(zones: &[ZoneResource], zone_id: &str) -> String {
    zones
        .iter()
        .find(|zone| zone.id.to_string() == zone_id)
        .map_or_else(String::new, |zone| zone_display_name(&zone.name, zone.role))
}

/// "Theater was left as it is: Movie Night is locked. ...", a sentence for
/// each reason.
fn skipped_words(skipped: &[(String, String)]) -> Option<String> {
    let mut reasons: Vec<(&str, Vec<&str>)> = Vec::new();
    for (zone, why) in skipped {
        match reasons.iter_mut().find(|(reason, _)| reason == why) {
            Some((_, zones)) if zones.contains(&zone.as_str()) => {}
            Some((_, zones)) => zones.push(zone),
            None => reasons.push((why, vec![zone])),
        }
    }
    let words: Vec<String> = reasons
        .iter()
        .map(|(why, zones)| {
            let were = if zones.len() == 1 {
                "was left as it is"
            } else {
                "were left as they are"
            };
            format!("{} {were}: {why}", join_names(zones))
        })
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The fields of a patch that are true in every scene.
fn of_the_rig(patch: PatchZoneRequest) -> PatchZoneRequest {
    PatchZoneRequest {
        enabled: None,
        brightness: None,
        ..patch
    }
}

/// `moves`, while every zone they name shows the scene it showed `then`.
fn moves_in(zones: &[ZoneResource], then: &MadeIn, moves: Vec<LayerMove>) -> Vec<LayerMove> {
    let left = moves
        .iter()
        .flat_map(|moved| [moved.from.zone_id, moved.to.zone_id])
        .any(|zone_id| {
            let zone_id = zone_id.to_string();
            scene_left(zones, then.get(&zone_id), &zone_id).is_some()
        });
    if left { Vec::new() } else { moves }
}
