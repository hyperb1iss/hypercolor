//! A searchable dropdown of the component library: fans, strips, and coolers
//! whose shape is already known.

use std::time::Duration;

use hypercolor_leptos_ext::events::{Input, document as browser_document, target_closest};
use hypercolor_leptos_ext::prelude::{
    TimeoutHandle as BrowserTimeoutHandle, set_timeout as browser_set_timeout,
    viewport_height as browser_viewport_height, viewport_width as browser_viewport_width,
};
use leptos::{ev, portal::Portal, prelude::*};
use leptos_icons::Icon;
use leptos_use_event_listener::{UseEventListenerOptions, use_event_listener_with_options};
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::attachment_panel::channels::component_name;
use crate::components::device_card::ACTION_BUTTON;
use crate::icons::*;

/// The icon for a kind of component.
fn category_icon(category: &str) -> icondata::Icon {
    match category {
        "fan" | "aio" | "ring" | "heatsink" => LuCircleDot,
        "strip" | "radiator" | "case" | "strimer" => LuMinus,
        "matrix" => LuGrid2x2,
        _ => LuCircle,
    }
}

// ── Outside click handler ───────────────────────────────────────────────────

/// Close the picker when a press lands outside it. Pointer, not mouse: a
/// press that starts a drag cancels `pointerdown`, which suppresses
/// `mousedown`.
fn install_outside_click_handler(set_open: WriteSignal<bool>) {
    let Some(doc) = browser_document() else {
        return;
    };

    let _ = use_event_listener_with_options(
        doc,
        ev::pointerdown,
        move |ev: leptos::ev::PointerEvent| {
            let inside = ev.target().is_some_and(|target| {
                target_closest(Some(target), ".component-picker, .component-picker-panel")
            });

            if !inside {
                set_open.set(false);
            }
        },
        UseEventListenerOptions::default(),
    );
}

#[component]
fn ComponentPickerDismissHandler(set_open: WriteSignal<bool>) -> impl IntoView {
    install_outside_click_handler(set_open);
}

fn dropdown_panel_style(trigger: Option<web_sys::HtmlButtonElement>) -> String {
    trigger
        .map(|el| {
            let rect = el.get_bounding_client_rect();
            let vw = browser_viewport_width(rect.right());
            let vh = browser_viewport_height(rect.bottom());

            let margin = 12.0;
            let width = rect.width().max(300.0);
            let max_left = (vw - width - margin).max(margin);
            let left = rect.left().clamp(margin, max_left);
            let below = (vh - rect.bottom() - margin).max(0.0);
            let above = (rect.top() - margin).max(0.0);
            let open_up = below < 180.0 && above > below;
            let max_h = (if open_up { above } else { below }).clamp(120.0, 340.0);

            if open_up {
                let bottom = (vh - rect.top() + 4.0).max(margin);
                format!("left: {left}px; bottom: {bottom}px; width: {width}px; max-height: {max_h}px; z-index: 9999")
            } else {
                let top = (rect.bottom() + 4.0).max(margin);
                format!("top: {top}px; left: {left}px; width: {width}px; max-height: {max_h}px; z-index: 9999")
            }
        })
        .unwrap_or_default()
}

pub fn filter_components(
    components: &[api::TemplateSummary],
    term: &str,
) -> Vec<api::TemplateSummary> {
    let normalized = term.trim().to_lowercase();
    let mut results: Vec<_> = if normalized.is_empty() {
        components.to_vec()
    } else {
        components
            .iter()
            .filter(|template| {
                template.name.to_lowercase().contains(&normalized)
                    || template.vendor.to_lowercase().contains(&normalized)
                    || template
                        .category
                        .as_str()
                        .to_lowercase()
                        .contains(&normalized)
                    || template.description.to_lowercase().contains(&normalized)
                    || template
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&normalized))
            })
            .cloned()
            .collect()
    };
    results.sort_by(|left, right| {
        left.vendor
            .cmp(&right.vendor)
            .then_with(|| left.name.cmp(&right.name))
    });
    results
}

