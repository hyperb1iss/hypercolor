//! The sidebar's compact zone selector and the selected zone's power and
//! brightness, plus the zone power and brightness writes Studio shares.
//!
//! Selection shares the app's focused zone, keeping the preview and player
//! on the same target. The dropdown holds every zone without growing the
//! rail, and one slim row under it turns the selected zone on or off and
//! sets how bright it runs. Zone power goes through the guarded zone PATCH
//! (`api::zones::update_zone` with `enabled`), never the global stop.

use leptos::prelude::*;
use leptos::reactive::owner::LocalStorage;
use leptos::task::spawn_local;
use leptos_icons::Icon;
use leptos_use_fn_debounce_throttle::use_throttle_fn_with_arg;

use crate::api;
use crate::api::zones::{PatchZoneRequest, ZoneOutcome};
use crate::app::EffectsContext;
use crate::components::silk_select::SilkSelect;
use crate::components::value_slider::SETTLE;
use crate::components::zone_tabs::{OFF_DIM, ZoneDot};
use crate::icons::*;
use crate::toasts;
use crate::zones::brightness::{
    BrightnessDrag, DragNews, brightness_from_percent, brightness_percent,
};
use crate::zones::{StudioZonePatch, ZonesContext};
use hypercolor_leptos_ext::events::{Change, Input};
use hypercolor_leptos_ext::prelude::{TimeoutHandle, set_timeout};

/// Turn one zone on or off through the revision-guarded zone PATCH.
/// While Studio is open the patch goes through its history, so it is an
/// undo step like the tab menu's Power. A stale scene revision means the
/// document changed under us: refresh the shared scene and ask the user to
/// retry, never clobber.
pub fn set_zone_enabled(zones_ctx: ZonesContext, zone_id: String, enabled: bool) {
    let request = PatchZoneRequest {
        enabled: Some(enabled),
        ..Default::default()
    };
    // A Studio already gone leaves a callback that no longer runs; the
    // patch then writes directly.
    if let Some(patch) = zones_ctx.studio_zone_patch.try_get_value().flatten()
        && patch
            .try_run(StudioZonePatch {
                zone_id: zone_id.clone(),
                began: None,
                after: request.clone(),
            })
            .is_some()
    {
        return;
    }
    let Some(scene) = zones_ctx.active_scene.get_untracked() else {
        toasts::toast_error("No active scene is available");
        return;
    };
    let fence = api::Fence::of(&scene);
    spawn_local(async move {
        match api::zones::update_zone(&zone_id, &request, &fence).await {
            Ok(ZoneOutcome::Applied(_)) => zones_ctx.refresh.run(()),
            Ok(ZoneOutcome::Stale { .. }) => {
                zones_ctx.refresh.run(());
                toasts::toast_info("Scene changed, try again");
            }
            Err(error) => toasts::toast_error(&format!("Couldn't update the zone: {error}")),
        }
    });
}

/// How often a brightness drag writes, the same pace as the global
/// brightness slider's.
const BRIGHTNESS_THROTTLE_MS: f64 = 50.0;

/// The throttled write of one zone's brightness.
type BrightnessWrite = Box<dyn Fn((String, f32))>;

/// One zone's brightness as a slider drives it.
///
/// A drag shows its value at once and writes it, throttled like the global
/// brightness slider, so the lights follow the thumb. The scene's value
/// comes back through the zone events; it is shown again once the drag's
/// writes are answered (see [`BrightnessDrag`]). Once the drag rests and
/// its writes have landed, Studio's history, while Studio is open, records
/// it as one step. A drag whose writes are refused says so once and
/// records nothing.
#[derive(Clone, Copy)]
pub struct ZoneBrightness {
    zones: ZonesContext,
    drag: RwSignal<BrightnessDrag>,
    push: StoredValue<BrightnessWrite, LocalStorage>,
    /// A value the slider changed to, waiting out [`SETTLE`] for the next.
    changed: StoredValue<Option<f32>>,
    timer: StoredValue<Option<TimeoutHandle>, LocalStorage>,
}

