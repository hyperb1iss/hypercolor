//! What the effect grid is narrowed to, and the filter controls the page
//! shows for it.

use std::collections::BTreeSet;

use hypercolor_types::effect::EffectCategory;
use leptos::ev;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api::EffectSummary;
use crate::app::CatalogState;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::icons::*;
use crate::style_utils::category_accent_rgb;

const CATEGORY_KEY: &str = "hc-fx-category";
const FAVORITES_KEY: &str = "hc-fx-favorites";
const REACTIONS_KEY: &str = "hc-fx-reacts";
const AUTHORS_KEY: &str = "hc-fx-authors";

/// The categories of the effect browser, in the order they are offered.
///
/// `Display` is absent: display faces are authored with the Face SDK,
/// render on screens, and are picked in Studio.
pub const CATEGORIES: [EffectCategory; 9] = [
    EffectCategory::Ambient,
    EffectCategory::Audio,
    EffectCategory::Generative,
    EffectCategory::Particle,
    EffectCategory::Scenic,
    EffectCategory::Interactive,
    EffectCategory::Fun,
    EffectCategory::Source,
    EffectCategory::Utility,
];

/// Something outside the effect that changes what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reaction {
    /// Music and other sound.
    Sound,
    /// What a screen shows.
    Screen,
    /// Key presses and the pointer.
    Input,
}

impl Reaction {
    pub const ALL: [Self; 3] = [Self::Sound, Self::Screen, Self::Input];

    /// The name a filter gives it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sound => "Sound",
            Self::Screen => "Your screen",
            Self::Input => "Keys and pointer",
        }
    }

    /// What a badge says about an effect that has it.
    #[must_use]
    pub const fn note(self) -> &'static str {
        match self {
            Self::Sound => "Reacts to sound",
            Self::Screen => "Reacts to your screen",
            Self::Input => "Reacts to keys and pointer",
        }
    }

    #[must_use]
    pub fn icon(self) -> icondata::Icon {
        match self {
            Self::Sound => LuAudioLines,
            Self::Screen => LuMonitor,
            Self::Input => LuKeyboard,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Sound => "sound",
            Self::Screen => "screen",
            Self::Input => "input",
        }
    }

    /// Whether `effect` reacts to it.
    #[must_use]
    pub fn drives(self, effect: &EffectSummary) -> bool {
        match self {
            Self::Sound => effect.audio_reactive || effect.capabilities.audio_reactive,
            Self::Screen => effect.capabilities.screen_reactive,
            Self::Input => effect.input_reactive || effect.capabilities.input_reactive,
        }
    }
}

/// Everything the grid is narrowed to besides the search text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectFilter {
    pub category: Option<EffectCategory>,
    pub favorites: bool,
    /// Effects that react to any of these. Empty means no limit.
    pub reactions: BTreeSet<Reaction>,
    /// Effects by any of these. Empty means no limit.
    pub authors: BTreeSet<String>,
}

impl EffectFilter {
    /// Whether an effect passes. Display faces never do.
    #[must_use]
    pub fn admits(&self, effect: &EffectSummary, favorite: bool) -> bool {
        effect.category != EffectCategory::Display
            && self
                .category
                .is_none_or(|category| effect.category == category)
            && (!self.favorites || favorite)
            && (self.reactions.is_empty()
                || self
                    .reactions
                    .iter()
                    .any(|reaction| reaction.drives(effect)))
            && (self.authors.is_empty() || self.authors.contains(&effect.author))
    }

    /// How many limits sit behind the Filters button, out of sight until
    /// it opens.
    #[must_use]
    pub fn tucked_away(&self) -> usize {
        self.reactions.len() + self.authors.len()
    }

