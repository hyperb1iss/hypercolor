//! One device's detail: what it is, how it is doing, and its settings.
//!
//! The page docks it beside the list when there is room and lays it over
//! the list when there is not, so it carries both a back button and a close
//! button, and the page's width picks one. Facts nobody acts on stay folded
//! under "Connection and diagnostics".

mod diagnostics;
mod name;

use hypercolor_types::scene::ZoneRole;
use leptos::prelude::*;
use leptos_icons::Icon;
use leptos_use_fn_debounce_throttle::use_throttle_fn_with_arg;

use self::diagnostics::Diagnostics;
use self::name::DeviceName;
use crate::api::{self, ApiResult, DeviceAuthState, DeviceSummary};
use crate::app::DevicesContext;
use crate::components::attachment_panel::WiringPanel;
use crate::components::device_card::identity::{
    DeviceEntry, DeviceGroup, Remedy, can_identify, device_screen, kind_summary,
};
use crate::components::device_card::{
    ACCENT_BUTTON, ACTION_BUTTON, DANGER_BUTTON, DeviceMark, DeviceScreenView, ICON_BUTTON,
    Identify, IdentifyButton, Switch,
};
use crate::components::device_driver_controls::DeviceDriverControls;
use crate::components::empty_state::EmptyState;
use crate::components::mounting_select::MountingSelect;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::value_slider::{ValueFormat, ValueRange, ValueSlider};
use crate::icons::*;
use crate::route_ui::route_href;
use crate::toasts;
use crate::zones::ZonesContext;

type DevicesResource = LocalResource<ApiResult<Vec<DeviceSummary>>>;

/// Address of Studio's editor at any width.
const STUDIO: &str = "/studio?view=editor";
/// Address of Studio's screens at any width.
const STUDIO_SCREENS: &str = "/studio?view=editor&surface=screens";

/// Turn a device on or off, and say so if that fails.
pub fn set_device_enabled(devices: DevicesResource, id: String, enabled: bool) {
    leptos::task::spawn_local(async move {
        let change = api::UpdateDeviceRequest {
            enabled: Some(enabled),
            ..api::UpdateDeviceRequest::default()
        };
        if let Err(error) = api::update_device(&id, &change).await {
            let verb = if enabled { "on" } else { "off" };
            toasts::toast_error(&format!("Could not turn this device {verb}: {error}"));
        }
        devices.refetch();
    });
}

#[component]
pub fn DeviceDetail(
    #[prop(into)] entry: Signal<Option<DeviceEntry>>,
    /// Whether the device list has yet to arrive.
    #[prop(into)]
    loading: Signal<bool>,
    device_id: String,
    identify: Identify,
    /// What is wrong right now, beyond what the device itself reports.
    #[prop(into)]
    trouble: Signal<Option<String>>,
    on_close: Callback<()>,
    on_remedy: Callback<(String, Remedy)>,
    on_forget: Callback<String>,
    on_delete_simulator: Callback<String>,
) -> impl IntoView {
    let known = Memo::new(move |_| entry.with(Option::is_some));
    let back = NodeRef::<leptos::html::Button>::new();
    // Over the list, the detail is a new page and takes focus. Beside it,
    // the button is not rendered, this does nothing, and focus stays on the
    // card.
    Effect::new(move |_| {
        if let Some(back) = back.get() {
            let _ = back.focus();
        }
    });

    view! {
        <div class="sticky top-0 z-10 flex h-12 items-center border-b border-edge-subtle bg-surface-base px-2 @min-[760px]:hidden">
            <button
                node_ref=back
                type="button"
                class="glow-ring inline-flex min-h-11 cursor-pointer items-center gap-1 rounded-lg pl-1 pr-3 text-sm text-fg-secondary hover:text-fg-primary"
                on:click=move |_| on_close.run(())
            >
                <Icon icon=LuChevronLeft width="18px" height="18px" />
                "Devices"
            </button>
        </div>
        {move || if known.get() {
            view! {
                <KnownDevice
                    entry=entry
                    device_id=device_id.clone()
                    identify=identify
                    trouble=trouble
                    on_close=on_close
                    on_remedy=on_remedy
                    on_forget=on_forget
                    on_delete_simulator=on_delete_simulator
                />
            }.into_any()
        } else if loading.get() {
            view! {
                <p class="px-4 py-6 text-sm text-fg-tertiary" role="status">"Loading"</p>
            }.into_any()
        } else {
            view! {
                <EmptyState
                    icon=LuCpu
                    title="This device is gone"
                    hint="It was removed, or this link is from another installation."
                >
                    <button type="button" class=ACTION_BUTTON on:click=move |_| on_close.run(())>
                        "See all devices"
                    </button>
                </EmptyState>
            }.into_any()
        }}
    }
}

