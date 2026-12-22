use std::collections::{HashMap, HashSet};

use leptos::prelude::*;

use crate::api;
use crate::compound_selection::CompoundDepth;
use hypercolor_types::spatial::SpatialLayout;

use super::LayoutWriteHandle;

#[cfg(test)]
mod tests;

/// Apply an edit's placement delta without replacing fields changed elsewhere.
fn apply_placement_delta(
    target: &mut hypercolor_types::spatial::Output,
    previous: &hypercolor_types::spatial::Output,
    desired: &hypercolor_types::spatial::Output,
) {
    if desired.position.x != previous.position.x {
        target.position.x = desired.position.x;
    }
    if desired.position.y != previous.position.y {
        target.position.y = desired.position.y;
    }
    if desired.size.x != previous.size.x {
        target.size.x = desired.size.x;
    }
    if desired.size.y != previous.size.y {
        target.size.y = desired.size.y;
    }
    if desired.rotation != previous.rotation {
        target.rotation = desired.rotation;
    }
    if desired.scale != previous.scale {
        target.scale = desired.scale;
    }
    if desired.orientation != previous.orientation {
        target.orientation = desired.orientation;
    }
    if desired.topology != previous.topology {
        target.topology.clone_from(&desired.topology);
    }
    if desired.display_order != previous.display_order {
        target.display_order = desired.display_order;
    }
    if desired.brightness != previous.brightness {
        target.brightness = desired.brightness;
    }
}

pub(super) fn reconcile_replay(
    current: &SpatialLayout,
    previous: &crate::layout_history::LayoutEditorSnapshot,
    snapshot: &mut crate::layout_history::LayoutEditorSnapshot,
) {
    snapshot.zones = current
        .zones
        .iter()
        .map(|output| {
            let mut merged = output.clone();
            if let Some(old) = snapshot.zones.iter().find(|old| {
                old.id == output.id
                    && old.device_id == output.device_id
                    && old.zone_name == output.zone_name
            }) && let Some(before) = previous.zones.iter().find(|before| {
                before.id == output.id
                    && before.device_id == output.device_id
                    && before.zone_name == output.zone_name
            }) {
                apply_placement_delta(&mut merged, before, old);
            }
            merged
        })
        .collect();
    snapshot
        .selected_zone_ids
        .retain(|id| snapshot.zones.iter().any(|output| &output.id == id));
}

/// Shared layout editor state, provided via context to the canvas and the
/// zone properties panel.
#[derive(Clone, Copy)]
pub(crate) struct LayoutEditorContext {
    pub layout: Signal<Option<SpatialLayout>>,
    pub selected_zone_ids: Signal<HashSet<String>>,
    pub hidden_zones: Signal<HashSet<String>>,
    /// Outputs the host is transiently highlighting (e.g. the Studio rail
    /// hovering a device or channel). Rendered as a soft ring, separate
    /// from the persistent click selection.
    pub hovered_zone_ids: Signal<HashSet<String>>,
    pub keep_aspect_ratio: Signal<bool>,
    pub set_layout: LayoutWriteHandle,
    pub set_selected_zone_ids: WriteSignal<HashSet<String>>,
    pub set_hovered_zone_ids: WriteSignal<HashSet<String>>,
    pub compound_depth: Signal<CompoundDepth>,
    pub set_compound_depth: WriteSignal<CompoundDepth>,
    pub set_is_dirty: WriteSignal<bool>,
    pub set_hidden_zones: WriteSignal<HashSet<String>>,
    pub set_keep_aspect_ratio: WriteSignal<bool>,
    /// Push the current in-flight layout to the daemon's preview engine.
    /// Used by the canvas during drag to keep the LED preview live without
    /// committing intermediate state to the layout signal.
    pub push_preview: Callback<SpatialLayout>,
    /// Whether the editor history has an undoable / redoable step — lets a
    /// host header drive its undo / redo buttons off this same context.
    pub can_undo: Signal<bool>,
    pub can_redo: Signal<bool>,
    /// The zone box under the pointer on the canvas itself. The canvas
    /// writes it; hosts (the Studio rail) read it to mirror the hover.
    pub pointer_zone_id: RwSignal<Option<String>>,
    /// The box pressed last. It paints over the rest of the selection and
    /// is the one a drag keeps under the pointer.
    pub primary_zone_id: RwSignal<Option<String>>,
    /// Every box under the last press, smallest first, for as long as the
    /// selection has something to do with it: what a pile of lights is
    /// picked apart from.
    pub press_stack: RwSignal<Vec<String>>,
    /// The output the pile's menu is on, which the host lights over whatever
    /// else it was lighting.
    pub stack_lit: RwSignal<Option<String>>,
    /// Outputs a layer names, which the host is pointing at: they take the
    /// accent outline and the rest of the canvas recedes.
    pub layer_focus: RwSignal<HashSet<String>>,
    /// The outputs picked so far while the host asks for a pick; `None`
    /// the rest of the time. While it is `Some`, a click on a box toggles
    /// it here instead of selecting or dragging it.
    pub picking: RwSignal<Option<HashSet<String>>>,
    /// Outputs a pick cannot take.
    pub pick_blocked: RwSignal<HashSet<String>>,
    /// The screens among the boxes, by output id: each box shows its
    /// panel's live picture.
    pub screen_tiles: RwSignal<HashMap<String, ScreenTile>>,
}

