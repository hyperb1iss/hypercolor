//! The phone now-playing strip and its sheet.
//!
//! Below `md` the sidebar is gone, and with it the Now Playing panel,
//! global brightness, and a scene switcher every page can reach. The strip
//! docks above the bottom tab bar on every page, like a mini player: what
//! is playing, play or pause, and next, all in thumb reach. Tapping it
//! opens a sheet with the full transport, global brightness, the zones of
//! a multi-zone rig, and the scene list.
//!
//! Both read the shared [`NowPlaying`] model, so they steer exactly what
//! the desktop sidebar steers.

use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::components::A;

use crate::api;
use crate::app::EffectsContext;
use crate::components::bottom_sheet::BottomSheet;
use crate::components::canvas_preview::CanvasPreview;
use crate::components::now_playing::{
    CaptionInputs, NowPlaying, now_playing_caption, use_now_playing,
};
use crate::components::scene_picker::model::{SceneRow, can_take_off, take_off_ticks};
use crate::components::scene_picker::parts::{
    LockGlyph, TakeOffButton, TakeOffForm, ThisZoneButton, ZoneDots,
};
use crate::components::scene_picker::use_scene_rows;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::sidebar::SidebarAudioToggle;
use crate::components::silk_select::next_highlight;
use crate::components::zone_now_playing::{SceneSuffix, set_zone_enabled};
use crate::components::zone_tabs::{OFF_DIM, ZoneDot, focus_first_soon, focus_soon, power_icon};
use crate::icons::*;
use crate::route_ui::NowPlayingCanvasMode;
use crate::zones::{ScenesContext, ZoneEffectState, ZonesContext};
use hypercolor_leptos_ext::events::{Input, document as browser_document};
use wasm_bindgen::JsCast;

/// The strip's palette swatch: the `--np-*` triplets as one gradient,
/// standing in for the live thumbnail on pages that show their own preview.
const SWATCH_STYLE: &str = "background: linear-gradient(135deg, rgb(var(--np-primary)) 0%, \
                            rgb(var(--np-secondary)) 55%, rgb(var(--np-tertiary)) 100%)";

/// The ambient tint shared by the strip and the sheet's heading.
const AMBIENT_GLOW: &str = "inset 3px 0 0 rgb(var(--np-primary)), \
                            inset 4px 0 14px rgba(var(--np-primary), 0.14), \
                            0 0 24px rgba(var(--np-primary), 0.08)";

/// The strip and, while open, its sheet. Mount it only on phones.
#[component]
pub fn PhoneNowPlaying() -> impl IntoView {
    let now_playing = use_now_playing();
    let (sheet_open, set_sheet_open) = signal(false);

    view! {
        <div
            class="phone-now-playing pointer-events-none fixed inset-x-0 z-40 px-2"
            style:--np-primary=move || now_playing.primary_rgb.get()
            style:--np-secondary=move || now_playing.secondary_rgb.get()
            style:--np-tertiary=move || now_playing.tertiary_rgb.get()
        >
            <NowPlayingStrip
                sheet_open=sheet_open
                on_open=Callback::new(move |()| set_sheet_open.set(true))
            />
        </div>
        <Show when=move || sheet_open.get()>
            <NowPlayingSheet on_close=Callback::new(move |()| set_sheet_open.set(false)) />
        </Show>
    }
}

