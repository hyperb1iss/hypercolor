//! The Studio zone tab strip, in the page header's second row.
//!
//! One tab per zone in scene order, then "+" outside the tablist. The
//! active tab is Studio's selected zone. A screen has no tab: it is an
//! output of the zone that places it. A tab renames in
//! place on double-click; right-click (or the kebab on the active tab, or
//! Shift+F10) opens its menu: Rename, Color, Power, Audio, Brightness (once the
//! scene has a second zone), Move left, Move right, Delete. Tabs reorder
//! by dragging along the strip. When the strip runs out of room, tabs
//! shrink to a minimum width and then the tail folds into a "N more" menu.

use std::collections::HashMap;

use hypercolor_leptos_ext::events::target_is_text_entry;
use leptos::ev;
use leptos::html;
use leptos::portal::Portal;
use leptos::prelude::*;
use leptos_icons::Icon;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::api;
use crate::app::{CapabilitiesContext, WsContext};
use crate::components::value_slider::{ValueFormat, ValueRange, ValueSlider};
use crate::components::zone_now_playing::ZoneBrightness;
use crate::components::zone_tabs::{
    OFF_DIM, TabStatus, ZoneLabel, focus_soon, next_tab, status_description, surface_status,
    tab_title,
};
use crate::icons::*;
use crate::pointer_gesture::{
    GestureEnd, PointerEnd, PointerGesture, Press, capture_pointer, holds_capture, listener_element,
};
use crate::toasts;
use crate::zones::ScenesContext;
use crate::zones::brightness::brightness_percent;

use super::StudioContext;
use super::drag::{DragController, DropLook};
use super::drag_model::DropTarget;
use super::surface::{Surface, surfaces_from_zones};
use super::tab_model::{
    DeletePrompt, ZONE_COLOR_PRESETS, ask_again, deletable, drag_target, drop_slot, fit_tab_count,
    menu_slider_keeps_key, nudge_target, split_overflow, zone_delete_prompt,
    zone_menu_offers_brightness,
};
use super::undo_notice::UndoNotice;
use super::zone_controls::{
    commit_zone_color, commit_zone_enabled, commit_zone_move, commit_zone_rename, create_zone,
};

/// Element id of the panel every tab controls: the pane and Stage below.
pub const ZONE_PANEL_ID: &str = "studio-zone-panel";

/// The narrowest a zone tab shrinks before the tail overflows. Every tab
/// holds room for the active tab's kebab, so selecting a tab never
/// resizes it or shifts the tabs after it.
const TAB_MIN_PX: f64 = 116.0;
const TAB_GAP_PX: f64 = 4.0;
/// Room held back for the overflow button and "+", when each is present.
const MORE_BUTTON_PX: f64 = 84.0;
const ADD_BUTTON_PX: f64 = 36.0;
const MENU_ITEM_CLASS: &str = "dropdown-option flex w-full items-center gap-2.5 rounded-md px-2.5 \
    py-1.5 text-left text-[12px] text-fg-secondary transition-colors hover:text-fg-primary \
    disabled:cursor-not-allowed disabled:opacity-40";
/// The menu's right-hand readout of an item's current value.
const MENU_VALUE_CLASS: &str = "font-mono text-[10px] tabular-nums text-fg-tertiary";
const MENU_DANGER_CLASS: &str = "dropdown-option flex w-full items-center gap-2.5 rounded-md \
    px-2.5 py-1.5 text-left text-[12px] text-status-error transition-colors \
    disabled:cursor-not-allowed disabled:opacity-40";
/// Pointer travel before a press on a tab becomes a reorder drag.
const DRAG_THRESHOLD_PX: f64 = 5.0;

/// Element id of a zone's tab.
#[must_use]
pub fn zone_tab_dom_id(zone_id: &str) -> String {
    format!("zone-tab-{zone_id}")
}

/// The element id of the tab that owns the current selection.
#[must_use]
pub fn active_tab_dom_id(selected: Option<&str>) -> Option<String> {
    selected.map(zone_tab_dom_id)
}

/// An open tab menu: which zone, and where on screen.
#[derive(Clone, Debug, PartialEq)]
struct MenuAnchor {
    zone_id: String,
    x: f64,
    y: f64,
}

/// A press on a tab that may become a reorder drag.
#[derive(Clone, Debug)]
struct TabDrag {
    zone_id: String,
    start_x: f64,
    dragging: bool,
    /// Insertion slot among the other visible tabs, once dragging.
    slot: Option<usize>,
}

/// Shared state and handles the strip lends each tab.
#[derive(Clone, Copy)]
struct StripHandles {
    lights: Memo<Vec<Surface>>,
    light_ids: Memo<Vec<String>>,
    visible_ids: Memo<Vec<String>>,
    menu: RwSignal<Option<MenuAnchor>>,
    tabs_ref: NodeRef<html::Div>,
    drag: StoredValue<PointerGesture<TabDrag>, LocalStorage>,
    dragging_id: RwSignal<Option<String>>,
    drop_x: RwSignal<Option<f64>>,
    swallow_click: StoredValue<bool>,
    request_delete: Callback<String>,
}

