//! Which box a press on the canvas means.
//!
//! Boxes overlap constantly on a real rig, so a press resolves by geometry
//! rather than by whichever element paints on top: the smallest box under
//! the pointer wins, and an Alt-press walks down through the rest of the
//! stack beneath it. Small devices under long strips stay reachable
//! without anyone managing z-order.
//!
//! What is already selected comes first, though: a press that lands inside
//! it takes hold of it, so an output found by name in the device pane can
//! be dragged straight off a pile of others. Only a press let go without
//! moving reads as a click on the smallest box.

use std::collections::HashSet;

use hypercolor_types::spatial::{NormalizedPosition, Output, SpatialLayout};

use crate::compound_selection::{CompoundDepth, device_compound_ids, slot_compound_ids};
use crate::layout_geometry::DrawnBox;

/// One drawn box, in canvas pixel proportions (x spans the canvas aspect,
/// y spans 1).
#[derive(Debug, Clone, PartialEq)]
pub struct HitBox {
    pub id: String,
    pub center: (f32, f32),
    /// Half the drawn width and height, scale included.
    pub half: (f32, f32),
    pub rotation: f32,
    /// Ring-shaped boxes answer only inside their circle.
    pub circular: bool,
    /// Explicit panel boundary in normalized local coordinates.
    pub polygon: Option<Vec<NormalizedPosition>>,
    /// Paint order; higher paints on top. Breaks ties between boxes of
    /// equal area.
    pub order: usize,
}

impl HitBox {
    /// The box an output draws on a canvas of pixel aspect `aspect`, as
    /// [`DrawnBox`] measures it.
    #[must_use]
    pub fn from_output(output: &Output, aspect: f32, order: usize) -> Self {
        let drawn = DrawnBox::of(output, aspect);
        Self {
            id: output.id.clone(),
            center: drawn.center,
            half: drawn.half,
            rotation: drawn.rotation,
            circular: drawn.circular,
            polygon: super::polygons::vertices(output.shape.as_ref()).map(<[_]>::to_vec),
            order,
        }
    }

    /// Whether `point` falls inside the drawn box.
    #[must_use]
    pub fn contains(&self, point: (f32, f32)) -> bool {
        let (dx, dy) = (point.0 - self.center.0, point.1 - self.center.1);
        let (sin, cos) = self.rotation.sin_cos();
        // Undo the box's on-screen rotation to test in its own frame.
        let local_x = dx * cos + dy * sin;
        let local_y = -dx * sin + dy * cos;
        if let Some(vertices) = &self.polygon {
            if self.half.0 <= 0.0 || self.half.1 <= 0.0 {
                return false;
            }
            super::polygons::contains(
                vertices,
                NormalizedPosition::new(
                    local_x / (2.0 * self.half.0) + 0.5,
                    local_y / (2.0 * self.half.1) + 0.5,
                ),
            )
        } else if self.circular {
            local_x.hypot(local_y) <= self.half.0
        } else {
            local_x.abs() <= self.half.0 && local_y.abs() <= self.half.1
        }
    }

    fn area(&self) -> f32 {
        self.half.0 * self.half.1
    }
}

/// Every box under `point`, smallest first. Equal areas list the box that
/// paints on top first.
#[must_use]
pub fn hit_stack(boxes: &[HitBox], point: (f32, f32)) -> Vec<String> {
    let mut hits: Vec<&HitBox> = boxes.iter().filter(|hit| hit.contains(point)).collect();
    hits.sort_by(|a, b| {
        a.area()
            .total_cmp(&b.area())
            .then_with(|| b.order.cmp(&a.order))
    });
    hits.into_iter().map(|hit| hit.id.clone()).collect()
}

/// Resolve a press to one box of `stack`. A plain press takes the
/// smallest. A cycling (Alt) press takes the next selection down from the
/// box pressed last, wrapping to the smallest; boxes that `group` maps to
/// the same selection (one device's outputs, at the canvas root) count
/// once, so every cycling press visibly moves the selection.
#[must_use]
pub fn pick_hit<K: PartialEq>(
    stack: &[String],
    current: Option<&str>,
    cycle: bool,
    group: impl Fn(&str) -> K,
) -> Option<String> {
    let smallest = stack.first()?;
    if !cycle {
        return Some(smallest.clone());
    }
    let mut groups: Vec<(K, &String)> = Vec::new();
    for id in stack {
        let key = group(id);
        if !groups.iter().any(|(seen, _)| *seen == key) {
            groups.push((key, id));
        }
    }
    let at = current
        .filter(|current| stack.iter().any(|id| id == current))
        .and_then(|current| {
            let key = group(current);
            groups.iter().position(|(seen, _)| *seen == key)
        });
    let next = at.map_or(0, |index| (index + 1) % groups.len());
    groups.get(next).map(|(_, id)| (*id).clone())
}

/// The selected box a press on `stack` takes hold of: the one pressed last
/// when it is under the pointer, else the smallest selected one. `None`
/// when nothing selected lies there.
#[must_use]
pub fn held_hit(
    stack: &[String],
    selected: &HashSet<String>,
    primary: Option<&str>,
) -> Option<String> {
    let mut held = stack.iter().filter(|id| selected.contains(*id));
    let smallest = held.clone().next()?;
    Some(
        held.find(|id| primary == Some(id.as_str()))
            .unwrap_or(smallest)
            .clone(),
    )
}

/// How deep into its device a selection made off the canvas reaches, so
/// the next click on the canvas picks at the same level: one output found
/// in the device pane does not widen to its whole device when its box is
/// clicked.
#[must_use]
pub fn selection_depth(layout: &SpatialLayout, selected: &HashSet<String>) -> CompoundDepth {
    let mut outputs = layout
        .zones
        .iter()
        .filter(|output| selected.contains(&output.id));
    let Some(first) = outputs.next() else {
        return CompoundDepth::Root;
    };
    let device_id = &first.device_id;
    let slot_id = first.attachment.as_ref().map(|part| &part.slot_id);
    let mut one_slot = slot_id.is_some();
    for output in outputs {
        if output.device_id != *device_id {
            return CompoundDepth::Root;
        }
        one_slot &= output.attachment.as_ref().map(|part| &part.slot_id) == slot_id;
    }
    let picked = |ids: &HashSet<String>| ids.iter().all(|id| selected.contains(id));
    if picked(&device_compound_ids(layout, device_id)) {
        return CompoundDepth::Root;
    }
    match slot_id {
        Some(slot_id) if one_slot && !picked(&slot_compound_ids(layout, device_id, slot_id)) => {
            CompoundDepth::Slot {
                device_id: device_id.clone(),
                slot_id: slot_id.clone(),
            }
        }
        _ => CompoundDepth::Device {
            device_id: device_id.clone(),
        },
    }
}

/// Whether a selected box wears resize handles. A device selected whole
/// would put four on every one of its boxes, so among siblings only the
/// box pressed last has them.
#[must_use]
pub fn wears_handles(primary: bool, selected_siblings: usize) -> bool {
    primary || selected_siblings == 0
}
