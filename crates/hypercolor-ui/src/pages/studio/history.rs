//! One chronological journal for Studio: layout placements, membership,
//! and zone structure (create, rename and the other zone fields, delete),
//! each undone and redone in order.
//!
//! Every write is fenced by the scene revision, so one operation runs at a
//! time. `busy` marks a membership or zone operation or a layout replay in
//! flight, and locks the canvas; `committing` marks the layout commit queue
//! draining, which leaves editing alone. An operation asked for while
//! either runs waits its turn in order instead of being dropped.
//!
//! The journal is the rig's, not a scene's: it goes on when scenes change,
//! and each step knows the scenes it was made in ([`looks`]).

use std::collections::VecDeque;

use super::placement::{self, Footprint};
pub(crate) use crate::api::Fence;
use crate::components::layout_builder::{keyed, writer};
use crate::zones::brightness::BrightnessStep;
use crate::{api, layout_history::LayoutEditorSnapshot, toasts};
use hypercolor_types::api::scene::{
    EditMembersRequest, EditMembersResponse, LayerMove, MemberEdit, MemberPlacementHint,
    PatchZoneRequest,
};
use hypercolor_types::layer::{LayerScope, SceneLayerId};
use hypercolor_types::scene::{SceneId, UnassignedBehavior};
use hypercolor_types::spatial::NormalizedPosition;
use leptos::prelude::*;
use leptos::reactive::owner::LocalStorage;

/// Runs once a membership write settles, with the scene revision it
/// landed at, or `None` when it did not apply. Every operation that takes
/// one settles it exactly once: when it lands, fails, stands down, or is
/// dropped from the queue. Only a Studio torn down mid-write drops it
/// unsettled, since nothing is left to hear it.
pub(crate) type EditDone = Box<dyn FnOnce(Option<u64>)>;

mod announce;
mod held;
mod layers;
pub mod looks;
mod zones;

pub use announce::{DeviceLookup, ZoneLookup, carried_announcement, replay_announcement};

pub use held::{members_landed, resolve_deletion, settles_by_key};
pub use layers::{
    AddDone, AddOutcome, AddedLayer, LayerAdd, RemovedLayer, recreate_request, reorder_step,
    replayable_order, restored_order,
};
pub use looks::{MadeIn, Replay, Showed, made_in, replay_in};
pub use zones::{
    DeletedZone, LookBack, light_neighbor, rename_is_noop, restore_layer_requests,
    zone_patch_before,
};
pub(crate) use zones::{Moved, NewZone};

#[derive(Clone, Debug, PartialEq)]
pub enum StudioEdit {
    Layout {
        zone_id: String,
        before: Box<LayoutEditorSnapshot>,
        after: Box<LayoutEditorSnapshot>,
    },
    /// A membership edit: the outputs it moved, placed, or released, and
    /// the scoped layers the daemon carried with them or narrowed.
    Members {
        changes: Vec<MemberEdit>,
        layer_moves: Vec<LayerMove>,
    },
    /// A change of what one layer applies to. `layer_id` names the layer
    /// as it stands now: a replace mints a new id, so every replay, and
    /// every other replace of the layer Studio makes, moves it on.
    LayerScope {
        zone_id: String,
        layer_id: SceneLayerId,
        /// What the layer was called when its target changed, for the
        /// announcement.
        name: String,
        before: Option<LayerScope>,
        after: Option<LayerScope>,
    },
    /// Layers added together: one face on the screens of several zones is
    /// one layer in each. `name` is what was added, for the announcement.
    LayersAdded {
        name: String,
        layers: Vec<AddedLayer>,
    },
    /// A layer taken out of a zone's stack: the layer as it stood, and
    /// where it sat.
    LayerRemoved(Box<RemovedLayer>),
    /// A zone's stack put in another order. `before` and `after` each
    /// name every layer of the stack, bottom first, as the layers stand
    /// now: a replace mints a new id, and both orders follow it. `name`
    /// is what the layer that moved was called, for the announcement.
    LayersReordered {
        zone_id: String,
        name: String,
        before: Vec<SceneLayerId>,
        after: Vec<SceneLayerId>,
    },
    /// A zone Studio made, with the move that filled it as it was made:
    /// the outputs that went in, and the scoped layers the daemon carried
    /// with them or narrowed, as the move's receipt recorded both.
    ZoneCreated {
        zone_id: String,
        name: String,
        color: Option<String>,
        filled: Vec<MemberEdit>,
        layer_moves: Vec<LayerMove>,
    },
    /// A rename, recolor, power or brightness change, or reorder: the
    /// changed fields as they were and as they became.
    ZonePatched {
        zone_id: String,
        before: PatchZoneRequest,
        after: PatchZoneRequest,
    },
    ZoneDeleted(Box<DeletedZone>),
    /// A step whose outcome a lost connection hid, `name` saying what it
    /// was. It holds its place in the journal until it settles, then
    /// becomes the entry that undoes or redoes what it did, or goes when
    /// that leaves nothing to undo or redo; until then neither undo nor
    /// redo moves past it.
    Unresolved {
        name: String,
    },
}

impl StudioEdit {
    /// A membership edit that carried no layer.
    #[must_use]
    pub fn members(changes: Vec<MemberEdit>) -> Self {
        Self::Members {
            changes,
            layer_moves: Vec::new(),
        }
    }
}

/// The scoped layers a step carried between zones or narrowed: a move's
/// own, or those of the move that filled a zone as it was made.
fn carried_layers(edit: &StudioEdit) -> &[LayerMove] {
    match edit {
        StudioEdit::Members { layer_moves, .. } | StudioEdit::ZoneCreated { layer_moves, .. } => {
            layer_moves
        }
        StudioEdit::Layout { .. }
        | StudioEdit::LayerScope { .. }
        | StudioEdit::LayersAdded { .. }
        | StudioEdit::LayerRemoved(_)
        | StudioEdit::LayersReordered { .. }
        | StudioEdit::ZonePatched { .. }
        | StudioEdit::ZoneDeleted(_)
        | StudioEdit::Unresolved { .. } => &[],
    }
}

/// A journal entry's identity, unique to the page: it never changes while
/// the entry lives, however settling other entries moves it, and no journal
/// of a later Studio ever reuses it.
pub type EntryId = u64;

/// The last entry identity handed out, for the life of the page.
static LAST_ENTRY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    id: EntryId,
    edit: StudioEdit,
    /// The scene each zone showed as the step was made, or last replayed.
    made_in: MadeIn,
    /// An undo or redo of it waits to settle, which may move the cursor.
    replaying: bool,
}

/// What a place in the journal holds once the step it stands for is done.
#[derive(Clone, Debug, PartialEq)]
pub enum Settled {
    /// The step left nothing to undo or redo: the place goes.
    Gone,
    /// The place holds this entry, applied: Undo takes it back.
    Applied(StudioEdit),
    /// The place holds this entry, not applied: Redo puts it back. Edits
    /// recorded after the place took the redo branch it would sit in, so
    /// with any of those still applied it goes instead.
    Unapplied(StudioEdit),
}

#[derive(Clone, Debug, Default)]
pub struct StudioJournal {
    entries: Vec<Entry>,
    cursor: usize,
    /// Edits recorded so far; replays do not count.
    recorded: u64,
}

