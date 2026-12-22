//! The command palette (Ctrl K, or Search in the sidebar): put an effect
//! or a scene on, or go to a page.
//!
//! An empty query offers what a person most likely came for: their
//! favorites, the scenes, and the pages. A query searches every effect as
//! well, and the group with the best match leads. [`palette_groups`] holds
//! those rules without a DOM.

use std::collections::HashSet;

use hypercolor_leptos_ext::events::Input;
use hypercolor_leptos_ext::events::document as browser_document;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::hooks::use_navigate;

use crate::api::EffectSummary;
use crate::app::EffectsContext;
use crate::components::highlight::{Press, highlighted_at, press};
use crate::components::modal::Modal;
use crate::components::scene_picker::model::{SceneRow, scene_rows};
use crate::components::scene_picker::parts::LockGlyph;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::silk_select::next_highlight;
use crate::components::zone_tabs::ZoneTabLabel;
use crate::effect_search::IndexedEffect;
use crate::icons::*;
use crate::media::{MediaUse, use_media_source};
use crate::nav::{NavEntry, NavExtensionItems, nav_model};
use crate::style_utils::category_accent_rgb;
use crate::zones::{ScenesContext, ZonesContext};

/// How many favorites and scenes an empty query offers. The rest are a few
/// letters away, and the pages stay in reach below them.
const EMPTY_LIMIT: usize = 5;
/// How many effects a query lists.
const EFFECT_LIMIT: usize = 10;
/// How many scenes a query lists.
const SCENE_LIMIT: usize = 4;

const RESULTS_ID: &str = "palette-results";

/// A page of the app.
#[derive(Clone, Copy)]
pub struct PalettePage {
    pub path: &'static str,
    pub label: &'static str,
    pub icon: icondata_core::Icon,
}

impl PartialEq for PalettePage {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.label == other.label
    }
}

impl From<NavEntry> for PalettePage {
    fn from(entry: NavEntry) -> Self {
        Self {
            path: entry.path,
            label: entry.label,
            icon: entry.icon,
        }
    }
}

/// One result: an effect to apply, a scene to put on (a no-op when it
/// already is in every zone it covers), or a page to open.
#[derive(Clone, PartialEq)]
pub enum PaletteEntry {
    Effect(Box<EffectSummary>),
    Scene(Box<SceneRow>),
    Page(PalettePage),
}

/// What tells one result from every other, wherever it is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteKey {
    Effect(String),
    Scene(String),
    Page(&'static str),
}

impl PaletteEntry {
    #[must_use]
    pub fn key(&self) -> PaletteKey {
        match self {
            Self::Effect(effect) => PaletteKey::Effect(effect.id.clone()),
            Self::Scene(row) => PaletteKey::Scene(row.token().to_owned()),
            Self::Page(page) => PaletteKey::Page(page.path),
        }
    }
}

/// Results of one kind under their heading. Never empty.
#[derive(Clone, PartialEq)]
pub struct PaletteGroup {
    pub title: &'static str,
    pub entries: Vec<PaletteEntry>,
}

/// How well `name` answers `query`, best first: it starts with the query,
/// one of its words does, or it holds the query somewhere. `query` is
/// lowercase and not empty.
fn name_rank(name: &str, query: &str) -> Option<u8> {
    let name = name.to_lowercase();
    if name.starts_with(query) {
        Some(0)
    } else if name
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(query))
    {
        Some(1)
    } else {
        name.contains(query).then_some(2)
    }
}

/// The rank of an effect whose name says nothing of the query, but whose
/// description, author, category, or tags do.
const ABOUT_RANK: u8 = 3;

/// Keep the ranked `entries`, best first and otherwise in list order, up to
/// `limit`, with the best rank among them. `None` when none are left.
fn best_matches(
    title: &'static str,
    entries: impl Iterator<Item = (u8, PaletteEntry)>,
    limit: usize,
) -> Option<(u8, PaletteGroup)> {
    let mut ranked: Vec<_> = entries.collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.truncate(limit);
    let best = ranked.first()?.0;
    let entries = ranked.into_iter().map(|(_, entry)| entry).collect();
    Some((best, PaletteGroup { title, entries }))
}

