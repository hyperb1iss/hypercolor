//! The scene stack: every active scene and the zones each one claims.
//!
//! The highest-priority entry is the active scene. It need not speak for the
//! whole rig: a zone shows the look of the highest entry that covers it, so
//! an entry beneath the top keeps every zone the top leaves alone.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use hypercolor_types::scene::{SceneId, ScenePriority, Zone, ZoneId};

// ── StackEntry ──────────────────────────────────────────────────────────

/// One scene in the zones one activation put it on in. It is plain data, so a
/// session saves the stack by saving its entries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StackEntry {
    /// The scene whose looks this entry shows.
    pub scene_id: SceneId,

    /// Where the entry sits against the others.
    pub priority: ScenePriority,

    /// The LED zones this activation claimed, each one a zone the scene
    /// holds a look for.
    pub coverage: BTreeSet<ZoneId>,

    /// Whether this entry brings the display zones the scene stores, which at
    /// most one entry of a scene does. An activation for some of a scene's
    /// zones brings them only when it claims the primary zone, since the
    /// screens no zone places go with that zone. Otherwise they stay with the
    /// entry that has them.
    pub screens: bool,

    /// Power and brightness set since the activation, by zone. Only a locked
    /// scene has any: the rig shows them over its looks, which stay as saved.
    /// In a scene that is not locked they are written to the look.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dials: BTreeMap<ZoneId, ZoneDials>,
}

/// Where a zone's power and brightness stand, when that is not where the
/// look of the scene that owns the zone puts them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ZoneDials {
    /// The zone's brightness multiplier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f32>,

    /// Whether the zone is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl ZoneDials {
    /// Show a look as these dials have it.
    pub(super) fn turn(self, zone: &mut Zone) {
        zone.brightness = self.brightness.unwrap_or(zone.brightness);
        zone.enabled = self.enabled.unwrap_or(zone.enabled);
    }
}

// ── PriorityStack ───────────────────────────────────────────────────────

/// Active scenes, highest priority first. Within one priority the most
/// recently pushed comes first.
///
/// A scene can be over another in one zone and beneath it in the next, so it
/// may have several entries. They cover different zones, and what is set in a
/// zone is in the entry that covers it, so each zone has a stack of scenes of
/// its own. The stack is never longer than those added up. The Default scene
/// has one entry, which stays beneath every other: it covers the whole rig,
/// and nothing under it could show.
#[derive(Debug, Clone, Default)]
pub struct PriorityStack {
    entries: Vec<StackEntry>,
}

impl PriorityStack {
    /// Create an empty stack.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Put an entry at the top of its priority. What it covers leaves the
    /// other entries of its scene, which keep their place and the rest.
    pub fn push(&mut self, entry: StackEntry) {
        self.entries.retain_mut(|held| {
            if held.scene_id == entry.scene_id {
                held.coverage.retain(|id| !entry.coverage.contains(id));
                held.dials.retain(|id, _| !entry.coverage.contains(id));
                held.screens &= !entry.screens;
            }
            held.scene_id != entry.scene_id || !held.coverage.is_empty() || held.screens
        });
        let beneath = |held: &StackEntry| {
            !entry.scene_id.is_default()
                && (held.scene_id.is_default() || held.priority <= entry.priority)
        };
        let index = self
            .entries
            .iter()
            .position(beneath)
            .unwrap_or(self.entries.len());
        self.entries.insert(index, entry);
    }

    /// Remove every entry of a scene. Returns whether it had one.
    pub fn remove(&mut self, scene_id: &SceneId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.scene_id != *scene_id);
        self.entries.len() < before
    }

    /// The highest entry, whose scene is the active one.
    #[must_use]
    pub fn peek(&self) -> Option<&StackEntry> {
        self.entries.first()
    }

    /// The entries of one scene, highest first.
    pub fn of(&self, scene_id: &SceneId) -> impl DoubleEndedIterator<Item = &StackEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.scene_id == *scene_id)
    }

    pub(super) fn of_mut(
        &mut self,
        scene_id: &SceneId,
    ) -> impl DoubleEndedIterator<Item = &mut StackEntry> {
        self.entries
            .iter_mut()
            .filter(move |entry| entry.scene_id == *scene_id)
    }

    pub(super) fn entry_mut(&mut self, index: usize) -> Option<&mut StackEntry> {
        self.entries.get_mut(index)
    }

    /// Whether a scene is active, in any zone.
    #[must_use]
    pub fn contains(&self, scene_id: &SceneId) -> bool {
        self.of(scene_id).next().is_some()
    }

    /// Follow an edit of the zones a scene covers, from `had` to `has`.
    ///
    /// A scene that was on in all it covered is on in what it gains. That
    /// joins its lowest entry, so a scene that grows takes no zone from one
    /// that was put on over it.
    pub fn follow(&mut self, scene_id: &SceneId, had: &BTreeSet<ZoneId>, has: &BTreeSet<ZoneId>) {
        let on_in = |id: &ZoneId| self.of(scene_id).any(|entry| entry.coverage.contains(id));
        if had.iter().all(on_in)
            && let Some(lowest) = self.of_mut(scene_id).next_back()
        {
            lowest.coverage.extend(has.difference(had));
        }
    }

    /// Whether no scene is active.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Every entry, highest first.
    #[must_use]
    pub fn entries(&self) -> &[StackEntry] {
        &self.entries
    }

    /// Edit each entry in place, dropping those `keep` refuses. Two entries
    /// of one scene and one priority with nothing left between them are one:
    /// no push can ever come between them.
    pub(super) fn retain_mut(&mut self, keep: impl FnMut(&mut StackEntry) -> bool) {
        self.entries.retain_mut(keep);
        self.entries.dedup_by(|entry, above| {
            let one = (above.scene_id, above.priority) == (entry.scene_id, entry.priority);
            if one {
                above.coverage.append(&mut entry.coverage);
                above.dials.append(&mut entry.dials);
                above.screens |= entry.screens;
            }
            one
        });
    }
}
