//! `/media` — the media catalog page (Spec 65 §7).
//!
//! A responsive grid of pictures and clips with upload, search, a filter by
//! kind, and the picked file's details. The grid is shared with the
//! Add-layer picker's Media tab. The details lead with playing the file on
//! the lights; mixing it with other layers happens in Studio.
//!
//! The details sit beside the grid while the page itself is wide enough for
//! both, whatever the window is, and open over it otherwise.
//!
//! The whole page is a drop target: dragging files in raises a drop veil,
//! and an empty library is one large invitation to add files. Uploads accept
//! several files in one gesture.

use hypercolor_leptos_ext::events::Change;
use hypercolor_types::asset::AssetId;
use leptos::html;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_use_element_size::use_element_size;
use wasm_bindgen::JsValue;

use crate::api;
use crate::components::bottom_sheet::BottomSheet;
use crate::components::empty_state::EmptyState;
use crate::components::media_detail::MediaDetail;
use crate::components::media_grid::{MEDIA_GRID, MediaGrid, asset_kind};
use crate::components::media_kind::{KINDS, file_count_label, kind_accent, kind_filter_label};
use crate::components::modal::Modal;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::page_search_bar::PageSearchBar;
use crate::components::settings_controls::SETTINGS_BUTTON;
use crate::icons::*;
use crate::toasts;

/// Narrowest page that holds the details beside two columns of cards.
const DETAILS_BESIDE_PX: f64 = 800.0;

const ALL_KINDS: &str = "all";

/// Whether a drag carries OS files (as opposed to text or in-page drags).
fn drag_has_files(ev: &web_sys::DragEvent) -> bool {
    ev.data_transfer()
        .is_some_and(|dt| dt.types().includes(&JsValue::from_str("Files"), 0))
}

/// All files attached to a drop, oldest-first.
fn dropped_files(ev: &web_sys::DragEvent) -> Vec<web_sys::File> {
    let Some(list) = ev.data_transfer().and_then(|dt| dt.files()) else {
        return Vec::new();
    };
    (0..list.length()).filter_map(|i| list.get(i)).collect()
}

/// Where reading the library stands.
#[derive(Clone, Debug, PartialEq)]
enum Load {
    Waiting,
    Ready,
    Failed(String),
}

