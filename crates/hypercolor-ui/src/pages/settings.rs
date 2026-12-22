//! Settings page: every setting on one scrolling page, with a jump list, a
//! search, and live editing.

use std::collections::{BTreeMap, BTreeSet};

use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::hooks::use_query_map;
use leptos_use_intersection_observer::{
    UseIntersectionObserverOptions, use_intersection_observer_with_options,
};
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::empty_state::EmptyState;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::page_search_bar::PageSearchBar;
use crate::components::settings_controls::{
    CaptureLockNotice, SETTINGS_BUTTON, SettingBlock, SettingsSearch, SettingsSection,
};
use crate::components::settings_sections::*;
use crate::components::silk_select::SilkSelect;
use crate::config_state::{
    ConfigApplyTracker, ConfigContext, ConfigWrite, apply_config_key, config_key_value,
    config_setting_label, report_config_write_failure,
};
use crate::extensions::SettingsExtensionSections;
use crate::icons::*;
use crate::settings_audio_devices::{
    AudioDeviceChoice, AudioDeviceLoadState, resolve_audio_device_dropdown,
};
use hypercolor_leptos_ext::events::{document as browser_document, scroll_into_view_start};

/// One stop in the jump list.
#[derive(Clone, Copy)]
struct SectionEntry {
    /// The section's element is `section-{id}`, and `?focus={id}` opens it.
    id: &'static str,
    label: &'static str,
    icon: icondata_core::Icon,
}

/// Every built-in section, in page order.
const SECTIONS: &[SectionEntry] = &[
    SectionEntry {
        id: "appearance",
        label: "Appearance",
        icon: LuPalette,
    },
    SectionEntry {
        id: "audio",
        label: "Audio",
        icon: LuAudioLines,
    },
    SectionEntry {
        id: "capture",
        label: "Screen capture",
        icon: LuMonitor,
    },
    SectionEntry {
        id: "input",
        label: "Keyboard and mouse",
        icon: LuKeyboard,
    },
    SectionEntry {
        id: "session",
        label: "Startup, sleep, and lock",
        icon: LuPower,
    },
    SectionEntry {
        id: "discovery",
        label: "Finding devices",
        icon: LuRadar,
    },
    SectionEntry {
        id: "network",
        label: "Network",
        icon: LuGlobe,
    },
    SectionEntry {
        id: "rendering",
        label: "Performance",
        icon: LuGauge,
    },
    SectionEntry {
        id: "backups",
        label: "Backup files",
        icon: LuSave,
    },
    SectionEntry {
        id: "developer",
        label: "Developer",
        icon: LuCode,
    },
    SectionEntry {
        id: "about",
        label: "About",
        icon: LuInfo,
    },
];

fn section_element(id: &str) -> Option<web_sys::Element> {
    browser_document()?.get_element_by_id(&format!("section-{id}"))
}

type Edit = (String, Option<serde_json::Value>);

// Capture the value before the first optimistic edit. An older success
// still matters if all newer edits fail, even when its reply arrives last.
#[derive(Default)]
struct PendingKey {
    count: usize,
    confirmed_generation: u64,
    confirmed: Option<serde_json::Value>,
}

#[derive(Default)]
struct Writes {
    tracker: ConfigApplyTracker,
    pending: BTreeMap<String, PendingKey>,
    failed: BTreeMap<String, Option<serde_json::Value>>,
    outcome: Option<(u64, &'static str)>,
}

impl Writes {
    fn status(&self) -> &'static str {
        if !self.pending.is_empty() {
            "Saving..."
        } else if !self.failed.is_empty() {
            "Not saved"
        } else {
            self.outcome.map_or("", |(_, label)| label)
        }
    }
}

