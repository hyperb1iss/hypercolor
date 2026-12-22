//! Device card: what a device is, how it is doing, and the one thing to do
//! about it. Numbers a person does not act on live in the detail view.

pub mod identity;

use std::collections::HashSet;
use std::time::Duration;

use hypercolor_leptos_ext::prelude::sleep;
use hypercolor_types::api::devices::SegmentTopologySummary;
use hypercolor_types::device::DeviceClassHint;
use leptos::prelude::*;
use leptos_icons::Icon;

use self::identity::{
    DeviceEntry, DeviceGroup, Remedy, Screen, can_identify, device_screen, kind_summary,
};
use crate::api::{self, DeviceSummary};
use crate::app::WsContext;
use crate::components::display_preview_surface::DisplayPreviewSurface;
use crate::display_preview_state::display_preview_frame;
use crate::display_rotation::mounted_preview;
use crate::icons::*;
use crate::style_utils::device_accent_colors;
use crate::toasts;
use crate::vendors::{self, VendorBrand, VendorMark, VendorMarkSize};

// ── Buttons ─────────────────────────────────────────────────────────────────

/// A standard action on the device surfaces.
pub(crate) const ACTION_BUTTON: &str = "glow-ring btn-press inline-flex min-h-8 shrink-0 cursor-pointer items-center \
     justify-center gap-1.5 rounded-lg border border-edge-subtle bg-surface-overlay px-3 py-1.5 \
     text-xs font-medium text-fg-primary hover:border-accent-muted hover:bg-surface-hover/60 \
     disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-11";

/// The action a view is asking for. One per view.
pub(crate) const ACCENT_BUTTON: &str = "glow-ring btn-press inline-flex min-h-8 shrink-0 cursor-pointer items-center \
     justify-center gap-1.5 rounded-lg border border-accent-muted bg-accent-subtle px-3 py-1.5 \
     text-xs font-medium text-accent hover:bg-accent-muted/20 \
     disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-11";

/// An action that throws something away.
pub(crate) const DANGER_BUTTON: &str = "glow-ring btn-press inline-flex min-h-8 shrink-0 cursor-pointer items-center \
     justify-center gap-1.5 rounded-lg border border-edge-subtle bg-surface-overlay px-3 py-1.5 \
     text-xs font-medium text-status-error hover:border-status-error/40 hover:bg-status-error/10 \
     disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:min-h-11";

/// A quiet square button holding one icon.
pub(crate) const ICON_BUTTON: &str = "glow-ring btn-press inline-flex h-8 w-8 shrink-0 cursor-pointer items-center \
     justify-center rounded-lg text-fg-tertiary hover:bg-surface-hover/60 hover:text-fg-primary \
     disabled:cursor-not-allowed disabled:opacity-60 pointer-coarse:h-11 pointer-coarse:w-11";

// ── Driver presentation ─────────────────────────────────────────────────────

#[derive(Clone, PartialEq, Eq)]
pub struct DeviceBrand {
    label: Option<String>,
    primary_rgb: String,
    secondary_rgb: String,
    vendor: Option<VendorBrand>,
}

pub fn classify_brand(device: &DeviceSummary) -> DeviceBrand {
    let color_key = if device.origin.driver_id.trim().is_empty() {
        if device.origin.backend_id.trim().is_empty() {
            device.id.as_str()
        } else {
            device.origin.backend_id.as_str()
        }
    } else {
        device.origin.driver_id.as_str()
    };
    let fallback_key = if device.origin.backend_id.trim().is_empty() {
        device.id.as_str()
    } else {
        device.origin.backend_id.as_str()
    };
    let (fallback_primary, fallback_secondary) = device_accent_colors(color_key);
    let (_, backend_secondary) = device_accent_colors(fallback_key);

    // Vendor registry takes second priority — driver presentation overrides win,
    // hash-based accent loses, brand registry sits between.
    let vendor =
        vendors::resolve_first(&[&device.origin.driver_id, &device.origin.backend_id]).copied();

    let primary_rgb = device
        .presentation
        .accent_rgb
        .map(rgb_triplet)
        .or_else(|| vendor.map(|v| v.primary_rgb.to_owned()))
        .unwrap_or(fallback_primary);
    let secondary_rgb = device
        .presentation
        .secondary_rgb
        .map(rgb_triplet)
        .or_else(|| {
            if device.presentation.accent_rgb.is_some() {
                None
            } else {
                vendor.map(|v| v.secondary_rgb.to_owned())
            }
        })
        .unwrap_or_else(|| {
            if device.presentation.accent_rgb.is_some() {
                backend_secondary
            } else {
                fallback_secondary
            }
        });
    let label = device
        .presentation
        .short_label
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            let label = device.presentation.label.trim();
            (!label.is_empty()).then(|| label.to_owned())
        })
        .or_else(|| vendor.map(|v| v.display_name.to_ascii_uppercase()))
        .or_else(|| driver_identifier_label(&device.origin.backend_id));

    DeviceBrand {
        label,
        primary_rgb,
        secondary_rgb,
        vendor,
    }
}

