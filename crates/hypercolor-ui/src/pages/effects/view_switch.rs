//! The Browse and Controls tabs of a page too narrow to show both.

use leptos::prelude::*;
use leptos_icons::Icon;

use super::phone_view::{PANEL_ID, PhoneView, view_for_key};
use crate::icons::*;

/// The two tabs, in the page header's toolbar row.
///
/// A tab list rather than a segmented control: the two tabs swap which
/// content the page shows, and a segmented `aria-pressed` group is for a
/// setting that changes how the same content behaves. Both tabs control
/// one tab panel (the page body), which names the selected tab. The
/// selected tab is the one tab stop; Left, Right, Home, and End select and
/// focus as they move.
#[component]
pub fn ViewSwitch(
    view: Memo<PhoneView>,
    set_view: Callback<PhoneView>,
    has_active: Memo<bool>,
) -> impl IntoView {
    let tab = move |target: PhoneView, label: &'static str, icon: icondata_core::Icon| {
        let selected = move || view.get() == target;
        view! {
            <button
                type="button"
                role="tab"
                id=target.tab_id()
                aria-selected=move || selected().to_string()
                aria-controls=PANEL_ID
                tabindex=move || if selected() { "0" } else { "-1" }
                class="relative touch-hit-y flex h-full min-w-0 items-center justify-center gap-2 rounded-md \
                       text-sm font-medium transition-colors duration-150 btn-press"
                class=("bg-surface-overlay", selected)
                class=("text-fg-primary", selected)
                class=("text-fg-tertiary", move || !selected())
                style:box-shadow=move || if selected() {
                    "inset 0 0 0 1px rgba(var(--glow-rgb), 0.28), 0 0 12px rgba(var(--glow-rgb), 0.10)"
                } else {
                    "none"
                }
                on:click=move |_| set_view.run(target)
            >
                <span class="flex shrink-0" class:text-accent=selected>
                    <Icon icon=icon width="16px" height="16px" />
                </span>
                <span class="truncate">{label}</span>
                {(target == PhoneView::Controls).then(|| view! {
                    <span
                        class="h-1.5 w-1.5 shrink-0 rounded-full bg-accent dot-alive"
                        class:hidden=move || !has_active.get()
                        aria-hidden="true"
                    />
                })}
            </button>
        }
    };
    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        let Some(next) = view_for_key(view.get_untracked(), &ev.key()) else {
            return;
        };
        ev.prevent_default();
        set_view.run(next);
        if let Some(element) = hypercolor_leptos_ext::events::document()
            .and_then(|doc| doc.get_element_by_id(next.tab_id()))
            .and_then(|element| {
                wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(element).ok()
            })
        {
            let _ = element.focus();
        }
    };

    view! {
        <div
            class="accent-purple grid h-full w-full grid-cols-2 gap-0.5 rounded-lg border border-edge-subtle \
                   bg-surface-sunken/60 p-0.5"
            role="tablist"
            aria-label="Effects view"
            on:keydown=on_keydown
        >
            {tab(PhoneView::Browse, "Browse", LuLayers)}
            {tab(PhoneView::Controls, "Controls", LuSlidersHorizontal)}
        </div>
    }
}