/// The detail of a device the list holds. Built once per device: each part
/// follows `entry` on its own, so an update to the list never takes an
/// unsaved edit with it.
#[component]
fn KnownDevice(
    entry: Signal<Option<DeviceEntry>>,
    device_id: String,
    identify: Identify,
    trouble: Signal<Option<String>>,
    on_close: Callback<()>,
    on_remedy: Callback<(String, Remedy)>,
    on_forget: Callback<String>,
    on_delete_simulator: Callback<String>,
) -> impl IntoView {
    let device = Memo::new(move |_| entry.with(|entry| entry.as_ref().map(|e| e.device.clone())));
    let title = Memo::new(move |_| {
        entry.with(|entry| {
            entry
                .as_ref()
                .map_or_else(String::new, |entry| entry.title.title.clone())
        })
    });
    let group = Memo::new(move |_| entry.with(|e| e.as_ref().map(|e| e.standing.group)));
    let id = StoredValue::new(device_id);
    let is_simulator = Memo::new(move |_| {
        device.with(|d| {
            d.as_ref()
                .is_some_and(|d| d.origin.driver_id == "simulator")
        })
    });
    let is_paired = Memo::new(move |_| {
        device.with(|device| {
            device
                .as_ref()
                .and_then(|device| device.auth.as_ref())
                .is_some_and(|auth| {
                    matches!(
                        auth.state,
                        DeviceAuthState::Configured | DeviceAuthState::Error
                    )
                })
        })
    });
    // Its lights and options are worth showing once it can be reached or has
    // been before. One waiting to be paired has reported none.
    let has_settings = Memo::new(move |_| {
        group.get() != Some(DeviceGroup::Attention)
            || device.with(|device| device.as_ref().is_some_and(|d| !d.segments.is_empty()))
    });

    view! {
        <div class="divide-y divide-edge-subtle pb-4">
            <header class="space-y-3 px-4 py-4">
                <div class="flex items-start gap-3">
                    {move || device.get().map(|device| view! {
                        <DeviceMark device=device quiet=!matches!(
                            group.get(),
                            Some(DeviceGroup::Connected | DeviceGroup::Attention)
                        ) />
                    })}
                    <div class="min-w-0 flex-1">
                        <DeviceName device=device title=title />
                        <p class="mt-0.5 text-xs leading-snug text-fg-secondary">
                            {move || entry.get().map(|entry| about(&entry))}
                        </p>
                    </div>
                    <div class="-mr-1 -mt-1 hidden @min-[760px]:block">
                        <button
                            type="button"
                            class=ICON_BUTTON
                            aria-label="Close device details"
                            title="Close"
                            on:click=move |_| on_close.run(())
                        >
                            <Icon icon=LuX width="16px" height="16px" />
                        </button>
                    </div>
                </div>

                <Health entry=entry trouble=trouble identify=identify device_id=id.get_value() title=title />
                <Notices entry=entry trouble=trouble on_remedy=on_remedy />
            </header>

            <Screen device=device title=title group=group />

            // The switch is there whatever state the device is in: turning one
            // off is how to be done with a device nobody means to pair.
            <Settings device=device group=group reachable=has_settings />
            <Show when=move || has_settings.get()>
                <Placement entry=entry />
                <DeviceDriverControls device_id=id.get_value() />
                <WiringPanel device_id=Signal::stored(id.get_value()) device=device />
            </Show>

            <Diagnostics device=device device_id=id.get_value() />

            <Show when=move || is_paired.get()>
                <FarewellRow
                    title="Paired"
                    detail="Forgetting the pairing stops Hypercolor from lighting this device until you pair it again."
                    action="Forget pairing"
                    on_click=Callback::new(move |()| on_forget.run(id.get_value()))
                />
            </Show>
            <Show when=move || is_simulator.get()>
                <FarewellRow
                    title="Simulated screen"
                    detail="Deleting it also takes it out of your scenes and layouts."
                    action="Delete"
                    on_click=Callback::new(move |()| on_delete_simulator.run(id.get_value()))
                />
            </Show>
        </div>
    }
}