    /// The filter as this browser last had it.
    #[must_use]
    pub fn restore() -> Self {
        let list = |key: &str| {
            crate::storage::get(key)
                .unwrap_or_default()
                .split(',')
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        };
        let reactions = list(REACTIONS_KEY);
        Self {
            category: crate::storage::get_parsed(CATEGORY_KEY)
                .filter(|category| CATEGORIES.contains(category)),
            favorites: crate::storage::get(FAVORITES_KEY).as_deref() == Some("true"),
            reactions: Reaction::ALL
                .into_iter()
                .filter(|reaction| reactions.contains(reaction.key()))
                .collect(),
            authors: crate::storage::get(AUTHORS_KEY)
                .map(|stored| stored_authors(&stored))
                .unwrap_or_default(),
        }
    }

    /// Keep the filter for the next visit.
    pub fn remember(&self) {
        let category = self.category.map_or("all", EffectCategory::as_str);
        crate::storage::set(CATEGORY_KEY, category);
        crate::storage::set(FAVORITES_KEY, &self.favorites.to_string());
        let reactions = self.reactions.iter().map(|reaction| reaction.key());
        crate::storage::set(REACTIONS_KEY, &reactions.collect::<Vec<_>>().join(","));
        if let Ok(authors) = serde_json::to_string(&self.authors) {
            crate::storage::set(AUTHORS_KEY, &authors);
        }
    }
}