/// A screen behind a box on the canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenTile {
    /// The display, which its preview frames arrive under.
    pub device_id: String,
    /// What the screen is called.
    pub name: String,
    /// The panel's size in pixels.
    pub width: u32,
    pub height: u32,
    /// The panel is round.
    pub circular: bool,
    /// How the panel is mounted.
    pub rotation: hypercolor_types::scene::DisplayRotation,
}

#[derive(Clone, Copy)]
pub(crate) struct LayoutZoneDisplayContext {
    pub attachment_profiles: Memo<HashMap<String, api::DeviceComponentsResponse>>,
}

pub(super) fn embedded_attachment_profiles(
    devices_resource: LocalResource<api::ApiResult<Vec<api::DeviceSummary>>>,
) -> Memo<HashMap<String, api::DeviceComponentsResponse>> {
    Memo::new(move |_| {
        devices_resource
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|device| {
                device
                    .attachments
                    .map(|profile| (device.layout_device_id, profile))
            })
            .collect()
    })
}

#[derive(Clone, Copy)]
pub(super) struct LayoutEditorSession {
    pub(super) layout: ReadSignal<Option<SpatialLayout>>,
    pub(super) selected_zone_ids: ReadSignal<HashSet<String>>,
    pub(super) set_selected_zone_ids: WriteSignal<HashSet<String>>,
    pub(super) compound_depth: ReadSignal<CompoundDepth>,
    pub(super) set_compound_depth: WriteSignal<CompoundDepth>,
    pub(super) keep_aspect_ratio: ReadSignal<bool>,
    pub(super) set_keep_aspect_ratio: WriteSignal<bool>,
    pub(super) hidden_zones: ReadSignal<HashSet<String>>,
    pub(super) set_hidden_zones: WriteSignal<HashSet<String>>,
    pub(super) hovered_zone_ids: ReadSignal<HashSet<String>>,
    pub(super) set_hovered_zone_ids: WriteSignal<HashSet<String>>,
    pub(super) write: LayoutWriteHandle,
    pub(super) layout_signal: Signal<Option<SpatialLayout>>,
    pub(super) can_undo: Signal<bool>,
    pub(super) can_redo: Signal<bool>,
    pub(super) is_dirty: Signal<bool>,
    pub(super) pointer_zone_id: RwSignal<Option<String>>,
    pub(super) primary_zone_id: RwSignal<Option<String>>,
    pub(super) press_stack: RwSignal<Vec<String>>,
    pub(super) stack_lit: RwSignal<Option<String>>,
    pub(super) layer_focus: RwSignal<HashSet<String>>,
    pub(super) picking: RwSignal<Option<HashSet<String>>>,
    pub(super) pick_blocked: RwSignal<HashSet<String>>,
    pub(super) screen_tiles: RwSignal<HashMap<String, ScreenTile>>,
}

