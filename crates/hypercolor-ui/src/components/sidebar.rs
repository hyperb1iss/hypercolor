//! Fixed navigation sidebar: the logo, search, page links, and a player.
//!
//! The sidebar is either full or an icon rail. The rail is the default in a
//! narrow window, where the full sidebar would take a third of the page,
//! and each width band remembers its own choice (see [`RailChoice`]).
//!
//! The player holds what belongs to the whole rig (pause, audio, and
//! brightness) with the selected zone's level above it. On a page without
//! a preview of its own it also shows the light, names it, and steps
//! through the effects.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_icons::Icon;
use leptos_router::components::A;
use leptos_router::hooks::use_location;

use crate::api;
use crate::app::{EffectsContext, WsContext};
use crate::components::canvas_preview::CanvasPreview;
use crate::components::now_playing::{NowPlaying, use_now_playing};
use crate::components::zone_now_playing::{
    LEVEL_BUTTON_CLASS, LEVEL_SLIDER_CLASS, LevelRow, SidebarZoneLevel, with_scene,
};
use crate::config_state::ConfigContext;
use crate::extensions::SidebarExtensionWidgets;
use crate::icons::*;
use crate::nav::{NavExtensionItems, nav_model};
use crate::route_ui::NowPlayingCanvasMode;
use crate::storage;
use crate::tauri_bridge;
use crate::viewport::{is_narrow_layout, is_phone_layout, is_short_layout};
use crate::zones::ZonesContext;
use hypercolor_leptos_ext::events::Input;

const SPONSOR_URL: &str = "https://github.com/sponsors/hyperb1iss";

// ── Rail or full ───────────────────────────────────────────────────────────

const WIDE_RAIL_KEY: &str = "hc-sidebar-rail";
const NARROW_RAIL_KEY: &str = "hc-sidebar-rail-narrow";

/// Whether the sidebar is an icon rail, per width band. A narrow window
/// starts on the rail and a wide one on the full sidebar; a choice made in
/// one band is kept there and never changes the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RailChoice {
    wide: Option<bool>,
    narrow: Option<bool>,
}

impl RailChoice {
    /// The choices this browser remembers.
    #[must_use]
    pub fn load() -> Self {
        Self {
            wide: storage::get_parsed(WIDE_RAIL_KEY),
            narrow: storage::get_parsed(NARROW_RAIL_KEY),
        }
    }

    /// Whether the sidebar is a rail in this width band.
    #[must_use]
    pub fn is_rail(self, narrow: bool) -> bool {
        if narrow {
            self.narrow.unwrap_or(true)
        } else {
            self.wide.unwrap_or(false)
        }
    }

    /// Switch between rail and full in this width band, and remember it.
    pub fn toggle(&mut self, narrow: bool) {
        let rail = !self.is_rail(narrow);
        let (choice, key) = if narrow {
            (&mut self.narrow, NARROW_RAIL_KEY)
        } else {
            (&mut self.wide, WIDE_RAIL_KEY)
        };
        *choice = Some(rail);
        storage::set(key, &rail.to_string());
    }
}

// ── Sidebar Component ──────────────────────────────────────────────────────

