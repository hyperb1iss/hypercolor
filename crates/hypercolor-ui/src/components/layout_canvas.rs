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
use std::collections::HashMap;
use std::rc::Rc;

use leptos::ev;
use leptos::prelude::*;
use leptos::reactive::owner::LocalStorage;

use hypercolor_leptos_ext::raf::Scheduler;

use crate::api;
use crate::app::{DevicesContext, WsContext};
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
use crate::style_utils::device_accent_colors;
use hypercolor_types::spatial::{NormalizedPosition, Output};

mod interaction;
pub mod labels;
mod overlays;
pub mod picking;
pub mod polygons;
mod render;
pub(crate) mod stacking;

use interaction::{DragRuntime, InteractionKind, collect_zone_elements, pointer_to_normalized};
use labels::{LabelBox, LabelRoom, visibility_class};
use overlays::{CanvasDepthBreadcrumb, CompoundBoundingBoxOutline};
use picking::HitBox;
use render::{
    ZoneRenderData, level_callout_transform, ring_inner_style, rotated_cursor, upright_label_style,
    zone_position_style, zone_shape_style,
};

/// A box's place in paint order: its area rank lifted by selection, and
/// lifted again for the box pressed last.
fn paint_order(
    id: &str,
    selected: &std::collections::HashSet<String>,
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

/// The dark pill a name wears beside the box or the group it names.
const CALLOUT_CLASS: &str = "absolute text-micro font-mono whitespace-nowrap pointer-events-none \
                             px-2 py-0.5 rounded bg-black/80";

/// The group caption paints over every box, the pressed one included.
const GROUP_CAPTION_Z: usize = 40_000;

/// The one caption over the boxes the device pane points at together.
#[derive(Clone, Debug, PartialEq)]
struct GroupCaption {
    text: String,
    /// The caption's center on the viewport, in pixels.
    position: (f32, f32),
    /// The owning device's accent, when one device owns the whole group.
    rgb: Option<String>,
}

/// What a box shows: its geometry style, accent, and identity.
fn zone_render_data(
    zone: &Output,
    canvas_aspect: f32,
    devices: &[api::DeviceSummary],
    attachment_profiles: &HashMap<String, api::DeviceComponentsResponse>,
) -> ZoneRenderData {
    let rotation = zone.rotation.to_degrees();
    let (primary, secondary) = device_accent_colors(&zone.device_id);
    let display = layout_utils::effective_zone_display(zone, devices, attachment_profiles);
    let drawn = layout_geometry::DrawnBox::of(zone, canvas_aspect);
    let detail = labels::detail_line(
        zone.topology.led_count(),
        layout_utils::display_resolution(zone, devices),
    );
    let callout_name = layout_utils::rail_output_name(zone, devices)
        .map_or_else(|| display.label.clone(), |rail| rail.name);
    ZoneRenderData {
        position_style: zone_position_style(zone),
        label_style: upright_label_style(rotation),
        center: drawn.center,
        reach: drawn.reach(),
        rotation_deg: rotation,
        scale: zone.scale,
        primary_rgb: primary,
        secondary_rgb: secondary,
        callout: format!("{callout_name} · {detail}"),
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
    // When anything is focused (selected or hovered), the rest of the canvas
    // recedes so a dense layout reads clearly around the focus.
    let has_focus = Memo::new(move |_| {
        selected_zone_ids.with(|ids| !ids.is_empty())
            || hovered_zone_ids.with(|ids| !ids.is_empty())
            || layer_focus.with(|ids| !ids.is_empty())
    });
    let set_selected_zone_ids = editor.set_selected_zone_ids;
    let set_compound_depth = editor.set_compound_depth;
    let set_layout = editor.set_layout;
    let set_is_dirty = editor.set_is_dirty;
    let push_preview = editor.push_preview;
    let devices_ctx = expect_context::<DevicesContext>();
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
    let primary_zone_id = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let selected = selected_zone_ids.get();
        let stale = primary_zone_id
            .with_untracked(|primary| primary.as_ref().is_some_and(|id| !selected.contains(id)));
        if stale {
            primary_zone_id.set(None);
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

    // Which boxes can name themselves at rest, measured on the viewport as
    // drawn. Selection lifts boxes in paint order, so it is an input too.
    let UseElementSizeReturn {
        width: viewport_width,
        height: viewport_height,
    } = use_element_size(viewport_ref);
    let label_rooms: Memo<HashMap<String, LabelRoom>> = Memo::new(move |_| {
        #[allow(clippy::cast_possible_truncation, reason = "viewport pixels")]
        let (width, height) = (viewport_width.get() as f32, viewport_height.get() as f32);
        if width <= 0.0 || height <= 0.0 {
            return HashMap::new();
        }
        let selected = selected_zone_ids.get();
        let primary = primary_zone_id.get();
        let hidden = hidden_zones.get();
        stacking_rank.with(|ranks| {
            render_map.with(|drawn| {
                layout.with(|current| {
                    let Some(l) = current.as_ref() else {
                        return HashMap::new();
                    };
                    let boxes: Vec<LabelBox> = l
                        .zones
                        .iter()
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
                                z: paint_order(&zone.id, &selected, primary.as_deref(), ranks),
                            })
                        })
                        .collect();
                    labels::label_rooms(&boxes)
                })
            })
        })
    });
    let selection_size = Memo::new(move |_| selected_zone_ids.with(std::collections::HashSet::len));

    // How many drawn boxes the device pane points at, and how many a layer
    // row or a pick does. One box pointed at names itself; several would
    // bury the canvas in callouts, so the pane's group shares one caption
    // when it has boxes too small to name themselves, and a layer's goes
    // by the row that points at it.
    let pane_pointed = Memo::new(move |_| {
        render_map.with(|drawn| {
            hovered_zone_ids.with(|ids| ids.iter().filter(|id| drawn.contains_key(*id)).count())
        })
    });
    let accent_pointed = Memo::new(move |_| {
        render_map.with(|drawn| {
            let count = |ids: &std::collections::HashSet<String>| {
                ids.iter().filter(|id| drawn.contains_key(*id)).count()
            };
            picking.with(|picked| match picked {
                Some(picked) => count(picked),
                None => layer_focus.with(count),
            })
        })
    });
    let viewport_px = Memo::new(move |_| {
        #[allow(clippy::cast_possible_truncation, reason = "viewport pixels")]
        let size = (viewport_width.get() as f32, viewport_height.get() as f32);
        size
    });
    let group_caption: Memo<Option<GroupCaption>> = Memo::new(move |_| {
        if pane_pointed.get() < 2 {
            return None;
        }
        let (width, height) = viewport_px.get();
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let pointed = hovered_zone_ids.get();
        // The caption stands in for callouts. A group whose boxes all hold
        // their own names has nothing left to say.
        let unnamed = label_rooms.with(|rooms| {
            screen_tiles.with(|tiles| {
                pointed
                    .iter()
                    .any(|id| tiles.contains_key(id) || rooms.get(id) == Some(&LabelRoom::TooSmall))
            })
        });
        if !unnamed {
            return None;
        }
        let (bounds, outputs) = render_map.with(|drawn| {
            let boxes: Vec<_> = pointed
                .iter()
                .filter_map(|id| drawn.get(id))
                .map(|data| (data.center, data.reach))
                .collect();
            (labels::union_bounds(boxes.iter().copied()), boxes.len())
        });
        let (center, reach) = bounds?;
        // One device owns the group when every box pointed at is its own.
        let device_id = layout.with(|current| {
            let mut owners = current
                .as_ref()?
                .zones
                .iter()
                .filter(|zone| pointed.contains(&zone.id))
                .map(|zone| zone.device_id.as_str());
            let first = owners.next()?;
            owners.all(|owner| owner == first).then(|| first.to_owned())
        });
        let device_name = device_id.as_deref().and_then(|device_id| {
            devices_ctx.devices_resource.with(|devices| {
                let devices = devices.as_ref()?.as_ref().ok()?;
                layout_utils::effective_device_name(device_id, devices)
            })
        });
        let text = labels::group_caption(device_name.as_deref(), outputs);
        let center = (center.0 * height, center.1 * height);
        let offset = labels::callout_offset(
            center,
            (reach.0 * height, reach.1 * height),
            text.chars().count(),
            (width, height),
        );
        Some(GroupCaption {
            text,
            position: (center.0 + offset.0, center.1 + offset.1),
            rgb: device_id.as_deref().map(|id| device_accent_colors(id).0),
        })
    });

    // The box a press at `point` means: the smallest drawn box under it,
    // whichever element caught the press. A cycling press steps from the
    // box pressed last to the next selection down the stack.
    let press_target = move |point: NormalizedPosition, cycle: bool, depth: &CompoundDepth| {
        let selected = selected_zone_ids.get_untracked();
        let primary = primary_zone_id.get_untracked();
        let hidden = hidden_zones.get_untracked();
        stacking_rank.with_untracked(|ranks| {
            render_map.with_untracked(|drawn| {
                layout.with_untracked(|current| {
                    let l = current.as_ref()?;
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
                    let stack = picking::hit_stack(&boxes, (point.x * aspect, point.y));
                    picking::pick_hit(&stack, primary.as_deref(), cycle, |id| {
                        compound_selection::resolve_click(l, id, depth)
                    })
                })
            })
        })
    };

    // Per-id zone lookup memo — lets every per-zone style closure resolve
    // its zone in O(1). Replaces the O(N) `zones.iter().find(|z| z.id == zid)`
    // scan that ran inside each `zone_style` derive.
    let zones_by_id: Memo<HashMap<String, Output>> = Memo::new(move |_| {
        layout
            .with(|current| {
                current.as_ref().map(|l| {
                    l.zones
                        .iter()
                        .map(|z| (z.id.clone(), z.clone()))
                        .collect::<HashMap<_, _>>()
                })
            })
            .unwrap_or_default()
    });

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
                    style=move || viewport_style.get()
                    on:click=move |_| {
                        // The browser dispatches `click` on the common ancestor of
                        // the press and release targets, so a drag released off
                        // its box lands here; that is not a request to deselect.
                        if swallow_next_click.try_update_value(|flag| std::mem::replace(flag, false)).unwrap_or(false) {
                            return;
                        }
                        set_selected_zone_ids.set(std::collections::HashSet::new());
                        set_compound_depth.set(CompoundDepth::Root);
                    }
                    on:keydown=move |ev| {
                        if ev.key() == "Escape" {
                            let depth = compound_depth.get_untracked();
                            match depth {
                                CompoundDepth::Slot { device_id, .. } => {
                                    // Exit slot → back to device level, select device compound
                                    set_compound_depth.set(CompoundDepth::Device { device_id: device_id.clone() });
                                    layout.with_untracked(|l| {
                                        if let Some(l) = l.as_ref() {
                                            set_selected_zone_ids.set(compound_selection::device_compound_ids(l, &device_id));
                                        }
                                    });
                                }
                                CompoundDepth::Device { device_id } => {
                                    // Stepping out keeps the device you were inside as
                                    // the selection, mirroring the slot → device step.
                                    set_compound_depth.set(CompoundDepth::Root);
                                    layout.with_untracked(|l| {
                                        if let Some(l) = l.as_ref() {
                                            set_selected_zone_ids.set(compound_selection::device_compound_ids(l, &device_id));
                                        }
                                    });
                                }
                                CompoundDepth::Root => {
                                    set_selected_zone_ids.set(std::collections::HashSet::new());
                                }
                            }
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
                            let zid_resize_nw = zone_id.clone();
                            let zid_resize_ne = zone_id.clone();
                            let zid_resize_sw = zone_id.clone();
                            let zid_resize_se = zone_id.clone();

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
                            let label_mode = {
                                let zid = zid.clone();
                                Memo::new(move |_| {
                                    // A picture leaves no room for a name on
                                    // top of it: the box names itself beside.
                                    let room = if tile.with(Option::is_some) {
                                        LabelRoom::TooSmall
                                    } else {
                                        label_rooms
                                            .with(|rooms| rooms.get(&zid).copied())
                                            .unwrap_or(LabelRoom::Clear)
                                    };
                                    let selected = is_selected.get() && !pick_mode.get();
                                    let hovered = is_hovered.get() || is_accented.get();
                                    // Pointed at alone, the box names itself;
                                    // one of a group leaves that to the group.
                                    let pointed = (is_hovered.get() && pane_pointed.get() == 1)
                                        || (is_accented.get() && accent_pointed.get() == 1);
                                    let pinned = pointed
                                        || (selected && (is_primary.get() || selection_size.get() == 1));
                                    labels::label_mode(room, selected || hovered, pinned)
                                })
                            };
                            let zid_enter = zid.clone();
                            let zid_leave = zid.clone();
                            let zid_style = zid.clone();

                            view! {
                                <div
                                    data-zone-id=zid.clone()
                                    data-picked=move || is_accented.get().to_string()
                                    class=move || if is_interacting.get() {
                                        "absolute rounded-md cursor-move group touch-none"
                                    } else if pick_mode.get() {
                                        "absolute rounded-md cursor-pointer group touch-none transition-[border-color,box-shadow,background,opacity,filter] duration-300"
                                    } else {
                                        "absolute rounded-md cursor-move group touch-none transition-[border-color,box-shadow,background,opacity,filter] duration-300"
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
                                        let hidden = is_hidden.get();
                                        let picking_now = pick_mode.get();
                                        let accented = is_accented.get();
                                        // A pick has the canvas to itself: the selection
                                        // stays, but does not draw over what is being picked.
                                        let selected = is_selected.get() && !picking_now && !accented;
                                        // Selection reads stronger than the rail hover highlight.
                                        let hovered = is_hovered.get() && !selected && !accented;
                                        let border = if accented {
                                            "border: 2px solid var(--color-accent)".to_owned()
                                        } else if selected {
                                            format!("border: 2px solid rgba({}, 0.85)", zd.primary_rgb)
                                        } else if hovered {
                                            format!("border: 2px solid rgba({}, 0.62)", zd.primary_rgb)
                                        } else {
                                            format!("border: 1.5px solid rgba({}, 0.35)", zd.primary_rgb)
                                        };
                                        let bg = if accented {
                                            "background: color-mix(in oklch, var(--color-accent) 14%, transparent)"
                                                .to_owned()
                                        } else if selected {
                                            format!(
                                                "background: linear-gradient(135deg, rgba({}, 0.14), rgba({}, 0.08))",
                                                zd.primary_rgb, zd.secondary_rgb
                                            )
                                        } else if hovered {
                                            format!(
                                                "background: linear-gradient(135deg, rgba({}, 0.11), rgba({}, 0.05))",
                                                zd.primary_rgb, zd.secondary_rgb
                                            )
                                        } else {
                                            format!(
                                                "background: linear-gradient(135deg, rgba({}, 0.08), rgba({}, 0.03))",
                                                zd.primary_rgb, zd.secondary_rgb
                                            )
                                        };
                                        let shadow = if accented {
                                            "box-shadow: 0 0 22px color-mix(in oklch, var(--color-accent) 45%, transparent), \
                                             0 0 6px color-mix(in oklch, var(--color-accent) 60%, transparent)"
                                                .to_owned()
                                        } else if selected {
                                            format!(
                                                "box-shadow: 0 0 28px rgba({}, 0.4), 0 0 8px rgba({}, 0.6), inset 0 1px 0 rgba(255,255,255,0.05)",
                                                zd.primary_rgb, zd.secondary_rgb
                                            )
                                        } else if hovered {
                                            format!(
                                                "box-shadow: 0 0 16px rgba({}, 0.3), inset 0 1px 0 rgba(255,255,255,0.04)",
                                                zd.primary_rgb
                                            )
                                        } else {
                                            "box-shadow: 0 2px 8px rgba(0,0,0,0.3), inset 0 1px 0 rgba(255,255,255,0.03)"
                                                .to_string()
                                        };
                                        let shape = zone_shape_style(&zd.shape);
                                        let (border, bg, shadow) = if zd.polygon_points.is_some() {
                                            ("border: none".to_owned(), "background: none".to_owned(), "box-shadow: none; pointer-events: none".to_owned())
                                        } else {
                                            (border, bg, shadow)
                                        };
                                        let z = stacking_z.get();
                                        // A box not in focus while something else is recedes,
                                        // so a dense canvas reads around the selection/hover.
                                        let dimmed_by_focus =
                                            has_focus.get() && !selected && !hovered && !accented;
                                        let visibility = if hidden {
                                            "opacity: 0.08; pointer-events: none; filter: grayscale(1)".to_string()
                                        } else if is_blocked.get() {
                                            // Not for picking: out of the way, and it
                                            // lets a click through to nothing.
                                            "opacity: 0.16; pointer-events: none".to_string()
                                        } else if picking_now {
                                            // Every other box is a candidate, so it
                                            // stays readable.
                                            if accented { "opacity: 1" } else { "opacity: 0.62" }.to_string()
                                        } else if dimmed_by_focus {
                                            "opacity: 0.26".to_string()
                                        } else {
                                            "opacity: 1".to_string()
                                        };
                                        format!(
                                            "{}; {}; {}; {}; {}; z-index: {z}; {}",
                                            position_style, border, bg, shadow, shape, visibility
                                        )
                                    }
                                    on:mouseenter=move |_| pointer_zone_id.set(Some(zid_enter.clone()))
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
                                        let _ = viewport_el.focus();
                                        let mouse_norm = pointer_to_normalized(
                                            &viewport_el,
                                            ev.client_x(),
                                            ev.client_y(),
                                        );

                                        let depth = compound_depth.get_untracked();
                                        let target = mouse_norm
                                            .and_then(|point| press_target(point, ev.alt_key(), &depth))
                                            .unwrap_or_else(|| zid_select.clone());

                                        // A pick toggles what a click here would select,
                                        // a whole device or the one output its depth
                                        // reaches, and neither selects nor drags.
                                        if picking.with_untracked(Option::is_some) {
                                            let ids = layout.with_untracked(|l| {
                                                l.as_ref().map(|l| compound_selection::resolve_click(l, &target, &depth))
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
                                        primary_zone_id.set(Some(target.clone()));

                                        // Compound-aware selection
                                        let (ids, clicked_different_device) = layout.with_untracked(|l| {
                                            let Some(l) = l.as_ref() else {
                                                return (std::collections::HashSet::new(), false);
                                            };
                                            let ids = compound_selection::resolve_click(l, &target, &depth);
                                            // Check if clicked zone is from a different device than entered
                                            let different = match &depth {
                                                CompoundDepth::Device { device_id } | CompoundDepth::Slot { device_id, .. } => {
                                                    l.zones.iter()
                                                        .find(|z| z.id == target)
                                                        .is_some_and(|z| z.device_id != *device_id)
                                                }
                                                CompoundDepth::Root => false,
                                            };
                                            (ids, different)
                                        });

                                        let is_shift = ev.shift_key();
                                        if is_shift {
                                            // Shift+click: toggle compound in/out of selection (no
                                            // drag). Adding from another device keeps the depth you
                                            // are at; only a plain click on it steps out.
                                            let mut current = selected_zone_ids.get_untracked();
                                            for id in &ids {
                                                if !current.remove(id) {
                                                    current.insert(id.clone());
                                                }
                                            }
                                            set_selected_zone_ids.set(current);
                                            return; // Don't start drag on shift+click
                                        }

                                        // Reset depth if clicked outside entered compound
                                        if clicked_different_device {
                                            set_compound_depth.set(CompoundDepth::Root);
                                        }
                                        set_selected_zone_ids.set(ids);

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

                                        let dragged_ids: std::collections::HashSet<String> =
                                            selected_zone_ids.get_untracked();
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
                                                        set_selected_zone_ids.set(std::collections::HashSet::from([target.clone()]));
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
                                                    stroke=move || format!("rgba({}, {})", zd.primary_rgb, if is_selected.get() { 0.95 } else if is_hovered.get() { 0.75 } else { 0.55 })
                                                    stroke-width=move || if is_selected.get() { "2" } else { "1.5" }
                                                    fill=move || format!("rgba({}, {})", zd.secondary_rgb, if is_selected.get() { 0.14 } else { 0.07 })
                                                />
                                            </svg>
                                        }
                                    }))}
                                    {move || {
                                        zone_style.get().and_then(|zd| {
                                            ring_inner_style(
                                                &zd.shape,
                                                &zd.primary_rgb,
                                                &zd.secondary_rgb,
                                            )
                                            .map(|style| {
                                                view! {
                                                    <div
                                                        class="absolute inset-[20%] rounded-full pointer-events-none"
                                                        style=style
                                                    />
                                                }
                                                    .into_any()
                                            })
                                        })
                                    }}

                                    // Callout for a box too small to hold its name: on hover,
                                    // or pinned while it is the one box the selection, the
                                    // pane, or a layer points at. It reads level over the
                                    // box's bounds however the box is turned or scaled.
                                    // Dark in both themes, like the canvas under it: the
                                    // name wears the device's color, which is picked to
                                    // read on black and washes out on a light surface.
                                    <div
                                        class=move || format!(
                                            "{CALLOUT_CLASS} left-1/2 top-1/2 transition-opacity {}",
                                            visibility_class(label_mode.get().callout),
                                        )
                                        style=move || {
                                            let Some(zd) = zone_style.get() else {
                                                return String::new();
                                            };
                                            let (width, height) = viewport_px.get();
                                            let offset = labels::callout_offset(
                                                (zd.center.0 * height, zd.center.1 * height),
                                                (zd.reach.0 * height, zd.reach.1 * height),
                                                zd.callout.chars().count(),
                                                (width, height),
                                            );
                                            format!(
                                                "color: rgba({}, 0.9); {}",
                                                zd.primary_rgb,
                                                level_callout_transform(zd.rotation_deg, zd.scale, offset),
                                            )
                                        }
                                    >
                                        {move || zone_style.get().map(|zd| zd.callout).unwrap_or_default()}
                                    </div>

                                    // Resize handles (selected only) — small circles with accent glow.
                                    // Counter-rotated so they stay axis-aligned, with dynamic cursors.
                                    {
                                        let zid_for_resize = zid.clone();
                                        let zid_resize_nw = zid_resize_nw.clone();
                                        let _ = (&zid_resize_ne, &zid_resize_sw, &zid_resize_se);
                                        move || (is_selected.get() && !pick_mode.get()).then(|| {
                                        let zid_resize_nw = zid_resize_nw.clone();
                                        let zid_for_rotation = zid_for_resize.clone();

                                        let handle_class = "absolute w-3 h-3 rounded-full border-2 pointer-events-auto transition-[box-shadow,transform] duration-150 \
                                                           hover:scale-125 touch-grab";

                                        // Shared resize starter — builds a `DragRuntime` keyed to the
                                        // requested handle and seeds it with the current zone snapshot.
                                        let start_resize: Rc<dyn Fn(ResizeHandle, web_sys::PointerEvent)> = {
                                            let zone_id_template = zid_resize_nw.clone();
                                            Rc::new(move |handle, ev| {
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
                                                let zone_id = zone_id_template.clone();
                                                let Some(zone) = snapshot.zones.iter().find(|z| z.id == zone_id) else {
                                                    return;
                                                };
                                                let start_center = zone.position;
                                                let start_size = zone.size;
                                                let rotation = zone.rotation;

                                                set_selected_zone_ids
                                                    .set(std::collections::HashSet::from([zone_id.clone()]));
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
                                            })
                                        };
                                        let start_resize_nw = Rc::clone(&start_resize);
                                        let start_resize_ne = Rc::clone(&start_resize);
                                        let start_resize_sw = Rc::clone(&start_resize);
                                        let start_resize_se = Rc::clone(&start_resize);

                                        // Derive rotation for counter-rotate + cursor — O(1) via zones_by_id
                                        let zone_rotation_deg = {
                                            let zid = zid_for_rotation;
                                            Signal::derive(move || {
                                                zones_by_id.with(|map| {
                                                    map.get(&zid)
                                                        .map(|z| z.rotation.to_degrees())
                                                        .unwrap_or(0.0)
                                                })
                                            })
                                        };

                                        let handle_style_nw = move || {
                                            let rot = zone_rotation_deg.get();
                                            let cursor = rotated_cursor(ResizeHandle::NorthWest, rot);
                                            zone_style.get()
                                                .map(|zd| format!(
                                                    "background: rgba({}, 0.9); border-color: rgba(255,255,255,0.6); \
                                                     box-shadow: 0 0 8px rgba({}, 0.4); cursor: {cursor}",
                                                    zd.primary_rgb, zd.primary_rgb
                                                ))
                                                .unwrap_or_default()
                                        };
                                        let handle_style_ne = move || {
                                            let rot = zone_rotation_deg.get();
                                            let cursor = rotated_cursor(ResizeHandle::NorthEast, rot);
                                            zone_style.get()
                                                .map(|zd| format!(
                                                    "background: rgba({}, 0.9); border-color: rgba(255,255,255,0.6); \
                                                     box-shadow: 0 0 8px rgba({}, 0.4); cursor: {cursor}",
                                                    zd.primary_rgb, zd.primary_rgb
                                                ))
                                                .unwrap_or_default()
                                        };
                                        let handle_style_sw = move || {
                                            let rot = zone_rotation_deg.get();
                                            let cursor = rotated_cursor(ResizeHandle::SouthWest, rot);
                                            zone_style.get()
                                                .map(|zd| format!(
                                                    "background: rgba({}, 0.9); border-color: rgba(255,255,255,0.6); \
                                                     box-shadow: 0 0 8px rgba({}, 0.4); cursor: {cursor}",
                                                    zd.primary_rgb, zd.primary_rgb
                                                ))
                                                .unwrap_or_default()
                                        };
                                        let handle_style_se = move || {
                                            let rot = zone_rotation_deg.get();
                                            let cursor = rotated_cursor(ResizeHandle::SouthEast, rot);
                                            zone_style.get()
                                                .map(|zd| format!(
                                                    "background: rgba({}, 0.9); border-color: rgba(255,255,255,0.6); \
                                                     box-shadow: 0 0 8px rgba({}, 0.4); cursor: {cursor}",
                                                    zd.primary_rgb, zd.primary_rgb
                                                ))
                                                .unwrap_or_default()
                                        };

                                        view! {
                                            <div
                                                class=format!("{handle_class} -top-1.5 -left-1.5")
                                                style=handle_style_nw
                                                on:pointerdown=move |ev| start_resize_nw(ResizeHandle::NorthWest, ev)
                                            />
                                            <div
                                                class=format!("{handle_class} -top-1.5 -right-1.5")
                                                style=handle_style_ne
                                                on:pointerdown=move |ev| start_resize_ne(ResizeHandle::NorthEast, ev)
                                            />
                                            <div
                                                class=format!("{handle_class} -bottom-1.5 -left-1.5")
                                                style=handle_style_sw
                                                on:pointerdown=move |ev| start_resize_sw(ResizeHandle::SouthWest, ev)
                                            />
                                            <div
                                                class=format!("{handle_class} -bottom-1.5 -right-1.5")
                                                style=handle_style_se
                                                on:pointerdown=move |ev| start_resize_se(ResizeHandle::SouthEast, ev)
                                            />
                                        }
                                    })}

                                    // A picked box says so with more than its color.
                                    <Show when=move || pick_mode.get() && is_accented.get()>
                                        <span
                                            class="pointer-events-none absolute -right-2 -top-2 z-10 flex h-4 w-4 items-center justify-center rounded-full bg-accent text-white"
                                            aria-hidden="true"
                                        >
                                            <Icon icon=LuCheck width="10px" height="10px" />
                                        </span>
                                    </Show>

                                    // Zone identity: a full-bleed radial vignette for
                                    // contrast, which a picture has no use for.
                                    <div
                                        class="absolute inset-0 flex flex-col items-center justify-center pointer-events-none overflow-hidden p-1"
                                        style=move || {
                                            if tile.with(Option::is_some) {
                                                ""
                                            } else {
                                                "background: radial-gradient(ellipse at center, rgba(0,0,0,0.55) 0%, rgba(0,0,0,0.2) 60%, transparent 100%)"
                                            }
                                        }
                                    >
                                        <div
                                            class=move || format!(
                                                "flex flex-col items-center max-w-full transition-opacity {}",
                                                visibility_class(label_mode.get().inside),
                                            )
                                            style=move || zone_style.get().map(|zd| zd.label_style).unwrap_or_default()
                                        >
                                            <div
                                                class="text-caption font-semibold leading-tight tracking-tight text-center max-w-full select-none break-words line-clamp-2 shrink-0"
                                                style=move || {
                                                    zone_style.get()
                                                        .map(|zd| format!(
                                                            "color: rgba({}, 0.96); text-shadow: 0 1px 2px rgba(0,0,0,0.85), 0 0 10px rgba({}, 0.4)",
                                                            zd.primary_rgb, zd.primary_rgb
                                                        ))
                                                        .unwrap_or_default()
                                                }
                                            >
                                                {move || zone_style.get().map(|zd| zd.name.clone()).unwrap_or_default()}
                                            </div>
                                            <div
                                                class="text-micro font-mono select-none tabular-nums mt-1 shrink min-h-0 overflow-hidden"
                                                style="color: rgba(255, 255, 255, 0.68); text-shadow: 0 1px 2px rgba(0,0,0,0.7)"
                                            >
                                                {move || zone_style.get().map(|zd| zd.detail).unwrap_or_default()}
                                            </div>
                                        </div>
                                    </div>
                                </div>
                            }
                        }
                    />

                    // One caption for the group the device pane points at, in
                    // place of a callout on every box of it.
                    {move || group_caption.get().map(|caption| {
                        let color = caption.rgb.map_or_else(
                            || "rgba(255, 255, 255, 0.82)".to_owned(),
                            |rgb| format!("rgba({rgb}, 0.9)"),
                        );
                        view! {
                            <div
                                class=CALLOUT_CLASS
                                data-group-caption=""
                                style=format!(
                                    "left: {:.1}px; top: {:.1}px; transform: translate(-50%, -50%); \
                                     z-index: {GROUP_CAPTION_Z}; color: {color}",
                                    caption.position.0, caption.position.1,
                                )
                            >
                                {caption.text}
                            </div>
                        }
                    })}

                    <CompoundBoundingBoxOutline
                        layout=layout
                        selected_zone_ids=selected_zone_ids
                        compound_depth=compound_depth
                    />

                    <CanvasDepthBreadcrumb
                        compound_depth=compound_depth
                        devices_resource=devices_ctx.devices_resource
                    />

                    // Empty canvas hint — shown over the live effect when no zones are placed
                    <Show when=move || !has_zones.get()>
                        <div class="absolute inset-0 flex items-center justify-center pointer-events-none">
                            <div class="px-4 py-3 rounded-xl bg-black/50 backdrop-blur-sm text-center text-sm font-medium text-white/40">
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