/// The results for `query`, grouped by kind.
///
/// Without a query: favorites, scenes (Default included, once there is a
/// saved scene to choose against), and pages. With one: every runnable
/// effect, saved scene, and page that matches, and the group holding the
/// best match leads, so "dev" opens Devices and "arc" applies Arc Storm.
#[must_use]
pub fn palette_groups(
    query: &str,
    effects: &[IndexedEffect],
    favorites: &HashSet<String>,
    scenes: Vec<SceneRow>,
    pages: Vec<PalettePage>,
) -> Vec<PaletteGroup> {
    let query = query.trim().to_lowercase();
    let runnable = || effects.iter().filter(|entry| entry.effect.runnable);
    let effect = |entry: &IndexedEffect| PaletteEntry::Effect(Box::new(entry.effect.clone()));
    let scene = |row: SceneRow| PaletteEntry::Scene(Box::new(row));

    if query.is_empty() {
        let saved = scenes.iter().any(|row| row.id.is_some());
        let groups = [
            PaletteGroup {
                title: "Favorites",
                entries: runnable()
                    .filter(|entry| favorites.contains(&entry.effect.id))
                    .take(EMPTY_LIMIT)
                    .map(effect)
                    .collect(),
            },
            PaletteGroup {
                title: "Scenes",
                entries: scenes
                    .into_iter()
                    .filter(|_| saved)
                    .take(EMPTY_LIMIT)
                    .map(scene)
                    .collect(),
            },
            PaletteGroup {
                title: "Pages",
                entries: pages.into_iter().map(PaletteEntry::Page).collect(),
            },
        ];
        return groups
            .into_iter()
            .filter(|group| !group.entries.is_empty())
            .collect();
    }

    let mut groups: Vec<_> = [
        best_matches(
            "Effects",
            runnable().filter_map(|entry| {
                let rank = name_rank(&entry.effect.name, &query)
                    .or_else(|| entry.matches_search(&query).then_some(ABOUT_RANK))?;
                Some((rank, effect(entry)))
            }),
            EFFECT_LIMIT,
        ),
        best_matches(
            "Scenes",
            scenes
                .into_iter()
                .filter(|row| row.id.is_some())
                .filter_map(|row| Some((name_rank(&row.label, &query)?, scene(row)))),
            SCENE_LIMIT,
        ),
        best_matches(
            "Pages",
            pages.into_iter().filter_map(|page| {
                Some((name_rank(page.label, &query)?, PaletteEntry::Page(page)))
            }),
            usize::MAX,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    groups.sort_by_key(|(rank, _)| *rank);
    groups.into_iter().map(|(_, group)| group).collect()
}

/// The palette as a dialog over the page.
#[component]
pub fn CommandPalette(#[prop(into)] on_close: Callback<()>) -> impl IntoView {
    view! {
        <Modal
            on_close=on_close
            container_class="fixed inset-0 z-50 flex items-start justify-center px-4 pt-[10vh] animate-enter-fade outline-none"
            backdrop_class="absolute inset-0 bg-black/60 backdrop-blur-sm"
            label="Command palette"
        >
            <PalettePanel on_close=on_close />
        </Modal>
    }
}

#[component]
fn PalettePanel(on_close: Callback<()>) -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let scenes_ctx = expect_context::<ScenesContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let navigate = StoredValue::new_local(use_navigate());
    let extension_nav = use_context::<NavExtensionItems>().unwrap_or_default();
    let pages = StoredValue::new(
        nav_model(&extension_nav.0)
            .into_iter()
            .filter(|entry| !entry.mobile_only)
            .map(PalettePage::from)
            .collect::<Vec<_>>(),
    );
    let (query, set_query) = signal(String::new());
    let selected = RwSignal::new(None::<PaletteKey>);
    let input_ref = NodeRef::<leptos::html::Input>::new();

    Effect::new(move |_| {
        if let Some(input) = input_ref.get() {
            let _ = input.focus();
        }
    });

    let groups = Memo::new(move |_| {
        let rows = scenes_ctx.scenes.with(|scenes| {
            scenes_ctx.empty.with(|empty| {
                scenes_ctx
                    .active
                    .with(|active| scene_rows(scenes, empty, active.as_ref(), None))
            })
        });
        fx.effects_index.with(|effects| {
            fx.favorite_ids.with(|favorites| {
                palette_groups(&query.get(), effects, favorites, rows, pages.get_value())
            })
        })
    });

    let keys = Memo::new(move |_| {
        groups.with(|groups| {
            groups
                .iter()
                .flat_map(|group| group.entries.iter().map(PaletteEntry::key))
                .collect::<Vec<_>>()
        })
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
    // selection (already on-screen) never causes a scroll jump. The first
    // row goes to the very top, which shows its group's heading.
    Effect::new(move |_| {
        let Some(index) = lit.get() else {
            return;
        };
        let Some(doc) = browser_document() else {
            return;
        };
        if index == 0 {
            if let Some(results) = doc.get_element_by_id(RESULTS_ID) {
                results.set_scroll_top(0);
            }
        } else if let Some(row) = doc.get_element_by_id(&option_id(index)) {
            row.scroll_into_view_with_bool(false);
        }
    });

    let run_entry = Callback::new(move |entry: PaletteEntry| match entry {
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
        PaletteEntry::Page(page) => {
            navigate.with_value(|navigate| navigate(page.path, Default::default()));
            on_close.run(());
        }
    });
    let point = Callback::new(move |key: PaletteKey| {
        if selected.with_untracked(|selected| selected.as_ref() != Some(&key)) {
            selected.set(Some(key));
        }
    });

    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        let key = ev.key();
        match key.as_str() {
            "ArrowDown" | "ArrowUp" => {
                ev.prevent_default();
                let next = keys.with_untracked(|keys| {
                    next_highlight(lit.get_untracked(), keys.len(), &key)
                        .and_then(|index| keys.get(index).cloned())
                });
                selected.set(next);
            }
            "Enter" => {
                // Closing hands focus back to what opened the palette, and
                // this same key press would then press that button.
                ev.prevent_default();
                let pressed = selected.with_untracked(|selected| {
                    keys.with_untracked(|keys| {
                        press(selected.as_ref(), keys, |_| keys.first().cloned())
                    })
                });
                match pressed {
                    Press::Run(key) => {
                        let entry = groups.with_untracked(|groups| {
                            groups
                                .iter()
                                .flat_map(|group| &group.entries)
                                .find(|entry| entry.key() == key)
                                .cloned()
                        });
                        if let Some(entry) = entry {
                            run_entry.run(entry);
                        }
                    }
                    Press::Moved(key) => selected.set(Some(key)),
                    Press::Nothing => {}
                }
            }
            _ => {}
        }
    };

    view! {
        <div class="modal-glow relative w-full max-w-xl overflow-hidden rounded-xl border border-edge-default \
                    bg-surface-raised animate-enter-scale">
            <div class="flex items-center gap-3 border-b border-edge-subtle px-4 py-3.5">
                <span class="flex shrink-0 text-accent">
                    <Icon icon=LuSearch width="16px" height="16px" />
                </span>
                // The caret marks focus: the input is the only stop in the
                // dialog, and it fills the row.
                <input
                    node_ref=input_ref
                    type="text"
                    placeholder="Search effects, scenes, and pages"
                    class="min-w-0 flex-1 bg-transparent text-sm text-fg-primary placeholder-fg-tertiary \
                           outline-none focus-visible:shadow-none!"
                    role="combobox"
                    aria-label="Search effects, scenes, and pages"
                    aria-expanded="true"
                    aria-autocomplete="list"
                    aria-controls=RESULTS_ID
                    aria-activedescendant=move || lit.get().map(option_id)
                    prop:value=move || query.get()
                    on:input=move |ev| {
                        let event = Input::from_event(ev);
                        if let Some(value) = event.value_string() {
                            set_query.set(value);
                        }
                    }
                    on:keydown=on_keydown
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
                                    class="inline-flex min-w-0 max-w-[45%] shrink-0 items-center gap-1.5 \
                                           text-caption text-fg-tertiary"
                                    title="Effects go to this zone"
                                >
                                    <span class="shrink-0 max-sm:hidden">"Effects go to"</span>
                                    <span class="flex min-w-0 text-fg-secondary"><ZoneTabLabel zone=zone /></span>
                                </span>
                            }
                        })
                }}
                <kbd class="shrink-0 rounded border border-edge-subtle px-1.5 py-0.5 font-mono text-micro \
                            text-fg-tertiary pointer-coarse:hidden">
                    "Esc"
                </kbd>
            </div>

            <div
                id=RESULTS_ID
                class="ambient-scroll max-h-[min(30rem,65dvh)] overflow-y-auto pb-2"
                style:--ambient-hue=crate::ambient::hue_style()
                role="listbox"
                aria-label="Results"
            >
                {move || {
                    let groups = groups.get();
                    if groups.is_empty() {
                        return view! {
                            <div class="px-4 py-10 text-center text-xs text-fg-tertiary">
                                "No effect, scene, or page matches."
                            </div>
                        }.into_any();
                    }
                    let mut index = 0;
                    groups
                        .into_iter()
                        .map(|group| {
                            let start = index;
                            index += group.entries.len();
                            view! {
                                <div role="group" aria-label=group.title>
                                    <div
                                        class=format!("px-4 pb-1 pt-3 {}", label_class(LabelSize::Small, LabelTone::Default))
                                        aria-hidden="true"
                                    >
                                        {group.title}
                                    </div>
                                    {group
                                        .entries
                                        .into_iter()
                                        .enumerate()
                                        .map(|(offset, entry)| view! {
                                            <PaletteOption
                                                entry=entry
                                                index=start + offset
                                                lit=lit
                                                point=point
                                                run=run_entry
                                            />
                                        })
                                        .collect_view()}
                                </div>
                            }
                        })
                        .collect_view()
                        .into_any()
                }}
            </div>
        </div>
    }
}