/// Navigation sidebar. `on_search` opens the command palette.
#[component]
pub fn Sidebar(#[prop(into)] on_search: Callback<()>) -> impl IntoView {
    let narrow = is_narrow_layout();
    let rail_choice = RwSignal::new(RailChoice::load());
    let collapsed = Memo::new(move |_| rail_choice.get().is_rail(narrow.get()));

    // The rail has no thumbnail or name, so it steps through effects only
    // where the page itself offers no way to.
    let canvas_mode = use_now_playing().canvas_mode;
    let rail_steps = Memo::new(move |_| canvas_mode.get() == NowPlayingCanvasMode::Preview);

    let location = use_location();
    // Extension-contributed nav items and footer widgets (both empty in the
    // standalone OSS app).
    let extension_nav = use_context::<NavExtensionItems>().unwrap_or_default();
    let extension_widgets = use_context::<SidebarExtensionWidgets>().unwrap_or_default();
    // Footer widgets share the bottom bar with the collapse control, so the
    // toggle shrinks to a square when a widget is holding the row.
    let has_footer_widgets = !extension_widgets.0.is_empty();
    let chrome_flags = use_context::<crate::extensions::UiChromeFlags>();
    let sponsor_visible = move || chrome_flags.is_none_or(|flags| flags.sponsor_link_visible.get());
    let has_active = use_now_playing().has_active;

    let open_sponsor = move |ev: leptos::ev::MouseEvent| {
        if !tauri_bridge::is_tauri_available() {
            return;
        }

        ev.prevent_default();
        spawn_local(async move {
            if let Err(error) = tauri_bridge::open_external_url(SPONSOR_URL).await {
                log::warn!("Sponsor link native open failed: {error}");
            }
        });
    };

    view! {
        <nav
            class="hidden md:flex flex-col h-full bg-surface-raised border-r border-edge-subtle shrink-0 transition-[width] duration-200 ease-out relative"
            class:w-56=move || !collapsed.get()
            class:w-14=move || collapsed.get()
            aria-label="Primary"
        >
            // Logo — canonical mark, static. The glow layer behind it drifts
            // through brand hues; the mark itself doesn't move. A short
            // window takes the smaller lockup, so the page links keep their
            // room.
            <div
                class="w-full shrink-0 border-b border-edge-subtle transition-[height] duration-200"
                class:h-14=move || collapsed.get()
                class=("h-32", move || !collapsed.get())
                class=("[@media(height<52rem)]:h-20", move || !collapsed.get())
                class=("[@media(height<48rem)]:h-14!", move || !collapsed.get())
            >
                // Collapsed: static 32px trinity.
                <div
                    class="items-center justify-center h-full logo-container"
                    style:display=move || if collapsed.get() { "flex" } else { "none" }
                >
                    <img
                        src=crate::route_ui::asset_href("/assets/brand/mark-color.png")
                        alt="Hypercolor"
                        class="w-8 h-8 select-none logo-mark-image"
                        draggable="false"
                    />
                </div>

                // Expanded: full vertical lockup with chill aura behind.
                <div
                    class="flex-col items-center justify-center h-full px-3 overflow-hidden logo-container"
                    style:display=move || if collapsed.get() { "none" } else { "flex" }
                >
                    <div class="logo-bg logo-bg-mark" />
                    <img
                        src=crate::route_ui::asset_href("/assets/brand/lockup-vertical-color.png")
                        alt="Hypercolor"
                        class="h-24 w-auto select-none object-contain logo-mark-image [@media(height<52rem)]:h-16 [@media(height<48rem)]:h-11!"
                        draggable="false"
                    />
                </div>
            </div>

            <div class="shrink-0 px-2 pt-3">
                <button
                    type="button"
                    class="flex h-9 w-full items-center rounded-lg border border-edge-subtle px-3 \
                           text-fg-tertiary transition-colors hover:border-edge-default \
                           hover:bg-surface-hover/30 hover:text-fg-primary"
                    title="Search effects, scenes, and pages (Ctrl K)"
                    aria-label="Search"
                    aria-haspopup="dialog"
                    aria-keyshortcuts="Control+K Meta+K"
                    on:click=move |_| on_search.run(())
                >
                    <span class="flex h-[18px] w-[18px] shrink-0 items-center justify-center">
                        <Icon icon=LuSearch width="16px" height="16px" />
                    </span>
                    <span
                        class="ml-3 min-w-0 flex-1 items-center justify-between gap-2 text-left text-sm"
                        style:display=move || if collapsed.get() { "none" } else { "flex" }
                    >
                        "Search"
                        <kbd class="shrink-0 rounded border border-edge-subtle px-1.5 py-0.5 font-mono text-micro">
                            "Ctrl K"
                        </kbd>
                    </span>
                </button>
            </div>

            // Nav items (§5.1).
            <div class="flex-1 min-h-0 overflow-x-hidden overflow-y-auto py-3 [@media(height<48rem)]:py-1.5 space-y-0.5 px-2">
                {move || nav_model(&extension_nav.0).into_iter().map(|item| {
                    let is_active = {
                        let path = item.path;
                        Memo::new(move |_| {
                            let current = location.pathname.get();
                            crate::route_ui::route_is_active(&current, path)
                        })
                    };

                    let link = view! {
                        <A
                            href=crate::route_ui::route_href(item.path)
                            attr:title=move || collapsed.get().then_some(item.label)
                            attr:class=move || {
                                // The rail has no footer widgets, so it links to
                                // the pages they lead to.
                                if item.mobile_only && !collapsed.get() {
                                    return "hidden".to_owned();
                                }
                                let base = "flex items-center h-10 [@media(height<52rem)]:h-9 [@media(height<48rem)]:h-8! px-3 rounded-lg nav-item-hover group relative";
                                if is_active.get() {
                                    format!("{base} text-fg-primary")
                                } else {
                                    format!("{base} text-fg-tertiary hover:text-fg-primary hover:bg-surface-hover/30")
                                }
                            }
                        >
                            // Active indicator bar
                            <div
                                class="absolute left-0 top-1/2 -translate-y-1/2 w-[3px] h-5 rounded-r-full bg-accent transition-opacity duration-200"
                                class:opacity-0=move || !is_active.get()
                                class:opacity-100=move || is_active.get()
                                style:box-shadow=move || if is_active.get() { "0 0 8px rgba(225, 53, 255, 0.5)" } else { "none" }
                            />
                            <span
                                class="w-[18px] h-[18px] flex items-center justify-center shrink-0"
                                class:text-accent=move || is_active.get()
                            >
                                <Icon icon=item.icon width="18px" height="18px" />
                            </span>
                            <span
                                class="ml-3 text-sm whitespace-nowrap overflow-hidden transition-[opacity,width] duration-200"
                                class:opacity-0=move || collapsed.get()
                                class:opacity-100=move || !collapsed.get()
                                class:w-0=move || collapsed.get()
                            >
                                {item.label}
                            </span>
                        </A>
                    };

                    if item.divider_before {
                        view! {
                            <div class="h-px bg-edge-subtle/30 my-2 mx-1" />
                            {link}
                        }.into_any()
                    } else {
                        link.into_any()
                    }
                }).collect_view()}
            </div>

            // Sponsor link — above Now Playing, accent-styled. Hidden when
            // an embedder's chrome flags say so (a signed-in Hypercolor+
            // user is already supporting the project).
            <a
                class:hidden=move || !sponsor_visible()
                href=SPONSOR_URL
                target="_blank"
                rel="noopener"
                on:click=open_sponsor
                class="flex shrink-0 items-center mx-2 rounded-lg
                       text-fg-tertiary hover:text-fg-primary
                       transition-colors duration-200"
                class:justify-center=move || collapsed.get()
                class:gap-2=move || !collapsed.get()
                class:px-3=move || !collapsed.get()
                class:py-2=move || !collapsed.get()
                class:p-2=move || collapsed.get()
                title="Support Hypercolor development"
            >
                <span class="text-accent text-sm font-bold">{"\u{2665}"}</span>
                <span
                    class="text-caption whitespace-nowrap"
                    style:display=move || if collapsed.get() { "none" } else { "inline" }
                >"Sponsor the project"</span>
            </a>

            // The closure reads only whether anything plays and the rail, so
            // a palette or name change never rebuilds the live thumbnail.
            {move || has_active.get().then(|| if collapsed.get() {
                view! {
                    <div class="flex shrink-0 flex-col items-center gap-1 border-t border-edge-subtle py-2">
                        <Show when=move || rail_steps.get()>
                            <StepButtons class=format!(
                                "{LEVEL_BUTTON_CLASS} text-fg-tertiary hover:text-fg-primary"
                            ) />
                        </Show>
                        <OutputToggle />
                    </div>
                }.into_any()
            } else {
                view! { <SidebarPlayer /> }.into_any()
            })}

            // Bottom bar — extension footer widgets (expanded only; the
            // 56px rail has no room) inline with the collapse toggle, so
            // account chrome and the toggle share one row instead of
            // spending a sidebar line each.
            <div class="shrink-0 border-t border-edge-subtle px-2 py-2 flex items-center gap-1">
                {
                    let extension_widgets = extension_widgets.clone();
                    move || {
                        (!collapsed.get() && has_footer_widgets).then(|| {
                            extension_widgets
                                .0
                                .iter()
                                .map(|widget| (widget.view)())
                                .collect_view()
                        })
                    }
                }
                <button
                    type="button"
                    class="flex items-center justify-center h-8 rounded-lg text-fg-tertiary hover:text-fg-secondary
                           hover:bg-surface-hover/30 btn-press shrink-0"
                    class:w-8=move || !collapsed.get() && has_footer_widgets
                    class:w-full=move || collapsed.get() || !has_footer_widgets
                    on:click=move |_| rail_choice.update(|choice| choice.toggle(narrow.get_untracked()))
                    title=move || if collapsed.get() { "Expand sidebar" } else { "Collapse sidebar" }
                    aria-label=move || if collapsed.get() { "Expand sidebar" } else { "Collapse sidebar" }
                    aria-expanded=move || (!collapsed.get()).to_string()
                >
                    <span
                        class="w-4 h-4 flex items-center justify-center transition-transform duration-200"
                        class:rotate-180=move || collapsed.get()
                    >
                        <Icon icon=LuChevronLeft width="16px" height="16px" />
                    </span>
                </button>
            </div>
        </nav>
    }
}