#[component]
pub fn ZoneStrip() -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let caps = expect_context::<CapabilitiesContext>();
    let scenes = expect_context::<ScenesContext>().scenes;
    let can_create = Memo::new(move |_| caps.zone_crud_ready());

    let surfaces = Memo::new(move |_| {
        studio.active_scene.with(|scene| {
            scene
                .as_ref()
                .map(|scene| surfaces_from_zones(&scene.zones))
                .unwrap_or_default()
        })
    });
    let lights = surfaces;
    let light_ids = Memo::new(move |_| {
        lights.with(|lights| {
            lights
                .iter()
                .map(|surface| surface.id.clone())
                .collect::<Vec<_>>()
        })
    });
    let active_light = Memo::new(move |_| {
        let selected = studio.selected_surface_id.get()?;
        light_ids.with(|ids| ids.iter().position(|id| *id == selected))
    });

    let strip_ref = NodeRef::<html::Div>::new();
    let strip_width = RwSignal::new(f64::MAX);
    observe_width(strip_ref, strip_width);

    let layout = Memo::new(move |_| {
        let ids = light_ids.get();
        let mut reserved = 0.0;
        if can_create.get() {
            reserved += ADD_BUTTON_PX;
        }
        let fit = fit_tab_count(
            strip_width.get() - reserved,
            ids.len(),
            TAB_MIN_PX,
            TAB_GAP_PX,
            MORE_BUTTON_PX,
        );
        let (shown, hidden) = split_overflow(ids.len(), active_light.get(), fit);
        let pick = |indices: Vec<usize>| {
            indices
                .into_iter()
                .filter_map(|index| ids.get(index).cloned())
                .collect::<Vec<_>>()
        };
        (pick(shown), pick(hidden))
    });
    let visible_ids = Memo::new(move |_| layout.with(|(shown, _)| shown.clone()));
    let hidden_ids = Memo::new(move |_| layout.with(|(_, hidden)| hidden.clone()));

    let menu = RwSignal::new(None::<MenuAnchor>);
    let overflow_menu = RwSignal::new(None::<(f64, f64)>);
    let confirm = RwSignal::new(None::<(String, DeletePrompt)>);
    let creating = RwSignal::new(false);
    let notice_seq = StoredValue::new(0_u64);

    // Created once here, in the strip's own scope. A callback minted at
    // delete time would belong to the menu or the confirmation, which are
    // gone by the time the delete completes.
    let on_deleted = Callback::new(move |record| {
        let id = notice_seq.get_value().wrapping_add(1);
        notice_seq.set_value(id);
        studio
            .undo_notice
            .set(Some(UndoNotice::zone_deleted(id, record)));
    });
    let run_delete = move |zone_id: String| {
        let ids = light_ids.get_untracked();
        let neighbor = ids.iter().position(|id| *id == zone_id).and_then(|index| {
            index
                .checked_sub(1)
                .and_then(|prev| ids.get(prev))
                .or_else(|| ids.get(index + 1))
                .cloned()
        });
        studio.history.delete_zone(zone_id, on_deleted);
        neighbor
    };
    // The check of the saved scenes that is out, by its number. Keeping the
    // zone takes the number away, and the answer then deletes nothing.
    let checking = RwSignal::new(None::<u64>);
    let checks = StoredValue::new(0_u64);
    // Deletes the zone, unless more goes with it by now than the person was
    // `asked` about: another client can have saved a scene since, and an undo
    // would not bring back what that one showed here.
    let delete_checked = Callback::new(move |(zone_id, asked): (String, Option<DeletePrompt>)| {
        if checking.get_untracked().is_some() {
            return;
        }
        let check = checks.get_value().wrapping_add(1);
        checks.set_value(check);
        checking.set(Some(check));
        leptos::task::spawn_local(async move {
            let saved = api::list_scenes().await;
            if checking.try_get_untracked().flatten() != Some(check) {
                return;
            }
            checking.set(None);
            let Some(scene) = studio.active_scene.get_untracked() else {
                return;
            };
            let saved = match saved {
                Ok(saved) => saved,
                Err(error) => {
                    toasts::toast_error(&format!(
                        "The zone was not deleted, because your saved scenes couldn't be checked: {error}"
                    ));
                    return;
                }
            };
            let now = zone_delete_prompt(&scene.zones, &saved, &zone_id);
            if let Some(prompt) = ask_again(asked.as_ref(), now) {
                confirm.set(Some((zone_id, prompt)));
                return;
            }
            confirm.set(None);
            let next = run_delete(zone_id);
            if let (Some(_), Some(next)) = (asked, next) {
                focus_soon(zone_tab_dom_id(&next));
            }
        });
    });
    let request_delete = Callback::new(move |zone_id: String| {
        if checking.get_untracked().is_some() {
            return;
        }
        let Some(scene) = studio.active_scene.get_untracked() else {
            return;
        };
        if let Err(block) = deletable(&scene.zones, &zone_id) {
            toasts::toast_info(block.reason());
            return;
        }
        let prompt =
            scenes.with_untracked(|scenes| zone_delete_prompt(&scene.zones, scenes, &zone_id));
        match prompt {
            None => delete_checked.run((zone_id, None)),
            Some(prompt) => confirm.set(Some((zone_id, prompt))),
        }
    });

    let handles = StripHandles {
        lights,
        light_ids,
        visible_ids,
        menu,
        tabs_ref: NodeRef::new(),
        drag: StoredValue::new_local(PointerGesture::new()),
        dragging_id: RwSignal::new(None),
        drop_x: RwSignal::new(None),
        swallow_click: StoredValue::new(false),
        request_delete,
    };

    // Keyboard order: every zone tab, folded ones included. Selection
    // follows focus: a step selects the next tab and focuses it.
    let step = move |key: &str| {
        let order = light_ids.get_untracked();
        let selected = studio.selected_surface_id.get_untracked();
        let current = order
            .iter()
            .position(|id| selected.as_deref() == Some(id.as_str()));
        let Some(next) = next_tab(current, order.len(), key) else {
            return false;
        };
        let Some(target) = order.get(next).cloned() else {
            return false;
        };
        let dom_id = zone_tab_dom_id(&target);
        studio.selected_surface_id.set(Some(target));
        focus_soon(dom_id);
        true
    };

    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        let Some(target) = ev
            .target()
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        if target.get_attribute("role").as_deref() != Some("tab") {
            return;
        }
        let key = ev.key();
        let zone_id = target.id().strip_prefix("zone-tab-").map(str::to_owned);
        if key == "ContextMenu" || (key == "F10" && ev.shift_key()) {
            if let Some(zone_id) = zone_id {
                ev.prevent_default();
                let rect = target.get_bounding_client_rect();
                menu.set(Some(MenuAnchor {
                    zone_id,
                    x: rect.left(),
                    y: rect.bottom() + 4.0,
                }));
            }
            return;
        }
        if key == "F2" {
            if let Some(zone_id) = zone_id {
                ev.prevent_default();
                start_rename(studio, lights, &zone_id);
            }
            return;
        }
        if ev.ctrl_key() || ev.meta_key() || ev.alt_key() {
            return;
        }
        if matches!(key.as_str(), "ArrowLeft" | "ArrowRight" | "Home" | "End") && step(&key) {
            ev.prevent_default();
        }
    };

    // `[` and `]` cycle tabs from anywhere on the page outside a text
    // field, and take focus to the new tab like the arrows do.
    let brackets = window_event_listener(ev::keydown, move |ev| {
        if ev.default_prevented() || ev.ctrl_key() || ev.meta_key() || ev.alt_key() {
            return;
        }
        let key = ev.key();
        if key != "[" && key != "]" {
            return;
        }
        if target_is_text_entry(ev.target())
            || menu.get_untracked().is_some()
            || confirm.get_untracked().is_some()
        {
            return;
        }
        if step(&key) {
            ev.prevent_default();
        }
    });
    on_cleanup(move || brackets.remove());

    let indicator = RwSignal::new(None::<(f64, f64)>);
    Effect::new(move |_| {
        studio.selected_surface_id.track();
        visible_ids.track();
        lights.track();
        strip_width.track();
        strip_ref.track();
        // Measure after keyed tabs and overflow have committed their DOM.
        request_animation_frame(move || {
            let Some(strip) = strip_ref.try_get_untracked().flatten() else {
                return;
            };
            let Some(selected) = studio.selected_surface_id.try_get_untracked() else {
                return;
            };
            let dom_id = active_tab_dom_id(selected.as_deref());
            let geometry = dom_id
                .and_then(|id| document().get_element_by_id(&id))
                .and_then(|tab| tab.parent_element())
                .map(|tab| {
                    let rect = tab.get_bounding_client_rect();
                    let origin = strip.get_bounding_client_rect();
                    (
                        rect.left() - origin.left() + 8.0,
                        (rect.width() - 16.0).max(0.0),
                    )
                });
            indicator.try_set(geometry);
        });
    });

    view! {
        <div
            node_ref=strip_ref
            class="relative flex h-full min-w-0 flex-1 items-end gap-1 self-stretch"
            on:keydown=on_keydown
        >
            <Show when=move || indicator.with(Option::is_some)>
                <span
                    class="studio-tab-indicator pointer-events-none absolute bottom-0 left-0 z-10 h-0.5 rounded-full bg-accent"
                    aria-hidden="true"
                    style=move || {
                        let (left, width) = indicator.get().unwrap_or_default();
                        format!("transform: translateX({left}px); width: {width}px")
                    }
                />
            </Show>
            <div
                node_ref=handles.tabs_ref
                role="tablist"
                aria-label="Zones"
                class="relative flex min-w-0 items-end gap-1"
            >
                <For each=move || visible_ids.get() key=|id: &String| id.clone() let:zone_id>
                    <ZoneTab zone_id=zone_id handles=handles />
                </For>
                {move || {
                    handles
                        .drop_x
                        .get()
                        .map(|x| {
                            view! {
                                <span
                                    class="pointer-events-none absolute bottom-1 top-1 w-0.5 rounded-full bg-accent"
                                    style:left=format!("{x:.1}px")
                                />
                            }
                        })
                }}
            </div>
            <Show when=move || !hidden_ids.with(Vec::is_empty)>
                <button
                    type="button"
                    class="mb-1 flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-[11px] font-medium text-fg-tertiary transition-colors hover:bg-surface-hover/40 hover:text-fg-primary"
                    aria-haspopup="menu"
                    title="More zones"
                    on:click=move |ev: web_sys::MouseEvent| {
                        if let Some(element) = listener_element(&ev) {
                            let rect = element.get_bounding_client_rect();
                            overflow_menu.set(Some((rect.left(), rect.bottom() + 4.0)));
                        }
                    }
                >
                    <Icon icon=LuChevronDown width="12px" height="12px" />
                    {move || format!("{} more", hidden_ids.with(Vec::len))}
                </button>
            </Show>
            <Show when=move || can_create.get()>
                <button
                    type="button"
                    data-drop-new-zone="true"
                    class=move || {
                        let look = match drag.look(&DropTarget::NewZone) {
                            DropLook::Idle => "",
                            DropLook::Candidate => "text-accent ring-1 ring-inset ring-accent/40",
                            DropLook::Over => "text-accent bg-accent/10 ring-2 ring-inset ring-accent",
                        };
                        format!(
                            "mb-1 ml-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-fg-tertiary transition-colors hover:bg-surface-hover/40 hover:text-accent disabled:opacity-40 {look}",
                        )
                    }
                    title="New zone"
                    aria-label="New zone"
                    disabled=move || creating.get()
                    on:click=move |_| {
                        if !creating.get_untracked() {
                            create_zone(studio, creating);
                        }
                    }
                >
                    <Icon icon=LuPlus width="14px" height="14px" />
                </button>
            </Show>
        </div>
        <ZoneTabMenu handles=handles />
        <OverflowMenu anchor=overflow_menu hidden_ids=hidden_ids handles=handles />
        <DeleteZoneConfirm
            confirm=confirm
            checking=checking
            on_delete=delete_checked
        />
    }
}