impl StudioJournal {
    /// Record `edit`, made in the scenes `made_in`, as the newest step,
    /// dropping the redo branch. Returns the identity of its place.
    pub fn record(&mut self, edit: StudioEdit, made_in: MadeIn) -> EntryId {
        self.recorded = self.recorded.wrapping_add(1);
        let id = LAST_ENTRY.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.entries.truncate(self.cursor);
        self.entries.push(Entry {
            id,
            edit,
            made_in,
            replaying: false,
        });
        if self.entries.len() > crate::layout_history::MAX_HISTORY_DEPTH {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len();
        id
    }
    pub fn undo_edit(&self) -> Option<&StudioEdit> {
        self.cursor
            .checked_sub(1)
            .and_then(|i| self.entries.get(i))
            .map(|entry| &entry.edit)
    }
    pub fn redo_edit(&self) -> Option<&StudioEdit> {
        self.entries.get(self.cursor).map(|entry| &entry.edit)
    }
    /// The place an undo (`false`) or redo (`true`) would replay now, and
    /// its entry.
    pub fn replayed(&self, redo: bool) -> Option<(EntryId, &StudioEdit)> {
        let index = if redo {
            self.cursor
        } else {
            self.cursor.checked_sub(1)?
        };
        self.entries.get(index).map(|entry| (entry.id, &entry.edit))
    }
    /// The entry at the place `id`, while the journal holds it.
    pub fn edit(&self, id: EntryId) -> Option<&StudioEdit> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| &entry.edit)
    }
    /// The scenes the step at the place `id` was made in.
    pub fn made_in(&self, id: EntryId) -> Option<&MadeIn> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| &entry.made_in)
    }
    /// The step at the place `id` was replayed in the scenes `made_in`, so
    /// the zones it names now, which can be others than before, show those.
    pub fn replayed_in(&mut self, id: EntryId, made_in: MadeIn) {
        if let Some(index) = self.position(id) {
            self.entries[index].made_in = made_in;
        }
    }
    /// Whether the place `id` is the newest step applied, the one an undo
    /// would replay.
    pub fn is_latest(&self, id: EntryId) -> bool {
        self.position(id)
            .is_some_and(|index| index + 1 == self.cursor)
    }
    /// The name of the step an undo (`false`) or redo (`true`) waits on
    /// now, while one does: the newest applied place, while it waits to
    /// settle. A redo waits only on a held undo or redo there, whose
    /// settling can move the cursor, so nothing replays across it.
    pub fn waiting_on(&self, redo: bool) -> Option<&str> {
        let entry = self.entries.get(self.cursor.checked_sub(1)?)?;
        match &entry.edit {
            StudioEdit::Unresolved { name } if !redo || entry.replaying => Some(name),
            _ => None,
        }
    }
    /// Changes whenever a new edit is recorded, so a waiting undo or redo
    /// can tell the history moved on after it was asked for.
    pub fn recorded(&self) -> u64 {
        self.recorded
    }
    fn position(&self, id: EntryId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }
    /// Point every entry that names the zone `old` at `new`, once a
    /// restore or redo has made that zone again under a new id.
    pub fn remap_zone(&mut self, old: &str, new: hypercolor_types::scene::ZoneId) {
        let remap_changes = |changes: &mut Vec<MemberEdit>| {
            for state in changes
                .iter_mut()
                .flat_map(|change| change.before.iter_mut().chain(change.after.iter_mut()))
            {
                if state.zone_id.to_string() == old {
                    state.zone_id = new;
                }
            }
        };
        let remap_moves = |layer_moves: &mut Vec<LayerMove>| {
            for slot in layer_moves
                .iter_mut()
                .flat_map(|moved| [&mut moved.from, &mut moved.to])
            {
                if slot.zone_id.to_string() == old {
                    slot.zone_id = new;
                }
            }
        };
        let new_key = new.to_string();
        for entry in &mut self.entries {
            if let Some(scene) = entry.made_in.remove(old) {
                entry.made_in.insert(new_key.clone(), scene);
            }
            match &mut entry.edit {
                StudioEdit::Layout { zone_id, .. }
                | StudioEdit::ZonePatched { zone_id, .. }
                | StudioEdit::LayerScope { zone_id, .. }
                | StudioEdit::LayersReordered { zone_id, .. } => {
                    if zone_id == old {
                        zone_id.clone_from(&new_key);
                    }
                }
                StudioEdit::Members {
                    changes,
                    layer_moves,
                } => {
                    remap_changes(changes);
                    remap_moves(layer_moves);
                }
                StudioEdit::ZoneCreated {
                    zone_id,
                    filled,
                    layer_moves,
                    ..
                } => {
                    if zone_id == old {
                        zone_id.clone_from(&new_key);
                    }
                    remap_changes(filled);
                    remap_moves(layer_moves);
                }
                StudioEdit::ZoneDeleted(record) => {
                    if record.zone_id == old {
                        record.zone_id.clone_from(&new_key);
                    }
                }
                StudioEdit::LayersAdded { layers, .. } => {
                    for added in layers.iter_mut().filter(|added| added.zone_id == old) {
                        added.zone_id.clone_from(&new_key);
                    }
                }
                StudioEdit::LayerRemoved(removed) => {
                    if removed.zone_id == old {
                        removed.zone_id.clone_from(&new_key);
                    }
                }
                StudioEdit::Unresolved { .. } => {}
            }
        }
    }

    /// Point every entry that names the layer `old` at `new`, the id a
    /// replace of that layer minted. `zone_id` is the zone the layer sits
    /// in now, where the replace was made.
    ///
    /// An entry names the layer in the zone it sat in when the entry was
    /// recorded, and the layer may have been carried elsewhere since, so
    /// each entry is asked where its layer sits now (see
    /// [`Self::zone_now`]) rather than which zone it wrote down. A layer
    /// of the same id that sits in another zone is another layer: ids are
    /// unique within a zone, not across a scene.
    pub fn remap_layer(&mut self, zone_id: &str, old: SceneLayerId, new: SceneLayerId) {
        // Which entries name the layer is decided against the journal as
        // it stands, before any id in it changes.
        let mut named: Vec<(usize, Option<usize>)> = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            match &entry.edit {
                StudioEdit::LayerScope {
                    zone_id: zone,
                    layer_id,
                    ..
                } => {
                    if *layer_id == old && self.zone_now(index, zone.clone(), old) == zone_id {
                        named.push((index, None));
                    }
                }
                // An added layer is only there to rename while its step
                // is applied.
                StudioEdit::LayersAdded { layers, .. } if index < self.cursor => {
                    for (place, added) in layers.iter().enumerate() {
                        if added.layer.id == old
                            && self.zone_now(index, added.zone_id.clone(), old) == zone_id
                        {
                            named.push((index, Some(place)));
                        }
                    }
                }
                // A removed layer is only there to rename while its step
                // waits to be redone.
                StudioEdit::LayerRemoved(removed) if index >= self.cursor => {
                    if removed.layer.id == old
                        && self.zone_now(index, removed.zone_id.clone(), old) == zone_id
                    {
                        named.push((index, None));
                    }
                }
                StudioEdit::LayersReordered {
                    zone_id: zone,
                    before,
                    after,
                    ..
                } => {
                    if before.iter().chain(after).any(|id| *id == old)
                        && self.zone_now(index, zone.clone(), old) == zone_id
                    {
                        named.push((index, None));
                    }
                }
                edit => {
                    for (place, moved) in carried_layers(edit).iter().enumerate() {
                        // An applied move left its layer where it ends;
                        // one waiting to be redone will find it where it
                        // starts.
                        let slot = if index < self.cursor {
                            moved.to
                        } else {
                            moved.from
                        };
                        if moved.layer_id == old
                            && self.zone_now(index, slot.zone_id.to_string(), old) == zone_id
                        {
                            named.push((index, Some(place)));
                        }
                    }
                }
            }
        }
        for (index, place) in named {
            match (&mut self.entries[index].edit, place) {
                (StudioEdit::LayerScope { layer_id, .. }, None) => *layer_id = new,
                (StudioEdit::LayerRemoved(removed), None) => removed.layer.id = new,
                (StudioEdit::LayersReordered { before, after, .. }, None) => {
                    for id in before.iter_mut().chain(after.iter_mut()) {
                        if *id == old {
                            *id = new;
                        }
                    }
                }
                (StudioEdit::LayersAdded { layers, .. }, Some(place)) => {
                    if let Some(added) = layers.get_mut(place) {
                        added.layer.id = new;
                    }
                }
                (
                    StudioEdit::Members { layer_moves, .. }
                    | StudioEdit::ZoneCreated { layer_moves, .. },
                    Some(place),
                ) => {
                    if let Some(moved) = layer_moves.get_mut(place) {
                        moved.layer_id = new;
                    }
                }
                _ => {}
            }
        }
    }

    /// The zone the layer `layer` sits in now, given the zone the entry at
    /// `index` knows it in: `zone` is where it sits once that entry is
    /// applied, for an applied entry, and where it sits just before the
    /// entry is redone, for one on the redo side.
    ///
    /// Every applied step after an applied entry may have carried the
    /// layer on, and every step waiting to be redone before a redo-side
    /// entry will have carried it there by the time that entry runs, so
    /// the moves between the entry and the cursor are followed, forward
    /// or back.
    fn zone_now(&self, index: usize, zone: String, layer: SceneLayerId) -> String {
        let mut zone = zone;
        if index < self.cursor {
            for entry in &self.entries[index + 1..self.cursor] {
                if let Some(moved) = carried_layers(&entry.edit)
                    .iter()
                    .find(|moved| moved.layer_id == layer && moved.from.zone_id.to_string() == zone)
                {
                    zone = moved.to.zone_id.to_string();
                }
            }
        } else {
            for entry in self.entries[self.cursor..index].iter().rev() {
                if let Some(moved) = carried_layers(&entry.edit)
                    .iter()
                    .find(|moved| moved.layer_id == layer && moved.to.zone_id.to_string() == zone)
                {
                    zone = moved.from.zone_id.to_string();
                }
            }
        }
        zone
    }

    /// Hold the place `id` while the step it stands for, which went out
    /// with no answer to say what it did, waits to settle. It shows as
    /// [`StudioEdit::Unresolved`] named `name`, among the applied steps
    /// (a redo's place moves the cursor past it), so a new edit never drops
    /// it with the redo branch. A journal that no longer holds the place is
    /// left alone.
    pub fn hold(&mut self, id: EntryId, name: String) {
        let Some(index) = self.position(id) else {
            return;
        };
        let entry = &mut self.entries[index];
        entry.edit = StudioEdit::Unresolved { name };
        entry.replaying = true;
        if index == self.cursor {
            self.cursor += 1;
        }
    }

    /// Settle the place `id` as `settled` (see [`Settled`]), wherever
    /// settling others moved it meanwhile: a step replayed from it just
    /// finished, or one held there settled. A journal that no longer holds
    /// it is left alone.
    pub fn settle(&mut self, id: EntryId, settled: Settled) {
        let Some(index) = self.position(id) else {
            return;
        };
        match settled {
            Settled::Gone => self.remove(index),
            Settled::Applied(edit) => {
                self.entries[index].edit = edit;
                self.entries[index].replaying = false;
                if index == self.cursor {
                    self.cursor += 1;
                }
            }
            Settled::Unapplied(edit) => {
                if index + 1 < self.cursor {
                    self.remove(index);
                } else {
                    self.entries[index].edit = edit;
                    self.entries[index].replaying = false;
                    self.cursor = self.cursor.min(index);
                }
            }
        }
    }

    fn remove(&mut self, index: usize) {
        self.entries.remove(index);
        if index < self.cursor {
            self.cursor -= 1;
        }
    }

    /// The place of the deletion `token` names while it can still be
    /// undone.
    pub fn undoable_deletion(&self, token: u64) -> Option<EntryId> {
        self.entries[..self.cursor]
            .iter()
            .find(|entry| {
                matches!(&entry.edit, StudioEdit::ZoneDeleted(record) if record.token == token)
            })
            .map(|entry| entry.id)
    }
    pub fn complete(&mut self, redo: bool) {
        if redo && self.cursor < self.entries.len() {
            self.cursor += 1;
        } else if !redo && self.cursor > 0 {
            self.cursor -= 1;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayoutReplay {
    pub zone_id: String,
    pub snapshot: LayoutEditorSnapshot,
    pub previous: LayoutEditorSnapshot,
    pub redo: bool,
}

/// A scene operation waiting for the one ahead of it to land.
enum Waiting {
    /// An undo (`false`) or redo (`true`), with the journal's recorded
    /// count it expects to find: the count when it was asked for, plus the
    /// edits queued ahead of it.
    Replay { redo: bool, recorded: u64 },
    /// An assignment; with a `point`, its arrivals center on it.
    Assign {
        zone_id: String,
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
        point: Option<NormalizedPosition>,
        done: Option<EditDone>,
    },
    Edit {
        changes: Vec<MemberEdit>,
        done: Option<EditDone>,
    },
    /// A zone to create; with a `plan`, the move into it as well.
    CreateZone {
        name: String,
        color: Option<String>,
        plan: Option<zones::PlanMove>,
        outcome: Box<dyn FnOnce(NewZone)>,
    },
    PatchZone {
        zone_id: String,
        after: PatchZoneRequest,
        failure: &'static str,
    },
    /// A brightness drag that wrote as it went, to record as one step.
    RecordZoneDrag(BrightnessStep),
    DeleteZone {
        zone_id: String,
        deleted: Callback<DeletedZone>,
    },
    /// The Undo bar's restore of the deletion this token names.
    UndoDeletion(u64),
    /// The scene's policy for outputs in no zone.
    UnassignedBehavior(UnassignedBehavior),
    /// What one layer applies to: `scope`, or the whole zone for `None`.
    LayerScope {
        zone_id: String,
        layer_id: SceneLayerId,
        name: String,
        scope: Option<LayerScope>,
    },
    /// Layers to create as one step called `name`.
    AddLayers {
        name: String,
        adds: Vec<LayerAdd>,
        done: layers::AddDone,
    },
    /// A layer to take out of a zone's stack; `name` is what it goes by.
    RemoveLayer {
        zone_id: String,
        layer_id: SceneLayerId,
        name: String,
    },
    /// A layer to trade places with its neighbor among `group`: `delta`
    /// of 1 moves it up, -1 down.
    ReorderLayer {
        zone_id: String,
        group: Vec<SceneLayerId>,
        layer_id: SceneLayerId,
        delta: isize,
        name: String,
    },
    /// The rest of the undo or redo `item` held, now its first write is
    /// known to have landed: `did` is the entry that undoes what that
    /// write did.
    Resume {
        item: Box<held::Unresolved>,
        did: StudioEdit,
    },
}

impl Waiting {
    /// Whether this operation records a journal entry when it lands.
    fn records(&self) -> bool {
        matches!(
            self,
            Self::Assign { .. }
                | Self::Edit { .. }
                | Self::CreateZone { .. }
                | Self::PatchZone { .. }
                | Self::RecordZoneDrag(_)
                | Self::DeleteZone { .. }
                | Self::LayerScope { .. }
                | Self::AddLayers { .. }
                | Self::RemoveLayer { .. }
                | Self::ReorderLayer { .. }
        )
    }

    /// The zones whose look this operation writes to: their layers, power,
    /// or brightness, which belong to the scene each zone shows.
    fn writes_looks_in(&self) -> Vec<&str> {
        match self {
            Self::LayerScope { zone_id, .. }
            | Self::RemoveLayer { zone_id, .. }
            | Self::ReorderLayer { zone_id, .. } => vec![zone_id],
            Self::PatchZone { zone_id, after, .. }
                if after.enabled.is_some() || after.brightness.is_some() =>
            {
                vec![zone_id]
            }
            Self::AddLayers { adds, .. } => adds.iter().map(|add| add.zone_id.as_str()).collect(),
            // A drag names its own scene, and a replay reads its step's.
            Self::PatchZone { .. }
            | Self::RecordZoneDrag(_)
            | Self::Replay { .. }
            | Self::Assign { .. }
            | Self::Edit { .. }
            | Self::CreateZone { .. }
            | Self::DeleteZone { .. }
            | Self::UndoDeletion(_)
            | Self::UnassignedBehavior(_)
            | Self::Resume { .. } => Vec::new(),
        }
    }

    /// Tell whoever waits on this operation that it will not run.
    fn stand_down(self) {
        match self {
            Self::Assign { done, .. } | Self::Edit { done, .. } => settle(done, None),
            Self::CreateZone { outcome, .. } => outcome(NewZone::NotCreated),
            Self::Replay { .. }
            | Self::PatchZone { .. }
            | Self::RecordZoneDrag(_)
            | Self::DeleteZone { .. }
            | Self::UndoDeletion(_)
            | Self::UnassignedBehavior(_)
            | Self::LayerScope { .. }
            | Self::AddLayers { .. }
            | Self::RemoveLayer { .. }
            | Self::ReorderLayer { .. }
            | Self::Resume { .. } => {}
        }
    }
}

/// An operation that waits, and the scene each zone showed when it was
/// asked for.
struct Queued {
    operation: Waiting,
    asked_in: MadeIn,
}

/// How a membership write came out.
enum Sent {
    /// It landed: the receipt to journal and the revision it reached.
    Landed {
        changes: Vec<MemberEdit>,
        layer_moves: Vec<LayerMove>,
        revision: u64,
    },
    /// It did not apply; the failure is already reported.
    Failed,
    /// The daemon read it and refused it as the scene stands (see
    /// [`refuses_step`]), for this reason. Nothing is reported yet: a new
    /// edit says it failed, and a replay drops its step.
    Refused(String),
    /// No answer came back, even under its key: what went out, to hold
    /// until it settles.
    Unknown(Box<held::Pending>),
    /// Studio closed under it; nothing may consume the reply.
    Superseded,
}

/// What a move into a zone sends.
pub(crate) enum MovePlan {
    /// Assign a device in no zone, centering its arrivals on `point` when
    /// one is given.
    Assign {
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
        point: Option<NormalizedPosition>,
    },
    /// Move existing outputs; each change's after state names the zone.
    Edit(Vec<MemberEdit>),
}

/// How the history reaches the layout editor: its commit queue, which
/// goes before any waiting operation, and its gestures, which a waiting
/// undo or redo never lands in the middle of.
#[derive(Clone, Copy)]
pub(crate) struct EditorHooks {
    pub commits_pending: Callback<(), bool>,
    pub drain_commits: Callback<()>,
    pub gesture_active: Callback<(), bool>,
    pub hardware_layout: Callback<(String, api::DeviceSummary)>,
}

/// How the history speaks through Studio's live region once an undo or
/// redo lands, and how it names the devices a step moved.
#[derive(Clone, Copy)]
pub(crate) struct Announcer {
    pub say: Callback<String>,
    /// A device's shown name and light segment count by its layout
    /// device id.
    pub device: Callback<String, Option<(String, usize)>>,
}

/// A move that took layers with it, for the notice that says so and
/// offers to take it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    /// The journal place of the move.
    pub entry: EntryId,
    pub message: String,
}

#[derive(Clone, Copy)]
pub(crate) struct StudioHistory {
    pub journal: RwSignal<StudioJournal>,
    /// The newest move that carried layers between zones.
    pub carried: RwSignal<Option<Carried>>,
    /// A structural operation or a layout replay is in flight.
    pub busy: RwSignal<bool>,
    /// The layout commit queue is draining. Canvas edits go on.
    pub committing: RwSignal<bool>,
    pub pending_layout: RwSignal<Option<LayoutReplay>>,
    pub can_undo: Signal<bool>,
    pub can_redo: Signal<bool>,
    waiting: StoredValue<VecDeque<Queued>, LocalStorage>,
    /// Hands out deletion tokens.
    tokens: StoredValue<u64>,
    editor: StoredValue<Option<EditorHooks>>,
    announcer: StoredValue<Option<Announcer>>,
    /// What to announce once the undo or redo in flight lands.
    replay_words: StoredValue<Option<String>>,
    /// Writes whose outcome a lost connection hid, until they settle.
    unresolved: StoredValue<Vec<held::Unresolved>>,
    /// Whether the held writes are being settled.
    settling: StoredValue<held::Settling>,
    scene: Signal<Option<api::SceneDocument>>,
    latest: RwSignal<Option<api::SceneDocument>>,
    /// The daemon run the socket last named, when there is a socket.
    run: Option<ReadSignal<Option<String>>>,
    generation: RwSignal<u64>,
    selected: RwSignal<Option<String>>,
    refresh: Callback<()>,
    /// The canvas size drop points are measured against.
    canvas: Memo<(u32, u32)>,
}

impl StudioHistory {
    pub fn new(
        scene: Signal<Option<api::SceneDocument>>,
        selected: RwSignal<Option<String>>,
        refresh: Callback<()>,
        canvas: Memo<(u32, u32)>,
    ) -> Self {
        let journal = RwSignal::new(StudioJournal::default());
        let busy = RwSignal::new(false);
        let committing = RwSignal::new(false);
        let waiting = StoredValue::new_local(VecDeque::<Queued>::new());
        let pending_layout = RwSignal::new(None);
        let latest = RwSignal::new(None);
        let generation = RwSignal::new(0_u64);
        let unresolved = StoredValue::new(Vec::new());
        let mut history = Self {
            journal,
            carried: RwSignal::new(None),
            busy,
            committing,
            waiting,
            tokens: StoredValue::new(0),
            editor: StoredValue::new(None),
            announcer: StoredValue::new(None),
            replay_words: StoredValue::new(None),
            unresolved,
            settling: StoredValue::new(held::Settling::Idle),
            pending_layout,
            scene,
            latest,
            run: None,
            generation,
            selected,
            refresh,
            canvas,
            can_undo: Signal::derive(move || {
                !busy.get() && journal.with(|j| j.undo_edit().is_some())
            }),
            can_redo: Signal::derive(move || {
                !busy.get() && journal.with(|j| j.redo_edit().is_some())
            }),
        };
        let socket = use_context::<crate::app::WsContext>()
            .map(|ws| (ws.connection_generation, ws.run_epoch));
        history.run = socket.map(|(_, run)| run);
        // A write no answer came back for settles once the connection is
        // back: sent again under its own key in its own daemon run, or read
        // from the scene once that run has ended.
        Effect::new(move |_| {
            scene.track();
            if let Some((opened, run)) = socket {
                opened.track();
                run.track();
            }
            if history.has_unresolved() {
                leptos::task::spawn_local(history.resolve_unresolved());
            }
        });
        history
    }

    /// The daemon run the socket last named.
    fn socket_run(self) -> Option<String> {
        self.run.and_then(|run| run.try_get_untracked().flatten())
    }

    /// The newest scene document Studio knows. `None` once Studio is gone,
    /// so a write finishing after it unmounts reads nothing instead of
    /// panicking on its disposed signals.
    pub fn current_scene(self) -> Option<api::SceneDocument> {
        let scene = self.scene.try_get_untracked().flatten()?;
        Some(
            self.latest
                .try_with_untracked(|latest| {
                    latest
                        .as_ref()
                        .filter(|latest| newer(latest, &scene, self.socket_run().as_deref()))
                        .cloned()
                })
                .flatten()
                .unwrap_or(scene),
        )
    }

    pub fn current_scene_tracked(self) -> Option<api::SceneDocument> {
        let scene = self.scene.get()?;
        Some(
            self.latest
                .with(|latest| {
                    let run = self.run.and_then(|run| run.get());
                    latest
                        .as_ref()
                        .filter(|latest| newer(latest, &scene, run.as_deref()))
                        .cloned()
                })
                .unwrap_or(scene),
        )
    }

    /// Record a zone write that landed at `revision` after its fence held
    /// against `base`. The fence admits no other change in between, so the
    /// scene at `revision` is `base` with that zone replaced, never an
    /// older cached copy with the zone patched in and stamped as current.
    pub fn record_saved_zone(
        self,
        base: &api::SceneDocument,
        zone: api::ZoneResource,
        revision: u64,
    ) {
        if revision <= base.revision {
            return;
        }
        let mut scene = base.clone();
        if let Some(current) = scene.zones.iter_mut().find(|current| current.id == zone.id) {
            *current = zone;
        }
        scene.revision = revision;
        self.adopt(scene);
    }

    /// Whether nothing holds the scene.
    fn is_free(self) -> bool {
        self.busy.try_get_untracked() == Some(false)
            && self.committing.try_get_untracked() == Some(false)
    }

    pub fn begin(self) -> Option<u64> {
        if !self.is_free() {
            return None;
        }
        self.busy.set(true);
        self.generation.update(|g| *g = g.wrapping_add(1));
        Some(self.generation.get_untracked())
    }

    pub fn is_current(self, generation: u64) -> bool {
        self.generation.try_get_untracked() == Some(generation)
    }

    pub fn finish(self, generation: u64) {
        if self.is_current(generation) {
            self.busy.set(false);
            self.next_waiting();
        }
    }

    /// Claim the scene for the layout commit queue.
    pub fn begin_commit(self) -> Option<u64> {
        if !self.is_free() {
            return None;
        }
        self.committing.set(true);
        self.generation.update(|g| *g = g.wrapping_add(1));
        Some(self.generation.get_untracked())
    }

    /// Release the scene once the commit queue drains.
    pub fn end_commit(self, generation: u64) {
        if self.is_current(generation) {
            self.committing.set(false);
            self.next_waiting();
        }
    }

    /// Restore a device through the editor's normal reversible write path.
    pub fn restore_hardware_layout(self, zone_id: String, device: api::DeviceSummary) {
        if self.busy.get_untracked() || self.gesture_running() {
            return;
        }
        if let Some(editor) = self.editor_hooks() {
            editor.hardware_layout.run((zone_id, device));
        }
    }

    /// Connect the layout editor; `None` disconnects it.
    pub fn attach_editor(self, hooks: Option<EditorHooks>) {
        self.editor.try_set_value(hooks);
    }

    /// Connect the live region; `None` disconnects it.
    pub fn attach_announcer(self, announcer: Option<Announcer>) {
        self.announcer.try_set_value(announcer);
    }

    /// Word the announcement for replaying `edit`, against the names the
    /// scene and the device registry have now.
    fn prepare_words(self, edit: &StudioEdit, redo: bool) {
        let words = self.with_names(|zone, device| replay_announcement(edit, redo, zone, device));
        self.replay_words.try_set_value(words);
    }

    /// Run `say` with the lookups an announcement names things by: zones
    /// as the scene has them now, devices as the registry does.
    fn with_names<T>(self, say: impl FnOnce(&ZoneLookup<'_>, &DeviceLookup<'_>) -> T) -> T {
        let scene = self.current_scene();
        let announcer = self.announcer.try_get_value().flatten();
        let zone_lookup = |id: &str| {
            scene.as_ref().and_then(|scene| {
                scene
                    .zones
                    .iter()
                    .find(|zone| zone.id.to_string() == id)
                    .map(|zone| (zone.name.clone(), zone.role))
            })
        };
        let device = |id: &str| {
            announcer.and_then(|announcer| announcer.device.try_run(id.to_owned()).flatten())
        };
        say(&zone_lookup, &device)
    }

    /// Say what the undo or redo that just landed did.
    fn announce_replay(self) {
        let words = self.replay_words.try_update_value(Option::take).flatten();
        if let (Some(words), Some(announcer)) = (words, self.announcer.try_get_value().flatten()) {
            let _ = announcer.say.try_run(words);
        }
    }

    fn editor_hooks(self) -> Option<EditorHooks> {
        self.editor.try_get_value().flatten()
    }

    /// Whether a canvas gesture is running. Every operation waits it out:
    /// one that took the scene mid-gesture would lock the canvas, and the
    /// gesture's release could no longer commit.
    fn gesture_running(self) -> bool {
        self.editor_hooks()
            .is_some_and(|editor| editor.gesture_active.try_run(()).unwrap_or(false))
    }

    /// Run `operation` now when nothing holds the scene, otherwise after
    /// everything already waiting.
    fn when_free(self, operation: Waiting) {
        let queued = self
            .waiting
            .try_with_value(|waiting| !waiting.is_empty())
            .unwrap_or(false);
        if self.is_free() && !queued && !self.gesture_running() && !self.commits_pending() {
            self.run(operation);
        } else {
            let asked_in = self.scenes_now();
            self.waiting.try_update_value(|waiting| {
                waiting.push_back(Queued {
                    operation,
                    asked_in,
                });
            });
            self.next_waiting();
        }
    }

    /// Whether layout commits wait or are being written. They go before any
    /// operation, so an operation never acts on a zone an edit is still
    /// landing in.
    fn commits_pending(self) -> bool {
        self.editor_hooks()
            .is_some_and(|editor| editor.commits_pending.try_run(()).unwrap_or(false))
    }

    /// Pick the queue up again after a canvas gesture ends.
    pub fn resume(self) {
        self.next_waiting();
    }

    /// Start waiting operations, in order, while the scene stays free.
    /// Layout commits go first, so an operation always acts on the scene
    /// with every finished edit (an undo included) already written.
    fn next_waiting(self) {
        while self.is_free() {
            if self.commits_pending() {
                // The writer takes them; it hands the scene back as it goes
                // idle, and the queue picks up from there.
                if let Some(editor) = self.editor_hooks() {
                    let _ = editor.drain_commits.try_run(());
                }
                return;
            }
            if self.gesture_running() {
                return;
            }
            let Some(queued) = self.waiting.try_update_value(VecDeque::pop_front).flatten() else {
                return;
            };
            if let Some(why) = self.overtaken_by_a_scene(&queued) {
                toasts::toast_info(&format!("A change that was waiting was left out: {why}"));
                queued.operation.stand_down();
            } else {
                self.run(queued.operation);
            }
        }
    }

    /// Why a change of what a zone shows no longer goes ahead, when it does
    /// not: the zone shows another scene than when it was asked for.
    fn overtaken_by_a_scene(self, queued: &Queued) -> Option<String> {
        let scene = self.current_scene()?;
        queued
            .operation
            .writes_looks_in()
            .into_iter()
            .find_map(|zone_id| {
                looks::scene_left(&scene.zones, queued.asked_in.get(zone_id), zone_id)
            })
    }

    fn run(self, operation: Waiting) {
        match operation {
            Waiting::Replay { redo, recorded } => self.replay_now(redo, recorded),
            Waiting::Assign {
                zone_id,
                device_id,
                segments,
                placements,
                point: None,
                done,
            } => self.assign_device_now(zone_id, device_id, segments, placements, done),
            Waiting::Assign {
                zone_id,
                device_id,
                segments,
                placements,
                point: Some(point),
                done,
            } => self.assign_device_at_now(zone_id, device_id, segments, placements, point, done),
            Waiting::Edit { changes, done } => self.edit_members_now(changes, done),
            Waiting::CreateZone {
                name,
                color,
                plan,
                outcome,
            } => self.create_zone_now(name, color, plan, outcome),
            Waiting::PatchZone {
                zone_id,
                after,
                failure,
            } => self.patch_zone_now(zone_id, after, failure),
            Waiting::RecordZoneDrag(step) => self.record_zone_drag_now(step),
            Waiting::DeleteZone { zone_id, deleted } => self.delete_zone_now(zone_id, deleted),
            Waiting::UndoDeletion(token) => self.undo_deletion_now(token),
            Waiting::UnassignedBehavior(behavior) => self.set_unassigned_behavior_now(behavior),
            Waiting::LayerScope {
                zone_id,
                layer_id,
                name,
                scope,
            } => self.set_layer_scope_now(zone_id, layer_id, name, scope),
            Waiting::AddLayers { name, adds, done } => self.add_layers_now(name, adds, done),
            Waiting::RemoveLayer {
                zone_id,
                layer_id,
                name,
            } => self.remove_layer_now(zone_id, layer_id, name),
            Waiting::ReorderLayer {
                zone_id,
                group,
                layer_id,
                delta,
                name,
            } => self.reorder_layer_now(zone_id, &group, layer_id, delta, name),
            Waiting::Resume { item, did } => self.resume_now(*item, did),
        }
    }

    pub fn complete_layout(self, redo: bool) {
        self.journal.update(|j| j.complete(redo));
        self.announce_replay();
        self.pending_layout.set(None);
        self.busy.set(false);
        self.next_waiting();
    }

    pub fn layout_replay_for_zone(self, zone_id: Option<&str>) -> Option<LayoutReplay> {
        let replay = self.pending_layout.get()?;
        if zone_id == Some(replay.zone_id.as_str()) {
            return Some(replay);
        }
        // Selection can change between the toolbar event and the provider's
        // effect. Cancel the unapplied step without consuming its history.
        self.pending_layout.set(None);
        self.busy.set(false);
        toasts::toast_info("Layout history cancelled after the selected zone changed");
        self.next_waiting();
        None
    }

    /// The scenes the zones show now, for a step about to be recorded.
    fn scenes_now(self) -> MadeIn {
        self.current_scene()
            .map(|scene| made_in(&scene.zones))
            .unwrap_or_default()
    }

    pub fn record_layout(
        self,
        zone_id: String,
        before: LayoutEditorSnapshot,
        after: LayoutEditorSnapshot,
    ) {
        if before != after {
            let made_in = self.scenes_now();
            self.journal.update(|j| {
                j.record(
                    StudioEdit::Layout {
                        zone_id,
                        before: Box::new(before),
                        after: Box::new(after),
                    },
                    made_in,
                );
            });
        }
    }

    /// Treat `scene` as the live document when it is newer than the shared
    /// one, so an edit can follow a zone created a moment ago.
    pub fn adopt(self, scene: api::SceneDocument) {
        let take = self.current_scene().is_none_or(|current| {
            current.run_epoch != scene.run_epoch || scene.revision > current.revision
        });
        if take {
            self.latest.set(Some(scene));
        }
    }

    pub fn assign_device(
        self,
        zone_id: String,
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
        done: Option<EditDone>,
    ) {
        self.when_free(Waiting::Assign {
            zone_id,
            device_id,
            segments,
            placements,
            point: None,
            done,
        });
    }

    /// Assign a device and center the outputs it gains on `point`, as one
    /// undo step. The daemon mints the outputs, so the second write moves
    /// them once their geometry is known.
    pub fn assign_device_at(
        self,
        zone_id: String,
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
        point: NormalizedPosition,
        done: Option<EditDone>,
    ) {
        self.when_free(Waiting::Assign {
            zone_id,
            device_id,
            segments,
            placements,
            point: Some(point),
            done,
        });
    }

    fn assign_device_now(
        self,
        zone_id: String,
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
        done: Option<EditDone>,
    ) {
        let Some((scene, request)) = self.assignment(zone_id, device_id, segments, placements)
        else {
            settle(done, None);
            return;
        };
        self.submit(request, Fence::of(&scene), done);
    }

    fn assign_device_at_now(
        self,
        zone_id: String,
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
        point: NormalizedPosition,
        done: Option<EditDone>,
    ) {
        let Some((scene, request)) = self.assignment(zone_id, device_id, segments, placements)
        else {
            settle(done, None);
            return;
        };
        self.submit_with(request, Fence::of(&scene), Some(point), done);
    }

    fn assignment(
        self,
        zone_id: String,
        device_id: String,
        segments: Vec<String>,
        placements: Vec<MemberPlacementHint>,
    ) -> Option<(api::SceneDocument, EditMembersRequest)> {
        let scene = self.current_scene()?;
        let zone = scene
            .zones
            .iter()
            .find(|zone| zone.id.to_string() == zone_id)?;
        let request = EditMembersRequest {
            scene_id: scene.id,
            changes: Vec::new(),
            assignment: Some(hypercolor_types::api::scene::MemberAssignmentTarget {
                zone_id: zone.id,
                device_id,
                segments,
                placements,
            }),
            layer_moves: None,
        };
        Some((scene, request))
    }

    /// Set the scene's policy for outputs in no zone, in turn with every
    /// other scene write.
    pub fn set_unassigned_behavior(self, behavior: UnassignedBehavior) {
        self.when_free(Waiting::UnassignedBehavior(behavior));
    }

    fn set_unassigned_behavior_now(self, behavior: UnassignedBehavior) {
        let Some(scene) = self.current_scene() else {
            return;
        };
        if scene.unassigned_behavior == behavior {
            return;
        }
        let Some(generation) = self.begin() else {
            return;
        };
        leptos::task::spawn_local(async move {
            let key = keyed::new_key();
            let fence = Fence::of(&scene);
            let result = written(&fence, key.clone(), || {
                api::zones::update_unassigned_behavior(&behavior, &fence, &key)
            })
            .await;
            if self.is_current(generation) {
                match result {
                    Written::Answered(Ok(api::zones::ZoneOutcome::Applied(_))) => {}
                    Written::Answered(Ok(api::zones::ZoneOutcome::Stale { .. })) => {
                        toasts::toast_error("Scene changed elsewhere. Reloaded, try again.");
                    }
                    Written::Answered(Err(error)) => {
                        toasts::toast_error(&format!("Policy update failed: {error}"));
                    }
                    Written::Unknown(..) => toasts::toast_info(
                        "No answer came back for the unassigned-device policy, so it may not have been saved. Check the scene.",
                    ),
                }
            }
            self.release(generation).await;
        });
    }

    /// Limit the layer `layer_id` of the zone `zone_id` to `scope`, or apply
    /// it to the whole zone for `None`, as one undo step. `name` is what
    /// the layer goes by, for the announcement an undo of it makes.
    pub fn set_layer_scope(
        self,
        zone_id: String,
        layer_id: SceneLayerId,
        name: String,
        scope: Option<LayerScope>,
    ) {
        self.when_free(Waiting::LayerScope {
            zone_id,
            layer_id,
            name,
            scope,
        });
    }

    fn set_layer_scope_now(
        self,
        zone_id: String,
        layer_id: SceneLayerId,
        name: String,
        scope: Option<LayerScope>,
    ) {
        let Some(scene) = self.current_scene() else {
            return;
        };
        let Some((zone, layer)) = find_layer(&scene, &zone_id, layer_id) else {
            toasts::toast_error("That layer is no longer in this zone");
            return;
        };
        let after = scope.as_ref().map(LayerScope::normalized);
        let before = layer.scope.clone();
        if before == after {
            return;
        }
        let Some(generation) = self.begin() else {
            return;
        };
        let request = api::scope_request(layer, after.clone());
        let zone = zone.clone();
        leptos::task::spawn_local(async move {
            let fence = Fence::of(&scene);
            let result =
                api::update_layer(&zone_id, &layer_id.to_string(), &request, Some(&fence)).await;
            if !self.is_current(generation) {
                return;
            }
            match result {
                Ok(api::LayerStackOutcome::Applied(stack)) => {
                    if let Some(new_id) = replaced_layer_id(&zone.layers, &stack.items, layer_id) {
                        self.journal.update(|journal| {
                            journal.remap_layer(&zone_id, layer_id, new_id);
                            journal.record(
                                StudioEdit::LayerScope {
                                    zone_id: zone_id.clone(),
                                    layer_id: new_id,
                                    name,
                                    before,
                                    after,
                                },
                                made_in(&scene.zones),
                            );
                        });
                    }
                    self.adopt_stack(&scene, &zone, stack);
                }
                Ok(api::LayerStackOutcome::Stale { .. }) => {
                    toasts::toast_error("Scene changed elsewhere. Reloaded, try again.");
                    self.resync(generation).await;
                }
                Err(error) => toasts::toast_error(&format!(
                    "Couldn't change what the layer applies to: {error}"
                )),
            }
            self.refresh.run(());
            self.finish(generation);
        });
    }

    /// Undo or redo the change of target at the journal place `id`.
    #[allow(
        clippy::too_many_arguments,
        reason = "the arguments are one journal entry, taken apart by its match"
    )]
    fn replay_layer_scope(
        self,
        id: EntryId,
        redo: bool,
        zone_id: String,
        layer_id: SceneLayerId,
        name: String,
        before: Option<LayerScope>,
        after: Option<LayerScope>,
    ) {
        let Some(scene) = self.current_scene() else {
            return;
        };
        let wanted = if redo { &after } else { &before };
        let found = find_layer(&scene, &zone_id, layer_id).and_then(|(zone, layer)| {
            let members: std::collections::HashSet<&str> = zone
                .members
                .iter()
                .map(|member| member.id.0.as_str())
                .collect();
            let scope = replayable_scope(wanted.as_ref(), layer.scope.as_ref(), &members)?;
            Some((zone.clone(), layer.clone(), scope))
        });
        // A layer that is gone, or whose outputs have all left, has nothing
        // to put back.
        let Some((zone, layer, scope)) = found else {
            self.drop_step(
                id,
                redo,
                &format!("{name} or its outputs have left this zone"),
            );
            return;
        };
        let Some(generation) = self.begin() else {
            return;
        };
        let request = api::scope_request(&layer, scope);
        leptos::task::spawn_local(async move {
            let fence = Fence::of(&scene);
            let result =
                api::update_layer(&zone_id, &layer_id.to_string(), &request, Some(&fence)).await;
            if !self.is_current(generation) {
                return;
            }
            match result {
                Ok(api::LayerStackOutcome::Applied(stack)) => {
                    let layer_id =
                        replaced_layer_id(&zone.layers, &stack.items, layer_id).unwrap_or(layer_id);
                    let entry = StudioEdit::LayerScope {
                        zone_id: zone_id.clone(),
                        layer_id,
                        name,
                        before,
                        after,
                    };
                    let settled = if redo {
                        Settled::Applied(entry)
                    } else {
                        Settled::Unapplied(entry)
                    };
                    self.journal.update(|journal| {
                        journal.remap_layer(&zone_id, layer.id, layer_id);
                        journal.settle(id, settled);
                    });
                    self.announce_replay();
                    self.adopt_stack(&scene, &zone, stack);
                }
                Ok(api::LayerStackOutcome::Stale { .. }) => {
                    toasts::toast_error(
                        "Scene changed elsewhere; history was not applied. Try again.",
                    );
                    self.resync(generation).await;
                }
                Err(error) if refuses_step(&error) => {
                    self.drop_step(id, redo, &error.to_string());
                }
                Err(error) => {
                    toasts::toast_error(&format!("History could not be applied: {error}"));
                }
            }
            self.refresh.run(());
            self.finish(generation);
        });
    }

    /// A replace of ours minted the id `new` for the layer `old` of the
    /// zone `zone_id`: every step that names the layer follows it.
    pub fn layer_replaced(self, zone_id: &str, old: SceneLayerId, new: SceneLayerId) {
        if old != new {
            self.journal
                .try_update(|journal| journal.remap_layer(zone_id, old, new));
        }
    }

    /// Take in the stack a layer write of ours left in `zone`, fenced
    /// against `base`.
    fn adopt_stack(
        self,
        base: &api::SceneDocument,
        zone: &api::ZoneResource,
        stack: api::LayerStackResponse,
    ) {
        let mut zone = zone.clone();
        zone.layers = stack.items;
        self.record_saved_zone(base, zone, stack.revision);
    }

    /// Remove outputs from the zone `zone_id` in one membership edit.
    pub fn remove_outputs(self, zone_id: &str, output_ids: &[String]) {
        use hypercolor_types::api::scene::MemberState;
        let Some(scene) = self.current_scene() else {
            return;
        };
        let Some(zone) = scene
            .zones
            .iter()
            .find(|zone| zone.id.to_string() == zone_id)
        else {
            return;
        };
        let changes = api::zone_outputs(zone)
            .into_iter()
            .enumerate()
            .filter(|(_, output)| output_ids.contains(&output.id))
            .map(|(index, output)| MemberEdit {
                before: Some(MemberState {
                    zone_id: zone.id,
                    output,
                    index,
                }),
                after: None,
            })
            .collect();
        self.edit_members(changes, None);
    }

    pub fn edit_members(self, changes: Vec<MemberEdit>, done: Option<EditDone>) {
        if changes.is_empty() {
            settle(done, None);
            return;
        }
        self.when_free(Waiting::Edit { changes, done });
    }

    /// Send a membership edit against the scene as it stands now. Its
    /// preconditions are read afresh, since a layout commit may have moved
    /// an output while the edit waited; ownership and binding must hold.
    fn edit_members_now(self, changes: Vec<MemberEdit>, done: Option<EditDone>) {
        let Some(scene) = self.current_scene() else {
            settle(done, None);
            return;
        };
        let Ok(changes) = rebase_preconditions(&scene, changes) else {
            toasts::toast_error("Assignment changed elsewhere; nothing was changed");
            settle(done, None);
            return;
        };
        self.submit(
            EditMembersRequest {
                scene_id: scene.id,
                changes,
                assignment: None,
                layer_moves: None,
            },
            Fence::of(&scene),
            done,
        );
    }

    fn submit(self, request: EditMembersRequest, fence: Fence, done: Option<EditDone>) {
        self.submit_with(request, fence, None, done);
    }

    /// Send a membership write as one operation and journal what landed.
    fn submit_with(
        self,
        request: EditMembersRequest,
        fence: Fence,
        point: Option<NormalizedPosition>,
        done: Option<EditDone>,
    ) {
        let Some(generation) = self.begin() else {
            settle(done, None);
            return;
        };
        let made_in = self.scenes_now();
        leptos::task::spawn_local(async move {
            let applied = match self.send_members(generation, request, fence, point).await {
                Sent::Superseded => {
                    self.settle_superseded(done);
                    return;
                }
                Sent::Failed => None,
                Sent::Refused(reason) => {
                    toasts::toast_error(&assignment_failed(&reason));
                    None
                }
                Sent::Unknown(pending) => {
                    self.record_held(made_in, "the assignment".to_owned(), *pending);
                    None
                }
                Sent::Landed {
                    changes,
                    layer_moves,
                    revision,
                } => {
                    let carried = self.with_names(|zone, device| {
                        carried_announcement(&changes, &layer_moves, zone, device)
                    });
                    let entry = (!changes.is_empty())
                        .then(|| {
                            self.journal.try_update(|j| {
                                j.record(
                                    StudioEdit::Members {
                                        changes,
                                        layer_moves,
                                    },
                                    made_in,
                                )
                            })
                        })
                        .flatten();
                    // A move that took layers with it says so, and offers to
                    // take it back: two stacks just changed without anyone
                    // touching them.
                    match (entry, carried) {
                        (Some(entry), Some(message)) => {
                            self.carried.try_set(Some(Carried { entry, message }));
                        }
                        _ => toasts::toast_success("Assignment saved"),
                    }
                    Some(revision)
                }
            };
            self.close(generation, done, applied);
        });
    }

    /// Send one membership write; for an assignment with a `point`, follow
    /// it with the write that centers its arrivals there, folded into one
    /// receipt so one undo takes back both. A stale reply resyncs the
    /// scene before reporting, so whatever waits next reads it fresh.
    async fn send_members(
        self,
        generation: u64,
        request: EditMembersRequest,
        fence: Fence,
        point: Option<NormalizedPosition>,
    ) -> Sent {
        let scene_id = request.scene_id;
        let through = writer::edit_mark();
        let result = edit_members(&request, &fence).await;
        if !self.is_current(generation) {
            return Sent::Superseded;
        }
        let response = match result {
            Written::Answered(Ok(api::zones::ZoneOutcome::Applied(response))) => response,
            Written::Answered(Err(error)) if refuses_step(&error) => {
                return Sent::Refused(error.to_string());
            }
            Written::Answered(outcome) => {
                report_failure(&outcome);
                if matches!(outcome, Ok(api::zones::ZoneOutcome::Stale { .. })) {
                    self.resync(generation).await;
                }
                return Sent::Failed;
            }
            Written::Unknown(fence, key) => {
                return Sent::Unknown(Box::new(held::Pending {
                    fence,
                    key,
                    write: held::HeldWrite::Members { request, through },
                }));
            }
        };
        let mut landed = response.document.revision;
        let mut changes = response.changes.clone();
        let layer_moves = response.layer_moves.clone();
        let canvas = self.canvas.get_untracked();
        let placed = point.map_or_else(Vec::new, |point| {
            center_arrivals(&response.changes, point, canvas)
        });
        self.accept(response, through);
        if !placed.is_empty() {
            let request = EditMembersRequest {
                scene_id,
                changes: placed,
                assignment: None,
                layer_moves: None,
            };
            let through = writer::edit_mark();
            let result = edit_members(&request, &fence.at(landed)).await;
            if !self.is_current(generation) {
                return Sent::Superseded;
            }
            match result {
                Written::Answered(Ok(api::zones::ZoneOutcome::Applied(response))) => {
                    landed = response.document.revision;
                    fold_placements(&mut changes, &response.changes);
                    self.accept(response, through);
                }
                _ => {
                    toasts::toast_info("Assigned, but it could not be placed where you dropped it")
                }
            }
        }
        Sent::Landed {
            changes,
            layer_moves,
            revision: landed,
        }
    }

    /// Read the live scene after a stale reply, so the next operation does
    /// not fail against the same old revision.
    async fn resync(self, generation: u64) {
        if let Ok(live) = api::fetch_active_scene_promptly().await
            && self.is_current(generation)
        {
            self.adopt(live);
        }
    }

    /// End a membership write: tell the caller the revision it landed at,
    /// if it applied, then refresh the scene and release the history. The
    /// caller hears first, so results announce in the order they land.
    fn close(self, generation: u64, done: Option<EditDone>, applied: Option<u64>) {
        settle(done, applied);
        self.refresh.run(());
        self.finish(generation);
    }

    /// Whether Studio is still there to hear an outcome.
    fn alive(self) -> bool {
        self.generation.try_get_untracked().is_some()
    }

    /// Settle a write another operation overtook, while Studio is still
    /// there to hear it.
    fn settle_superseded(self, done: Option<EditDone>) {
        if self.alive() {
            settle(done, None);
        }
    }

    /// Take in the receipt of a membership write that went out at the
    /// edit mark `through`.
    fn accept(self, response: EditMembersResponse, through: u64) {
        retire_placed(response.document.id, &response.changes, through);
        self.latest.set(Some(response.document));
    }

    /// Let go of the newest document history knew, as when the daemon may
    /// have started a new run whose revisions start over below it.
    pub fn forget_latest(self) {
        self.latest.try_set(None);
    }

    /// Take the step at the journal place `id` out of history, saying
    /// `why`: the scene has changed so that its undo (`redo` false) or redo
    /// can never apply as recorded. Left in place it would be offered
    /// again on every Undo and refused again every time, with every step
    /// before it out of reach behind it.
    ///
    /// Every replay ends here when its step is refused for good: a zone,
    /// layer, or output it names is gone, the scene it was made in is no
    /// longer on there or is locked (see [`looks::replay_in`]), or the daemon
    /// read the write and refused it (see [`refuses_step`]). A stale fence, a
    /// lost connection, or a daemon in trouble never does; those keep the
    /// step.
    pub(super) fn drop_step(self, id: EntryId, redo: bool, why: &str) {
        self.replay_words.try_set_value(None);
        self.journal
            .try_update(|journal| journal.settle(id, Settled::Gone));
        toasts::toast_info(&dropped_step_notice(redo, why));
    }

    pub fn replay(self, redo: bool) {
        // Edits already queued count as asked for before this; an undo
        // pressed after clicking Add means to undo that Add.
        let ahead = self
            .waiting
            .try_with_value(|waiting| {
                waiting
                    .iter()
                    .filter(|queued| queued.operation.records())
                    .count()
            })
            .unwrap_or(0);
        let recorded = self
            .journal
            .with_untracked(StudioJournal::recorded)
            .wrapping_add(u64::try_from(ahead).unwrap_or(u64::MAX));
        self.when_free(Waiting::Replay { redo, recorded });
    }

    fn replay_now(self, redo: bool, recorded: u64) {
        // An edit made while this waited is newer than what it was asked
        // to reverse; undoing that instead would surprise. A queued edit
        // that failed records nothing, which is no reason to stand down.
        if self.journal.with_untracked(StudioJournal::recorded) > recorded {
            toasts::toast_info(if redo {
                "Redo skipped: a newer change came first"
            } else {
                "Undo skipped: a newer change came first"
            });
            return;
        }
        if let Some(name) = self
            .journal
            .with_untracked(|j| j.waiting_on(redo).map(str::to_owned))
        {
            toasts::toast_info(&format!(
                "Still waiting to learn whether {name} went through. Undo and redo go on once the connection is back."
            ));
            return;
        }
        let replayed = self
            .journal
            .with_untracked(|j| j.replayed(redo).map(|(id, edit)| (id, edit.clone())));
        let Some((id, edit)) = replayed else {
            return;
        };
        let then = self
            .journal
            .with_untracked(|j| j.made_in(id).cloned().unwrap_or_default());
        let (edit, skipped) = match self.current_scene() {
            Some(scene) => match replay_in(&scene, &then, edit, redo) {
                Replay::Go { edit, skipped } => (edit, skipped),
                Replay::Drop(why) => {
                    self.drop_step(id, redo, &why);
                    return;
                }
            },
            None => (edit, None),
        };
        self.prepare_words(&edit, redo);
        match edit {
            StudioEdit::Layout {
                zone_id,
                before,
                after,
            } => {
                if !self.current_scene().is_some_and(|scene| {
                    scene.zones.iter().any(|zone| {
                        zone.id.to_string() == zone_id
                            && zone.role != hypercolor_types::scene::ZoneRole::Display
                    })
                }) {
                    self.drop_step(id, redo, "the zone it changed is no longer in this scene");
                    return;
                }
                self.busy.set(true);
                self.selected.set(Some(zone_id.clone()));
                self.pending_layout.set(Some(LayoutReplay {
                    zone_id,
                    snapshot: if redo {
                        after.as_ref().clone()
                    } else {
                        before.as_ref().clone()
                    },
                    previous: if redo { *before } else { *after },
                    redo,
                }));
            }
            StudioEdit::Members { changes, .. } if changes.is_empty() => {
                self.journal.update(|j| j.complete(redo));
            }
            StudioEdit::LayerScope {
                zone_id,
                layer_id,
                name,
                before,
                after,
            } => self.replay_layer_scope(id, redo, zone_id, layer_id, name, before, after),
            StudioEdit::LayersAdded { name, layers } => {
                self.replay_layers_added(id, redo, name, layers, skipped);
            }
            StudioEdit::LayerRemoved(removed) => self.replay_layer_removed(id, redo, *removed),
            StudioEdit::LayersReordered {
                zone_id,
                name,
                before,
                after,
            } => self.replay_layers_reordered(id, redo, zone_id, name, before, after),
            StudioEdit::ZoneCreated {
                zone_id,
                name,
                color,
                filled,
                layer_moves,
            } => {
                let fill = zones::Fill {
                    changes: filled,
                    layer_moves,
                };
                self.replay_zone_created(id, redo, zone_id, name, color, fill);
            }
            StudioEdit::ZonePatched {
                zone_id,
                before,
                after,
            } => {
                self.replay_zone_patched(id, redo, zone_id, before, after);
            }
            StudioEdit::ZoneDeleted(record) => {
                self.replay_zone_deleted_step(id, redo, *record);
            }
            // Only a held step's place shows unresolved, and that one waits
            // where undo would replay, which stopped this above.
            StudioEdit::Unresolved { .. } => {}
            StudioEdit::Members {
                changes,
                layer_moves,
            } => self.replay_members(id, redo, changes, layer_moves),
        }
    }

    /// Undo or redo the membership edit at the journal place `id`. The
    /// layers it carried go back with the outputs, each to the stack
    /// position and scope the receipt recorded, while the scene still
    /// holds them where the receipt left them.
    fn replay_members(
        self,
        id: EntryId,
        redo: bool,
        changes: Vec<MemberEdit>,
        layer_moves: Vec<LayerMove>,
    ) {
        let Some(scene) = self.current_scene() else {
            return;
        };
        let entry = StudioEdit::Members {
            changes: changes.clone(),
            layer_moves: layer_moves.clone(),
        };
        let Ok(request) = members_replay_request(&scene, changes, &layer_moves, redo) else {
            self.drop_step(id, redo, MOVED_ON);
            return;
        };
        let Some(generation) = self.begin() else {
            return;
        };
        leptos::task::spawn_local(async move {
            let through = writer::edit_mark();
            let result = edit_members(&request, &Fence::of(&scene)).await;
            if !self.is_current(generation) {
                return;
            }
            match result {
                Written::Answered(Ok(api::zones::ZoneOutcome::Applied(response))) => {
                    let receipt = response.changes.clone();
                    let carried = &response.layer_moves;
                    let settled = if redo {
                        Settled::Applied(StudioEdit::Members {
                            changes: receipt,
                            layer_moves: carried.clone(),
                        })
                    } else {
                        Settled::Unapplied(StudioEdit::Members {
                            changes: receipt.into_iter().map(flip).collect(),
                            layer_moves: carried.iter().map(LayerMove::reversed).collect(),
                        })
                    };
                    self.journal.update(|j| {
                        j.settle(id, settled);
                        j.replayed_in(id, made_in(&scene.zones));
                    });
                    self.announce_replay();
                    self.accept(response, through);
                    toasts::toast_success(if redo {
                        "Assignment redone and saved"
                    } else {
                        "Assignment undone and saved"
                    });
                }
                Written::Answered(Ok(api::zones::ZoneOutcome::Stale { .. })) => {
                    toasts::toast_error(
                        "Scene changed elsewhere; history was not applied. Try again.",
                    );
                }
                Written::Answered(Err(error)) if refuses_step(&error) => {
                    self.drop_step(id, redo, &error.to_string());
                }
                Written::Answered(Err(error)) => {
                    toasts::toast_error(&format!("History could not be applied: {error}"));
                }
                // Its place keeps the move until the write settles, so a
                // second Undo cannot send it again meanwhile.
                Written::Unknown(fence, key) => {
                    self.replay_words.try_set_value(None);
                    let what = if redo {
                        "redoing the assignment"
                    } else {
                        "undoing the assignment"
                    };
                    self.hold_replay(
                        id,
                        what.to_owned(),
                        held::Pending {
                            fence,
                            key,
                            write: held::HeldWrite::Members { request, through },
                        },
                        held::Then::Replay { entry, redo },
                    );
                }
            }
            self.refresh.run(());
            self.finish(generation);
        });
    }
}