fn rgb_triplet(rgb: [u8; 3]) -> String {
    format!("{}, {}, {}", rgb[0], rgb[1], rgb[2])
}

pub fn brand_colors(brand: &DeviceBrand) -> (String, String) {
    (brand.primary_rgb.clone(), brand.secondary_rgb.clone())
}

pub fn brand_label(brand: &DeviceBrand) -> Option<String> {
    brand.label.clone()
}

pub fn brand_vendor(brand: &DeviceBrand) -> Option<VendorBrand> {
    brand.vendor
}

/// The brand as a person says it: "Lian Li", "Philips Hue".
#[must_use]
pub fn brand_name(device: &DeviceSummary) -> Option<String> {
    let presented = device.presentation.label.trim();
    if !presented.is_empty() {
        return Some(presented.to_owned());
    }
    let brand = classify_brand(device);
    brand
        .vendor
        .map(|vendor| vendor.display_name.to_owned())
        .or(brand.label)
}

pub fn driver_identifier_label(identifier: &str) -> Option<String> {
    let label = identifier
        .split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| part.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(" ");

    (!label.is_empty()).then_some(label)
}

/// Device-type classification for visual identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    Keyboard,
    Mouse,
    Hub,
    Controller,
    NetworkController,
    SmartLight,
    Audio,
    Display,
    Memory,
    Motherboard,
    Other,
}

/// Classify a device by driver metadata, then by what it reports and its name.
pub fn classify_device(device: &DeviceSummary) -> DeviceClass {
    if let Some(class) = device
        .presentation
        .default_device_class
        .and_then(device_class_from_hint)
    {
        return class;
    }

    let name = device.name.to_lowercase();
    // "Lightpad" is not a light and "dynamic" has no microphone.
    let has_word = |options: &[&str]| {
        name.split(|c: char| !c.is_alphanumeric())
            .any(|word| options.contains(&word))
    };

    if device.connection.transport == "network" {
        return DeviceClass::NetworkController;
    }

    if name.contains("keyboard") || reports_keys(device) {
        return DeviceClass::Keyboard;
    }
    if name.contains("mouse") {
        return DeviceClass::Mouse;
    }
    if name.contains("hub") || name.contains("bridge") {
        return DeviceClass::Hub;
    }
    if name.contains("dram") || name.contains("memory") {
        return DeviceClass::Memory;
    }
    if name.contains("motherboard") || name.contains("mainboard") {
        return DeviceClass::Motherboard;
    }
    if has_word(&["mic", "audio"]) || name.contains("microphone") || name.contains("headset") {
        return DeviceClass::Audio;
    }
    if name.contains("lcd") || name.contains("display") || name.contains("screen") {
        return DeviceClass::Display;
    }
    if has_word(&["light", "lights", "lamp", "panel", "panels"]) {
        return DeviceClass::SmartLight;
    }
    if name.contains("controller") || name.contains("node") || name.contains("strip") {
        return DeviceClass::Controller;
    }

    DeviceClass::Other
}

