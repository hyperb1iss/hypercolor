//! The sidebar's compact zone selector and the selected zone's power and
//! brightness, plus the zone power and brightness writes Studio shares.
//!
//! Selection shares the app's focused zone, keeping the preview and player
//! on the same target. The dropdown holds every zone without growing the
//! rail, and one slim row under it turns the selected zone on or off and
//! sets how bright it runs. Zone power goes through the guarded zone PATCH
//! (`api::zones::update_zone` with `enabled`), never the global stop.

use std::time::Duration;

use futures_util::future::join;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_icons::Icon;
use web_sys::KeyboardEvent;

use crate::api;
use crate::api::zones::{PatchZoneRequest, ZoneOutcome};
use crate::app::EffectsContext;
use crate::components::silk_select::SilkSelect;
use crate::components::zone_tabs::{OFF_DIM, ZoneDot, power_icon};
use crate::toasts;
use crate::zones::brightness::{
    BrightnessDrags, BrightnessStep, brightness_from_percent, brightness_percent, key_id,
};
use crate::zones::{StudioZoneChange, ZonesContext};
use hypercolor_leptos_ext::events::Input;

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
    if let Some(change) = zones_ctx.studio_zone_change.try_get_value().flatten()
        && change
            .try_run(StudioZoneChange::Patch {
                zone_id: zone_id.clone(),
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

/// The least time between two writes of a brightness drag, the same pace
/// as the global brightness slider's.
const BRIGHTNESS_PACE: Duration = Duration::from_millis(50);

/// Zone brightness as every slider on the page drives it.
///
/// The sidebar and the Studio zone menu share one, so they show the same
/// drag and their writes to a zone never race. It outlives them both: a
/// drag whose slider is gone still sends its last value, and still reaches
/// Studio's history as its one step. [`BrightnessDrags`] holds the rules.
#[derive(Clone, Copy)]
pub struct ZoneBrightness {
    zones: ZonesContext,
    drags: RwSignal<BrightnessDrags>,
}

/// Provide the page's [`ZoneBrightness`]. Call once, from the shell.
pub fn provide_zone_brightness() {
    provide_context(ZoneBrightness {
        zones: expect_context::<ZonesContext>(),
        drags: RwSignal::new(BrightnessDrags::default()),
    });
}

impl ZoneBrightness {
    /// The page's controller, for a slider that steers `zone_id`. A drag
    /// ends when the slider moves on to another zone (a menu closing
    /// included) or leaves the page, neither of which says it was let go.
    #[must_use]
    pub fn steering(zone_id: Signal<Option<String>>) -> Self {
        let brightness = expect_context::<Self>();
        Effect::new(move |previous: Option<Option<String>>| {
            let current = zone_id.get();
            if previous.is_some_and(|previous| previous != current) {
                brightness.end(BrightnessDrags::leave);
            }
            current
        });
        on_cleanup(move || brightness.end(BrightnessDrags::leave));
        brightness
    }

    /// The brightness a slider on `zone_id` shows, 0 to 1.
    #[must_use]
    pub fn shown(self, zone_id: &str) -> f32 {
        self.zones.active_scene.with(|scene| {
            scene.as_ref().map_or(1.0, |scene| {
                self.drags.with(|drags| drags.shown(scene, zone_id))
            })
        })
    }

    /// The slider on `zone_id` moved to `value`: show it and write it.
    pub fn input(self, zone_id: &str, value: f32) {
        self.zones.active_scene.with_untracked(|scene| {
            if let Some(scene) = scene {
                self.drags
                    .update(|drags| drags.input(scene, zone_id, value));
            }
        });
        self.send();
    }

    /// The slider on `zone_id` says it was let go.
    pub fn let_go(self, zone_id: Option<&str>) {
        self.end(|drags| drags.let_go(zone_id));
    }

    pub fn key_down(self, ev: &KeyboardEvent) {
        self.drags
            .update_untracked(|drags| drags.key_down(&ev.key(), key_id(ev.key(), ev.code())));
    }

    pub fn key_up(self, ev: &KeyboardEvent, zone_id: Option<&str>) {
        let id = key_id(ev.key(), ev.code());
        self.end(|drags| drags.key_up(Some(&id), zone_id));
    }

    /// The slider on `zone_id` lost focus, so no key steps it any more.
    pub fn blur(self, zone_id: Option<&str>) {
        self.end(|drags| drags.key_up(None, zone_id));
    }

    fn end(self, end: impl FnOnce(&mut BrightnessDrags) -> Vec<BrightnessStep>) {
        for step in self.drags.try_update(end).unwrap_or_default() {
            self.record(step);
        }
    }

    /// Send every write that is due. Each one is heard out, and given the
    /// pace's time, before the next for its drag goes.
    fn send(self) {
        let live = self.zones.active_scene.get_untracked();
        while let Some(write) = self
            .drags
            .try_update(|drags| drags.next_write(live.as_ref()))
            .flatten()
        {
            spawn_local(async move {
                let (landed, ()) = join(
                    api::zones::set_zone_brightness(&write.zone_id, write.value),
                    api::client::sleep(BRIGHTNESS_PACE),
                )
                .await;
                // A refused drag sends nothing more, so it says so once.
                if let Err(error) = &landed {
                    toasts::toast_error(&format!("Couldn't change the zone's brightness: {error}"));
                    self.zones.refresh.run(());
                }
                let step = self
                    .drags
                    .try_update(|drags| drags.answered(&write, landed.ok()))
                    .flatten();
                if let Some(step) = step {
                    self.record(step);
                }
                self.send();
            });
        }
    }

    /// Hand a finished drag to Studio's history, while Studio is open.
    fn record(self, step: BrightnessStep) {
        if let Some(change) = self.zones.studio_zone_change.try_get_value().flatten() {
            let _ = change.try_run(StudioZoneChange::Dragged(step));
        }
    }
}

/// What a zone shows and the scene that comes from, in one line:
/// "Breathing \u{00b7} Evening". A zone that shows the scene the picker
/// names has no `scene` to add.
#[must_use]
pub fn with_scene(shows: String, scene: Option<&str>) -> String {
    match scene {
        Some(scene) => format!("{shows} \u{00b7} {scene}"),
        None => shows,
    }
}

/// The scene half of [`with_scene`], a tone quieter than what it follows.
#[component]
pub fn SceneSuffix(#[prop(into)] name: Signal<Option<String>>) -> impl IntoView {
    move || {
        name.get().map(|name| {
            view! { <span class="text-fg-tertiary" data-zone-scene="">{format!(" \u{00b7} {name}")}</span> }
        })
    }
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
    // The scene the zone shows, when it is not the one the picker names.
    let scene_name = Memo::new(move |_| zones.other_scene(&value.get()));
    let shown_label = move || with_scene(effect_label.get(), scene_name.get().as_deref());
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
                        shown_label(),
                        if zone.enabled { "" } else { ", off" },
                    )
                },
            )
        })
    });

    let selected_id =
        Signal::derive(move || selected.with(|zone| zone.as_ref().map(|zone| zone.id.clone())));
    let brightness = ZoneBrightness::steering(selected_id);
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
                        <span class="flex shrink-0 text-caption">
                            <ZoneDot color=Signal::derive(move || selected.get().and_then(|zone| zone.color)) />
                        </span>
                        <span class="flex min-w-0 flex-1 flex-col gap-0.5">
                            <span class="truncate text-caption font-medium leading-tight">
                                {move || zone_name.get()}
                            </span>
                            <span class="truncate text-caption text-fg-secondary" title=shown_label>
                                {move || effect_label.get()}
                                <SceneSuffix name=scene_name />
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
                            <Icon
                                icon=Signal::derive(move || power_icon(enabled.get()))
                                width="12px"
                                height="12px"
                            />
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
                                    brightness.input(&id, brightness_from_percent(percent));
                                }
                            }
                            on:change=move |_| brightness.let_go(selected_id.get_untracked().as_deref())
                            on:keydown=move |ev| brightness.key_down(&ev)
                            on:keyup=move |ev| brightness.key_up(&ev, selected_id.get_untracked().as_deref())
                            on:blur=move |_| brightness.blur(selected_id.get_untracked().as_deref())
                        />
                        <span class="w-9 shrink-0 text-right text-caption font-medium tabular-nums text-fg-primary">
                            {move || format!("{}%", percent.get())}
                        </span>
                    </div>
                </div>
            </div>
        </div>
    }
}