/// The docked mini player.
#[component]
fn NowPlayingStrip(sheet_open: ReadSignal<bool>, on_open: Callback<()>) -> impl IntoView {
    let now_playing = use_now_playing();
    let fx = expect_context::<EffectsContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let caption = Memo::new(move |_| {
        let multi_zone = zones_ctx.multi_zone.get();
        let zone_count = zones_ctx.led_zones.with(Vec::len);
        let name = fx.active_effect_name.get();
        let category = fx.active_effect_category.get();
        now_playing.shown_zone_effect.with(|shown| {
            now_playing_caption(CaptionInputs {
                has_active: now_playing.has_active.get(),
                paused: now_playing.output_paused.get(),
                multi_zone,
                zone_count,
                shown: shown.as_ref(),
                effect_name: name.as_deref(),
                category: &category,
            })
        })
    });

    view! {
        <div
            class="pointer-events-auto flex h-[var(--phone-strip-h)] items-center gap-1 \
                   rounded-xl border border-edge-subtle glass-dense pr-1"
            style:box-shadow=AMBIENT_GLOW
        >
            <button
                type="button"
                class="flex h-full min-w-0 flex-1 items-center gap-3 rounded-xl pl-2.5 text-left \
                       active:bg-surface-hover/30"
                aria-haspopup="dialog"
                aria-expanded=move || sheet_open.get().to_string()
                aria-label=move || {
                    let caption = caption.get();
                    format!("Now playing: {}. Open player", caption.title)
                }
                on:click=move |_| on_open.run(())
            >
                <StripThumbnail sheet_open=sheet_open />
                <span class="min-w-0 flex-1">
                    <span class="block truncate text-[13px] font-medium leading-tight text-fg-primary">
                        {move || caption.get().title}
                    </span>
                    <span class="mt-0.5 block truncate text-caption leading-tight text-fg-tertiary">
                        {move || caption.get().detail}
                    </span>
                </span>
            </button>
            {move || now_playing.has_active.get().then(|| view! {
                <PlayPauseButton large=false />
                <button
                    type="button"
                    class="flex h-11 w-11 shrink-0 items-center justify-center rounded-lg \
                           text-fg-secondary btn-press"
                    aria-label="Next effect"
                    on:click=move |_| now_playing.step(1)
                >
                    <Icon icon=LuSkipForward width="18px" height="18px" />
                </button>
            })}
        </div>
    }
}

/// The strip's leading art: the live canvas on pages without their own
/// preview, the palette swatch elsewhere, a quiet glyph when idle. The
/// live canvas yields while the sheet is open; the sheet shows its own.
#[component]
fn StripThumbnail(sheet_open: ReadSignal<bool>) -> impl IntoView {
    let now_playing = use_now_playing();
    let NowPlaying {
        has_active,
        canvas_mode,
        canvas_frame,
        preview_fps,
        preview_target_fps,
        ..
    } = now_playing;
    let live = Memo::new(move |_| {
        has_active.get() && canvas_mode.get() == NowPlayingCanvasMode::Preview && !sheet_open.get()
    });

    view! {
        <span class="relative flex h-10 w-10 shrink-0 items-center justify-center overflow-hidden \
                     rounded-lg bg-black/40">
            {move || {
                if live.get() {
                    view! {
                        <span class="w-full">
                            <CanvasPreview
                                frame=canvas_frame
                                fps=preview_fps
                                fps_target=preview_target_fps
                                max_width="100%".to_string()
                                main_canvas=true
                                aria_label="Live effect thumbnail".to_string()
                            />
                        </span>
                    }
                    .into_any()
                } else if has_active.get() {
                    view! { <span class="absolute inset-0" style=SWATCH_STYLE /> }.into_any()
                } else {
                    view! {
                        <span class="text-fg-tertiary">
                            <Icon icon=LuLayers width="16px" height="16px" />
                        </span>
                    }
                    .into_any()
                }
            }}
        </span>
    }
}

/// Pause or resume all output.
#[component]
fn PlayPauseButton(large: bool) -> impl IntoView {
    let now_playing = use_now_playing();
    let paused = now_playing.output_paused;
    let class = if large {
        "flex h-14 w-14 shrink-0 items-center justify-center rounded-full bg-accent \
         text-white btn-press accent-purple edge-glow-accent"
    } else {
        "flex h-11 w-11 shrink-0 items-center justify-center rounded-lg text-fg-primary btn-press"
    };
    let glyph = if large { "22px" } else { "18px" };

    view! {
        <button
            type="button"
            class=class
            aria-label=move || if paused.get() { "Resume all output" } else { "Pause all output" }
            on:click=move |_| now_playing.toggle_output()
        >
            {move || if paused.get() {
                view! { <Icon icon=LuPlay width=glyph height=glyph /> }.into_any()
            } else {
                view! { <Icon icon=LuPause width=glyph height=glyph /> }.into_any()
            }}
        </button>
    }
}

