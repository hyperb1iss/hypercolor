//! Effect card: a tile of cover or live-captured artwork with the effect's
//! name, what it is playing on, and what it reacts to.
//!
//! Background resolution cascades (highest to lowest priority): the cover image
//! the daemon advertises on each effect, then an opportunistic thumbnail
//! captured client-side from the live canvas and cached in localStorage, then a
//! category-coloured radial gradient. The cover paints on top when it loads;
//! otherwise its `onerror` hides the element and the lower layers remain
//! visible.
//!
//! Artwork is anything from black to white, so the words never sit on it
//! bare: the block that holds them carries its own scrim, which is already
//! dark where the first line starts however many lines there are.

use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api::EffectSummary;
use crate::color;
use crate::components::scene_picker::model::MAX_DOTS;
use crate::components::zone_now_playing::{AssignedZone, assigned_to};
use crate::components::zone_tabs::ZoneDot;
use crate::icons::*;
use crate::media::{MediaUse, use_media_source};
use crate::pages::effects::filters::Reaction;
use crate::style_utils::category_style;
use crate::thumbnails::{Thumbnail, ThumbnailStore};

/// The scrim behind a card's words. It ramps up over the block's top
/// padding, so every line has at least the darker stop behind it.
const SCRIM: &str = "background: linear-gradient(180deg, \
     rgba(0, 0, 0, 0) 0, rgba(0, 0, 0, 0.74) 2.25rem, rgba(0, 0, 0, 0.88) 100%)";

