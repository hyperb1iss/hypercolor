//! The scene stack: every active scene, highest priority first.
//!
//! The highest entry is the active scene. When it is removed the next one
//! takes over, so nothing has to remember what to restore.

use hypercolor_types::scene::{SceneId, ScenePriority};

// ── StackEntry ──────────────────────────────────────────────────────────

/// One active scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackEntry {
    /// The scene this entry shows.
    pub scene_id: SceneId,

    /// Where the entry sits against the others.
    pub priority: ScenePriority,
}

// ── PriorityStack ───────────────────────────────────────────────────────

/// Active scenes, highest priority first. Within one priority the most
/// recently pushed comes first.
///
/// A scene is in the stack at most once, so the stack is never longer than
/// the scene library.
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

    /// Put a scene at the top of its priority, replacing the entry it
    /// already had.
    pub fn push(&mut self, scene_id: SceneId, priority: ScenePriority) {
        self.remove(&scene_id);
        let index = self
            .entries
            .iter()
            .position(|held| held.priority <= priority)
            .unwrap_or(self.entries.len());
        self.entries
            .insert(index, StackEntry { scene_id, priority });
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

    /// Clear all entries from the stack.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