/// One zone tab: the selectable tab itself, its in-place rename field, the
/// kebab on the active tab, and the drag that reorders it.
#[component]
fn ZoneTab(zone_id: String, handles: StripHandles) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let drag = expect_context::<DragController>();
    let ws = use_context::<WsContext>();
    let id = StoredValue::new(zone_id.clone());
    let dom_id = zone_tab_dom_id(&zone_id);
    let drop_target = DropTarget::Tab(zone_id.clone());
    let drop_look = Memo::new(move |_| drag.look(&drop_target));
    let springing = Memo::new(move |_| {
        drag.charging
            .with(|charging| id.with_value(|id| charging.as_deref() == Some(id.as_str())))
    });

    let surface = Memo::new(move |_| {
        handles.lights.with(|lights| {
            lights
                .iter()
                .find(|surface| id.with_value(|id| surface.id == *id))
                .cloned()
        })
    });
    let status = Memo::new(move |_| {
        let Some(surface) = surface.get() else {
            return TabStatus::Clear;
        };
        studio.active_scene.with(|scene| match ws {
            Some(ws) => ws
                .layer_health
                .with(|map| surface_status(&surface, scene.as_ref(), map)),
            None => surface_status(&surface, scene.as_ref(), &HashMap::new()),
        })
    });
    let name = Signal::derive(move || {
        surface
            .get()
            .map(|surface| surface.name)
            .unwrap_or_default()
    });
    let color = Signal::derive(move || surface.get().and_then(|surface| surface.color));

    let is_active = Memo::new(move |_| {
        studio
            .selected_surface_id
            .with(|selected| id.with_value(|id| selected.as_deref() == Some(id.as_str())))
    });
    let renaming = Memo::new(move |_| {
        studio.zone_rename_draft.with(|draft| {
            draft
                .as_ref()
                .is_some_and(|(draft_id, _)| id.with_value(|id| draft_id == id))
        })
    });
    let is_dragged = Memo::new(move |_| {
        handles
            .dragging_id
            .with(|dragging| id.with_value(|id| dragging.as_deref() == Some(id.as_str())))
    });

    let end_drag = move |pointer_id: i32, how: PointerEnd| {
        let ended = handles
            .drag
            .try_update_value(|gesture| gesture.end(pointer_id, how))
            .flatten();
        let Some((outcome, state)) = ended else {
            return;
        };
        handles.dragging_id.set(None);
        handles.drop_x.set(None);
        if !state.dragging || outcome != GestureEnd::Commit {
            return;
        }
        // The release's click lands on this tab next; it must not select.
        handles.swallow_click.set_value(true);
        let Some(slot) = state.slot else {
            return;
        };
        let visible = handles.visible_ids.get_untracked();
        let led_ids = handles.light_ids.get_untracked();
        if let Some(target) = drag_target(&visible, &state.zone_id, slot, &led_ids) {
            commit_zone_move(studio, &state.zone_id, &target);
        }
    };
    on_cleanup(move || {
        let _ = handles.drag.try_update_value(|gesture| {
            if gesture.current().is_some_and(|state| {
                id.try_with_value(|id| state.zone_id == *id)
                    .unwrap_or(false)
            }) {
                gesture.abandon();
                handles.dragging_id.try_set(None);
                handles.drop_x.try_set(None);
            }
        });
    });

    let tab_dom_id = dom_id.clone();
    let status_id = format!("{dom_id}-status");
    let tab_view = move || {
        if renaming.get() {
            return view! { <TabRenameField zone_id=id.get_value() dom_id=tab_dom_id.clone() /> }
                .into_any();
        }
        view! {
            <button
                type="button"
                role="tab"
                id=tab_dom_id.clone()
                aria-selected=move || is_active.get().to_string()
                aria-controls=ZONE_PANEL_ID
                aria-describedby={
                    let status_id = status_id.clone();
                    move || status_description(status.get(), &status_id)
                }
                tabindex=move || if is_active.get() { "0" } else { "-1" }
                title=move || tab_title(&name.get(), status.get())
                class="flex h-full min-w-0 flex-1 touch-none select-none items-center pl-3 pr-2 text-[12px] font-medium"
                on:click=move |_| {
                    if handles.swallow_click.get_value() {
                        handles.swallow_click.set_value(false);
                        return;
                    }
                    studio.selected_surface_id.set(Some(id.get_value()));
                }
                on:dblclick=move |_| start_rename(studio, handles.lights, &id.get_value())
                on:contextmenu=move |ev: web_sys::MouseEvent| {
                    ev.prevent_default();
                    handles.menu.set(Some(MenuAnchor {
                        zone_id: id.get_value(),
                        x: f64::from(ev.client_x()),
                        y: f64::from(ev.client_y()),
                    }));
                }
                on:pointerdown=move |ev: web_sys::PointerEvent| {
                    handles.swallow_click.set_value(false);
                    if ev.button() != 0 {
                        return;
                    }
                    let Some(element) = listener_element(&ev) else {
                        return;
                    };
                    let pointer_id = ev.pointer_id();
                    let press = handles
                        .drag
                        .try_update_value(|gesture| {
                            gesture.press(pointer_id, |owner, _| holds_capture(Some(&element), owner))
                        })
                        .unwrap_or(Press::Busy);
                    match press {
                        Press::Busy => return,
                        Press::Stale(_) => {
                            handles.dragging_id.set(None);
                            handles.drop_x.set(None);
                        }
                        Press::Ready => {}
                    }
                    capture_pointer(&element, &ev);
                    let state = TabDrag {
                        zone_id: id.get_value(),
                        start_x: f64::from(ev.client_x()),
                        dragging: false,
                        slot: None,
                    };
                    handles.drag.update_value(|gesture| gesture.start(pointer_id, ev.button(), state));
                }
                on:pointermove=move |ev: web_sys::PointerEvent| {
                    let pointer_id = ev.pointer_id();
                    if handles.drag.with_value(|gesture| gesture.press_released(pointer_id, ev.buttons())) {
                        end_drag(pointer_id, PointerEnd::Up);
                        return;
                    }
                    let Some(state) = handles.drag.with_value(|gesture| gesture.state(pointer_id).cloned()) else {
                        return;
                    };
                    let x = f64::from(ev.client_x());
                    if !state.dragging && (x - state.start_x).abs() < DRAG_THRESHOLD_PX {
                        return;
                    }
                    ev.prevent_default();
                    if !state.dragging {
                        handles.dragging_id.set(Some(state.zone_id.clone()));
                    }
                    let (slot, line) = measure_slot(handles.tabs_ref, &state.zone_id, x);
                    handles.drag.update_value(|gesture| {
                        if let Some(state) = gesture.state_mut(pointer_id) {
                            state.dragging = true;
                            state.slot = slot;
                        }
                    });
                    handles.drop_x.set(line);
                }
                on:pointerup=move |ev: web_sys::PointerEvent| end_drag(ev.pointer_id(), PointerEnd::Up)
                on:pointercancel=move |ev: web_sys::PointerEvent| end_drag(ev.pointer_id(), PointerEnd::Cancel)
                on:lostpointercapture=move |ev: web_sys::PointerEvent| end_drag(ev.pointer_id(), PointerEnd::LostCapture)
            >
                <ZoneLabel name=name color=color status=status status_id=status_id.clone() />
            </button>
        }
            .into_any()
    };

    view! {
        <div
            role="presentation"
            data-zone-tab=zone_id
            class="relative flex h-8 min-w-[116px] max-w-[220px] shrink items-center rounded-t-lg transition-[background-color,color,opacity] duration-150 md:h-9"
            class=("bg-surface-base", move || is_active.get())
            class=("text-fg-primary", move || is_active.get())
            class=("text-fg-tertiary", move || !is_active.get())
            class=("hover:bg-surface-hover/30", move || !is_active.get())
            class=("hover:text-fg-secondary", move || !is_active.get())
            class=("opacity-50", move || is_dragged.get())
            class=("ring-1", move || drop_look.get() == DropLook::Candidate)
            class=("ring-2", move || drop_look.get() == DropLook::Over)
            class=("ring-inset", move || drop_look.get() != DropLook::Idle)
            class=("ring-accent/40", move || drop_look.get() == DropLook::Candidate)
            class=("ring-accent", move || drop_look.get() == DropLook::Over)
            class=("bg-accent/10", move || drop_look.get() == DropLook::Over)
        >
            {tab_view}
            // Holding a drag here opens the tab when the ring fills.
            <Show when=move || springing.get()>
                <svg
                    class="pointer-events-none absolute right-1.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 -rotate-90"
                    viewBox="0 0 16 16"
                    aria-hidden="true"
                >
                    <circle
                        cx="8"
                        cy="8"
                        r="6"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2"
                        class="text-accent-muted"
                    />
                    <circle
                        cx="8"
                        cy="8"
                        r="6"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2"
                        stroke-linecap="round"
                        pathLength="1"
                        stroke-dasharray="1"
                        class="animate-spring-fill text-accent"
                    />
                </svg>
            </Show>
            // Every tab keeps the kebab's room, so selection never resizes a
            // tab or shifts the ones after it.
            <Show
                when=move || is_active.get() && !renaming.get()
                fallback=|| view! { <span class="mr-1 h-6 w-6 shrink-0" aria-hidden="true" /> }
            >
                <button
                    type="button"
                    tabindex="-1"
                    class="mr-1 flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-fg-tertiary transition-colors hover:bg-surface-hover/50 hover:text-fg-primary"
                    title="Zone options"
                    aria-label="Zone options"
                    aria-haspopup="menu"
                    on:click=move |ev: web_sys::MouseEvent| {
                        if let Some(element) = listener_element(&ev) {
                            let rect = element.get_bounding_client_rect();
                            handles.menu.set(Some(MenuAnchor {
                                zone_id: id.get_value(),
                                x: rect.left(),
                                y: rect.bottom() + 4.0,
                            }));
                        }
                    }
                >
                    <Icon icon=LuEllipsis width="13px" height="13px" />
                </button>
            </Show>
        </div>
    }
}

