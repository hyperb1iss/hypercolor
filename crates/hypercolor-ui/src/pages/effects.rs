//! Effects browse page — grid of effect cards with filtering and detail panel.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_query_map};

use crate::api;
use crate::app::{EffectsContext, WsContext};
use crate::components::calibration_guide::CalibrationGuide;
use crate::components::control_panel::capture_group::CaptureSharedControls;
use crate::components::effect_card::EffectCard;
use crate::components::empty_state::EmptyState;
use crate::components::input_access_banner::InputAccessBanner;
use crate::components::install_effect_panel::InstallEffectPanel;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::page_search_bar::PageSearchBar;
use crate::components::preview_cabinet::PreviewCabinet;
use crate::components::resize_handle::ResizeHandle;
use crate::components::scene_picker::ScenePicker;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::status_banner::{StatusBanner, StatusBannerTone};
use crate::control_session::{
    ControlPatchConfig, ControlPatchFn, ControlPatchFuture, use_control_patch_session,
};
use crate::icons::*;
use crate::toasts;
use crate::zones::shown::{SceneEdit, lock_notice};
use crate::zones::{ScenesContext, ZoneEffectState, ZonesContext};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{ControlDefinition, EffectCategory};

pub mod phone_view;
mod support;
mod zone_controls;

use phone_view::{PANEL_ID, PhoneView, VIEW_PARAM, view_for_key};
use support::{LoadingSkeleton, drag_callbacks, expand_control_updates, persist_to_storage};
use zone_controls::{ControlsLock, ControlsZoneName, ZoneControlSchemaCache, ZoneScopedControls};

use crate::style_utils::{category_accent_rgb, filter_chips};

const EFFECTS_PREVIEW_FPS_CAP: u32 = 60;
const MIN_DETAIL_WIDTH: f64 = 260.0;
const MAX_DETAIL_WIDTH: f64 = 1200.0;
const MIN_CONTROLS_WIDTH: f64 = 220.0;
const MAX_CONTROLS_WIDTH: f64 = 800.0;

/// Category filter chips — (label, accent RGB).
///
/// `display` is deliberately absent here. Display faces are authored with
/// the Face SDK and rendered on LCD devices; they are assigned in Studio
/// and never belong in the LED effects browser. The `filtered_effects`
/// memo below also strips any stray `display`-category effect so a
/// misclassified face can't leak into the gallery.
const CATEGORY_CHIPS: &[(&str, &str)] = &[
    ("all", "225, 53, 255"),
    ("ambient", "128, 255, 234"),
    ("audio", "255, 106, 193"),
    ("generative", "80, 250, 123"),
    ("particle", "225, 53, 255"),
    ("scenic", "255, 153, 255"),
    ("interactive", "130, 170, 255"),
    ("fun", "189, 0, 221"),
    ("source", "241, 250, 140"),
    ("utility", "139, 133, 160"),
];