/// Cinematic effect card for the browse grid.
#[component]
pub fn EffectCard(
    effect: EffectSummary,
    #[prop(into)] is_active: Signal<bool>,
    #[prop(into)] is_favorite: Signal<bool>,
    /// Assigned zones and their pause states, in scene order.
    #[prop(optional, into)]
    active_zones: Signal<Vec<AssignedZone>>,
    #[prop(into)] on_apply: Callback<String>,
    #[prop(into)] on_toggle_favorite: Callback<String>,
    /// Index for stagger animation (clamped to 12).
    #[prop(default = 0)]
    index: usize,
) -> impl IntoView {
    let name = effect.name.clone();
    let description = Some(effect.description.clone()).filter(|text| !text.is_empty());
    let tooltip = description.clone();
    let category = effect.category;
    let runnable = effect.runnable;
    let reactions = Reaction::ALL
        .into_iter()
        .filter(|reaction| reaction.drives(&effect))
        .collect::<Vec<_>>();
    let is_calibration = effect.name.eq_ignore_ascii_case("Calibration")
        || effect
            .tags
            .iter()
            .any(|tag| tag.eq_ignore_ascii_case("calibration"));

    let (_, fallback_rgb) = category_style(category.as_str());
    let fallback_rgb = fallback_rgb.to_string();

    // Per-card reactive thumbnail — the store is a context, so every card
    // hits the same HashMap but only this card's derived signal reacts when
    // its own key updates.
    let thumb_store = use_context::<ThumbnailStore>();
    let thumb_id = effect.id.clone();
    let thumb_version = effect.version.clone();
    let thumbnail: Signal<Option<Thumbnail>> =
        Signal::derive(move || thumb_store.and_then(|store| store.get(&thumb_id, &thumb_version)));

    // Accent color drives the glow ring and the text tints. Prefer the
    // captured palette's primary; fall back to category accent otherwise.
    // `Signal::derive` is `Copy`, so this can be freely reused across
    // multiple `move ||` style closures.
    let accent_rgb: Signal<String> = {
        let fallback = fallback_rgb.clone();
        Signal::derive(move || {
            thumbnail
                .get()
                .map(|t| t.palette.primary)
                .unwrap_or_else(|| fallback.clone())
        })
    };

    // Tinted text colors derived from the palette primary. Same hue as the
    // accent but locked to a readable lightness band so titles/descriptions
    // feel like they belong to this specific card rather than being generic
    // white. Re-computes only when the accent changes (Memo caches the String).
    let title_tint = Memo::new(move |_| color::accent_text_tint(&accent_rgb.get(), 0.86, 0.65));
    let body_tint = Memo::new(move |_| color::accent_text_tint(&accent_rgb.get(), 0.78, 0.22));

    let click_id = effect.id.clone();
    let fav_id = effect.id.clone();
    let stagger = (index.min(12) + 1).to_string();
    let cover = use_media_source(
        Signal::stored(effect.cover_image_url.clone()),
        MediaUse::Artwork,
    );
    let (cover_hidden, set_cover_hidden) = signal(false);

    view! {
        <div
            class=move || {
                let base = "@container relative rounded-xl border text-left w-full group overflow-hidden \
                            card-hover animate-enter-up aspect-[4/3] effect-card content-auto-card";
                let state = if is_active.get() {
                    "border-accent"
                } else if !runnable {
                    "border-edge-subtle opacity-70 grayscale"
                } else {
                    "border-edge-subtle hover:border-edge-default"
                };
                format!("{base} {state} stagger-{}", stagger)
            }
            style:--glow-rgb=move || accent_rgb.get()
        >
            // ── Background layers ────────────────────────────────────────
            // Paint order (bottom to top): category gradient → opportunistic
            // thumbnail div (when cached) → curated <img> (when reachable).
            // `onerror` on the curated image hides it so a missing screenshot
            // falls back through the stack naturally.
            {
                let fallback = fallback_rgb.clone();
                move || thumbnail.get().map_or_else(
                    || {
                        let bg = format!(
                            "background: \
                             radial-gradient(ellipse at 30% 25%, rgba({fb}, 0.28) 0%, transparent 55%), \
                             radial-gradient(ellipse at 75% 85%, rgba({fb}, 0.15) 0%, transparent 60%), \
                             linear-gradient(135deg, rgba(18, 14, 28, 1) 0%, rgba(10, 8, 18, 1) 100%)",
                            fb = fallback,
                        );
                        view! { <div class="absolute inset-0 pointer-events-none" style=bg /> }
                            .into_any()
                    },
                    |thumb| {
                        let bg = format!(
                            "background-image: url({}); background-size: cover; background-position: center",
                            thumb.data_url
                        );
                        view! {
                            <div
                                class="absolute inset-0 pointer-events-none scale-[1.02] \
                                       transition-transform duration-500 group-hover:scale-[1.06]"
                                style=bg
                            />
                        }.into_any()
                    },
                )
            }
            // `loading="lazy"` on absolute-positioned images breaks Chrome's
            // visibility math — cards below the first row never trigger a load.
            // `decoding="async"` still lets the browser off-thread decode.
            {move || cover.get().url().map(|url| view! {
                <img
                    class=move || {
                        let base = "absolute inset-0 w-full h-full object-cover pointer-events-none \
                                    scale-[1.02] transition-transform duration-500 group-hover:scale-[1.06]";
                        if cover_hidden.get() { "hidden" } else { base }
                    }
                    src=url
                    alt=""
                    decoding="async"
                    fetchpriority="low"
                    on:error=move |_| set_cover_hidden.set(true)
                />
            })}


            // ── Active-state accents ─────────────────────────────────────
            {move || is_active.get().then(|| view! {
                <div
                    class="absolute inset-0 rounded-xl pointer-events-none"
                    style="box-shadow: inset 0 0 0 1px var(--accent)"
                />
            })}

            // ── Favorite heart (top-right, floats above everything) ──────
            <button
                class="touch-hit absolute top-2 right-2 z-20 p-1.5 rounded-full \
                       bg-black/55 transition-all duration-200 \
                       hover:bg-black/75 hover:scale-110 active:scale-95"
                aria-label=move || if is_favorite.get() {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                }
                aria-pressed=move || is_favorite.get().to_string()
                on:click={
                    let fav_id = fav_id.clone();
                    move |ev: web_sys::MouseEvent| {
                        ev.stop_propagation();
                        on_toggle_favorite.run(fav_id.clone());
                    }
                }
            >
                {move || {
                    let fav = is_favorite.get();
                    let (span_class, icon_style) = if fav {
                        (
                            "text-coral",
                            "fill: currentColor; filter: drop-shadow(0 0 6px rgba(255,106,193,0.7))",
                        )
                    } else {
                        ("text-white/90 hover:text-white", "")
                    };
                    view! {
                        <span class=span_class>
                            <Icon icon=LuHeart width="14px" height="14px" style=icon_style />
                        </span>
                    }
                }}
            </button>

            // ── Content overlay (clickable, fills the card) ──────────────
            <button
                class="absolute inset-0 z-10 flex flex-col justify-end text-left \
                       disabled:cursor-not-allowed"
                disabled=!runnable
                title=tooltip
                on:click=move |_| {
                    if runnable {
                        on_apply.run(click_id.clone());
                    }
                }
            >
                <div class="w-full px-3 pb-2.5 pt-9" style=SCRIM>
                    // Tinted with the palette's primary, pushed near white.
                    <h3
                        class="text-[15px] font-semibold line-clamp-2 leading-tight"
                        style:color=move || format!("rgb({})", title_tint.get())
                    >
                        {name}
                    </h3>

                    // Assignment says nothing about connected devices.
                    {move || {
                        let zones = active_zones.get();
                        (!zones.is_empty()).then(|| {
                            let label = assigned_to(&zones);
                            let title = label.clone();
                            view! {
                                <div
                                    class="mt-1 flex min-w-0 items-baseline gap-1.5 text-caption text-white/90"
                                    title=title
                                >
                                    // The scrim is dark in both themes, and
                                    // so is the scope the dots resolve in.
                                    <span class="flex shrink-0 gap-1" data-theme="dark">
                                        {zones
                                            .into_iter()
                                            .take(MAX_DOTS)
                                            .map(|zone| view! {
                                                <ZoneDot color=Signal::stored(zone.color) />
                                            })
                                            .collect_view()}
                                    </span>
                                    <span class="line-clamp-2 leading-tight">{label}</span>
                                </div>
                            }
                        })
                    }}

                    // A small card has no room for more than its name; the
                    // description is its tooltip there.
                    {description.map(|description| view! {
                        <p
                            class="mt-1 hidden text-caption leading-snug @min-[232px]:line-clamp-2"
                            style:color=move || format!("rgb({})", body_tint.get())
                        >
                            {description}
                        </p>
                    })}

                    <div class="mt-1.5 flex items-center justify-between gap-2 text-caption text-white/85">
                        <span class="flex min-w-0 items-center gap-1.5">
                            <span
                                class="h-1.5 w-1.5 shrink-0 rounded-full"
                                style=format!("background: rgb({fallback_rgb})")
                            />
                            <span class="truncate capitalize">
                                {if runnable { category.as_str() } else { "Not available here" }}
                            </span>
                        </span>
                        <span class="flex shrink-0 items-center gap-1.5">
                            {is_calibration.then(|| view! {
                                <span title="Helps you line up your layout">"Setup"</span>
                            })}
                            {reactions
                                .into_iter()
                                .map(|reaction| view! {
                                    <span
                                        class="flex"
                                        role="img"
                                        title=reaction.note()
                                        aria-label=reaction.note()
                                    >
                                        <Icon icon=reaction.icon() width="12px" height="12px" />
                                    </span>
                                })
                                .collect_view()}
                        </span>
                    </div>
                </div>
            </button>
        </div>
    }
}
