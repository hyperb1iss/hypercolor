//! The dashboard's rig panel: what every zone shows, and which devices are
//! not getting it.
//!
//! The preview shows one zone at a time, and the status line only counts
//! devices. This panel answers the rest at a glance and changes nothing
//! itself: zones are edited in Studio and devices on their own page.

use leptos::prelude::*;
use leptos_router::components::A;

use crate::app::{DevicesContext, EffectsContext, WsContext};
use crate::components::device_card::identity::plain_name;
use crate::components::zone_now_playing::{SceneSuffix, ZoneBrightness};
use crate::components::zone_tabs::{OFF_DIM, ZoneDot};
use crate::zones::ZonesContext;
use crate::zones::brightness::brightness_percent;

use super::panel_card::PanelCard;

/// Where a device stands, in the order the panel lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceStanding {
    Connected,
    Reconnecting,
    NotConnected,
    /// Turned off by hand, so nothing is missing.
    TurnedOff,
}

impl DeviceStanding {
    /// The standing behind a device's status word. A word this build does
    /// not know is not a connection.
    #[must_use]
    pub fn of(status: &str) -> Self {
        match status.to_ascii_lowercase().as_str() {
            "connected" | "active" => Self::Connected,
            "reconnecting" => Self::Reconnecting,
            "disabled" => Self::TurnedOff,
            _ => Self::NotConnected,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::Reconnecting => "Reconnecting",
            Self::NotConnected => "Not connected",
            Self::TurnedOff => "Turned off",
        }
    }

    const fn dot_class(self) -> &'static str {
        match self {
            Self::Connected => "bg-status-success",
            Self::Reconnecting => "bg-status-warning",
            Self::NotConnected | Self::TurnedOff => "border border-edge-strong",
        }
    }
}

/// How many of the devices in use are connected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeviceTally {
    pub connected: usize,
    /// Every device not turned off by hand.
    pub in_use: usize,
}

/// Count devices from their status words.
#[must_use]
pub fn device_tally<'a>(statuses: impl IntoIterator<Item = &'a str>) -> DeviceTally {
    let mut tally = DeviceTally::default();
    for standing in statuses.into_iter().map(DeviceStanding::of) {
        tally.connected += usize::from(standing == DeviceStanding::Connected);
        tally.in_use += usize::from(standing != DeviceStanding::TurnedOff);
    }
    tally
}

/// The names of the devices that are not connected, by standing, in the
/// order they arrived. Connected ones are only counted, by [`DeviceTally`].
#[must_use]
pub fn devices_apart<'a, N: Into<String>>(
    devices: impl IntoIterator<Item = (N, &'a str)>,
) -> Vec<(DeviceStanding, Vec<String>)> {
    let mut apart = std::collections::BTreeMap::<DeviceStanding, Vec<String>>::new();
    for (name, status) in devices {
        let standing = DeviceStanding::of(status);
        if standing != DeviceStanding::Connected {
            apart.entry(standing).or_default().push(name.into());
        }
    }
    apart.into_iter().collect()
}

#[component]
pub(super) fn RigPanel() -> impl IntoView {
    let zones = expect_context::<ZonesContext>();
    let title = "Zones and devices";
    view! {
        <PanelCard title=title>
            <div class=move || if zones.multi_zone.get() {
                "grid gap-x-8 gap-y-4 @xl:grid-cols-2"
            } else {
                "grid"
            }>
                // One zone is the whole rig, and the preview above names it.
                <Show when=move || zones.multi_zone.get()>
                    <ZoneList />
                </Show>
                <DeviceList />
            </div>
        </PanelCard>
    }
}

const ROW_CLASS: &str = "flex min-h-8 items-center gap-2.5 text-xs";
const LINK_CLASS: &str = "relative touch-hit -ml-1 inline-flex rounded px-1 text-xs text-accent \
                          transition-colors hover:text-accent-hover";

