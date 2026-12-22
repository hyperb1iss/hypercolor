//! Studio docks the layer editor beside or below the live Stage.

use hypercolor_leptos_ext::events::target_is_text_entry;
use leptos::ev;
use leptos::prelude::*;
use leptos_icons::Icon;
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::layer_panel::{LayerAddDone, LayerHistoryHost, LayerPanel};
use crate::components::zone_tabs::ZoneDot;
use crate::icons::*;
use crate::zones::shown::scene_note;

use super::StudioContext;
use super::history::{AddOutcome, LayerAdd};
use super::layer_target::ShowingStrip;

pub(super) const COMPOSITION_PANEL_ID: &str = "studio-composition-panel";
pub(super) const COMPOSITION_TRIGGER_ID: &str = "studio-composition-trigger";

/// Keep controls mounted across layout changes and inert when closed.
#[component]
pub fn CompositionPanel(
    stage_height: RwSignal<f64>,
    #[prop(into)] active_scene: Signal<Option<api::SceneDocument>>,
    selected_zone_id: ReadSignal<Option<String>>,
    set_selected_zone_id: WriteSignal<Option<String>>,
    #[prop(into)] surface_label: Signal<Option<String>>,
    layers_resource: LocalResource<api::ApiResult<api::LayerStackResponse>>,
    on_layers_mutated: Callback<()>,
) -> impl IntoView {
    let studio = expect_context::<StudioContext>();
    let open = studio.composition_open;
    let panel_ref = NodeRef::<leptos::html::Aside>::new();
    let close_ref = NodeRef::<leptos::html::Button>::new();

    // Focus follows the disclosure without stealing it back from a control
    // elsewhere in Studio when the panel closes.
    Effect::new(move |previous: Option<bool>| {
        let is_open = open.get();
        if is_open && previous == Some(false) {
            request_animation_frame(move || {
                if open.try_get_untracked() == Some(true)
                    && let Some(button) = close_ref.try_get_untracked().flatten()
                {
                    let options = web_sys::FocusOptions::new();
                    options.set_prevent_scroll(true);
                    let _ = button.focus_with_options(&options);
                }
            });
        }
        is_open
    });
    let close = move || {
        let focused_in_panel = panel_ref.get_untracked().is_some_and(|panel| {
            document()
                .active_element()
                .is_some_and(|active| panel.contains(Some(&active)))
        });
        if focused_in_panel
            && let Some(trigger) = document()
                .get_element_by_id(COMPOSITION_TRIGGER_ID)
                .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let options = web_sys::FocusOptions::new();
            options.set_prevent_scroll(true);
            let _ = trigger.focus_with_options(&options);
        }
        open.set(false);
    };

    // The chip that opens the panel calls a selection of screens their
    // face settings and a zone's stack its layers; the header says the
    // same, and names the screens in place of the zone.
    let screen_title = Memo::new(move |_| {
        studio
            .screens
            .panel
            .with(|panel| panel.as_ref().map(|panel| panel.title.clone()))
    });
    let is_screen = Memo::new(move |_| screen_title.with(Option::is_some));

    // The zone's identity color, for the dot beside its name.
    let zone_color = Memo::new(move |_| {
        let selected = selected_zone_id.get()?;
        active_scene.with(|scene| {
            scene
                .as_ref()?
                .zones
                .iter()
                .find(|zone| zone.id.to_string() == selected)
                .and_then(|zone| zone.color.clone())
        })
    });
    // The scene these layers belong to, named when the picker names
    // another, and marked when it is locked.
    let scene = Memo::new(move |_| {
        active_scene.with(|live| {
            let live = live.as_ref()?;
            if is_screen.get() {
                return studio.screens.scene_note(live);
            }
            let selected = selected_zone_id.get()?;
            let zone = live
                .zones
                .iter()
                .find(|zone| zone.id.to_string() == selected)?;
            scene_note(zone.scene.as_ref(), Some(live))
        })
    });
    let layer_targets = studio.targets.host(studio);
    let screen_host = studio.screens.host(studio);
    // Adding, removing, and reordering a layer are steps of Studio's
    // history, as a change of what a layer applies to already is.
    let history = studio.history;
    let layer_history = LayerHistoryHost {
        add: Callback::new(
            move |(zone_id, request, lands_on, done): (
                String,
                api::CreateLayerRequest,
                String,
                LayerAddDone,
            )| {
                let name = request.name.clone().unwrap_or_else(|| "Layer".to_owned());
                let add = LayerAdd {
                    zone_id,
                    request,
                    lands_on: vec![lands_on],
                };
                history.add_layers(
                    name,
                    vec![add],
                    Box::new(move |outcome: AddOutcome| done(!outcome.landed.is_empty())),
                );
            },
        ),
        remove: Callback::new(move |(zone_id, layer_id, name)| {
            history.remove_layer(zone_id, layer_id, name);
        }),
        reorder: Callback::new(move |(zone_id, group, layer_id, delta, name)| {
            history.reorder_layer(zone_id, group, layer_id, delta, name);
        }),
    };

    // Escape closes the panel while it is open, unless a text field owns
    // the key (a rename in the rail cancels with Escape too) or a target
    // is being chosen, in its editor or on the canvas, which ends first.
    // The handle is removed with the page so the listener never outlives
    // its signals.
    let keydown = window_event_listener(ev::keydown, move |event| {
        if open.get_untracked()
            && event.key() == "Escape"
            && !event.default_prevented()
            && !target_is_text_entry(event.target())
            && studio.targets.editor.with_untracked(Option::is_none)
            && studio.targets.pick.with_untracked(Option::is_none)
        {
            close();
        }
    });
    on_cleanup(move || keydown.remove());

    view! {
        <aside
            node_ref=panel_ref
            id=COMPOSITION_PANEL_ID
            aria-label="Composition"
            aria-hidden=move || (!open.get()).to_string()
            class="studio-composition-panel absolute right-0 bottom-0 z-40 flex h-[calc(100%-var(--stage-h))] w-full flex-col
                   border-t border-edge-subtle bg-surface-base @min-[860px]:h-full @min-[860px]:w-[380px] @min-[860px]:border-t-0 @min-[860px]:border-l"
            class=("@max-[860px]:translate-y-full", move || !open.get())
            class=("@min-[860px]:translate-x-full", move || !open.get())
            inert=move || (!open.get()).then_some("")
        >
            <StageDivider stage_height=stage_height />
            // The header names the panel in the words of the chip that
            // opened it, then the zone or screen whose stack it holds, and
            // takes the Stage header's padding and line box so the two
            // rules meet when the panel docks beside it.
            <div class="flex shrink-0 items-center justify-between gap-3 border-b border-edge-subtle/60 py-3 pl-4 pr-3">
                <h2 class="flex min-w-0 items-center gap-2">
                    <span class="flex shrink-0 text-accent/75">
                        <Icon icon=LuLayers width="13px" height="13px" />
                    </span>
                    // The chip's own box, borders and all. The line height
                    // sits on the span because the global heading rule is
                    // unlayered and outranks a utility on the `h2` itself.
                    <span class="shrink-0 border border-transparent py-1.5 text-[12px] font-semibold leading-normal text-fg-primary">
                        {move || if is_screen.get() { "Face settings" } else { "Layers" }}
                    </span>
                    {move || screen_title.get().or_else(|| surface_label.get()).map(|name| view! {
                        <span class="flex min-w-0 items-center gap-1.5 border-l border-edge-subtle pl-2 text-[12px] font-normal leading-normal text-fg-tertiary">
                            <Show
                                when=move || !is_screen.get()
                                fallback=|| view! {
                                    <span class="flex shrink-0">
                                        <Icon icon=LuMonitor width="12px" height="12px" />
                                    </span>
                                }
                            >
                                <ZoneDot color=zone_color />
                            </Show>
                            <span class="truncate" data-composition-subject="">{name}</span>
                        </span>
                    })}
                    {move || scene.get().map(|note| view! {
                        <span
                            class="flex min-w-0 items-center gap-1.5 border-l border-edge-subtle pl-2 text-[12px] font-normal leading-normal text-fg-tertiary"
                            title=note.title()
                            data-composition-scene=""
                        >
                            {note.refusal.is_some().then(|| view! {
                                <span class="flex shrink-0 text-status-warning">
                                    <Icon icon=LuLock width="11px" height="11px" />
                                </span>
                            })}
                            <span class="truncate" aria-hidden="true">{note.name.clone()}</span>
                            <span class="sr-only">{note.title()}</span>
                        </span>
                    })}
                </h2>
                <button
                    node_ref=close_ref
                    type="button"
                    class="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-fg-tertiary btn-press hover:bg-surface-hover/40 hover:text-fg-primary pointer-coarse:h-11 pointer-coarse:w-11"
                    title="Close the composition panel"
                    on:click=move |_| close()
                >
                    <Icon icon=LuX width="14px" height="14px" />
                </button>
            </div>
            <ShowingStrip />
            <div class="scrollbar-none min-h-0 flex-1 overflow-y-auto px-4 pb-6">
                <LayerPanel
                    active_scene=active_scene
                    selected_zone_id=selected_zone_id
                    set_selected_zone_id=set_selected_zone_id
                    surface_label=surface_label
                    layers_resource=layers_resource
                    on_layers_mutated=on_layers_mutated
                    targets=layer_targets
                    screens=screen_host
                    history=layer_history
                />
            </div>
        </aside>
    }
}

