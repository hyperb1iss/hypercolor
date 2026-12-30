//! Effects page: a grid of effects to browse, beside the live preview and
//! the controls of whatever is playing.

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_query_map};

use crate::api;
use crate::app::{EffectsContext, WsContext};
use crate::components::empty_state::EmptyState;
use crate::components::home_address_banner::home_address_problem;
use crate::components::install_effect_panel::InstallEffectPanel;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::page_search_bar::PageSearchBar;
use crate::components::resize_handle::ResizeHandle;
use crate::components::scene_picker::ScenePicker;
use crate::components::status_banner::{StatusBanner, StatusBannerTone};
use crate::control_session::{
    ControlPatchConfig, ControlPatchFn, ControlPatchFuture, use_control_patch_session,
};
use crate::icons::*;
use crate::render_canvas::use_render_canvas_size;
use crate::style_utils::category_accent_rgb;
use crate::toasts;
use crate::zones::shown::{SceneEdit, lock_notice};
use crate::zones::{ScenesContext, ZoneEffectState, ZonesContext};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::EffectCategory;

mod browse;
pub mod filters;
pub mod layout;
pub mod phone_view;
mod support;
mod tune;
mod view_switch;
mod zone_controls;

use browse::BrowsePane;
use filters::{EffectFilter, FavoritesToggle, MoreFilters};
use layout::{HANDLE, Space, aspect};
use phone_view::{PANEL_ID, PhoneView, VIEW_PARAM};
use support::{drag_callbacks, expand_control_updates};
use tune::{ControlsColumn, ControlsPlace, TunePane, Tuning};
use view_switch::ViewSwitch;
use zone_controls::ZoneControlSchemaCache;

const EFFECTS_PREVIEW_FPS_CAP: u32 = 60;
const DETAIL_WIDTH_KEY: &str = "hc-fx-detail-width";
const CONTROLS_WIDTH_KEY: &str = "hc-fx-controls-width";
const CONTROLS_SPLIT_KEY: &str = "hc-fx-controls-detached";