#[component]
pub fn MediaPage() -> impl IntoView {
    let (search, set_search) = signal(String::new());
    let (kind_filter, set_kind_filter) = signal(ALL_KINDS);
    let (refresh_tick, set_refresh_tick) = signal(0_u64);
    let (selected_id, set_selected_id) = signal(None::<AssetId>);
    // Files sent and files picked, while an upload runs.
    let (upload, set_upload) = signal(None::<(usize, usize)>);
    let uploading = Signal::derive(move || upload.with(Option::is_some));
    let upload_label = move |idle: &'static str| match upload.get() {
        Some((_, 1)) => "Uploading\u{2026}".to_owned(),
        Some((sent, total)) => format!("Uploading {} of {total}", (sent + 1).min(total)),
        None => idle.to_owned(),
    };
    // Nested dragenter/dragleave pairs from child elements balance out; the
    // veil shows while the depth is positive.
    let (drag_depth, set_drag_depth) = signal(0_i32);
    let is_dragging = Memo::new(move |_| drag_depth.get() > 0);
    let input_ref = NodeRef::<html::Input>::new();

    let media_resource = api::daemon_resource(move || {
        let _ = refresh_tick.get();
        async move { api::list_assets().await }
    });

    // The kinds the library holds. One kind alone is nothing to filter by.
    let kinds = Memo::new(move |_| {
        let Some(Ok(response)) = media_resource.get() else {
            return Vec::new();
        };
        KINDS
            .into_iter()
            .filter(|kind| {
                response
                    .items
                    .iter()
                    .any(|asset| asset_kind(asset) == *kind)
            })
            .collect::<Vec<_>>()
    });
    // Deleting the last file of the filtered kind shows everything again.
    let shown_kind = Memo::new(move |_| {
        let picked = kind_filter.get();
        if kinds.with(|kinds| kinds.contains(&picked)) {
            picked
        } else {
            ALL_KINDS
        }
    });

    let filtered_media = Memo::new(move |_| {
        let Some(Ok(response)) = media_resource.get() else {
            return Vec::new();
        };
        let query = search.get().trim().to_lowercase();
        let filter = shown_kind.get();
        let mut items = response.items;
        items.retain(|asset| {
            let kind_matches = filter == ALL_KINDS || asset_kind(asset) == filter;
            let search_matches = query.is_empty()
                || asset.name.to_lowercase().contains(&query)
                || asset.mime_type.to_lowercase().contains(&query)
                || asset
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&query));
            kind_matches && search_matches
        });
        items.sort_by_key(|asset| asset.name.to_lowercase());
        items
    });

    // Keep the selection pointed at a still-visible item.
    Effect::new(move |_| {
        let items = filtered_media.get();
        let current = selected_id.get_untracked();
        let still_visible = current
            .as_ref()
            .is_some_and(|id| items.iter().any(|asset| asset.id == *id));
        if !still_visible {
            set_selected_id.set(items.first().map(|asset| asset.id));
        }
    });

    let selected_asset = Memo::new(move |_| {
        let id = selected_id.get()?;
        media_resource
            .get()
            .and_then(Result::ok)
            .and_then(|response| response.items.into_iter().find(|asset| asset.id == id))
    });

    let total_count = Memo::new(move |_| {
        media_resource
            .get()
            .and_then(Result::ok)
            .map(|response| response.total)
            .unwrap_or_default()
    });

    // A refetch that ends where it started leaves the page standing.
    let load = Memo::new(move |_| match media_resource.get() {
        None => Load::Waiting,
        Some(Ok(_)) => Load::Ready,
        Some(Err(error)) => Load::Failed(error.plain_message()),
    });

    let open_file_picker = Callback::new(move |_: ()| {
        if let Some(input) = input_ref.get() {
            input.click();
        }
    });

    // Shared by the file picker and the page-wide drop target. Uploads run
    // sequentially; one refresh + selection move at the end keeps the grid
    // from churning mid-batch.
    let upload_files = move |files: Vec<web_sys::File>| {
        if files.is_empty() || uploading.get_untracked() {
            return;
        }
        let total = files.len();
        set_upload.set(Some((0, total)));
        leptos::task::spawn_local(async move {
            let mut uploaded = 0_usize;
            let mut last: Option<(AssetId, String, bool)> = None;
            for (sent, file) in files.into_iter().enumerate() {
                set_upload.set(Some((sent, total)));
                let file_name = file.name();
                match api::upload_asset(file).await {
                    Ok(response) => {
                        uploaded += 1;
                        last = Some((response.record.id, response.record.name, response.duplicate));
                    }
                    Err(error) => {
                        toasts::toast_error(&format!(
                            "Couldn't add {file_name}: {}",
                            error.plain_message()
                        ));
                    }
                }
            }
            if let Some((id, name, duplicate)) = last {
                set_selected_id.set(Some(id));
                set_refresh_tick.update(|tick| *tick = tick.wrapping_add(1));
                if total == 1 && duplicate {
                    toasts::toast_success(&format!("{name} is already in your library"));
                } else if total == 1 {
                    toasts::toast_success(&format!("Added {name}"));
                } else {
                    toasts::toast_success(&format!("Added {uploaded} of {total} files"));
                }
            }
            if let Some(input) = input_ref.get() {
                input.set_value("");
            }
            set_upload.set(None);
        });
    };

    let on_upload_change = move |ev: web_sys::Event| {
        let Some(list) = Change::from_event(ev).files() else {
            return;
        };
        let files: Vec<_> = (0..list.length()).filter_map(|i| list.get(i)).collect();
        upload_files(files);
    };

    let clear_filters = move |_| {
        set_search.set(String::new());
        set_kind_filter.set(ALL_KINDS);
    };

    let on_changed = Callback::new(move |()| {
        set_refresh_tick.update(|tick| *tick = tick.wrapping_add(1));
    });

    // Without room beside the grid, a file's details open over it: a sheet
    // on phones, a dialog elsewhere.
    let phone = crate::viewport::is_phone_layout();
    let page_ref = NodeRef::<html::Div>::new();
    let page_width = use_element_size(page_ref).width;
    let details_beside = Memo::new(move |_| match page_width.get() {
        // Not measured yet.
        width if width <= 0.0 => !phone.get(),
        width => width >= DETAILS_BESIDE_PX,
    });
    let (detail_open, set_detail_open) = signal(false);
    let on_select = Callback::new(move |id| {
        set_selected_id.set(Some(id));
        if !details_beside.get_untracked() {
            set_detail_open.set(true);
        }
    });
    let details_over = Memo::new(move |_| {
        detail_open.get() && !details_beside.get() && selected_asset.with(Option::is_some)
    });
    let close_details = Callback::new(move |()| set_detail_open.set(false));
    // The selection moves on to a neighbour of a deleted file. Details open
    // over the grid close instead of turning into those of another file.
    let on_deleted = Callback::new(move |()| {
        set_detail_open.set(false);
        on_changed.run(());
    });

    view! {
        <div
            node_ref=page_ref
            class="relative flex h-full flex-col"
            on:dragenter=move |ev: web_sys::DragEvent| {
                if drag_has_files(&ev) {
                    ev.prevent_default();
                    set_drag_depth.update(|depth| *depth += 1);
                }
            }
            on:dragover=move |ev: web_sys::DragEvent| {
                if drag_has_files(&ev) {
                    ev.prevent_default();
                }
            }
            on:dragleave=move |_| {
                set_drag_depth.update(|depth| *depth = (*depth - 1).max(0));
            }
            on:drop=move |ev: web_sys::DragEvent| {
                ev.prevent_default();
                set_drag_depth.set(0);
                upload_files(dropped_files(&ev));
            }
        >
            <PageHeader
                icon=LuImages
                title="Media"
                accent=PageAccent::Pink
            >
                <HeaderTrailing slot>
                    {move || (total_count.get() != 0).then(|| {
                        let shown = u64::try_from(filtered_media.get().len())
                            .expect("media item count fits in u64");
                        view! {
                            <span class="shrink-0 text-xs tabular-nums text-fg-secondary">
                                {file_count_label(shown, total_count.get())}
                            </span>
                        }
                    })}
                    // An empty library asks for files in the page itself.
                    <Show when=move || load.get() != Load::Ready || total_count.get() != 0>
                        <button
                            type="button"
                            class="flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-caption font-medium transition-all btn-press disabled:opacity-60 pointer-coarse:min-h-[44px]
                                   text-fg-primary bg-surface-overlay/70 border border-edge-subtle hover:border-accent-muted hover:bg-surface-overlay glow-ring"
                            prop:disabled=move || uploading.get()
                            on:click=move |_| open_file_picker.run(())
                        >
                            <Icon icon=LuPlus width="12px" height="12px" />
                            {move || upload_label("Upload")}
                        </button>
                    </Show>
                </HeaderTrailing>
                <HeaderToolbar slot>
                    <PageSearchBar placeholder="Search media" value=search set_value=set_search />
                    // Chips scroll in their own strip on phones (buttons
                    // only, no dropdowns, so the clip box is safe). The
                    // strip fills the toolbar row and clips vertically:
                    // the chips' finger margins reach past them, and an
                    // unclipped strip would scroll a few pixels up and down.
                    <Show when=move || kinds.with(|kinds| kinds.len() > 1)>
                        <div
                            role="group"
                            aria-label="Kind of file"
                            class="flex shrink-0 items-center gap-1.5 max-md:shrink max-md:min-w-0 max-md:self-stretch max-md:overflow-x-auto max-md:overflow-y-hidden max-md:edge-fade-x scrollbar-none"
                        >
                            <KindChip
                                label="All"
                                kind=ALL_KINDS
                                current=shown_kind
                                on_pick=set_kind_filter
                            />
                            <For each=move || kinds.get() key=|kind| *kind let:kind>
                                <KindChip
                                    label=kind_filter_label(kind)
                                    rgb=kind_accent(kind)
                                    kind=kind
                                    current=shown_kind
                                    on_pick=set_kind_filter
                                />
                            </For>
                        </div>
                    </Show>
                </HeaderToolbar>
            </PageHeader>

            <input
                type="file"
                multiple
                class="hidden"
                accept="image/*,video/*,application/json,.gif,.webp,.png,.jpg,.jpeg,.json"
                node_ref=input_ref
                on:change=on_upload_change
            />

            <div class="flex min-h-0 flex-1">
                <main
                    class="ambient-scroll page-scroll min-w-0 flex-1 overflow-y-auto px-6 pb-6 pt-4 max-md:px-4 max-md:pb-4"
                    style:--ambient-hue=crate::ambient::hue_style()
                >
                    {move || match load.get() {
                        Load::Waiting => view! { <MediaLoadingSkeleton /> }.into_any(),
                        Load::Failed(reason) => view! {
                            <EmptyState
                                icon=LuTriangleAlert
                                title="Couldn't load your media"
                                hint=reason
                            >
                                <button
                                    type="button"
                                    class=SETTINGS_BUTTON
                                    on:click=move |_| on_changed.run(())
                                >
                                    "Try again"
                                </button>
                            </EmptyState>
                        }.into_any(),
                        Load::Ready => view! {
                            <Show
                                when=move || total_count.get() != 0
                                fallback=move || view! {
                                    <MediaEmptyHero
                                        dragging=is_dragging
                                        uploading=uploading
                                        label=Signal::derive(move || upload_label("Choose files"))
                                        on_browse=open_file_picker
                                    />
                                }
                            >
                                <Show
                                    when=move || !filtered_media.with(Vec::is_empty)
                                    fallback=move || view! {
                                        <EmptyState
                                            icon=LuSearchX
                                            title="No matching media"
                                            hint="Nothing in your library matches this search or filter."
                                        >
                                            <button
                                                type="button"
                                                class=SETTINGS_BUTTON
                                                on:click=clear_filters
                                            >
                                                "Show everything"
                                            </button>
                                        </EmptyState>
                                    }
                                >
                                    <MediaGrid
                                        assets=filtered_media
                                        selected_id=Signal::derive(move || {
                                            // Only a file whose details are on
                                            // screen reads as the picked one.
                                            (details_beside.get() || details_over.get())
                                                .then(|| selected_id.get())
                                                .flatten()
                                        })
                                        on_select=on_select
                                    />
                                </Show>
                            </Show>
                        }.into_any(),
                    }}
                </main>

                // Held open while the library loads, so the grid doesn't
                // narrow when it arrives.
                <Show when=move || {
                    details_beside.get()
                        && (load.get() == Load::Waiting || selected_asset.with(Option::is_some))
                }>
                    <aside class="ambient-scroll w-[340px] shrink-0 overflow-y-auto border-l border-edge-subtle px-5 pb-6 pt-4" style:--ambient-hue=crate::ambient::hue_style()>
                        <MediaDetail
                            asset=selected_asset
                            on_changed=on_changed
                            on_deleted=on_deleted
                        />
                    </aside>
                </Show>
            </div>

            <Show when=move || details_over.get() && phone.get()>
                <BottomSheet on_close=close_details title="Media details" hide_title=true>
                    <MediaDetail
                        asset=selected_asset
                        on_changed=on_changed
                        on_deleted=on_deleted
                    />
                </BottomSheet>
            </Show>
            <Show when=move || details_over.get() && !phone.get()>
                <Modal
                    on_close=close_details
                    label="Media details"
                    container_class="fixed inset-0 z-50 flex items-center justify-center p-6"
                    backdrop_class="absolute inset-0 bg-black/60"
                >
                    <div class="relative max-h-full w-full max-w-md overflow-y-auto rounded-xl border border-edge-default bg-surface-overlay px-5 pb-5 animate-enter-fade">
                        <button
                            type="button"
                            aria-label="Close"
                            class="-mr-3 ml-auto flex h-9 w-9 items-center justify-center rounded-lg text-fg-secondary hover:text-fg-primary glow-ring pointer-coarse:h-11 pointer-coarse:w-11"
                            on:click=move |_| close_details.run(())
                        >
                            <Icon icon=LuX width="16px" height="16px" />
                        </button>
                        <MediaDetail
                            asset=selected_asset
                            on_changed=on_changed
                            on_deleted=on_deleted
                        />
                    </div>
                </Modal>
            </Show>

            <Show when=move || is_dragging.get()>
                <div class="pointer-events-none absolute inset-0 z-40 bg-surface-base/80 p-4">
                    <div class="flex h-full flex-col items-center justify-center gap-3 rounded-xl border-2 border-dashed border-accent text-center">
                        <span class="text-accent">
                            <Icon icon=LuUpload width="28px" height="28px" />
                        </span>
                        <div class="text-base font-semibold text-fg-primary">"Drop to add"</div>
                    </div>
                </div>
            </Show>
        </div>
    }
}