// ── Player ─────────────────────────────────────────────────────────────────

/// Pause or resume every zone. Neutral while output runs, and filled while
/// it is paused, when resuming is the one thing left to do.
#[component]
fn OutputToggle() -> impl IntoView {
    let now_playing = use_now_playing();
    let paused = now_playing.output_paused;
    let label = move || {
        if paused.get() {
            "Resume all output"
        } else {
            "Pause all output"
        }
    };
    view! {
        <button
            type="button"
            class=move || if paused.get() {
                "relative touch-hit flex h-7 w-7 shrink-0 items-center justify-center rounded-full \
                 player-btn bg-accent text-white"
            } else {
                "relative touch-hit flex h-7 w-7 shrink-0 items-center justify-center rounded-full \
                 player-btn text-fg-secondary hover:bg-surface-hover hover:text-fg-primary"
            }
            title=label
            aria-label=label
            on:click=move |_| now_playing.toggle_output()
        >
            {move || {
                let icon = if paused.get() { LuPlay } else { LuPause };
                view! { <Icon icon=icon width="14px" height="14px" /> }
            }}
        </button>
    }
}

/// The player at the foot of the full sidebar.
#[component]
fn SidebarPlayer() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let zones = expect_context::<ZonesContext>();
    let now_playing = use_now_playing();
    let NowPlaying {
        canvas_mode,
        shown_zone_effect,
        primary_rgb,
        secondary_rgb,
        output_paused,
        canvas_frame,
        preview_fps,
        preview_target_fps,
        global_brightness,
        ..
    } = now_playing;
    // Phones never show the sidebar; its live thumbnail must not keep a
    // preview stream running behind `hidden`.
    let phone = is_phone_layout();
    let short = is_short_layout();
    let multi_zone = zones.multi_zone;
    // A page with its own preview already shows the light, names it, and
    // offers the zone tabs.
    let stands_in = Memo::new(move |_| canvas_mode.get() == NowPlayingCanvasMode::Preview);

    let title = Memo::new(move |_| {
        if !multi_zone.get() {
            return fx.active_effect_name.get().unwrap_or_default();
        }
        shown_zone_effect
            .with(|state| {
                let state = state.as_ref()?;
                let scene = zones.other_scene(&state.zone.id);
                Some(with_scene(state.stack_label()?, scene.as_deref()))
            })
            .unwrap_or_else(|| "No effect".to_owned())
    });
    let rig_name = move || match (multi_zone.get(), output_paused.get()) {
        (true, false) => "All zones",
        (true, true) => "All zones paused",
        (false, false) => "Brightness",
        (false, true) => "Paused",
    };

    let rig_label = view! {
        <span class="flex min-w-0 items-center gap-1">
            <span class="truncate pr-0.5 font-medium text-fg-primary">{rig_name}</span>
            <SidebarAudioToggle />
        </span>
    }
    .into_any();
    let rig_slider = view! {
        <input
            type="range"
            min="0"
            max="100"
            step="1"
            aria-label=move || if multi_zone.get() {
                "Global brightness, every zone"
            } else {
                "Global brightness"
            }
            title=move || multi_zone.get().then_some("Brightness of every zone together")
            class=LEVEL_SLIDER_CLASS
            prop:value=move || global_brightness.get().to_string()
            on:input=move |ev| {
                if let Some(brightness) = Input::from_event(ev).value::<u8>() {
                    now_playing.set_brightness(brightness);
                }
            }
        />
    }
    .into_any();

    view! {
        <section
            class="shrink-0 space-y-2.5 border-t border-edge-subtle px-3 py-3 animate-enter-fade"
            aria-label="Now playing"
            style:--np-primary=move || primary_rgb.get()
            style:--np-secondary=move || secondary_rgb.get()
            style:background="linear-gradient(180deg, \
                              rgba(var(--np-primary), 0.05) 0%, \
                              rgba(var(--np-secondary), 0.03) 60%, \
                              transparent 100%)"
        >
            // A tall window gives the light the sidebar's full width. A
            // shorter one sets it beside its name, and the shortest drops
            // it, so the page links above keep their room.
            <Show when=move || stands_in.get()>
                <div class="flex flex-col gap-2 [@media(height<60rem)]:flex-row [@media(height<60rem)]:items-center">
                    {move || (!phone.get() && !short.get()).then(|| view! {
                        <div class="w-full shrink-0 overflow-hidden rounded-lg bg-black \
                                    [@media(height<60rem)]:w-24">
                            <CanvasPreview
                                frame=canvas_frame
                                fps=preview_fps
                                fps_target=preview_target_fps
                                max_width="100%".to_string()
                                main_canvas=true
                            />
                        </div>
                    })}
                    <div class="flex min-w-0 flex-1 flex-wrap items-center justify-between gap-x-1 gap-y-1.5">
                        <span
                            class="min-w-[5rem] flex-1 truncate text-xs font-medium text-fg-primary"
                            title=move || title.get()
                        >
                            {move || title.get()}
                        </span>
                        <span class="flex shrink-0 items-center gap-1">
                            <StepButtons class=format!(
                                "{LEVEL_BUTTON_CLASS} text-fg-tertiary hover:text-fg-primary"
                            ) />
                        </span>
                    </div>
                </div>
            </Show>
            <Show when=move || multi_zone.get()>
                <SidebarZoneLevel pick=stands_in />
            </Show>
            <LevelRow
                button=view! { <OutputToggle /> }.into_any()
                name=rig_label
                percent=global_brightness
                off=output_paused
                slider=rig_slider
            />
        </section>
    }
}