impl LayoutEditorSession {
    pub(super) fn new(
        keep_aspect_ratio_initial: bool,
        studio_history: crate::pages::studio::history::StudioHistory,
        selected_surface: Signal<Option<String>>,
    ) -> Self {
        let (layout, set_layout_signal) = signal(None::<SpatialLayout>);
        let (selected_zone_ids, set_selected_zone_ids) = signal(HashSet::<String>::new());
        let (compound_depth, set_compound_depth) = signal(CompoundDepth::Root);
        let (keep_aspect_ratio, set_keep_aspect_ratio) = signal(keep_aspect_ratio_initial);
        let (hidden_zones, set_hidden_zones) = signal(HashSet::<String>::new());
        let (hovered_zone_ids, set_hovered_zone_ids) = signal(HashSet::<String>::new());
        let (dirty, set_is_dirty) = signal(false);
        let pointer_zone_id = RwSignal::new(None::<String>);
        let write = LayoutWriteHandle {
            layout,
            set_layout: set_layout_signal,
            selected_zone_ids,
            set_selected_zone_ids,
            compound_depth,
            set_compound_depth,
            studio_history,
            selected_surface,
            interaction_start: RwSignal::new(None),
            set_dirty: set_is_dirty,
            on_commit: StoredValue::new(None),
        };

        Self {
            layout,
            selected_zone_ids,
            set_selected_zone_ids,
            compound_depth,
            set_compound_depth,
            keep_aspect_ratio,
            set_keep_aspect_ratio,
            hidden_zones,
            set_hidden_zones,
            hovered_zone_ids,
            set_hovered_zone_ids,
            write,
            layout_signal: Signal::derive(move || layout.get()),
            can_undo: studio_history.can_undo,
            can_redo: studio_history.can_redo,
            is_dirty: Signal::derive(move || dirty.get()),
            pointer_zone_id,
            primary_zone_id: RwSignal::new(None),
            press_stack: RwSignal::new(Vec::new()),
            stack_lit: RwSignal::new(None),
            layer_focus: RwSignal::new(HashSet::new()),
            picking: RwSignal::new(None),
            pick_blocked: RwSignal::new(HashSet::new()),
            screen_tiles: RwSignal::new(HashMap::new()),
        }
    }

    pub(super) fn provide_editor_context(self, push_preview: Callback<SpatialLayout>) {
        provide_context(LayoutEditorContext {
            layout: self.layout_signal,
            selected_zone_ids: Signal::derive(move || self.selected_zone_ids.get()),
            hidden_zones: Signal::derive(move || self.hidden_zones.get()),
            hovered_zone_ids: Signal::derive(move || self.hovered_zone_ids.get()),
            keep_aspect_ratio: Signal::derive(move || self.keep_aspect_ratio.get()),
            set_layout: self.write,
            set_selected_zone_ids: self.set_selected_zone_ids,
            set_hovered_zone_ids: self.set_hovered_zone_ids,
            set_is_dirty: self.write.set_dirty,
            set_hidden_zones: self.set_hidden_zones,
            set_keep_aspect_ratio: self.set_keep_aspect_ratio,
            compound_depth: Signal::derive(move || self.compound_depth.get()),
            set_compound_depth: self.set_compound_depth,
            push_preview,
            can_undo: self.can_undo,
            can_redo: self.can_redo,
            pointer_zone_id: self.pointer_zone_id,
            primary_zone_id: self.primary_zone_id,
            press_stack: self.press_stack,
            stack_lit: self.stack_lit,
            layer_focus: self.layer_focus,
            picking: self.picking,
            pick_blocked: self.pick_blocked,
            screen_tiles: self.screen_tiles,
        });
    }
}