/// One choice in the kind filter. The kind's own color is a dot beside its
/// name; which one is on is purple, like everywhere else.
#[component]
fn KindChip(
    label: &'static str,
    #[prop(optional)] rgb: Option<&'static str>,
    kind: &'static str,
    current: Memo<&'static str>,
    on_pick: WriteSignal<&'static str>,
) -> impl IntoView {
    let active = Memo::new(move |_| current.get() == kind);
    view! {
        <button
            type="button"
            aria-pressed=move || active.get().to_string()
            class="relative touch-hit-y flex shrink-0 items-center justify-center gap-1.5 rounded-full border px-2.5 py-1 text-caption font-medium transition-colors glow-ring pointer-coarse:min-w-[44px]"
            class=("border-accent-muted", active)
            class=("bg-accent-muted", active)
            class=("text-fg-primary", active)
            class=("border-edge-subtle", move || !active.get())
            class=("text-fg-secondary", move || !active.get())
            class=("hover:text-fg-primary", move || !active.get())
            on:click=move |_| on_pick.set(kind)
        >
            {rgb.map(|rgb| view! {
                <span
                    class="h-1.5 w-1.5 shrink-0 rounded-full"
                    style=format!("background: rgb({rgb})")
                ></span>
            })}
            {label}
        </button>
    }
}