impl ZoneBrightness {
    /// The controller for a slider on `zone_id`, the zone it steers now.
    /// A drag rests when the zone changes under it (a menu closing, another
    /// zone picked) and when the controller leaves the page.
    #[must_use]
    pub fn new(zone_id: Signal<Option<String>>) -> Self {
        let zones = expect_context::<ZonesContext>();
        let drag = RwSignal::new(BrightnessDrag::default());
        let throttled = use_throttle_fn_with_arg(
            move |(zone_id, value): (String, f32)| {
                if drag.try_update(|drag| drag.sent(&zone_id, value)).is_none() {
                    return;
                }
                spawn_local(async move {
                    let result = api::zones::set_zone_brightness(&zone_id, value).await;
                    let news = drag.try_update(|drag| drag.answered(&zone_id, result.is_ok()));
                    if let (Some(news), Err(error)) = (news.as_ref(), result.as_ref())
                        && news.refused
                    {
                        toasts::toast_error(&format!(
                            "Couldn't change the zone's brightness: {error}"
                        ));
                        zones.refresh.run(());
                    }
                    if let Some(news) = news {
                        record_step(zones, news);
                    }
                });
            },
            BRIGHTNESS_THROTTLE_MS,
        );
        let push = StoredValue::new_local(Box::new(move |write: (String, f32)| {
            throttled(write);
        }) as BrightnessWrite);
        let controller = Self {
            zones,
            drag,
            push,
            changed: StoredValue::new(None),
            timer: StoredValue::new_local(None),
        };

        // The scene's value moving is the zone event coming back: it is
        // shown again once nothing of the drag's is still out. A drag on a
        // zone the slider no longer steers rests where it is.
        Effect::new(move |seen: Option<Option<(String, f32)>>| {
            let current = zone_id
                .get()
                .and_then(|id| zones.zone(&id).map(|zone| (id, zone.brightness)));
            let seen_zone = seen
                .as_ref()
                .and_then(|seen| seen.as_ref().map(|(id, _)| id));
            if seen.is_some() && seen_zone != current.as_ref().map(|(id, _)| id) {
                controller.rest();
            }
            if seen.as_ref() != Some(&current)
                && let Some((id, _)) = current.as_ref()
            {
                drag.update(|drag| drag.reconcile(id));
            }
            current
        });
        on_cleanup(move || controller.rest());

        controller
    }

    /// The brightness a slider on `zone_id` shows, 0 to 1.
    #[must_use]
    pub fn shown(self, zone_id: &str) -> f32 {
        let confirmed = self.zones.zone(zone_id).map_or(1.0, |zone| zone.brightness);
        self.drag.with(|drag| drag.shown(zone_id, confirmed))
    }

    /// The slider passed through `value` on `zone_id`: show it and write it.
    pub fn input(self, zone_id: String, value: f32) {
        let confirmed = self
            .zones
            .zones
            .with_untracked(|zones| {
                zones
                    .iter()
                    .find(|zone| zone.id == zone_id)
                    .map(|zone| zone.brightness)
            })
            .unwrap_or(1.0);
        self.drag
            .update(|drag| drag.input(&zone_id, confirmed, value));
        self.push.with_value(|push| push((zone_id, value)));
    }

    /// A bare range input changed to `value`. It says so on every key
    /// repeat, so the drag rests only once no change has followed for
    /// [`SETTLE`], the way [`crate::components::value_slider::ValueSlider`]
    /// waits before it commits.
    pub fn change(self, value: f32) {
        self.changed.set_value(Some(value));
        self.disarm();
        self.timer
            .set_value(Some(set_timeout(SETTLE, move || self.flush())));
    }

    /// The slider came to rest on `value`.
    pub fn settle(self, value: f32) {
        self.disarm();
        let _ = self.changed.try_set_value(None);
        if let Some(news) = self.drag.try_update(|drag| drag.settle(value)) {
            record_step(self.zones, news);
        }
    }

    /// The slider let go without a resting value of its own: a change still
    /// waiting rests now, and a drag that never said where it ended rests
    /// on what it shows.
    pub fn rest(self) {
        if let Some(value) = self.changed.try_update_value(Option::take).flatten() {
            self.settle(value);
            return;
        }
        self.disarm();
        if let Some(news) = self.drag.try_update(BrightnessDrag::rest) {
            record_step(self.zones, news);
        }
    }

    fn flush(self) {
        if let Some(value) = self.changed.try_update_value(Option::take).flatten() {
            self.settle(value);
        }
    }

    fn disarm(self) {
        let _ = self.timer.try_update_value(|timer| {
            if let Some(mut timer) = timer.take() {
                timer.cancel();
            }
        });
    }
}

/// Hand a finished drag's step to Studio's history, while Studio is open.
fn record_step(zones: ZonesContext, news: DragNews) {
    let Some(step) = news.step else {
        return;
    };
    let Some(record) = zones.studio_zone_patch.try_get_value().flatten() else {
        return;
    };
    let _ = record.try_run(StudioZonePatch {
        zone_id: step.zone_id,
        began: Some(PatchZoneRequest {
            brightness: Some(step.from),
            ..Default::default()
        }),
        after: PatchZoneRequest {
            brightness: Some(step.to),
            ..Default::default()
        },
    });
}