/// The in-place rename field that stands in for a tab while renaming.
/// Enter or blur commits, Escape discards; focus returns to the tab.
#[component]
fn TabRenameField(zone_id: String, dom_id: String) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let input_ref = NodeRef::<html::Input>::new();
    let seed = studio
        .zone_rename_draft
        .with_untracked(|draft| draft.as_ref().map(|(_, text)| text.clone()))
        .unwrap_or_default();
    // Select the whole name a frame after mount: selecting during the
    // mount's own tick loses the selection to the value write. The
    // selection runs backward so a name longer than the tab shows its start.
    Effect::new(move |_| {
        if input_ref.get().is_some() {
            request_animation_frame(move || {
                if let Some(input) = input_ref.try_get_untracked().flatten() {
                    let _ = input.focus();
                    let end =
                        u32::try_from(input.value().encode_utf16().count()).unwrap_or(u32::MAX);
                    let _ = input.set_selection_range_with_direction(0, end, "backward");
                    input.set_scroll_left(0);
                }
            });
        }
    });
    let zone_id = StoredValue::new(zone_id);
    let dom_id = StoredValue::new(dom_id);
    let open = move || {
        studio.zone_rename_draft.with_untracked(|draft| {
            draft
                .as_ref()
                .is_some_and(|(id, _)| zone_id.with_value(|zone_id| id == zone_id))
        })
    };
    let finish = move |commit: Option<String>| {
        studio.zone_rename_draft.set(None);
        if let Some(name) = commit {
            commit_zone_rename(studio, &zone_id.get_value(), &name);
        }
        focus_soon(dom_id.get_value());
    };
    view! {
        <input
            node_ref=input_ref
            class="h-full min-w-0 flex-1 border-b border-accent-muted bg-transparent px-3 text-[12px] font-medium text-fg-primary outline-none"
            aria-label="Zone name"
            prop:value=seed
            on:input=move |ev| {
                let value = event_target_value(&ev);
                studio.zone_rename_draft.set(Some((zone_id.get_value(), value)));
            }
            on:keydown=move |ev: web_sys::KeyboardEvent| {
                match ev.key().as_str() {
                    "Enter" => {
                        ev.prevent_default();
                        finish(Some(event_target_value(&ev)));
                    }
                    "Escape" => {
                        ev.prevent_default();
                        finish(None);
                    }
                    _ => {}
                }
            }
            // Closing the field unmounts the input, and Chromium fires blur
            // on a removed element. Only commit while the draft is open, so
            // Enter cannot double-submit and Escape really discards.
            on:blur=move |ev| {
                if open() {
                    finish(Some(event_target_value(&ev)));
                }
            }
        />
    }
}

