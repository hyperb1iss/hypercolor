//! Fixed navigation sidebar — nav + now-playing section with player controls.
//! The Now Playing panel renders a live canvas thumbnail of the running effect
//! and extracts a color palette for ambient glow styling.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_icons::Icon;
use leptos_router::components::A;
use leptos_router::hooks::use_location;

use crate::api;
use crate::app::{EffectsContext, WsContext};
use crate::components::canvas_preview::CanvasPreview;
use crate::components::now_playing::{NowPlaying, use_now_playing};
use crate::components::zone_now_playing::SidebarZoneSelector;
use crate::config_state::ConfigContext;
use crate::extensions::SidebarExtensionWidgets;
use crate::icons::*;
use crate::nav::{NavExtensionItems, nav_model};
use crate::route_ui::NowPlayingCanvasMode;
use crate::tauri_bridge;
use crate::viewport::is_phone_layout;
use hypercolor_leptos_ext::events::Input;

const SPONSOR_URL: &str = "https://github.com/sponsors/hyperb1iss";

// ── Sidebar Component ──────────────────────────────────────────────────────

/// Navigation sidebar with manual toggle.
#[component]
pub fn Sidebar() -> impl IntoView {
    let (collapsed, set_collapsed) = signal(false);

    let location = use_location();
    let fx = expect_context::<EffectsContext>();
    // Extension-contributed nav items and footer widgets (both empty in the
    // standalone OSS app).
    let extension_nav = use_context::<NavExtensionItems>().unwrap_or_default();
    let extension_widgets = use_context::<SidebarExtensionWidgets>().unwrap_or_default();
    // Footer widgets share the bottom bar with the collapse control, so the
    // toggle shrinks to a square when a widget is holding the row.
    let has_footer_widgets = !extension_widgets.0.is_empty();
    let chrome_flags = use_context::<crate::extensions::UiChromeFlags>();
    let sponsor_visible = move || chrome_flags.is_none_or(|flags| flags.sponsor_link_visible.get());
    let zones_ctx = expect_context::<crate::zones::ZonesContext>();

    // The player state is shared with the phone now-playing strip, so the
    // two shells steer the same zone and never race brightness writes.
    let now_playing = use_now_playing();
    let NowPlaying {
        has_active,
        canvas_mode,
        primary_rgb,
        secondary_rgb,
        tertiary_rgb,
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
            class="hidden md:flex flex-col h-full bg-surface-raised border-r border-edge-subtle shrink-0 transition-[width] duration-250 ease-out relative"
            class:w-56=move || !collapsed.get()
            class:w-14=move || collapsed.get()
        >
            // Logo — canonical mark, static. The glow layer behind it drifts
            // through brand hues; the mark itself doesn't move.
            <div
                class="w-full border-b border-edge-subtle transition-[height] duration-300"
                class:h-14=move || collapsed.get()
                class:h-32=move || !collapsed.get()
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
                        class="h-24 w-auto select-none object-contain logo-mark-image"
                        draggable="false"
                    />
                </div>
            </div>

            // Nav items (§5.1).
            <div class="flex-1 py-3 space-y-0.5 px-2">
                {move || nav_model(&extension_nav.0).into_iter().filter(|item| !item.mobile_only).map(|item| {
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
                            attr:class=move || {
                                let base = "flex items-center h-10 px-3 rounded-lg nav-item-hover group relative";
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
                class="flex items-center mx-2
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
                    class="text-[11px] whitespace-nowrap"
                    style:display=move || if collapsed.get() { "none" } else { "inline" }
                >"Sponsor the project"</span>
            </a>

            // Now Playing — live thumbnail + palette-styled panel
            //
            // IMPORTANT: The outer closure ONLY reads has_active + collapsed so that
            // palette/name/category updates don't rebuild the DOM (which would destroy
            // the canvas element and cause flicker). All dynamic values use fine-grained
            // reactive style:/class: bindings or inner {move || ...} text nodes.
            {move || {
                if !has_active.get() || collapsed.get() {
                    return None;
                }
                Some(view! {
                    <div
                        class="shrink-0 border-t border-edge-subtle py-2 space-y-2 animate-enter-fade"
                        style:--np-primary=move || primary_rgb.get()
                        style:--np-secondary=move || secondary_rgb.get()
                        style:--np-tertiary=move || tertiary_rgb.get()
                        style:box-shadow="inset 3px 0 0 rgb(var(--np-primary)), \
                                          inset 4px 0 12px rgba(var(--np-primary), 0.15), \
                                          inset 0 -1px 20px rgba(var(--np-secondary), 0.06)"
                        style:background="linear-gradient(180deg, \
                                          rgba(var(--np-primary), 0.04) 0%, \
                                          rgba(var(--np-secondary), 0.03) 60%, \
                                          transparent 100%)"
                    >
                        // Header — the effect itself titles the widget: alive
                        // dot, name, category, audio toggle in one row. A
                        // multi-zone scene has no singular effect, so the
                        // header yields to the zone selector.
                        {move || (!zones_ctx.multi_zone.get()).then(|| view! {
                            <div class="px-3 flex items-center gap-2 min-w-0">
                                <div
                                    class=move || if fx.is_playing.get() {
                                        "w-2 h-2 rounded-full dot-alive shrink-0"
                                    } else {
                                        "w-2 h-2 rounded-full shrink-0 opacity-50"
                                    }
                                    style:background="rgb(var(--np-primary))"
                                    style:box-shadow=move || if fx.is_playing.get() {
                                        "0 0 8px rgba(var(--np-primary), 0.7)".to_string()
                                    } else {
                                        String::new()
                                    }
                                />
                                <div class="flex-1 min-w-0 truncate text-[11px] font-medium text-fg-primary leading-tight">
                                    {move || fx.active_effect_name.get().unwrap_or_default()}
                                </div>
                                <div
                                    class="shrink-0 text-[10px] capitalize"
                                    style:color="rgba(var(--np-secondary), 0.85)"
                                >
                                    {move || fx.active_effect_category.get()}
                                </div>
                                <SidebarAudioToggle />
                            </div>
                        })}

                        // Live canvas thumbnail — only on pages without their own preview
                        {move || {
                            (canvas_mode.get() == NowPlayingCanvasMode::Preview && !phone.get()).then(|| view! {
                                <div class="px-3 animate-enter-fade">
                                    <div
                                        class="relative rounded-lg overflow-hidden bg-black/40"
                                        style:box-shadow="0 4px 20px rgba(var(--np-primary), 0.25), \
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
                                </div>
                            })
                        }}

                        // The zone selector keeps the player compact as the scene grows.
                        {move || zones_ctx.multi_zone.get().then(|| view! { <SidebarZoneSelector /> })}

                        // Player controls
                        <div class="px-3 flex items-center justify-between">
                            <button
                                class="p-1.5 rounded-lg text-fg-tertiary hover:text-fg-primary hover:bg-surface-hover/40 player-btn"
                                title="Previous effect"
                                aria-label="Previous effect"
                                on:click=move |_| now_playing.step(-1)
                            >
                                <Icon icon=LuSkipBack width="16px" height="16px" />
                            </button>
                            {move || if !output_paused.get() {
                                view! {
                                    <button
                                        class="p-1.5 rounded-lg text-cyan hover:text-cyan hover:bg-cyan/[0.08] player-btn"
                                        title="Pause all output"
                                        aria-label="Pause all output"
                                        on:click=move |_| fx.stop_effect()
                                    >
                                        <Icon icon=LuPause width="16px" height="16px" />
                                    </button>
                                }.into_any()
                            } else {
                                view! {
                                    <button
                                        class="p-1.5 rounded-lg text-cyan/40 hover:text-cyan hover:bg-cyan/[0.06] player-btn"
                                        title="Resume all output"
                                        aria-label="Resume all output"
                                        on:click=move |_| fx.resume_effect()
                                    >
                                        <Icon icon=LuPlay width="16px" height="16px" />
                                    </button>
                                }.into_any()
                            }}
                            <button
                                class="p-1.5 rounded-lg text-fg-tertiary hover:text-fg-primary hover:bg-surface-hover/40 player-btn"
                                title="Next effect"
                                aria-label="Next effect"
                                on:click=move |_| now_playing.step(1)
                            >
                                <Icon icon=LuSkipForward width="16px" height="16px" />
                            </button>
                            <button
                                class="p-1.5 rounded-lg text-fg-tertiary hover:text-fg-primary hover:bg-surface-hover/40 player-btn"
                                title="Random effect"
                                aria-label="Random effect"
                                on:click=move |_| now_playing.shuffle()
                            >
                                <Icon icon=LuShuffle width="16px" height="16px" />
                            </button>
                        </div>

                        // Global brightness. Beside a zone's own slider it
                        // says it is the whole rig's.
                        <div
                            class="px-4 flex items-center gap-2"
                            title=move || zones_ctx.multi_zone.get().then_some("Brightness of the whole rig, every zone")
                        >
                            {move || zones_ctx.multi_zone.get().then(|| view! {
                                <span
                                    class="w-5 shrink-0 text-center text-[10px] font-medium tracking-[0.02em] text-fg-tertiary"
                                    aria-hidden="true"
                                >
                                    "All"
                                </span>
                            })}
                            <input
                                type="range"
                                min="0"
                                max="100"
                                step="1"
                                aria-label=move || if zones_ctx.multi_zone.get() {
                                    "Global brightness, every zone"
                                } else {
                                    "Global brightness"
                                }
                                class="min-w-0 flex-1 h-1 rounded-full appearance-none cursor-pointer"
                                style:accent-color="rgb(var(--np-primary))"
                                style:background="rgba(139, 133, 160, 0.15)"
                                prop:value=move || global_brightness.get().to_string()
                                on:input=move |ev| {
                                    if let Some(brightness) = Input::from_event(ev).value::<u8>() {
                                        now_playing.set_brightness(brightness);
                                    }
                                }
                            />
                            <span class="shrink-0 text-fg-primary font-medium tabular-nums w-9 text-right text-[11px]">
                                {move || format!("{}%", global_brightness.get())}
                            </span>
                        </div>
                    </div>
                })
            }}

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
                    class="flex items-center justify-center h-8 rounded-lg text-fg-tertiary hover:text-fg-secondary
                           hover:bg-surface-hover/30 btn-press shrink-0"
                    class:w-8=move || !collapsed.get() && has_footer_widgets
                    class:w-full=move || collapsed.get() || !has_footer_widgets
                    on:click=move |_| set_collapsed.update(|v| *v = !*v)
                    title=move || if collapsed.get() { "Expand sidebar" } else { "Collapse sidebar" }
                    aria-label=move || if collapsed.get() { "Expand sidebar" } else { "Collapse sidebar" }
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

// The nav set + `Ctrl/Cmd+<digit>` shortcut map now live in `crate::nav`
// (`nav_model`/`nav_shortcut_path`), so the sidebar and the shell shortcut
// handler share one source of truth and extension-contributed items land in
// both consistently.

// ── Sidebar Audio Toggle ───────────────────────────────────────────────────

/// Tiny icon button in the Now Playing header row.
///
/// - Audio on: waveform icon, glows coral (purple pulse on beat). Click to disable.
/// - Audio off + audio-reactive effect: muted icon, dim. Click to enable.
/// - Audio off + non-reactive: hidden entirely.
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

    // Quantized glow tier for the audio-on state. The memo dedupes the
    // ~10 Hz audio stream down to actual tier changes, so the static
    // button DOM below only re-patches its style string when the tier
    // flips — never per audio tick.
    let audio_glow = Memo::new(move |_| {
        let al = ws.audio_level.get();
        if al.beat {
            ("rgb(225, 53, 255)", "0 0 6px rgba(225, 53, 255, 0.5)")
        } else if al.level > 0.01 {
            ("rgba(255, 106, 193, 0.7)", "none")
        } else {
            ("rgba(255, 106, 193, 0.4)", "none")
        }
    });

    const TOUCH_CLASS: &str =
        "flex h-11 w-11 shrink-0 items-center justify-center rounded-lg btn-press";
    let glyph = if touch { "18px" } else { "13px" };

    view! {
        {move || {
            let audio_on = config_ctx.audio_enabled.get();
            let is_reactive = active_is_audio_reactive.get();

            if audio_on {
                Some(view! {
                    <button
                        class=if touch { TOUCH_CLASS } else { "shrink-0 p-1 rounded" }
                        style=move || {
                            let (color, shadow) = audio_glow.get();
                            format!("color: {color}; filter: drop-shadow({shadow})")
                        }
                        title="Disable audio"
                        aria-label="Disable audio"
                        on:click=toggle_audio
                    >
                        <Icon icon=LuAudioLines width=glyph height=glyph />
                    </button>
                }.into_any())
            } else if is_reactive {
                Some(view! {
                    <button
                        class=if touch {
                            "flex h-11 w-11 shrink-0 items-center justify-center rounded-lg text-fg-tertiary/60 btn-press"
                        } else {
                            "shrink-0 p-1 rounded text-fg-tertiary/30 hover:text-coral/70 transition-colors"
                        }
                        title="Enable audio"
                        aria-label="Enable audio"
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