/// What the device is, under its name.
fn about(entry: &DeviceEntry) -> String {
    let kind = kind_summary(&entry.device);
    let mut facts = Vec::new();
    if let Some(product) = &entry.title.product {
        facts.push(product.clone());
    }
    facts.push(kind);
    if entry.device.bridge.is_some() {
        facts.push("through OpenRGB".to_owned());
    }
    facts.join(" \u{b7} ")
}

/// How the device is doing, in one line, with the way to find it.
#[component]
fn Health(
    entry: Signal<Option<DeviceEntry>>,
    trouble: Signal<Option<String>>,
    identify: Identify,
    device_id: String,
    title: Memo<String>,
) -> impl IntoView {
    let id = StoredValue::new(device_id);
    let can_flash =
        Memo::new(move |_| entry.with(|e| e.as_ref().is_some_and(|e| can_identify(&e.device))));
    view! {
        {move || entry.get().map(|entry| {
            let group = entry.standing.group;
            let tone = match (group, trouble.with(Option::is_some)) {
                (DeviceGroup::Attention, _) | (DeviceGroup::Connected, true) => "bg-status-warning",
                (DeviceGroup::Connected, false) => "bg-status-success",
                (DeviceGroup::Away | DeviceGroup::Off, _) => "bg-fg-tertiary",
            };
            view! {
                <div class="flex min-h-8 items-center justify-between gap-3">
                    <p class="flex min-w-0 items-center gap-2 text-sm text-fg-primary">
                        <span class=format!("h-1.5 w-1.5 shrink-0 rounded-full {tone}") />
                        {entry.standing.label.clone()}
                    </p>
                    <Show when=move || can_flash.get()>
                        <IdentifyButton identify=identify device_id=id.get_value() title=title with_label=true />
                    </Show>
                </div>
                {twins_note(&entry).map(|note| view! {
                    <p class="text-xs leading-relaxed text-fg-secondary">{note}</p>
                })}
            }
        })}
    }
}

/// How to tell this device from its twins, while it can be reached.
fn twins_note(entry: &DeviceEntry) -> Option<String> {
    let twins = entry.title.twins;
    if twins < 2 || entry.standing.group != DeviceGroup::Connected {
        return None;
    }
    let how = if can_identify(&entry.device) {
        "Identify flashes this one, so you know which to name."
    } else {
        "The picture below is what this one is showing."
    };
    Some(format!("You have {twins} of these. {how}"))
}

// ── Notices ─────────────────────────────────────────────────────────────────

/// A short note with its action, in a box.
#[component]
fn Notice(
    warns: bool,
    #[prop(into)] title: String,
    #[prop(into)] detail: String,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let (frame, icon) = if warns {
        (
            "border-status-warning/30 bg-status-warning/8",
            "text-status-warning",
        )
    } else {
        ("border-edge-subtle bg-surface-overlay", "text-fg-tertiary")
    };
    view! {
        <div class=format!("flex gap-2.5 rounded-lg border px-3 py-2.5 {frame}")>
            <span class=format!("mt-px inline-flex shrink-0 {icon}")>
                <Icon icon=if warns { LuTriangleAlert } else { LuInfo } width="14px" height="14px" />
            </span>
            <div class="min-w-0 flex-1 text-xs leading-relaxed">
                <p class="font-medium text-fg-primary">{title}</p>
                <p class="text-fg-secondary [overflow-wrap:anywhere]">{detail}</p>
                {children.map(|children| view! { <div class="mt-2">{children()}</div> })}
            </div>
        </div>
    }
}

/// Everything standing between this device and its light, and what to do.
#[component]
fn Notices(
    entry: Signal<Option<DeviceEntry>>,
    trouble: Signal<Option<String>>,
    on_remedy: Callback<(String, Remedy)>,
) -> impl IntoView {
    move || {
        let entry = entry.get()?;
        let standing = entry.standing.clone();
        let warns = standing.group == DeviceGroup::Attention;
        let id = entry.device.id.clone();
        // Turning it on is the switch's job, a little further down.
        let remedy = standing.remedy.filter(|remedy| *remedy != Remedy::TurnOn);
        let connected = standing.group == DeviceGroup::Connected;
        let no_parts = connected && entry.device.segments.is_empty();
        Some(view! {
            {standing.help.map(|help| view! {
                <Notice warns=warns title=if warns { "What to do" } else { "What this means" } detail=help>
                    {remedy.map(|remedy| {
                        let id = id.clone();
                        view! {
                            <button
                                type="button"
                                class=ACCENT_BUTTON
                                on:click=move |_| on_remedy.run((id.clone(), remedy))
                            >
                                <Icon icon=LuKeyRound width="12px" height="12px" />
                                {remedy.label()}
                            </button>
                        }
                    })}
                </Notice>
            })}
            {connected.then(|| trouble.get()).flatten().map(|trouble| view! {
                <Notice
                    warns=true
                    title=trouble
                    detail="If its lights look stuck, quit other lighting programs or plug the device in again."
                />
            })}
            {no_parts.then(|| view! {
                <Notice
                    warns=false
                    title="No lights found yet"
                    detail="This device is connected but has not reported any lights Hypercolor can set."
                />
            })}
            {entry.device.experimental.then(|| view! {
                <Notice
                    warns=false
                    title="Experimental support"
                    detail="Nobody has confirmed this device on real hardware yet. If something is off, please report it."
                />
            })}
        })
    }
}

