//! Devices page — hardware gallery grid with resizable detail sidebar.
//! All layout state (selected device, sidebar width, filters) persists via localStorage.

use leptos::ev;
use leptos::prelude::*;
use leptos_icons::Icon;

use hypercolor_types::scene::ZoneRole;

use crate::api::DeviceSummary;
use crate::app::{DevicesContext, WsContext};
use crate::components::delete_simulator_modal::DeleteSimulatorModal;
use crate::components::device_card::{
    DeviceCard, brand_colors, brand_label, classify_brand, driver_identifier_label,
};
use crate::components::device_detail::DeviceDetail;
use crate::components::device_pairing_modal::{DevicePairingModal, ForgetCredentialsModal};
use crate::components::empty_state::EmptyState;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::page_search_bar::PageSearchBar;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::software_conflict_banner::{SoftwareConflictBanner, SoftwareConflictsState};
use crate::icons::*;
use crate::software_conflicts::device_hints;
use crate::storage;
use crate::style_utils::filter_chips;
use crate::toasts;
use crate::zones::surface::zone_display_name;

// ── LocalStorage keys + helpers ─────────────────────────────────────────────

const SIDEBAR_DEFAULT: f64 = 400.0;
const SIDEBAR_MIN: f64 = 300.0;
const SIDEBAR_MAX: f64 = 600.0;

const LS_SIDEBAR: &str = "hc-devices-sidebar-width";
const LS_SELECTED: &str = "hc-devices-selected";
const LS_STATUS: &str = "hc-devices-status-filter";
const LS_DRIVER: &str = "hc-devices-driver-filter";

fn ls_get(key: &str) -> Option<String> {
    storage::get(key)
}

fn ls_set(key: &str, value: &str) {
    storage::set(key, value);
}

fn ls_remove(key: &str) {
    storage::remove(key);
}

fn load_sidebar_width() -> f64 {
    ls_get(LS_SIDEBAR)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(SIDEBAR_DEFAULT)
        .clamp(SIDEBAR_MIN, SIDEBAR_MAX)
}

// ── Filter definitions ──────────────────────────────────────────────────────

const STATUS_CHIPS: &[(&str, &str)] = &[
    ("all", "225, 53, 255"),
    ("active", "80, 250, 123"),
    ("connected", "130, 170, 255"),
    ("known", "139, 133, 160"),
    ("disabled", "255, 99, 99"),
];

#[derive(Clone, PartialEq, Eq)]
struct DriverFilterOption {
    id: String,
    label: String,
    rgb: String,
}

fn driver_filter_options(devices: &[DeviceSummary]) -> Vec<DriverFilterOption> {
    let mut by_driver = std::collections::BTreeMap::<String, DriverFilterOption>::new();
    for device in devices {
        let driver_id = device.origin.driver_id.trim();
        if driver_id.is_empty() {
            continue;
        }

        let brand = classify_brand(device);
        let (rgb, _) = brand_colors(&brand);
        let label = brand_label(&brand).unwrap_or_else(|| {
            driver_identifier_label(driver_id).unwrap_or_else(|| driver_id.to_string())
        });
        by_driver
            .entry(driver_id.to_lowercase())
            .or_insert_with(|| DriverFilterOption {
                id: driver_id.to_lowercase(),
                label,
                rgb,
            });
    }

    let mut options = vec![DriverFilterOption {
        id: "all".to_string(),
        label: "All".to_string(),
        rgb: "225, 53, 255".to_string(),
    }];
    options.extend(by_driver.into_values());
    options
}

// ── Page component ──────────────────────────────────────────────────────────