fn option_id(index: usize) -> String {
    format!("palette-opt-{index}")
}

/// One result row. Every kind has the same anatomy, so the names line up:
/// a picture or a glyph, the name, and one quiet word on the right.
#[component]
fn PaletteOption(
    entry: PaletteEntry,
    index: usize,
    lit: Memo<Option<usize>>,
    point: Callback<PaletteKey>,
    run: Callback<PaletteEntry>,
) -> impl IntoView {
    let key = entry.key();
    let unavailable = matches!(&entry, PaletteEntry::Scene(row) if row.unavailable.is_some());
    let is_lit = move || lit.get() == Some(index);
    let (picture, name, note) = match entry.clone() {
        PaletteEntry::Effect(effect) => (
            view! { <EffectPicture effect=(*effect).clone() /> }.into_any(),
            view! { <span class="truncate">{effect.name.clone()}</span> }.into_any(),
            Some(view! { <span class="capitalize">{effect.category.as_str()}</span> }.into_any()),
        ),
        PaletteEntry::Scene(row) => {
            let words = row
                .note()
                .map(str::to_owned)
                .or_else(|| row.is_on().then(|| "On".to_owned()));
            let is_on = row.is_on();
            (
                view! {
                    <PaletteGlyph icon=if is_on { LuCheck } else { LuPalette } on=is_on />
                }
                .into_any(),
                view! {
                    <span class="truncate">{row.label.clone()}</span>
                    {row.locked.then(|| view! { <LockGlyph /> })}
                }
                .into_any(),
                words.map(IntoAny::into_any),
            )
        }
        PaletteEntry::Page(page) => (
            view! { <PaletteGlyph icon=page.icon on=false /> }.into_any(),
            view! { <span class="truncate">{page.label}</span> }.into_any(),
            None,
        ),
    };

    view! {
        <button
            type="button"
            tabindex="-1"
            class="flex min-h-10 w-full items-center gap-3 px-4 py-1.5 text-left text-sm \
                   text-fg-secondary aria-disabled:cursor-not-allowed aria-selected:bg-accent/10 \
                   aria-selected:text-fg-primary pointer-coarse:min-h-[44px]"
            id=option_id(index)
            role="option"
            aria-selected=move || is_lit().to_string()
            aria-disabled=unavailable.then_some("true")
            // `mousemove`, not `mouseenter`: arrow-key scrolling
            // slides rows under a stationary cursor, and the
            // resulting enter events would fight the keyboard.
            on:mousemove=move |_| point.run(key.clone())
            on:click=move |_| run.run(entry.clone())
        >
            {picture}
            <span class="flex min-w-0 flex-1 items-center gap-2" class:opacity-60=unavailable>
                {name}
            </span>
            {note.map(|note| view! {
                <span class="min-w-0 max-w-[50%] shrink-0 truncate text-caption text-fg-tertiary">{note}</span>
            })}
        </button>
    }
}

