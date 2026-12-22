//! One file from the media library: a look at it, a way to put it on the
//! lights, and its name, tags, and technical facts.

use hypercolor_leptos_ext::events::Input;
use hypercolor_types::asset::AssetId;
use hypercolor_types::layer::{LayerSource, SceneLayer};
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::components::A;

use crate::api::{self, ApiError};
use crate::components::layer_panel::source::{add_layer_request, media_layer_source_for};
use crate::components::media_grid::asset_kind;
use crate::components::media_kind::{format_bytes, format_timecode, media_summary};
use crate::components::media_preview::{
    MediaPreview, VideoMeta, asset_blob_route, asset_media_use,
};
use crate::components::settings_controls::SETTINGS_BUTTON;
use crate::components::silk_select::SilkSelect;
use crate::icons::*;
use crate::media::{MediaUse, use_media_source};
use crate::toasts;
use crate::zones::surface::zone_display_name;
use crate::zones::{ZonesContext, shown::SceneEdit};

const FIELD: &str = "mt-1.5 w-full rounded-lg border border-edge-default bg-surface-raised px-3 py-2 text-sm text-fg-primary placeholder-fg-tertiary focus:border-accent focus:outline-none pointer-coarse:min-h-[44px]";

/// Why a file couldn't be put on the lights. A scene plays only so many
/// videos at once, and the daemon says so in the renderer's own terms.
#[must_use]
pub fn show_failure_text(error: &ApiError) -> String {
    // The daemon lists every limit, not only the one that was passed.
    let too_many_videos = matches!(
        error,
        ApiError::Http { details: Some(details), .. }
            if details.pointer("/counts/video").and_then(serde_json::Value::as_u64)
                > details.pointer("/caps/video").and_then(serde_json::Value::as_u64)
    );
    if too_many_videos {
        "This scene already plays as many videos as it can. Remove one in Studio, then try again."
            .to_owned()
    } else {
        error.plain_message()
    }
}