// ── Sections ────────────────────────────────────────────────────────────────

/// The heading of a detail section.
#[component]
pub(crate) fn SectionTitle(#[prop(into)] text: String) -> impl IntoView {
    view! {
        <h3 class=label_class(LabelSize::Small, LabelTone::Default)>{text}</h3>
    }
}

/// What the device's own screen is showing.
#[component]
fn Screen(
    device: Memo<Option<DeviceSummary>>,
    title: Memo<String>,
    group: Memo<Option<DeviceGroup>>,
) -> impl IntoView {
    // Rebuilt only when the panel or its mount changes: a rebuilt preview
    // starts from its still again.
    let panel = Memo::new(move |_| {
        if group.get() != Some(DeviceGroup::Connected) {
            return None;
        }
        device.with(|device| {
            let device = device.as_ref()?;
            Some((device_screen(device)?, device.display_rotation))
        })
    });
    move || {
        let (screen, _) = panel.get()?;
        let device = device.get_untracked()?;
        Some(view! {
            <section class="space-y-3 px-4 py-4">
                <div class="flex items-center justify-between gap-3">
                    <SectionTitle text="On its screen" />
                    <a class="glow-ring touch-hit relative rounded text-xs text-accent hover:underline" href=route_href(STUDIO_SCREENS)>
                        "Change in Studio"
                    </a>
                </div>
                <DeviceScreenView
                    device=device
                    screen=screen
                    title=title.get_untracked()
                    class=if screen.circular { "mx-auto w-44" } else { "w-full" }
                />
            </section>
        })
    }
}