/// Previous, next, and random effect, for the zone the page is showing.
/// The host's `class` sizes and colors the buttons for what they sit on.
#[component]
pub(crate) fn StepButtons(#[prop(into)] class: String) -> impl IntoView {
    let now_playing = use_now_playing();
    view! {
        <button
            type="button"
            class=class.clone()
            title="Previous effect"
            aria-label="Previous effect"
            on:click=move |_| now_playing.step(-1)
        >
            <Icon icon=LuSkipBack width="14px" height="14px" />
        </button>
        <button
            type="button"
            class=class.clone()
            title="Next effect"
            aria-label="Next effect"
            on:click=move |_| now_playing.step(1)
        >
            <Icon icon=LuSkipForward width="14px" height="14px" />
        </button>
        <button
            type="button"
            class=class
            title="Random effect"
            aria-label="Random effect"
            on:click=move |_| now_playing.shuffle()
        >
            <Icon icon=LuShuffle width="14px" height="14px" />
        </button>
    }
}

// ── Sidebar Audio Toggle ───────────────────────────────────────────────────

/// What the audio button is called: what a click does, or, where only the
/// installation can change audio, how it is set.
#[must_use]
pub const fn audio_toggle_label(audio_on: bool, at_installation: bool) -> &'static str {
    match (audio_on, at_installation) {
        (true, false) => "Disable audio",
        (false, false) => "Enable audio",
        (true, true) => "Audio is on. Change this on the installation itself.",
        (false, true) => "Audio is off. Change this on the installation itself.",
    }
}