/// A scene assignment describes the stack, never device delivery.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Assignment {
    pub(crate) enabled: bool,
    pub(crate) labels: Vec<String>,
}

impl Assignment {
    fn record(&mut self, name: &str, paused: bool, enabled: bool) {
        self.enabled |= !paused && enabled;
        self.labels.push(if !enabled {
            format!("{name} (layer off)")
        } else if paused {
            format!("{name} (paused)")
        } else {
            name.to_owned()
        });
    }

    pub(crate) fn label(&self) -> String {
        format!("Assigned to {}", self.labels.join(", "))
    }
}

pub(crate) type Assignments = Memo<std::collections::HashMap<String, Assignment>>;

pub(crate) fn effect_assignments() -> Assignments {
    let zones = expect_context::<ZonesContext>();
    let ws = expect_context::<crate::app::WsContext>();
    Memo::new(move |_| {
        let paused = ws.output_paused.get();
        let mut assignments = std::collections::HashMap::<String, Assignment>::new();
        zones.active_scene.with(|scene| {
            let Some(scene) = scene else { return };
            for zone in &scene.zones {
                if zone.role == hypercolor_types::scene::ZoneRole::Display {
                    continue;
                }
                if let Some(layer) = api::zone_effect_layer(&zone.layers)
                    && let Some(id) = layer.effect_id()
                {
                    let name = crate::zones::surface::zone_display_name(&zone.name, zone.role);
                    assignments.entry(id.to_string()).or_default().record(
                        &name,
                        paused || !zone.enabled,
                        layer.enabled,
                    );
                }
            }
        });
        assignments
    })
}