#[component]
pub fn SettingsPage() -> impl IntoView {
    let config_ctx = expect_context::<ConfigContext>();
    let devices_resource = api::daemon_resource(api::fetch_audio_devices);
    let drivers_resource = api::daemon_resource(api::fetch_drivers);
    let config = config_ctx.config;
    let set_config = config_ctx.set_config;
    // Extension-contributed sections (empty in the standalone OSS app).
    let extension_sections = use_context::<SettingsExtensionSections>().unwrap_or_default();
    let entries = StoredValue::new(
        SECTIONS
            .iter()
            .copied()
            .chain(extension_sections.0.iter().map(|section| SectionEntry {
                id: section.id,
                label: section.label,
                icon: section.icon,
            }))
            .collect::<Vec<_>>(),
    );
    let (active_section, set_active_section) = signal(SECTIONS[0].id);
    let (search, set_search) = signal(String::new());
    provide_context(SettingsSearch(search.into()));
    let searching = Memo::new(move |_| search.with(|search| !search.trim().is_empty()));

    // Only transitions once: false -> true. Memo deduplicates, so downstream
    // closures reading this won't re-run on every config update.
    let config_loaded = Memo::new(move |_| config.get().is_some());

    // The jump list follows the page: whichever section crosses the band
    // near the top is the current one. A jump names its own section and
    // holds it until the user scrolls, because the last few sections are
    // too close to the end of the page to ever reach that band.
    let jumped = StoredValue::new(false);
    let passing = StoredValue::new(BTreeSet::<usize>::new());
    let section_targets = Signal::derive(move || {
        if !config_loaded.get() {
            return Vec::new();
        }
        entries.with_value(|entries| {
            entries
                .iter()
                .filter_map(|entry| section_element(entry.id))
                .collect::<Vec<_>>()
        })
    });
    let _scroll_spy = use_intersection_observer_with_options(
        section_targets,
        move |observed, _| {
            entries.with_value(|entries| {
                passing.update_value(|passing| {
                    for change in observed {
                        let id = change.target().id();
                        let Some(index) = id
                            .strip_prefix("section-")
                            .and_then(|id| entries.iter().position(|entry| entry.id == id))
                        else {
                            continue;
                        };
                        if change.is_intersecting() {
                            passing.insert(index);
                        } else {
                            passing.remove(&index);
                        }
                    }
                });
                if !jumped.get_value()
                    && let Some(first) = passing.with_value(|passing| passing.first().copied())
                {
                    set_active_section.set(entries[first].id);
                }
            });
        },
        UseIntersectionObserverOptions::default()
            .root_margin("-120px 0px -75% 0px")
            .thresholds(vec![0.0]),
    );
    let release_jump = move || jumped.set_value(false);

    // Audio device options for dropdown
    let audio_device_dropdown = Memo::new(move |_| {
        let configured_device = config
            .get()
            .map(|current| current.audio.device)
            .filter(|device| !device.trim().is_empty());

        match devices_resource.get() {
            None => resolve_audio_device_dropdown(
                configured_device.as_deref(),
                AudioDeviceLoadState::Loading,
            ),
            Some(Err(_)) => resolve_audio_device_dropdown(
                configured_device.as_deref(),
                AudioDeviceLoadState::Error,
            ),
            Some(Ok(data)) => {
                let devices = data
                    .devices
                    .iter()
                    .map(|device| AudioDeviceChoice {
                        id: device.id.clone(),
                        name: device.name.clone(),
                        description: device.description.clone(),
                    })
                    .collect::<Vec<_>>();
                resolve_audio_device_dropdown(
                    configured_device.as_deref(),
                    AudioDeviceLoadState::Ready(&devices),
                )
            }
        }
    });
    let driver_modules = Signal::derive(move || {
        drivers_resource
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
    });

    let ws = expect_context::<crate::app::WsContext>();
    let status: SettingsStatus = LocalResource::new(move || {
        ws.connection_generation.track();
        ws.last_input_source_status_event.track();
        ws.last_service_identity_event.track();
        api::fetch_status()
    });
    provide_context(status);

    // Keep the pending count across keys. A reply for an older edit must
    // neither roll back the newer control nor mark it saved.
    let writes = ArcRwSignal::new(Writes::default());
    let notice = writes.clone();
    let submit = Callback::new(move |(key, value): Edit| {
        let generation = {
            let mut writes = writes.write();
            writes
                .pending
                .entry(key.clone())
                .or_insert_with(|| PendingKey {
                    confirmed: config.with_untracked(|current| {
                        current.as_ref().and_then(|cfg| config_key_value(cfg, &key))
                    }),
                    ..Default::default()
                })
                .count += 1;
            writes.failed.remove(&key);
            writes.tracker.begin(&key)
        };
        if let Some(value) = &value {
            set_config.update(|cfg| {
                if let Some(cfg) = cfg {
                    apply_config_key(cfg, &key, value);
                }
            });
        }
        let writes = writes.clone();
        leptos::task::spawn_local(async move {
            let result = api::config::mutate_config(&key, value.as_ref()).await;
            let mut writes = writes.write();
            let current = writes.tracker.finish_if_current(&key, generation);
            let pending = writes
                .pending
                .get_mut(&key)
                .expect("registered config write");
            pending.count -= 1;
            if let Ok(reply) = &result
                && generation > pending.confirmed_generation
            {
                pending.confirmed_generation = generation;
                pending.confirmed = reply.value.clone().or_else(|| value.clone());
            }
            let settled = pending.count == 0;
            if current {
                match result {
                    Ok(reply) => {
                        if writes.outcome.is_none_or(|(latest, _)| generation > latest) {
                            let label = if !reply.persisted {
                                "Unsaved · retrying"
                            } else if !reply.pending_restart.is_empty() {
                                "Saved · restart needed"
                            } else {
                                "Saved"
                            };
                            writes.outcome = Some((generation, label));
                        }
                    }
                    Err(error) => {
                        let action = if value.is_some() {
                            ConfigWrite::Change
                        } else {
                            ConfigWrite::Reset
                        };
                        report_config_write_failure(&key, action, &error);
                        writes.failed.insert(key.clone(), value);
                    }
                }
            }
            if !settled {
                return;
            }
            let pending = writes.pending.remove(&key).expect("settled config write");
            drop(writes);
            if key.starts_with("drivers.") {
                if !drivers_resource.is_disposed() {
                    drivers_resource.refetch();
                }
            } else if let Some(effective) = pending.confirmed {
                set_config.update(|cfg| {
                    if let Some(cfg) = cfg {
                        apply_config_key(cfg, &key, &effective);
                    }
                });
            } else {
                config_ctx.refresh.run(());
            }
            if !status.is_disposed()
                && matches!(key.split('.').next(), Some("audio" | "input" | "capture"))
            {
                status.refetch();
            }
        });
    });
    let on_change = Callback::new(move |(key, value)| submit.run((key, Some(value))));
    let on_reset = Callback::new(move |key| submit.run((key, None)));
    let save_label = Memo::new({
        let notice = notice.clone();
        move |_| notice.with(Writes::status)
    });

    // A search hides sections, so a jump ends it first and scrolls once the
    // page has its full length back.
    let jump_to = move |id: &'static str| {
        set_search.set(String::new());
        jumped.set_value(true);
        set_active_section.set(id);
        request_animation_frame(move || {
            if let Some(section) = section_element(id) {
                scroll_into_view_start(&section);
            }
        });
    };

    // A cold deep link can arrive before the config. Wait for the
    // sections to mount, and never refocus on a subsequent config edit.
    let query = use_query_map();
    let focus = Memo::new(move |_| query.with(|map| map.get("focus")));
    let sections = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        let Some(id) = focus.get() else { return };
        let Some(id) = entries.with_value(|entries| {
            entries
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.id)
        }) else {
            return;
        };
        let Some(container) = sections.get() else {
            return;
        };
        if let Some(el) = section_element(id).filter(|el| container.contains(Some(el))) {
            jumped.set_value(true);
            set_active_section.set(id);
            if let Some(target) = el.dyn_ref::<web_sys::HtmlElement>() {
                target.set_tab_index(-1);
                let _ = target.focus();
            }
            // Open directly on the requested section. Smooth scrolling here
            // targets stale coordinates if fonts or capture notices reflow.
            el.scroll_into_view();
        }
    });

    let jump_options = Signal::stored(entries.with_value(|entries| {
        entries
            .iter()
            .map(|entry| (entry.id.to_owned(), entry.label.to_owned()))
            .collect::<Vec<_>>()
    }));
    let jump_by_name = Callback::new(move |picked: String| {
        let id = entries.with_value(|entries| {
            entries
                .iter()
                .find(|entry| entry.id == picked)
                .map(|entry| entry.id)
        });
        if let Some(id) = id {
            jump_to(id);
        }
    });

    view! {
        // The page lays out from the width it has: with room for a rail the
        // sections list beside the cards, otherwise a menu stands in for it.
        <div class="@container/settings flex h-full flex-col">
            <PageHeader
                icon=LuSettings2
                title="Settings"
                accent=PageAccent::Yellow
            >
                <HeaderTrailing slot>
                    <div role="status" class="flex items-center gap-2 text-xs text-fg-secondary">
                        {move || save_label.get()}
                        {move || {
                            let failed = notice.with(|writes| writes.failed.first_key_value()
                                .map(|(key,value)| (key.clone(), value.clone())))?;
                            let label = format!("Retry saving {}", config_setting_label(&failed.0));
                            Some(view! {
                                <button class="touch-hit relative rounded-md border border-edge-subtle px-2 py-1 text-status-warning"
                                    title=label.clone() aria-label=label
                                    on:click=move |_| submit.run(failed.clone())>
                                    "Retry"
                                </button>
                            })
                        }}
                    </div>
                </HeaderTrailing>
                <HeaderToolbar slot>
                    <div class="flex min-w-0 flex-1 @min-[820px]/settings:max-w-md">
                        <PageSearchBar
                            placeholder="Find a setting"
                            value=search
                            set_value=set_search
                        />
                    </div>
                    <div class="w-[44%] max-w-60 shrink-0 @min-[820px]/settings:hidden">
                        <SilkSelect
                            value=Signal::derive(move || active_section.get().to_owned())
                            options=jump_options
                            on_change=jump_by_name
                            fit_options=true
                            aria_label="Jump to a section"
                            class="border border-edge-subtle bg-surface-overlay px-3 py-1.5 text-sm text-fg-primary"
                        />
                    </div>
                </HeaderToolbar>
            </PageHeader>

            <div
                class="ambient-scroll page-scroll flex-1 overflow-y-auto scroll-pt-4"
                style:--ambient-hue=crate::ambient::hue_style()
                on:wheel=move |_| release_jump()
                on:touchmove=move |_| release_jump()
                on:pointerdown=move |_| release_jump()
                on:keydown=move |_| release_jump()
            >
                <Show when=move || !config_loaded.get()>
                    {move || match config_ctx.load_error.get() {
                        Some(error) => view! {
                            <EmptyState
                                icon=LuTriangleAlert
                                title="Couldn't load your settings"
                                hint=error
                            >
                                <button
                                    type="button"
                                    class=SETTINGS_BUTTON
                                    on:click=move |_| config_ctx.refresh.run(())
                                >
                                    "Try again"
                                </button>
                            </EmptyState>
                        }
                        .into_any(),
                        None => view! { <SettingsSkeleton /> }.into_any(),
                    }}
                </Show>

                // Rendered once when the config loads and never rebuilt: each
                // section derives its own signals, so an edit repaints only the
                // control it touched.
                {move || {
                    config_loaded.get().then(|| view! {
                        <div class="flex gap-8 px-6 pb-10 pt-4 max-md:px-4">
                            <SectionRail
                                entries=entries.get_value()
                                active=active_section
                                on_jump=Callback::new(jump_to)
                            />
                            <div
                                node_ref=sections
                                class="min-w-0 max-w-[760px] flex-1 space-y-3 animate-enter-fade"
                                data-searching=move || searching.get().then_some("")
                            >
                                <Show when=move || searching.get()>
                                    <div class="settings-no-match">
                                        <EmptyState
                                            icon=LuSearchX
                                            title="No settings match"
                                            hint="Try another word, like brightness, sleep, or network."
                                        >
                                            <button
                                                type="button"
                                                class=SETTINGS_BUTTON
                                                on:click=move |_| set_search.set(String::new())
                                            >
                                                "Show all settings"
                                            </button>
                                        </EmptyState>
                                    </div>
                                </Show>
                                <Show when=move || !searching.get()>
                                    <CaptureLockNotice />
                                </Show>
                                <AppearanceSection />
                                <AudioSection
                                    config=config
                                    on_change=on_change
                                    on_reset=on_reset
                                    audio_devices=Signal::derive(move || {
                                        audio_device_dropdown.with(|state| state.options.clone())
                                    })
                                    audio_device_placeholder=Signal::derive(move || {
                                        audio_device_dropdown
                                            .with(|state| state.placeholder.clone())
                                    })
                                    audio_device_disabled=Signal::derive(move || {
                                        audio_device_dropdown.with(|state| state.disabled)
                                    })
                                />
                                <CaptureSection config=config on_change=on_change on_reset=on_reset />
                                <InputSection config=config on_change=on_change on_reset=on_reset />
                                <SessionSection config=config on_change=on_change on_reset=on_reset />
                                <DiscoverySection
                                    config=config
                                    driver_modules=driver_modules
                                    on_change=on_change
                                    on_reset=on_reset
                                />
                                <NetworkSection config=config on_change=on_change on_reset=on_reset />
                                <RenderingSection config=config on_change=on_change on_reset=on_reset />
                                <BackupsSection />
                                <DeveloperSection config=config on_change=on_change on_reset=on_reset />
                                <AboutSection />
                                // The page supplies the card, anchor, and header so
                                // these read exactly like core sections; the
                                // extension supplies only the rows.
                                {extension_sections.0.iter().map(|section| {
                                    let (id, title, icon) = (section.id, section.label, section.icon);
                                    let content = std::sync::Arc::clone(&section.view);
                                    view! {
                                        <SettingsSection id=id title=title icon=icon>
                                            <SettingBlock keywords=id>{content()}</SettingBlock>
                                        </SettingsSection>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    })
                }}
            </div>
        </div>
    }
}

/// The sections beside the cards, for windows with room for them.
#[component]
fn SectionRail(
    entries: Vec<SectionEntry>,
    active: ReadSignal<&'static str>,
    on_jump: Callback<&'static str>,
) -> impl IntoView {
    view! {
        <nav
            aria-label="Settings sections"
            class="sticky top-4 hidden w-48 shrink-0 self-start @min-[820px]/settings:block"
        >
            <ul class="space-y-0.5">
                {entries.into_iter().map(|SectionEntry { id, label, icon }| {
                    let current = Memo::new(move |_| active.get() == id);
                    view! {
                        <li>
                            <button
                                type="button"
                                aria-current=move || current.get().then_some("true")
                                class="flex min-h-9 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-xs transition-colors duration-150 glow-ring pointer-coarse:min-h-[44px]"
                                class=("bg-accent-muted", current)
                                class=("text-fg-primary", current)
                                class=("text-fg-secondary", move || !current.get())
                                class=("hover:bg-surface-hover", move || !current.get())
                                on:click=move |_| on_jump.run(id)
                            >
                                <span
                                    class="shrink-0"
                                    class=("text-accent", current)
                                    class=("text-fg-tertiary", move || !current.get())
                                >
                                    <Icon icon=icon width="14px" height="14px" />
                                </span>
                                <span class="min-w-0">{label}</span>
                            </button>
                        </li>
                    }
                }).collect_view()}
            </ul>
        </nav>
    }
}

#[component]
fn SettingsSkeleton() -> impl IntoView {
    view! {
        <div
            class="flex gap-8 px-6 pt-4 max-md:px-4"
            role="status"
            aria-label="Loading your settings"
        >
            <div class="hidden w-48 shrink-0 space-y-1 @min-[820px]/settings:block">
                {(0..8).map(|_| view! {
                    <div class="h-8 rounded-lg bg-surface-raised motion-safe:animate-pulse" />
                }).collect_view()}
            </div>
            <div class="max-w-[760px] flex-1 space-y-3">
                {(0..4).map(|_| view! {
                    <div class="h-40 rounded-xl border border-edge-subtle bg-surface-overlay motion-safe:animate-pulse" />
                }).collect_view()}
            </div>
        </div>
    }
}
