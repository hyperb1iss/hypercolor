//! Devices page: every device in groups that say what needs doing, with
//! one device's detail open beside the list, or over it on a narrow page.
//!
//! The open device lives in the URL (`?device=<id>`), so the browser's back
//! button closes it and a link can point at it.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_leptos_ext::prelude::sleep;
use hypercolor_types::scene::ZoneRole;
use leptos::ev;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_query_map};
use wasm_bindgen::JsCast;

use crate::api::DeviceSummary;
use crate::app::{DevicesContext, WsContext};
use crate::components::delete_simulator_modal::DeleteSimulatorModal;
use crate::components::device_card::identity::{
    DeviceEntry, DeviceGroup, Remedy, device_screen, device_titles, grouped_entries, scene_outputs,
    standing, updates_failing,
};
use crate::components::device_card::{
    ACTION_BUTTON, DeviceCard, Identify, brand_name, card_dom_id,
};
use crate::components::device_detail::{DeviceDetail, set_device_enabled};
use crate::components::device_pairing_modal::{DevicePairingModal, ForgetCredentialsModal};
use crate::components::empty_state::EmptyState;
use crate::components::page_header::{HeaderToolbar, HeaderTrailing, PageAccent, PageHeader};
use crate::components::page_search_bar::PageSearchBar;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::silk_select::SilkSelect;
use crate::components::software_conflict_banner::{SoftwareConflictBanner, SoftwareConflictsState};
use crate::device_metrics::DeviceMetricsStore;
use crate::display_preview_state::use_display_previews;
use crate::icons::*;
use crate::software_conflicts::device_hints;
use crate::toasts;
use crate::zones::ZonesContext;
use crate::zones::surface::zone_display_name;

/// Query parameter naming the open device.
const DEVICE_PARAM: &str = "device";

/// Element id of the scrolling list, for keeping the open device in view.
const LIST_ID: &str = "devices-list";

/// The daemon gives a scan ten seconds. Past this its end is not coming,
/// say because the event was lost with the connection.
const SCAN_LIMIT: Duration = Duration::from_secs(15);

/// The columns cards fall into: as many as fit, never narrower than a name
/// and its action need.
const CARD_GRID: &str = "grid grid-cols-[repeat(auto-fill,minmax(min(100%,290px),1fr))] gap-2.5";

/// The app-root path that opens `device`, or the plain list.
fn devices_path(device: Option<&str>) -> String {
    device.map_or_else(
        || "/devices".to_owned(),
        |id| {
            format!(
                "/devices?{DEVICE_PARAM}={}",
                crate::control_surface_api::path_segment(id)
            )
        },
    )
}

/// Every device as the page shows it, joined with the live scene.
fn device_entries(
    devices: Vec<DeviceSummary>,
    scene: Option<&crate::api::SceneDocument>,
) -> Vec<DeviceEntry> {
    let mut zones = HashMap::<&str, Vec<String>>::new();
    for zone in scene.iter().flat_map(|scene| &scene.zones) {
        if zone.role == ZoneRole::Display {
            continue;
        }
        let label = zone_display_name(&zone.name, zone.role);
        for member in &zone.members {
            let held = zones.entry(member.device_id.as_str()).or_default();
            if !held.contains(&label) {
                held.push(label.clone());
            }
        }
    }
    let mut titles = device_titles(&devices, &scene_outputs(scene));
    devices
        .into_iter()
        .filter_map(|device| {
            Some(DeviceEntry {
                title: titles.remove(&device.id)?,
                standing: standing(&device),
                brand: brand_name(&device),
                zones: scene.map(|_| {
                    zones
                        .get(device.layout_device_id.as_str())
                        .cloned()
                        .unwrap_or_default()
                }),
                device,
            })
        })
        .collect()
}

/// Scroll the list just far enough to show the card of `device_id`. Opening
/// a device beside the list narrows it, which moves every card.
fn reveal_card(device_id: String) {
    request_animation_frame(move || {
        let Some(document) = browser_document() else {
            return;
        };
        let (Some(list), Some(card)) = (
            document.get_element_by_id(LIST_ID),
            document.get_element_by_id(&card_dom_id(&device_id)),
        ) else {
            return;
        };
        let (view, card) = (
            list.get_bounding_client_rect(),
            card.get_bounding_client_rect(),
        );
        let margin = 16.0;
        let shift = if card.top() < view.top() {
            card.top() - view.top() - margin
        } else if card.bottom() > view.bottom() {
            card.bottom() - view.bottom() + margin
        } else {
            return;
        };
        #[allow(clippy::cast_possible_truncation)]
        list.set_scroll_top(list.scroll_top() + shift as i32);
    });
}