fn target_name(zone: &crate::zones::surface::Surface) -> String {
    if zone.enabled {
        zone.name.clone()
    } else {
        format!("{} (paused)", zone.name)
    }
}

/// Keep the target beside immediate actions, even with the sidebar hidden.
#[component]
pub(crate) fn ApplyTarget() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let zones = expect_context::<ZonesContext>();
    let ws = expect_context::<crate::app::WsContext>();
    let selected = Memo::new(move |_| zones.target_zone());
    let value = Signal::derive(move || selected.get().map(|zone| zone.id).unwrap_or_default());
    let options = Signal::derive(move || {
        zones
            .led_zones
            .get()
            .into_iter()
            .map(|zone| {
                let name = target_name(&zone);
                (zone.id, name)
            })
            .collect::<Vec<_>>()
    });
    let name = move || selected.with(|zone| zone.as_ref().map(target_name).unwrap_or_default());
    let brightness = expect_context::<ZoneBrightness>();
    let detail = move || {
        let id = value.get();
        let percent = brightness_percent(brightness.shown(&id));
        let label = fx.zone_effects.with(|states| {
            states
                .iter()
                .find(|state| state.zone.id == id)
                .and_then(crate::zones::ZoneEffectState::stack_label)
                .unwrap_or_else(|| "No effect".to_owned())
        });
        format!("{label} · {percent}%")
    };
    let zone_paused = move || selected.with(|zone| zone.as_ref().is_some_and(|zone| !zone.enabled));
    let caption = move || {
        view! {
            <span class="flex min-w-0 flex-col">
                <span class="truncate text-xs font-medium text-fg-primary">{name}</span>
                <span class="truncate text-caption text-fg-secondary">{detail}</span>
            </span>
        }
    };
    view! {
        <Show when=move || selected.with(Option::is_some)>
            <div class="flex items-center gap-2 min-w-0 text-xs text-fg-secondary" data-testid="apply-target">
                <span class="shrink-0">"Apply to"</span>
                <div class="flex-1 min-w-0">
                    <Show when=move || zones.multi_zone.get() fallback=caption>
                        <SilkSelect
                            value=value options=options
                            on_change=Callback::new(move |id: String| zones.focused_zone.set(Some(id)))
                            aria_label=Signal::derive(move || format!("Apply to {}", name()))
                            class="bg-surface-overlay border border-edge-subtle px-2 py-1.5 text-fg-primary hover:bg-surface-hover"
                            fit_options=true
                        >
                            {caption()}
                        </SilkSelect>
                    </Show>
                </div>
                <Show when=move || ws.output_paused.get() || zone_paused()>
                    <button class="touch-hit relative rounded-md border border-edge-subtle text-status-warning px-2 py-2 hover:bg-surface-hover"
                        on:click=move |_| {
                            if ws.output_paused.get_untracked() {
                                fx.resume_effect();
                            } else if let Some(zone) = selected.get_untracked() && !zone.enabled {
                                set_zone_enabled(zones, zone.id, true);
                            }
                        }>
                        {move || if ws.output_paused.get() { "Resume all" } else { "Resume" }}
                    </button>
                </Show>
            </div>
        </Show>
    }
}