/// The glyph of a scene or a page, in a box the size of an effect's picture.
#[component]
fn PaletteGlyph(icon: icondata_core::Icon, on: bool) -> impl IntoView {
    view! {
        <span
            class="flex h-6 w-9 shrink-0 items-center justify-center"
            class=("text-accent", on)
            class=("text-fg-tertiary", !on)
        >
            <Icon icon=icon width="15px" height="15px" />
        </span>
    }
}

/// An effect's cover, over its category's color until it loads or when it
/// has none.
#[component]
fn EffectPicture(effect: EffectSummary) -> impl IntoView {
    let cover = use_media_source(Signal::stored(effect.cover_image_url), MediaUse::Artwork);
    let (hidden, set_hidden) = signal(false);
    let rgb = category_accent_rgb(effect.category.as_str());
    view! {
        <span
            class="relative h-6 w-9 shrink-0 overflow-hidden rounded"
            style=format!("background: rgba({rgb}, 0.35)")
            aria-hidden="true"
        >
            {move || cover.get().url().filter(|_| !hidden.get()).map(|url| view! {
                <img
                    class="absolute inset-0 h-full w-full object-cover"
                    src=url
                    alt=""
                    decoding="async"
                    on:error=move |_| set_hidden.set(true)
                />
            })}
        </span>
    }
}
