//! Layout canvas — live effect preview with draggable zone overlays.
//!
//! The hot path during drag/resize is intentionally non-reactive: a single
//! `requestAnimationFrame` scheduler reads the latest pointer position from a
//! `Cell`, computes the new zone geometry against an immutable base snapshot,
//! and writes the result *directly* to the cached zone DOM elements. The
//! layout signal is only updated once, on release. This bypasses the
//! reactive flush that would otherwise trigger O(N²) zone-style recomputes
//! on every pointer move and lets the `CanvasPreview` RAF loop keep painting.
//!
//! Drags and resizes run on pointer events (see [`crate::pointer_gesture`]):
//! the pressed box or handle captures the pointer, one pointer owns the
//! interaction, a release commits, and a cancel or lost capture repaints
//! the press-time geometry without touching the layout.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use leptos::ev;
use leptos::prelude::*;
use leptos::reactive::owner::LocalStorage;

use hypercolor_leptos_ext::raf::Scheduler;

use crate::api;
use crate::app::{DeviceNames, DevicesContext, WsContext};
use crate::components::canvas_preview::CanvasPreview;
use crate::compound_selection::{self, CompoundDepth};
use crate::icons::LuCheck;
use crate::render_canvas;
use leptos_icons::Icon;
use leptos_use_element_size::{UseElementSizeReturn, use_element_size};

use crate::layout_geometry::{self, ResizeHandle};
use crate::layout_utils;
use crate::pointer_gesture::{
    GestureEnd, PointerEnd, PointerGesture, Press, capture_pointer, holds_capture,
    listener_element, suppress_press_defaults,
};
use hypercolor_types::spatial::{NormalizedPosition, Output};

mod interaction;
pub mod labels;
mod overlays;
pub mod picking;
pub mod polygons;
mod render;
pub(crate) mod stacking;

use interaction::{DragRuntime, InteractionKind, collect_zone_elements, pointer_to_normalized};
use labels::LabelBox;
use overlays::CanvasDepthBreadcrumb;
use picking::HitBox;
use render::{
    BoxLook, ZoneRenderData, handle_insets, is_ring, rotated_cursor, upright_label_style,
    zone_position_style, zone_shape_style,
};

/// A box's place in paint order: its area rank lifted by selection, and
/// lifted again for the box pressed last.
fn paint_order(
    id: &str,
    selected: &HashSet<String>,
    primary: Option<&str>,
    ranks: &HashMap<String, usize>,
) -> usize {
    stacking::z_index(
        stacking::Tier {
            primary: primary == Some(id),
            lifted: selected.contains(id),
        },
        ranks.get(id).copied().unwrap_or(0),
    )
}

/// The caption paints over every box, the pressed one included.
const CAPTION_Z: usize = 40_000;

/// The resize handles and the corner of the box each one sits on.
const HANDLES: [(ResizeHandle, &str, &str); 4] = [
    (ResizeHandle::NorthWest, "top", "left"),
    (ResizeHandle::NorthEast, "top", "right"),
    (ResizeHandle::SouthWest, "bottom", "left"),
    (ResizeHandle::SouthEast, "bottom", "right"),
];

/// The one name the canvas writes over its boxes.
#[derive(Clone, Debug, PartialEq)]
struct Caption {
    text: String,
    /// The caption's center on the viewport, in pixels.
    position: (f32, f32),
}

/// What an output is called beside its device's name: the device pane's own
/// word for it when it has one. `device_title` is what the pane calls the
/// device.
pub(crate) fn output_name(
    output: &Output,
    device_title: Option<&str>,
    devices: &[api::DeviceSummary],
    attachment_profiles: &HashMap<String, api::DeviceComponentsResponse>,
) -> String {
    layout_utils::rail_output_name(output, devices).map_or_else(
        || layout_utils::effective_zone_display(output, devices, attachment_profiles).label,
        |rail| rail.titled(device_title.map(ToOwned::to_owned)).name,
    )
}

/// What a box shows: its geometry style and its identity.
fn zone_render_data(
    zone: &Output,
    canvas_aspect: f32,
    device_title: Option<&str>,
    devices: &[api::DeviceSummary],
    attachment_profiles: &HashMap<String, api::DeviceComponentsResponse>,
) -> ZoneRenderData {
    let rotation = zone.rotation.to_degrees();
    let display = layout_utils::effective_zone_display(zone, devices, attachment_profiles);
    let drawn = layout_geometry::DrawnBox::of(zone, canvas_aspect);
    let detail = labels::detail_line(
        zone.topology.led_count(),
        layout_utils::display_resolution(zone, devices),
    );
    let caption = labels::output_caption(
        device_title,
        &output_name(zone, device_title, devices, attachment_profiles),
        &detail,
    );
    ZoneRenderData {
        position_style: zone_position_style(zone),
        label_style: upright_label_style(rotation),
        center: drawn.center,
        reach: drawn.reach(),
        half: drawn.half,
        scale: zone.scale,
        rotation_deg: rotation,
        device_id: zone.device_id.clone(),
        caption,
        name: display.label,
        detail,
        shape: zone.shape.clone(),
        polygon_points: polygons::svg_points(zone.shape.as_ref()),
    }
}

/// Lets the page around the canvas take a box drag that leaves it. While a
/// box drags, `hover` hears the pointer's client position with the dragged
/// output ids; `release` hears the release and returns true when it took
/// the drop, in which case the boxes go back where they were; `cancel`
/// hears a drag that ended any other way.
#[derive(Clone, Copy)]
pub struct CanvasDragOut {
    pub hover: Callback<(f64, f64, Vec<String>)>,
    pub release: Callback<(f64, f64, Vec<String>), bool>,
    pub cancel: Callback<()>,
}

/// Throttle the in-drag preview push to the daemon. Matches the existing
/// debounce we use outside drags so the spatial engine isn't recomputed at
/// 60 Hz when a single coalesced 75 ms cadence is enough for a smooth feel.
const PREVIEW_PUSH_INTERVAL_MS: f64 = 75.0;