/// The full player: preview, transport, brightness, zones, and scenes.
#[component]
fn NowPlayingSheet(on_close: Callback<()>) -> impl IntoView {
    let now_playing = use_now_playing();
    let fx = expect_context::<EffectsContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let NowPlaying {
        has_active,
        canvas_frame,
        preview_fps,
        preview_target_fps,
        global_brightness,
        ..
    } = now_playing;
    let caption = Memo::new(move |_| {
        let multi_zone = zones_ctx.multi_zone.get();
        let zone_count = zones_ctx.led_zones.with(Vec::len);
        let name = fx.active_effect_name.get();
        let category = fx.active_effect_category.get();
        now_playing.shown_zone_effect.with(|shown| {
            now_playing_caption(CaptionInputs {
                has_active: has_active.get(),
                paused: now_playing.output_paused.get(),
                multi_zone,
                zone_count,
                shown: shown.as_ref(),
                effect_name: name.as_deref(),
                category: &category,
            })
        })
    });

    view! {
        <BottomSheet on_close=on_close title="Now playing" hide_title=true>
            <div
                class="space-y-5"
                style:--np-primary=move || now_playing.primary_rgb.get()
                style:--np-secondary=move || now_playing.secondary_rgb.get()
                style:--np-tertiary=move || now_playing.tertiary_rgb.get()
            >
                // Live preview and what it is.
                {move || has_active.get().then(|| view! {
                    <div
                        class="overflow-hidden rounded-lg bg-black/40"
                        style:box-shadow="0 4px 24px rgba(var(--np-primary), 0.22), \
                                          0 0 40px rgba(var(--np-secondary), 0.08)"
                    >
                        <CanvasPreview
                            frame=canvas_frame
                            fps=preview_fps
                            fps_target=preview_target_fps
                            max_width="100%".to_string()
                            main_canvas=true
                        />
                    </div>
                })}
                <div class="flex items-center gap-2">
                    <div class="min-w-0 flex-1">
                        <div class="truncate text-base font-semibold leading-tight text-fg-primary">
                            {move || caption.get().title}
                        </div>
                        <div class="mt-1 truncate text-xs text-fg-secondary">
                            {move || caption.get().detail}
                        </div>
                    </div>
                    <SidebarAudioToggle touch=true />
                </div>

                // Transport.
                {move || has_active.get().then(|| view! {
                    <div class="flex items-center justify-between px-1">
                        <button
                            type="button"
                            class="flex h-11 w-11 items-center justify-center rounded-lg text-fg-secondary btn-press"
                            aria-label="Random effect"
                            on:click=move |_| now_playing.shuffle()
                        >
                            <Icon icon=LuShuffle width="18px" height="18px" />
                        </button>
                        <button
                            type="button"
                            class="flex h-11 w-11 items-center justify-center rounded-lg text-fg-primary btn-press"
                            aria-label="Previous effect"
                            on:click=move |_| now_playing.step(-1)
                        >
                            <Icon icon=LuSkipBack width="22px" height="22px" />
                        </button>
                        <PlayPauseButton large=true />
                        <button
                            type="button"
                            class="flex h-11 w-11 items-center justify-center rounded-lg text-fg-primary btn-press"
                            aria-label="Next effect"
                            on:click=move |_| now_playing.step(1)
                        >
                            <Icon icon=LuSkipForward width="22px" height="22px" />
                        </button>
                        <A
                            href=crate::route_ui::route_href("/effects?view=controls")
                            attr:class="flex h-11 w-11 items-center justify-center rounded-lg text-fg-secondary btn-press"
                            attr:aria-label="Effect controls"
                            on:click=move |_| on_close.run(())
                        >
                            <Icon icon=LuSlidersHorizontal width="18px" height="18px" />
                        </A>
                    </div>
                })}

                // Global brightness.
                <div class="flex items-center gap-3">
                    <span class="flex shrink-0 text-fg-tertiary">
                        <Icon icon=LuSun width="18px" height="18px" />
                    </span>
                    <input
                        type="range"
                        min="0"
                        max="100"
                        step="1"
                        aria-label="Global brightness"
                        class="min-w-0 flex-1 cursor-pointer"
                        style:accent-color="rgb(var(--np-primary))"
                        prop:value=move || global_brightness.get().to_string()
                        on:input=move |ev| {
                            if let Some(brightness) = Input::from_event(ev).value::<u8>() {
                                now_playing.set_brightness(brightness);
                            }
                        }
                    />
                    <span class="w-11 shrink-0 text-right text-sm font-medium tabular-nums text-fg-primary">
                        {move || format!("{}%", global_brightness.get())}
                    </span>
                </div>

                {move || zones_ctx.multi_zone.get().then(|| view! { <SheetZones /> })}
                <SheetScenes />
            </div>
        </BottomSheet>
    }
}