/// A fixed-height player card with every LED zone in a bounded dropdown,
/// and the selected zone's power and brightness in one row beneath it.
#[component]
pub fn SidebarZoneSelector() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let zones = expect_context::<ZonesContext>();
    let selected = Memo::new(move |_| zones.target_zone());
    let value = Signal::derive(move || selected.get().map(|zone| zone.id).unwrap_or_default());
    let options = Signal::derive(move || {
        zones
            .led_zones
            .get()
            .into_iter()
            .map(|zone| {
                let label = if zone.enabled {
                    zone.name
                } else {
                    format!("{} (off)", zone.name)
                };
                (zone.id, label)
            })
            .collect::<Vec<_>>()
    });
    let effect_label = Memo::new(move |_| {
        let id = value.get();
        fx.zone_effects.with(|states| {
            states
                .iter()
                .find(|state| state.zone.id == id)
                .and_then(crate::zones::ZoneEffectState::display_label)
                .unwrap_or_else(|| "No effect".to_owned())
        })
    });
    let enabled =
        Memo::new(move |_| selected.with(|zone| zone.as_ref().is_none_or(|zone| zone.enabled)));
    let zone_name = Memo::new(move |_| {
        selected.with(|zone| {
            zone.as_ref()
                .map(|zone| zone.name.clone())
                .unwrap_or_default()
        })
    });
    let selection_label = Signal::derive(move || {
        selected.with(|zone| {
            zone.as_ref().map_or_else(
                || "Preview zone".to_owned(),
                |zone| {
                    format!(
                        "Preview zone: {}, {}{}",
                        zone.name,
                        effect_label.get(),
                        if zone.enabled { "" } else { ", off" },
                    )
                },
            )
        })
    });

    let selected_id =
        Signal::derive(move || selected.with(|zone| zone.as_ref().map(|zone| zone.id.clone())));
    let brightness = ZoneBrightness::new(selected_id);
    let percent = Memo::new(move |_| {
        selected_id
            .get()
            .map_or(100, |id| brightness_percent(brightness.shown(&id)))
    });
    let power_title = move || {
        format!(
            "Turn {} {}",
            zone_name.get(),
            if enabled.get() { "off" } else { "on" }
        )
    };

    view! {
        <div class="px-3" data-testid="sidebar-zone-selector">
            <div class="rounded-lg border border-edge-subtle bg-surface-overlay">
                <SilkSelect
                    value=value
                    options=options
                    on_change=Callback::new(move |id: String| zones.focused_zone.set(Some(id)))
                    aria_label=selection_label
                    class="rounded-b-none px-2 py-2 text-fg-primary hover:bg-surface-hover"
                    fit_options=true
                >
                    <span class="flex items-center gap-2 min-w-0">
                        <span class="flex shrink-0 text-[11px]">
                            <ZoneDot color=Signal::derive(move || selected.get().and_then(|zone| zone.color)) />
                        </span>
                        <span class="flex min-w-0 flex-1 flex-col gap-0.5">
                            <span class="truncate text-[11px] font-medium leading-tight">
                                {move || zone_name.get()}
                            </span>
                            <span class="truncate text-[10px] text-fg-secondary" title=move || effect_label.get()>
                                {move || effect_label.get()}
                            </span>
                        </span>
                    </span>
                </SilkSelect>
                <div
                    class="flex items-center gap-2 border-t border-edge-subtle py-1 pl-1 pr-1"
                    data-testid="sidebar-zone-controls"
                >
                    <button
                        type="button"
                        class="shrink-0 rounded-md p-1 player-btn hover:bg-surface-hover"
                        class=("text-accent", move || enabled.get())
                        class=("text-fg-tertiary", move || !enabled.get())
                        class=("hover:text-fg-primary", move || !enabled.get())
                        title=power_title
                        aria-label=move || format!("{} power", zone_name.get())
                        aria-pressed=move || enabled.get().to_string()
                        disabled=move || selected.with(Option::is_none)
                        on:click=move |_| {
                            if let Some(zone) = selected.get_untracked() {
                                set_zone_enabled(zones, zone.id, !zone.enabled);
                            }
                        }
                    >
                        <span class="flex" aria-hidden="true">
                            <Icon icon=LuPower width="12px" height="12px" />
                        </span>
                    </button>
                    <div
                        class="flex min-w-0 flex-1 items-center gap-2 transition-opacity duration-150"
                        class=(OFF_DIM, move || !enabled.get())
                    >
                        <input
                            type="range"
                            min="0"
                            max="100"
                            step="1"
                            aria-label=move || format!("{} brightness", zone_name.get())
                            title=move || format!("{} brightness", zone_name.get())
                            class="min-w-0 flex-1 h-1 rounded-full appearance-none cursor-pointer"
                            style:accent-color="rgb(var(--np-primary))"
                            style:background="rgba(139, 133, 160, 0.15)"
                            disabled=move || selected.with(Option::is_none)
                            prop:value=move || percent.get().to_string()
                            on:input=move |ev| {
                                if let (Some(percent), Some(id)) =
                                    (Input::from_event(ev).value::<u8>(), selected_id.get_untracked())
                                {
                                    brightness.input(id, brightness_from_percent(percent));
                                }
                            }
                            on:change=move |ev| {
                                if let Some(percent) = Change::from_event(ev).value::<u8>() {
                                    brightness.change(brightness_from_percent(percent));
                                }
                            }
                        />
                        <span class="w-9 shrink-0 text-right text-[11px] font-medium tabular-nums text-fg-primary">
                            {move || format!("{}%", percent.get())}
                        </span>
                    </div>
                </div>
            </div>
        </div>
    }
}
