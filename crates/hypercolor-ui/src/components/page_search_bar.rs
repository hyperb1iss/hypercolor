//! Shared search input for page toolbars.
//!
//! Effects and Devices shipped identical markup with only the placeholder and
//! signal pair differing. Consolidating it here keeps the search row
//! pixel-perfect across pages, and the shared element id lets the shell's
//! global "/" shortcut focus whichever page's search bar is mounted.

use leptos::ev;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::icons::{LuSearch, LuX};
use hypercolor_leptos_ext::events::Input;

/// Element id of the mounted page search input. Each page renders at most
/// one `PageSearchBar`, so the shell's `/` shortcut can target it by id.
pub const PAGE_SEARCH_INPUT_ID: &str = "page-search-input";

#[component]
pub fn PageSearchBar(
    #[prop(into)] placeholder: String,
    value: ReadSignal<String>,
    set_value: WriteSignal<String>,
) -> impl IntoView {
    let input = NodeRef::<leptos::html::Input>::new();
    let clear = move |_| {
        set_value.set(String::new());
        if let Some(input) = input.get_untracked() {
            let _ = input.focus();
        }
    };
    view! {
        <div class="relative flex-1 min-w-0 max-md:min-w-40">
            <span class="absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none text-fg-tertiary">
                <Icon icon=LuSearch width="14px" height="14px" />
            </span>
            <input
                node_ref=input
                id=PAGE_SEARCH_INPUT_ID
                type="text"
                aria-label=placeholder.trim_end_matches('.').to_owned()
                placeholder=placeholder
                class="w-full bg-surface-overlay/60 border border-edge-subtle rounded-lg pl-9 pr-10 py-1.5 \
                       pointer-coarse:min-h-[44px] \
                       text-sm text-fg-primary placeholder-fg-tertiary \
                       focus:outline-none focus:border-accent-muted \
                       search-glow glow-ring transition-[color,background-color,border-color,box-shadow,opacity,transform] duration-300"
                prop:value=move || value.get()
                on:input=move |ev: ev::Event| {
                    let event = Input::from_event(ev);
                    if let Some(value) = event.value_string() {
                        set_value.set(value);
                    }
                }
            />
            // The shortcut's hint gives way to a clear button once there is
            // something to clear, and never shows on a touch screen.
            <Show
                when=move || value.with(|value| !value.is_empty())
                fallback=|| view! {
                    <kbd class="pointer-events-none absolute right-3 top-1/2 -translate-y-1/2 rounded border \
                                border-edge-subtle bg-surface-overlay/30 px-1.5 py-0.5 font-mono text-micro \
                                text-fg-tertiary pointer-coarse:hidden">
                        "/"
                    </kbd>
                }
            >
                <button
                    type="button"
                    class="absolute right-2 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center \
                           rounded text-fg-tertiary transition-colors hover:text-fg-primary \
                           pointer-coarse:right-0 pointer-coarse:h-[44px] pointer-coarse:w-[44px]"
                    title="Clear search"
                    aria-label="Clear search"
                    on:click=clear
                >
                    <Icon icon=LuX width="14px" height="14px" />
                </button>
            </Show>
        </div>
    }
}
