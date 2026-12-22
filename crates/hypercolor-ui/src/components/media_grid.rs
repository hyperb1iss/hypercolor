//! Shared media catalog grid (Spec 65 §7).
//!
//! One responsive grid of media cards, used by both the `/media` catalog
//! page and the Add-layer picker's Media tab, so the two browsers cannot
//! drift. Callers own selection and empty-state handling; the grid only
//! lays out the cards and reports clicks.
//!
//! The picture is the card: it fills the tile, with the name and one quiet
//! line about it over a scrim. A kind's own color only marks that line and
//! the tile a file without a picture falls back to; selection is purple
//! like every other active state.

use hypercolor_types::asset::AssetId;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api;
use crate::components::media_kind::{
    kind_accent, kind_from_mime, kind_has_thumbnail, kind_icon, media_summary,
};
use crate::components::media_poster::use_clip_poster;
use crate::components::media_preview::asset_blob_route;
use crate::media::{MediaUse, use_media_source};

/// Column rule shared with the loading skeleton: as many cards as fit at a
/// size a picture can be recognized at, and never fewer than two.
pub const MEDIA_GRID: &str =
    "grid grid-cols-[repeat(auto-fill,minmax(min(190px,calc(50%-8px)),1fr))] gap-3";

/// Responsive grid of media cards. `selected_id` drives the highlight;
/// pass an always-`None` signal where selection is not meaningful (the
/// picker, where a click is an immediate add).
#[component]
pub fn MediaGrid(
    #[prop(into)] assets: Signal<Vec<api::MediaAssetRecord>>,
    #[prop(into)] selected_id: Signal<Option<AssetId>>,
    on_select: Callback<AssetId>,
) -> impl IntoView {
    view! {
        <div class=MEDIA_GRID>
            // Keyed by the record's last change, so a rename redraws one
            // card and every other keeps the picture it has.
            <For
                each=move || assets.get()
                key=|asset| (asset.id, asset.modified_at)
                children=move |asset| {
                    let asset_id = asset.id;
                    let is_selected = Signal::derive(move || {
                        selected_id.get() == Some(asset_id)
                    });
                    view! {
                        <AssetCard asset=asset is_selected=is_selected on_select=on_select />
                    }
                }
            />
        </div>
    }
}

#[component]
fn AssetCard(
    asset: api::MediaAssetRecord,
    #[prop(into)] is_selected: Signal<bool>,
    on_select: Callback<AssetId>,
) -> impl IntoView {
    let asset_id = asset.id;
    let kind = asset_kind(&asset);
    let accent = kind_accent(kind);
    let icon = kind_icon(kind);
    let thumbnail = use_media_source(
        Signal::stored(
            kind_has_thumbnail(kind).then(|| format!("/api/v1/assets/{asset_id}/thumbnail")),
        ),
        MediaUse::Artwork,
    );
    let poster = (kind == "video").then(|| use_clip_poster(asset_id, asset_blob_route(&asset)));
    let clip = move || poster.and_then(|poster| poster.get());
    let picture = move || {
        clip()
            .map(|clip| clip.url)
            .or_else(|| thumbnail.get().url())
    };
    let summary = move || {
        let duration = clip().map(|clip| clip.meta.duration_secs);
        media_summary(kind, duration, None)
    };

    view! {
        <button
            type="button"
            aria-current=move || is_selected.get().then_some("true")
            class="group relative block aspect-[4/3] w-full overflow-hidden rounded-xl border bg-[rgb(10,8,18)] text-left card-hover content-auto-card glow-ring"
            class=("border-accent", move || is_selected.get())
            class=("ring-1", move || is_selected.get())
            class=("ring-accent", move || is_selected.get())
            class=("border-edge-subtle", move || !is_selected.get())
            style:--glow-rgb=accent
            on:click=move |_| on_select.run(asset_id)
        >
            {move || match picture() {
                Some(url) => view! {
                    <img
                        class="absolute inset-0 h-full w-full object-cover animate-enter-fade"
                        src=url
                        alt=""
                        decoding="async"
                    />
                }
                .into_any(),
                None => view! {
                    <div
                        class="absolute inset-0 flex items-center justify-center pb-6"
                        style=format!("background: rgba({accent}, 0.08); color: rgba({accent}, 0.6)")
                    >
                        <Icon icon=icon width="36px" height="36px" />
                    </div>
                }
                .into_any(),
            }}

            <div
                class="pointer-events-none absolute inset-x-0 bottom-0 h-3/5"
                style="background: linear-gradient(180deg, transparent, rgba(0, 0, 0, 0.62) 55%, rgba(0, 0, 0, 0.88))"
            ></div>

            <div class="absolute inset-x-0 bottom-0 px-3 pb-2.5">
                <div class="truncate text-[13px] font-semibold text-white">{asset.name.clone()}</div>
                <div class="mt-0.5 flex items-center gap-1.5 text-caption tabular-nums text-white/80">
                    <span
                        class="h-1.5 w-1.5 shrink-0 rounded-full"
                        style=format!("background: rgb({accent})")
                    ></span>
                    {summary}
                </div>
            </div>
        </button>
    }
}

/// Coarse media kind from a record's MIME type, for the card and the
/// catalog filter. Thin wrapper over [`kind_from_mime`] so the leptos-free
/// classification stays unit-testable.
#[must_use]
pub fn asset_kind(asset: &api::MediaAssetRecord) -> &'static str {
    kind_from_mime(&asset.mime_type, &asset.name)
}
