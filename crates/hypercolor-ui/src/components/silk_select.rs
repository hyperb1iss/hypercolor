//! Canonical dropdown used across the app.
//!
//! Replaces native `<select>` elements, whose option popup can't be styled
//! to match the dark theme on Linux/Firefox. Wraps a trigger button + a
//! portaled option panel with consistent SilkCircuit styling and reuses
//! the shared dismiss / positioning helpers from `control_panel`.
//!
//! Callers supply `(value, label)` pairs and a value signal; the component
//! owns open/close state, click-outside dismissal, scroll-close,
//! Escape-to-close, and full keyboard navigation (arrows / Home / End move
//! a highlight, Enter selects) with `listbox`/`option` ARIA semantics.

use std::sync::atomic::{AtomicU64, Ordering};

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_leptos_ext::prelude::viewport_width as browser_viewport_width;
use leptos::portal::Portal;
use leptos::prelude::*;

use crate::components::control_panel::{ControlDropdownDismissHandlers, dropdown_panel_style};

fn next_silk_select_id() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// A panel style that fits its options: at least `trigger_width` wide, as
/// wide as its widest option, and never wider than `room`, the space left
/// before the viewport's edge. `style` is the trigger-width panel style;
/// the sizing goes after it, so it wins however that style spells width.
#[must_use]
pub fn fit_panel_width(style: &str, trigger_width: f64, room: f64) -> String {
    format!(
        "{style}; min-width: {trigger_width}px; width: max-content; max-width: {}px",
        room.max(trigger_width)
    )
}

/// Next highlighted option index for a navigation key over `len` options.
/// Arrows wrap; Home/End jump; other keys keep the current highlight.
#[must_use]
pub fn next_highlight(current: Option<usize>, len: usize, key: &str) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    match key {
        "ArrowDown" => Some(current.map_or(0, |i| if i >= last { 0 } else { i + 1 })),
        "ArrowUp" => Some(current.map_or(last, |i| if i == 0 { last } else { i - 1 })),
        "Home" => Some(0),
        "End" => Some(last),
        _ => current,
    }
}