/// Every LED zone with what it shows and its power. Tapping one selects it,
/// as the sidebar's zone selector does: the player steers it, and it is the
/// zone the scene list below offers to change alone.
#[component]
fn SheetZones() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();

    view! {
        <section aria-label="Zones">
            <h3 class=format!("{} mb-2", label_class(LabelSize::Small, LabelTone::Default))>"Zones"</h3>
            <div class="divide-y divide-edge-subtle/40 rounded-lg border border-edge-subtle/60 bg-surface-sunken/40">
                <For
                    each=move || fx.zone_effects.get()
                    key=sheet_zone_key
                    children=move |state| view! { <SheetZoneRow state=state /> }
                />
            </div>
        </section>
    }
}

/// Everything a zone's row draws, which is fixed when the row is made. A
/// zone renamed elsewhere makes its row anew, so the name being tapped is
/// the zone's own.
#[must_use]
pub fn sheet_zone_key(
    state: &ZoneEffectState,
) -> (String, String, Option<String>, bool, Option<String>) {
    let zone = &state.zone;
    (
        zone.id.clone(),
        zone.name.clone(),
        zone.color.clone(),
        zone.enabled,
        state.display_label(),
    )
}

#[component]
fn SheetZoneRow(state: ZoneEffectState) -> impl IntoView {
    let zones_ctx = expect_context::<ZonesContext>();
    let zone_id = state.zone.id.clone();
    let enabled = state.zone.enabled;
    let label = state
        .display_label()
        .unwrap_or_else(|| "No effect".to_owned());
    let power_label = format!("{} power", state.zone.name);
    let power_title = format!(
        "Turn {} {}",
        state.zone.name,
        if enabled { "off" } else { "on" }
    );
    let id = StoredValue::new(state.zone.id.clone());
    let scene_name = Memo::new(move |_| id.with_value(|id| zones_ctx.other_scene(id)));
    let selected = Memo::new(move |_| {
        zones_ctx
            .target_zone()
            .is_some_and(|zone| id.with_value(|id| zone.id == *id))
    });

    view! {
        <div
            class="flex min-h-13 items-center pr-1 transition-colors first:rounded-t-lg last:rounded-b-lg"
            class=(OFF_DIM, !enabled)
            class=("bg-accent/10", move || selected.get())
        >
            <button
                type="button"
                class="flex min-w-0 flex-1 items-center gap-3 self-stretch py-2 pl-3 text-left"
                aria-pressed=move || selected.get().to_string()
                on:click=move |_| zones_ctx.focused_zone.set(Some(id.get_value()))
            >
                <span class="flex shrink-0 text-sm">
                    <ZoneDot color=Signal::stored(state.zone.color.clone()) />
                </span>
                <span class="min-w-0 flex-1">
                    <span class="block truncate text-sm font-medium text-fg-primary">{state.zone.name.clone()}</span>
                    <span class="block truncate text-xs text-fg-tertiary">
                        {label}
                        <SceneSuffix name=scene_name />
                    </span>
                </span>
            </button>
            <button
                type="button"
                class="flex h-11 w-11 shrink-0 items-center justify-center rounded-lg btn-press"
                class=("text-accent", enabled)
                class=("text-fg-secondary", !enabled)
                title=power_title
                aria-label=power_label
                aria-pressed=enabled.to_string()
                on:click=move |_| set_zone_enabled(zones_ctx, zone_id.clone(), !enabled)
            >
                <Icon icon=power_icon(enabled) width="16px" height="16px" />
            </button>
        </div>
    }
}