/// Tiny icon button beside the rig's level.
///
/// - Audio on: waveform icon, accent on each beat. Click to disable.
/// - Audio off + audio-reactive effect: muted icon, dim. Click to enable.
/// - Audio off + non-reactive: hidden entirely.
/// - Where only the installation can change audio, the icon still says
///   whether it is on and the button is disabled.
///
/// `touch` sizes it for a finger (the phone now-playing sheet): a 44px
/// target with a larger glyph. The sidebar keeps the compact default.
#[component]
pub(crate) fn SidebarAudioToggle(#[prop(default = false)] touch: bool) -> impl IntoView {
    let ws = expect_context::<WsContext>();
    let fx = expect_context::<EffectsContext>();
    let config_ctx = expect_context::<ConfigContext>();

    let active_is_audio_reactive = Memo::new(move |_| {
        let Some(active_id) = fx.active_effect_id.get() else {
            return false;
        };
        fx.effects_index.with(|effects| {
            effects
                .iter()
                .any(|entry| entry.effect.id == active_id && entry.effect.audio_reactive)
        })
    });

    let lock = crate::config_state::config_write_lock("audio.enabled");
    let at_installation =
        Memo::new(move |_| lock.get() == Some(crate::config_state::ConfigLock::Installation));
    let label = move |audio_on: bool| audio_toggle_label(audio_on, at_installation.get());

    let toggle_audio = move |ev: leptos::ev::MouseEvent| {
        ev.stop_propagation();
        let new_state = !config_ctx.audio_enabled.get();
        config_ctx.set_config.update(|config| {
            if let Some(current) = config {
                current.audio.enabled = new_state;
            }
        });
        leptos::task::spawn_local(async move {
            if let Err(error) =
                api::set_config_value("audio.enabled", &serde_json::json!(new_state)).await
            {
                crate::config_state::report_config_write_failure(
                    "audio.enabled",
                    crate::config_state::ConfigWrite::Change,
                    &error,
                );
                config_ctx.refresh.run(());
            }
        });
    };

    // The glyph lights up on a beat. The memo dedupes the ~10 Hz audio
    // stream down to beats starting and ending, so the static button below
    // re-patches one class only then, never per audio tick.
    let on_beat = Memo::new(move |_| ws.audio_level.with(|audio| audio.beat));

    const TOUCH_CLASS: &str = "flex h-11 w-11 shrink-0 items-center justify-center rounded-lg btn-press disabled:opacity-60";
    const COMPACT_CLASS: &str =
        "relative touch-hit shrink-0 rounded p-1 disabled:cursor-not-allowed disabled:opacity-60";
    let glyph = if touch { "18px" } else { "13px" };

    view! {
        {move || {
            let audio_on = config_ctx.audio_enabled.get();
            let is_reactive = active_is_audio_reactive.get();

            if audio_on {
                Some(view! {
                    <button
                        class=if touch { TOUCH_CLASS } else { COMPACT_CLASS }
                        class=("text-accent", move || on_beat.get())
                        class=("text-fg-secondary", move || !on_beat.get())
                        title=move || label(true)
                        aria-label=move || label(true)
                        disabled=move || at_installation.get()
                        on:click=toggle_audio
                    >
                        <Icon icon=LuAudioLines width=glyph height=glyph />
                    </button>
                }.into_any())
            } else if is_reactive {
                Some(view! {
                    <button
                        class=if touch {
                            "flex h-11 w-11 shrink-0 items-center justify-center rounded-lg text-fg-tertiary btn-press disabled:opacity-60"
                        } else {
                            "relative touch-hit shrink-0 rounded p-1 text-fg-tertiary enabled:hover:text-fg-primary transition-colors disabled:cursor-not-allowed disabled:opacity-60"
                        }
                        title=move || label(false)
                        aria-label=move || label(false)
                        disabled=move || at_installation.get()
                        on:click=toggle_audio
                    >
                        <Icon icon=LuVolumeX width=glyph height=glyph />
                    </button>
                }.into_any())
            } else {
                None
            }
        }}
    }
}