/// Browse effects and tune the one that plays, side by side where both fit.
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

    let (search, set_search) = signal(String::new());
    let filter = RwSignal::new(EffectFilter::restore());
    Effect::new(move |_| filter.with(EffectFilter::remember));

    // Column widths a person dragged. Without one the page picks a width
    // that suits its size.
    let detail_chosen = RwSignal::new(crate::storage::get_parsed::<f64>(DETAIL_WIDTH_KEY));
    let controls_chosen = RwSignal::new(crate::storage::get_parsed::<f64>(CONTROLS_WIDTH_KEY));
    let wants_split =
        RwSignal::new(crate::storage::get(CONTROLS_SPLIT_KEY).as_deref() == Some("true"));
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
    // The controls of the primary panel belong to the scene that the zone
    // they edit shows.
    let controls_terms = Memo::new(move |_| {
        fx.active_effect_target
            .with(|target| target.as_ref().map(|target| target.zone_id.clone()))
            .map(|zone_id| zones_ctx.terms(SceneEdit::Controls, &zone_id))
            .unwrap_or_default()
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
        terms: controls_terms.into(),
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

    let favorites_count = Memo::new(move |_| {
        fx.favorite_ids.with(|favorites| {
            fx.effects_index.with(|effects| {
                effects
                    .iter()
                    .filter(|entry| entry.effect.category != EffectCategory::Display)
                    .filter(|entry| favorites.contains(&entry.effect.id))
                    .count()
            })
        })
    });

    // Control schemas for non-primary zone tabs, cached per effect id.
    let zone_schema_cache: ZoneControlSchemaCache =
        StoredValue::new(std::collections::HashMap::new());
    let accent_rgb =
        Signal::derive(move || category_accent_rgb(&fx.active_effect_category.get()).to_string());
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

    let assignments = crate::components::zone_now_playing::effect_assignments();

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
    // Nothing has said yet whether anything plays.
    let scene_pending = Memo::new(move |_| !has_active.get() && !zones_ctx.scene_resolved.get());
    // Two columns need room for both, so the layout follows the page's own
    // measured body, which is narrower than the window by the sidebar.
    let body_ref = NodeRef::<leptos::html::Div>::new();
    let body_size = leptos_use_element_size::use_element_size(body_ref);
    let space = Memo::new(move |_| Space {
        width: body_size.width.get(),
        height: body_size.height.get(),
    });
    let measured = Memo::new(move |_| space.get().width > 0.0);
    let phone = crate::viewport::is_phone_layout();
    let narrow = Memo::new(move |_| phone.get() || !space.get().fits_two_columns());

    // The player stands in for the preview Browse leaves out.
    let now_playing = crate::components::now_playing::use_now_playing();
    Effect::new(move |_| {
        now_playing
            .effects_one_column
            .set(measured.get() && narrow.get());
    });
    on_cleanup(move || {
        now_playing.effects_one_column.try_set(false);
    });

    // A narrow page shows Browse (the grid) or Controls (the live preview
    // and controls), so neither scrolls past the other. The view lives in
    // the URL (see `phone_view`): every switch writes it and the page reads
    // it back, so the now-playing sheet's link to `?view=controls` lands
    // from any state.
    let query = use_query_map();
    let view = Memo::new(move |_| {
        PhoneView::from_query(query.with(|query| query.get(VIEW_PARAM)).as_deref())
    });
    let navigate = StoredValue::new_local(use_navigate());
    let set_view = Callback::new(move |next: PhoneView| {
        if !narrow.get_untracked() || view.get_untracked() == next {
            return;
        }
        navigate.with_value(|navigate| {
            navigate(
                next.href(),
                NavigateOptions {
                    replace: true,
                    scroll: false,
                    ..NavigateOptions::default()
                },
            );
        });
    });
    // Neither half mounts before the page knows its size: a preview built
    // for the wrong layout would start streaming frames only to go away.
    let shows_browse =
        Memo::new(move |_| measured.get() && (!narrow.get() || view.get() == PhoneView::Browse));
    let shows_controls =
        Memo::new(move |_| measured.get() && (!narrow.get() || view.get() == PhoneView::Controls));
    let shows_preview = Memo::new(move |_| shows_controls.get() && has_active.get());
    let beside_preview = Memo::new(move |_| shows_preview.get() && !narrow.get());
    let canvas_size = use_render_canvas_size();
    let can_split = Memo::new(move |_| !narrow.get() && space.get().fits_three_columns());
    let split = Memo::new(move |_| wants_split.get() && can_split.get());
    let controls_width = Memo::new(move |_| space.get().controls_width(controls_chosen.get()));
    let beside = Memo::new(move |_| split.get().then(|| controls_width.get()));
    let detail_width = Memo::new(move |_| {
        space
            .get()
            .detail_width(aspect(canvas_size.get()), detail_chosen.get(), beside.get())
    });
    let pins_preview =
        Memo::new(move |_| narrow.get() && space.get().pins_preview(aspect(canvas_size.get())));
    let place = ControlsPlace {
        can_split: can_split.into(),
        split: split.into(),
        set_split: Callback::new(move |split: bool| {
            wants_split.set(split);
            crate::storage::set(CONTROLS_SPLIT_KEY, &split.to_string());
        }),
    };
    // A locked scene refuses edits to what it shows, so the way out has to
    // be visible. Only the zone this page edits counts: a lock on a scene
    // that is on in another zone stops nothing here.
    let locked_zone = Memo::new(move |_| {
        let target = zones_ctx.target_zone();
        scenes_ctx
            .scenes
            .with(|scenes| lock_notice(target.as_ref(), zones_ctx.multi_zone.get(), scenes))
    });
    // Only the layer that failed has a URL worth asking about.
    let refused_at_home = home_address_problem(Signal::derive(move || {
        let failed = fx.last_effect_error.with(|error| {
            fx.active_effect_target.with(|target| {
                error
                    .as_ref()
                    .zip(target.as_ref())
                    .is_some_and(|(error, target)| error.is_about(target))
            })
        });
        if !failed {
            return String::new();
        }
        fx.active_control_values
            .with(|values| match values.get("url") {
                Some(ControlValue::Text(url)) => url.clone(),
                _ => String::new(),
            })
    }));
    let degraded_effect = Memo::new(move |_| {
        let effect_error = fx.last_effect_error.get()?;
        if ws
            .layer_health
            .with(|layers| effect_error.is_retrying(layers))
        {
            return None;
        }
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
                    " stopped working, so Hypercolor took it off. Pick another effect to carry on."
                        .to_owned()
                }
                Some(fallback) if !fallback.is_empty() => {
                    format!(" stopped working, so Hypercolor is playing {fallback} instead.")
                }
                _ => refused_at_home.get().unwrap_or_else(|| {
                    " stopped working. Apply it again, or pick another effect.".to_owned()
                }),
            },
        ))
    });
    // Putting Default on reports itself as a switch of the empty scene id.
    let returning_to_default =
        Memo::new(move |_| scenes_ctx.switching.with(|id| id.as_deref() == Some("")));

    // An apply lands in the target zone, which the preview's zone tabs pick
    // in a multi-zone scene, or the browse column's own picker while the
    // preview is out of sight.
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

    let tuning = Tuning {
        controls: fx.active_controls.into(),
        values: fx.active_control_values.into(),
        accent_rgb,
        on_change: on_control_change,
        terms: controls_terms.into(),
        schema_cache: zone_schema_cache,
        effect_id: Signal::derive(move || fx.active_effect_id.get()),
        screen_reactive: screen_reactive_active.into(),
        calibrates: show_calibration_guide.into(),
    };
    let (on_detail_start, on_detail_drag, on_detail_end) = drag_callbacks(
        detail_width,
        detail_chosen,
        Signal::derive(move || space.get().detail_range(beside.get())),
        DETAIL_WIDTH_KEY,
    );
    let (on_controls_start, on_controls_drag, on_controls_end) = drag_callbacks(
        controls_width,
        controls_chosen,
        Signal::derive(move || space.get().controls_range()),
        CONTROLS_WIDTH_KEY,
    );
    // The header's second row holds what the page needs most: the view tabs
    // where only one half shows, and search everywhere else.
    let switches_view = Memo::new(move |_| narrow.get() && (phone.get() || measured.get()));
    let find_tools = move || {
        view! {
            <PageSearchBar
                placeholder="Search effects..."
                value=search
                set_value=set_search
            />
            <FavoritesToggle filter=filter count=favorites_count />
            <MoreFilters filter=filter authors=authors />
        }
    };
    let handle = move |start, drag, end| {
        view! {
            <div class="flex shrink-0 items-stretch" style=format!("width: {HANDLE}px")>
                <ResizeHandle on_drag_start=start on_drag=drag on_drag_end=end />
            </div>
        }
    };

    view! {
        <div class="flex h-full min-h-0 flex-col">
            <PageHeader
                icon=LuZap
                title="Effects"
                accent=PageAccent::Purple
            >
                <HeaderTrailing slot>
                    <ScenePicker />
                    // Effects are installed on the installation itself.
                    {(!crate::remote_bridge::is_available())
                        .then(|| view! { <InstallEffectPanel /> })}
                </HeaderTrailing>
                <HeaderToolbar slot>
                    <Show when=move || switches_view.get() fallback=find_tools>
                        <ViewSwitch view=view set_view=set_view has_active=has_active />
                    </Show>
                </HeaderToolbar>
            </PageHeader>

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
                                    class="rounded-lg border border-status-warning/28 px-3 py-1.5 text-caption font-medium text-status-warning/92 transition-all duration-200 hover:bg-status-warning/8 disabled:cursor-wait disabled:opacity-60 max-md:min-h-11 max-md:text-xs"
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
                <div class="px-6 pt-4 max-md:px-4">
                    <StatusBanner
                        tone=StatusBannerTone::Error
                        title="Effect problem"
                        subject=effect_name
                        detail=detail
                    />
                </div>
            })}

            // Wide: grid, preview, and maybe controls in a row, each with a
            // scroll of its own. Narrow: one of the halves, and the page
            // scrolls.
            <div
                node_ref=body_ref
                class="ambient-scroll page-scroll flex min-h-0 flex-1 px-6 pb-6 pt-4 max-md:px-4 max-md:pb-4"
                class=("overflow-y-auto", narrow)
                class=("flex-col", narrow)
                style:--ambient-hue=crate::ambient::hue_style()
                // While narrow this is the panel the view tabs control.
                role=move || narrow.get().then_some("tabpanel")
                id=move || narrow.get().then_some(PANEL_ID)
                aria-labelledby=move || narrow.get().then(|| view.get().tab_id())
            >
                <Show when=move || shows_browse.get()>
                    <Show when=move || switches_view.get()>
                        <div class="relative z-30 mb-3 flex shrink-0 items-center gap-3 max-md:gap-2">
                            {find_tools()}
                        </div>
                    </Show>
                    <BrowsePane
                        filter=filter
                        search=search
                        set_search=set_search
                        assignments=assignments
                        on_apply=on_apply
                        narrow=narrow.into()
                        beside_preview=beside_preview.into()
                    />
                </Show>
                <Show when=move || narrow.get() && shows_controls.get() && scene_pending.get()>
                    <div
                        class="aspect-[4/3] w-full shrink-0 animate-pulse rounded-xl border border-edge-subtle bg-surface-overlay"
                        aria-busy="true"
                    />
                </Show>
                <Show when=move || {
                    narrow.get() && shows_controls.get() && !has_active.get() && !scene_pending.get()
                }>
                    <EmptyState
                        icon=LuSlidersHorizontal
                        title="Nothing playing yet"
                        hint="Pick an effect in Browse and its live controls land here."
                    >
                        <button
                            type="button"
                            class="rounded-lg border border-edge-subtle bg-surface-overlay px-4 py-2.5 text-sm font-medium text-fg-primary btn-press glow-ring"
                            on:click=move |_| set_view.run(PhoneView::Browse)
                        >
                            "Browse effects"
                        </button>
                    </EmptyState>
                </Show>
                // Gated on something playing rather than on which effect it
                // is, so switching effects keeps the preview mounted and its
                // stream running.
                <Show when=move || shows_preview.get()>
                    <Show when=move || !narrow.get()>
                        {handle(on_detail_start, on_detail_drag, on_detail_end)}
                    </Show>
                    <TunePane
                        tuning=tuning
                        place=place
                        preview_ref=preview_ref
                        narrow=narrow.into()
                        pinned=pins_preview.into()
                        width=detail_width
                    />
                    <Show when=move || split.get()>
                        {handle(on_controls_start, on_controls_drag, on_controls_end)}
                        <ControlsColumn tuning=tuning place=place width=controls_width />
                    </Show>
                </Show>
            </div>
        </div>
    }
}