/// The radio a group's arrow key moves to: Down and Right step forward,
/// Up and Left step back, both wrapping; Home and End jump to the ends.
/// `None` for any other key, which the group leaves alone.
#[must_use]
pub fn radio_step(current: Option<usize>, len: usize, key: &str) -> Option<usize> {
    let key = match key {
        "ArrowRight" => "ArrowDown",
        "ArrowLeft" => "ArrowUp",
        "ArrowDown" | "ArrowUp" | "Home" | "End" => key,
        _ => return None,
    };
    next_highlight(current, len, key)
}

/// The element id of a scene radio. The Default row has no scene id.
fn scene_radio_id(token: &str) -> String {
    if token.is_empty() {
        "sheet-scene-default".to_owned()
    } else {
        format!("sheet-scene-{token}")
    }
}

/// The element id of the button that takes a scene off.
fn take_off_id(token: &str) -> String {
    format!("sheet-take-off-{token}")
}

/// Whether focus is in the "Take off" checklist, or went with it.
fn focus_was_in_checklist() -> bool {
    browser_document()
        .and_then(|doc| doc.active_element())
        .is_none_or(|element| {
            element.tag_name() == "BODY"
                || element
                    .closest("[data-take-off]")
                    .is_ok_and(|checklist| checklist.is_some())
        })
}