/// Whether a device's LEDs are laid out as a keyboard's: one part named for
/// its keys, or most of them in a grid as wide as a row of keys. A power
/// cable's lights make the same grid on a controller that runs far more.
fn reports_keys(device: &DeviceSummary) -> bool {
    device.segments.iter().any(|segment| {
        let named = segment.name.eq_ignore_ascii_case("keyboard")
            || segment.name.eq_ignore_ascii_case("keys");
        let is_key_grid = matches!(
            segment.topology_hint,
            Some(SegmentTopologySummary::Matrix {
                rows: 5..=8,
                cols: 14..=26
            })
        );
        named || (is_key_grid && segment.led_count.saturating_mul(2) > device.total_leds)
    })
}

fn device_class_from_hint(hint: DeviceClassHint) -> Option<DeviceClass> {
    Some(match hint {
        DeviceClassHint::Keyboard => DeviceClass::Keyboard,
        DeviceClassHint::Mouse => DeviceClass::Mouse,
        DeviceClassHint::Hub => DeviceClass::Hub,
        DeviceClassHint::Controller => DeviceClass::Controller,
        DeviceClassHint::Light => DeviceClass::SmartLight,
        DeviceClassHint::Display => DeviceClass::Display,
        DeviceClassHint::Audio => DeviceClass::Audio,
        DeviceClassHint::Other => return None,
    })
}

/// Device class → icon.
pub fn device_class_icon(class: &DeviceClass) -> icondata_core::Icon {
    match class {
        DeviceClass::Keyboard => LuKeyboard,
        DeviceClass::Mouse => LuMousePointerClick,
        DeviceClass::Hub => LuNetwork,
        DeviceClass::Controller => LuLayers,
        DeviceClass::NetworkController => LuWifi,
        DeviceClass::SmartLight => LuLightbulb,
        DeviceClass::Audio => LuMic,
        DeviceClass::Display => LuMonitor,
        DeviceClass::Memory | DeviceClass::Motherboard => LuCpu,
        DeviceClass::Other => LuCircleDot,
    }
}