/// The authors a browser kept: a JSON list, since a name can hold a comma,
/// or the comma-separated one earlier versions wrote.
#[must_use]
pub fn stored_authors(stored: &str) -> BTreeSet<String> {
    serde_json::from_str(stored).unwrap_or_else(|_| {
        stored
            .split(',')
            .filter(|author| !author.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

/// Add `entry` to a set of limits, or take it back out.
fn toggle<T: Ord>(set: &mut BTreeSet<T>, entry: T) {
    if !set.remove(&entry) {
        set.insert(entry);
    }
}

/// The categories, always on show: chips that wrap, or one row that scrolls
/// sideways on a phone. A category nothing belongs to is left out unless it
/// is the one selected.
#[component]
pub fn CategoryRow(
    filter: RwSignal<EffectFilter>,
    /// The categories at least one effect belongs to.
    present: Memo<Vec<EffectCategory>>,
    /// How many effects show, and how many there are.
    shown: Memo<(usize, usize)>,
    catalog_state: Memo<CatalogState>,
    #[prop(into)] phone: Signal<bool>,
) -> impl IntoView {
    let offered = Memo::new(move |_| {
        let selected = filter.with(|filter| filter.category);
        present.with(|present| {
            CATEGORIES
                .into_iter()
                .filter(|category| present.contains(category) || selected == Some(*category))
                .collect::<Vec<_>>()
        })
    });
    let chip = move |category: Option<EffectCategory>| {
        let selected = Memo::new(move |_| filter.with(|filter| filter.category == category));
        view! {
            <button
                type="button"
                class="relative touch-hit-y inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full border \
                       px-2.5 text-xs font-medium capitalize transition-colors duration-150 btn-press \
                       pointer-coarse:min-w-[44px] pointer-coarse:justify-center"
                class=("border-accent/45", selected)
                class=("bg-accent/14", selected)
                class=("text-fg-primary", selected)
                class=("border-edge-subtle", move || !selected.get())
                class=("text-fg-secondary", move || !selected.get())
                class=("hover:border-edge-default", move || !selected.get())
                class=("hover:text-fg-primary", move || !selected.get())
                aria-pressed=move || selected.get().to_string()
                on:click=move |_| filter.update(|filter| filter.category = category)
            >
                {category.map(|category| view! {
                    <span
                        class="h-1.5 w-1.5 shrink-0 rounded-full"
                        style=format!("background: rgb({})", category_accent_rgb(category.as_str()))
                        aria-hidden="true"
                    />
                })}
                {category.map_or("All", EffectCategory::as_str)}
            </button>
        }
    };

    view! {
        <div
            class="flex items-center gap-1.5"
            class=("flex-wrap", move || !phone.get())
            class=("overflow-x-auto", phone)
            class=("scrollbar-none", phone)
            // Room for the focus ring and the finger-sized hit area, which
            // the sideways scroller clips.
            class=("py-2", phone)
            role="group"
            aria-label="Category"
        >
            {chip(None)}
            <For each=move || offered.get() key=|category| *category let:category>
                {chip(Some(category))}
            </For>
            <span
                class="ml-auto shrink-0 pl-1.5 text-caption tabular-nums text-fg-tertiary"
                class:hidden=phone
                role="status"
            >
                {move || {
                    let (shown, total) = shown.get();
                    if total == 0 {
                        match catalog_state.get() {
                            CatalogState::Loading => "Loading effects".to_owned(),
                            CatalogState::Ready => "0 effects".to_owned(),
                            CatalogState::Failed => String::new(),
                        }
                    } else if shown == total {
                        format!("{total} effects")
                    } else {
                        format!("{shown} of {total} effects")
                    }
                }}
            </span>
        </div>
    }
}

/// The favorites switch: a heart and how many there are.
#[component]
pub fn FavoritesToggle(
    filter: RwSignal<EffectFilter>,
    #[prop(into)] count: Signal<usize>,
) -> impl IntoView {
    let on = Memo::new(move |_| filter.with(|filter| filter.favorites));
    view! {
        <button
            type="button"
            class=TOOLBAR_BUTTON
            class=("border-accent/45", on)
            class=("bg-accent/14", on)
            class=("text-fg-primary", on)
            class=("border-edge-subtle", move || !on.get())
            class=("text-fg-secondary", move || !on.get())
            aria-pressed=move || on.get().to_string()
            aria-label=move || format!("Favorites, {}", count.get())
            title="Show only favorites"
            on:click=move |_| {
                filter.update(|filter| filter.favorites = !filter.favorites);
            }
        >
            <span class="flex text-coral" aria-hidden="true">
                {move || view! {
                    <Icon
                        icon=LuHeart
                        width="13px"
                        height="13px"
                        style=if on.get() { "fill: currentColor" } else { "" }
                    />
                }}
            </span>
            <span class="tabular-nums">{move || count.get()}</span>
        </button>
    }
}

const TOOLBAR_BUTTON: &str = "inline-flex shrink-0 items-center gap-1.5 rounded-lg border px-2.5 py-1.5 \
     text-xs font-medium transition-colors duration-150 btn-press hover:bg-surface-hover \
     pointer-coarse:min-h-[44px] pointer-coarse:min-w-[44px] pointer-coarse:justify-center";

/// The less common limits, behind one button: what an effect reacts to,
/// and who made it once there is more than one author.
#[component]
pub fn MoreFilters(filter: RwSignal<EffectFilter>, authors: Memo<Vec<String>>) -> impl IntoView {
    let (open, set_open) = signal(false);
    let trigger = NodeRef::<leptos::html::Button>::new();
    let count = Memo::new(move |_| filter.with(EffectFilter::tucked_away));
    let on_keydown = move |event: ev::KeyboardEvent| {
        if event.key() == "Escape" && open.get_untracked() {
            event.prevent_default();
            set_open.set(false);
            if let Some(trigger) = trigger.get_untracked() {
                let _ = trigger.focus();
            }
        }
    };

    view! {
        <div class="relative shrink-0" on:keydown=on_keydown>
            <button
                node_ref=trigger
                type="button"
                class=TOOLBAR_BUTTON
                class=("border-accent/45", move || count.get() > 0)
                class=("bg-accent/14", move || count.get() > 0)
                class=("text-fg-primary", move || count.get() > 0)
                class=("border-edge-subtle", move || count.get() == 0)
                class=("text-fg-secondary", move || count.get() == 0)
                aria-expanded=move || open.get().to_string()
                aria-haspopup="dialog"
                on:click=move |_| {
                        set_open.update(|open| *open = !*open);
                }
            >
                <Icon icon=LuSlidersHorizontal width="13px" height="13px" />
                "Filters"
                {move || (count.get() > 0).then(|| view! {
                    <span class="flex h-4 min-w-4 items-center justify-center rounded-full bg-accent/25 px-1 text-micro tabular-nums">
                        {count.get()}
                    </span>
                })}
            </button>

            <Show when=move || open.get()>
                <div class="fixed inset-0 z-20" on:click=move |_| set_open.set(false) />
                <div
                    class="absolute right-0 top-full z-30 mt-1 max-h-[min(420px,70vh)] w-[232px] overflow-y-auto \
                           rounded-xl border border-edge-subtle bg-surface-overlay p-2 dropdown-glow \
                           animate-enter-fade scrollbar-dropdown"
                    role="dialog"
                    aria-label="Filters"
                >
                    <FilterHeading text="Reacts to" />
                    {Reaction::ALL
                        .into_iter()
                        .map(|reaction| view! {
                            <FilterCheck
                                label=reaction.label()
                                icon=Some(reaction.icon())
                                checked=Signal::derive(move || {
                                    filter.with(|filter| filter.reactions.contains(&reaction))
                                })
                                on_toggle=Callback::new(move |()| {
                                    filter.update(|filter| toggle(&mut filter.reactions, reaction));
                                })
                            />
                        })
                        .collect_view()}
                    {move || (authors.with(Vec::len) > 1).then(|| view! {
                        <div class="mt-1.5">
                            <FilterHeading text="Made by" />
                            {authors
                                .get()
                                .into_iter()
                                .map(|author| {
                                    let name = StoredValue::new(author.clone());
                                    view! {
                                        <FilterCheck
                                            label=author
                                            checked=Signal::derive(move || {
                                                name.with_value(|name| {
                                                    filter.with(|filter| filter.authors.contains(name))
                                                })
                                            })
                                            on_toggle=Callback::new(move |()| {
                                                filter.update(|filter| {
                                                    toggle(&mut filter.authors, name.get_value());
                                                });
                                            })
                                        />
                                    }
                                })
                                .collect_view()}
                        </div>
                    })}
                    <button
                        type="button"
                        class="mt-1.5 w-full rounded-md px-2 py-1.5 text-left text-xs text-fg-secondary \
                               transition-colors hover:bg-surface-hover hover:text-fg-primary \
                               disabled:cursor-default disabled:text-fg-tertiary disabled:hover:bg-transparent \
                               pointer-coarse:min-h-[44px]"
                        disabled=move || count.get() == 0
                        on:click=move |_| filter.update(|filter| {
                            filter.reactions.clear();
                            filter.authors.clear();
                        })
                    >
                        "Clear these filters"
                    </button>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn FilterHeading(text: &'static str) -> impl IntoView {
    view! {
        <div class=format!("px-2 pb-1 pt-1 {}", label_class(LabelSize::Small, LabelTone::Default))>
            {text}
        </div>
    }
}

/// One limit that can be on or off beside others.
#[component]
fn FilterCheck(
    #[prop(into)] label: String,
    #[prop(optional_no_strip)] icon: Option<icondata::Icon>,
    checked: Signal<bool>,
    on_toggle: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            role="checkbox"
            aria-checked=move || checked.get().to_string()
            class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-fg-primary \
                   transition-colors hover:bg-surface-hover pointer-coarse:min-h-[44px]"
            on:click=move |_| on_toggle.run(())
        >
            <span
                class="flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors"
                class=("border-accent", checked)
                class=("bg-accent", checked)
                class=("text-white", checked)
                class=("border-edge-strong", move || !checked.get())
                class=("text-transparent", move || !checked.get())
            >
                <Icon icon=LuCheck width="11px" height="11px" />
            </span>
            {icon.map(|icon| view! {
                <span class="flex shrink-0 text-fg-tertiary">
                    <Icon icon=icon width="13px" height="13px" />
                </span>
            })}
            <span class="min-w-0 truncate">{label}</span>
        </button>
    }
}
