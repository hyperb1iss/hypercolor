//! App shell — sidebar + header + content area + command palette.

use hypercolor_leptos_ext::events::Input;
use hypercolor_leptos_ext::events::document as browser_document;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::hooks::use_navigate;
use wasm_bindgen::JsCast;

use crate::app::EffectsContext;
use crate::components::highlight::{Press, highlighted_at, press};
use crate::components::mobile_nav::MobileNav;
use crate::components::now_playing::provide_now_playing;
use crate::components::page_search_bar::PAGE_SEARCH_INPUT_ID;
use crate::components::phone_now_playing::PhoneNowPlaying;
use crate::components::scene_picker::model::{SceneRow, scene_rows};
use crate::components::scene_picker::parts::LockGlyph;
use crate::components::sidebar::Sidebar;
use crate::components::silk_select::next_highlight;
use crate::components::zone_now_playing::provide_zone_brightness;
use crate::components::zone_tabs::ZoneTabLabel;
use crate::icons::*;
use crate::nav::{NavExtensionItems, nav_shortcut_path};
use crate::zones::{ScenesContext, ZonesContext};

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

        if key == "Escape" && palette_open.get_untracked() {
            set_palette_open.set(false);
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
            <Sidebar />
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

/// One command palette result row: an effect (Enter applies it) or a
/// saved scene (Enter puts it on; a no-op when it already is in every zone
/// it covers).
#[derive(Clone, PartialEq)]
enum PaletteEntry {
    Effect(Box<crate::api::EffectSummary>),
    Scene(Box<SceneRow>),
}

/// What tells one palette result from every other, wherever it is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PaletteKey {
    Effect(String),
    Scene(String),
}

impl PaletteEntry {
    fn key(&self) -> PaletteKey {
        match self {
            Self::Effect(effect) => PaletteKey::Effect(effect.id.clone()),
            Self::Scene(row) => PaletteKey::Scene(row.token().to_owned()),
        }
    }
}