#[component]
pub fn SilkSelect(
    /// Currently-selected value. Must match one option's value, or be
    /// empty / unmatched to display the placeholder.
    #[prop(into)]
    value: Signal<String>,
    /// Options as `(value, label)` pairs. First is the internal value,
    /// second is the user-facing label.
    #[prop(into)]
    options: Signal<Vec<(String, String)>>,
    /// Fires with the new value when the user picks an option.
    on_change: Callback<String>,
    /// Shown when no option matches the current value.
    #[prop(into, optional)]
    placeholder: MaybeProp<String>,
    #[prop(into, optional)] disabled: MaybeProp<bool>,
    /// Extra classes appended to the trigger button's class list. The
    /// base provides layout + chevron + dropdown mechanics; visual
    /// styling (surface, border, padding, text) lives here.
    #[prop(into, optional)]
    class: String,
    /// Extra classes appended to the trigger's label span (font / size
    /// tweaks, e.g. `font-mono text-caption`).
    #[prop(into, optional)]
    label_class: String,
    /// Let the option panel grow past the trigger so every option's label
    /// reads in full.
    #[prop(optional)]
    fit_options: bool,
    /// Accessible name when the trigger contains richer content than its label.
    #[prop(into, optional)]
    aria_label: MaybeProp<String>,
    /// Hears the value of the option under the pointer or the keyboard
    /// highlight while the panel is open, and `None` once there is none.
    #[prop(optional)]
    on_highlight: Option<Callback<Option<String>>>,
    /// Optional trigger content; option labels still drive the dropdown.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let (open, set_open) = signal(false);
    let highlighted = RwSignal::new(None::<usize>);
    let trigger_ref = NodeRef::<leptos::html::Button>::new();

    let select_id = next_silk_select_id();
    let unique_class = format!("silk-select-{select_id}");
    let listbox_id = format!("silk-select-{select_id}-listbox");
    let wrapper_class = format!("relative min-w-0 {unique_class}");
    // Stored values are Copy so they can be freely captured in the Show /
    // Portal closures, which must be Fn.
    let dismiss_class = StoredValue::new(unique_class.clone());
    let portal_class = StoredValue::new(unique_class);
    let listbox_id_attr = StoredValue::new(listbox_id);

    let option_id = move |index: usize| format!("silk-select-{select_id}-opt-{index}");

    let display_label = Memo::new(move |_| {
        let current = value.get();
        options
            .with(|opts| {
                opts.iter()
                    .find(|(v, _)| v == &current)
                    .map(|(_, label)| label.clone())
            })
            .unwrap_or_else(|| placeholder.get().unwrap_or_default())
    });

    let has_value = Memo::new(move |_| {
        let current = value.get();
        options.with(|opts| opts.iter().any(|(v, _)| v == &current))
    });

    let selected_index = move || {
        let current = value.get_untracked();
        options.with_untracked(|opts| opts.iter().position(|(v, _)| v == &current))
    };

    let trigger_class = format!(
        "w-full flex items-center gap-1.5 select-silk-trigger transition-all pointer-coarse:min-h-[44px] {class}"
    );
    let label_class = format!("flex-1 min-w-0 text-left truncate {label_class}");

    Effect::new(move |_| {
        if disabled.get().unwrap_or(false) && open.get() {
            set_open.set(false);
        }
    });

    let pointed = RwSignal::new(None::<usize>);
    if let Some(on_highlight) = on_highlight {
        let lit = Memo::new(move |_| {
            let index = open
                .get()
                .then(|| pointed.get().or(highlighted.get()))
                .flatten()?;
            options.with(|opts| opts.get(index).map(|(value, _)| value.clone()))
        });
        Effect::new(move |previous: Option<Option<String>>| {
            let next = lit.get();
            // Opening on nothing says nothing.
            if previous.unwrap_or_default() != next {
                on_highlight.run(next.clone());
            }
            next
        });
    }

    // Keep the keyboard highlight in sync with open state and scroll it
    // into view inside the portaled panel. The rAF defers the scroll until
    // the portal has actually rendered the options.
    Effect::new(move |_| {
        if !open.get() {
            if highlighted.get_untracked().is_some() {
                highlighted.set(None);
            }
            // A panel that unmounts under the pointer never sees it leave.
            pointed.set(None);
            return;
        }
        let Some(index) = highlighted.get() else {
            return;
        };
        // Only the keyboard moves this, and it takes over from a pointer
        // left resting on the list.
        pointed.set(None);
        let id = format!("silk-select-{select_id}-opt-{index}");
        request_animation_frame(move || {
            if let Some(doc) = browser_document()
                && let Some(el) = doc.get_element_by_id(&id)
            {
                el.scroll_into_view_with_bool(false);
            }
        });
    });

    view! {
        <div class=wrapper_class>
            <button
                type="button"
                role="combobox"
                node_ref=trigger_ref
                class=trigger_class
                class=("rounded-t-lg", move || open.get())
                class=("rounded-lg", move || !open.get())
                class=("border-accent-muted", move || open.get())
                class=("cursor-pointer", move || !disabled.get().unwrap_or(false))
                class=("cursor-not-allowed", move || disabled.get().unwrap_or(false))
                class=("opacity-60", move || disabled.get().unwrap_or(false))
                disabled=move || disabled.get().unwrap_or(false)
                aria-label=move || aria_label.get()
                aria-haspopup="listbox"
                aria-expanded=move || open.get().to_string()
                aria-controls=move || open.get().then(|| listbox_id_attr.get_value())
                aria-activedescendant=move || {
                    (open.get())
                        .then(|| highlighted.get().map(option_id))
                        .flatten()
                }
                on:click=move |_| {
                    if disabled.get().unwrap_or(false) {
                        return;
                    }
                    set_open.update(|v| *v = !*v);
                    if open.get_untracked() && highlighted.get_untracked().is_none() {
                        highlighted.set(selected_index());
                    }
                }
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if disabled.get().unwrap_or(false) {
                        return;
                    }
                    let key = ev.key();
                    let is_open = open.get_untracked();
                    match key.as_str() {
                        "Escape" if is_open => {
                            ev.prevent_default();
                            set_open.set(false);
                        }
                        "ArrowDown" | "ArrowUp" | "Home" | "End" => {
                            ev.prevent_default();
                            let len = options.with_untracked(Vec::len);
                            if is_open {
                                highlighted
                                    .set(next_highlight(highlighted.get_untracked(), len, &key));
                            } else {
                                // Opening via keyboard starts the highlight on
                                // the selected option (or the first one).
                                set_open.set(true);
                                highlighted.set(selected_index().or(Some(0)));
                            }
                        }
                        // Prevent the synthetic click that Enter-on-a-button
                        // produces, which would immediately reopen the panel.
                        "Enter" if is_open => {
                            ev.prevent_default();
                            if let Some(index) = highlighted.get_untracked()
                                && let Some(picked) =
                                    options.with_untracked(|opts| opts.get(index).cloned())
                            {
                                on_change.run(picked.0);
                            }
                            set_open.set(false);
                        }
                        _ => {}
                    }
                }
            >
                <span
                    class=label_class
                    class=("text-fg-tertiary", move || !has_value.get())
                >
                    {match children {
                        Some(children) => children().into_any(),
                        None => (move || display_label.get()).into_any(),
                    }}
                </span>
                <svg
                    class="w-3 h-3 shrink-0 transition-transform duration-200"
                    class=("rotate-180", move || open.get())
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    style="opacity: 0.55"
                >
                    <path d="m6 9 6 6 6-6" />
                </svg>
            </button>

            <Show when=move || open.get() && !disabled.get().unwrap_or(false)>
                <ControlDropdownDismissHandlers
                    class_name=dismiss_class.get_value()
                    is_open=open
                    set_open=set_open
                />
                <Portal>
                    <div class=move || portal_class.get_value()>
                        <div
                            class="fixed z-[9999]
                                   rounded-b-xl overflow-hidden
                                   bg-surface-overlay/98 backdrop-blur-xl
                                   border border-t-0 border-edge-subtle
                                   dropdown-glow animate-enter-down
                                   overflow-y-auto scrollbar-dropdown"
                            id=move || listbox_id_attr.get_value()
                            role="listbox"
                            aria-label=move || aria_label.get()
                            style=move || {
                                let trigger = trigger_ref.get();
                                let style = dropdown_panel_style(trigger.clone());
                                match trigger.filter(|_| fit_options) {
                                    Some(trigger) => {
                                        let rect = trigger.get_bounding_client_rect();
                                        // The panel's left edge keeps the
                                        // same 12px margin the panel style
                                        // clamps it to.
                                        let room = browser_viewport_width(rect.right())
                                            - rect.left().max(12.0)
                                            - 12.0;
                                        fit_panel_width(&style, rect.width(), room)
                                    }
                                    None => style,
                                }
                            }
                            on:pointerdown=|ev: leptos::ev::PointerEvent| ev.stop_propagation()
                            on:pointerleave=move |_| pointed.set(None)
                        >
                            {move || options.get().into_iter().enumerate().map(|(index, (val, label))| {
                                let on_pick = val.clone();
                                let v_a = val.clone();
                                let v_b = val.clone();
                                let v_c_scale = val.clone();
                                let v_c_opacity = val.clone();
                                let v_d_scale = val.clone();
                                let v_d_opacity = val.clone();
                                let v_selected = val.clone();
                                view! {
                                    <button
                                        type="button"
                                        id=option_id(index)
                                        role="option"
                                        aria-selected=move || (value.get() == v_selected).to_string()
                                        class="dropdown-option w-full text-left px-3 py-[7px] text-xs cursor-pointer
                                               flex items-center gap-2"
                                        class=("dropdown-option-active", move || value.get() == v_a)
                                        class=("dropdown-option-keyboard", move || highlighted.get() == Some(index))
                                        class=("text-fg-tertiary", move || value.get() != v_b)
                                        on:pointerenter=move |_| pointed.set(Some(index))
                                        on:click=move |_| {
                                            on_change.run(on_pick.clone());
                                            set_open.set(false);
                                        }
                                    >
                                        <span
                                            class="w-1 h-1 rounded-full shrink-0 transition-all duration-200 bg-accent-muted"
                                            class=("scale-100", move || value.get() == v_c_scale)
                                            class=("opacity-100", move || value.get() == v_c_opacity)
                                            class=("scale-0", move || value.get() != v_d_scale)
                                            class=("opacity-0", move || value.get() != v_d_opacity)
                                        />
                                        <span class="truncate">{label}</span>
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    </div>
                </Portal>
            </Show>
        </div>
    }
}