fn focus_card(device_id: &str) {
    if let Some(card) = browser_document()
        .and_then(|document| document.get_element_by_id(&card_dom_id(device_id)))
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = card.focus();
    }
}

/// Whether a dialog is open above the page. Its own Escape comes first.
fn dialog_open() -> bool {
    browser_document()
        .and_then(|document| {
            document
                .query_selector("[role='dialog'][aria-modal='true']")
                .ok()
        })
        .flatten()
        .is_some()
}

// ── Page ────────────────────────────────────────────────────────────────────

#[component]
pub fn DevicesPage() -> impl IntoView {
    let ctx = expect_context::<DevicesContext>();
    let ws_ctx = expect_context::<WsContext>();
    let zones_ctx = expect_context::<ZonesContext>();
    let metrics = use_context::<DeviceMetricsStore>();
    let identify = Identify::new();

    // The daemon streams per-device telemetry only while someone reads it.
    // The page does, to tell a device that is connected from one that is
    // connected and not taking its updates.
    ws_ctx
        .set_device_metrics_consumers
        .update(|n| *n = n.saturating_add(1));
    on_cleanup(move || {
        ws_ctx
            .set_device_metrics_consumers
            .update(|n| *n = n.saturating_sub(1));
    });

    // ── What there is ───────────────────────────────────────────────────
    let entries = Memo::new(move |_| {
        let devices = ctx.devices_resource.get()?;
        Some(devices.map_err(|error| error.to_string()).map(|devices| {
            zones_ctx
                .active_scene
                .with(|scene| device_entries(devices, scene.as_ref()))
        }))
    });
    let listed = Memo::new(move |_| {
        entries.with(|entries| match entries {
            Some(Ok(entries)) => entries.clone(),
            _ => Vec::new(),
        })
    });
    let by_id = Memo::new(move |_| {
        listed.with(|entries| {
            entries
                .iter()
                .map(|entry| (entry.device.id.clone(), entry.clone()))
                .collect::<HashMap<_, _>>()
        })
    });
    let entry_for =
        move |id: String| Memo::new(move |_| by_id.with(|entries| entries.get(&id).cloned()));

    // ── What is shown ───────────────────────────────────────────────────
    let (search, set_search) = signal(String::new());
    let brand = RwSignal::new(String::new());
    let brands = Memo::new(move |_| {
        listed.with(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.brand.clone())
                .collect::<BTreeSet<_>>()
        })
    });
    let groups = Memo::new(move |_| {
        let query = search.get();
        let brand = brand.get();
        let shown = listed.with(|entries| {
            entries
                .iter()
                .filter(|entry| brand.is_empty() || entry.brand.as_deref() == Some(brand.as_str()))
                .filter(|entry| entry.matches(&query))
                .cloned()
                .collect()
        });
        grouped_entries(shown)
            .into_iter()
            .map(|(group, entries)| {
                let ids = entries
                    .into_iter()
                    .map(|entry| entry.device.id)
                    .collect::<Vec<_>>();
                (group, ids)
            })
            .collect::<Vec<_>>()
    });
    let shown_count = Memo::new(move |_| {
        groups.with(|groups| groups.iter().map(|(_, ids)| ids.len()).sum::<usize>())
    });

    // ── What is wrong with it ───────────────────────────────────────────
    let conflicts = expect_context::<SoftwareConflictsState>();
    // A program that claims every device is the banner's to report. On the
    // cards it would repeat one sentence down the whole page.
    let card_hints = Memo::new(move |_| {
        let claims_some = conflicts
            .visible()
            .get()
            .into_iter()
            .filter(|conflict| !conflict.all_drivers)
            .collect::<Vec<_>>();
        conflict_hints(ctx, &claims_some)
    });
    let detail_hints = Memo::new(move |_| {
        conflicts
            .visible()
            .with(|visible| conflict_hints(ctx, visible))
    });
    let failing = move |id: String| {
        let state = metrics.map(|metrics| metrics.entry_for(id));
        Memo::new(move |_| {
            state.is_some_and(|state| {
                state.with(|state| {
                    state
                        .as_ref()
                        .is_some_and(|state| updates_failing(&state.current))
                })
            })
        })
    };
    let trouble_for = move |id: String, hints: Memo<HashMap<String, String>>| {
        let failing = failing(id.clone());
        Signal::derive(move || {
            hints.with(|hints| hints.get(&id).cloned()).or_else(|| {
                failing
                    .get()
                    .then(|| "Connected, but not taking updates".to_owned())
            })
        })
    };

    // ── Live pictures of the screens ────────────────────────────────────
    use_display_previews(
        ws_ctx,
        Signal::derive(move || {
            listed.with(|entries| {
                entries
                    .iter()
                    .filter(|entry| entry.standing.group == DeviceGroup::Connected)
                    .filter(|entry| device_screen(&entry.device).is_some())
                    .map(|entry| entry.device.id.clone())
                    .collect()
            })
        }),
    );

    // ── The open device ─────────────────────────────────────────────────
    let query = use_query_map();
    let selected = Memo::new(move |_| {
        query
            .with(|query| query.get(DEVICE_PARAM))
            .filter(|id| !id.is_empty())
    });
    let navigate = StoredValue::new_local(use_navigate());
    // Whether the list is the page before this one, so closing can step
    // back to it instead of leaving a second copy in the history.
    let opened_from_list = StoredValue::new(false);
    let go = move |device: Option<&str>, replace: bool| {
        let path = devices_path(device);
        navigate.with_value(|navigate| {
            navigate(
                &path,
                NavigateOptions {
                    replace,
                    scroll: false,
                    ..NavigateOptions::default()
                },
            );
        });
    };
    let close_detail = move || {
        if selected.with_untracked(Option::is_none) {
            return;
        }
        let stepped_back = opened_from_list.get_value()
            && web_sys::window()
                .and_then(|window| window.history().ok())
                .is_some_and(|history| history.back().is_ok());
        opened_from_list.set_value(false);
        if !stepped_back {
            go(None, true);
        }
    };
    let on_select = Callback::new(move |id: String| match selected.get_untracked() {
        Some(open) if open == id => close_detail(),
        Some(_) => go(Some(&id), true),
        None => {
            opened_from_list.set_value(true);
            go(Some(&id), false);
        }
    });
    // On a followed link the device is open before the list has arrived.
    let has_cards = Memo::new(move |_| shown_count.get() > 0);
    Effect::new(move |_| {
        if let Some(id) = selected.get()
            && has_cards.get()
        {
            reveal_card(id);
        }
    });
    Effect::new(move |closed: Option<Option<String>>| {
        let open = selected.get();
        if open.is_none() {
            opened_from_list.set_value(false);
            // However it closed, focus returns to the card it came from.
            if let Some(id) = closed.flatten() {
                request_animation_frame(move || focus_card(&id));
            }
        }
        open
    });

    // Leptos 0.8 never removes a window listener on its own.
    let escape = window_event_listener(ev::keydown, move |ev| {
        if ev.key() == "Escape" && !ev.default_prevented() && !dialog_open() {
            close_detail();
        }
    });
    on_cleanup(move || escape.remove());

    // ── Actions ─────────────────────────────────────────────────────────
    let (pairing_device, set_pairing_device) = signal(None::<DeviceSummary>);
    let (forget_device, set_forget_device) = signal(None::<DeviceSummary>);
    let (delete_sim_device, set_delete_sim_device) = signal(None::<DeviceSummary>);
    let device_named = move |id: &str| {
        by_id.with_untracked(|entries| {
            entries.get(id).map(|entry| {
                // The dialogs name the device the way the page does.
                let mut device = entry.device.clone();
                device.name.clone_from(&entry.title.title);
                device
            })
        })
    };
    let on_remedy = Callback::new(move |(id, remedy): (String, Remedy)| match remedy {
        Remedy::Pair | Remedy::PairAgain => set_pairing_device.set(device_named(&id)),
        Remedy::TurnOn => set_device_enabled(ctx.devices_resource, id, true),
    });
    let on_forget = Callback::new(move |id: String| set_forget_device.set(device_named(&id)));
    let on_delete_simulator =
        Callback::new(move |id: String| set_delete_sim_device.set(device_named(&id)));

    let scanning = use_scan(ctx, ws_ctx);
    let scan_label = move || {
        if scanning.active.get() {
            "Scanning"
        } else {
            "Scan"
        }
    };

    view! {
        <div class="@container relative flex h-full flex-col">
            <div class=("@max-[760px]:invisible", move || selected.get().is_some())>
                <PageHeader icon=LuCpu title="Devices" accent=PageAccent::Cyan>
                    <HeaderTrailing slot>
                        <span class="shrink-0 text-caption text-fg-tertiary tabular-nums">
                            {move || {
                                let total = listed.with(Vec::len);
                                let shown = shown_count.get();
                                match (shown == total, total) {
                                    (_, 0) => String::new(),
                                    (true, 1) => "1 device".to_owned(),
                                    (true, _) => format!("{total} devices"),
                                    (false, _) => format!("{shown} of {total}"),
                                }
                            }}
                        </span>
                        <button
                            type="button"
                            class=ACTION_BUTTON
                            title="Look for new devices"
                            prop:disabled=move || scanning.active.get()
                            on:click=move |_| scanning.start()
                        >
                            <span class="inline-flex" class=("animate-spin", move || scanning.active.get())>
                                <Icon icon=LuRefreshCw width="12px" height="12px" />
                            </span>
                            {scan_label}
                        </button>
                    </HeaderTrailing>
                    <HeaderToolbar slot>
                        <PageSearchBar
                            placeholder="Search devices"
                            value=search
                            set_value=set_search
                        />
                        {move || (brands.with(BTreeSet::len) > 1).then(|| view! {
                            <div class="w-32 shrink-0 sm:w-44">
                                <SilkSelect
                                    value=brand
                                    options=Signal::derive(move || {
                                        std::iter::once((String::new(), "All brands".to_owned()))
                                            .chain(brands.get().into_iter().map(|name| (name.clone(), name)))
                                            .collect::<Vec<_>>()
                                    })
                                    on_change=Callback::new(move |next| brand.set(next))
                                    aria_label="Brand"
                                    class="border border-edge-subtle bg-surface-overlay/60 px-3 py-1.5 text-sm text-fg-primary"
                                />
                            </div>
                        })}
                    </HeaderToolbar>
                </PageHeader>
            </div>

            <div class="flex min-h-0 flex-1">
                <div
                    id=LIST_ID
                    class="ambient-scroll page-scroll min-w-0 flex-1 overflow-y-auto px-4 pb-6 pt-4 md:px-6"
                    class=("@max-[760px]:invisible", move || selected.get().is_some())
                    style:--ambient-hue=crate::ambient::hue_style()
                >
                    <SoftwareConflictBanner state=conflicts />
                    {move || {
                        // Rebuilt only when the page changes shape: loading,
                        // failed, nothing found, nothing matching, or a list.
                        match page_state(entries, shown_count).get() {
                            PageState::Loading => view! { <LoadingList /> }.into_any(),
                            PageState::Failed(error) => view! {
                                <EmptyState icon=LuTriangleAlert title="Could not load your devices" hint=error>
                                    <button type="button" class=ACTION_BUTTON on:click=move |_| ctx.devices_resource.refetch()>
                                        "Try again"
                                    </button>
                                </EmptyState>
                            }.into_any(),
                            PageState::Empty => view! {
                                <EmptyState
                                    icon=LuCpu
                                    title="No devices yet"
                                    hint="Plug in your hardware or put your smart lights on this network, then scan."
                                >
                                    <button
                                        type="button"
                                        class=ACTION_BUTTON
                                        prop:disabled=move || scanning.active.get()
                                        on:click=move |_| scanning.start()
                                    >
                                        {scan_label}
                                    </button>
                                </EmptyState>
                            }.into_any(),
                            PageState::NoMatch => view! {
                                <EmptyState icon=LuSearch title="No devices match" hint="Try a shorter search or another brand.">
                                    <button
                                        type="button"
                                        class=ACTION_BUTTON
                                        on:click=move |_| {
                                            set_search.set(String::new());
                                            brand.set(String::new());
                                        }
                                    >
                                        "Show all devices"
                                    </button>
                                </EmptyState>
                            }.into_any(),
                            PageState::Listed => view! {
                                <For
                                    each=move || groups.get().into_iter().map(|(group, _)| group)
                                    key=|group| *group
                                    children=move |group| {
                                        let ids = Memo::new(move |_| {
                                            groups.with(|groups| {
                                                groups
                                                    .iter()
                                                    .find(|(shown, _)| *shown == group)
                                                    .map(|(_, ids)| ids.clone())
                                                    .unwrap_or_default()
                                            })
                                        });
                                        view! {
                                            <section class="mb-6 last:mb-0" aria-label=group.heading()>
                                                <h2 class=format!(
                                                    "mb-2.5 flex items-baseline gap-2 {}",
                                                    label_class(LabelSize::Small, LabelTone::Strong),
                                                )>
                                                    {group.heading()}
                                                    <span class="font-normal text-fg-tertiary tabular-nums">
                                                        {move || ids.with(Vec::len)}
                                                    </span>
                                                </h2>
                                                <div class=CARD_GRID>
                                                    <For
                                                        each=move || ids.get()
                                                        key=Clone::clone
                                                        children=move |id| {
                                                            let is_open = {
                                                                let id = id.clone();
                                                                Memo::new(move |_| selected.with(|open| open.as_ref() == Some(&id)))
                                                            };
                                                            view! {
                                                                <DeviceCard
                                                                    entry=entry_for(id.clone())
                                                                    trouble=trouble_for(id.clone(), card_hints)
                                                                    device_id=id
                                                                    is_selected=is_open
                                                                    on_select=on_select
                                                                    on_remedy=on_remedy
                                                                    identify=identify
                                                                    show_zone=zones_ctx.multi_zone
                                                                />
                                                            }
                                                        }
                                                    />
                                                </div>
                                            </section>
                                        }
                                    }
                                />
                            }.into_any(),
                        }
                    }}
                    <crate::components::unclaimed_hardware::UnclaimedHardware />
                </div>

                {move || selected.get().map(|id| view! {
                    <aside
                        class="absolute inset-0 z-30 overflow-y-auto bg-surface-base scrollbar-dropdown animate-enter-fade \
                               @min-[760px]:static @min-[760px]:z-auto @min-[760px]:w-[clamp(360px,36%,460px)] \
                               @min-[760px]:shrink-0 @min-[760px]:border-l @min-[760px]:border-edge-subtle \
                               @min-[760px]:bg-surface-raised"
                        aria-label="Device details"
                    >
                        <DeviceDetail
                            entry=entry_for(id.clone())
                            loading=Signal::derive(move || entries.with(Option::is_none))
                            trouble=trouble_for(id.clone(), detail_hints)
                            device_id=id
                            identify=identify
                            on_close=Callback::new(move |()| close_detail())
                            on_remedy=on_remedy
                            on_forget=on_forget
                            on_delete_simulator=on_delete_simulator
                        />
                    </aside>
                })}
            </div>

            {move || pairing_device.get().map(|dev| view! {
                <DevicePairingModal
                    device=dev
                    on_close=Callback::new(move |()| set_pairing_device.set(None))
                    on_paired=Callback::new(move |paired_id: String| {
                        // An answer that arrives after its dialog closed must
                        // not close the one opened since for another device.
                        if pairing_device.get_untracked().is_some_and(|dev| dev.id == paired_id) {
                            set_pairing_device.set(None);
                        }
                    })
                />
            })}
            {move || forget_device.get().map(|dev| view! {
                <ForgetCredentialsModal
                    device=dev
                    on_close=Callback::new(move |()| set_forget_device.set(None))
                    on_forgot=Callback::new(move |forgot_id: String| {
                        if forget_device.get_untracked().is_some_and(|dev| dev.id == forgot_id) {
                            set_forget_device.set(None);
                        }
                    })
                />
            })}
            {move || delete_sim_device.get().map(|dev| view! {
                <DeleteSimulatorModal
                    device=dev
                    on_close=Callback::new(move |()| set_delete_sim_device.set(None))
                    on_deleted=Callback::new(move |deleted_id: String| {
                        if delete_sim_device.get_untracked().is_some_and(|dev| dev.id == deleted_id) {
                            set_delete_sim_device.set(None);
                        }
                        if selected.get_untracked().as_deref() == Some(deleted_id.as_str()) {
                            close_detail();
                        }
                    })
                />
            })}
        </div>
    }
}

