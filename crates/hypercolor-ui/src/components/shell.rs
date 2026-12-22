//! App shell — sidebar + header + content area, and the global shortcuts.

use hypercolor_leptos_ext::events::document as browser_document;
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use wasm_bindgen::JsCast;

use crate::components::command_palette::CommandPalette;
use crate::components::mobile_nav::MobileNav;
use crate::components::now_playing::provide_now_playing;
use crate::components::page_search_bar::PAGE_SEARCH_INPUT_ID;
use crate::components::phone_now_playing::PhoneNowPlaying;
use crate::components::sidebar::Sidebar;
use crate::components::zone_now_playing::provide_zone_brightness;
use crate::nav::{NavExtensionItems, nav_shortcut_path};

/// Whether the event originated from a text-entry surface, where global
/// single-key shortcuts (like `/`) must stay inert.
fn targets_editable(ev: &leptos::ev::KeyboardEvent) -> bool {
    let Some(target) = ev.target() else {
        return false;
    };
    let Some(el) = target.dyn_ref::<web_sys::HtmlElement>() else {
        return false;
    };
    let tag = el.tag_name().to_ascii_lowercase();
    tag == "input" || tag == "textarea" || tag == "select" || el.is_content_editable()
}

/// Focus the current page's search bar (the `/` kbd hint in `PageSearchBar`).
fn focus_page_search() {
    if let Some(doc) = browser_document()
        && let Some(el) = doc.get_element_by_id(PAGE_SEARCH_INPUT_ID)
        && let Some(input) = el.dyn_ref::<web_sys::HtmlElement>()
    {
        let _ = input.focus();
    }
}

/// Top-level layout shell. Sidebar left, header + content right.
#[component]
pub fn Shell(children: Children) -> impl IntoView {
    let (palette_open, set_palette_open) = signal(false);

    // The sidebar and page previews follow the same selected zone.
    crate::preview_zone::follow_preview_zone();
    // The player state the sidebar and the phone strip share.
    provide_now_playing();
    // The zone brightness drags the sidebar and Studio share.
    provide_zone_brightness();
    let phone = crate::viewport::is_phone_layout();

    // Global keyboard shortcuts, heard on the window so they work before
    // anything on the page has focus. The handle goes with the shell.
    let navigate = use_navigate();
    // Extension-contributed nav items (empty in the standalone OSS app).
    let extension_nav = use_context::<NavExtensionItems>().unwrap_or_default();
    let keydown = window_event_listener(leptos::ev::keydown, move |ev| {
        let key = ev.key();
        let ctrl_or_meta = ev.ctrl_key() || ev.meta_key();

        if ctrl_or_meta && key == "k" {
            ev.prevent_default();
            set_palette_open.update(|v| *v = !*v);
            return;
        }

        // Ctrl/Cmd+1..7 jump straight to a nav page in sidebar order.
        if ctrl_or_meta && let Some(path) = nav_shortcut_path(&extension_nav.0, &key) {
            ev.prevent_default();
            navigate(&path, Default::default());
            return;
        }

        // `/` focuses the current page's search bar, unless the user is
        // already typing somewhere.
        if key == "/" && !ctrl_or_meta && !ev.alt_key() && !targets_editable(&ev) {
            ev.prevent_default();
            focus_page_search();
        }
    });
    on_cleanup(move || keydown.remove());

    view! {
        <div class="fixed inset-0 flex min-h-0 bg-surface-base text-fg-primary overflow-clip noise-overlay">
            <Sidebar on_search=move |()| set_palette_open.set(true) />
            // Phones pad the content clear of the tab bar and the
            // now-playing strip docked above it (`.shell-main`).
            <main class="shell-main flex flex-col flex-1 min-h-0 min-w-0 overflow-clip">
                <crate::components::release_notifications::ReleaseNotice />
                <div class="ambient-scroll page-scroll flex-1 min-h-0 overflow-auto" style:--ambient-hue=crate::ambient::hue_style()>{children()}</div>
            </main>
            <MobileNav />
            {move || phone.get().then(|| view! { <PhoneNowPlaying /> })}

            // Command palette overlay
            {move || palette_open.get().then(|| {
                view! { <CommandPalette on_close=move || set_palette_open.set(false) /> }
            })}
        </div>
    }
}