/// The layer `layer_id` of the zone `zone_id`, with its zone.
fn find_layer<'a>(
    scene: &'a api::SceneDocument,
    zone_id: &str,
    layer_id: SceneLayerId,
) -> Option<(
    &'a api::ZoneResource,
    &'a hypercolor_types::layer::SceneLayer,
)> {
    let zone = scene
        .zones
        .iter()
        .find(|zone| zone.id.to_string() == zone_id)?;
    let layer = zone.layers.iter().find(|layer| layer.id == layer_id)?;
    Some((zone, layer))
}

/// The id a replace minted for the layer `old`: the layer that sits where
/// `old` sat, since a replace keeps the stack's order. `None` when the
/// stacks do not line up, as after a change made elsewhere.
#[must_use]
pub fn replaced_layer_id(
    before: &[hypercolor_types::layer::SceneLayer],
    after: &[hypercolor_types::layer::SceneLayer],
    old: SceneLayerId,
) -> Option<SceneLayerId> {
    if before.len() != after.len() {
        return None;
    }
    let index = before.iter().position(|layer| layer.id == old)?;
    after.get(index).map(|layer| layer.id)
}

/// The scope an undo or redo can put back on a layer that holds `held`,
/// in a zone with `members`. A replace may only bring in outputs the zone
/// holds, so ids of `wanted` that have left since, and that the layer no
/// longer holds, are left out: the layer comes back narrower, never wider.
/// `None` when that leaves nothing of a scope to put back. The outer
/// `Some` holding `None` is the whole zone.
#[must_use]
#[allow(
    clippy::option_option,
    reason = "the outer Option says whether the step can replay; the inner is the scope, None being the whole zone"
)]
pub fn replayable_scope(
    wanted: Option<&LayerScope>,
    held: Option<&LayerScope>,
    members: &std::collections::HashSet<&str>,
) -> Option<Option<LayerScope>> {
    let Some(wanted) = wanted else {
        return Some(None);
    };
    let outputs: Vec<String> = wanted
        .outputs
        .iter()
        .filter(|id| members.contains(id.as_str()) || held.is_some_and(|held| held.contains(id)))
        .cloned()
        .collect();
    (!outputs.is_empty()).then(|| Some(LayerScope { outputs }.normalized()))
}