/// The hint for every device that one of `conflicts` competes for.
fn conflict_hints(
    ctx: DevicesContext,
    conflicts: &[crate::api::SoftwareConflict],
) -> HashMap<String, String> {
    if conflicts.is_empty() {
        return HashMap::new();
    }
    ctx.devices_resource
        .get()
        .and_then(Result::ok)
        .map(|devices| device_hints(&devices, conflicts))
        .unwrap_or_default()
}

// ── Page states ─────────────────────────────────────────────────────────────

#[derive(Clone, PartialEq, Eq)]
enum PageState {
    Loading,
    Failed(String),
    Empty,
    NoMatch,
    Listed,
}

fn page_state(
    entries: Memo<Option<Result<Vec<DeviceEntry>, String>>>,
    shown: Memo<usize>,
) -> Memo<PageState> {
    Memo::new(move |_| {
        entries.with(|entries| match entries {
            None => PageState::Loading,
            Some(Err(error)) => PageState::Failed(error.clone()),
            Some(Ok(entries)) if entries.is_empty() => PageState::Empty,
            Some(Ok(_)) if shown.get() == 0 => PageState::NoMatch,
            Some(Ok(_)) => PageState::Listed,
        })
    })
}

#[component]
fn LoadingList() -> impl IntoView {
    view! {
        <div class=CARD_GRID role="status" aria-label="Loading devices">
            {(0..9).map(|_| view! {
                <div class="flex h-[70px] animate-pulse items-center gap-3 rounded-lg border border-edge-subtle bg-surface-overlay px-3">
                    <div class="h-10 w-10 rounded-lg bg-surface-hover/60" />
                    <div class="flex-1 space-y-2">
                        <div class="h-3 w-2/3 rounded bg-surface-hover/60" />
                        <div class="h-2.5 w-1/2 rounded bg-surface-hover/40" />
                    </div>
                </div>
            }).collect_view()}
        </div>
    }
}