/// What an empty library shows: one large drop target that says what it
/// takes and what happens next.
#[component]
fn MediaEmptyHero(
    #[prop(into)] dragging: Signal<bool>,
    #[prop(into)] uploading: Signal<bool>,
    #[prop(into)] label: Signal<String>,
    on_browse: Callback<()>,
) -> impl IntoView {
    view! {
        <div
            class="mx-auto mt-6 flex max-w-2xl flex-col items-center rounded-xl border border-dashed px-6 py-14 text-center transition-colors duration-200 animate-enter-fade"
            class=("border-accent", move || dragging.get())
            class=("border-edge-default", move || !dragging.get())
        >
            <span class="text-accent">
                <Icon icon=LuImages width="32px" height="32px" />
            </span>
            <h2 class="mt-4 text-base font-semibold text-fg-primary">
                "Play your own pictures and videos"
            </h2>
            <p class="mt-1.5 max-w-sm text-sm leading-relaxed text-fg-secondary">
                "Add a file, then send it to your lights from here. Your keyboard, fans, and \
                 strips take their colors from it."
            </p>
            <button
                type="button"
                class="mt-6 inline-flex items-center gap-2 rounded-lg border border-accent-muted bg-accent-subtle px-4 py-2 text-sm font-semibold text-accent transition-colors hover:bg-accent-muted glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]"
                disabled=move || uploading.get()
                on:click=move |_| on_browse.run(())
            >
                <Icon icon=LuUpload width="15px" height="15px" />
                {label}
            </button>
            <p class="mt-4 text-xs leading-relaxed text-fg-secondary">
                "PNG, JPEG, WebP, GIF, MP4, WebM, and Lottie."
                <span class="pointer-coarse:hidden">
                    " You can also drop files anywhere on this page."
                </span>
            </p>
        </div>
    }
}

#[component]
fn MediaLoadingSkeleton() -> impl IntoView {
    view! {
        <div class=MEDIA_GRID role="status" aria-label="Loading your media">
            {(0..8).map(|_| view! {
                <div class="aspect-[4/3] rounded-xl border border-edge-subtle bg-surface-overlay motion-safe:animate-pulse" />
            }).collect_view()}
        </div>
    }
}
