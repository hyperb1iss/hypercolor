//! The browse half of the Effects page: categories, then the grid.

use hypercolor_types::effect::EffectCategory;
use leptos::prelude::*;

use super::filters::{CategoryRow, EffectFilter};
use crate::api::EffectSummary;
use crate::app::{CatalogState, EffectsContext, WsContext};
use crate::components::effect_card::EffectCard;
use crate::components::empty_state::EmptyState;
use crate::components::zone_now_playing::{ApplyTarget, Assignments};
use crate::icons::{LuSearchX, LuTriangleAlert};
use crate::zones::ZonesContext;

/// The grid's columns: at least two, then as many as fit at `--card-min`.
const GRID: &str = "grid gap-[12px] \
     grid-cols-[repeat(auto-fill,minmax(min(calc(50%_-_6px),var(--card-min)),1fr))]";
/// The least width of a card beside the preview, and across the page.
const CARD_BESIDE_PREVIEW: &str = "184px";
const CARD_ACROSS_PAGE: &str = "232px";

/// The effects to pick from. The categories stay put while the grid
/// scrolls beneath them, except where the page itself is one column and
/// scrolls as a whole.
#[component]
pub fn BrowsePane(
    filter: RwSignal<EffectFilter>,
    search: ReadSignal<String>,
    set_search: WriteSignal<String>,
    assignments: Assignments,
    on_apply: Callback<String>,
    /// Whether the page shows one half at a time.
    narrow: Signal<bool>,
    /// Whether the preview, with its zone tabs, is on show beside the grid.
    beside_preview: Signal<bool>,
) -> impl IntoView {
    let ws = expect_context::<WsContext>();
    let fx = expect_context::<EffectsContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let phone = crate::viewport::is_phone_layout();

    let present = Memo::new(move |_| {
        fx.effects_index.with(|effects| {
            let mut present = Vec::new();
            for entry in effects {
                let category = entry.effect.category;
                if category != EffectCategory::Display && !present.contains(&category) {
                    present.push(category);
                }
            }
            present
        })
    });
    let shown_effects = Memo::new(move |_| {
        let term = search.get().trim().to_lowercase();
        filter.with(|filter| {
            fx.favorite_ids.with(|favorites| {
                fx.effects_index.with(|effects| {
                    effects
                        .iter()
                        .filter(|entry| {
                            filter.admits(&entry.effect, favorites.contains(&entry.effect.id))
                                && entry.matches_search(&term)
                        })
                        .map(|entry| entry.effect.clone())
                        .collect::<Vec<_>>()
                })
            })
        })
    });
    let shown = Memo::new(move |_| {
        let total = fx.effects_index.with(|effects| {
            effects
                .iter()
                .filter(|entry| entry.effect.category != EffectCategory::Display)
                .count()
        });
        (shown_effects.with(Vec::len), total)
    });
    let loading = Memo::new(move |_| fx.catalog_state.get() == CatalogState::Loading);
    let failed = Memo::new(move |_| fx.catalog_state.get() == CatalogState::Failed);
    let nothing_matches = Memo::new(move |_| {
        let (shown, total) = shown.get();
        shown == 0 && total > 0
    });
    // The zone an effect lands in. The preview's own zone tabs choose it
    // while they are on show, so this one stands in for them.
    let names_target = Memo::new(move |_| {
        !beside_preview.get()
            && (zones_ctx.multi_zone.get()
                || ws.output_paused.get()
                || zones_ctx.target_zone().is_some_and(|zone| !zone.enabled))
    });
    let on_toggle_favorite = Callback::new(move |id: String| fx.toggle_favorite(id));
    let card = move |index: usize, effect: EffectSummary| {
        let effect_id = effect.id.clone();
        let favorite_id = effect.id.clone();
        let assignment =
            Memo::new(move |_| assignments.with(|by_id| by_id.get(&effect_id).cloned()));
        let is_active = Signal::derive(move || {
            assignment.with(|item| item.as_ref().is_some_and(|item| item.enabled))
        });
        let is_favorite =
            Signal::derive(move || fx.favorite_ids.with(|ids| ids.contains(&favorite_id)));
        let active_zone_names = Signal::derive(move || {
            assignment.with(|item| match item {
                Some(item) if zones_ctx.multi_zone.get() || !item.enabled => item.labels.clone(),
                _ => Vec::new(),
            })
        });
        view! {
            <EffectCard
                effect=effect
                is_active=is_active
                is_favorite=is_favorite
                active_zone_names=active_zone_names
                on_apply=on_apply
                on_toggle_favorite=on_toggle_favorite
                index=index
            />
        }
    };
    let card_min = move || {
        if beside_preview.get() || narrow.get() {
            CARD_BESIDE_PREVIEW
        } else {
            CARD_ACROSS_PAGE
        }
    };

    view! {
        <div
            class="flex min-w-0 flex-1 flex-col gap-3"
            class=("min-h-0", move || !narrow.get())
        >
            <Show when=move || names_target.get()>
                <div class="shrink-0">
                    <ApplyTarget />
                </div>
            </Show>
            <div class="shrink-0" class=("-my-2", phone)>
                <CategoryRow filter=filter present=present shown=shown catalog_state=fx.catalog_state phone=phone />
            </div>
            <div
                class=move || if narrow.get() {
                    ""
                } else {
                    "ambient-scroll min-h-0 flex-1 overflow-y-auto"
                }
                style:--ambient-hue=crate::ambient::hue_style()
            >
                <div class=GRID style:--card-min=card_min aria-busy=move || loading.get().to_string()>
                    <Show when=move || loading.get()>
                        <CardPlaceholders />
                    </Show>
                    // Keyed, so narrowing the grid keeps the cards that stay.
                    // An effect installed again keeps its id, so the key also
                    // holds what its card says. The index only staggers a
                    // card's entrance.
                    <For
                        each=move || shown_effects.get().into_iter().enumerate()
                        key=|(_, effect)| card_key(effect)
                        children=move |(index, effect)| card(index, effect)
                    />
                </div>
                <Show when=move || failed.get()>
                    <EmptyState
                        icon=LuTriangleAlert
                        title="Effects didn't load"
                        hint="Hypercolor didn't send its effect list. Your lights keep playing."
                    >
                        <button
                            type="button"
                            class="rounded-lg border border-edge-subtle bg-surface-overlay px-3 py-2 text-xs \
                                   font-medium text-fg-primary transition-colors hover:bg-surface-hover \
                                   btn-press glow-ring pointer-coarse:min-h-[44px]"
                            on:click=move |_| fx.refresh_effects.run(())
                        >
                            "Try again"
                        </button>
                    </EmptyState>
                </Show>
                <Show when=move || nothing_matches.get()>
                    <EmptyState
                        icon=LuSearchX
                        title="No effects match"
                        hint="Try another word, or clear the search and filters."
                    >
                        <button
                            type="button"
                            class="rounded-lg border border-edge-subtle bg-surface-overlay px-3 py-2 text-xs \
                                   font-medium text-fg-primary transition-colors hover:bg-surface-hover \
                                   btn-press glow-ring pointer-coarse:min-h-[44px]"
                            on:click=move |_| {
                                set_search.set(String::new());
                                filter.set(EffectFilter::default());
                            }
                        >
                            "Show all effects"
                        </button>
                    </EmptyState>
                </Show>
            </div>
        </div>
    }
}

/// What a card is keyed by: the effect, and everything the card says about
/// it that a new version can change.
fn card_key(effect: &EffectSummary) -> impl Eq + std::hash::Hash + use<> {
    (
        effect.id.clone(),
        effect.name.clone(),
        effect.description.clone(),
        effect.author.clone(),
        effect.version.clone(),
        effect.cover_image_url.clone(),
        effect.category.to_string(),
        effect.tags.clone(),
        effect.runnable,
        effect.audio_reactive,
    )
}

/// Card-shaped stand-ins while the catalog loads.
#[component]
fn CardPlaceholders() -> impl IntoView {
    (0..12)
        .map(|_| {
            view! {
                <div
                    class="aspect-[4/3] animate-pulse rounded-xl border border-edge-subtle bg-surface-overlay"
                    aria-hidden="true"
                />
            }
        })
        .collect_view()
}