/// Effects browse page with compact grid, search, category filtering, and live preview.
#[component]
pub fn EffectsPage() -> impl IntoView {
    let ws = expect_context::<WsContext>();
    let fx = expect_context::<EffectsContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let scenes_ctx = expect_context::<ScenesContext>();

    let preview_ref = NodeRef::<leptos::html::Div>::new();
    let preview_size = leptos_use_element_size::use_element_size(preview_ref);
    Effect::new(move |_| {
        ws.set_preview_cap.set(EFFECTS_PREVIEW_FPS_CAP);
        ws.set_preview_width_cap
            .set(crate::components::preview_box::preview_request_width(
                (preview_size.width.get() - 2.0).max(0.0),
                hypercolor_leptos_ext::prelude::device_pixel_ratio(1.0),
                false,
            ));
    });
    on_cleanup(move || {
        ws.set_preview_cap.set(crate::ws::DEFAULT_PREVIEW_FPS_CAP);
        ws.set_preview_width_cap.set(0);
    });

    // Restore persisted filter state from localStorage
    let (search, set_search) = signal(String::new());
    let (category_filter, set_category_filter) =
        signal(crate::storage::get("hc-fx-category").unwrap_or_else(|| "all".to_string()));
    let (selected_authors, set_selected_authors) = signal({
        crate::storage::get("hc-fx-authors")
            .map(|s| {
                s.split(',')
                    .filter(|a| !a.is_empty())
                    .map(String::from)
                    .collect::<std::collections::BTreeSet<_>>()
            })
            .unwrap_or_default()
    });
    let (favorites_only, set_favorites_only) =
        signal(crate::storage::get("hc-fx-favorites").as_deref() == Some("true"));
    let (audio_reactive_only, set_audio_reactive_only) =
        signal(crate::storage::get("hc-fx-audio").as_deref() == Some("true"));

    // Panel layout state (persisted to localStorage)
    let (detail_width, set_detail_width) = signal(crate::storage::get_clamped(
        "hc-fx-detail-width",
        620.0,
        MIN_DETAIL_WIDTH,
        MAX_DETAIL_WIDTH,
    ));
    let (controls_detached, set_controls_detached) =
        signal(crate::storage::get("hc-fx-controls-detached").as_deref() == Some("true"));
    let (controls_width, set_controls_width) = signal(crate::storage::get_clamped(
        "hc-fx-controls-width",
        320.0,
        MIN_CONTROLS_WIDTH,
        MAX_CONTROLS_WIDTH,
    ));
    let preferences_store = use_context::<crate::preferences::PreferencesStore>();
    let patch: ControlPatchFn = Arc::new(
        move |target_key: String,
              payload: crate::optimistic_controls::ControlValueMap,
              _version: Option<u64>|
              -> ControlPatchFuture {
            Box::pin(async move {
                let (zone_id, layer_id) = api::EffectLayerTarget::session_ids(&target_key)
                    .ok_or_else(|| {
                        api::ApiError::Serialize("Invalid effect layer target".to_owned())
                    })?;
                api::patch_layer_controls(zone_id, layer_id, &payload).await?;
                Ok(api::MutationOutcome::Applied(None))
            })
        },
    );
    let on_committed = preferences_store.map(|store| {
        Callback::new(move |target_key: String| {
            let Some(target) = fx.active_effect_target.get_untracked() else {
                return;
            };
            if target.session_key() != target_key {
                return;
            }
            if let Err(error) = store.save(
                target.effect_id,
                crate::preferences::EffectPreferences {
                    preset_id: fx.active_preset_id.get_untracked(),
                    control_values: fx.active_control_values.get_untracked(),
                },
            ) {
                toasts::toast_error(&format!(
                    "Controls applied, but preferences were not saved: {error}"
                ));
            }
        })
    });
    // Why the controls of the primary panel can't be changed, when they
    // can't: they belong to the scene the zone they edit shows.
    let controls_refusal = Memo::new(move |_| {
        let zone_id = fx
            .active_effect_target
            .with(|target| target.as_ref().map(|target| target.zone_id.clone()))?;
        zones_ctx.refusal(SceneEdit::Controls, &zone_id)
    });
    let control_session = use_control_patch_session(ControlPatchConfig {
        target: Signal::derive(move || {
            fx.active_effect_target
                .get()
                .map(|target| target.session_key())
        }),
        defs: Signal::derive(move || fx.active_controls.get()),
        set_values: fx.set_active_control_values,
        initial_version: None,
        debounce_ms: 75.0,
        patch,
        on_error: Callback::new(|error: String| {
            toasts::toast_error(&format!("Failed to update effect controls: {error}"));
        }),
        recover: Callback::new(move |()| fx.refresh_active_effect()),
        on_committed,
        flush_guard: None,
        locked: Signal::derive(move || controls_refusal.with(Option::is_some)),
    });

    // Persist filter changes to localStorage
    Effect::new(move |_| {
        crate::storage::set("hc-fx-category", &category_filter.get());
        crate::storage::set("hc-fx-favorites", &favorites_only.get().to_string());
        crate::storage::set("hc-fx-audio", &audio_reactive_only.get().to_string());
        let authors_str: String = selected_authors
            .get()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(",");
        crate::storage::set("hc-fx-authors", &authors_str);
    });

    // Derive unique sorted author list from loaded effects.
    // Skip display-face authors — they're only relevant to display
    // faces and would pollute the effects-page author chip list.
    let authors = Memo::new(move |_| {
        let mut seen = std::collections::BTreeSet::new();
        fx.effects_index.with(|effects| {
            for entry in effects {
                if entry.effect.category == EffectCategory::Display {
                    continue;
                }
                if !entry.effect.author.is_empty() {
                    seen.insert(entry.effect.author.clone());
                }
            }
        });
        seen.into_iter().collect::<Vec<_>>()
    });

    // Count how many effects are favorited (for the badge)
    let favorites_count = Memo::new(move |_| fx.favorite_ids.get().len());

    let controls: Signal<Vec<ControlDefinition>> = fx.active_controls.into();
    let control_values: Signal<std::collections::HashMap<String, ControlValue>> =
        fx.active_control_values.into();
    // Control schemas for non-primary zone tabs, cached per effect id.
    // Page-owned so docking/undocking the controls column keeps it warm.
    let zone_schema_cache: ZoneControlSchemaCache =
        StoredValue::new(std::collections::HashMap::new());
    let accent_rgb =
        Signal::derive(move || category_accent_rgb(&fx.active_effect_category.get()).to_string());
    let active_effect_id_signal = Signal::derive(move || fx.active_effect_id.get());

    let active_effect_summary = Memo::new(move |_| {
        let active_id = fx.active_effect_id.get()?;
        fx.effects_index.with(|effects| {
            effects
                .iter()
                .find(|entry| entry.effect.id == active_id)
                .map(|entry| entry.effect.clone())
        })
    });
    let screen_reactive_active = Memo::new(move |_| {
        active_effect_summary.get().is_some_and(|effect| {
            effect
                .tags
                .iter()
                .any(|tag| tag.eq_ignore_ascii_case("screen-reactive"))
        })
    });
    let show_calibration_guide = Memo::new(move |_| {
        active_effect_summary.get().is_some_and(|effect| {
            effect.name.eq_ignore_ascii_case("Calibration")
                || effect
                    .tags
                    .iter()
                    .any(|tag| tag.eq_ignore_ascii_case("calibration"))
        })
    });

    // Per-zone active state: a card lights up when its effect runs in ANY
    // LED zone of the active scene. The singular `active_effect_id`
    // (the primary-zone mirror) stays in the set so single-zone scenes —
    // including the ephemeral default before the scene resource resolves —
    // keep exactly their old behavior.
    let active_effect_ids = Memo::new(move |_| {
        let mut ids = fx.zone_effects.with(|zones| {
            zones
                .iter()
                .filter_map(|state| state.effect_id.clone())
                .collect::<std::collections::HashSet<_>>()
        });
        if let Some(primary) = fx.active_effect_id.get() {
            ids.insert(primary);
        }
        ids
    });

    // The detail/preview pane serves whichever zones are rendering: in a
    // multi-zone scene it opens when ANY zone is active, not just the
    // primary (a zone-2-only scene used to hide the pane entirely).
    let has_active = Memo::new(move |_| {
        fx.active_effect_id.get().is_some()
            || (zones_ctx.multi_zone.get()
                && fx
                    .zone_effects
                    .with(|zones| zones.iter().any(ZoneEffectState::is_active)))
    });
    // Phones split the page in two: Browse (the grid) and Controls (the
    // live preview and controls), so neither scrolls past the other. The
    // view lives in the URL (see `phone_view`): every switch writes it and
    // the page reads it back, so the now-playing sheet's link to
    // `?view=controls` lands from any state.
    let phone = crate::viewport::is_phone_layout();
    let query = use_query_map();
    let phone_view = Memo::new(move |_| {
        PhoneView::from_query(query.with(|query| query.get(VIEW_PARAM)).as_deref())
    });
    let navigate = StoredValue::new_local(use_navigate());
    let set_phone_view = Callback::new(move |view: PhoneView| {
        if !phone.get_untracked() || phone_view.get_untracked() == view {
            return;
        }
        navigate.with_value(|navigate| {
            navigate(
                view.href(),
                NavigateOptions {
                    replace: true,
                    scroll: false,
                    ..NavigateOptions::default()
                },
            );
        });
    });
    let phone_browse = Memo::new(move |_| phone.get() && phone_view.get() == PhoneView::Browse);
    let phone_controls = Memo::new(move |_| phone.get() && phone_view.get() == PhoneView::Controls);
    // Typing a search means browsing.
    Effect::new(move |previous: Option<String>| {
        let current = search.get();
        if previous.is_some_and(|previous| previous != current) {
            set_phone_view.run(PhoneView::Browse);
        }
        current
    });
    // Phones always dock the controls; a float column has no room there.
    let detached = Memo::new(move |_| controls_detached.get() && !phone.get());
    // A locked scene refuses edits to what it shows, so the way out has to
    // be visible. Only the zone this page edits counts: a lock on a scene
    // that is on in another zone stops nothing here.
    let locked_zone = Memo::new(move |_| {
        let target = zones_ctx.target_zone();
        scenes_ctx
            .scenes
            .with(|scenes| lock_notice(target.as_ref(), zones_ctx.multi_zone.get(), scenes))
    });
    let degraded_effect = Memo::new(move |_| {
        let effect_error = fx.last_effect_error.get()?;
        let effect = fx.effects_index.with(|effects| {
            effects
                .iter()
                .find(|entry| entry.effect.id == effect_error.effect_id)
                .map(|entry| entry.effect.clone())
        })?;
        if effect.category == EffectCategory::Display {
            return None;
        }

        Some((
            effect.name,
            match effect_error.fallback.as_deref() {
                Some("clear_zones") => {
                    "Hypercolor cleared this effect from the active scene after a render failure."
                        .to_owned()
                }
                Some(fallback) if !fallback.is_empty() => {
                    format!("Hypercolor applied fallback \"{fallback}\" after a render failure.")
                }
                _ => "Hypercolor reported a render failure for this effect.".to_owned(),
            },
        ))
    });
    // Putting Default on reports itself as a switch of the empty scene id.
    let returning_to_default =
        Memo::new(move |_| scenes_ctx.switching.with(|id| id.as_deref() == Some("")));

    // Filter effects
    let filtered_effects = Memo::new(move |_| {
        let search_term = search.get().trim().to_lowercase();
        let cat = category_filter.get();
        let sel_authors = selected_authors.get();
        let fav_only = favorites_only.get();
        let audio_only = audio_reactive_only.get();
        let fav_ids = fx.favorite_ids.get();

        fx.effects_index.with(|effects| {
            effects
                .iter()
                .filter(|entry| {
                    let effect = &entry.effect;
                    // Display faces are authored with the Face SDK and
                    // assigned in Studio. They never belong in the
                    // LED effects gallery, regardless of
                    // whether the user flipped some URL-state or old
                    // persisted filter to `display`.
                    if effect.category == EffectCategory::Display {
                        return false;
                    }
                    if cat != "all" && effect.category.as_str() != cat {
                        return false;
                    }
                    if !sel_authors.is_empty() && !sel_authors.contains(&effect.author) {
                        return false;
                    }
                    if fav_only && !fav_ids.contains(&effect.id) {
                        return false;
                    }
                    if audio_only && !effect.audio_reactive {
                        return false;
                    }
                    entry.matches_search(&search_term)
                })
                .map(|entry| entry.effect.clone())
                .collect::<Vec<_>>()
        })
    });
    let total_effects = Memo::new(move |_| {
        fx.effects_index.with(|effects| {
            effects
                .iter()
                .filter(|entry| entry.effect.category != EffectCategory::Display)
                .count()
        })
    });

    // An apply lands in the target zone, which the preview's zone tabs
    // pick in a multi-zone scene.
    let on_apply = Callback::new(move |id: String| {
        let is_display_face = fx.effects_index.with(|effects| {
            effects
                .iter()
                .find(|entry| entry.effect.id == id)
                .is_some_and(|entry| entry.effect.category == EffectCategory::Display)
        });
        if is_display_face {
            // A face plays on a screen, and screens are picked in Studio.
            toasts::toast_info("Faces play on screens. Pick the screen for this one.");
            navigate.with_value(|navigate| {
                navigate(
                    crate::pages::studio::phone_view::SCREENS_HREF,
                    NavigateOptions::default(),
                );
            });
            return;
        }
        fx.apply_effect(id);
    });

    // Toggle favorite handler
    let on_toggle_favorite = Callback::new(move |id: String| {
        fx.toggle_favorite(id);
    });

    // Control change handler
    let on_control_change = Callback::new(move |(name, value): (String, serde_json::Value)| {
        if fx.active_effect_id.get().is_none() {
            return;
        }

        let current_values = fx.active_control_values.get();
        let updates = expand_control_updates(
            fx.active_effect_name.get().as_deref(),
            &current_values,
            &name,
            &value,
        );

        control_session.on_changes.run(updates);
    });

    // Resize callbacks for detail and controls panels
    let (on_detail_drag_start, on_detail_drag, on_detail_drag_end) = drag_callbacks(
        detail_width,
        set_detail_width,
        MIN_DETAIL_WIDTH,
        MAX_DETAIL_WIDTH,
        "hc-fx-detail-width",
    );
    let (on_controls_drag_start, on_controls_drag, on_controls_drag_end) = drag_callbacks(
        controls_width,
        set_controls_width,
        MIN_CONTROLS_WIDTH,
        MAX_CONTROLS_WIDTH,
        "hc-fx-controls-width",
    );

    // Track which filter dropdown section is expanded (if any)
    let (filter_dropdown_open, set_filter_dropdown_open) = signal(false);

    // Count active filters for badge
    let active_filter_count = Memo::new(move |_| {
        let mut count = 0usize;
        if category_filter.get() != "all" {
            count += 1;
        }
        if favorites_only.get() {
            count += 1;
        }
        if audio_reactive_only.get() {
            count += 1;
        }
        count += selected_authors.get().len();
        count
    });

    view! {
        <div class="flex h-full min-h-0 flex-col">
            <PageHeader
                icon=LuZap
                title="Effects"
                accent=PageAccent::Purple
            >
                <HeaderTrailing slot>
                    <ScenePicker />
                    <span class="max-md:hidden shrink-0 text-[11px] font-mono text-fg-tertiary/55 tabular-nums">
                        {move || {
                            let total = total_effects.get();
                            let filtered = filtered_effects.get().len();
                            if filtered == total {
                                format!("{total} effects")
                            } else {
                                format!("{filtered}/{total} effects")
                            }
                        }}
                    </span>
                    <InstallEffectPanel />
                </HeaderTrailing>
                <HeaderToolbar slot>
                    <PageSearchBar
                        placeholder="Search effects..."
                        value=search
                        set_value=set_search
                    />

                    // Filters dropdown trigger
                    <div class="relative shrink-0">
                        <button
                            class="flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-xs font-medium border transition-all duration-200 pointer-coarse:min-h-[44px]"
                            style=move || {
                                if active_filter_count.get() > 0 {
                                    "background: rgba(225, 53, 255, 0.12); color: rgb(225, 53, 255); border-color: rgba(225, 53, 255, 0.25); box-shadow: 0 0 10px rgba(225, 53, 255, 0.15)"
                                } else {
                                    "color: rgba(139, 133, 160, 0.6); border-color: rgba(139, 133, 160, 0.12); background: rgba(139, 133, 160, 0.03)"
                                }
                            }
                            on:click=move |_| {
                                set_phone_view.run(PhoneView::Browse);
                                set_filter_dropdown_open.update(|v| *v = !*v);
                            }
                        >
                            <Icon icon=LuSlidersHorizontal width="13px" height="13px" />
                            "Filters"
                            {move || {
                                let count = active_filter_count.get();
                                (count > 0).then(|| view! {
                                    <span
                                        class="min-w-[16px] h-4 flex items-center justify-center rounded-full text-[9px] font-mono"
                                        style="background: rgba(225, 53, 255, 0.3); color: rgb(225, 53, 255)"
                                    >
                                        {count}
                                    </span>
                                })
                            }}
                            <span
                                class="w-3 h-3 flex items-center justify-center transition-transform duration-200"
                                class:rotate-180=move || filter_dropdown_open.get()
                            >
                                <Icon icon=LuChevronDown width="11px" height="11px" />
                            </span>
                        </button>

                        // Filter dropdown panel
                        {move || filter_dropdown_open.get().then(|| {
                            let author_list = authors.get();
                            view! {
                                // Backdrop
                                <div
                                    class="fixed inset-0 z-20"
                                    on:click=move |_| set_filter_dropdown_open.set(false)
                                />
                                <div
                                    class="absolute top-full right-0 mt-1 z-30 w-[240px] max-h-[360px] overflow-y-auto
                                           rounded-xl border border-edge-subtle bg-surface-overlay dropdown-glow
                                           py-1.5 animate-enter-fade animate-glow-reveal scrollbar-dropdown"
                                >
                                    // ── Category section ──
                                    <div class="px-3 pt-1 pb-1.5">
                                        <div class=format!("{} mb-1.5", label_class(LabelSize::Small, LabelTone::Subtle))>"Category"</div>
                                        <div class="flex gap-1 flex-wrap">
                                            {filter_chips(CATEGORY_CHIPS, category_filter, set_category_filter)}
                                        </div>
                                    </div>

                                    <div class="h-px bg-edge-subtle/30 mx-2 my-1" />

                                    // ── Toggles section ──
                                    <div class="px-3 py-1">
                                        // Favorites toggle
                                        <button
                                            class="w-full flex items-center gap-2.5 px-2 py-1.5 rounded-lg text-xs hover:bg-surface-hover/40 transition-colors group"
                                            on:click=move |_| set_favorites_only.update(|v| *v = !*v)
                                        >
                                            <div
                                                class="w-3.5 h-3.5 rounded border flex items-center justify-center shrink-0 transition-all duration-150"
                                                style=move || {
                                                    if favorites_only.get() {
                                                        "background: rgba(255, 106, 193, 0.8); border-color: rgb(255, 106, 193)"
                                                    } else {
                                                        "border-color: rgba(255, 255, 255, 0.1); background: transparent"
                                                    }
                                                }
                                            >
                                                {move || favorites_only.get().then(|| view! {
                                                    <Icon icon=LuCheck width="10px" height="10px" style="color: white" />
                                                })}
                                            </div>
                                            <Icon icon=LuHeart width="11px" height="11px" style="color: rgba(255, 106, 193, 0.6)" />
                                            <span class="text-fg-secondary group-hover:text-fg-primary transition-colors">"Favorites"</span>
                                            {move || {
                                                let count = favorites_count.get();
                                                (count > 0).then(|| view! {
                                                    <span class="text-[9px] font-mono text-fg-tertiary ml-auto">{count}</span>
                                                })
                                            }}
                                        </button>

                                        // Audio reactive toggle
                                        <button
                                            class="w-full flex items-center gap-2.5 px-2 py-1.5 rounded-lg text-xs hover:bg-surface-hover/40 transition-colors group"
                                            on:click=move |_| set_audio_reactive_only.update(|v| *v = !*v)
                                        >
                                            <div
                                                class="w-3.5 h-3.5 rounded border flex items-center justify-center shrink-0 transition-all duration-150"
                                                style=move || {
                                                    if audio_reactive_only.get() {
                                                        "background: rgba(128, 255, 234, 0.8); border-color: rgb(128, 255, 234)"
                                                    } else {
                                                        "border-color: rgba(255, 255, 255, 0.1); background: transparent"
                                                    }
                                                }
                                            >
                                                {move || audio_reactive_only.get().then(|| view! {
                                                    <Icon icon=LuCheck width="10px" height="10px" style="color: white" />
                                                })}
                                            </div>
                                            <Icon icon=LuAudioLines width="11px" height="11px" style="color: rgba(128, 255, 234, 0.6)" />
                                            <span class="text-fg-secondary group-hover:text-fg-primary transition-colors">"Audio reactive"</span>
                                        </button>
                                    </div>

                                    // ── Authors section ──
                                    {(author_list.len() > 1).then(|| {
                                        let list = author_list.clone();
                                        view! {
                                            <div class="h-px bg-edge-subtle/30 mx-2 my-1" />
                                            <div class="px-3 pt-1 pb-1">
                                                <div class=format!("{} mb-1", label_class(LabelSize::Small, LabelTone::Subtle))>"Author"</div>
                                                // Clear all
                                                <button
                                                    class="w-full flex items-center gap-2.5 px-2 py-1 rounded-lg text-[11px] text-fg-tertiary hover:bg-surface-hover/40 transition-colors"
                                                    on:click=move |_| set_selected_authors.set(std::collections::BTreeSet::new())
                                                >
                                                    "All authors"
                                                </button>
                                                {list.into_iter().map(|author| {
                                                    let author_toggle = author.clone();
                                                    let author_check = author.clone();
                                                    let author_check2 = author.clone();
                                                    let author_label = author.clone();
                                                    view! {
                                                        <button
                                                            class="w-full flex items-center gap-2.5 px-2 py-1 rounded-lg text-xs hover:bg-surface-hover/40 transition-colors group"
                                                            on:click=move |_| {
                                                                let a = author_toggle.clone();
                                                                set_selected_authors.update(move |set| {
                                                                    if !set.remove(&a) {
                                                                        set.insert(a);
                                                                    }
                                                                });
                                                            }
                                                        >
                                                            <div
                                                                class="w-3.5 h-3.5 rounded border flex items-center justify-center shrink-0 transition-all duration-150"
                                                                style=move || {
                                                                    if selected_authors.get().contains(&author_check) {
                                                                        "background: rgba(255, 106, 193, 0.8); border-color: rgb(255, 106, 193)"
                                                                    } else {
                                                                        "border-color: rgba(255, 255, 255, 0.1); background: transparent"
                                                                    }
                                                                }
                                                            >
                                                                {move || selected_authors.get().contains(&author_check2).then(|| view! {
                                                                    <Icon icon=LuCheck width="10px" height="10px" style="color: white" />
                                                                })}
                                                            </div>
                                                            <span class="text-fg-secondary group-hover:text-fg-primary transition-colors truncate">
                                                                {author_label.clone()}
                                                            </span>
                                                        </button>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }
                                    })}

                                    // ── Clear all filters ──
                                    {move || (active_filter_count.get() > 0).then(|| view! {
                                        <div class="h-px bg-edge-subtle/30 mx-2 my-1" />
                                        <button
                                            class="w-full text-left px-5 py-1.5 text-[11px] text-fg-tertiary hover:text-fg-secondary hover:bg-surface-hover/40 transition-colors"
                                            on:click=move |_| {
                                                set_category_filter.set("all".to_string());
                                                set_favorites_only.set(false);
                                                set_audio_reactive_only.set(false);
                                                set_selected_authors.set(std::collections::BTreeSet::new());
                                            }
                                        >
                                            "Clear all filters"
                                        </button>
                                    })}
                                </div>
                            }
                        })}
                    </div>
                </HeaderToolbar>
            </PageHeader>

            {move || phone.get().then(|| view! {
                <PhoneViewSwitch
                    view=phone_view
                    set_view=set_phone_view
                    has_active=has_active
                />
            })}
            {move || locked_zone.get().map(|notice| {
                let zones = vec![notice.zone_id];
                view! {
                    <div class="px-6 pt-4 max-md:px-4">
                        <StatusBanner
                            tone=StatusBannerTone::Warning
                            title="Scene locked"
                            subject=notice.scene
                            detail=notice.detail
                        >
                            // Default is the one scene that is never locked,
                            // and the scene beneath this one may be.
                            {notice.action.map(|action| view! {
                                <button
                                    class="rounded-lg border border-status-warning/28 px-3 py-1.5 text-[11px] font-medium text-status-warning/92 transition-all duration-200 hover:bg-status-warning/8 disabled:cursor-wait disabled:opacity-60 max-md:min-h-11 max-md:text-xs"
                                    disabled=move || returning_to_default.get()
                                    on:click=move |_| scenes_ctx.switch.run(api::SceneSwitch::PutOn {
                                        scene: None,
                                        zones: Some(zones.clone()),
                                    })
                                >
                                    {move || if returning_to_default.get() {
                                        "Returning...".to_owned()
                                    } else {
                                        action.clone()
                                    }}
                                </button>
                            })}
                        </StatusBanner>
                    </div>
                }
            })}
            {move || degraded_effect.get().map(|(effect_name, detail)| view! {
                <div class="px-6 pt-3">
                    <StatusBanner
                        tone=StatusBannerTone::Error
                        title="Degraded Effect"
                        subject=effect_name
                        detail=format!(" is degraded. {detail}")
                    />
                </div>
            })}

            // Desktop: pane row (grid | handle | detail) with independent
            // inner scrolls. Phone: one flowing page scroll — detail first
            // like a now-playing card, full-width grid below, no splitter.
            <div
                class="ambient-scroll page-scroll flex-1 min-h-0 px-6 pb-6 pt-4 flex max-md:flex-col max-md:overflow-y-auto max-md:px-4 max-md:pb-4"
                style:--ambient-hue=crate::ambient::hue_style()
                // On phones this is the panel the view tabs control.
                role=move || phone.get().then_some("tabpanel")
                id=move || phone.get().then_some(PANEL_ID)
                aria-labelledby=move || phone.get().then(|| phone_view.get().tab_id())
            >
                // Left column — effect grid, independent from the detail panels
                <div
                    class="flex-1 min-w-0 flex flex-col max-md:flex-none"
                    class=("hidden", move || phone_controls.get())
                    style="min-width: 120px"
                >

                // Effect grid — independently scrollable, below the locked header
                <div class="ambient-scroll flex-1 min-h-0 overflow-y-auto max-md:flex-none max-md:overflow-visible" style:--ambient-hue=crate::ambient::hue_style()>
                    <Suspense fallback=move || view! { <LoadingSkeleton /> }>
                        {move || {
                            let effects = filtered_effects.get();
                            if effects.is_empty() {
                                view! {
                                    <div class="text-center py-20">
                                        <div class="text-fg-tertiary text-sm">"No effects found"</div>
                                        <div class="text-fg-tertiary/50 text-xs mt-1">"Try a different search or category"</div>
                                    </div>
                                }.into_any()
                            } else {
                                // Phones browse two compact cards per row.
                                let grid_class = if has_active.get() {
                                    "grid grid-cols-[repeat(auto-fill,minmax(240px,1fr))] gap-3 max-md:grid-cols-2 max-md:gap-2.5"
                                } else {
                                    "grid grid-cols-[repeat(auto-fill,minmax(300px,1fr))] gap-4 max-md:grid-cols-2 max-md:gap-2.5"
                                };
                                view! {
                                    <div class=grid_class>
                                        <For
                                            // Enumerated so each card gets its grid index for
                                            // the entrance stagger (EffectCard caps the delay
                                            // tier internally).
                                            each=move || filtered_effects.get().into_iter().enumerate()
                                            key=|(_, effect)| effect.id.clone()
                                            children=move |(index, effect)| {
                                                let effect_id = effect.id.clone();
                                                let fav_effect_id = effect.id.clone();
                                                let badge_effect_id = effect.id.clone();
                                                let is_active = Signal::derive(move || {
                                                    active_effect_ids.with(|ids| ids.contains(effect_id.as_str()))
                                                });
                                                let is_favorite = Signal::derive(move || {
                                                    fx.favorite_ids.get().contains(&fav_effect_id)
                                                });
                                                // Zone badge data only in multi-zone scenes;
                                                // single-zone cards render exactly as before.
                                                let active_zone_names = Signal::derive(move || {
                                                    if !zones_ctx.multi_zone.get() {
                                                        return Vec::new();
                                                    }
                                                    fx.zone_effects.with(|zones| {
                                                        zones
                                                            .iter()
                                                            .filter(|state| {
                                                                state.effect_id.as_deref()
                                                                    == Some(badge_effect_id.as_str())
                                                            })
                                                            .map(|state| state.zone.name.clone())
                                                            .collect()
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
                                            }
                                        />
                                    </div>
                                }.into_any()
                            }
                        }}
                    </Suspense>
                </div>
            </div>

            // Detail panel(s) — right side, visible when an effect is selected.
            //
            // Gate this subtree on presence rather than the specific effect ID
            // so switching between effects doesn't remount CanvasPreview and
            // briefly drop the preview subscription.
            {move || (phone_controls.get() && !has_active.get()).then(|| view! {
                <EmptyState
                    icon=LuSlidersHorizontal
                    title="Nothing playing yet"
                    hint="Pick an effect in Browse and its live controls land here."
                >
                    <button
                        type="button"
                        class="rounded-lg border border-edge-subtle bg-surface-overlay/70 px-4 py-2.5 text-sm font-medium text-fg-primary btn-press glow-ring"
                        on:click=move |_| set_phone_view.run(PhoneView::Browse)
                    >
                        "Browse effects"
                    </button>
                </EmptyState>
            })}
            {move || {
                (has_active.get() && !phone_browse.get()).then(|| {
                    view! {
                        <div style="display: contents">
                            // Resize handle between grid and preview
                            <div class="max-md:hidden flex items-stretch">
                                <ResizeHandle
                                    on_drag_start=on_detail_drag_start
                                    on_drag=on_detail_drag
                                    on_drag_end=on_detail_drag_end
                                />
                            </div>

                            // Preview panel (always visible when effect selected)
                            <aside
                                class="shrink-0 flex flex-col min-h-0 animate-enter-right
                                       max-md:w-full! max-md:order-first max-md:flex-none max-md:pb-3"
                                style=move || format!("width: {}px", detail_width.get())
                            >
                                // Input-access remediation — renders only when the active
                                // effect is interactive and host input is off or blocked.
                                <div class="shrink-0">
                                    <InputAccessBanner />
                                </div>

                                // Unified cinematic cabinet — canvas + preset strip, shared
                                // with the dashboard. The effects page owns no telemetry
                                // reporting, so `report_telemetry` stays at its default
                                // `false`; canvas sizes via its own aspect ratio here.
                                <div node_ref=preview_ref class="shrink-0 pb-3">
                                    <PreviewCabinet />
                                </div>

                                // Controls (docked mode — inside preview panel)
                                {move || (!detached.get()).then(|| {
                                    view! {
                                        <div
                                            class="ambient-scroll flex-1 min-h-0 overflow-y-auto max-md:flex-none max-md:overflow-visible" style:--ambient-hue=crate::ambient::hue_style()
                                            style="overscroll-behavior: contain"
                                        >
                                            <div class="space-y-3">
                                                {move || show_calibration_guide.get().then(|| view! {
                                                    <CalibrationGuide
                                                        effect_id=active_effect_id_signal
                                                        control_values=control_values
                                                        accent_rgb=accent_rgb
                                                    />
                                                })}
                                                <div
                                                    class="rounded-xl bg-surface-raised/80 border border-edge-subtle p-3 edge-glow"
                                                    style:border-top=move || format!("2px solid rgba({}, 0.2)", accent_rgb.get())
                                                >
                                                    <div class="flex items-center gap-2 mb-3 pb-2 border-b border-edge-subtle/50">
                                                        <div
                                                            class="w-6 h-6 rounded-md flex items-center justify-center"
                                                            style=move || format!(
                                                                "background: rgba({0}, 0.1); box-shadow: 0 0 8px rgba({0}, 0.08)",
                                                                accent_rgb.get()
                                                            )
                                                        >
                                                            <span style=move || format!("color: rgba({}, 0.7)", accent_rgb.get())>
                                                                <Icon icon=LuSettings2 width="13px" height="13px" />
                                                            </span>
                                                        </div>
                                                        <h3 class=label_class(LabelSize::Small, LabelTone::Strong)>
                                                            "Controls"
                                                        </h3>
                                                        <ControlsZoneName />
                                                        <ControlsLock />
                                                        <div class="flex-1" />
                                                        <button
                                                            class="p-1 rounded-md hover:bg-surface-hover/40 text-fg-tertiary/50 hover:text-fg-secondary transition-all duration-150 max-md:hidden"
                                                            title="Float controls into separate panel"
                                                            aria-label="Float controls into separate panel"
                                                            on:click=move |_| {
                                                                set_controls_detached.set(true);
                                                                persist_to_storage("hc-fx-controls-detached", "true");
                                                            }
                                                        >
                                                            <Icon icon=LuUnlink width="11px" height="11px" />
                                                        </button>
                                                    </div>
                                                    <ZoneScopedControls
                                                        controls=controls
                                                        control_values=control_values
                                                        accent_rgb=accent_rgb
                                                        on_control_change=on_control_change
                                                        refusal=controls_refusal
                                                        schema_cache=zone_schema_cache
                                                    />
                                                    <CaptureSharedControls
                                                        visible=screen_reactive_active
                                                        accent_rgb=accent_rgb
                                                    />
                                                </div>
                                            </div>
                                        </div>
                                    }
                                })}

                            </aside>

                            // Controls (detached mode — own column with resize handle)
                            {move || detached.get().then(|| {
                                view! {
                                    <div style="display: contents">
                                        <ResizeHandle
                                            on_drag_start=on_controls_drag_start
                                            on_drag=on_controls_drag
                                            on_drag_end=on_controls_drag_end
                                        />
                                        <aside
                                            class="shrink-0 flex flex-col min-h-0 animate-enter-right"
                                            style=move || format!("width: {}px", controls_width.get())
                                        >
                                            <div
                                                class="ambient-scroll flex-1 min-h-0 overflow-y-auto" style:--ambient-hue=crate::ambient::hue_style()
                                                style="overscroll-behavior: contain"
                                            >
                                                <div class="space-y-3">
                                                    {move || show_calibration_guide.get().then(|| view! {
                                                        <CalibrationGuide
                                                            effect_id=active_effect_id_signal
                                                            control_values=control_values
                                                            accent_rgb=accent_rgb
                                                        />
                                                    })}
                                                    <div
                                                        class="rounded-xl bg-surface-raised/80 border border-edge-subtle p-3 edge-glow"
                                                        style:border-top=move || format!("2px solid rgba({}, 0.2)", accent_rgb.get())
                                                    >
                                                        <div class="flex items-center gap-2 mb-3 pb-2 border-b border-edge-subtle/50">
                                                            <div
                                                                class="w-6 h-6 rounded-md flex items-center justify-center"
                                                                style=move || format!(
                                                                    "background: rgba({0}, 0.1); box-shadow: 0 0 8px rgba({0}, 0.08)",
                                                                    accent_rgb.get()
                                                                )
                                                            >
                                                                <span style=move || format!("color: rgba({}, 0.7)", accent_rgb.get())>
                                                                    <Icon icon=LuSettings2 width="13px" height="13px" />
                                                                </span>
                                                            </div>
                                                            <h3 class="text-[11px] font-semibold tracking-wide text-fg-secondary uppercase">
                                                                "Controls"
                                                            </h3>
                                                            <ControlsZoneName />
                                                            <ControlsLock />
                                                            <div class="flex-1" />
                                                            <button
                                                                class="p-1 rounded-md hover:bg-surface-hover/40 text-fg-tertiary/50 hover:text-fg-secondary transition-all duration-150"
                                                                title="Dock controls back"
                                                                aria-label="Dock controls back"
                                                                on:click=move |_| {
                                                                    set_controls_detached.set(false);
                                                                    persist_to_storage("hc-fx-controls-detached", "false");
                                                                }
                                                            >
                                                                <Icon icon=LuLink width="11px" height="11px" />
                                                            </button>
                                                        </div>
                                                        <ZoneScopedControls
                                                            controls=controls
                                                            control_values=control_values
                                                            accent_rgb=accent_rgb
                                                            on_control_change=on_control_change
                                                            refusal=controls_refusal
                                                            schema_cache=zone_schema_cache
                                                        />
                                                        <CaptureSharedControls
                                                            visible=screen_reactive_active
                                                            accent_rgb=accent_rgb
                                                        />
                                                    </div>
                                                </div>
                                            </div>
                                        </aside>
                                    </div>
                                }
                            })}
                        </div>
                    }
                })
            }}
            </div>
        </div>
    }
}

/// The phone's Browse and Controls tabs, under the page header.
///
/// A tab list rather than a segmented control: the two tabs swap which
/// content the page shows, and a segmented `aria-pressed` group is for a
/// setting that changes how the same content behaves. Both tabs control
/// one tab panel (the page body), which names the selected tab. The
/// selected tab is the one tab stop; Left, Right, Home, and End select and
/// focus as they move.
#[component]
fn PhoneViewSwitch(
    view: Memo<PhoneView>,
    set_view: Callback<PhoneView>,
    has_active: Memo<bool>,
) -> impl IntoView {
    let tab = move |target: PhoneView, label: &'static str, icon: icondata_core::Icon| {
        let selected = move || view.get() == target;
        view! {
            <button
                type="button"
                role="tab"
                id=target.tab_id()
                aria-selected=move || selected().to_string()
                aria-controls=PANEL_ID
                tabindex=move || if selected() { "0" } else { "-1" }
                class="flex h-10 min-w-0 items-center justify-center gap-2 rounded-md text-sm font-medium \
                       transition-colors duration-150 btn-press"
                class=("bg-surface-overlay", selected)
                class=("text-fg-primary", selected)
                class=("text-fg-tertiary", move || !selected())
                style:box-shadow=move || if selected() {
                    "inset 0 0 0 1px rgba(var(--glow-rgb), 0.28), 0 0 12px rgba(var(--glow-rgb), 0.10)"
                } else {
                    "none"
                }
                on:click=move |_| set_view.run(target)
            >
                <span class="flex shrink-0" class:text-accent=selected>
                    <Icon icon=icon width="16px" height="16px" />
                </span>
                <span class="truncate">{label}</span>
                {(target == PhoneView::Controls).then(|| view! {
                    <span
                        class="h-1.5 w-1.5 shrink-0 rounded-full bg-accent dot-alive"
                        class:hidden=move || !has_active.get()
                        aria-hidden="true"
                    />
                })}
            </button>
        }
    };
    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        let Some(next) = view_for_key(view.get_untracked(), &ev.key()) else {
            return;
        };
        ev.prevent_default();
        set_view.run(next);
        if let Some(element) = hypercolor_leptos_ext::events::document()
            .and_then(|doc| doc.get_element_by_id(next.tab_id()))
            .and_then(|element| {
                wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(element).ok()
            })
        {
            let _ = element.focus();
        }
    };

    view! {
        <div class="shrink-0 px-4 pt-3">
            <div
                class="accent-purple grid grid-cols-2 gap-1 rounded-lg border border-edge-subtle bg-surface-sunken/60 p-1"
                role="tablist"
                aria-label="Effects view"
                on:keydown=on_keydown
            >
                {tab(PhoneView::Browse, "Browse", LuLayers)}
                {tab(PhoneView::Controls, "Controls", LuSlidersHorizontal)}
            </div>
        </div>
    }
}

#[cfg(test)]
mod category_chip_tests {
    use hypercolor_types::effect::EffectCategory;
    use strum::VariantNames;

    use super::CATEGORY_CHIPS;

    /// The chip row is the user's whole view of the taxonomy.
    ///
    /// It carried three categories no effect could ever match
    /// (`gaming`, `reactive`, `productivity`) and omitted five real
    /// ones, so a filter could only ever return an empty gallery. The
    /// list is hand-ordered for visual grouping, which is why this
    /// compares as a set rather than a sequence.
    #[test]
    fn the_chips_are_exactly_the_real_categories_minus_display() {
        let mut chips: Vec<&str> = CATEGORY_CHIPS
            .iter()
            .map(|&(label, _)| label)
            .filter(|label| *label != "all")
            .collect();
        chips.sort_unstable();

        let mut expected: Vec<&str> = EffectCategory::VARIANTS
            .iter()
            .copied()
            .filter(|variant| *variant != "display")
            .collect();
        expected.sort_unstable();

        assert_eq!(chips, expected);
    }

    #[test]
    fn the_all_chip_leads_the_row() {
        assert_eq!(CATEGORY_CHIPS.first().map(|&(label, _)| label), Some("all"));
    }
}