/// Resize the two rows without changing the layout's saved coordinates.
#[component]
fn StageDivider(stage_height: RwSignal<f64>) -> impl IntoView {
    use crate::pointer_gesture::{
        GestureEnd, PointerEnd, PointerGesture, Press, capture_pointer, holds_capture,
        suppress_press_defaults,
    };

    const MIN: f64 = 40.0;
    const MAX: f64 = 70.0;
    let handle = NodeRef::<leptos::html::Div>::new();
    let drag = StoredValue::new(PointerGesture::<(f64, i32, f64)>::new());
    let finish = move |ev: web_sys::PointerEvent, how| {
        if let Some((GestureEnd::Cancel, (height, _, _))) = drag
            .try_update_value(|g| g.end(ev.pointer_id(), how))
            .flatten()
        {
            stage_height.set(height);
        }
    };
    view! {
        <div
            node_ref=handle
            role="separator"
            aria-label="Stage height"
            aria-orientation="horizontal"
            aria-valuemin=MIN
            aria-valuemax=MAX
            aria-valuenow=move || stage_height.get().round()
            tabindex="0"
            class="flex h-5 shrink-0 cursor-row-resize touch-none items-center justify-center text-fg-tertiary hover:text-accent @min-[860px]:hidden"
            on:keydown=move |ev: web_sys::KeyboardEvent| {
                let next = match ev.key().as_str() {
                    "ArrowUp" => stage_height.get_untracked() - 5.0,
                    "ArrowDown" => stage_height.get_untracked() + 5.0,
                    "Home" => MIN,
                    "End" => MAX,
                    _ => return,
                };
                ev.prevent_default();
                stage_height.set(next.clamp(MIN, MAX));
            }
            on:pointerdown=move |ev: web_sys::PointerEvent| {
                if ev.button() != 0 { return; }
                let Some(divider) = handle.get_untracked() else { return };
                let divider: web_sys::Element = divider.into();
                let Some(slot) = divider.parent_element().and_then(|p| p.parent_element()) else { return };
                let id = ev.pointer_id();
                suppress_press_defaults(&ev);
                drag.update_value(|g| {
                    match g.press(id, |owner, _| holds_capture(Some(&divider), owner)) {
                        Press::Busy => return,
                        Press::Stale((height, _, _)) => stage_height.set(height),
                        Press::Ready => {}
                    }
                    capture_pointer(&divider, &ev);
                    g.start(id, ev.button(), (stage_height.get_untracked(), ev.client_y(), f64::from(slot.client_height())));
                });
            }
            on:pointermove=move |ev: web_sys::PointerEvent| {
                if drag.with_value(|g| g.press_released(ev.pointer_id(), ev.buttons())) {
                    finish(ev, PointerEnd::Up);
                } else if let Some((start, y, height)) = drag.with_value(|g| g.state(ev.pointer_id()).copied()) {
                    let delta = 100.0 * f64::from(ev.client_y() - y) / height;
                    stage_height.set((start + delta).clamp(MIN, MAX));
                }
            }
            on:pointerup=move |ev| finish(ev, PointerEnd::Up)
            on:pointercancel=move |ev| finish(ev, PointerEnd::Cancel)
            on:lostpointercapture=move |ev| finish(ev, PointerEnd::LostCapture)
        >
            <span class="pointer-events-none h-1 w-12 rounded-full bg-current" />
        </div>
    }
}
