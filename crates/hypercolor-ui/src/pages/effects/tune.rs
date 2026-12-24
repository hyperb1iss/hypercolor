//! The tuning half of the Effects page: the live preview, and the controls
//! of what it shows.

use std::collections::HashMap;

use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::ControlDefinition;
use leptos::prelude::*;
use leptos_icons::Icon;

use super::zone_controls::{ControlsLock, ZoneControlSchemaCache, ZoneScopedControls};
use crate::app::{EffectsContext, WsContext};
use crate::components::calibration_guide::CalibrationGuide;
use crate::components::control_panel::capture_group::CaptureSharedControls;
use crate::components::input_access_banner::InputAccessBanner;
use crate::components::network_access_banner::NetworkAccessBanner;
use crate::components::preview_cabinet::PreviewCabinet;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::zone_now_playing::set_zone_enabled;
use crate::icons::*;
use crate::zones::ZonesContext;
use crate::zones::shown::EditTerms;

/// What the controls edit, and what else belongs beside them.
#[derive(Clone, Copy)]
pub struct Tuning {
    /// The primary zone's controls. Any other zone brings its own.
    pub controls: Signal<Vec<ControlDefinition>>,
    pub values: Signal<HashMap<String, ControlValue>>,
    pub accent_rgb: Signal<String>,
    pub on_change: Callback<(String, serde_json::Value)>,
    pub terms: Signal<EditTerms>,
    /// Kept by the page, so moving the controls between columns does not
    /// fetch the schemas again.
    pub schema_cache: ZoneControlSchemaCache,
    pub effect_id: Signal<Option<String>>,
    /// Whether the effect samples the screen, whose capture has settings
    /// of its own.
    pub screen_reactive: Signal<bool>,
    pub calibrates: Signal<bool>,
}

/// Where the controls sit, for the button that moves them.
#[derive(Clone, Copy)]
pub struct ControlsPlace {
    /// Whether the page has room for a separate column.
    pub can_split: Signal<bool>,
    pub split: Signal<bool>,
    pub set_split: Callback<bool>,
}

/// The preview and, unless they have a column of their own, the controls
/// under it.
#[component]
pub fn TunePane(
    tuning: Tuning,
    place: ControlsPlace,
    preview_ref: NodeRef<leptos::html::Div>,
    /// Whether the page shows one half at a time and scrolls as a whole.
    narrow: Signal<bool>,
    /// Whether the preview stays put while a single column scrolls.
    pinned: Signal<bool>,
    #[prop(into)] width: Signal<f64>,
) -> impl IntoView {
    view! {
        <aside
            class=move || if narrow.get() {
                "w-full animate-enter-right"
            } else {
                "flex min-h-0 shrink-0 flex-col animate-enter-right"
            }
            style:width=move || (!narrow.get()).then(|| format!("{}px", width.get()))
        >
            <div class="shrink-0">
                <OffNotice />
                <InputAccessBanner />
                <NetworkAccessBanner effect_id=tuning.effect_id />
            </div>
            <div
                node_ref=preview_ref
                class=move || if pinned.get() {
                    "sticky top-0 z-10 bg-surface-base pb-3"
                } else {
                    "shrink-0 pb-3"
                }
            >
                <PreviewCabinet />
            </div>
            <Show when=move || !place.split.get()>
                <div
                    class=move || if narrow.get() {
                        ""
                    } else {
                        "ambient-scroll min-h-0 flex-1 overflow-y-auto"
                    }
                    style:--ambient-hue=crate::ambient::hue_style()
                >
                    <ControlsCard tuning=tuning place=place />
                </div>
            </Show>
        </aside>
    }
}