/// Command palette — fuzzy search over effects and scenes with one-click
/// apply/activate.
#[component]
fn CommandPalette(#[prop(into)] on_close: Callback<()>) -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let scenes_ctx = expect_context::<ScenesContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let (query, set_query) = signal(String::new());
    let selected = RwSignal::new(None::<PaletteKey>);
    let input_ref = NodeRef::<leptos::html::Input>::new();

    Effect::new(move |_| {
        if let Some(input) = input_ref.get() {
            let _ = input.focus();
        }
    });

    let filtered = Memo::new(move |_| {
        let q = query.get().trim().to_lowercase();
        let effects = fx.effects_index.get();
        if q.is_empty() {
            return effects
                .into_iter()
                .map(|entry| entry.effect)
                .filter(|effect| effect.runnable)
                .take(10)
                .map(Box::new)
                .map(PaletteEntry::Effect)
                .collect();
        }

        let mut entries = effects
            .into_iter()
            .filter(|entry| {
                entry.effect.runnable
                    && (entry.matches_search(&q) || entry.effect.category.as_str().contains(&q))
            })
            .map(|entry| PaletteEntry::Effect(Box::new(entry.effect)))
            .take(10)
            .collect::<Vec<_>>();

        // Scenes match by name and append after the effects, as the scene
        // picker lists them; the ones that are on are marked so Enter on
        // one is an honest no-op.
        let rows = scenes_ctx.scenes.with(|scenes| {
            scenes_ctx.empty.with(|empty| {
                scenes_ctx
                    .active
                    .with(|active| scene_rows(scenes, empty, active.as_ref(), None))
            })
        });
        entries.extend(
            rows.into_iter()
                .filter(|row| row.id.is_some() && row.label.to_lowercase().contains(&q))
                .take(4)
                .map(Box::new)
                .map(PaletteEntry::Scene),
        );
        entries
    });

    let keys = Memo::new(move |_| {
        filtered.with(|entries| entries.iter().map(PaletteEntry::key).collect::<Vec<_>>())
    });
    let first = move || keys.with_untracked(|keys| keys.first().cloned());
    let lit = Memo::new(move |_| {
        selected.with(|selected| {
            keys.with(|keys| highlighted_at(selected.as_ref(), keys, |_| keys.first().cloned()))
        })
    });

    // A new query starts on its first result, and so do results that come in
    // after the query.
    Effect::new(move |previous: Option<String>| {
        let query = query.get();
        keys.track();
        if previous.as_ref() != Some(&query) || selected.with_untracked(Option::is_none) {
            selected.set(first());
        }
        query
    });

    // Keep the keyboard-selected row visible while arrowing through a list
    // longer than the panel. Nearest-edge alignment, so mouse-driven
    // selection (already on-screen) never causes a scroll jump.
    Effect::new(move |_| {
        if let Some(index) = lit.get()
            && let Some(doc) = browser_document()
            && let Some(el) = doc.get_element_by_id(&format!("palette-opt-{index}"))
        {
            el.scroll_into_view_with_bool(false);
        }
    });

    // Run one palette entry: apply the effect or activate the scene.
    let run_entry = move |entry: &PaletteEntry| match entry {
        PaletteEntry::Effect(effect) => {
            fx.apply_effect(effect.id.clone());
            on_close.run(());
        }
        PaletteEntry::Scene(row) => {
            if let Some(switch) = row.choose() {
                scenes_ctx.switch.run(switch);
                on_close.run(());
            }
        }
    };

    let on_close_bg = on_close;
    let on_close_apply = on_close;

    view! {
        <div class="fixed inset-0 z-50 flex items-start justify-center pt-[12vh] animate-enter-fade">
            // Backdrop
            <div
                class="absolute inset-0 bg-black/70 backdrop-blur-md"
                on:click=move |_| on_close_bg.run(())
            />

            // Palette panel
            <div
                class="relative w-full max-w-lg mx-4 rounded-xl glass border border-edge-subtle
                        modal-glow overflow-hidden animate-enter-scale"
                role="dialog"
                aria-label="Command palette"
            >
                // Search input
                <div class="flex items-center gap-3 px-4 py-3.5 border-b border-edge-subtle">
                    <Icon icon=LuSearch width="16px" height="16px" style="color: rgba(225, 53, 255, 0.6); flex-shrink: 0" />
                    <input
                        node_ref=input_ref
                        type="text"
                        placeholder="Search effects and scenes..."
                        class="flex-1 bg-transparent text-sm text-fg-primary placeholder-fg-tertiary outline-none"
                        role="combobox"
                        aria-expanded="true"
                        aria-autocomplete="list"
                        prop:value=move || query.get()
                        on:input=move |ev| {
                            let event = Input::from_event(ev);
                            if let Some(value) = event.value_string() {
                                set_query.set(value);
                            }
                        }
                        on:keydown=move |ev| {
                            let key = ev.key();
                            match key.as_str() {
                                "Escape" => on_close.run(()),
                                "ArrowDown" | "ArrowUp" => {
                                    ev.prevent_default();
                                    let next = keys.with_untracked(|keys| {
                                        next_highlight(lit.get_untracked(), keys.len(), &key)
                                            .and_then(|index| keys.get(index).cloned())
                                    });
                                    selected.set(next);
                                }
                                "Enter" => {
                                    let pressed = selected.with_untracked(|selected| {
                                        keys.with_untracked(|keys| {
                                            press(selected.as_ref(), keys, |_| keys.first().cloned())
                                        })
                                    });
                                    match pressed {
                                        Press::Run(key) => {
                                            let entry = filtered.with_untracked(|entries| {
                                                entries.iter().find(|entry| entry.key() == key).cloned()
                                            });
                                            if let Some(entry) = entry {
                                                run_entry(&entry);
                                            }
                                        }
                                        Press::Moved(key) => selected.set(Some(key)),
                                        Press::Nothing => {}
                                    }
                                }
                                _ => {}
                            }
                        }
                    />
                    // Target hint — multi-zone scenes name the zone an
                    // apply lands in, so the palette never fires blind.
                    {move || {
                        zones_ctx
                            .multi_zone
                            .get()
                            .then(|| zones_ctx.target_zone())
                            .flatten()
                            .map(|zone| {
                                view! {
                                    <span
                                        class="inline-flex max-w-[180px] min-w-0 items-center gap-1.5 shrink-0 \
                                               text-micro font-mono px-2 py-0.5 rounded-full border \
                                               border-edge-subtle bg-surface-overlay/40 text-fg-tertiary"
                                        title="Effects apply to this zone"
                                    >
                                        <span class="shrink-0">"applies to"</span>
                                        <ZoneTabLabel zone=zone />
                                    </span>
                                }
                            })
                    }}
                    <kbd class="text-micro font-mono text-fg-tertiary bg-surface-overlay/40 px-1.5 py-0.5 rounded border border-edge-subtle">"ESC"</kbd>
                </div>

                // Results
                <div class="ambient-scroll max-h-[320px] overflow-y-auto py-1" style:--ambient-hue=crate::ambient::hue_style() role="listbox">
                    {move || {
                        let items = filtered.get();
                        if items.is_empty() {
                            view! {
                                <div class="px-4 py-10 text-center text-xs text-fg-tertiary">
                                    "No matching effects or scenes"
                                </div>
                            }.into_any()
                        } else {
                            let close_cb = on_close_apply;
                            view! {
                                <div>
                                    {items.into_iter().enumerate().map(|(i, entry)| {
                                        let on_close = close_cb;
                                        let is_selected = move || lit.get() == Some(i);
                                        let key = entry.key();
                                        let point = move |_| {
                                            if selected.with_untracked(|selected| selected.as_ref() != Some(&key)) {
                                                selected.set(Some(key.clone()));
                                            }
                                        };
                                        let row_style = move || if is_selected() {
                                            format!("animation-delay: {delay_ms}ms; background: rgba(225, 53, 255, 0.10)", delay_ms = i * 30)
                                        } else {
                                            format!("animation-delay: {}ms", i * 30)
                                        };

                                        match entry {
                                            PaletteEntry::Effect(effect) => {
                                                let id = effect.id.clone();
                                                let name = effect.name.clone();
                                                let desc = effect.description.clone();
                                                let category = effect.category.as_str();

                                                view! {
                                                    <button
                                                        class="w-full flex items-center gap-3 px-4 py-2.5 text-left
                                                               hover:bg-accent/[0.05] btn-press group animate-enter-up"
                                                        style=row_style
                                                        id=format!("palette-opt-{i}")
                                                        role="option"
                                                        aria-selected=move || is_selected().to_string()
                                                        // `mousemove`, not `mouseenter`: arrow-key scrolling
                                                        // slides rows under a stationary cursor, and the
                                                        // resulting enter events would fight the keyboard.
                                                        on:mousemove=point
                                                        on:click=move |_| {
                                                            fx.apply_effect(id.clone());
                                                            on_close.run(());
                                                        }
                                                    >
                                                        <div class="flex-1 min-w-0">
                                                            <div class="text-sm text-fg-secondary group-hover:text-fg-primary truncate transition-colors duration-150">{name}</div>
                                                            <div class="text-caption text-fg-tertiary truncate">{desc}</div>
                                                        </div>
                                                        <span class="text-caption text-fg-tertiary capitalize shrink-0 px-2 py-0.5 rounded-full bg-surface-overlay/30">{category}</span>
                                                    </button>
                                                }.into_any()
                                            }
                                            PaletteEntry::Scene(row) => {
                                                let is_on = row.is_on();
                                                let switch = row.choose();
                                                let unavailable = row.unavailable.is_some();
                                                let note = row.note().map(str::to_owned);
                                                view! {
                                                    <button
                                                        class="w-full flex items-center gap-3 px-4 py-2.5 text-left
                                                               hover:bg-accent/[0.05] btn-press group animate-enter-up
                                                               aria-disabled:cursor-not-allowed"
                                                        aria-disabled=unavailable.then_some("true")
                                                        style=row_style
                                                        id=format!("palette-opt-{i}")
                                                        role="option"
                                                        aria-selected=move || is_selected().to_string()
                                                        on:mousemove=point
                                                        on:click=move |_| {
                                                            if let Some(switch) = switch.clone() {
                                                                scenes_ctx.switch.run(switch);
                                                                on_close.run(());
                                                            }
                                                        }
                                                    >
                                                        <div class="flex-1 min-w-0 flex items-center gap-2">
                                                            {is_on.then(|| view! {
                                                                <span class="flex shrink-0 text-accent">
                                                                    <Icon icon=LuCheck width="13px" height="13px" />
                                                                </span>
                                                            })}
                                                            <span
                                                                class="text-sm text-fg-secondary group-hover:text-fg-primary truncate transition-colors duration-150"
                                                                class:opacity-50=unavailable
                                                            >
                                                                {row.label}
                                                            </span>
                                                            {note.map(|words| view! {
                                                                <span class="shrink-0 text-caption text-fg-tertiary">{words}</span>
                                                            })}
                                                            {row.locked.then(|| view! { <LockGlyph /> })}
                                                        </div>
                                                        <span
                                                            class="text-caption shrink-0 px-2 py-0.5 rounded-full"
                                                            style="background: rgba(225, 53, 255, 0.10); color: var(--color-accent)"
                                                        >
                                                            "Scene"
                                                        </span>
                                                    </button>
                                                }.into_any()
                                            }
                                        }
                                    }).collect_view()}
                                </div>
                            }.into_any()
                        }
                    }}
                </div>
            </div>
        </div>
    }
}