/// The per-tab menu, portaled so the Stage's slide-over cannot cover it.
#[component]
fn ZoneTabMenu(handles: StripHandles) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let menu = handles.menu;
    let colors_open = RwSignal::new(false);
    let brightness_open = RwSignal::new(false);
    let menu_ref = NodeRef::<html::Div>::new();
    // The rendered size, measured as the menu opens and as Color or
    // Brightness opens in it: rem-based widths grow with the root font
    // size, so a fixed guess can spill off the window edge.
    let size = RwSignal::new((240.0_f64, 280.0_f64));

    Effect::new(move |_| {
        if menu.get().is_some() {
            colors_open.set(false);
            brightness_open.set(false);
            request_animation_frame(move || focus_first_item(menu_ref));
        }
    });
    Effect::new(move |_| {
        menu.track();
        colors_open.track();
        brightness_open.track();
        request_animation_frame(move || {
            if let Some(panel) = menu_ref.try_get_untracked().flatten() {
                let rect = panel.get_bounding_client_rect();
                let _ = size.try_set((rect.width(), rect.height()));
            }
        });
    });

    let zone = Memo::new(move |_| {
        let anchor = menu.get()?;
        handles.lights.with(|lights| {
            lights
                .iter()
                .find(|surface| surface.id == anchor.zone_id)
                .cloned()
        })
    });
    let multi_zone = Memo::new(move |_| {
        studio.active_scene.with(|scene| {
            scene
                .as_ref()
                .is_some_and(|scene| zone_menu_offers_brightness(&scene.zones))
        })
    });
    let menu_zone_id = Signal::derive(move || {
        menu.with(|anchor| anchor.as_ref().map(|anchor| anchor.zone_id.clone()))
    });
    let listens = Memo::new(move |_| {
        let id = menu_zone_id.get();
        studio.active_scene.with(|scene| {
            scene
                .as_ref()
                .and_then(|s| s.zones.iter().find(|z| Some(z.id.to_string()) == id))
                .is_some_and(|zone| zone.audio.is_rig())
        })
    });
    let brightness = ZoneBrightness::steering(menu_zone_id);
    let shown_brightness = Signal::derive(move || {
        menu_zone_id
            .get()
            .map_or(1.0, |zone_id| brightness.shown(&zone_id))
    });
    let enabled =
        Memo::new(move |_| zone.with(|zone| zone.as_ref().is_none_or(|zone| zone.enabled)));
    let neighbors = Memo::new(move |_| {
        let Some(anchor) = menu.get() else {
            return (None, None);
        };
        let ids = handles.light_ids.get();
        (
            nudge_target(&ids, &anchor.zone_id, -1),
            nudge_target(&ids, &anchor.zone_id, 1),
        )
    });
    let delete_block = Memo::new(move |_| {
        let anchor = menu.get()?;
        studio.active_scene.with(|scene| {
            scene
                .as_ref()
                .and_then(|scene| deletable(&scene.zones, &anchor.zone_id).err())
        })
    });

    let close = move || {
        if let Some(anchor) = menu.get_untracked() {
            menu.set(None);
            focus_soon(zone_tab_dom_id(&anchor.zone_id));
        }
    };
    let act = move |action: Box<dyn FnOnce(String)>| {
        if let Some(anchor) = menu.get_untracked() {
            menu.set(None);
            action(anchor.zone_id);
        }
    };

    let item = MENU_ITEM_CLASS;

    view! {
        <Show when=move || menu.get().is_some()>
            <Portal>
                <div
                    class="fixed inset-0 z-[70]"
                    on:pointerdown=move |_| close()
                    on:contextmenu=move |ev: web_sys::MouseEvent| {
                        ev.prevent_default();
                        close();
                    }
                />
                <div
                    node_ref=menu_ref
                    role="menu"
                    aria-label="Zone options"
                    class="fixed z-[71] w-52 overflow-hidden rounded-lg border border-edge-subtle bg-surface-overlay/98 p-1 backdrop-blur-xl dropdown-glow animate-enter-down"
                    style=move || {
                        let (width, height) = size.get();
                        menu.get()
                            .map(|anchor| menu_position(anchor.x, anchor.y, width, height))
                            .unwrap_or_default()
                    }
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        match ev.key().as_str() {
                            "Escape" | "Tab" => {
                                ev.prevent_default();
                                close();
                            }
                            "ArrowDown" | "ArrowUp" | "Home" | "End" => {
                                ev.prevent_default();
                                move_item_focus(menu_ref, &ev.key());
                            }
                            _ => {}
                        }
                    }
                >
                    <button
                        type="button"
                        role="menuitem"
                        class=item
                        on:click=move |_| {
                            act(Box::new(move |zone_id| start_rename(studio, handles.lights, &zone_id)));
                        }
                    >
                        <Icon icon=LuPencil width="13px" height="13px" />
                        "Rename"
                    </button>
                    <button
                        type="button"
                        role="menuitem"
                        class=item
                        aria-expanded=move || colors_open.get().to_string()
                        on:click=move |_| colors_open.update(|open| *open = !*open)
                    >
                        <Icon icon=LuPalette width="13px" height="13px" />
                        <span class="flex-1">"Color"</span>
                        {move || {
                            zone.get()
                                .and_then(|zone| zone.color)
                                .map(|color| {
                                    view! {
                                        <span
                                            class="h-2.5 w-2.5 rounded-full"
                                            style:background-color=color
                                            aria-hidden="true"
                                        />
                                    }
                                })
                        }}
                    </button>
                    <Show when=move || colors_open.get()>
                        <ColorSwatches
                            current=Signal::derive(move || zone.get().and_then(|zone| zone.color))
                            on_pick=Callback::new(move |color: Option<String>| {
                                act(Box::new(move |zone_id| commit_zone_color(studio, &zone_id, color)));
                            })
                        />
                    </Show>
                    <button
                        type="button"
                        role="menuitemcheckbox"
                        class=item
                        aria-checked=move || enabled.get().to_string()
                        title=move || if enabled.get() { "Turn this zone off" } else { "Turn this zone on" }
                        on:click=move |_| {
                            let enabled = enabled.get_untracked();
                            act(Box::new(move |zone_id| commit_zone_enabled(studio, &zone_id, !enabled)));
                        }
                    >
                        <Icon icon=LuPower width="13px" height="13px" />
                        <span class="flex-1">"Power"</span>
                        <span class=MENU_VALUE_CLASS aria-hidden="true">
                            {move || if enabled.get() { "On" } else { "Off" }}
                        </span>
                    </button>
                    <button
                        type="button"
                        role="menuitemcheckbox"
                        class=item
                        aria-checked=move || listens.get().to_string()
                        title="Let effects in this zone react to the rig's audio"
                        on:click=move |_| {
                            let listen = !listens.get_untracked();
                            act(Box::new(move |zone_id| super::zone_controls::commit_zone_audio(studio, &zone_id, listen)));
                        }
                    >
                        <Icon icon=LuAudioLines width="13px" height="13px" />
                        <span class="flex-1">"React to audio"</span>
                        <span class=MENU_VALUE_CLASS aria-hidden="true">
                            {move || if listens.get() { "On" } else { "Off" }}
                        </span>
                    </button>
                    <Show when=move || multi_zone.get()>
                        <button
                            type="button"
                            role="menuitem"
                            class=item
                            aria-expanded=move || brightness_open.get().to_string()
                            on:click=move |_| brightness_open.update(|open| *open = !*open)
                        >
                            <Icon icon=LuSun width="13px" height="13px" />
                            <span class="flex-1">"Brightness"</span>
                            // The open slider carries its own readout.
                            <span
                                class=MENU_VALUE_CLASS
                                class:invisible=move || brightness_open.get()
                                aria-hidden="true"
                            >
                                {move || format!("{}%", brightness_percent(shown_brightness.get()))}
                            </span>
                        </button>
                        <Show when=move || brightness_open.get()>
                            <div
                                class="-mx-0.5"
                                class=(OFF_DIM, move || !enabled.get())
                                data-zone-brightness=""
                                on:keydown=move |ev: web_sys::KeyboardEvent| {
                                    let in_entry = ev
                                        .target()
                                        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
                                        .is_some_and(|input| input.type_() == "text");
                                    if menu_slider_keeps_key(&ev.key(), ev.shift_key(), in_entry) {
                                        ev.stop_propagation();
                                    }
                                    if !in_entry {
                                        brightness.key_down(&ev);
                                    }
                                }
                                on:keyup=move |ev| brightness.key_up(&ev, menu_zone_id.get_untracked().as_deref())
                                on:focusout=move |_| brightness.blur(menu_zone_id.get_untracked().as_deref())
                            >
                                <ValueSlider
                                    label=Signal::derive(move || {
                                        format!("{} brightness", zone.get().map(|zone| zone.name).unwrap_or_default())
                                    })
                                    value=shown_brightness
                                    range=ValueRange { min: 0.0, max: 1.0, step: 0.01 }
                                    format=ValueFormat::percent()
                                    default=Some(1.0)
                                    on_input=Some(Callback::new(move |value: f32| {
                                        if let Some(zone_id) = menu_zone_id.get_untracked() {
                                            brightness.input(&zone_id, value);
                                        }
                                    }))
                                    on_commit=Some(Callback::new(move |_: f32| {
                                        brightness.let_go(menu_zone_id.get_untracked().as_deref());
                                    }))
                                    label_class="sr-only"
                                />
                            </div>
                        </Show>
                    </Show>
                    <button
                        type="button"
                        role="menuitem"
                        class=item
                        disabled=move || neighbors.get().0.is_none()
                        on:click=move |_| {
                            if let Some(target) = neighbors.get_untracked().0 {
                                act(Box::new(move |zone_id| commit_zone_move(studio, &zone_id, &target)));
                            }
                        }
                    >
                        <Icon icon=LuChevronLeft width="13px" height="13px" />
                        "Move left"
                    </button>
                    <button
                        type="button"
                        role="menuitem"
                        class=item
                        disabled=move || neighbors.get().1.is_none()
                        on:click=move |_| {
                            if let Some(target) = neighbors.get_untracked().1 {
                                act(Box::new(move |zone_id| commit_zone_move(studio, &zone_id, &target)));
                            }
                        }
                    >
                        <Icon icon=LuChevronRight width="13px" height="13px" />
                        "Move right"
                    </button>
                    <div class="my-1 h-px bg-edge-subtle/60" role="separator" />
                    <button
                        type="button"
                        role="menuitem"
                        class=MENU_DANGER_CLASS
                        disabled=move || delete_block.get().is_some()
                        title=move || delete_block.get().map(|block| block.reason())
                        on:click=move |_| {
                            act(Box::new(move |zone_id| handles.request_delete.run(zone_id)));
                        }
                    >
                        <Icon icon=LuTrash2 width="13px" height="13px" />
                        "Delete zone"
                    </button>
                </div>
            </Portal>
        </Show>
    }
}