/// The membership write that undoes (`redo` false) or redoes a recorded
/// move against `scene` as it stands: `changes` and `layer_moves` are the
/// move as its receipt recorded it, forward. Every replay of a move builds
/// its request here, whichever entry holds the move: an assignment's own,
/// or the fill of a zone Studio made.
///
/// # Errors
///
/// Why the move no longer fits the scene: an output it names has left the
/// zone the move put it in, or changed its binding.
pub fn members_replay_request(
    scene: &api::SceneDocument,
    changes: Vec<MemberEdit>,
    layer_moves: &[LayerMove],
    redo: bool,
) -> Result<EditMembersRequest, String> {
    let changes = changes
        .into_iter()
        .map(|change| if redo { change } else { flip(change) })
        .collect();
    let changes = prepare_members_replay(scene, changes)?;
    let layer_moves = replay_layer_moves(scene, &changes, layer_moves, redo);
    Ok(EditMembersRequest {
        scene_id: scene.id,
        changes,
        assignment: None,
        layer_moves,
    })
}

/// The layer moves an undo (`redo` false) or redo of a membership edit
/// sends beside `changes`, the edit's changes as the replay sends them.
/// `recorded` is what the edit's receipt says it carried or narrowed.
///
/// Sent back reversed, the moves return each layer to the stack position
/// and scope it had, which the daemon's own rule cannot do: it lands a
/// carried layer on top and never widens a scope. They are only sent while
/// the scene still matches the receipt, since the daemon refuses a move
/// whose layer is not where it says, and exactly those moves are then all
/// that is carried. `None` leaves the carrying to the daemon's rule: when
/// the receipt carried nothing, when a layer it names was replaced,
/// reordered, or removed since, when the stack or zone a layer goes to can
/// no longer take it as named, or when the outputs going back would take
/// a layer with them that the receipt does not know.
#[must_use]
pub fn replay_layer_moves(
    scene: &api::SceneDocument,
    changes: &[MemberEdit],
    recorded: &[LayerMove],
    redo: bool,
) -> Option<Vec<LayerMove>> {
    if recorded.is_empty() {
        return None;
    }
    let moves: Vec<LayerMove> = if redo {
        recorded.to_vec()
    } else {
        recorded.iter().map(LayerMove::reversed).collect()
    };
    let zone = |zone_id| scene.zones.iter().find(|zone| zone.id == zone_id);
    let stands = moves.iter().all(|moved| {
        zone(moved.from.zone_id)
            .and_then(|zone| zone.layers.get(moved.from.index))
            .is_some_and(|layer| {
                layer.id == moved.layer_id && layer.scope.as_ref() == Some(&moved.scope_before)
            })
    });
    if !stands || !destinations_take(scene, changes, &moves) {
        return None;
    }
    // Every scoped layer the leaving outputs would take along must be one
    // the receipt names, or naming the moves would strand it.
    let leaving = changes.iter().filter_map(|change| {
        let (before, after) = (change.before.as_ref()?, change.after.as_ref()?);
        (before.zone_id != after.zone_id).then_some((before.zone_id, before.output.id.as_str()))
    });
    for (zone_id, output_id) in leaving {
        let unknown = zone(zone_id).is_some_and(|zone| {
            zone.layers.iter().any(|layer| {
                layer
                    .scope
                    .as_ref()
                    .is_some_and(|scope| scope.contains(output_id))
                    && !moves
                        .iter()
                        .any(|moved| moved.from.zone_id == zone_id && moved.layer_id == layer.id)
            })
        });
        if unknown {
            return None;
        }
    }
    Some(moves)
}