/// Canvas viewport with zone overlay divs.
#[component]
pub fn LayoutCanvas() -> impl IntoView {
    let editor = expect_context::<crate::components::layout_builder::LayoutEditorContext>();
    let layout = editor.layout;
    let selected_zone_ids = editor.selected_zone_ids;
    let compound_depth = editor.compound_depth;
    let keep_aspect_ratio = editor.keep_aspect_ratio;
    let hidden_zones = editor.hidden_zones;
    let hovered_zone_ids = editor.hovered_zone_ids;
    let layer_focus = editor.layer_focus;
    let picking = editor.picking;
    let pick_blocked = editor.pick_blocked;
    let screen_tiles = editor.screen_tiles;
    let pick_mode = Memo::new(move |_| picking.with(Option::is_some));
    // When something is selected, or the page around the canvas points at
    // something, the rest of the canvas recedes. The pointer on the canvas
    // holds the rest back only a little: whoever is aiming needs to see
    // every box.
    let has_focus = Memo::new(move |_| {
        selected_zone_ids.with(|ids| !ids.is_empty())
            || hovered_zone_ids.with(|ids| !ids.is_empty())
            || layer_focus.with(|ids| !ids.is_empty())
    });
    let is_aiming = Memo::new(move |_| editor.pointer_zone_id.with(Option::is_some));
    let set_selected_zone_ids = editor.set_selected_zone_ids;
    let set_compound_depth = editor.set_compound_depth;
    let set_layout = editor.set_layout;
    let set_is_dirty = editor.set_is_dirty;
    let push_preview = editor.push_preview;
    let devices_ctx = expect_context::<DevicesContext>();
    let device_names = expect_context::<DeviceNames>();
    let zone_display_ctx =
        expect_context::<crate::components::layout_builder::LayoutZoneDisplayContext>();
    let drag_out = use_context::<CanvasDragOut>();

    let ws = expect_context::<WsContext>();
    let canvas_frame = Signal::derive(move || ws.canvas_frame.get());
    let preview_fps = Signal::derive(move || ws.preview_fps.get());
    let preview_target_fps = Signal::derive(move || ws.preview_target_fps.get());

    let canvas_slot_ref = NodeRef::<leptos::html::Div>::new();
    let viewport_ref = NodeRef::<leptos::html::Div>::new();
    // The slot is measured as an element, not on window resize: a dragged
    // splitter or a docked panel changes its shape with the window still.
    let UseElementSizeReturn {
        width: slot_width,
        height: slot_height,
    } = use_element_size(canvas_slot_ref);
    let canvas_slot_size = Signal::derive(move || (slot_width.get(), slot_height.get()));

    // Active drag/resize runtime, owned by the pressing pointer —
    // non-reactive, accessed by pointer handlers and the RAF scheduler.
    // Cleared on release or cancel. `LocalStorage` lets us store the
    // (non-Send) `web_sys` element cache while the `StoredValue` handle
    // itself stays `Copy + Send + Sync` so it can ride along inside reactive
    // `move ||` closures.
    let drag_runtime: StoredValue<PointerGesture<DragRuntime>, LocalStorage> =
        StoredValue::new_local(PointerGesture::new());
    let pending_pointer = StoredValue::new_local(None::<(i32, i32)>);

    // Read layout once before the frame's writes, rather than forcing a
    // layout read for every pointer event between animation frames.
    let sample_pointer = move || {
        let Some((x, y)) = pending_pointer.try_update_value(Option::take).flatten() else {
            return;
        };
        let Some(viewport) = viewport_ref.try_get_untracked().flatten() else {
            return;
        };
        if let Some(position) = pointer_to_normalized(&viewport, x, y) {
            drag_runtime.with_value(|gesture| {
                if let Some(runtime) = gesture.current() {
                    runtime.pending_mouse.set(Some(position));
                }
            });
        }
    };

    // Set when a drag or resize actually moved something, so the `click`
    // the browser synthesizes on release does not clear the selection.
    let swallow_next_click: StoredValue<bool, LocalStorage> = StoredValue::new_local(false);

    // Reactive flag exposing which zone (if any) is being interacted with.
    // Used purely to toggle a CSS class that disables zone transitions.
    let interacting_zone_id = RwSignal::new(None::<String>);
    // Boxes are under way: the caption, placed by the saved layout, waits.
    let moving = RwSignal::new(false);
    // The box a press meant while it took hold of the selection instead. A
    // release that never moved selects it after all.
    let deferred_click: StoredValue<Option<String>, LocalStorage> = StoredValue::new_local(None);

    // RAF-driven step. Reads `pending_mouse` from the runtime, runs the
    // geometry math on the running zone copy, paints affected elements
    // directly, and throttles preview pushes to the daemon.
    let scheduler: Rc<RefCell<Option<Scheduler>>> = Rc::new(RefCell::new(None));
    {
        let layout_signal = layout;
        let scheduler_inst = Scheduler::new(move |frame_info| {
            sample_pointer();
            let painted_change = drag_runtime
                .try_update_value(|gesture| gesture.current_mut().is_some_and(DragRuntime::step))
                .unwrap_or(false);
            if !painted_change {
                return;
            }
            if !moving.get_untracked() {
                moving.set(true);
            }

            // Throttle daemon preview pushes — 75 ms matches the existing
            // debounce we use outside of drags.
            let now_ms = frame_info.monotonic_ms;
            let should_push = drag_runtime
                .try_update_value(|gesture| {
                    let runtime = gesture.current_mut()?;
                    if now_ms - runtime.last_preview_push_ms.get() < PREVIEW_PUSH_INTERVAL_MS {
                        return None;
                    }
                    runtime.last_preview_push_ms.set(now_ms);
                    Some(runtime.current_zones.clone())
                })
                .flatten();
            // Build a layout snapshot with the in-flight zones overlaid on
            // the rest of the saved layout (canvas dims, sampling, etc.)
            // and push it to the daemon. This keeps the LED preview live
            // without touching the reactive layout signal.
            if let Some(zones) = should_push
                && let Some(mut snapshot) = layout_signal.with_untracked(Clone::clone)
            {
                snapshot.zones = zones;
                push_preview.run(snapshot);
            }
        });
        *scheduler.borrow_mut() = Some(scheduler_inst);
    }

    // Derive zone IDs sorted by display_order — only re-renders when zones are added/removed
    // or their stacking order changes, NOT when positions change during drag.
    let suppressed_zone_ids = Memo::new(move |_| {
        layout.with(|current| {
            current
                .as_ref()
                .map(layout_utils::suppressed_attachment_source_zone_ids)
                .unwrap_or_default()
        })
    });

    let zone_ids = Memo::new(move |_| {
        let suppressed = suppressed_zone_ids.get();
        layout.with(|current| {
            current
                .as_ref()
                .map(|l| {
                    let mut sorted: Vec<_> = l
                        .zones
                        .iter()
                        .filter(|zone| !suppressed.contains(&zone.id))
                        .enumerate()
                        .map(|(i, z)| (z.id.clone(), z.display_order, i))
                        .collect();
                    // Stable sort: by display_order, then by original vector position
                    sorted.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
                    sorted.into_iter().map(|(id, _, _)| id).collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

    // Base stacking order: the largest box sits lowest so a big fan or
    // matrix never blankets the small strips inside its footprint. Ties
    // keep display_order so the saved order still breaks equal areas.
    let stacking_rank: Memo<HashMap<String, usize>> = Memo::new(move |_| {
        layout
            .with(|current| current.as_ref().map(|l| stacking::rank_by_area(&l.zones)))
            .unwrap_or_default()
    });

    // The zone the pointer last pressed on. It stays on top of the rest of
    // its compound until the selection moves on, so a click on a member of
    // a dense device always reveals the box that was clicked.
    let primary_zone_id = editor.primary_zone_id;
    let press_stack = editor.press_stack;
    Effect::new(move |_| {
        let selected = selected_zone_ids.get();
        let stale = primary_zone_id
            .with_untracked(|primary| primary.as_ref().is_some_and(|id| !selected.contains(id)));
        if stale {
            primary_zone_id.set(None);
        }
        let elsewhere = press_stack.with_untracked(|stack| {
            !stack.is_empty() && !stack.iter().any(|id| selected.contains(id))
        });
        if elsewhere {
            press_stack.set(Vec::new());
        }
    });

    // The host rail mirrors the box under the pointer without changing
    // canvas stacking or focus dimming.
    let pointer_zone_id = editor.pointer_zone_id;

    // Display metadata for every box the canvas draws, resolved once per
    // layout or device change. Hover and selection reuse it across every
    // style and label binding, and its keys are the boxes a press can hit.
    let render_map: Memo<HashMap<String, ZoneRenderData>> = Memo::new(move |_| {
        let suppressed = suppressed_zone_ids.get();
        devices_ctx.devices_resource.with(|devices| {
            let devices = devices
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .map_or(&[][..], Vec::as_slice);
            zone_display_ctx
                .attachment_profiles
                .with(|attachment_profiles| {
                    layout.with(|current| {
                        current
                            .as_ref()
                            .map(|l| {
                                let aspect = layout_geometry::canvas_pixel_aspect(
                                    l.canvas_width,
                                    l.canvas_height,
                                );
                                l.zones
                                    .iter()
                                    .filter(|zone| !suppressed.contains(&zone.id))
                                    .map(|zone| {
                                        (
                                            zone.id.clone(),
                                            zone_render_data(
                                                zone,
                                                aspect,
                                                device_names
                                                    .find(&zone.device_id, devices)
                                                    .as_deref(),
                                                devices,
                                                attachment_profiles,
                                            ),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                })
        })
    });

    let UseElementSizeReturn {
        width: viewport_width,
        height: viewport_height,
    } = use_element_size(viewport_ref);
    let viewport_px = Memo::new(move |_| {
        #[allow(clippy::cast_possible_truncation, reason = "viewport pixels")]
        let size = (viewport_width.get() as f32, viewport_height.get() as f32);
        size
    });

    // The boxes that show their names at rest, measured on the viewport as
    // drawn. None do on a layout too dense for most of them to.
    let named_at_rest: Memo<HashSet<String>> = Memo::new(move |_| {
        let (width, height) = viewport_px.get();
        if width <= 0.0 || height <= 0.0 {
            return HashSet::new();
        }
        let hidden = hidden_zones.get();
        let boxes: Vec<LabelBox> = stacking_rank.with(|ranks| {
            render_map.with(|drawn| {
                layout.with(|current| {
                    current
                        .iter()
                        .flat_map(|l| &l.zones)
                        .filter(|zone| !hidden.contains(&zone.id))
                        .filter_map(|zone| {
                            let data = drawn.get(&zone.id)?;
                            // Measured in units of the viewport height, then scaled up.
                            let hit = HitBox::from_output(zone, width / height, 0);
                            Some(LabelBox {
                                id: zone.id.clone(),
                                center: (hit.center.0 * height, hit.center.1 * height),
                                size: (hit.half.0 * 2.0 * height, hit.half.1 * 2.0 * height),
                                rotation: zone.rotation,
                                name_chars: data.name.chars().count(),
                                z: ranks.get(&zone.id).copied().unwrap_or(0),
                            })
                        })
                        .collect()
                })
            })
        });
        let mut clear = labels::clear_labels(&boxes);
        // A screen's picture leaves no room for a name on top of it.
        screen_tiles.with(|tiles| clear.retain(|id| !tiles.contains_key(id)));
        if labels::names_at_rest(clear.len(), boxes.len()) {
            clear
        } else {
            HashSet::new()
        }
    });

    // What a click on the box under the pointer would take along with it.
    let pointer_group: Memo<HashSet<String>> = Memo::new(move |_| {
        let Some(under) = pointer_zone_id.get() else {
            return HashSet::new();
        };
        let depth = compound_depth.get();
        layout.with(|current| {
            current
                .as_ref()
                .map(|l| compound_selection::resolve_click(l, &under, &depth))
                .unwrap_or_default()
        })
    });

    // How many boxes of each device are selected.
    let selected_per_device: Memo<HashMap<String, usize>> = Memo::new(move |_| {
        render_map.with(|drawn| {
            selected_zone_ids.with(|ids| {
                let mut counts = HashMap::new();
                for data in ids.iter().filter_map(|id| drawn.get(id)) {
                    *counts.entry(data.device_id.clone()).or_insert(0) += 1;
                }
                counts
            })
        })
    });

    // The one caption: what the pointer is on, else what the page points
    // at, else what is selected. Boxes that already show their names need
    // none.
    let caption: Memo<Option<Caption>> = Memo::new(move |_| {
        if moving.get() {
            return None;
        }
        let (width, height) = viewport_px.get();
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let pointed = hovered_zone_ids.get();
        let named: HashSet<String> = if let Some(under) = pointer_zone_id.get() {
            HashSet::from([under])
        } else if !pointed.is_empty() {
            pointed
        } else if pick_mode.get() {
            return None;
        } else if layer_focus.with(|ids| !ids.is_empty()) {
            layer_focus.get()
        } else {
            selected_zone_ids.get()
        };
        let hidden = hidden_zones.get();
        let (bounds, text) = render_map.with(|drawn| {
            let boxes: Vec<(&String, &ZoneRenderData)> = named
                .iter()
                .filter(|id| !hidden.contains(*id))
                .filter_map(|id| drawn.get_key_value(id))
                .collect();
            let (_, first) = boxes.first()?;
            if named_at_rest.with(|shown| boxes.iter().all(|(id, _)| shown.contains(*id))) {
                return None;
            }
            let text = if boxes.len() == 1 {
                first.caption.clone()
            } else {
                let one_device = boxes
                    .iter()
                    .all(|(_, data)| data.device_id == first.device_id);
                let device_name = one_device.then_some(()).and_then(|()| {
                    devices_ctx.devices_resource.with(|devices| {
                        let devices = devices.as_ref()?.as_ref().ok()?;
                        device_names.find(&first.device_id, devices)
                    })
                });
                labels::group_caption(device_name.as_deref(), boxes.len())
            };
            let bounds =
                labels::union_bounds(boxes.iter().map(|(_, data)| (data.center, data.reach)))?;
            Some((bounds, text))
        })?;
        let (center, reach) = bounds;
        let position = labels::caption_center(
            (center.0 * height, center.1 * height),
            (reach.0 * height, reach.1 * height),
            text.chars().count(),
            (width, height),
        );
        Some(Caption { text, position })
    });

    // Every drawn box under `point`, smallest first, whichever element
    // caught the press.
    let boxes_under = move |point: NormalizedPosition| -> Vec<String> {
        let selected = selected_zone_ids.get_untracked();
        let primary = primary_zone_id.get_untracked();
        let hidden = hidden_zones.get_untracked();
        stacking_rank.with_untracked(|ranks| {
            render_map.with_untracked(|drawn| {
                layout.with_untracked(|current| {
                    let Some(l) = current.as_ref() else {
                        return Vec::new();
                    };
                    let aspect =
                        layout_geometry::canvas_pixel_aspect(l.canvas_width, l.canvas_height);
                    let boxes: Vec<HitBox> = l
                        .zones
                        .iter()
                        .filter(|zone| drawn.contains_key(&zone.id) && !hidden.contains(&zone.id))
                        .map(|zone| {
                            let order = paint_order(&zone.id, &selected, primary.as_deref(), ranks);
                            HitBox::from_output(zone, aspect, order)
                        })
                        .collect();
                    picking::hit_stack(&boxes, (point.x * aspect, point.y))
                })
            })
        })
    };

    // Select what a plain click on `target` means at the depth the canvas
    // is at. A click outside the device it is inside steps back out.
    let select_box = move |target: &str| {
        let depth = compound_depth.get_untracked();
        let Some((ids, outside)) = layout.with_untracked(|current| {
            let l = current.as_ref()?;
            let ids = compound_selection::resolve_click(l, target, &depth);
            let outside = match &depth {
                CompoundDepth::Device { device_id } | CompoundDepth::Slot { device_id, .. } => l
                    .zones
                    .iter()
                    .find(|zone| zone.id == target)
                    .is_some_and(|zone| zone.device_id != *device_id),
                CompoundDepth::Root => false,
            };
            Some((ids, outside))
        }) else {
            return;
        };
        if outside {
            set_compound_depth.set(CompoundDepth::Root);
        }
        primary_zone_id.set(Some(target.to_owned()));
        set_selected_zone_ids.set(ids);
    };

    // One step back out: from a component slot to its device, from inside
    // a device to the whole of it, then to nothing.
    let step_out = move || {
        let device_id = match compound_depth.get_untracked() {
            CompoundDepth::Slot { device_id, .. } => {
                set_compound_depth.set(CompoundDepth::Device {
                    device_id: device_id.clone(),
                });
                device_id
            }
            CompoundDepth::Device { device_id } => {
                set_compound_depth.set(CompoundDepth::Root);
                device_id
            }
            CompoundDepth::Root => {
                set_selected_zone_ids.set(HashSet::new());
                return;
            }
        };
        layout.with_untracked(|l| {
            if let Some(l) = l.as_ref() {
                set_selected_zone_ids.set(compound_selection::device_compound_ids(l, &device_id));
            }
        });
    };

    let layout_ratio = Signal::derive(move || {
        layout
            .with(|current| {
                current.as_ref().map(|layout| {
                    f64::from(layout.canvas_width.max(1)) / f64::from(layout.canvas_height.max(1))
                })
            })
            .unwrap_or_else(|| {
                let (w, h) = render_canvas::DEFAULT_RENDER_CANVAS;
                f64::from(w) / f64::from(h)
            })
    });
    // A press on a box hands the canvas keyboard focus, which would ring it
    // as if someone had tabbed there. The ring waits for a key.
    let pressed_into_focus = RwSignal::new(false);
    let viewport_style = Signal::derive(move || {
        let ratio = layout_ratio.get();
        let (slot_width, slot_height) = canvas_slot_size.get();

        if slot_width > 0.0 && slot_height > 0.0 && slot_width / slot_height > ratio {
            format!(
                "height: 100%; width: auto; max-width: 100%; max-height: 100%; aspect-ratio: {ratio};"
            )
        } else {
            format!(
                "width: 100%; height: auto; max-width: 100%; max-height: 100%; aspect-ratio: {ratio};"
            )
        }
    });
    let preview_aspect_ratio = Signal::derive(move || {
        layout.with(|current| {
            current
                .as_ref()
                .map(|layout| {
                    render_canvas::aspect_ratio_css((layout.canvas_width, layout.canvas_height))
                })
                .unwrap_or_else(|| {
                    render_canvas::aspect_ratio_css(render_canvas::DEFAULT_RENDER_CANVAS)
                })
        })
    });

    let has_zones = Signal::derive(move || !zone_ids.get().is_empty());

    // Settle an interaction the gesture has already handed back. A commit
    // writes the in-flight zones to the layout signal; a cancel repaints the
    // press-time geometry and leaves the layout and history untouched.
    let finish_interaction = move |outcome: GestureEnd, mut runtime: DragRuntime| {
        interacting_zone_id.set(None);
        moving.set(false);
        let deferred = deferred_click.try_update_value(Option::take).flatten();

        if outcome == GestureEnd::Cancel {
            pending_pointer.set_value(None);
            let moved = runtime.moved.get();
            runtime.revert();
            set_layout.finish_interaction();
            // In-flight geometry may already have reached the daemon's live
            // preview; hand it the saved layout again.
            if moved && let Some(snapshot) = layout.get_untracked() {
                push_preview.run(snapshot);
            }
            return;
        }

        // A release can arrive before the scheduled frame. Commit the
        // latest pointer, including short drags completed in one frame.
        runtime.step();

        if !runtime.moved.get() {
            // No actual movement happened — discard without touching
            // the signal or history stack.
            set_layout.finish_interaction();
            if let Some(target) = deferred {
                select_box(&target);
            }
            return;
        }

        // Apply size normalization (strip aspect / circle squaring)
        // once at release. Doing this mid-drag would fight the pointer.
        let aspect = layout.with_untracked(|current| {
            current.as_ref().map_or(1.0, |l| {
                layout_geometry::canvas_pixel_aspect(l.canvas_width, l.canvas_height)
            })
        });
        // Only boxes the gesture resized: normalizing is not always a fixed
        // point, and a box whose size did not change must not read as a
        // resize.
        for zone in &mut runtime.current_zones {
            let resized = runtime
                .base_zones
                .iter()
                .find(|base| base.id == zone.id)
                .is_none_or(|base| base.size != zone.size);
            if resized {
                zone.size = layout_geometry::normalize_zone_size_for_editor(
                    zone.size,
                    &zone.topology,
                    zone.shape.as_ref(),
                    aspect,
                );
            }
        }
        // Only what the gesture changed lands, over the editor as it is now:
        // another client's move that arrived mid-drag is not put back.
        let gestured = std::mem::take(&mut runtime.current_zones);
        let merged = layout.with_untracked(|current| {
            current.as_ref().map(|current| {
                crate::components::layout_builder::gesture::merge_gesture(
                    &current.zones,
                    &runtime.base_zones,
                    &gestured,
                )
            })
        });
        let committed = merged.is_some_and(|merged| set_layout.commit_zones(merged));
        set_layout.finish_interaction();
        swallow_next_click.set_value(true);
        if committed {
            // The provider's layout-change effect pushes the committed
            // (normalized) zones to the daemon from here.
            set_is_dirty.set(true);
        }
    };

    // End the interaction `ev`'s pointer owns, if any. A release first
    // folds its own position in, so the commit lands where the pointer let
    // go even when no frame ran since the last move.
    let end_interaction = move |ev: &web_sys::PointerEvent, how: PointerEnd| {
        let pointer_id = ev.pointer_id();
        if how == PointerEnd::Up && drag_runtime.with_value(|g| g.state(pointer_id).is_some()) {
            pending_pointer.set_value(Some((ev.client_x(), ev.client_y())));
            sample_pointer();
        }
        let ended = drag_runtime
            .try_update_value(|g| g.end(pointer_id, how))
            .flatten();
        let Some((mut outcome, runtime)) = ended else {
            return;
        };
        if let Some(out) = drag_out
            && let Some(ids) = runtime.dragged_ids()
        {
            let taken = outcome == GestureEnd::Commit
                && out
                    .release
                    .run((f64::from(ev.client_x()), f64::from(ev.client_y()), ids));
            if taken {
                outcome = GestureEnd::Cancel;
            } else if outcome == GestureEnd::Cancel {
                out.cancel.run(());
            }
        }
        finish_interaction(outcome, runtime);
    };

    // Claim the interaction for a press, or report that another pointer
    // owns it. A stale interaction whose release never arrived is rolled
    // back first.
    let claim_interaction = move |pointer_id: i32| -> bool {
        let press = drag_runtime
            .try_update_value(|g| {
                g.press(pointer_id, |owner, runtime| {
                    holds_capture(Some(&runtime.capture), owner)
                })
            })
            .unwrap_or(Press::Busy);
        match press {
            Press::Busy => false,
            Press::Stale(stale) => {
                finish_interaction(GestureEnd::Cancel, stale);
                true
            }
            Press::Ready => true,
        }
    };

    // A box or handle can leave the DOM mid-drag: Escape clears the
    // selection and with it the resize handles, and a layout update from
    // another client can drop a box. A detached element's lost capture goes to the
    // document, never the slot, so a window listener cancels the drag.
    let detached_capture_loss = window_event_listener(ev::lostpointercapture, move |ev| {
        end_interaction(&ev, PointerEnd::LostCapture);
    });

    // A canvas torn down mid-drag (route change, Stage switch) never sees
    // its release. Close the history bracket it opened so undo comes back,
    // and put the saved layout back on the daemon's live preview.
    on_cleanup(move || {
        detached_capture_loss.remove();
        let Some(runtime) = drag_runtime
            .try_update_value(PointerGesture::abandon)
            .flatten()
        else {
            return;
        };
        if let Some(out) = drag_out {
            out.cancel.try_run(());
        }
        set_layout.abandon_interaction();
        if runtime.moved.get()
            && let Some(snapshot) = layout.try_get_untracked().flatten()
        {
            push_preview.run(snapshot);
        }
    });

    let scheduler_for_move = Rc::clone(&scheduler);

    view! {
        <div
            node_ref=canvas_slot_ref
            class="relative w-full h-full overflow-hidden"
            style="background: var(--color-surface-base)"
            on:pointerdown=move |_| swallow_next_click.set_value(false)
            // A box or handle captures the pressing pointer, so these see
            // the interaction's moves and its end bubble up from it.
            on:pointerup=move |ev| end_interaction(&ev, PointerEnd::Up)
            on:pointercancel=move |ev| end_interaction(&ev, PointerEnd::Cancel)
            on:lostpointercapture=move |ev| end_interaction(&ev, PointerEnd::LostCapture)
            on:pointermove=move |ev| {
                // Lightweight hot path: stash the latest pointer position
                // and ask the RAF scheduler for a frame. All the real work
                // happens in the scheduler callback at most once per frame,
                // so 120-Hz pointer storms collapse to ~60-Hz updates.
                if drag_runtime.with_value(|g| g.press_released(ev.pointer_id(), ev.buttons())) {
                    end_interaction(&ev, PointerEnd::Up);
                    return;
                }
                let owns = drag_runtime.with_value(|g| g.state(ev.pointer_id()).is_some());
                if !owns {
                    return;
                }
                if let Some(out) = drag_out
                    && let Some(ids) = drag_runtime.with_value(|g| {
                        g.state(ev.pointer_id()).and_then(DragRuntime::dragged_ids)
                    })
                {
                    out.hover.run((f64::from(ev.client_x()), f64::from(ev.client_y()), ids));
                }
                pending_pointer.set_value(Some((ev.client_x(), ev.client_y())));
                if let Some(scheduler) = scheduler_for_move.borrow().as_ref() {
                    scheduler.schedule();
                }
            }
        >
            // Dot grid background pattern
            <div
                class="absolute inset-0 pointer-events-none opacity-[0.06]"
                style="background-image: radial-gradient(circle, var(--color-text-tertiary) 1px, transparent 1px); background-size: 20px 20px;"
            />

            <div class="absolute inset-0 flex items-center justify-center p-2 overflow-hidden">
                <div
                    class="relative rounded-lg overflow-hidden bg-black"
                    data-studio-canvas=""
                    node_ref=viewport_ref
                    style=move || {
                        let ring = if pressed_into_focus.get() { " box-shadow: none;" } else { "" };
                        format!("{}{ring}", viewport_style.get())
                    }
                    on:blur=move |_| pressed_into_focus.set(false)
                    on:click=move |_| {
                        // The browser dispatches `click` on the common ancestor of
                        // the press and release targets, so a drag released off
                        // its box lands here; that is not a request to deselect.
                        if swallow_next_click.try_update_value(|flag| std::mem::replace(flag, false)).unwrap_or(false) {
                            return;
                        }
                        set_selected_zone_ids.set(HashSet::new());
                        set_compound_depth.set(CompoundDepth::Root);
                    }
                    on:keydown=move |ev| {
                        // A modifier held for the next click is still the
                        // pointer's turn.
                        if !matches!(ev.key().as_str(), "Shift" | "Alt" | "Control" | "Meta") {
                            pressed_into_focus.set(false);
                        }
                        if ev.key() == "Escape" {
                            step_out();
                        }
                    }
                    tabindex="0"
                >
                    // Live effect canvas background
                    <div class="absolute inset-0 pointer-events-none">
                        <CanvasPreview
                            frame=canvas_frame
                            fps=preview_fps
                            fps_target=preview_target_fps
                            show_fps=false
                            coordinate_aspect=preview_aspect_ratio
                            main_canvas=true
                        />
                    </div>

                    // Subtle border around the viewport
                    <div class="absolute inset-0 rounded-lg border border-edge-subtle/30 pointer-events-none" />

                    // Zone overlays — keyed on zone IDs sorted by display_order
                    <For
                        each=move || zone_ids.get()
                        key=|id| id.clone()
                        children=move |zone_id| {
                            let zid = zone_id.clone();
                            let zid_select = zone_id.clone();
                            let zid_dblclick = zone_id.clone();

                            let zone_style = Memo::new({
                                let zid = zid.clone();
                                move |_| render_map.with(|map| map.get(&zid).cloned())
                            });

                            let is_selected = {
                                let zid = zid.clone();
                                Memo::new(move |_| selected_zone_ids.with(|ids| ids.contains(&zid)))
                            };

                            let is_hovered = {
                                let zid = zid.clone();
                                Memo::new(move |_| hovered_zone_ids.with(|ids| ids.contains(&zid)))
                            };

                            let is_hidden = {
                                let zid = zid.clone();
                                Memo::new(move |_| hidden_zones.with(|ids| ids.contains(&zid)))
                            };

                            // A layer points at this box: a row or a checklist
                            // entry under the pointer, or a pick that holds it.
                            let is_accented = {
                                let zid = zid.clone();
                                Memo::new(move |_| {
                                    picking.with(|picked| match picked {
                                        Some(picked) => picked.contains(&zid),
                                        None => layer_focus.with(|ids| ids.contains(&zid)),
                                    })
                                })
                            };
                            let is_blocked = {
                                let zid = zid.clone();
                                Memo::new(move |_| {
                                    pick_mode.get() && pick_blocked.with(|ids| ids.contains(&zid))
                                })
                            };

                            let is_interacting = {
                                let zid = zid.clone();
                                Memo::new(move |_| interacting_zone_id.with(|active| {
                                    active.as_deref() == Some(&zid)
                                }))
                            };

                            let is_primary = {
                                let zid = zid.clone();
                                Memo::new(move |_| primary_zone_id.with(|primary| {
                                    primary.as_deref() == Some(&zid)
                                }))
                            };

                            let stacking_z = {
                                let zid = zid.clone();
                                Memo::new(move |_| {
                                    let rank = stacking_rank.with(|ranks| ranks.get(&zid).copied().unwrap_or(0));
                                    stacking::z_index(stacking::Tier {
                                        primary: is_primary.get(),
                                        lifted: is_selected.get(),
                                    }, rank)
                                })
                            };
                            // A screen's box carries the panel's live picture.
                            let tile = {
                                let zid = zid.clone();
                                Memo::new(move |_| {
                                    screen_tiles.with(|tiles| tiles.get(&zid).cloned())
                                })
                            };
                            let is_named = {
                                let zid = zid.clone();
                                Memo::new(move |_| named_at_rest.with(|ids| ids.contains(&zid)))
                            };
                            let look = {
                                let zid = zid.clone();
                                Memo::new(move |_| {
                                    if is_accented.get() {
                                        BoxLook::Accented
                                    } else if is_selected.get() && !pick_mode.get() {
                                        // A pick has the canvas to itself: the
                                        // selection stays, but does not draw over
                                        // what is being picked.
                                        BoxLook::Selected
                                    } else if is_hovered.get()
                                        || pointer_zone_id.with(|under| under.as_deref() == Some(&zid))
                                    {
                                        BoxLook::Pointed
                                    } else if pointer_group.with(|group| group.contains(&zid)) {
                                        BoxLook::Alongside
                                    } else {
                                        BoxLook::Rest
                                    }
                                })
                            };
                            let has_handles = Memo::new(move |_| {
                                if !is_selected.get() || pick_mode.get() {
                                    return false;
                                }
                                let siblings = zone_style.with(|data| {
                                    let device_id = &data.as_ref()?.device_id;
                                    selected_per_device.with(|counts| counts.get(device_id).copied())
                                });
                                picking::wears_handles(
                                    is_primary.get(),
                                    siblings.unwrap_or(1).saturating_sub(1),
                                )
                            });
                            let zid_enter = zid.clone();
                            let zid_leave = zid.clone();
                            let zid_style = zid.clone();

                            view! {
                                <div
                                    data-zone-id=zid.clone()
                                    data-picked=move || is_accented.get().to_string()
                                    class=move || if is_interacting.get() {
                                        "absolute rounded-md cursor-move touch-none"
                                    } else if pick_mode.get() {
                                        "absolute rounded-md cursor-pointer touch-none transition-[border-color,background-color,opacity] duration-150"
                                    } else {
                                        "absolute rounded-md cursor-move touch-none transition-[border-color,background-color,opacity] duration-150"
                                    }
                                    style=move || {
                                        let Some(zd) = zone_style.get() else {
                                            return "display: none".to_string();
                                        };
                                        // Hover can restyle a compound member between drag
                                        // frames. Keep the runtime's position until release
                                        // transfers ownership back to the layout signal.
                                        let position_style = drag_runtime.with_value(|gesture| {
                                            let runtime = gesture.current()?;
                                            if !runtime.elements.contains_key(&zid_style) {
                                                return None;
                                            }
                                            runtime.current_zones.iter()
                                                .find(|zone| zone.id == zid_style)
                                                .map(zone_position_style)
                                        }).unwrap_or(zd.position_style);
                                        let look = look.get();
                                        // A panel drawn as a polygon is its own
                                        // outline; the box around it is not there.
                                        let frame = if zd.polygon_points.is_some() {
                                            "border: none; pointer-events: none"
                                        } else {
                                            look.frame_style()
                                        };
                                        let visibility = if is_hidden.get() {
                                            "opacity: 0.08; pointer-events: none"
                                        } else if is_blocked.get() {
                                            // Not for picking: out of the way, and it
                                            // lets a click through to nothing.
                                            "opacity: 0.16; pointer-events: none"
                                        } else if look == BoxLook::Rest && !pick_mode.get() && has_focus.get() {
                                            // Not what the focus is on. A live
                                            // picture is brighter than an outline,
                                            // so it keeps more of itself.
                                            if tile.with(Option::is_some) { "opacity: 0.5" } else { "opacity: 0.4" }
                                        } else if look == BoxLook::Rest && !pick_mode.get() && is_aiming.get() && tile.with(Option::is_none) {
                                            "opacity: 0.7"
                                        } else {
                                            "opacity: 1"
                                        };
                                        format!(
                                            "{position_style}; {frame}; {}; z-index: {}; {visibility}",
                                            zone_shape_style(&zd.shape),
                                            stacking_z.get(),
                                        )
                                    }
                                    // Moves, not `mouseenter`: a menu closing over a
                                    // still pointer enters the box beneath it, and
                                    // nobody pointed at that.
                                    on:mousemove=move |_| {
                                        if pointer_zone_id.with_untracked(|under| under.as_deref() != Some(zid_enter.as_str())) {
                                            pointer_zone_id.set(Some(zid_enter.clone()));
                                        }
                                    }
                                    on:mouseleave=move |_| {
                                        if pointer_zone_id.with_untracked(|under| under.as_deref() == Some(zid_leave.as_str())) {
                                            pointer_zone_id.set(None);
                                        }
                                    }
                                    on:pointerdown=move |ev| {
                                        ev.stop_propagation();
                                        suppress_press_defaults(&ev);
                                        // A second finger landing mid-drag is ignored outright,
                                        // selection included.
                                        if !claim_interaction(ev.pointer_id()) {
                                            return;
                                        }
                                        swallow_next_click.set_value(false);

                                        // A cancelled mouse press also stops the browser moving
                                        // focus, and a tap leaves it wherever the tap lands; hand
                                        // it to the viewport before any early return so Escape
                                        // works after shift-clicks too.
                                        let Some(viewport) = viewport_ref.try_get_untracked().flatten() else {
                                            return;
                                        };
                                        let viewport_el: web_sys::HtmlElement = (*viewport).clone();
                                        pressed_into_focus.set(true);
                                        let _ = viewport_el.focus();
                                        let mouse_norm = pointer_to_normalized(
                                            &viewport_el,
                                            ev.client_x(),
                                            ev.client_y(),
                                        );

                                        let depth = compound_depth.get_untracked();
                                        let stack = mouse_norm.map(boxes_under).unwrap_or_default();
                                        let primary = primary_zone_id.get_untracked();
                                        let clicked = layout
                                            .with_untracked(|l| {
                                                let l = l.as_ref()?;
                                                picking::pick_hit(&stack, primary.as_deref(), ev.alt_key(), |id| {
                                                    compound_selection::resolve_click(l, id, &depth)
                                                })
                                            })
                                            .unwrap_or_else(|| zid_select.clone());

                                        // A pick toggles what a click here would select,
                                        // a whole device or the one output its depth
                                        // reaches, and neither selects nor drags.
                                        if picking.with_untracked(Option::is_some) {
                                            let ids = layout.with_untracked(|l| {
                                                l.as_ref().map(|l| compound_selection::resolve_click(l, &clicked, &depth))
                                            }).unwrap_or_default();
                                            let blocked = pick_blocked.get_untracked();
                                            let ids: Vec<String> = ids
                                                .into_iter()
                                                .filter(|id| !blocked.contains(id))
                                                .collect();
                                            if !ids.is_empty() {
                                                picking.update(|picked| {
                                                    let Some(picked) = picked else {
                                                        return;
                                                    };
                                                    if ids.iter().all(|id| picked.contains(id)) {
                                                        for id in &ids {
                                                            picked.remove(id);
                                                        }
                                                    } else {
                                                        picked.extend(ids);
                                                    }
                                                });
                                            }
                                            return;
                                        }
                                        // The pile under this press, whichever way it
                                        // changes the selection.
                                        press_stack.set(stack.clone());
                                        if ev.shift_key() {
                                            // Shift+click: toggle compound in/out of selection (no
                                            // drag). Adding from another device keeps the depth you
                                            // are at; only a plain click on it steps out.
                                            let ids = layout.with_untracked(|l| {
                                                l.as_ref().map(|l| compound_selection::resolve_click(l, &clicked, &depth))
                                            }).unwrap_or_default();
                                            let mut current = selected_zone_ids.get_untracked();
                                            for id in ids {
                                                if !current.remove(&id) {
                                                    current.insert(id);
                                                }
                                            }
                                            primary_zone_id.set(Some(clicked));
                                            set_selected_zone_ids.set(current);
                                            return; // Don't start drag on shift+click
                                        }

                                        // A press inside the selection takes hold of it,
                                        // whatever smaller box lies over it, and only a
                                        // release that never moved picks the smaller one.
                                        let held = if ev.alt_key() {
                                            None
                                        } else {
                                            selected_zone_ids.with_untracked(|selected| {
                                                picking::held_hit(&stack, selected, primary.as_deref())
                                            })
                                        };
                                        let target = match held {
                                            Some(held) => {
                                                primary_zone_id.set(Some(held.clone()));
                                                deferred_click.set_value(Some(clicked));
                                                held
                                            }
                                            None => {
                                                deferred_click.set_value(None);
                                                select_box(&clicked);
                                                clicked
                                            }
                                        };

                                        let Some(mouse_norm) = mouse_norm else {
                                            return;
                                        };
                                        // Capture on the pressed box itself, never an ancestor:
                                        // browsers retarget click and dblclick to the capture
                                        // target, and the box's own handlers must keep them.
                                        let Some(capture) = listener_element(&ev) else {
                                            return;
                                        };

                                        // Snapshot the layout once and capture every zone we need
                                        // so the drag can run entirely against an in-flight copy.
                                        let Some(snapshot) = layout.get_untracked() else {
                                            return;
                                        };
                                        let primary_zone_id = target.clone();
                                        let Some(primary_zone) = snapshot
                                            .zones
                                            .iter()
                                            .find(|z| z.id == primary_zone_id)
                                        else {
                                            return;
                                        };
                                        let zx = primary_zone.position.x;
                                        let zy = primary_zone.position.y;

                                        let dragged_ids = selected_zone_ids.get_untracked();
                                        let initial_positions: Vec<(String, NormalizedPosition)> = snapshot
                                            .zones
                                            .iter()
                                            .filter(|z| dragged_ids.contains(&z.id))
                                            .map(|z| (z.id.clone(), z.position))
                                            .collect();

                                        let elements = collect_zone_elements(
                                            &viewport_el,
                                            initial_positions.iter().map(|(id, _)| id.clone()),
                                        );

                                        set_layout.begin_interaction();
                                        interacting_zone_id.set(Some(target));

                                        capture_pointer(&capture, &ev);
                                        let runtime = DragRuntime {
                                            kind: InteractionKind::Drag {
                                                primary_zone_id,
                                                offset_x: mouse_norm.x - zx,
                                                offset_y: mouse_norm.y - zy,
                                                initial_positions,
                                            },
                                            capture,
                                            canvas: (snapshot.canvas_width, snapshot.canvas_height),
                                            base_zones: snapshot.zones.clone(),
                                            current_zones: snapshot.zones,
                                            elements,
                                            pending_mouse: Cell::new(None),
                                            moved: Cell::new(false),
                                            last_preview_push_ms: Cell::new(0.0),
                                        };
                                        let pointer_id = ev.pointer_id();
                                        let button = ev.button();
                                        drag_runtime.update_value(|g| g.start(pointer_id, button, runtime));
                                    }
                                    on:dblclick=move |ev| {
                                        ev.stop_propagation();
                                        let depth = compound_depth.get_untracked();
                                        // The presses before it already resolved which box this means.
                                        let target = primary_zone_id
                                            .get_untracked()
                                            .unwrap_or_else(|| zid_dblclick.clone());
                                        layout.with_untracked(|l| {
                                            let Some(l) = l.as_ref() else { return; };
                                            let Some(zone) = l.zones.iter().find(|z| z.id == target) else { return; };
                                            match &depth {
                                                CompoundDepth::Root => {
                                                    // Enter device
                                                    let device_id = zone.device_id.clone();
                                                    set_compound_depth.set(CompoundDepth::Device { device_id: device_id.clone() });
                                                    // Select the clicked zone's slot compound or individual zone
                                                    let inner_depth = CompoundDepth::Device { device_id };
                                                    set_selected_zone_ids.set(compound_selection::resolve_click(l, &target, &inner_depth));
                                                }
                                                CompoundDepth::Device { device_id } => {
                                                    if zone.device_id != *device_id {
                                                        // Different device — enter that device instead
                                                        let new_did = zone.device_id.clone();
                                                        set_compound_depth.set(CompoundDepth::Device { device_id: new_did.clone() });
                                                        let inner = CompoundDepth::Device { device_id: new_did };
                                                        set_selected_zone_ids.set(compound_selection::resolve_click(l, &target, &inner));
                                                    } else if let Some(slot_id) = zone.attachment.as_ref().map(|a| a.slot_id.clone()) {
                                                        // Enter slot
                                                        set_compound_depth.set(CompoundDepth::Slot {
                                                            device_id: device_id.clone(),
                                                            slot_id,
                                                        });
                                                        set_selected_zone_ids.set(HashSet::from([target.clone()]));
                                                    }
                                                    // No attachment → already at individual level, no-op
                                                }
                                                CompoundDepth::Slot { device_id, .. } => {
                                                    if zone.device_id != *device_id {
                                                        // Different device — enter that device
                                                        let new_did = zone.device_id.clone();
                                                        set_compound_depth.set(CompoundDepth::Device { device_id: new_did.clone() });
                                                        let inner = CompoundDepth::Device { device_id: new_did };
                                                        set_selected_zone_ids.set(compound_selection::resolve_click(l, &target, &inner));
                                                    }
                                                    // Same device, same/different slot — already at deepest level
                                                }
                                            }
                                        });
                                    }
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        // The release landed on the box, so the viewport never
                                        // sees this click; disarm here or the next empty-canvas
                                        // click would be eaten.
                                        swallow_next_click.set_value(false);
                                    }
                                >
                                    {move || tile.get().map(|tile| view! { <ScreenTileView tile=tile /> })}
                                    {move || zone_style.get().and_then(|zd| zd.polygon_points.map(|points| {
                                        view! {
                                            <svg
                                                class="absolute inset-0 h-full w-full overflow-visible pointer-events-none"
                                                viewBox="0 0 1 1"
                                                preserveAspectRatio="none"
                                                aria-hidden="true"
                                            >
                                                <polygon
                                                    data-panel-outline="true"
                                                    points=points
                                                    vector-effect="non-scaling-stroke"
                                                    stroke-linejoin="round"
                                                    style=move || if is_hidden.get() { "pointer-events: none" } else { "pointer-events: all" }
                                                    stroke=move || look.get().line()
                                                    stroke-width=move || look.get().line_width()
                                                    fill=move || look.get().fill()
                                                />
                                            </svg>
                                        }
                                    }))}
                                    {move || zone_style.with(|zd| zd.as_ref().is_some_and(|zd| is_ring(&zd.shape))).then(|| view! {
                                        <div class="absolute inset-[20%] rounded-full border border-white/20 pointer-events-none" />
                                    })}

                                    // Resize handles, counter to the box's rotation in
                                    // cursor only. A box too small to hold them wears
                                    // them outside, so its middle is still there to drag.
                                    {
                                        let zid_resize = zid.clone();
                                        move || has_handles.get().then(|| HANDLES.map(|(handle, vertical, horizontal)| {
                                            let zone_id = zid_resize.clone();
                                            let start_resize = move |ev: web_sys::PointerEvent| {
                                                ev.stop_propagation();
                                                suppress_press_defaults(&ev);
                                                if !claim_interaction(ev.pointer_id()) {
                                                    return;
                                                }
                                                let Some(viewport) = viewport_ref.try_get_untracked().flatten() else {
                                                    return;
                                                };
                                                let viewport_el: web_sys::HtmlElement =
                                                    (*viewport).clone();
                                                let Some(mouse_norm) = pointer_to_normalized(
                                                    &viewport_el,
                                                    ev.client_x(),
                                                    ev.client_y(),
                                                ) else {
                                                    return;
                                                };
                                                let Some(capture) = listener_element(&ev) else {
                                                    return;
                                                };
                                                let Some(snapshot) = layout.get_untracked() else {
                                                    return;
                                                };
                                                let zone_id = zone_id.clone();
                                                let Some(zone) = snapshot.zones.iter().find(|z| z.id == zone_id) else {
                                                    return;
                                                };
                                                let start_center = zone.position;
                                                let start_size = zone.size;
                                                let rotation = zone.rotation;

                                                set_selected_zone_ids.set(HashSet::from([zone_id.clone()]));
                                                set_layout.begin_interaction();
                                                interacting_zone_id.set(Some(zone_id.clone()));

                                                let elements = collect_zone_elements(
                                                    &viewport_el,
                                                    std::iter::once(zone_id.clone()),
                                                );

                                                capture_pointer(&capture, &ev);
                                                let runtime = DragRuntime {
                                                    kind: InteractionKind::Resize {
                                                        zone_id,
                                                        handle,
                                                        start_mouse: mouse_norm,
                                                        start_center,
                                                        start_size,
                                                        rotation,
                                                        keep_aspect_ratio: keep_aspect_ratio.get_untracked(),
                                                    },
                                                    capture,
                                                    canvas: (snapshot.canvas_width, snapshot.canvas_height),
                                                    base_zones: snapshot.zones.clone(),
                                                    current_zones: snapshot.zones,
                                                    elements,
                                                    pending_mouse: Cell::new(None),
                                                    moved: Cell::new(false),
                                                    last_preview_push_ms: Cell::new(0.0),
                                                };
                                                let pointer_id = ev.pointer_id();
                                                let button = ev.button();
                                                drag_runtime.update_value(|g| g.start(pointer_id, button, runtime));
                                            };
                                            let handle_style = move || {
                                                let side = (
                                                    if horizontal == "left" { -1.0 } else { 1.0 },
                                                    if vertical == "top" { -1.0 } else { 1.0 },
                                                );
                                                let (rotation, (across, down)) = zone_style.with(|zd| {
                                                    zd.as_ref().map_or((0.0, (0, 0)), |zd| {
                                                        (zd.rotation_deg, handle_insets(zd, side, viewport_px.get()))
                                                    })
                                                });
                                                format!(
                                                    "{vertical}: {down}px; {horizontal}: {across}px; cursor: {}",
                                                    rotated_cursor(handle, rotation),
                                                )
                                            };
                                            view! {
                                                <div
                                                    class="absolute w-3 h-3 rounded-full border-2 border-black/60 bg-white pointer-events-auto transition-transform duration-150 hover:scale-125 touch-grab"
                                                    style=handle_style
                                                    on:pointerdown=start_resize
                                                />
                                            }
                                        }))
                                    }

                                    // A picked box says so with more than its color.
                                    <Show when=move || pick_mode.get() && is_accented.get()>
                                        <span
                                            class="pointer-events-none absolute -right-2 -top-2 z-10 flex h-4 w-4 items-center justify-center rounded-full bg-accent text-white"
                                            aria-hidden="true"
                                        >
                                            <Icon icon=LuCheck width="10px" height="10px" />
                                        </span>
                                    </Show>

                                    <Show when=move || is_named.get()>
                                        <div class="absolute inset-0 flex flex-col items-center justify-center pointer-events-none overflow-hidden p-1">
                                            <div
                                                class="canvas-name flex max-w-full flex-col items-center"
                                                style=move || zone_style.get().map(|zd| zd.label_style).unwrap_or_default()
                                            >
                                                <div class="text-caption font-semibold leading-tight tracking-tight text-center max-w-full select-none break-words line-clamp-2 shrink-0 text-white">
                                                    {move || zone_style.get().map(|zd| zd.name).unwrap_or_default()}
                                                </div>
                                                <div class="text-micro font-mono select-none tabular-nums mt-1 shrink min-h-0 overflow-hidden text-white/90">
                                                    {move || zone_style.get().map(|zd| zd.detail).unwrap_or_default()}
                                                </div>
                                            </div>
                                        </div>
                                    </Show>
                                </div>
                            }
                        }
                    />

                    // Dark in both themes, like the canvas under it.
                    {move || caption.get().map(|caption| view! {
                        <div
                            class="absolute whitespace-nowrap rounded-md bg-black/80 px-2 py-0.5 text-caption font-medium text-white pointer-events-none select-none"
                            data-canvas-caption=""
                            style=format!(
                                "left: {:.1}px; top: {:.1}px; transform: translate(-50%, -50%); z-index: {CAPTION_Z}",
                                caption.position.0, caption.position.1,
                            )
                        >
                            {caption.text}
                        </div>
                    })}

                    <CanvasDepthBreadcrumb
                        compound_depth=compound_depth
                        devices_resource=devices_ctx.devices_resource
                        on_step_out=Callback::new(move |()| {
                            // The breadcrumb goes away with the depth it
                            // names; Escape has to keep working after it.
                            if let Some(viewport) = viewport_ref.get_untracked() {
                                pressed_into_focus.set(true);
                                let _ = viewport.focus();
                            }
                            step_out();
                        })
                    />

                    // Empty canvas hint — shown over the live effect when no zones are placed
                    <Show when=move || !has_zones.get()>
                        <div class="absolute inset-0 flex items-center justify-center pointer-events-none">
                            <div class="px-4 py-3 rounded-lg bg-black/70 text-center text-sm font-medium text-white">
                                "Drag devices here, or add them from Unassigned"
                            </div>
                        </div>
                    </Show>
                </div>
            </div>
        </div>
    }
}

/// The live picture inside a screen's box: the panel as its viewer sees
/// it, masked round for a round panel. It takes no pointer events, so the
/// box under it selects, drags, and resizes as any other.
#[component]
fn ScreenTileView(tile: crate::components::layout_builder::ScreenTile) -> impl IntoView {
    use crate::components::display_preview_surface::DisplayPreviewSurface;
    use crate::display_preview_state::display_preview_frame;
    use crate::display_rotation::mounted_preview;

    let Some(ws) = use_context::<WsContext>() else {
        return ().into_any();
    };
    let device_id = tile.device_id.clone();
    let frame = display_preview_frame(ws, Signal::stored(Some(device_id)));
    // The still the box shows until its stream starts follows the scene's
    // structure, as a face that changed is a new picture.
    let generation = ws
        .last_scene_event
        .with_untracked(|hint| hint.as_ref().map_or(0, |hint| hint.structural_generation));
    let shape = if tile.circular {
        "rounded-full"
    } else {
        "rounded-[5px]"
    };
    view! {
        <div
            class=format!("pointer-events-none absolute inset-[2px] overflow-hidden {shape}")
            data-screen-tile=tile.device_id.clone()
        >
            <DisplayPreviewSurface
                frame=frame
                fallback_route=api::display_preview_route(&tile.device_id, Some(generation))
                aspect_ratio=format!("{} / {}", tile.width.max(1), tile.height.max(1))
                mounted=mounted_preview(tile.width, tile.height, tile.rotation)
                aria_label=format!("Live picture of {}", tile.name)
                container_class="h-full w-full"
                quiet=true
            />
        </div>
    }
    .into_any()
}