/// The Color item's swatches: the identity presets, a custom pick, and
/// "None" to clear.
#[component]
fn ColorSwatches(
    current: Signal<Option<String>>,
    on_pick: Callback<Option<String>>,
) -> impl IntoView {
    view! {
        <div class="grid grid-cols-5 gap-1.5 px-2.5 pb-2 pt-1">
            {ZONE_COLOR_PRESETS
                .iter()
                .map(|(label, hex)| {
                    let hex = (*hex).to_owned();
                    let probe = hex.clone();
                    let pick = hex.clone();
                    view! {
                        <button
                            type="button"
                            role="menuitemradio"
                            class="h-6 w-6 rounded-full border border-edge-subtle/70 ring-accent ring-offset-1 ring-offset-surface-overlay transition-transform hover:scale-110"
                            class=("ring-2", move || current.get().is_some_and(|c| c.eq_ignore_ascii_case(&probe)))
                            style:background-color=hex
                            title=*label
                            aria-label=*label
                            on:click=move |_| on_pick.run(Some(pick.clone()))
                        />
                    }
                })
                .collect_view()}
            <label
                class="relative flex h-6 w-6 cursor-pointer items-center justify-center rounded-full border border-dashed border-edge-default text-fg-tertiary hover:text-fg-primary"
                title="Custom color"
            >
                <Icon icon=LuPlus width="11px" height="11px" />
                <input
                    type="color"
                    class="absolute inset-0 cursor-pointer opacity-0"
                    aria-label="Custom color"
                    prop:value=move || current.get().unwrap_or_else(|| "#e135ff".to_owned())
                    on:change=move |ev| on_pick.run(Some(event_target_value(&ev)))
                />
            </label>
            <button
                type="button"
                role="menuitem"
                class="col-span-4 flex h-6 items-center rounded-md px-1.5 text-[11px] text-fg-tertiary transition-colors hover:text-fg-primary"
                on:click=move |_| on_pick.run(None)
            >
                "No color"
            </button>
        </div>
    }
}