/// Whether every one of `moves` can land where it says, in `scene` once
/// `changes` have moved their outputs: the other half of what the daemon
/// checks before it applies named layer moves. A destination that has
/// changed since the receipt (a stack that lost the slot, a layer of the
/// same id, a scope naming an output the zone will not hold) has the
/// whole request refused, so the moves are only named when none has.
fn destinations_take(
    scene: &api::SceneDocument,
    changes: &[MemberEdit],
    moves: &[LayerMove],
) -> bool {
    let zone = |zone_id| scene.zones.iter().find(|zone| zone.id == zone_id);
    // Whether the zone holds the output once the changes have applied.
    let holds_after = |zone: &api::ZoneResource, output: &str| {
        let arrives = changes.iter().any(|change| {
            change
                .after
                .as_ref()
                .is_some_and(|after| after.zone_id == zone.id && after.output.id == output)
        });
        let leaves = changes.iter().any(|change| {
            change
                .before
                .as_ref()
                .is_some_and(|before| before.zone_id == zone.id && before.output.id == output)
        });
        arrives || (!leaves && zone.members.iter().any(|member| member.id.0 == output))
    };
    let mut leaving = std::collections::HashSet::new();
    let mut landing = std::collections::HashSet::new();
    for moved in moves {
        // A layer leaves a zone once and lands in a zone once.
        if !leaving.insert((moved.from.zone_id, moved.layer_id))
            || !landing.insert((moved.to.zone_id, moved.layer_id))
        {
            return false;
        }
        let Some(destination) = zone(moved.to.zone_id) else {
            return false;
        };
        let crosses = moved.from.zone_id != moved.to.zone_id;
        if crosses
            && destination
                .layers
                .iter()
                .any(|resident| resident.id == moved.layer_id)
        {
            return false;
        }
        // An output the move adds to the scope must be one the
        // destination holds; those the layer named already may be gone.
        let introduces_stranger = moved.scope_after.outputs.iter().any(|output| {
            !moved.scope_before.contains(output) && !holds_after(destination, output)
        });
        if introduces_stranger {
            return false;
        }
    }
    // Each stack must have the slots its arrivals name, each named once.
    scene.zones.iter().all(|target| {
        let arriving: Vec<usize> = moves
            .iter()
            .filter(|moved| moved.to.zone_id == target.id)
            .map(|moved| moved.to.index)
            .collect();
        let departing = moves
            .iter()
            .filter(|moved| moved.from.zone_id == target.id)
            .count();
        let length = target.layers.len().saturating_sub(departing) + arriving.len();
        let mut slots = std::collections::HashSet::new();
        arriving
            .iter()
            .all(|index| *index < length && slots.insert(*index))
    })
}