// ── Scan ────────────────────────────────────────────────────────────────────

/// A device scan in flight.
#[derive(Clone, Copy)]
struct Scan {
    active: RwSignal<bool>,
    /// Which scan is running, so an earlier one's time limit can't end it.
    run: StoredValue<u64>,
    devices: LocalResource<crate::api::ApiResult<Vec<DeviceSummary>>>,
}

/// The daemon answers a scan request at once and reports its end as an
/// event, so the button stays busy until that event arrives.
fn use_scan(ctx: DevicesContext, ws: WsContext) -> Scan {
    let scan = Scan {
        active: RwSignal::new(false),
        run: StoredValue::new(0),
        devices: ctx.devices_resource,
    };
    Effect::new(move |_| {
        let finished = ws.last_device_event.with(|event| {
            event
                .as_ref()
                .is_some_and(|event| event.event_type == "device_discovery_completed")
        });
        if finished && scan.active.get_untracked() {
            scan.active.set(false);
            scan.devices.refetch();
            toasts::toast_info("Scan finished");
        }
    });
    scan
}

impl Scan {
    fn start(self) {
        if self.active.get_untracked() {
            return;
        }
        self.active.set(true);
        self.run.update_value(|run| *run += 1);
        let run = self.run.get_value();
        leptos::task::spawn_local(async move {
            let asked = crate::api::discover_devices().await;
            let failed = asked.is_err();
            if let Err(error) = asked {
                toasts::toast_error(&format!("Could not scan: {error}"));
            } else {
                sleep(SCAN_LIMIT).await;
            }
            let still_running = self.run.try_get_value() == Some(run)
                && self.active.try_get_untracked().unwrap_or(false);
            if still_running {
                self.active.set(false);
                // No word of its end. What it found so far still counts.
                if !failed {
                    self.devices.refetch();
                }
            }
        });
    }
}