/// The confirmation before deleting a zone that takes something with it: an
/// alert dialog that opens on "Keep zone", keeps the zone on Escape or a
/// backdrop click, traps Tab between its two choices, and hands focus back to
/// the strip when it closes. `on_delete` hears the zone and what the person
/// read; when more goes with the zone by then, the dialog says so and asks
/// again, back on "Keep zone".
#[component]
fn DeleteZoneConfirm(
    confirm: RwSignal<Option<(String, DeletePrompt)>>,
    /// The check of a delete that is out. Keeping the zone calls it off.
    checking: RwSignal<Option<u64>>,
    on_delete: Callback<(String, Option<DeletePrompt>)>,
) -> impl IntoView {
    let keep_ref = NodeRef::<html::Button>::new();
    let delete_ref = NodeRef::<html::Button>::new();
    Effect::new(move |_| {
        if confirm.with(Option::is_some) {
            request_animation_frame(move || {
                if let Some(keep) = keep_ref.try_get_untracked().flatten() {
                    let _ = keep.focus();
                }
            });
        }
    });
    let keep = move || {
        if let Some((zone_id, _)) = confirm.get_untracked() {
            checking.set(None);
            confirm.set(None);
            focus_soon(zone_tab_dom_id(&zone_id));
        }
    };
    let delete = move || {
        if let Some((zone_id, asked)) = confirm.get_untracked() {
            // Disabling the focused button sends keyboard input to the page.
            // Keep Escape inside the dialog while the scene check runs.
            if let Some(keep) = keep_ref.get_untracked() {
                let _ = keep.focus();
            }
            on_delete.run((zone_id, Some(asked)));
        }
    };
    let on_keydown = move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
        "Escape" => {
            ev.prevent_default();
            ev.stop_propagation();
            keep();
        }
        "Tab" => {
            ev.prevent_default();
            let on_keep = keep_ref.get_untracked().is_some_and(|keep| {
                let keep: &web_sys::Element = &keep;
                document().active_element().as_ref() == Some(keep)
            });
            let target = if on_keep && checking.get_untracked().is_none() {
                delete_ref.get_untracked()
            } else {
                keep_ref.get_untracked()
            };
            if let Some(target) = target {
                let _ = target.focus();
            }
        }
        _ => {}
    };
    view! {
        <Show when=move || confirm.with(Option::is_some)>
            <Portal>
                <div class="fixed inset-0 z-[80] grid place-items-center p-4 animate-enter-fade">
                    <div class="absolute inset-0 bg-black/60 backdrop-blur-sm" on:click=move |_| keep() />
                    <div
                        role="alertdialog"
                        aria-modal="true"
                        aria-labelledby="zone-delete-title"
                        aria-describedby="zone-delete-detail"
                        class="relative rounded-xl border border-edge-subtle bg-surface-raised p-5 animate-enter-scale"
                        style="width: min(24rem, calc(100vw - 2rem))"
                        on:keydown=on_keydown
                    >
                        <h2 id="zone-delete-title" class="text-sm font-medium text-fg-primary">
                            {move || confirm.get().map(|(_, prompt)| prompt.title)}
                        </h2>
                        <p
                            id="zone-delete-detail"
                            class="mb-4 mt-1.5 text-xs text-fg-secondary"
                            aria-live="assertive"
                        >
                            {move || confirm.get().map(|(_, prompt)| prompt.detail)}
                        </p>
                        <div class="flex justify-end gap-2">
                            <button
                                node_ref=keep_ref
                                type="button"
                                class="btn-press rounded-lg border border-edge-subtle px-3 py-2 text-xs text-fg-secondary"
                                on:click=move |_| keep()
                            >
                                "Keep zone"
                            </button>
                            <button
                                node_ref=delete_ref
                                type="button"
                                class="btn-press rounded-lg border border-status-error/30 bg-status-error/10 px-3 py-2 text-xs text-status-error disabled:cursor-wait disabled:opacity-50"
                                disabled=move || checking.get().is_some()
                                on:click=move |_| delete()
                            >
                                "Delete zone"
                            </button>
                        </div>
                    </div>
                </div>
            </Portal>
        </Show>
    }
}