pub fn selected_result_index(
    results: &[api::TemplateSummary],
    selected_template_id: Option<&str>,
) -> Option<usize> {
    let selected_template_id = selected_template_id?;
    results
        .iter()
        .position(|template| template.id == selected_template_id)
}

fn restore_selected_component_scroll(
    list_ref: NodeRef<leptos::html::Div>,
    selected_template_id: Option<String>,
) {
    let Some(selected_template_id) = selected_template_id else {
        return;
    };
    let Some(list_el) = list_ref.get() else {
        return;
    };

    let items = list_el.get_elements_by_tag_name("button");
    for index in 0..items.length() {
        let Some(item) = items.item(index) else {
            continue;
        };
        if item.get_attribute("data-template-id").as_deref() == Some(selected_template_id.as_str())
        {
            item.scroll_into_view();
            break;
        }
    }
}

/// Move focus to the next or previous result, or back to the search field
/// from the first one.
fn step_focus(
    list_ref: NodeRef<leptos::html::Div>,
    search_ref: NodeRef<leptos::html::Input>,
    forward: bool,
) {
    let Some(list) = list_ref.get_untracked() else {
        return;
    };
    let items = list.get_elements_by_tag_name("button");
    let active = browser_document().and_then(|doc| doc.active_element());
    let current = (0..items.length()).find(|index| items.item(*index).as_ref() == active.as_ref());
    let next = match (current, forward) {
        (None, true) => Some(0),
        (Some(index), true) => Some((index + 1).min(items.length().saturating_sub(1))),
        (Some(index), false) => index.checked_sub(1),
        (None, false) => None,
    };
    let target = next
        .and_then(|index| items.item(index))
        .and_then(|item| item.dyn_into::<web_sys::HtmlElement>().ok());
    if let Some(item) = target {
        let _ = item.focus();
    } else if let Some(search) = search_ref.get_untracked() {
        let _ = search.focus();
    }
}

// ── Picker component ────────────────────────────────────────────────────────