/// On or off, brightness, and how a screen is mounted.
#[component]
fn Settings(
    device: Memo<Option<DeviceSummary>>,
    group: Memo<Option<DeviceGroup>>,
    /// Whether it has ever been reached, so its light can be set.
    reachable: Memo<bool>,
) -> impl IntoView {
    let devices = expect_context::<DevicesContext>().devices_resource;
    let enabled =
        Memo::new(move |_| device.with(|d| d.as_ref().is_some_and(|d| d.status != "disabled")));
    // A bridge copy of a device lit directly is off by the daemon's rule,
    // and no switch changes that.
    let switchable = Memo::new(move |_| group.get() != Some(DeviceGroup::Off) || !enabled.get());
    let brightness = Memo::new(move |_| {
        device.with(|device| {
            device
                .as_ref()
                .map_or(1.0, |device| f32::from(device.brightness) / 100.0)
        })
    });
    let mount = Memo::new(move |_| device.with(|d| d.as_ref().and_then(|d| d.display_rotation)));

    let write_brightness = move |value: f32, settled: bool| {
        let Some(id) = device.with_untracked(|d| d.as_ref().map(|d| d.id.clone())) else {
            return;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let percent = (value * 100.0).round().clamp(0.0, 100.0) as u8;
        leptos::task::spawn_local(async move {
            let change = api::UpdateDeviceRequest {
                brightness: Some(percent),
                ..api::UpdateDeviceRequest::default()
            };
            let written = api::update_device(&id, &change).await;
            if let Err(error) = &written {
                toasts::toast_error(&format!("Could not change the brightness: {error}"));
            }
            if settled || written.is_err() {
                devices.refetch();
            }
        });
    };
    let follow_drag =
        use_throttle_fn_with_arg(move |value: f32| write_brightness(value, false), 50.0);

    view! {
        <section class="space-y-1 px-4 py-3" aria-label="Settings">
            <Show when=move || switchable.get()>
                <div class="flex min-h-9 items-center justify-between gap-4 pointer-coarse:min-h-11">
                    <span class="text-sm text-fg-primary">"Light this device"</span>
                    <Switch
                        label="Light this device"
                        checked=enabled
                        on_change=Callback::new(move |on: bool| {
                            if let Some(id) = device.with_untracked(|d| d.as_ref().map(|d| d.id.clone())) {
                                set_device_enabled(devices, id, on);
                            }
                        })
                    />
                </div>
            </Show>
            <Show when=move || enabled.get() && reachable.get()>
                <div class="-mx-3">
                    <ValueSlider
                        label="Brightness"
                        value=brightness
                        range=ValueRange { min: 0.0, max: 1.0, step: 0.01 }
                        format=ValueFormat::percent()
                        default=Some(1.0)
                        on_input=Some(Callback::new({
                            let follow_drag = follow_drag.clone();
                            move |value: f32| { follow_drag(value); }
                        }))
                        on_commit=Some(Callback::new(move |value: f32| write_brightness(value, true)))
                        label_class="w-24 shrink-0 text-sm text-fg-primary"
                    />
                </div>
            </Show>
            <Show when=move || mount.get().is_some()>
                <div class="flex min-h-9 items-center justify-between gap-4 pointer-coarse:min-h-11">
                    <span class="shrink-0 text-sm text-fg-primary">"Mounting"</span>
                    <MountingSelect
                        device_id=Signal::derive(move || device.with(|d| d.as_ref().map(|d| d.id.clone())))
                        rotation=mount
                        class="min-w-36 border border-edge-subtle bg-surface-overlay px-3 py-1.5 text-xs text-fg-primary"
                    />
                </div>
            </Show>
        </section>
    }
}

/// Which zones hold the device, with the way to change that.
#[component]
fn Placement(entry: Signal<Option<DeviceEntry>>) -> impl IntoView {
    let zones = use_context::<ZonesContext>();
    let place = Memo::new(move |_| {
        entry.with(|entry| {
            let entry = entry.as_ref()?;
            let reachable = entry.standing.group == DeviceGroup::Connected;
            match entry.zone_phrase() {
                Some(phrase) => Some((phrase, entry.device.layout_device_id.clone(), true)),
                None if reachable && entry.is_unplaced() => {
                    Some((String::new(), entry.device.layout_device_id.clone(), false))
                }
                None => None,
            }
        })
    });
    move || {
        let (phrase, layout_device_id, placed) = place.get()?;
        // Studio opens on the zone the app is looking at.
        let open_zone = move |_| {
            let Some(zones) = zones.filter(|_| placed) else {
                return;
            };
            let holder = zones.active_scene.with_untracked(|scene| {
                scene.as_ref().and_then(|scene| {
                    scene
                        .zones
                        .iter()
                        .find(|zone| {
                            zone.role != ZoneRole::Display
                                && zone.members.iter().any(|m| m.device_id == layout_device_id)
                        })
                        .map(|zone| zone.id.to_string())
                })
            });
            if holder.is_some() {
                zones.focused_zone.set(holder);
            }
        };
        Some(view! {
            <section class="flex items-start justify-between gap-4 px-4 py-3" aria-label="Zone">
                <div class="min-w-0">
                    <p class="text-sm text-fg-primary">
                        {if placed { phrase } else { "Not in a zone".to_owned() }}
                    </p>
                    <p class="text-xs leading-relaxed text-fg-tertiary">
                        {if placed {
                            "The zone it plays in"
                        } else {
                            "Nothing plays on it until you add it to one."
                        }}
                    </p>
                </div>
                <a class=ACTION_BUTTON href=route_href(STUDIO) on:click=open_zone>
                    {if placed { "Open in Studio" } else { "Add in Studio" }}
                </a>
            </section>
        })
    }
}

/// The last rows: undoing the pairing, or removing a simulated screen.
#[component]
fn FarewellRow(
    title: &'static str,
    detail: &'static str,
    action: &'static str,
    on_click: Callback<()>,
) -> impl IntoView {
    view! {
        <section class="flex items-start justify-between gap-4 px-4 py-3" aria-label=title>
            <div class="min-w-0">
                <p class="text-sm text-fg-primary">{title}</p>
                <p class="text-xs leading-relaxed text-fg-tertiary">{detail}</p>
            </div>
            <button type="button" class=DANGER_BUTTON on:click=move |_| on_click.run(())>
                {action}
            </button>
        </section>
    }
}
