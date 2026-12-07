//! The scene stack: every active scene and the zones each one claims.
//!
//! The highest-priority entry is the active scene. It need not speak for the
//! whole rig: a zone shows the look of the highest entry that covers it, so
//! an entry beneath the top keeps every zone the top leaves alone.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use hypercolor_types::scene::{SceneId, ScenePriority, ZoneId};

// ── StackEntry ──────────────────────────────────────────────────────────

/// One active scene. It is plain data, so a session saves the stack by
/// saving its entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackEntry {
    /// The scene whose looks this entry shows.
    pub scene_id: SceneId,

    /// Where the entry sits against the others.
    pub priority: ScenePriority,

    /// The LED zones this activation claimed, each one a zone the scene
    /// holds a look for.
    pub coverage: BTreeSet<ZoneId>,

    /// Whether the activation brought the display zones the scene stores. One
    /// for some of a scene's zones does so only when it claims the primary
    /// zone, since the screens no zone places go with that zone.
    pub screens: bool,
}

// ── PriorityStack ───────────────────────────────────────────────────────

/// Active scenes, highest priority first. Within one priority the most
/// recently pushed comes first.
///
/// A scene is in the stack at most once, so the stack is never longer than
/// the scene library. The Default scene stays beneath every other entry: it
/// covers the whole rig, and nothing under it could show.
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

    /// Put an entry at the top of its priority, replacing the entry its
    /// scene already had.
    pub fn push(&mut self, entry: StackEntry) {
        self.remove(&entry.scene_id);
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

    /// Remove the highest entry. The next one becomes the active scene.
    pub fn pop(&mut self) -> Option<StackEntry> {
        (!self.entries.is_empty()).then(|| self.entries.remove(0))
    }

    /// Remove a scene's entry. Returns whether it had one.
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

    /// A scene's entry, when it is active.
    #[must_use]
    pub fn get(&self, scene_id: &SceneId) -> Option<&StackEntry> {
        self.entries
            .iter()
            .find(|entry| entry.scene_id == *scene_id)
    }

    pub(super) fn get_mut(&mut self, scene_id: &SceneId) -> Option<&mut StackEntry> {
        self.entries
            .iter_mut()
            .find(|entry| entry.scene_id == *scene_id)
    }

    /// Whether no scene is active.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of active scenes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Every entry, highest first.
    #[must_use]
    pub fn entries(&self) -> &[StackEntry] {
        &self.entries
    }

    /// Edit each entry in place, dropping those `keep` refuses.
    pub(super) fn retain_mut(&mut self, keep: impl FnMut(&mut StackEntry) -> bool) {
        self.entries.retain_mut(keep);
    }
}