/// Comma-separated tags as the daemon stores them.
#[must_use]
pub fn parse_tags(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Everything about the picked file. `asset` is a memo so a refetched list
/// that says nothing new about it leaves a half-typed name alone.
#[component]
pub fn MediaDetail(
    asset: Memo<Option<api::MediaAssetRecord>>,
    on_changed: Callback<()>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let asset_id = Memo::new(move |_| asset.with(|asset| asset.as_ref().map(|asset| asset.id)));

    // Rebuilt for another file only: a rename must not restart its clip.
    move || {
        asset_id.get()?;
        let record = asset.get_untracked()?;
        Some(
            view! { <Detail record=record asset=asset on_changed=on_changed on_deleted=on_deleted /> },
        )
    }
}

#[component]
fn Detail(
    /// The file as it stood when it was picked. What it holds never changes.
    record: api::MediaAssetRecord,
    asset: Memo<Option<api::MediaAssetRecord>>,
    on_changed: Callback<()>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let kind = asset_kind(&record);
    let clip = RwSignal::new(None::<VideoMeta>);
    let known_duration = record
        .duration_us
        .map(|micros| std::time::Duration::from_micros(micros).as_secs_f64());
    let known_size = record.intrinsic_width.zip(record.intrinsic_height);
    let duration = move || known_duration.or_else(|| clip.get().map(|clip| clip.duration_secs));
    let dimensions =
        move || known_size.or_else(|| clip.get().map(|clip| (clip.width, clip.height)));
    let name = Memo::new(move |_| {
        asset.with(|asset| {
            asset
                .as_ref()
                .map(|asset| asset.name.clone())
                .unwrap_or_default()
        })
    });

    view! {
        <section class="space-y-4" aria-label="Media details">
            <MediaPreview
                asset=record.clone()
                on_video_loaded=Some(Callback::new(move |meta| clip.set(Some(meta))))
            />
            <div>
                <h2 class="text-base font-semibold wrap-anywhere text-fg-primary">{name}</h2>
                <p class="mt-0.5 text-xs tabular-nums text-fg-secondary">
                    {move || media_summary(kind, duration(), dimensions())}
                </p>
            </div>
            <ShowOnLights asset_id=record.id name=name />
            <EditFields asset=asset on_changed=on_changed />
            <details class="border-t border-edge-subtle pt-3 text-xs">
                <summary class="min-h-6 cursor-pointer text-fg-secondary hover:text-fg-primary pointer-coarse:min-h-[44px]">
                    "File details"
                </summary>
                <dl class="mt-2 space-y-1.5">
                    <MediaFact label="Type" value=record.mime_type.clone() />
                    <MediaFact label="File size" value=format_bytes(record.byte_len) />
                    {move || dimensions().map(|(width, height)| view! {
                        <MediaFact label="Dimensions" value=format!("{width}\u{00d7}{height}") />
                    })}
                    {move || duration().filter(|secs| secs.is_finite()).map(|secs| view! {
                        <MediaFact label="Length" value=format_timecode(secs) />
                    })}
                    {record.frame_count.map(|count| view! {
                        <MediaFact label="Frames" value=count.to_string() />
                    })}
                    <MediaFact label="SHA-256" value=record.hash_sha256.clone() />
                </dl>
            </details>
            <FileActions record=record name=name on_deleted=on_deleted />
        </section>
    }
}

/// Zones of the live scene that hold the file as a layer, as id and name.
/// A layer that is turned off holds its file without showing it, so
/// `playing` leaves those out.
fn zones_holding(
    zones: ZonesContext,
    asset_id: AssetId,
    playing: bool,
) -> Memo<Vec<(String, String)>> {
    let holds = move |layer: &SceneLayer| {
        (layer.enabled || !playing)
            && matches!(
                &layer.source,
                LayerSource::Media { asset_id: shown, .. } if *shown == asset_id
            )
    };
    Memo::new(move |_| {
        zones.active_scene.with(|scene| {
            scene.as_ref().map_or_else(Vec::new, |scene| {
                scene
                    .zones
                    .iter()
                    .filter(|zone| zone.layers.iter().any(holds))
                    .map(|zone| {
                        (
                            zone.id.to_string(),
                            zone_display_name(&zone.name, zone.role),
                        )
                    })
                    .collect()
            })
        })
    })
}

fn names_of(zones: &[(String, String)]) -> String {
    zones
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The step from having a file to seeing it: plays the file over whatever
/// the picked zone shows now.
#[component]
fn ShowOnLights(asset_id: AssetId, name: Memo<String>) -> impl IntoView {
    let zones = expect_context::<ZonesContext>();
    let phone = crate::viewport::is_phone_layout();
    let picked = RwSignal::new(None::<String>);
    let adding = RwSignal::new(false);
    let failure = RwSignal::new(None::<String>);
    let showing = zones_holding(zones, asset_id, true);

    let target = Memo::new(move |_| {
        let picked = picked.get().and_then(|id| zones.zone(&id));
        picked.or_else(|| zones.target_zone())
    });
    let zone_options = Signal::derive(move || {
        zones.led_zones.with(|zones| {
            zones
                .iter()
                .map(|zone| (zone.id.clone(), zone.name.clone()))
                .collect::<Vec<_>>()
        })
    });
    let refusal = Memo::new(move |_| {
        target.with(|target| zones.refusal(SceneEdit::Layers, &target.as_ref()?.id))
    });

    // Playing the same file twice in one zone only hides it behind itself.
    let shown_here = Memo::new(move |_| {
        target.with(|target| {
            target.as_ref().is_some_and(|target| {
                showing.with(|zones| zones.iter().any(|(id, _)| *id == target.id))
            })
        })
    });

    let show = move |_| {
        let Some(zone) = target.get_untracked() else {
            return;
        };
        let Some((fence, layers)) = zones.active_scene.with_untracked(|scene| {
            let scene = scene.as_ref()?;
            Some((api::Fence::of(scene), zone.layer_ids.len()))
        }) else {
            return;
        };
        let request = add_layer_request(
            Some(name.get_untracked()),
            media_layer_source_for(asset_id),
            layers,
        );
        adding.set(true);
        failure.set(None);
        leptos::task::spawn_local(async move {
            let outcome = api::create_layer(&zone.id, &request, Some(&fence)).await;
            zones.refresh.run(());
            // The panel may have moved on to another file meanwhile.
            let _ = adding.try_set(false);
            let _ = failure.try_set(match outcome {
                Ok(api::LayerStackOutcome::Applied(_)) => None,
                Ok(api::LayerStackOutcome::Stale { .. }) => {
                    Some("The scene just changed somewhere else. Try again.".to_owned())
                }
                Err(error) => Some(show_failure_text(&error)),
            });
        });
    };

    // Studio opens on a zone that has the file: the picked one when it does.
    let open_studio = move |_: web_sys::MouseEvent| {
        let zone = if shown_here.get_untracked() {
            target.get_untracked().map(|zone| zone.id)
        } else {
            showing.with_untracked(|zones| zones.first().map(|(id, _)| id.clone()))
        };
        if let Some(zone) = zone {
            zones.focused_zone.set(Some(zone));
        }
    };

    view! {
        <div class="space-y-2">
            <div class="flex flex-wrap items-stretch gap-2">
                <Show when=move || zones.multi_zone.get()>
                    <div class="min-w-24 flex-1">
                        <SilkSelect
                            value=Signal::derive(move || {
                                target.get().map(|zone| zone.id).unwrap_or_default()
                            })
                            options=zone_options
                            on_change=Callback::new(move |id| {
                                failure.set(None);
                                picked.set(Some(id));
                            })
                            aria_label="Zone to show it in"
                            class="h-full border border-edge-default bg-surface-raised px-3 py-2 text-sm text-fg-primary"
                        />
                    </div>
                </Show>
                <button
                    type="button"
                    class="inline-flex grow items-center justify-center gap-2 whitespace-nowrap rounded-lg border border-accent-muted bg-accent-subtle px-3 py-2 text-sm font-semibold text-accent transition-colors hover:bg-accent-muted glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]"
                    disabled=move || {
                        adding.get()
                            || shown_here.get()
                            || target.with(Option::is_none)
                            || refusal.with(Option::is_some)
                    }
                    on:click=show
                >
                    <Icon icon=LuLightbulb width="15px" height="15px" />
                    {move || {
                        if adding.get() {
                            "Adding\u{2026}"
                        } else if shown_here.get() {
                            "On your lights"
                        } else {
                            "Show on lights"
                        }
                    }}
                </button>
            </div>
            {move || failure.get().or_else(|| refusal.get()).map(|reason| view! {
                <p class="text-xs leading-relaxed text-status-warning" role="alert">{reason}</p>
            })}
            <p class="text-xs leading-relaxed text-fg-secondary" role="status">
                {move || {
                    let showing = showing.get();
                    if !showing.is_empty() {
                        let place = format!("Showing in {}. ", names_of(&showing));
                        return Some(view! {
                            {place}
                            <A
                                href=move || crate::route_ui::route_href(
                                    if phone.get() { "/studio?view=editor" } else { "/studio" },
                                )
                                on:click=open_studio
                                attr:class="relative touch-hit-y font-medium text-accent hover:underline"
                            >
                                "Adjust it in Studio"
                            </A>
                        }.into_any());
                    }
                    let zone = target.get()?;
                    Some(if zone.enabled {
                        format!("Plays on top of what {} shows now.", zone.name).into_any()
                    } else {
                        format!("{} is off. Turn it on to see this.", zone.name).into_any()
                    })
                }}
            </p>
        </div>
    }
}

#[component]
fn EditFields(
    asset: Memo<Option<api::MediaAssetRecord>>,
    on_changed: Callback<()>,
) -> impl IntoView {
    let draft_name = RwSignal::new(String::new());
    let draft_tags = RwSignal::new(String::new());
    let saving = RwSignal::new(false);

    Effect::new(move |_| {
        if let Some(asset) = asset.get() {
            draft_name.set(asset.name);
            draft_tags.set(asset.tags.join(", "));
        }
    });

    let changed = Memo::new(move |_| {
        let name = draft_name.get().trim().to_owned();
        let tags = parse_tags(&draft_tags.get());
        asset.with(|asset| {
            asset
                .as_ref()
                .is_some_and(|asset| !name.is_empty() && (asset.name != name || asset.tags != tags))
        })
    });

    let save = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if saving.get_untracked() || !changed.get_untracked() {
            return;
        }
        let Some(id) = asset.with_untracked(|asset| asset.as_ref().map(|asset| asset.id)) else {
            return;
        };
        let request = api::AssetUpdateRequest {
            name: Some(draft_name.get_untracked().trim().to_owned()),
            tags: Some(parse_tags(&draft_tags.get_untracked())),
        };
        saving.set(true);
        leptos::task::spawn_local(async move {
            match api::update_asset(id, &request).await {
                Ok(_) => {
                    on_changed.run(());
                    toasts::toast_success("Saved");
                }
                Err(error) => toasts::toast_error(&format!(
                    "Couldn't save this file: {}",
                    error.plain_message()
                )),
            }
            let _ = saving.try_set(false);
        });
    };

    view! {
        <form class="space-y-3 border-t border-edge-subtle pt-4" on:submit=save>
            <label class="block">
                <span class="text-xs font-medium text-fg-secondary">"Name"</span>
                <input
                    type="text"
                    class=FIELD
                    prop:value=move || draft_name.get()
                    on:input=move |event| {
                        if let Some(value) = Input::from_event(event).value_string() {
                            draft_name.set(value);
                        }
                    }
                />
            </label>
            <label class="block">
                <span class="text-xs font-medium text-fg-secondary">"Tags"</span>
                <input
                    type="text"
                    class=FIELD
                    placeholder="Separate with commas, like calm, night"
                    prop:value=move || draft_tags.get()
                    on:input=move |event| {
                        if let Some(value) = Input::from_event(event).value_string() {
                            draft_tags.set(value);
                        }
                    }
                />
            </label>
            <button
                type="submit"
                class=SETTINGS_BUTTON
                disabled=move || saving.get() || !changed.get()
            >
                {move || if saving.get() { "Saving\u{2026}" } else { "Save changes" }}
            </button>
        </form>
    }
}

#[component]
fn FileActions(
    record: api::MediaAssetRecord,
    name: Memo<String>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let kind = asset_kind(&record);
    let id = record.id;
    let holding = zones_holding(expect_context::<ZonesContext>(), id, false);
    // A bridged page loads only allowlisted media, so other kinds offer no
    // download there.
    let download_use = asset_media_use(kind);
    let download_route = (download_use.is_some() || !crate::remote_bridge::is_available())
        .then(|| asset_blob_route(&record));
    let download = use_media_source(
        Signal::stored(download_route),
        download_use.unwrap_or(MediaUse::Artwork),
    );
    let confirming = RwSignal::new(false);
    let deleting = RwSignal::new(false);

    let delete = move |_| {
        deleting.set(true);
        leptos::task::spawn_local(async move {
            match api::delete_asset(id).await {
                Ok(()) => {
                    on_deleted.run(());
                    toasts::toast_success("Deleted");
                }
                Err(error) => {
                    toasts::toast_error(&format!(
                        "Couldn't delete this file: {}",
                        error.plain_message()
                    ));
                    let _ = deleting.try_set(false);
                }
            }
        });
    };

    view! {
        <div class="border-t border-edge-subtle pt-4">
            <Show
                when=move || confirming.get()
                fallback=move || view! {
                    <div class="flex flex-wrap items-center gap-2">
                        {move || download.get().url().map(|href| view! {
                            <a href=href download=name class=SETTINGS_BUTTON>
                                <Icon icon=LuDownload width="13px" height="13px" />
                                "Download"
                            </a>
                        })}
                        <button
                            type="button"
                            class=SETTINGS_BUTTON
                            on:click=move |_| confirming.set(true)
                        >
                            <Icon icon=LuTrash2 width="13px" height="13px" />
                            "Delete"
                        </button>
                    </div>
                }
            >
                <div role="group" aria-label="Confirm delete" class="space-y-3">
                    <p class="text-xs leading-relaxed text-fg-primary">
                        {move || {
                            let holding = holding.get();
                            let mut question = format!(
                                "Delete {}? This can't be undone.",
                                name.get(),
                            );
                            if !holding.is_empty() {
                                question.push_str(&format!(
                                    " It's used in {}, and that layer will have nothing to play.",
                                    names_of(&holding)
                                ));
                            }
                            question
                        }}
                    </p>
                    <div class="flex flex-wrap gap-2">
                        <button
                            type="button"
                            class="inline-flex items-center justify-center rounded-md border border-status-error/40 bg-status-error/10 px-2.5 py-1.5 text-xs font-medium text-status-error transition-colors hover:bg-status-error/20 glow-ring disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-[44px]"
                            disabled=move || deleting.get()
                            on:click=delete
                        >
                            {move || if deleting.get() { "Deleting\u{2026}" } else { "Delete file" }}
                        </button>
                        <button
                            type="button"
                            class=SETTINGS_BUTTON
                            disabled=move || deleting.get()
                            on:click=move |_| confirming.set(false)
                        >
                            "Keep it"
                        </button>
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn MediaFact(label: &'static str, value: String) -> impl IntoView {
    view! {
        <div class="flex items-baseline justify-between gap-4">
            <dt class="shrink-0 text-fg-secondary">{label}</dt>
            <dd class="min-w-0 text-right wrap-anywhere text-fg-primary">{value}</dd>
        </div>
    }
}