/// Why a move's undo or redo is dropped when its outputs are not where
/// the move left them: another client moved or rebound them since.
pub(super) const MOVED_ON: &str = "the devices it moved are no longer where it left them";

/// Whether the daemon's final answer `error` refuses a replayed step
/// itself: it read the request and will not apply it to the scene as it
/// stands (a zone or layer that is gone, a move that no longer fits, a
/// scene that is no longer active). A replay is built from the same
/// journal entry against the live scene each time, so asking again gets
/// the same answer, and the step is dropped rather than left to block
/// every step before it.
///
/// Anything else says nothing about the step, which stays for another
/// try: a stale fence (the scene is read again first), a daemon in
/// trouble, a lapsed session, or a failure to reach the daemon at all.
#[must_use]
pub fn refuses_step(error: &api::ApiError) -> bool {
    matches!(
        error,
        api::ApiError::Http {
            status: 400 | 404 | 409 | 410 | 422,
            ..
        }
    )
}

/// What Studio says when it takes a step that can never apply out of the
/// journal: an undo (`redo` false) or a redo, and `why`.
#[must_use]
pub fn dropped_step_notice(redo: bool, why: &str) -> String {
    format!(
        "This change can no longer be {}, so it was removed from history: {why}",
        if redo { "redone" } else { "undone" }
    )
}

/// The same membership change, the other way round.
fn flip(change: MemberEdit) -> MemberEdit {
    MemberEdit {
        before: change.after,
        after: change.before,
    }
}

/// A membership write of ours that went out at the edit mark `through`
/// placed the outputs `changes` name: a layout edit made before it must not
/// land over it. Edits made since are newer, and still go out.
fn retire_placed(scene_id: SceneId, changes: &[MemberEdit], through: u64) {
    let placed: Vec<String> = changes
        .iter()
        .filter_map(|change| change.after.as_ref().or(change.before.as_ref()))
        .map(|state| state.output.id.clone())
        .collect();
    writer::forget(scene_id, &placed, through);
}

fn settle(done: Option<EditDone>, applied: Option<u64>) {
    if let Some(done) = done {
        done(applied);
    }
}

/// Whether `latest`, a document history adopted, is newer than the shared
/// `scene`. Revisions only compare within one daemon run, so across runs
/// the newer is the one of `live_run`, the run the socket names.
fn newer(latest: &api::SceneDocument, scene: &api::SceneDocument, live_run: Option<&str>) -> bool {
    if latest.run_epoch == scene.run_epoch {
        return latest.revision > scene.revision;
    }
    live_run == Some(latest.run_epoch.as_str())
}

/// How a keyed write of history's came out.
pub(super) enum Written<T> {
    /// The daemon's final answer.
    Answered(api::ApiResult<api::zones::ZoneOutcome<T>>),
    /// No answer, even under its key, one from another daemon run, or one
    /// from a daemon that no longer knows the key's first answer: it may
    /// have landed or not. The fence and key it went out under, to settle
    /// it with once the connection is back.
    Unknown(Fence, String),
}

/// Send one write of history's fenced at `fence` under `key`, which
/// `attempt` sends it under, until the daemon answers.
pub(super) async fn written<T, F, Fut>(fence: &Fence, key: String, attempt: F) -> Written<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = api::client::KeyedResponse<T>>,
{
    match keyed::send(&fence.run, attempt).await {
        keyed::Answer::Final { outcome, .. } => Written::Answered(outcome),
        keyed::Answer::OtherRun | keyed::Answer::Forgotten | keyed::Answer::Lost(_) => {
            Written::Unknown(fence.clone(), key)
        }
    }
}

/// Send one membership edit fenced at `fence`, under an idempotency key of
/// its own that every retry of it reuses.
pub(super) async fn edit_members(
    request: &EditMembersRequest,
    fence: &Fence,
) -> Written<EditMembersResponse> {
    let key = keyed::new_key();
    written(fence, key.clone(), || {
        api::zones::edit_members(request, fence, &key)
    })
    .await
}

fn report_failure<T>(outcome: &api::ApiResult<api::zones::ZoneOutcome<T>>) {
    match outcome {
        Ok(api::zones::ZoneOutcome::Applied(_)) => {}
        Ok(api::zones::ZoneOutcome::Stale { .. }) => {
            toasts::toast_error("Scene changed elsewhere; assignment was not saved. Try again.");
        }
        Err(error) => toasts::toast_error(&assignment_failed(&error.to_string())),
    }
}

/// What a membership edit that did not apply says, `reason` being the
/// daemon's or the transport's.
fn assignment_failed(reason: &str) -> String {
    format!("Assignment failed: {reason}")
}

/// The placement edits that center an assignment's arrivals on `point`.
/// Each arrival keeps its zone, index, and relation to the others.
fn center_arrivals(
    changes: &[MemberEdit],
    point: NormalizedPosition,
    canvas: (u32, u32),
) -> Vec<MemberEdit> {
    let arrivals: Vec<_> = changes
        .iter()
        .filter_map(|change| change.after.clone())
        .collect();
    let footprints = arrivals.iter().map(|state| Footprint::of(&state.output));
    let Some((dx, dy)) = placement::offset_to_center(footprints, point, canvas) else {
        return Vec::new();
    };
    if dx.abs() < f32::EPSILON && dy.abs() < f32::EPSILON {
        return Vec::new();
    }
    arrivals
        .into_iter()
        .map(|state| {
            let mut placed = state.clone();
            placed.output.position =
                NormalizedPosition::new(state.output.position.x + dx, state.output.position.y + dy);
            MemberEdit {
                before: Some(state),
                after: Some(placed),
            }
        })
        .collect()
}

/// Fold a follow-up placement receipt into the assignment it placed, so
/// one undo takes back both.
fn fold_placements(changes: &mut [MemberEdit], placed: &[MemberEdit]) {
    for change in changes {
        let Some(after) = change.after.as_mut() else {
            continue;
        };
        if let Some(moved) = placed
            .iter()
            .filter_map(|edit| edit.after.as_ref())
            .find(|state| state.output.id == after.output.id)
        {
            *after = moved.clone();
        }
    }
}

/// Read each change's preconditions from the live scene: where the output
/// sits now and at what index. Ownership and binding must still match.
/// Untouched placement fields follow the live output; fields the edit
/// changed keep their requested values.
fn rebase_preconditions(
    scene: &api::SceneDocument,
    changes: Vec<MemberEdit>,
) -> Result<Vec<MemberEdit>, String> {
    changes
        .into_iter()
        .map(|mut change| {
            if let Some(before) = change.before.as_mut() {
                let (index, output) = live_member(scene, before)?;
                if let Some(after) = change.after.as_mut() {
                    for field in crate::components::layout_builder::ledger::Field::ALL {
                        if field.read(&after.output) == field.read(&before.output) {
                            field.write(&mut after.output, field.read(&output));
                        }
                    }
                }
                before.output = output;
                before.index = index;
            }
            Ok(change)
        })
        .collect()
}

/// An output's live index and state in the zone a precondition names,
/// provided its binding is unchanged.
fn live_member(
    scene: &api::SceneDocument,
    state: &hypercolor_types::api::scene::MemberState,
) -> Result<(usize, hypercolor_types::spatial::Output), String> {
    let zone = scene
        .zones
        .iter()
        .find(|zone| zone.id == state.zone_id)
        .ok_or("Zone no longer exists")?;
    let (index, output) = api::zone_outputs(zone)
        .into_iter()
        .enumerate()
        .find(|(_, output)| output.id == state.output.id)
        .ok_or("Output no longer belongs to the zone")?;
    if output.device_id != state.output.device_id || output.zone_name != state.output.zone_name {
        return Err("Output binding changed".into());
    }
    Ok((index, output))
}

/// Resolve live preconditions while retaining unrelated placement edits.
/// Ownership and binding must still match the operation being reversed.
/// An output still sitting where the operation left it returns to the
/// placement the operation recorded (a move lands its outputs per the rig,
/// so its undo puts them back); one placed since keeps its newer spot.
pub fn prepare_members_replay(
    scene: &api::SceneDocument,
    changes: Vec<MemberEdit>,
) -> Result<Vec<MemberEdit>, String> {
    changes
        .into_iter()
        .map(|mut change| {
            if let Some(before) = change.before.as_mut() {
                let (index, output) = live_member(scene, before)?;
                let untouched = Footprint::of(&output) == Footprint::of(&before.output);
                before.output = output.clone();
                before.index = index;
                if let Some(after) = change.after.as_mut() {
                    let recorded = Footprint::of(&after.output);
                    after.output = output;
                    if untouched {
                        recorded.apply(&mut after.output);
                    }
                }
            }
            Ok(change)
        })
        .collect()
}

#[cfg(test)]
mod replay_tests {
    use super::*;

    fn snapshot() -> LayoutEditorSnapshot {
        LayoutEditorSnapshot {
            zones: Vec::new(),
            selected_zone_ids: Default::default(),
            compound_depth: crate::compound_selection::CompoundDepth::Root,
        }
    }

    fn history(
        scene: Option<api::SceneDocument>,
        busy: bool,
        pending_layout: Option<LayoutReplay>,
        selected: &str,
    ) -> StudioHistory {
        StudioHistory {
            journal: RwSignal::new(StudioJournal::default()),
            carried: RwSignal::new(None),
            busy: RwSignal::new(busy),
            committing: RwSignal::new(false),
            waiting: StoredValue::new_local(VecDeque::new()),
            tokens: StoredValue::new(0),
            editor: StoredValue::new(None),
            announcer: StoredValue::new(None),
            replay_words: StoredValue::new(None),
            unresolved: StoredValue::new(Vec::new()),
            settling: StoredValue::new(held::Settling::Idle),
            pending_layout: RwSignal::new(pending_layout),
            can_undo: Signal::stored(true),
            can_redo: Signal::stored(false),
            scene: Signal::stored(scene),
            latest: RwSignal::new(None),
            run: None,
            generation: RwSignal::new(1),
            selected: RwSignal::new(Some(selected.to_owned())),
            refresh: Callback::new(|()| {}),
            canvas: Memo::new(|_| (640, 480)),
        }
    }

    fn record_layout_edit(history: StudioHistory, zone_id: &str) {
        history.journal.update(|journal| {
            journal.record(
                StudioEdit::Layout {
                    zone_id: zone_id.into(),
                    before: Box::new(snapshot()),
                    after: Box::new(snapshot()),
                },
                MadeIn::new(),
            );
        });
    }

    #[test]
    fn a_brightness_drag_is_recorded_only_in_the_scene_it_was_made_in() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let scene: api::SceneDocument = serde_json::from_value(serde_json::json!({
                "id": "33333333-3333-4333-8333-333333333333", "name": "Movie", "kind": "named",
                "is_default": false, "revision": 4,
                "zones": [{ "id": zone, "name": "Main", "role": "primary", "enabled": true,
                    "brightness": 1, "members": [], "layers": [] }],
            }))
            .expect("valid scene fixture");
            let drag = |scene_id| BrightnessStep {
                scene_id,
                zone_id: zone.to_owned(),
                from: 0.8,
                to: 0.4,
            };
            let here = scene.id;
            let history = history(Some(scene), false, None, zone);

            // The scene this one was copied from has the same zone, and a
            // drag there finishes after the switch.
            history.record_zone_drag(drag(SceneId::new()));
            assert_eq!(history.journal.with_untracked(StudioJournal::recorded), 0);