/// The controls in a column of their own.
#[component]
pub fn ControlsColumn(
    tuning: Tuning,
    place: ControlsPlace,
    #[prop(into)] width: Signal<f64>,
) -> impl IntoView {
    view! {
        <aside
            class="ambient-scroll min-h-0 shrink-0 overflow-y-auto animate-enter-right"
            style:--ambient-hue=crate::ambient::hue_style()
            style:width=move || format!("{}px", width.get())
        >
            <ControlsCard tuning=tuning place=place />
        </aside>
    }
}

#[component]
fn ControlsCard(tuning: Tuning, place: ControlsPlace) -> impl IntoView {
    let move_label = move || {
        if place.split.get() {
            "Put controls under the preview"
        } else {
            "Put controls beside the preview"
        }
    };
    view! {
        <div class="space-y-3">
            <Show when=move || tuning.calibrates.get()>
                <CalibrationGuide
                    effect_id=tuning.effect_id
                    control_values=tuning.values
                    accent_rgb=tuning.accent_rgb
                />
            </Show>
            <section
                class="rounded-xl border border-edge-subtle bg-surface-raised px-3 pb-3 pt-2 edge-glow"
                aria-label="Controls"
            >
                <div class="mb-1 flex h-7 items-center gap-2">
                    <h3 class=label_class(LabelSize::Small, LabelTone::Strong)>"Controls"</h3>
                    <ControlsLock />
                    <Show when=move || place.can_split.get()>
                        <button
                            type="button"
                            class="ml-auto flex h-7 w-7 items-center justify-center rounded-md text-fg-tertiary \
                                   transition-colors hover:bg-surface-hover hover:text-fg-primary btn-press"
                            title=move_label
                            aria-label=move_label
                            on:click=move |_| place.set_split.run(!place.split.get_untracked())
                        >
                            {move || view! {
                                <Icon
                                    icon=if place.split.get() { LuLayoutTemplate } else { LuColumns3 }
                                    width="14px"
                                    height="14px"
                                />
                            }}
                        </button>
                    </Show>
                </div>
                <ZoneScopedControls
                    controls=tuning.controls
                    control_values=tuning.values
                    accent_rgb=tuning.accent_rgb
                    on_control_change=tuning.on_change
                    terms=tuning.terms
                    schema_cache=tuning.schema_cache
                />
                <CaptureSharedControls
                    visible=tuning.screen_reactive
                    accent_rgb=tuning.accent_rgb
                />
            </section>
        </div>
    }
}

/// Why a change on this page would not reach the lights, with the way
/// back: everything is paused, or the zone being edited is off.
#[component]
fn OffNotice() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let ws = expect_context::<WsContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let notice = Memo::new(move |_| {
        if ws.output_paused.get() {
            return Some(("All lights are paused".to_owned(), "Resume all"));
        }
        let zone = zones_ctx.target_zone().filter(|zone| !zone.enabled)?;
        Some((format!("{} is off", zone.name), "Turn on"))
    });
    let act = move |_| {
        if ws.output_paused.get_untracked() {
            fx.resume_effect();
        } else if let Some(zone) = zones_ctx.target_zone().filter(|zone| !zone.enabled) {
            set_zone_enabled(zones_ctx, zone.id, true);
        }
    };
    move || {
        notice.get().map(|(words, action)| {
            view! {
                <div
                    class="mb-3 flex items-center gap-3 rounded-lg border border-edge-subtle bg-surface-raised \
                           py-1.5 pl-3 pr-1.5 text-xs text-fg-primary"
                    role="status"
                >
                    <span class="flex shrink-0 text-status-warning" aria-hidden="true">
                        <Icon icon=LuPause width="13px" height="13px" />
                    </span>
                    <span class="min-w-0 flex-1 truncate">{words}</span>
                    <button
                        type="button"
                        class="shrink-0 rounded-md border border-edge-default px-2.5 py-1 font-medium \
                               transition-colors hover:bg-surface-hover btn-press \
                               pointer-coarse:min-h-[44px]"
                        on:click=act
                    >
                        {action}
                    </button>
                </div>
            }
        })
    }
}