/// Device class → human-readable label.
pub fn device_class_label(class: &DeviceClass) -> &'static str {
    match class {
        DeviceClass::Keyboard => "Keyboard",
        DeviceClass::Mouse => "Mouse",
        DeviceClass::Hub => "Hub",
        DeviceClass::Controller => "Controller",
        DeviceClass::NetworkController => "Network controller",
        DeviceClass::SmartLight => "Smart light",
        DeviceClass::Audio => "Audio",
        DeviceClass::Display => "Screen",
        DeviceClass::Memory => "Memory",
        DeviceClass::Motherboard => "Motherboard",
        DeviceClass::Other => "Device",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyShapeKind {
    Strip,
    Ring,
    Matrix,
    Point,
    Other,
}

/// Zone topology to a typed SVG shape hint for zone display.
pub fn topology_shape_kind(topology: &str) -> TopologyShapeKind {
    match topology {
        "strip" => TopologyShapeKind::Strip,
        "ring" | "concentric_rings" => TopologyShapeKind::Ring,
        "matrix" | "perimeter_loop" => TopologyShapeKind::Matrix,
        "point" => TopologyShapeKind::Point,
        _ => TopologyShapeKind::Other,
    }
}

#[component]
pub fn TopologyShape(kind: TopologyShapeKind, size: u32) -> impl IntoView {
    let shape = match kind {
        TopologyShapeKind::Strip => view! {
            <rect x="1" y="5" width="14" height="6" rx="2" fill="none"
                stroke="currentColor" stroke-width="1.2" opacity="0.6" />
        }
        .into_any(),
        TopologyShapeKind::Ring => view! {
            <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor"
                stroke-width="1.2" opacity="0.6" />
        }
        .into_any(),
        TopologyShapeKind::Matrix => view! {
            <rect x="2" y="2" width="12" height="12" rx="1" fill="none"
                stroke="currentColor" stroke-width="1.2" opacity="0.6" />
        }
        .into_any(),
        TopologyShapeKind::Point => view! {
            <circle cx="8" cy="8" r="3" fill="currentColor" opacity="0.4" />
        }
        .into_any(),
        TopologyShapeKind::Other => view! {
            <rect x="3" y="3" width="10" height="10" rx="2" fill="none"
                stroke="currentColor" stroke-width="1" opacity="0.4" />
        }
        .into_any(),
    };

    view! {
        <svg viewBox="0 0 16 16" width=size height=size aria-hidden="true">
            {shape}
        </svg>
    }
}

/// An on/off control. Its visible label sits beside it; `label` names it for
/// anyone who cannot see that.
#[component]
pub fn Switch(
    #[prop(into)] label: String,
    #[prop(into)] checked: Signal<bool>,
    #[prop(into, optional)] disabled: Signal<bool>,
    on_change: Callback<bool>,
) -> impl IntoView {
    view! {
        <button
            type="button"
            role="switch"
            aria-label=label
            aria-checked=move || checked.get().to_string()
            disabled=move || disabled.get()
            class="glow-ring touch-hit relative h-6 w-11 shrink-0 cursor-pointer rounded-full border transition-colors duration-150 disabled:cursor-not-allowed disabled:opacity-60"
            class=("border-accent", move || checked.get())
            class=("bg-accent", move || checked.get())
            class=("border-edge-default", move || !checked.get())
            class=("bg-surface-hover", move || !checked.get())
            on:click=move |_| on_change.run(!checked.get_untracked())
        >
            <span
                class="absolute left-0.5 top-1/2 h-4.5 w-4.5 -translate-y-1/2 rounded-full transition-transform duration-150"
                class=("translate-x-5", move || checked.get())
                class=("bg-white", move || checked.get())
                class=("bg-fg-tertiary", move || !checked.get())
            />
        </button>
    }
}

// ── Identify ────────────────────────────────────────────────────────────────

/// How long the daemon flashes a device it is asked to identify.
const FLASH: Duration = Duration::from_secs(3);

/// Flashing a device's lights so it can be found. One record for the page,
/// so the card and the detail agree on which device is flashing.
#[derive(Clone, Copy)]
pub struct Identify {
    flashing: RwSignal<HashSet<String>>,
}

impl Default for Identify {
    fn default() -> Self {
        Self::new()
    }
}

impl Identify {
    #[must_use]
    pub fn new() -> Self {
        Self {
            flashing: RwSignal::new(HashSet::new()),
        }
    }

    fn is_flashing(self, id: &str) -> bool {
        self.flashing.with(|ids| ids.contains(id))
    }

    fn run(self, id: String) {
        if self.flashing.with_untracked(|ids| ids.contains(&id)) {
            return;
        }
        self.flashing.update(|ids| {
            ids.insert(id.clone());
        });
        leptos::task::spawn_local(async move {
            match api::identify_device(&id).await {
                Ok(()) => sleep(FLASH).await,
                Err(error) => {
                    toasts::toast_error(&format!("Could not flash this device: {error}"));
                }
            }
            let _ = self.flashing.try_update(|ids| ids.remove(&id));
        });
    }
}

/// Flash the device's lights. `with_label` writes the word beside the icon.
#[component]
pub fn IdentifyButton(
    identify: Identify,
    device_id: String,
    #[prop(into)] title: Signal<String>,
    #[prop(optional)] with_label: bool,
) -> impl IntoView {
    let id = StoredValue::new(device_id);
    let flashing = Memo::new(move |_| id.with_value(|id| identify.is_flashing(id)));
    view! {
        <button
            type="button"
            class=if with_label { ACTION_BUTTON } else { ICON_BUTTON }
            class=("text-accent!", move || flashing.get())
            aria-label=move || format!("Identify {}", title.get())
            title="Flash its lights so you can find it"
            on:click=move |_| identify.run(id.get_value())
        >
            <span class="inline-flex" class=("animate-pulse", move || flashing.get())>
                <Icon icon=LuZap width="14px" height="14px" />
            </span>
            {with_label.then_some(move || if flashing.get() { "Flashing" } else { "Identify" })}
        </button>
    }
}

// ── Pieces ──────────────────────────────────────────────────────────────────

/// The brand's mark, or the icon of what the device is when the brand has
/// none. `quiet` drains it, for a device that is not lit.
#[component]
pub fn DeviceMark(device: DeviceSummary, #[prop(optional)] quiet: bool) -> impl IntoView {
    let mark = match brand_vendor(&classify_brand(&device)) {
        Some(vendor) => view! { <VendorMark vendor=vendor size=VendorMarkSize::Md /> }.into_any(),
        None => {
            let icon = device_class_icon(&classify_device(&device));
            view! {
                <div class="flex h-[40px] w-[40px] shrink-0 items-center justify-center rounded-lg border border-edge-subtle bg-surface-sunken/60 text-fg-secondary">
                    <Icon icon=icon width="18px" height="18px" />
                </div>
            }
            .into_any()
        }
    };
    view! {
        <span class="inline-flex shrink-0" class=("grayscale", quiet)>
            {mark}
        </span>
    }
}

/// What a device's screen is showing, as its viewer sees it.
///
/// The host page follows the preview streams (see
/// [`crate::display_preview_state::use_display_previews`]); this only draws
/// the frames that arrive.
#[component]
pub fn DeviceScreenView(
    device: DeviceSummary,
    screen: Screen,
    #[prop(into)] title: String,
    /// Classes sizing the box the picture fills.
    #[prop(into)]
    class: String,
    /// Too small for words, so an empty screen shows none.
    #[prop(optional)]
    quiet: bool,
) -> impl IntoView {
    let Some(ws) = use_context::<WsContext>() else {
        return ().into_any();
    };
    let frame = display_preview_frame(ws, Signal::stored(Some(device.id.clone())));
    let generation = ws
        .last_scene_event
        .with_untracked(|hint| hint.as_ref().map_or(0, |hint| hint.structural_generation));
    let shape = if screen.circular {
        "rounded-full"
    } else {
        "rounded-md"
    };
    view! {
        <div class=format!("overflow-hidden border border-edge-subtle bg-black {shape} {class}")>
            <DisplayPreviewSurface
                frame=frame
                fallback_route=api::display_preview_route(&device.id, Some(generation))
                aspect_ratio=format!("{} / {}", screen.width.max(1), screen.height.max(1))
                mounted=mounted_preview(
                    screen.width,
                    screen.height,
                    device.display_rotation.unwrap_or_default(),
                )
                aria_label=format!("What {title} is showing")
                container_class="h-full w-full"
                quiet=quiet
            />
        </div>
    }
    .into_any()
}

// ── Card ────────────────────────────────────────────────────────────────────

/// Element id of the button that opens a device, for returning focus to it.
#[must_use]
pub fn card_dom_id(device_id: &str) -> String {
    format!("device-card-{device_id}")
}

/// One device on the page.
///
/// The card is a plain container with a button stretched under its text, so
/// the whole card opens the device while its own action stays a separate
/// button with its own name.
#[component]
pub fn DeviceCard(
    #[prop(into)] entry: Signal<Option<DeviceEntry>>,
    device_id: String,
    #[prop(into)] is_selected: Signal<bool>,
    on_select: Callback<String>,
    on_remedy: Callback<(String, Remedy)>,
    identify: Identify,
    /// What is wrong right now, beyond what the device itself reports:
    /// other software holding it, or updates that do not arrive.
    #[prop(into)]
    trouble: Signal<Option<String>>,
    /// Name the zone on every card, for a scene with more than one.
    #[prop(into)]
    show_zone: Signal<bool>,
) -> impl IntoView {
    let id = StoredValue::new(device_id);
    let title = Memo::new(move |_| {
        entry.with(|entry| {
            entry
                .as_ref()
                .map_or_else(String::new, |entry| entry.title.title.clone())
        })
    });

    view! {
        <div
            class="group relative flex h-full items-center gap-3 rounded-lg border px-3 py-2.5 transition-colors duration-150"
            class=("border-accent-muted", move || is_selected.get())
            class=("bg-accent-subtle", move || is_selected.get())
            class=("border-edge-subtle", move || !is_selected.get())
            class=("bg-surface-overlay", move || !is_selected.get())
            class=("hover:border-edge-default", move || !is_selected.get())
            class=("hover:bg-surface-sunken", move || !is_selected.get())
        >
            <button
                type="button"
                id=card_dom_id(&id.get_value())
                class="glow-ring absolute inset-0 cursor-pointer rounded-lg"
                aria-label=move || title.get()
                aria-pressed=move || is_selected.get().to_string()
                on:click=move |_| on_select.run(id.get_value())
            />
            {move || entry.get().map(|entry| {
                let lit = matches!(entry.standing.group, DeviceGroup::Connected | DeviceGroup::Attention);
                let kind = kind_summary(&entry.device);
                let subtitle = match &entry.title.product {
                    Some(product) => product.clone(),
                    None => kind,
                };
                let action = card_action(&entry, title.into(), identify, on_remedy);
                view! {
                    <div class="pointer-events-none">
                        <DeviceMark device=entry.device.clone() quiet=!lit />
                    </div>
                    <div class="pointer-events-none min-w-0 flex-1">
                        <h3 class="text-sm font-medium leading-tight text-fg-primary [overflow-wrap:anywhere]">
                            {entry.title.title.clone()}
                        </h3>
                        <div class="mt-1 text-xs leading-tight text-fg-secondary">
                            {subtitle}
                        </div>
                        <CardState entry=entry trouble=trouble show_zone=show_zone />
                    </div>
                    {action}
                }
            })}
        </div>
    }
}

/// The card's last line: what needs doing, else where the device plays.
#[component]
fn CardState(
    entry: DeviceEntry,
    #[prop(into)] trouble: Signal<Option<String>>,
    #[prop(into)] show_zone: Signal<bool>,
) -> impl IntoView {
    let group = entry.standing.group;
    let label = entry.standing.label.clone();
    let zones = entry.zone_phrase();
    let unplaced = entry.is_unplaced();
    move || {
        let (warns, text) = match (group, trouble.get(), &zones) {
            (DeviceGroup::Attention, _, _) => (true, label.clone()),
            (DeviceGroup::Connected, Some(trouble), _) => (true, trouble),
            (DeviceGroup::Connected, None, _) if unplaced => (false, "Not in a zone".to_owned()),
            (DeviceGroup::Connected, None, Some(zones)) if show_zone.get() => {
                (false, zones.clone())
            }
            // The group's heading already says it.
            _ => return None,
        };
        Some(view! {
            <div
                class="mt-1 flex items-start gap-1 text-caption leading-tight"
                class=("text-status-warning", warns)
                class=("text-fg-tertiary", !warns)
            >
                {warns.then(|| view! {
                    <span class="mt-px inline-flex shrink-0">
                        <Icon icon=LuTriangleAlert width="11px" height="11px" />
                    </span>
                })}
                <span class="min-w-0">{text}</span>
            </div>
        })
    }
}

/// The one thing to do from the card: fix it, find it, or see its picture.
fn card_action(
    entry: &DeviceEntry,
    title: Signal<String>,
    identify: Identify,
    on_remedy: Callback<(String, Remedy)>,
) -> Option<AnyView> {
    let id = entry.device.id.clone();
    if let Some(remedy) = entry.standing.remedy {
        let class = if remedy == Remedy::TurnOn {
            ACTION_BUTTON
        } else {
            ACCENT_BUTTON
        };
        return Some(
            view! {
                <button
                    type="button"
                    class=format!("relative {class}")
                    aria-label=move || format!("{} {}", remedy.label(), title.get())
                    on:click=move |_| on_remedy.run((id.clone(), remedy))
                >
                    {remedy.label()}
                </button>
            }
            .into_any(),
        );
    }
    if can_identify(&entry.device) {
        return Some(
            view! {
                <div class="relative shrink-0">
                    <IdentifyButton identify=identify device_id=id title=title />
                </div>
            }
            .into_any(),
        );
    }
    let screen = device_screen(&entry.device)?;
    (entry.standing.group == DeviceGroup::Connected).then(|| {
        view! {
            <div class="pointer-events-none shrink-0">
                <DeviceScreenView
                    device=entry.device.clone()
                    screen=screen
                    title=entry.title.title.clone()
                    class=if screen.circular { "h-11 w-11" } else { "h-9 w-16" }
                    quiet=true
                />
            </div>
        }
        .into_any()
    })
}