            history.record_zone_drag(drag(here));
            let brightness = |value| PatchZoneRequest {
                brightness: Some(value),
                ..Default::default()
            };
            history.journal.with_untracked(|journal| {
                assert_eq!(journal.recorded(), 1);
                assert_eq!(
                    journal.undo_edit(),
                    Some(&StudioEdit::ZonePatched {
                        zone_id: zone.to_owned(),
                        before: brightness(0.8),
                        after: brightness(0.4),
                    })
                );
            });
        });
        owner.cleanup();
    }

    /// Two zones, Desk showing the first scene named and Shelf the second,
    /// which went on last.
    fn desk_and_shelf(desk: &str, shelf: &str, revision: u64) -> api::SceneDocument {
        let zone = |id: &str, name: &str, role: &str, shows: &str| {
            serde_json::json!({ "id": id, "name": name, "role": role, "enabled": true,
                "brightness": 1, "members": [], "layers": [],
                "scene": { "id": shows, "name": "Scene", "mutation_mode": "live" } })
        };
        serde_json::from_value(serde_json::json!({
            "id": shelf, "name": "Scene", "kind": "named", "is_default": false,
            "revision": revision,
            "zones": [zone(DESK, "Desk", "primary", desk), zone(SHELF, "Shelf", "custom", shelf)],
        }))
        .expect("valid scene fixture")
    }

    const DESK: &str = "11111111-1111-4111-8111-111111111111";
    const SHELF: &str = "22222222-2222-4222-8222-222222222222";
    const EVENING: &str = "33333333-3333-4333-8333-333333333333";
    const MOVIE: &str = "44444444-4444-4444-8444-444444444444";

    #[test]
    fn an_undo_never_lands_in_the_scene_that_took_the_zone() {
        let owner = Owner::new();
        owner.with(|| {
            let live = RwSignal::new(Some(desk_and_shelf(EVENING, MOVIE, 4)));
            let history = StudioHistory {
                scene: live.into(),
                ..history(None, false, None, DESK)
            };
            let patch = |enabled| PatchZoneRequest {
                enabled: Some(enabled),
                ..Default::default()
            };
            let made_in = history.scenes_now();
            history.journal.update(|journal| {
                journal.record(
                    StudioEdit::ZonePatched {
                        zone_id: DESK.to_owned(),
                        before: patch(true),
                        after: patch(false),
                    },
                    made_in,
                );
            });
            let steps = || {
                history
                    .journal
                    .with_untracked(|journal| journal.entries.len())
            };

            // Another scene goes on in Shelf, over everything. Desk shows what
            // it showed, and its step stays.
            live.set(Some(desk_and_shelf(EVENING, DESK, 5)));
            assert_eq!(steps(), 1);

            // Evening comes off Desk, with the same scene on top.
            live.set(Some(desk_and_shelf(MOVIE, DESK, 6)));
            history.replay(false);
            assert_eq!(steps(), 0, "dropped, with nothing sent");
            assert!(!history.busy.get_untracked());
        });
        owner.cleanup();
    }

    #[test]
    fn a_change_that_waited_is_left_out_once_its_zone_shows_another_scene() {
        let owner = Owner::new();
        owner.with(|| {
            let live = RwSignal::new(Some(desk_and_shelf(EVENING, MOVIE, 4)));
            let history = StudioHistory {
                scene: live.into(),
                ..history(None, false, None, DESK)
            };
            let generation = history.begin().expect("the scene is free");
            for zone_id in [DESK, SHELF] {
                history.remove_layer(
                    zone_id.to_owned(),
                    SceneLayerId::new(),
                    "Ripples".to_owned(),
                );
            }
            assert_eq!(history.waiting.with_value(VecDeque::len), 2);

            live.set(Some(desk_and_shelf(MOVIE, MOVIE, 5)));
            let overtaken = history.waiting.with_value(|waiting| {
                waiting
                    .iter()
                    .map(|queued| history.overtaken_by_a_scene(queued).is_some())
                    .collect::<Vec<_>>()
            });
            assert_eq!(
                overtaken,
                [true, false],
                "Desk changed hands, Shelf did not"
            );
            history.finish(generation);
            assert_eq!(history.waiting.with_value(VecDeque::len), 0);
        });
        owner.cleanup();
    }

    #[test]
    fn changed_selection_cancels_pending_replay_without_consuming_history() {
        let owner = Owner::new();
        owner.with(|| {
            let pending = LayoutReplay {
                zone_id: "one".into(),
                snapshot: snapshot(),
                previous: snapshot(),
                redo: false,
            };
            let history = history(None, true, Some(pending), "two");
            record_layout_edit(history, "one");
            assert!(history.layout_replay_for_zone(Some("one")).is_some());
            assert!(history.busy.get_untracked());
            assert!(history.layout_replay_for_zone(Some("two")).is_none());
            assert!(!history.busy.get_untracked());
            assert!(history.pending_layout.get_untracked().is_none());
            assert!(
                history
                    .journal
                    .with_untracked(|journal| journal.undo_edit().is_some())
            );
            assert!(
                history
                    .journal
                    .with_untracked(|journal| journal.redo_edit().is_none())
            );
        });
        owner.cleanup();
    }

    #[test]
    fn undo_presses_during_layout_commits_each_wait_their_turn() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let scene: api::SceneDocument = serde_json::from_value(serde_json::json!({
                "id": "33333333-3333-4333-8333-333333333333", "name": "Desk", "kind": "named",
                "is_default": false, "revision": 4,
                "zones": [{ "id": zone, "name": "Main", "role": "primary", "enabled": true,
                    "brightness": 1, "members": [], "layers": [] }],
            }))
            .expect("valid scene fixture");
            let history = history(Some(scene), false, None, zone);
            record_layout_edit(history, zone);
            record_layout_edit(history, zone);

            let generation = history.begin_commit().expect("scene is free");
            assert!(
                !history.busy.get_untracked(),
                "a draining commit leaves the canvas editable"
            );
            history.replay(false);
            history.replay(false);
            assert!(history.pending_layout.get_untracked().is_none());

            history.end_commit(generation);
            assert!(history.pending_layout.get_untracked().is_some());
            assert!(
                history.busy.get_untracked(),
                "the first undo holds the scene until it applies"
            );

            history.complete_layout(false);
            assert!(
                history.pending_layout.get_untracked().is_some(),
                "the second undo runs once the first lands"
            );
            history.complete_layout(false);
            assert!(
                history
                    .journal
                    .with_untracked(|journal| journal.undo_edit().is_none())
            );
        });
        owner.cleanup();
    }

    #[test]
    fn layout_commits_go_before_waiting_operations() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, true, None, zone);
            record_layout_edit(history, zone);
            let pending = RwSignal::new(true);
            history.attach_editor(Some(EditorHooks {
                commits_pending: Callback::new(move |()| pending.get_untracked()),
                drain_commits: Callback::new(move |()| {
                    pending.set(false);
                    let _ = history.begin_commit();
                }),
                gesture_active: Callback::new(|()| false),
                hardware_layout: Callback::new(|_| {}),
            }));
            // An undo asked for while a structural operation runs.
            history.replay(false);
            history.finish(1);
            assert!(
                history.committing.get_untracked(),
                "the queued commit took the scene first"
            );
            assert!(history.pending_layout.get_untracked().is_none());
            let generation = history.generation.get_untracked();
            history.end_commit(generation);
            assert!(
                history.pending_layout.get_untracked().is_none(),
                "the undo found no scene to replay against and stood down"
            );
            assert!(history.waiting.with_value(VecDeque::is_empty));
        });
        owner.cleanup();
    }

    #[test]
    fn an_undo_pressed_after_a_queued_edit_undoes_that_edit() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, true, None, zone);
            record_layout_edit(history, zone);
            history.waiting.update_value(|waiting| {
                waiting.push_back(Queued {
                    operation: Waiting::Edit {
                        changes: Vec::new(),
                        done: None,
                    },
                    asked_in: MadeIn::new(),
                });
            });
            history.replay(false);
            let expected = history.waiting.with_value(|waiting| {
                match waiting.back().map(|queued| &queued.operation) {
                    Some(Waiting::Replay { recorded, .. }) => Some(*recorded),
                    _ => None,
                }
            });
            assert_eq!(
                expected,
                Some(history.journal.with_untracked(StudioJournal::recorded) + 1),
                "the queued edit counts as asked for before the undo"
            );
        });
        owner.cleanup();
    }

    #[test]
    fn an_undo_pressed_after_a_queued_zone_delete_undoes_that_delete() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, true, None, zone);
            history.delete_zone(zone.to_owned(), Callback::new(|_| {}));
            history.undo_deletion(1);
            history.replay(false);
            let expected = history.waiting.with_value(|waiting| {
                match waiting.back().map(|queued| &queued.operation) {
                    Some(Waiting::Replay { recorded, .. }) => Some(*recorded),
                    _ => None,
                }
            });
            assert_eq!(
                expected,
                Some(history.journal.with_untracked(StudioJournal::recorded) + 1),
                "the queued delete counts and the Undo bar's restore does not"
            );
        });
        owner.cleanup();
    }

    #[test]
    fn a_queued_zone_create_that_stands_down_hears_it_was_not_made() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, true, None, zone);
            let heard = StoredValue::new(Vec::new());
            history.create_zone(
                "Desk".to_owned(),
                None,
                Box::new(move |created| heard.update_value(|heard| heard.push(created.is_some()))),
            );
            assert!(
                heard.with_value(Vec::is_empty),
                "the create waits while the scene is held"
            );
            let dropped = history
                .waiting
                .try_update_value(std::mem::take)
                .unwrap_or_default();
            for operation in dropped {
                operation.operation.stand_down();
            }
            assert_eq!(heard.get_value(), vec![false]);
        });
        owner.cleanup();
    }

    fn two_zone_scene(revision: u64, keyboard_x: f32) -> api::SceneDocument {
        serde_json::from_value(serde_json::json!({
            "id": "33333333-3333-4333-8333-333333333333", "name": "Desk", "kind": "named",
            "is_default": false, "revision": revision,
            "zones": [
                { "id": "11111111-1111-4111-8111-111111111111", "name": "Main",
                  "role": "primary", "enabled": true, "brightness": 1, "layers": [],
                  "members": [{ "id": "stand", "device_id": "usb:stand", "segment": "Main",
                      "name": "Stand" }],
                  "layout": { "placements": [{ "member": "stand",
                      "position": { "x": 0.2, "y": 0.5 }, "size": { "x": 0.1, "y": 0.1 },
                      "topology": { "type": "strip", "count": 15,
                          "direction": "left_to_right" } }] } },
                { "id": "22222222-2222-4222-8222-222222222222", "name": "Keyboard",
                  "role": "custom", "enabled": true, "brightness": 1, "layers": [],
                  "members": [{ "id": "keys", "device_id": "usb:keys", "segment": "Main",
                      "name": "Keys" }],
                  "layout": { "placements": [{ "member": "keys",
                      "position": { "x": keyboard_x, "y": 0.5 }, "size": { "x": 0.1, "y": 0.1 },
                      "topology": { "type": "strip", "count": 15,
                          "direction": "left_to_right" } }] } },
            ],
        }))
        .expect("valid scene fixture")
    }

    #[test]
    fn a_queued_position_edit_keeps_remote_placement_fields() {
        use hypercolor_types::api::scene::MemberState;

        let owner = Owner::new();
        owner.with(|| {
            let scene = two_zone_scene(4, 0.2);
            let zone = &scene.zones[0];
            let before = MemberState {
                zone_id: zone.id,
                output: api::zone_outputs(zone).remove(0),
                index: 0,
            };
            let mut after = before.clone();
            after.output.position.x = 0.6;
            let history = history(Some(scene.clone()), false, None, &zone.id.to_string());
            history.committing.set(true);
            history.edit_members(
                vec![MemberEdit {
                    before: Some(before),
                    after: Some(after),
                }],
                None,
            );
            let Waiting::Edit { changes, .. } = history
                .waiting
                .try_update_value(VecDeque::pop_front)
                .flatten()
                .expect("the position edit waits for the commit")
                .operation
            else {
                panic!("expected the queued position edit");
            };

            let mut live = scene;
            live.revision = 6;
            let placement = &mut live.zones[0]
                .layout
                .as_mut()
                .expect("zone layout")
                .placements[0];
            placement.position.y = 0.7;
            placement.size.x = 0.3;
            placement.size.y = 0.4;
            placement.rotation = 45.0;
            placement.scale = 1.5;
            placement.orientation = Some(hypercolor_types::spatial::Orientation::Vertical);
            let live_output = api::zone_outputs(&live.zones[0]).remove(0);
            let changes = rebase_preconditions(&live, changes).expect("the binding still holds");
            let before = &changes[0].before.as_ref().expect("precondition").output;
            let after = &changes[0].after.as_ref().expect("placement").output;
            assert_eq!(before, &live_output);
            assert_eq!(after.position.x, 0.6, "the requested position wins");
            assert_eq!(after.position.y, live_output.position.y);
            assert_eq!(after.size, live_output.size);
            assert_eq!(after.rotation, live_output.rotation);
            assert_eq!(after.scale, live_output.scale);
            assert_eq!(after.orientation, live_output.orientation);
        });
        owner.cleanup();
    }

    #[test]
    fn a_settled_membership_move_retires_only_the_layout_edits_made_before_it() {
        use hypercolor_types::api::scene::MemberState;
        let scene = two_zone_scene(4, 0.2);
        let zone = &scene.zones[1];
        let zone_id = zone.id.to_string();
        writer::observe(
            &scene,
            crate::render_canvas::DEFAULT_RENDER_CANVAS,
            Some(&zone_id),
        );
        let confirmed = writer::display(scene.id, &zone_id).expect("a confirmed zone");
        let mut edited = confirmed.clone();
        edited[0].position.x = 0.6;
        assert!(writer::edit(scene.id, &zone_id, &edited));
        // The move goes out here; the user drags again before it settles.
        let through = writer::edit_mark();
        edited[0].position.y = 0.3;
        assert!(writer::edit(scene.id, &zone_id, &edited));
        let keys = api::zone_outputs(zone).remove(0);
        let state = MemberState {
            zone_id: zone.id,
            output: keys,
            index: 0,
        };
        let changes = vec![MemberEdit {
            before: Some(state.clone()),
            after: Some(state),
        }];
        retire_placed(scene.id, &changes, through);
        let shown = writer::display(scene.id, &zone_id).expect("the zone");
        assert!(
            (shown[0].position.x - confirmed[0].position.x).abs() < f32::EPSILON,
            "the edit the move overtook retires"
        );
        assert!(
            (shown[0].position.y - 0.3).abs() < f32::EPSILON,
            "the edit made after the move stands"
        );
        assert!(writer::pending(scene.id, &zone_id));
    }

    #[test]
    fn a_retried_zone_write_records_the_scene_it_was_fenced_against() {
        let owner = Owner::new();
        owner.with(|| {
            let cached = two_zone_scene(4, 0.2);
            let history = history(
                Some(cached),
                false,
                None,
                "11111111-1111-4111-8111-111111111111",
            );
            // Another client moved Keyboard; the retry fenced on that scene.
            let fresh = two_zone_scene(6, 0.7);
            let mut main = fresh.zones[0].clone();
            main.name = "Main written".to_owned();
            history.record_saved_zone(&fresh, main, 7);
            let current = history.current_scene().expect("scene");
            assert_eq!(current.revision, 7);
            assert_eq!(current.zones[0].name, "Main written");
            assert_eq!(
                current.zones[1], fresh.zones[1],
                "the other zone is the one the write was fenced against"
            );
        });
        owner.cleanup();
    }

    #[test]
    fn a_history_outliving_studio_reads_no_scene_instead_of_panicking() {
        let owner = Owner::new();
        let history = owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let scene: api::SceneDocument = serde_json::from_value(serde_json::json!({
                "id": "33333333-3333-4333-8333-333333333333", "name": "Desk", "kind": "named",
                "is_default": false, "revision": 4,
                "zones": [{ "id": zone, "name": "Main", "role": "primary", "enabled": true,
                    "brightness": 1, "members": [], "layers": [] }],
            }))
            .expect("valid scene fixture");
            let history = history(Some(scene), false, None, zone);
            assert!(history.current_scene().is_some());
            history
        });
        // Studio unmounts while a write is still awaiting its reply.
        owner.cleanup();
        assert!(history.current_scene().is_none());
        history.select_away("11111111-1111-4111-8111-111111111111", None);
        history.prepare_words(&StudioEdit::members(Vec::new()), false);
        history.announce_replay();
        assert!(!history.is_current(1));
    }

    #[test]
    fn the_unassigned_policy_waits_its_turn_behind_a_running_write() {
        let owner = Owner::new();
        owner.with(|| {
            let history = history(None, true, None, "11111111-1111-4111-8111-111111111111");
            history.set_unassigned_behavior(UnassignedBehavior::Off);
            assert!(
                history.waiting.with_value(|waiting| waiting.len() == 1),
                "the policy write queues instead of racing the write in flight"
            );
            history.replay(false);
            let expected = history.waiting.with_value(|waiting| {
                match waiting.back().map(|queued| &queued.operation) {
                    Some(Waiting::Replay { recorded, .. }) => Some(*recorded),
                    _ => None,
                }
            });
            assert_eq!(
                expected,
                Some(history.journal.with_untracked(StudioJournal::recorded)),
                "a policy change records no undo step"
            );
        });
        owner.cleanup();
    }

    #[test]
    fn an_unknown_delete_becomes_the_entry_that_undoes_what_it_did() {
        let owner = Owner::new();
        owner.with(|| {
            let history = history(None, false, None, "11111111-1111-4111-8111-111111111111");
            let mut scene = two_zone_scene(9, 0.2);
            scene.run_epoch = "first".to_owned();
            let gone = DeletedZone::of(&scene.zones[1], 1, 1);
            let mut after = scene.clone();
            after.zones.remove(1);
            // The delete holds its place; an edit lands after it meanwhile.
            let name = format!("deleting {}", gone.name);
            let entry = history
                .journal
                .try_update(|journal| {
                    let entry = journal
                        .record(StudioEdit::Unresolved { name: name.clone() }, MadeIn::new());
                    journal.record(StudioEdit::members(Vec::new()), MadeIn::new());
                    entry
                })
                .expect("a journal");
            history.hold(
                entry,
                name.clone(),
                held::Pending {
                    fence: Fence::of(&scene),
                    key: "delete".to_owned(),
                    write: held::HeldWrite::Delete {
                        record: gone.clone(),
                        release: Vec::new(),
                    },
                },
                held::Then::Record,
            );
            assert!(history.has_unresolved());
            let item = history
                .unresolved
                .with_value(|held| held.first().cloned())
                .expect("held");
            // The daemon restarted, and the new run's scene has no zone.
            after.run_epoch = "next".to_owned();
            assert!(!settles_by_key(&item.pending.fence.run, &after.run_epoch));
            let gone_now = !after
                .zones
                .iter()
                .any(|zone| zone.id.to_string() == gone.zone_id);
            // Other operations claiming the scene meanwhile change nothing
            // about what is held.
            assert!(history.begin_commit().is_some());
            assert!(history.settle_if_held(&item, resolve_deletion(gone_now, &gone, &[])));
            assert!(!history.has_unresolved());
            history.journal.with_untracked(|journal| {
                assert_eq!(journal.cursor, 2, "settling neither adds nor moves a step");
                assert!(matches!(
                    journal.entries[0].edit,
                    StudioEdit::ZoneDeleted(_)
                ));
                assert!(matches!(
                    journal.entries[1].edit,
                    StudioEdit::Members { .. }
                ));
            });
            // A place the journal does not hold is never held.
            history.hold(
                EntryId::MAX,
                "creating Old".to_owned(),
                item.pending.clone(),
                held::Then::Record,
            );
            assert!(!history.has_unresolved());
        });
        owner.cleanup();
    }

    /// A held write of `scene` for the settling tests; what it sent does
    /// not matter to how its place settles.
    fn held_item(
        scene: &api::SceneDocument,
        entry: EntryId,
        name: &str,
        then: held::Then,
    ) -> held::Unresolved {
        held::Unresolved {
            entry,
            name: name.to_owned(),
            pending: held::Pending {
                fence: Fence::of(scene),
                key: "key".to_owned(),
                write: held::HeldWrite::Members {
                    request: EditMembersRequest {
                        scene_id: scene.id,
                        changes: Vec::new(),
                        assignment: None,
                        layer_moves: None,
                    },
                    through: 0,
                },
            },
            then,
            learned: None,
        }
    }

    #[test]
    fn an_unanswered_forward_fill_keeps_one_recoverable_creation_step() {
        use hypercolor_types::api::scene::MemberState;

        let owner = Owner::new();
        owner.with(|| {
            for landed in [true, false] {
                let scene = two_zone_scene(9, 0.2);
                let zone = &scene.zones[1];
                let history = history(Some(scene.clone()), false, None, &zone.id.to_string());
                let original = MemberState {
                    zone_id: scene.zones[0].id,
                    output: api::zone_outputs(&scene.zones[0]).remove(0),
                    index: 0,
                };
                let mut destination = original.clone();
                destination.zone_id = zone.id;
                destination.output.position.x = 0.7;
                let changes = vec![MemberEdit {
                    before: Some(original.clone()),
                    after: Some(destination.clone()),
                }];
                let request = EditMembersRequest {
                    scene_id: scene.id,
                    changes: changes.clone(),
                    assignment: None,
                    layer_moves: None,
                };
                let fence = Fence::of(&scene);
                history.record_created_zone(
                    MadeIn::new(),
                    zone,
                    zones::Fill::default(),
                    Some(Box::new(held::Pending {
                        fence: fence.clone(),
                        key: "forward-fill".to_owned(),
                        write: held::HeldWrite::Members {
                            request: request.clone(),
                            through: 42,
                        },
                    })),
                );
                let item = history
                    .unresolved
                    .with_value(|held| held.first().cloned())
                    .expect("the unanswered fill stays available to reconnect");
                assert_eq!(item.pending.key, "forward-fill");
                assert_eq!(item.pending.fence, fence);
                let held::HeldWrite::Members {
                    request: held_request,
                    through,
                } = &item.pending.write
                else {
                    panic!("the fill keeps its membership request");
                };
                assert_eq!(held_request, &request);
                assert_eq!(*through, 42);
                history.replay(false);
                history.journal.with_untracked(|journal| {
                    assert_eq!(journal.recorded(), 1);
                    assert_eq!(journal.cursor, 1, "Undo waits for the fill");
                    assert!(journal.waiting_on(false).is_some());
                });

                // The fill took a layer limited to the output along.
                let scope = LayerScope {
                    outputs: vec![original.output.id.clone()],
                };
                let carried = vec![LayerMove {
                    layer_id: SceneLayerId::new(),
                    from: hypercolor_types::api::scene::LayerSlot {
                        zone_id: scene.zones[0].id,
                        index: 1,
                    },
                    to: hypercolor_types::api::scene::LayerSlot {
                        zone_id: zone.id,
                        index: 0,
                    },
                    scope_before: scope.clone(),
                    scope_after: scope,
                }];
                let receipt = landed.then(|| StudioEdit::Members {
                    changes: changes.clone(),
                    layer_moves: carried.clone(),
                });
                assert!(history.settle_if_held(&item, receipt));
                assert!(!history.has_unresolved());
                history.journal.with_untracked(|journal| {
                    assert_eq!(journal.recorded(), 1, "settling adds no extra step");
                    let Some(StudioEdit::ZoneCreated {
                        filled,
                        layer_moves,
                        ..
                    }) = journal.undo_edit()
                    else {
                        panic!("the creation remains undoable");
                    };
                    assert_eq!(
                        filled.as_slice(),
                        if landed { changes.as_slice() } else { &[] }
                    );
                    // The creation keeps what the fill carried, so its undo
                    // can put the layer back where it was.
                    assert_eq!(
                        layer_moves.as_slice(),
                        if landed { carried.as_slice() } else { &[] }
                    );
                    if landed {
                        let undo = flip(filled[0].clone());
                        assert_eq!(undo.before, Some(destination.clone()));
                        assert_eq!(undo.after, Some(original.clone()));
                    }
                });
            }
        });
        owner.cleanup();
    }

    #[test]
    fn a_held_undo_or_redo_settles_into_the_step_it_replays() {
        use hypercolor_types::api::scene::MemberState;
        let owner = Owner::new();
        owner.with(|| {
            let history = history(None, false, None, "11111111-1111-4111-8111-111111111111");
            let scene = two_zone_scene(9, 0.2);
            let output = api::zone_outputs(&scene.zones[0]).remove(0);
            let state = |zone: usize| MemberState {
                zone_id: scene.zones[zone].id,
                output: output.clone(),
                index: 0,
            };
            let moved = vec![MemberEdit {
                before: Some(state(0)),
                after: Some(state(1)),
            }];
            let entry = StudioEdit::members(moved.clone());

            // An undo that landed: its receipt is the move back, and the
            // place keeps the move, ready to redo.
            let id = history
                .journal
                .try_update(|journal| journal.record(entry.clone(), MadeIn::new()))
                .expect("a journal");
            history
                .journal
                .update(|journal| journal.hold(id, "undoing the assignment".to_owned()));
            let undo = held_item(
                &scene,
                id,
                "undoing the assignment",
                held::Then::Replay {
                    entry: entry.clone(),
                    redo: false,
                },
            );
            let receipt = moved.iter().cloned().map(flip).collect();
            history.settle_held(&undo, Some(StudioEdit::members(receipt)));
            history.journal.with_untracked(|journal| {
                assert_eq!(journal.undo_edit(), None);
                assert_eq!(journal.redo_edit(), Some(&entry));
            });

            // A redo that did nothing goes back where it was.
            let id = history
                .journal
                .with_untracked(|journal| journal.replayed(true).map(|(id, _)| id))
                .expect("a step to redo");
            history
                .journal
                .update(|journal| journal.hold(id, "redoing the assignment".to_owned()));
            let redo = held_item(
                &scene,
                id,
                "redoing the assignment",
                held::Then::Replay {
                    entry: entry.clone(),
                    redo: true,
                },
            );
            history.settle_held(&redo, None);
            history.journal.with_untracked(|journal| {
                assert_eq!(journal.undo_edit(), None);
                assert_eq!(journal.redo_edit(), Some(&entry));
            });

            // A move into a zone a redo made again keeps what it moved.
            let made = scene.zones[1].id.to_string();
            let id = history
                .journal
                .try_update(|journal| {
                    journal.record(StudioEdit::Unresolved { name: "m".into() }, MadeIn::new())
                })
                .expect("a journal");
            let fill = held_item(
                &scene,
                id,
                "m",
                held::Then::Fill {
                    zone_id: made.clone(),
                    name: "Keyboard".to_owned(),
                    color: None,
                },
            );
            history.settle_held(&fill, Some(StudioEdit::members(moved.clone())));
            history.journal.with_untracked(|journal| {
                assert_eq!(
                    journal.undo_edit(),
                    Some(&StudioEdit::ZoneCreated {
                        zone_id: made.clone(),
                        name: "Keyboard".to_owned(),
                        color: None,
                        filled: moved.clone(),
                        layer_moves: Vec::new(),
                    })
                );
            });

            // A restore whose create did not land leaves the deletion as it
            // was; one that landed goes on in its turn, the place waiting.
            let record = DeletedZone::of(&scene.zones[1], 1, 4);
            let resume = || {
                held::Then::Resume(Box::new(held::Resume::Rebuild {
                    record: record.clone(),
                    remove: false,
                }))
            };
            for landed in [false, true] {
                let id = history
                    .journal
                    .try_update(|journal| {
                        journal.record(
                            StudioEdit::ZoneDeleted(Box::new(record.clone())),
                            MadeIn::new(),
                        )
                    })
                    .expect("a journal");
                history
                    .journal
                    .update(|journal| journal.hold(id, "restoring Keyboard".to_owned()));
                let item = held_item(&scene, id, "restoring Keyboard", resume());
                // Another operation holds the scene, so the rest waits.
                let generation = history.begin().expect("a free scene");
                let made = StudioEdit::ZoneCreated {
                    zone_id: hypercolor_types::scene::ZoneId::new().to_string(),
                    name: "Keyboard".to_owned(),
                    color: None,
                    filled: Vec::new(),
                    layer_moves: Vec::new(),
                };
                history.settle_held(&item, landed.then_some(made));
                let waiting = history.waiting.with_value(|waiting| {
                    waiting
                        .iter()
                        .filter(|queued| matches!(queued.operation, Waiting::Resume { .. }))
                        .count()
                });
                history.journal.with_untracked(|journal| {
                    if landed {
                        assert_eq!(waiting, 1, "the rest of the restore waits its turn");
                        assert_eq!(journal.waiting_on(false), Some("restoring Keyboard"));
                    } else {
                        assert_eq!(waiting, 0);
                        assert_eq!(
                            journal.undo_edit(),
                            Some(&StudioEdit::ZoneDeleted(Box::new(record.clone())))
                        );
                    }
                });
                history.finish(generation);
                history.waiting.set_value(VecDeque::new());
            }
        });
        owner.cleanup();
    }

    #[test]
    fn an_operation_waits_for_pending_layout_commits_to_land() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, false, None, zone);
            let pending = RwSignal::new(true);
            let drained = RwSignal::new(0_u32);
            history.attach_editor(Some(EditorHooks {
                commits_pending: Callback::new(move |()| pending.get_untracked()),
                drain_commits: Callback::new(move |()| drained.update(|count| *count += 1)),
                gesture_active: Callback::new(|()| false),
                hardware_layout: Callback::new(|_| {}),
            }));
            history.delete_zone(zone.to_owned(), Callback::new(|_| {}));
            assert!(
                history.waiting.with_value(|waiting| waiting.len() == 1),
                "the delete waits for the commits"
            );
            assert!(drained.get_untracked() > 0, "and the writer is asked to go");
            // A scene released between two writes still starts nothing.
            history.resume();
            assert!(history.waiting.with_value(|waiting| waiting.len() == 1));
            // The writer goes idle and hands the scene back.
            pending.set(false);
            history.resume();
            assert!(history.waiting.with_value(VecDeque::is_empty));
        });
        owner.cleanup();
    }

    #[test]
    fn every_operation_waits_for_a_canvas_gesture_to_end() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, false, None, zone);
            let dragging = RwSignal::new(true);
            history.attach_editor(Some(EditorHooks {
                commits_pending: Callback::new(|()| false),
                drain_commits: Callback::new(|()| {}),
                gesture_active: Callback::new(move |()| dragging.get_untracked()),
                hardware_layout: Callback::new(|_| {}),
            }));
            history.delete_zone(zone.to_owned(), Callback::new(|_| {}));
            history.undo_deletion(1);
            assert!(
                history.waiting.with_value(|waiting| waiting.len() == 2),
                "a delete and a restore wait out the drag"
            );
            assert!(!history.busy.get_untracked(), "the canvas stays editable");
            dragging.set(false);
            history.resume();
            assert!(history.waiting.with_value(VecDeque::is_empty));
        });
        owner.cleanup();
    }

    #[test]
    fn a_waiting_undo_holds_for_a_gesture_and_skips_a_newer_edit() {
        let owner = Owner::new();
        owner.with(|| {
            let zone = "11111111-1111-4111-8111-111111111111";
            let history = history(None, false, None, zone);
            record_layout_edit(history, zone);
            let dragging = RwSignal::new(true);
            history.attach_editor(Some(EditorHooks {
                commits_pending: Callback::new(|()| false),
                drain_commits: Callback::new(|()| {}),
                gesture_active: Callback::new(move |()| dragging.get_untracked()),
                hardware_layout: Callback::new(|_| {}),
            }));
            history.replay(false);
            assert!(
                history.waiting.with_value(|waiting| waiting.len() == 1),
                "the undo waits out the gesture"
            );
            // The gesture ends with a new edit of its own.
            record_layout_edit(history, zone);
            dragging.set(false);
            history.resume();
            assert!(history.waiting.with_value(VecDeque::is_empty));
            assert!(
                history.pending_layout.get_untracked().is_none(),
                "the stale undo stood down instead of undoing the new edit"
            );
            assert!(!history.busy.get_untracked());
        });
        owner.cleanup();
    }
}