#[component]
pub fn DevicesPage() -> impl IntoView {
    let ctx = expect_context::<DevicesContext>();

    // Each device's scene-zone membership (plan 55 Wave B3): map every
    // layout device id to the zone whose layout claims it. A device's
    // first-found zone wins when its outputs span more than one. Reads
    // the shared scene resource so badges track zone changes live.
    let zones_ctx = expect_context::<crate::zones::ZonesContext>();
    let device_zones = Memo::new(move |_| {
        let mut map = std::collections::HashMap::<String, String>::new();
        if let Some(scene) = zones_ctx.active_scene.get() {
            for zone in &scene.zones {
                if zone.role == ZoneRole::Display {
                    continue;
                }
                let label = zone_display_name(&zone.name, zone.role);
                for member in &zone.members {
                    map.entry(member.device_id.clone())
                        .or_insert_with(|| label.clone());
                }
            }
        }
        map
    });

    // Competing RGB software: one status for the banner and every device
    // hint, so dismissing a program quiets both.
    let conflicts = expect_context::<SoftwareConflictsState>();
    let conflict_hints = Memo::new(move |_| {
        let visible = conflicts.visible().get();
        if visible.is_empty() {
            return std::collections::HashMap::new();
        }
        ctx.devices_resource
            .get()
            .and_then(Result::ok)
            .map(|devices| device_hints(&devices, &visible))
            .unwrap_or_default()
    });

    // Opt into the `device_metrics` WS topic for as long as this page stays
    // mounted. The daemon only streams per-device telemetry while at least
    // one consumer is registered, so this keeps the payload off pages that
    // don't plot it.
    let ws_ctx = expect_context::<WsContext>();
    ws_ctx
        .set_device_metrics_consumers
        .update(|n| *n = n.saturating_add(1));
    on_cleanup(move || {
        ws_ctx
            .set_device_metrics_consumers
            .update(|n| *n = n.saturating_sub(1));
    });

    // Restore persisted state
    let (search, set_search) = signal(String::new());
    let (status_filter, set_status_filter) =
        signal(ls_get(LS_STATUS).unwrap_or_else(|| "all".to_string()));
    let (driver_filter, set_driver_filter) =
        signal(ls_get(LS_DRIVER).unwrap_or_else(|| "all".to_string()));
    let (selected_device, set_selected_device) = signal(ls_get(LS_SELECTED));

    // Persist filter changes
    Effect::new(move |_| {
        let s = status_filter.get();
        if s == "all" {
            ls_remove(LS_STATUS);
        } else {
            ls_set(LS_STATUS, &s);
        }
    });
    Effect::new(move |_| {
        let driver = driver_filter.get();
        if driver == "all" {
            ls_remove(LS_DRIVER);
        } else {
            ls_set(LS_DRIVER, &driver);
        }
    });
    Effect::new(move |_| {
        if let Some(id) = selected_device.get() {
            ls_set(LS_SELECTED, &id);
        } else {
            ls_remove(LS_SELECTED);
        }
    });

    // Detail overlay width — the stored value from the old resizable
    // sidebar is still honored as the desktop drawer width.
    let (sidebar_width, _set_sidebar_width) = signal(load_sidebar_width());

    let filtered_devices = Memo::new(move |_| {
        let Some(Ok(devices)) = ctx.devices_resource.get() else {
            return Vec::new();
        };

        let search_term = search.get().to_lowercase();
        let status = status_filter.get();
        let driver = driver_filter.get();

        let mut filtered: Vec<_> = devices
            .into_iter()
            .filter(|d| {
                if status != "all" && d.status.to_lowercase() != status {
                    return false;
                }
                let device_driver = d.origin.driver_id.trim().to_lowercase();
                if driver != "all" && device_driver != driver {
                    return false;
                }
                if !search_term.is_empty() {
                    let brand = classify_brand(d);
                    let driver_label = brand_label(&brand).unwrap_or_default().to_lowercase();
                    let matches_name = d.name.to_lowercase().contains(&search_term);
                    let matches_driver = device_driver.contains(&search_term)
                        || driver_label.contains(&search_term)
                        || d.origin.backend_id.to_lowercase().contains(&search_term);
                    return matches_name || matches_driver;
                }
                true
            })
            .collect();

        // Sort: active > connected > reconnecting > known > disabled,
        // alphabetical inside each tier. Disconnected gear drops to the bottom
        // so the grid leads with what's live right now.
        filtered.sort_by(|a, b| {
            let tier = |status: &str| -> u8 {
                match status.to_lowercase().as_str() {
                    "active" => 0,
                    "connected" => 1,
                    "reconnecting" => 2,
                    "known" => 3,
                    "disabled" => 4,
                    _ => 5,
                }
            };
            tier(&a.status)
                .cmp(&tier(&b.status))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        filtered
    });

    let device_count = Memo::new(move |_| {
        ctx.devices_resource
            .get()
            .and_then(|r| r.ok())
            .map(|d| d.len())
            .unwrap_or(0)
    });

    let on_select_device = Callback::new(move |id: String| {
        let current = selected_device.get();
        if current.as_deref() == Some(&id) {
            set_selected_device.set(None);
        } else {
            set_selected_device.set(Some(id));
        }
    });

    let (filter_dropdown_open, set_filter_dropdown_open) = signal(false);

    // Pairing modal state — holds the device to show the pairing/forget modal for
    let (pairing_device, set_pairing_device) = signal(Option::<DeviceSummary>::None);
    let (forget_device, set_forget_device) = signal(Option::<DeviceSummary>::None);
    let (scanning, set_scanning) = signal(false);

    let on_pair_device = Callback::new(move |device_id: String| {
        if let Some(Ok(devices)) = ctx.devices_resource.get()
            && let Some(dev) = devices.into_iter().find(|d| d.id == device_id)
        {
            set_pairing_device.set(Some(dev));
        }
    });

    let on_forget_device = Callback::new(move |device_id: String| {
        if let Some(Ok(devices)) = ctx.devices_resource.get()
            && let Some(dev) = devices.into_iter().find(|d| d.id == device_id)
        {
            set_forget_device.set(Some(dev));
        }
    });

    // Simulator deletion confirm state
    let (delete_sim_device, set_delete_sim_device) = signal(Option::<DeviceSummary>::None);

    let on_delete_simulator = Callback::new(move |device_id: String| {
        if let Some(Ok(devices)) = ctx.devices_resource.get()
            && let Some(dev) = devices.into_iter().find(|d| d.id == device_id)
        {
            set_delete_sim_device.set(Some(dev));
        }
    });

    let active_filter_count = Memo::new(move |_| {
        let mut count = 0usize;
        if status_filter.get() != "all" {
            count += 1;
        }
        if driver_filter.get() != "all" {
            count += 1;
        }
        count
    });
    let driver_filter_options = Memo::new(move |_| {
        ctx.devices_resource
            .get()
            .and_then(|r| r.ok())
            .map(|devices| driver_filter_options(&devices))
            .unwrap_or_else(|| {
                vec![DriverFilterOption {
                    id: "all".to_string(),
                    label: "All".to_string(),
                    rgb: "225, 53, 255".to_string(),
                }]
            })
    });

    // Leptos 0.8 never removes a window listener on its own; without the
    // cleanup every visit to this page left one behind, still writing to
    // the signals of a page that was gone.
    let close_listener = window_event_listener(ev::keydown, move |ev| {
        if ev.key() == "Escape" {
            if filter_dropdown_open.get_untracked() {
                set_filter_dropdown_open.set(false);
            } else {
                set_selected_device.set(None);
            }
        }
    });
    on_cleanup(move || close_listener.remove());

    view! {
        <div class="flex flex-col h-full">
            <PageHeader
                icon=LuCpu
                title="Devices"
                accent=PageAccent::Cyan
            >
                <HeaderTrailing slot>
                    <span class="shrink-0 text-caption font-mono text-fg-tertiary tabular-nums">
                        {move || {
                            let total = device_count.get();
                            let filtered = filtered_devices.get().len();
                            if filtered == total {
                                format!("{total} devices")
                            } else {
                                format!("{filtered}/{total} devices")
                            }
                        }}
                    </span>
                    // Standard purple-accent secondary treatment (§4: purple
                    // is the only chrome accent) — matches the Effects
                    // header's Install button.
                    <button
                        class="flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-caption font-medium transition-all btn-press shrink-0 disabled:opacity-60 pointer-coarse:min-h-[44px]
                               text-fg-primary bg-surface-overlay/70 border border-edge-subtle hover:border-accent-muted hover:bg-surface-overlay glow-ring"
                        prop:disabled=move || scanning.get()
                        on:click=move |_| {
                            if scanning.get_untracked() {
                                return;
                            }
                            set_scanning.set(true);
                            toasts::toast_info("Scanning for devices...");
                            let devices_resource = ctx.devices_resource;
                            leptos::task::spawn_local(async move {
                                if let Err(error) = crate::api::discover_devices().await {
                                    toasts::toast_error(&format!("Device scan failed: {error}"));
                                } else {
                                    devices_resource.refetch();
                                }
                                set_scanning.set(false);
                            });
                        }
                    >
                        <span class=move || {
                            if scanning.get() { "inline-flex animate-spin" } else { "inline-flex" }
                        }>
                            <Icon icon=LuRefreshCw width="12px" height="12px" />
                        </span>
                        {move || if scanning.get() { "Scanning" } else { "Scan" }}
                    </button>
                </HeaderTrailing>
                <HeaderToolbar slot>
                    <PageSearchBar
                        placeholder="Search devices..."
                        value=search
                        set_value=set_search
                    />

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
                            on:click=move |_| set_filter_dropdown_open.update(|v| *v = !*v)
                        >
                            <Icon icon=LuSlidersHorizontal width="13px" height="13px" />
                            "Filters"
                            {move || {
                                let count = active_filter_count.get();
                                (count > 0).then(|| view! {
                                    <span class="min-w-[16px] h-4 flex items-center justify-center rounded-full text-micro font-mono"
                                          style="background: rgba(225, 53, 255, 0.3); color: rgb(225, 53, 255)">
                                        {count}
                                    </span>
                                })
                            }}
                            <span class="w-3 h-3 flex items-center justify-center transition-transform duration-200"
                                  class:rotate-180=move || filter_dropdown_open.get()>
                                <Icon icon=LuChevronDown width="11px" height="11px" />
                            </span>
                        </button>

                        {move || filter_dropdown_open.get().then(|| view! {
                            <div class="fixed inset-0 z-20" on:click=move |_| set_filter_dropdown_open.set(false) />
                            <div class="absolute top-full right-0 mt-1 z-30 w-[240px] max-h-[360px] overflow-y-auto
                                       rounded-xl border border-edge-subtle bg-surface-overlay dropdown-glow
                                       py-1.5 animate-enter-fade animate-glow-reveal scrollbar-dropdown">
                                <div class="px-3 pt-1 pb-1.5">
                                    <div class=format!("{} mb-1.5", label_class(LabelSize::Small, LabelTone::Default))>"Status"</div>
                                    <div class="flex gap-1 flex-wrap">
                                        {filter_chips(STATUS_CHIPS, status_filter, set_status_filter)}
                                    </div>
                                </div>
                                <div class="h-px bg-edge-subtle/30 mx-2 my-1" />
                                <div class="px-3 pt-1 pb-1.5">
                                    <div class=format!("{} mb-1.5", label_class(LabelSize::Small, LabelTone::Default))>"Driver"</div>
                                    <div class="flex gap-1 flex-wrap">
                                        {move || driver_filter_options.get().into_iter().map(|option| {
                                            let chip_label = option.label.clone();
                                            let selected_id = option.id.clone();
                                            let next_id = option.id.clone();
                                            let rgb = option.rgb.clone();
                                            let is_active = Memo::new(move |_| driver_filter.get() == selected_id);
                                            view! {
                                                <button
                                                    class="px-2 py-0.5 rounded-full text-caption font-medium border transition-all"
                                                    class=("filter-chip-active", is_active)
                                                    class=("filter-chip-inactive", move || !is_active.get())
                                                    style=("--glow-rgb", rgb)
                                                    on:click=move |_| set_driver_filter.set(next_id.clone())
                                                >
                                                    {chip_label}
                                                </button>
                                            }
                                        }).collect_view()}
                                    </div>
                                </div>
                                {move || (active_filter_count.get() > 0).then(|| view! {
                                    <div class="h-px bg-edge-subtle/30 mx-2 my-1" />
                                    <button
                                        class="w-full text-left px-5 py-1.5 text-caption text-fg-tertiary hover:text-fg-secondary hover:bg-surface-hover/40 transition-colors"
                                        on:click=move |_| {
                                            set_status_filter.set("all".to_string());
                                            set_driver_filter.set("all".to_string());
                                        }
                                    >
                                        "Clear all filters"
                                    </button>
                                })}
                            </div>
                        })}
                    </div>
                </HeaderToolbar>
            </PageHeader>

            // Grid + resizable sidebar
            <div class="flex-1 overflow-hidden">
                <div class="flex h-full">
                    <div class="ambient-scroll page-scroll flex-1 min-w-0 overflow-y-auto px-6 pb-6 pt-4" style:--ambient-hue=crate::ambient::hue_style()>
                        <SoftwareConflictBanner state=conflicts />
                        <Suspense fallback=move || view! { <DevicesLoadingSkeleton /> }>
                            {move || {
                                let devices = filtered_devices.get();
                                if devices.is_empty() {
                                    view! {
                                        <EmptyState
                                            icon=LuCpu
                                            title="No devices found"
                                            hint="Scan for hardware or adjust the current filters."
                                        />
                                    }.into_any()
                                } else {
                                    let grid_class =
                                        "grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3";
                                    view! {
                                        <div class=grid_class>
                                            {devices.into_iter().enumerate().map(|(i, dev)| {
                                                let dev_id = dev.id.clone();
                                                let dev_layout_id = dev.layout_device_id.clone();
                                                let hint_id = dev.id.clone();
                                                let is_selected = Signal::derive(move || {
                                                    selected_device.get().as_deref() == Some(&dev_id)
                                                });
                                                let zone = Signal::derive(move || {
                                                    device_zones.get().get(&dev_layout_id).cloned()
                                                });
                                                let conflict_hint = Signal::derive(move || {
                                                    conflict_hints.with(|hints| hints.get(&hint_id).cloned())
                                                });
                                                view! {
                                                    <DeviceCard device=dev is_selected=is_selected on_select=on_select_device on_pair=on_pair_device index=i zone_name=zone conflict_hint=conflict_hint />
                                                }
                                            }).collect_view()}
                                        </div>
                                    }.into_any()
                                }
                            }}
                        </Suspense>
                        <crate::components::unclaimed_hardware::UnclaimedHardware />
                    </div>

                    // Detail is an overlay drawer at every width: the grid
                    // never reflows, the scrim reads as "tap to dismiss",
                    // and Escape or the X close it. Same z-band as the
                    // studio drawer (scrim 42 over the mobile nav at 40,
                    // panel 45, command palette 50 above).
                    {move || selected_device.get().map(|id| {
                        let hint_id = id.clone();
                        let conflict_hint = Signal::derive(move || {
                            conflict_hints.with(|hints| hints.get(&hint_id).cloned())
                        });
                        let device_id = Signal::derive(move || id.clone());
                        view! {
                            <div
                                class="fixed inset-0 z-[42] bg-black/55 animate-enter-fade"
                                on:click=move |_| set_selected_device.set(None)
                            />
                            <aside
                                class="fixed inset-y-0 right-0 z-[45] overflow-y-auto scrollbar-none
                                       bg-surface-raised border-l border-edge-subtle animate-enter-right
                                       px-6 pb-6 pt-4 max-md:w-full! max-md:border-l-0 max-md:px-4
                                       max-md:pb-[calc(1.5rem+env(safe-area-inset-bottom))]"
                                style=move || format!("width: {:.0}px", sidebar_width.get())
                            >
                                <button
                                    class="absolute top-3 right-3 z-10 flex h-9 w-9 items-center justify-center
                                           rounded-lg text-fg-tertiary hover:text-fg-primary hover:bg-surface-hover/40 glow-ring
                                           max-md:top-2 max-md:right-2 max-md:h-11 max-md:w-11"
                                    aria-label="Close device details"
                                    on:click=move |_| set_selected_device.set(None)
                                >
                                    <Icon icon=LuX width="16px" height="16px" />
                                </button>
                                <DeviceDetail device_id=device_id on_pair=on_pair_device on_forget=on_forget_device on_delete_simulator=on_delete_simulator conflict_hint=conflict_hint />
                            </aside>
                        }
                    })}
                </div>
            </div>

            // ── Pairing modal overlay ────────────────────────────────────
            {move || pairing_device.get().map(|dev| {
                view! {
                    <DevicePairingModal
                        device=dev
                        on_close=Callback::new(move |()| set_pairing_device.set(None))
                        on_paired=Callback::new(move |paired_id: String| {
                            // Guard: only dismiss if the modal still belongs to this device.
                            // A stale async response from a previously-closed modal must not
                            // dismiss a modal the user opened for a different device.
                            if pairing_device.get().as_ref().is_some_and(|d| d.id == paired_id) {
                                set_pairing_device.set(None);
                            }
                        })
                    />
                }
            })}

            // ── Forget credentials modal overlay ─────────────────────────
            {move || forget_device.get().map(|dev| {
                view! {
                    <ForgetCredentialsModal
                        device=dev
                        on_close=Callback::new(move |()| set_forget_device.set(None))
                        on_forgot=Callback::new(move |forgot_id: String| {
                            if forget_device.get().as_ref().is_some_and(|d| d.id == forgot_id) {
                                set_forget_device.set(None);
                            }
                        })
                    />
                }
            })}

            // ── Delete simulator modal overlay ───────────────────────────
            {move || delete_sim_device.get().map(|dev| {
                view! {
                    <DeleteSimulatorModal
                        device=dev
                        on_close=Callback::new(move |()| set_delete_sim_device.set(None))
                        on_deleted=Callback::new(move |deleted_id: String| {
                            if delete_sim_device.get().as_ref().is_some_and(|d| d.id == deleted_id) {
                                set_delete_sim_device.set(None);
                            }
                            // The device is gone — drop any selection pointing at it.
                            if selected_device.get().as_deref() == Some(&deleted_id) {
                                set_selected_device.set(None);
                            }
                        })
                    />
                }
            })}
        </div>
    }
}

#[component]
fn DevicesLoadingSkeleton() -> impl IntoView {
    view! {
        <div class="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3">
            {(0..6).map(|i| {
                let stagger = format!("animation-delay: {}ms", i * 60);
                view! {
                    <div class="rounded-xl border border-edge-subtle/50 bg-surface-overlay/30 h-[140px] animate-pulse" style=stagger>
                        <div class="px-4 py-3 space-y-3">
                            <div class="flex items-center gap-2.5">
                                <div class="w-9 h-9 bg-surface-overlay/30 rounded-lg" />
                                <div class="space-y-1.5 flex-1">
                                    <div class="h-3.5 w-28 bg-surface-overlay/30 rounded" />
                                    <div class="h-2.5 w-20 bg-surface-overlay/20 rounded" />
                                </div>
                            </div>
                            <div class="flex gap-1.5">
                                <div class="w-10 h-5 bg-surface-overlay/15 rounded-full" />
                                <div class="w-10 h-5 bg-surface-overlay/15 rounded-full" />
                            </div>
                            <div class="flex justify-between items-center">
                                <div class="h-2.5 w-16 bg-surface-overlay/15 rounded" />
                                <div class="h-[3px] w-12 bg-surface-overlay/15 rounded-full" />
                            </div>
                        </div>
                    </div>
                }
            }).collect_view()}
        </div>
    }
}