/// The "N more" menu of tabs folded off the end of the strip.
#[component]
fn OverflowMenu(
    anchor: RwSignal<Option<(f64, f64)>>,
    hidden_ids: Memo<Vec<String>>,
    handles: StripHandles,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let ws = use_context::<WsContext>();
    let menu_ref = NodeRef::<html::Div>::new();
    Effect::new(move |_| {
        if anchor.get().is_some() {
            request_animation_frame(move || focus_first_item(menu_ref));
        }
    });
    let rows = Memo::new(move |_| {
        let hidden = hidden_ids.get();
        let surfaces = handles.lights.with(|lights| {
            hidden
                .iter()
                .filter_map(|id| lights.iter().find(|surface| surface.id == *id).cloned())
                .collect::<Vec<_>>()
        });
        // A folded tab reports the same status its tab would.
        studio.active_scene.with(|scene| {
            surfaces
                .into_iter()
                .map(|surface| {
                    let status = match ws {
                        Some(ws) => ws
                            .layer_health
                            .with(|map| surface_status(&surface, scene.as_ref(), map)),
                        None => surface_status(&surface, scene.as_ref(), &HashMap::new()),
                    };
                    (surface, status)
                })
                .collect::<Vec<_>>()
        })
    });
    let ambient_hue = crate::ambient::hue_style();
    view! {
        <Show when=move || anchor.get().is_some()>
            <Portal>
                <div class="fixed inset-0 z-[70]" on:pointerdown=move |_| anchor.set(None) />
                <div
                    node_ref=menu_ref
                    role="menu"
                    aria-label="More zones"
                    class="ambient-scroll fixed z-[71] max-h-80 w-56 overflow-y-auto rounded-lg border border-edge-subtle bg-surface-overlay/98 p-1 backdrop-blur-xl dropdown-glow animate-enter-down"
                    style=move || {
                        let position = anchor
                            .get()
                            .map(|(x, y)| menu_position(x, y, 224.0, 320.0))
                            .unwrap_or_default();
                        format!("{position}; --ambient-hue: {}", ambient_hue())
                    }
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        match ev.key().as_str() {
                            "Escape" | "Tab" => {
                                ev.prevent_default();
                                anchor.set(None);
                            }
                            "ArrowDown" | "ArrowUp" | "Home" | "End" => {
                                ev.prevent_default();
                                move_item_focus(menu_ref, &ev.key());
                            }
                            _ => {}
                        }
                    }
                >
                    {move || {
                        rows.get()
                            .into_iter()
                            .map(|(surface, status)| {
                                let id = surface.id.clone();
                                let title = tab_title(&surface.name, status);
                                view! {
                                    <button
                                        type="button"
                                        role="menuitem"
                                        class="dropdown-option flex w-full items-center rounded-md px-2.5 py-1.5 text-left text-[12px] text-fg-secondary transition-colors hover:text-fg-primary"
                                        title=title
                                        on:click=move |_| {
                                            anchor.set(None);
                                            let dom_id = zone_tab_dom_id(&id);
                                            studio.selected_surface_id.set(Some(id.clone()));
                                            focus_soon(dom_id);
                                        }
                                    >
                                        <ZoneLabel
                                            name=Signal::stored(surface.name)
                                            color=Signal::stored(surface.color)
                                            status=Signal::stored(status)
                                        />
                                    </button>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Portal>
        </Show>
    }
}

/// Put a zone's tab into rename mode, seeded with its shown name.
fn start_rename(studio: StudioContext, lights: Memo<Vec<Surface>>, zone_id: &str) {
    let name = lights.with_untracked(|lights| {
        lights
            .iter()
            .find(|surface| surface.id == zone_id)
            .map(|surface| surface.name.clone())
    });
    if let Some(name) = name {
        studio
            .zone_rename_draft
            .set(Some((zone_id.to_owned(), name)));
    }
}

/// Where a drag at `x` would drop among the visible tabs other than
/// `dragged`: the insertion slot, and the drop line's offset inside the
/// tablist.
fn measure_slot(
    tabs_ref: NodeRef<html::Div>,
    dragged: &str,
    x: f64,
) -> (Option<usize>, Option<f64>) {
    let Some(container) = tabs_ref.get_untracked() else {
        return (None, None);
    };
    let origin = container.get_bounding_client_rect().left();
    let Ok(nodes) = container.query_selector_all("[data-zone-tab]") else {
        return (None, None);
    };
    let mut others = Vec::new();
    for index in 0..nodes.length() {
        let Some(element) = nodes
            .get(index)
            .and_then(|node| node.dyn_into::<web_sys::Element>().ok())
        else {
            continue;
        };
        if element.get_attribute("data-zone-tab").as_deref() == Some(dragged) {
            continue;
        }
        let rect = element.get_bounding_client_rect();
        others.push((rect.left(), rect.right()));
    }
    if others.is_empty() {
        return (None, None);
    }
    let centers: Vec<f64> = others
        .iter()
        .map(|(left, right)| f64::midpoint(*left, *right))
        .collect();
    let slot = drop_slot(x, &centers);
    let line = others
        .get(slot)
        .map(|(left, _)| left - TAB_GAP_PX / 2.0 - 1.0)
        .or_else(|| {
            others
                .last()
                .map(|(_, right)| right + TAB_GAP_PX / 2.0 - 1.0)
        })
        .map(|line| line - origin);
    (Some(slot), line)
}

/// Inline position for a portaled menu opened at `(x, y)`, kept on screen.
pub(super) fn menu_position(x: f64, y: f64, width: f64, height: f64) -> String {
    let window = window();
    let viewport = |value: Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>, fallback: f64| {
        value
            .ok()
            .and_then(|value| value.as_f64())
            .unwrap_or(fallback)
    };
    let view_width = viewport(window.inner_width(), 1280.0);
    let view_height = viewport(window.inner_height(), 800.0);
    let left = x.min(view_width - width - 8.0).max(8.0);
    let top = y.min(view_height - height - 8.0).max(8.0);
    format!("left: {left:.0}px; top: {top:.0}px")
}

fn menu_items(menu_ref: NodeRef<html::Div>) -> Vec<web_sys::HtmlElement> {
    // Menus read this from a deferred frame, which can land after the
    // menu's view is gone.
    let Some(menu) = menu_ref.try_get_untracked().flatten() else {
        return Vec::new();
    };
    let Ok(nodes) = menu.query_selector_all(
        "[role=menuitem]:not([disabled]), [role=menuitemradio]:not([disabled]), \
         [role=menuitemcheckbox]:not([disabled]), [data-zone-brightness] input[type=range], \
         [data-zone-brightness] [data-value-reset]:not(.invisible), \
         [data-zone-brightness] [data-value-readout]",
    ) else {
        return Vec::new();
    };
    (0..nodes.length())
        .filter_map(|index| nodes.get(index))
        .filter_map(|node| node.dyn_into::<web_sys::HtmlElement>().ok())
        .collect()
}

pub(super) fn focus_first_item(menu_ref: NodeRef<html::Div>) {
    if let Some(first) = menu_items(menu_ref).first() {
        let _ = first.focus();
    }
}

pub(super) fn move_item_focus(menu_ref: NodeRef<html::Div>, key: &str) {
    let items = menu_items(menu_ref);
    let active = document().active_element();
    let current = items.iter().position(|item| {
        let item: &web_sys::Element = item;
        active.as_ref() == Some(item)
    });
    let last = items.len().saturating_sub(1);
    let next = match key {
        "ArrowDown" => current.map_or(0, |i| if i >= last { 0 } else { i + 1 }),
        "ArrowUp" => current.map_or(last, |i| if i == 0 { last } else { i - 1 }),
        "Home" => 0,
        _ => last,
    };
    if let Some(item) = items.get(next) {
        let _ = item.focus();
    }
}

/// Track an element's content width in `width` with a `ResizeObserver`.
fn observe_width(target: NodeRef<html::Div>, width: RwSignal<f64>) {
    type Observer = (web_sys::ResizeObserver, Closure<dyn FnMut(js_sys::Array)>);
    let observer: StoredValue<Option<Observer>, LocalStorage> = StoredValue::new_local(None);
    Effect::new(move |_| {
        let Some(element) = target.get() else {
            return;
        };
        if observer.with_value(Option::is_some) {
            return;
        }
        let callback = Closure::<dyn FnMut(js_sys::Array)>::new(move |entries: js_sys::Array| {
            let Ok(entry) = entries.get(0).dyn_into::<web_sys::ResizeObserverEntry>() else {
                return;
            };
            width.try_set(entry.content_rect().width());
        });
        let Ok(resize) = web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()) else {
            return;
        };
        let element: &web_sys::Element = &element;
        resize.observe(element);
        observer.set_value(Some((resize, callback)));
    });
    on_cleanup(move || {
        if let Some((resize, _callback)) = observer.try_update_value(Option::take).flatten() {
            resize.disconnect();
        }
    });
}