#[component]
fn ZoneList() -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let zones = expect_context::<ZonesContext>();
    let ws = expect_context::<WsContext>();
    let brightness = expect_context::<ZoneBrightness>();
    let ids = Memo::new(move |_| {
        fx.zone_effects.with(|states| {
            states
                .iter()
                .map(|state| state.zone.id.clone())
                .collect::<Vec<_>>()
        })
    });

    view! {
        <div class="min-w-0">
            <ul>
                <For each=move || ids.get() key=|id| id.clone() let:id>
                    {
                        let id = StoredValue::new(id);
                        let state = Memo::new(move |_| {
                            fx.zone_effects.with(|states| {
                                states
                                    .iter()
                                    .find(|state| id.with_value(|id| *id == state.zone.id))
                                    .cloned()
                            })
                        });
                        let enabled = move || state.with(|state| {
                            state.as_ref().is_some_and(|state| state.zone.enabled)
                        });
                        let shows = move || state
                            .with(|state| state.as_ref().and_then(|state| state.stack_label()))
                            .unwrap_or_else(|| "No effect".to_owned());
                        let level = move || {
                            if !enabled() {
                                "Off".to_owned()
                            } else if ws.output_paused.get() {
                                "Paused".to_owned()
                            } else {
                                let percent =
                                    id.with_value(|id| brightness_percent(brightness.shown(id)));
                                format!("{percent}%")
                            }
                        };
                        let scene = Signal::derive(move || id.with_value(|id| zones.other_scene(id)));
                        view! {
                            <li class=ROW_CLASS class=(OFF_DIM, move || !enabled())>
                                <ZoneDot color=Signal::derive(move || {
                                    state.with(|state| state.as_ref().and_then(|state| state.zone.color.clone()))
                                }) />
                                <span class="w-1/3 max-w-40 shrink-0 truncate font-medium text-fg-primary">
                                    {move || state.with(|state| {
                                        state.as_ref().map(|state| state.zone.name.clone())
                                    })}
                                </span>
                                <span class="min-w-0 flex-1 truncate text-fg-secondary">
                                    {shows}
                                    <SceneSuffix name=scene />
                                </span>
                                <span class="shrink-0 tabular-nums text-fg-secondary">{level}</span>
                            </li>
                        }
                    }
                </For>
            </ul>
            <A href=crate::route_ui::route_href("/studio") attr:class=LINK_CLASS>
                "Edit zones in Studio"
            </A>
        </div>
    }
}

#[component]
fn DeviceList() -> impl IntoView {
    let devices = expect_context::<DevicesContext>().devices_resource;
    let row = |dot: &'static str, label: String, names: String| {
        let title = names.clone();
        view! {
            <li class=ROW_CLASS>
                <span class=format!("h-2 w-2 shrink-0 rounded-full {dot}") aria-hidden="true" />
                <span class="shrink-0 text-fg-primary">{label}</span>
                <span class="min-w-0 flex-1 truncate text-fg-secondary" title=title>{names}</span>
            </li>
        }
    };
    view! {
        <div class="min-w-0">
            {move || match devices.get() {
                None => view! {
                    <p class=format!("{ROW_CLASS} text-fg-tertiary")>"Looking for devices"</p>
                }.into_any(),
                Some(Err(_)) => view! {
                    <p class=format!("{ROW_CLASS} text-fg-secondary")>
                        "The device list did not load."
                        <button
                            type="button"
                            class="relative touch-hit rounded px-1 text-accent transition-colors hover:text-accent-hover"
                            on:click=move |_| devices.refetch()
                        >
                            "Try again"
                        </button>
                    </p>
                }.into_any(),
                Some(Ok(list)) if list.is_empty() => view! {
                    <p class=format!("{ROW_CLASS} text-fg-secondary")>"No devices found yet."</p>
                }.into_any(),
                Some(Ok(list)) => {
                    let tally = device_tally(list.iter().map(|device| device.status.as_str()));
                    let apart = devices_apart(
                        list.iter().map(|device| (
                            plain_name(&device.name, &device.connection),
                            device.status.as_str(),
                        )),
                    );
                    view! {
                        <ul>
                            {(tally.connected > 0).then(|| row(
                                DeviceStanding::Connected.dot_class(),
                                format!("{} connected", tally.connected),
                                String::new(),
                            ))}
                            {apart
                                .into_iter()
                                .map(|(standing, names)| row(
                                    standing.dot_class(),
                                    standing.label().to_owned(),
                                    names.join(", "),
                                ))
                                .collect_view()}
                        </ul>
                    }.into_any()
                }
            }}
            <A href=crate::route_ui::route_href("/devices") attr:class=LINK_CLASS>
                "Open Devices"
            </A>
        </div>
    }
}
