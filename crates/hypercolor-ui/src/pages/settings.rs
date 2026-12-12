//! Settings page — config management with horizontal tab nav and live editing.

use std::collections::BTreeMap;

use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::hooks::use_query_map;
use leptos_use_intersection_observer::{
    UseIntersectionObserverOptions, use_intersection_observer_with_options,
};
use wasm_bindgen::JsCast;

use crate::api;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::settings_controls::SectionHeader;
use crate::components::settings_sections::*;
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

/// Section IDs for nav and scroll spy, in visual order. Sections cluster
/// into the four tab groups (General, Behavior, Connectivity, System).
const SECTION_IDS: &[&str] = &[
    "audio",
    "capture",
    "input",
    "session",
    "network",
    "discovery",
    "rendering",
    "developer",
    "backups",
    "about",
];

fn settings_section_targets(extension_ids: &[&'static str]) -> Vec<web_sys::Element> {
    let Some(doc) = browser_document() else {
        return Vec::new();
    };

    SECTION_IDS
        .iter()
        .chain(extension_ids)
        .filter_map(|id| doc.get_element_by_id(&format!("section-{id}")))
        .collect()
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
    let (active_section, set_active_section) = signal("audio".to_string());
    // Extension-contributed sections (empty in the standalone OSS app).
    let extension_sections = use_context::<SettingsExtensionSections>().unwrap_or_default();
    let extension_ids: Vec<&'static str> = extension_sections
        .0
        .iter()
        .map(|section| section.id)
        .collect();

    // Only transitions once: false -> true. Memo deduplicates, so downstream
    // closures reading this won't re-run on every config update.
    let config_loaded = Memo::new(move |_| config.get().is_some());

    let section_targets = {
        let extension_ids = extension_ids.clone();
        Signal::derive(move || {
            if config_loaded.get() {
                settings_section_targets(&extension_ids)
            } else {
                Vec::new()
            }
        })
    };
    let _scroll_spy = use_intersection_observer_with_options(
        section_targets,
        move |entries, _| {
            for entry in entries {
                if entry.is_intersecting() {
                    let id = entry.target().id();
                    if let Some(section) = id.strip_prefix("section-") {
                        set_active_section.set(section.to_string());
                    }
                }
            }
        },
        UseIntersectionObserverOptions::default()
            .root_margin("-100px 0px -60% 0px")
            .thresholds(vec![0.2]),
    );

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

    // Scroll to section on tab click
    let scroll_to = move |id: &str| {
        set_active_section.set(id.to_string());
        if let Some(doc) = browser_document()
            && let Some(el) = doc.get_element_by_id(&format!("section-{id}"))
        {
            scroll_into_view_start(&el);
        }
    };

    // A cold deep link can arrive before the config. Wait for the
    // sections to mount, and never refocus on a subsequent config edit.
    let query = use_query_map();
    let focus = Memo::new(move |_| query.with(|map| map.get("focus")));
    let sections = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        let Some(id) = focus.get() else { return };
        if !SECTION_IDS.contains(&id.as_str()) && !extension_ids.contains(&id.as_str()) {
            return;
        }
        let Some(container) = sections.get() else {
            return;
        };
        if let Some(el) = browser_document()
            .and_then(|doc| doc.get_element_by_id(&format!("section-{id}")))
            .filter(|el| container.contains(Some(el)))
        {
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

    // Tab data
    struct TabEntry {
        /// Scroll target — the first section of the group.
        id: &'static str,
        label: &'static str,
        icon: icondata_core::Icon,
        separator_before: bool,
        /// Section IDs this tab lights up for as the scroll spy passes them.
        members: Vec<&'static str>,
    }

    // On a phone only a few tabs fit, so the strip follows the scroll spy:
    // the active tab slides to the middle as its section scrolls by.
    let tab_strip_ref = NodeRef::<leptos::html::Div>::new();
    let phone = crate::viewport::is_phone_layout();
    Effect::new(move |_| {
        active_section.track();
        if !phone.get() {
            return;
        }
        request_animation_frame(move || {
            let Some(strip) = tab_strip_ref.try_get_untracked().flatten() else {
                return;
            };
            let Ok(Some(tab)) = strip.query_selector("[aria-current=true]") else {
                return;
            };
            let Ok(tab) = tab.dyn_into::<web_sys::HtmlElement>() else {
                return;
            };
            let target = f64::from(tab.offset_left())
                - (f64::from(strip.client_width()) - f64::from(tab.offset_width())) / 2.0;
            let options = web_sys::ScrollToOptions::new();
            options.set_left(target.max(0.0));
            options.set_behavior(web_sys::ScrollBehavior::Smooth);
            strip.scroll_to_with_scroll_to_options(&options);
        });
    });

    let mut tabs = vec![
        TabEntry {
            id: "audio",
            label: "General",
            icon: LuSlidersHorizontal,
            separator_before: false,
            members: vec!["audio", "capture", "input"],
        },
        TabEntry {
            id: "session",
            label: "Behavior",
            icon: LuPower,
            separator_before: false,
            members: vec!["session"],
        },
        TabEntry {
            id: "network",
            label: "Connectivity",
            icon: LuGlobe,
            separator_before: false,
            members: vec!["network", "discovery"],
        },
        TabEntry {
            id: "rendering",
            label: "System",
            icon: LuGauge,
            separator_before: false,
            members: vec!["rendering", "developer", "backups", "about"],
        },
    ];
    tabs.extend(
        extension_sections
            .0
            .iter()
            .enumerate()
            .map(|(index, section)| TabEntry {
                id: section.id,
                label: section.label,
                icon: section.icon,
                members: vec![section.id],
                separator_before: index == 0,
            }),
    );

    view! {
        <div class="flex flex-col h-full">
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
                    <div
                        node_ref=tab_strip_ref
                        class="flex items-center gap-0.5 w-full h-full overflow-x-auto scrollbar-none max-md:edge-fade-x"
                    >
                        {tabs.into_iter().map(|tab| {
                            let id = tab.id;
                            let members = tab.members.clone();
                            let is_active = Memo::new(move |_| {
                                let current = active_section.get();
                                members.iter().any(|member| *member == current)
                            });

                            let separator = if tab.separator_before {
                                Some(view! {
                                    <div
                                        class="w-px h-4 mx-1.5 shrink-0"
                                        style="background: rgba(139, 133, 160, 0.15)"
                                    />
                                })
                            } else {
                                None
                            };

                            view! {
                                {separator}
                                // `accent-yellow` feeds the page accent into
                                // `--glow-rgb` for the active icon/underline,
                                // and the active text rides `text-fg-primary`
                                // so the light theme stays legible.
                                <button
                                    class="accent-yellow flex items-center gap-1.5 px-3 h-full text-[13px] shrink-0 relative transition-colors duration-200 cursor-pointer"
                                    aria-current=move || is_active.get().then_some("true")
                                    class=("text-fg-primary", is_active)
                                    class=("text-fg-secondary", move || !is_active.get())
                                    on:click=move |_| scroll_to(id)
                                >
                                    <span
                                        class="w-4 h-4 flex items-center justify-center shrink-0"
                                        class=("text-status-warning", is_active)
                                    >
                                        <Icon icon=tab.icon width="14px" height="14px" />
                                    </span>
                                    <span class="whitespace-nowrap">{tab.label}</span>
                                    // Active underline — page-accent glow
                                    <div
                                        class="absolute bottom-0 left-2 right-2 h-[2px] rounded-full transition-all duration-300"
                                        style=move || if is_active.get() {
                                            "background: rgb(var(--glow-rgb)); box-shadow: 0 0 10px rgba(var(--glow-rgb), 0.4); opacity: 1"
                                        } else {
                                            "opacity: 0"
                                        }
                                    />
                                </button>
                            }
                        }).collect_view()}
                    </div>
                </HeaderToolbar>
            </PageHeader>

            // Scrollable content
            <div class="ambient-scroll page-scroll flex-1 overflow-y-auto scroll-pt-4" style:--ambient-hue=crate::ambient::hue_style()>
                // Loading skeleton
                {move || {
                    if !config_loaded.get() {
                        Some(view! {
                            <div class="px-6 pb-6 max-w-3xl mx-auto space-y-4">
                                {(0..5).map(|i| view! {
                                    <div
                                        class="rounded-lg border border-edge-subtle/20 bg-surface-overlay/5 h-36 animate-pulse"
                                        style=format!("animation-delay: {}ms", i * 80)
                                    />
                                }).collect_view()}
                            </div>
                        })
                    } else {
                        None
                    }
                }}

                // Settings content — rendered once when config loads, never destroyed.
                // Fine-grained Signal::derive inside each section handles reactive updates
                // without causing DOM rebuild (no flicker on control changes).
                {move || {
                    config_loaded.get().then(|| view! {
                        <div node_ref=sections class="px-6 max-md:px-3 pb-6 pt-4 max-w-4xl mx-auto space-y-3">
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.05s both"
                            >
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
                            </div>
                            // Card order mirrors the four tab groups:
                            // General (audio, capture, input), Behavior
                            // (session), Connectivity (network, discovery),
                            // System (rendering, developer, about).
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.1s both"
                            >
                                <CaptureSection config=config on_change=on_change on_reset=on_reset />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.125s both"
                            >
                                <InputSection config=config on_change=on_change on_reset=on_reset />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.15s both"
                            >
                                <SessionSection config=config on_change=on_change on_reset=on_reset />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.2s both"
                            >
                                <NetworkSection config=config on_change=on_change on_reset=on_reset />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.25s both"
                            >
                                <DiscoverySection
                                    config=config
                                    driver_modules=driver_modules
                                    on_change=on_change
                                    on_reset=on_reset
                                />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.3s both"
                            >
                                <RenderingSection config=config on_change=on_change on_reset=on_reset />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.325s both"
                            >
                                <DeveloperSection config=config on_change=on_change on_reset=on_reset />
                            </div>
                            <div
                                class="settings-card"
                                style="animation: enter-fade 0.4s ease-out 0.35s both"
                            >
                                <BackupsSection />
                            </div>
                            <div class="settings-card">
                                <AboutSection />
                            </div>
                            // Extension sections — the page supplies the card,
                            // anchor, and header so they read exactly like core
                            // sections; the extension supplies only the rows.
                            {extension_sections.0.iter().enumerate().map(|(index, section)| {
                                let delay = 0.4 + 0.05 * (index as f64);
                                view! {
                                    <div
                                        class="settings-card"
                                        style=format!("animation: enter-fade 0.4s ease-out {delay}s both")
                                    >
                                        <section
                                            id=format!("section-{}", section.id)
                                            class="pt-5 pb-3 space-y-0"
                                        >
                                            <SectionHeader title=section.label icon=section.icon />
                                            {(section.view)()}
                                        </section>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    })
                }}
            </div>
        </div>
    }
}