/// Default and every saved scene; a tap puts one on. Creating, renaming,
/// and deleting scenes stay in the page header's scene picker.
///
/// With one zone the list is a radio group with one tab stop, the checked
/// scene. Arrow keys, Home, and End move focus and check the scene they
/// land on, as radio groups do. Once several zones can each show a scene,
/// several can be on, so the rows are plain buttons with their own tab
/// stops, and each offers what it can do for the zone being steered. While
/// a switch is in flight the other rows are `aria-disabled` rather than
/// disabled, so focus can still move; a check that lands then is ignored
/// until the switch settles.
#[component]
fn SheetScenes() -> impl IntoView {
    let scenes_ctx = expect_context::<ScenesContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let multi_zone = zones_ctx.multi_zone;
    let switching = scenes_ctx.switching;
    let rows = use_scene_rows(scenes_ctx, zones_ctx);
    // The scene whose zones are being ticked to take it off.
    let taking_off = RwSignal::new(None::<String>);
    let ticked = RwSignal::new(BTreeSet::<String>::new());
    let row_of =
        move |token: &str| rows.with(|rows| rows.iter().find(|row| row.token() == token).cloned());
    let taking_off_row = Memo::new(move |_| taking_off.get().and_then(|token| row_of(&token)));
    // A scene that went off everywhere takes the question with it. Left to
    // wait, the form would come back with its old ticks once the scene did.
    Effect::new(move |_| {
        let stands = rows.with(|rows| {
            taking_off.with(|token| token.as_ref().is_none_or(|token| can_take_off(rows, token)))
        });
        if !stands {
            let token = taking_off.get_untracked();
            let focused = focus_was_in_checklist();
            taking_off.set(None);
            if let Some(token) = token.filter(|_| focused) {
                focus_soon(scene_radio_id(&token));
            }
        }
    });
    let form_open =
        Memo::new(move |_| taking_off_row.with(|row| row.as_ref().map(|row| row.label.clone())));
    // The roving tab stop: the checked row, or the first when none is.
    let tab_stop = Memo::new(move |_| {
        rows.with(|rows| {
            rows.iter()
                .find(|row| row.top)
                .or_else(|| rows.first())
                .map(|row| row.token().to_owned())
        })
    });
    let switch = move |switch: Option<api::SceneSwitch>| {
        if let Some(switch) = switch
            && switching.get_untracked().is_none()
        {
            scenes_ctx.switch.run(switch);
        }
    };
    let on_keydown = move |ev: web_sys::KeyboardEvent| {
        if multi_zone.get_untracked() {
            return;
        }
        let tokens: Vec<String> =
            rows.with_untracked(|rows| rows.iter().map(|row| row.token().to_owned()).collect());
        let focused = browser_document()
            .and_then(|doc| doc.active_element())
            .map(|element| element.id());
        let current = focused.and_then(|focused| {
            tokens
                .iter()
                .position(|token| scene_radio_id(token) == focused)
        });
        let Some(target) = radio_step(current, tokens.len(), &ev.key()) else {
            return;
        };
        ev.prevent_default();
        if let Some(element) = browser_document()
            .and_then(|doc| doc.get_element_by_id(&scene_radio_id(&tokens[target])))
            .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = element.focus();
        }
        switch(rows.with_untracked(|rows| rows.get(target).and_then(SceneRow::choose)));
    };
    let take_off = move |row: &SceneRow| {
        let focused = zones_ctx.target_zone_untracked().map(|zone| zone.id);
        let ticks = take_off_ticks(row.removable(), focused.as_deref());
        if row.removable().len() == 1 {
            switch(row.take_off(&ticks));
        } else {
            ticked.set(ticks);
            taking_off.set(Some(row.token().to_owned()));
        }
    };

    view! {
        <section aria-label="Scenes">
            <h3 class=format!("{} mb-2", label_class(LabelSize::Small, LabelTone::Default))>"Scene"</h3>
            {move || form_open.get().map(|name| view! {
                <div class="rounded-lg border border-edge-subtle/60 bg-surface-sunken/40" data-take-off="">
                    <TakeOffForm
                        scene=name
                        zones=Signal::derive(move || {
                            taking_off_row.with(|row| {
                                row.as_ref().map(|row| row.removable().to_vec()).unwrap_or_default()
                            })
                        })
                        ticked=ticked
                        busy=Signal::derive(move || switching.get().is_some())
                        on_submit=Callback::new(move |()| {
                            let off = taking_off_row.with_untracked(|row| {
                                ticked.with_untracked(|ticked| row.as_ref()?.take_off(ticked))
                            });
                            // The button goes with the zones it was for.
                            if let Some(token) = taking_off.get_untracked() {
                                focus_soon(scene_radio_id(&token));
                            }
                            taking_off.set(None);
                            switch(off);
                        })
                        on_cancel=Callback::new(move |()| {
                            if let Some(token) = taking_off.get_untracked() {
                                focus_first_soon([take_off_id(&token), scene_radio_id(&token)]);
                            }
                            taking_off.set(None);
                        })
                    />
                </div>
            })}
            <div
                class="divide-y divide-edge-subtle/40 rounded-lg border border-edge-subtle/60 bg-surface-sunken/40"
                class:hidden=move || form_open.with(Option::is_some)
                role=move || if multi_zone.get() { "group" } else { "radiogroup" }
                aria-label="Scene"
                on:keydown=on_keydown
            >
                // Keyed by scene, so a switch updates rows in place and
                // keyboard focus survives it.
                <For
                    each=move || rows.get()
                    key=|row| row.token().to_owned()
                    children=move |row| {
                        let token = StoredValue::new(row.token().to_owned());
                        let row = Memo::new(move |_| {
                            token.with_value(|token| row_of(token)).unwrap_or_default()
                        });
                        let is_on = Memo::new(move |_| row.with(SceneRow::is_on));
                        // Putting Default on reports an empty token, which
                        // the Default row's matches.
                        let is_switching = Memo::new(move |_| {
                            switching.with(|switching| {
                                token.with_value(|token| switching.as_ref() == Some(token))
                            })
                        });
                        let waiting = Memo::new(move |_| switching.get().is_some() && !is_switching.get());
                        let unavailable = Memo::new(move |_| row.with(|row| row.unavailable.is_some()));
                        let dimmed = Memo::new(move |_| waiting.get() || unavailable.get());
                        let is_tab_stop = Memo::new(move |_| {
                            multi_zone.get()
                                || tab_stop.with(|stop| token.with_value(|token| stop.as_ref() == Some(token)))
                        });
                        let busy = Signal::derive(move || switching.get().is_some());
                        view! {
                            <div class="flex items-center">
                                <button
                                    type="button"
                                    role=move || (!multi_zone.get()).then_some("radio")
                                    id=scene_radio_id(&token.get_value())
                                    aria-checked=move || (!multi_zone.get()).then(|| row.with(SceneRow::checked))
                                    aria-pressed=move || multi_zone.get().then(|| row.with(SceneRow::checked))
                                    aria-disabled=move || dimmed.get().then_some("true")
                                    tabindex=move || if is_tab_stop.get() { "0" } else { "-1" }
                                    class="flex min-h-12 min-w-0 flex-1 items-center gap-3 px-3 py-1.5 text-left text-sm \
                                           active:bg-surface-hover/30"
                                    class=("text-fg-primary", move || is_on.get())
                                    class=("text-fg-secondary", move || !is_on.get())
                                    class=("opacity-50", move || dimmed.get())
                                    on:click=move |_| switch(row.with_untracked(SceneRow::choose))
                                >
                                    <span class="flex h-4 w-4 shrink-0 items-center justify-center">
                                        {move || if is_switching.get() {
                                            Some(view! {
                                                <span class="flex animate-spin text-fg-tertiary">
                                                    <Icon icon=LuLoader width="14px" height="14px" />
                                                    <span class="sr-only">"Switching"</span>
                                                </span>
                                            }.into_any())
                                        } else if is_on.get() {
                                            Some(view! {
                                                <span class="flex text-accent">
                                                    <Icon icon=LuCheck width="14px" height="14px" />
                                                </span>
                                            }.into_any())
                                        } else {
                                            None
                                        }}
                                    </span>
                                    <span class="flex min-w-0 flex-1 flex-col">
                                        <span class="flex min-w-0 items-center gap-2">
                                            <span class="truncate">{move || row.with(|row| row.label.clone())}</span>
                                            {move || view! { <ZoneDots row=row.get() /> }}
                                            {move || row.with(|row| row.locked).then(|| view! { <LockGlyph size="13px" /> })}
                                        </span>
                                        {move || row.with(|row| row.note().map(str::to_owned)).map(|words| view! {
                                            <span class="line-clamp-2 text-xs leading-tight text-fg-tertiary">{words}</span>
                                        })}
                                    </span>
                                </button>
                                <span class="flex shrink-0 items-center pr-1 empty:hidden">
                                    {move || view! {
                                        <ThisZoneButton
                                            row=row.get()
                                            disabled=busy
                                            on_choose=Callback::new(move |()| {
                                                switch(row.with_untracked(SceneRow::choose_this_zone));
                                            })
                                        />
                                        <TakeOffButton
                                            row=row.get()
                                            disabled=busy
                                            id=take_off_id(&token.get_value())
                                            on_choose=Callback::new(move |()| row.with_untracked(take_off))
                                        />
                                    }}
                                </span>
                            </div>
                        }
                    }
                />
            </div>
        </section>
    }
}