/// A button that opens the component library. Picking a component calls
/// `on_select` with its template ID and name.
#[component]
pub fn ComponentPicker(
    components: Vec<api::TemplateSummary>,
    #[prop(into)] on_select: Callback<(String, String)>,
) -> impl IntoView {
    let (open, set_open) = signal(false);
    let (search, set_search) = signal(String::new());
    let (selected_template_id, set_selected_template_id) = signal(None::<String>);
    let trigger_ref = NodeRef::<leptos::html::Button>::new();
    let search_ref = NodeRef::<leptos::html::Input>::new();
    let list_ref = NodeRef::<leptos::html::Div>::new();
    let components_store = StoredValue::new(components);
    let focus_timeout: StoredValue<Option<BrowserTimeoutHandle>, LocalStorage> =
        StoredValue::new_local(None);

    let filtered = Memo::new(move |_| {
        let term = search.get();
        components_store.with_value(|components| filter_components(components, &term))
    });

    Effect::new(move |_| {
        if !open.get() {
            focus_timeout.update_value(|timeout| {
                if let Some(mut timeout) = timeout.take() {
                    timeout.cancel();
                }
            });
            return;
        }

        let selected_template_id = selected_template_id.get_untracked();
        focus_timeout.update_value(|timeout| {
            if let Some(mut timeout) = timeout.take() {
                timeout.cancel();
            }
        });
        let timeout = browser_set_timeout(Duration::ZERO, move || {
            if let Some(input) = search_ref.get() {
                let _ = input.focus();
            }
            restore_selected_component_scroll(list_ref, selected_template_id);
        });
        focus_timeout.set_value(Some(timeout));
    });

    let close_to_trigger = move || {
        set_open.set(false);
        if let Some(trigger) = trigger_ref.get_untracked() {
            let _ = trigger.focus();
        }
    };
    let on_panel_key = move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
        "Escape" => {
            // Closes this list, not whatever it was opened from.
            ev.prevent_default();
            ev.stop_propagation();
            close_to_trigger();
        }
        "ArrowDown" | "ArrowUp" => {
            ev.prevent_default();
            step_focus(list_ref, search_ref, ev.key() == "ArrowDown");
        }
        "Tab" => set_open.set(false),
        _ => {}
    };

    view! {
        <div class="component-picker">
            <Show when=move || open.get()>
                <ComponentPickerDismissHandler set_open=set_open />
            </Show>
            <button
                type="button"
                node_ref=trigger_ref
                class=ACTION_BUTTON
                aria-haspopup="dialog"
                aria-expanded=move || open.get().to_string()
                on:click=move |ev: web_sys::MouseEvent| {
                    ev.stop_propagation();
                    set_open.update(|open| *open = !*open);
                }
            >
                <Icon icon=LuPlus width="12px" height="12px" />
                "From library"
            </button>

            {move || open.get().then(|| {
                view! {
                    <Portal>
                        <div
                            class="component-picker-panel fixed flex flex-col overflow-hidden rounded-xl border border-edge-default bg-surface-overlay animate-enter-fade"
                            role="dialog"
                            aria-label="Component library"
                            style=move || dropdown_panel_style(trigger_ref.get())
                            on:pointerdown=|ev: leptos::ev::PointerEvent| ev.stop_propagation()
                            on:keydown=on_panel_key
                        >
                            <div class="relative border-b border-edge-subtle p-2">
                                <span class="pointer-events-none absolute left-4 top-1/2 inline-flex -translate-y-1/2 text-fg-tertiary">
                                    <Icon icon=LuSearch width="13px" height="13px" />
                                </span>
                                <input
                                    type="text"
                                    node_ref=search_ref
                                    placeholder="Search fans, strips, coolers"
                                    aria-label="Search the component library"
                                    class="w-full rounded-lg border border-edge-subtle bg-surface-base py-1.5 pl-7 pr-2 text-xs text-fg-primary placeholder-fg-tertiary outline-none focus:border-accent-muted pointer-coarse:min-h-11"
                                    prop:value=move || search.get()
                                    on:input=move |ev| {
                                        if let Some(value) = Input::from_event(ev).value_string() {
                                            set_search.set(value);
                                        }
                                    }
                                />
                            </div>

                            <div node_ref=list_ref class="flex-1 overflow-y-auto p-1 scrollbar-dropdown">
                                {move || {
                                    let results = filtered.get();
                                    if results.is_empty() {
                                        return view! {
                                            <p class="px-3 py-4 text-center text-xs leading-relaxed text-fg-secondary">
                                                "Nothing by that name. Add a strip or a matrix and type its LED count."
                                            </p>
                                        }.into_any();
                                    }
                                    let selected_index = selected_result_index(
                                        &results,
                                        selected_template_id.get().as_deref(),
                                    );
                                    results.into_iter().enumerate().map(|(index, template)| {
                                        let is_last_pick = selected_index == Some(index);
                                        let category = template.category.as_str().to_owned();
                                        let about = format!("{} \u{b7} {} LEDs", template.vendor, template.led_count);
                                        let title = component_name(&template.name).to_owned();
                                        let id = template.id.clone();
                                        view! {
                                            <button
                                                type="button"
                                                data-template-id=template.id.clone()
                                                class="flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-left outline-none hover:bg-surface-hover focus:bg-surface-hover pointer-coarse:min-h-11"
                                                class=("bg-accent-subtle", is_last_pick)
                                                on:click=move |ev: web_sys::MouseEvent| {
                                                    ev.stop_propagation();
                                                    set_selected_template_id.set(Some(id.clone()));
                                                    on_select.run((id.clone(), template.name.clone()));
                                                    close_to_trigger();
                                                }
                                            >
                                                <span class="inline-flex shrink-0 text-fg-tertiary">
                                                    <Icon icon=category_icon(&category) width="14px" height="14px" />
                                                </span>
                                                <span class="min-w-0 flex-1">
                                                    <span class="block text-xs leading-snug text-fg-primary [overflow-wrap:anywhere]">{title}</span>
                                                    <span class="block text-caption leading-snug text-fg-tertiary tabular-nums">{about}</span>
                                                </span>
                                            </button>
                                        }
                                    }).collect_view().into_any()
                                }}
                            </div>
                        </div>
                    </Portal>
                }
            })}
        </div>
    }
}
