use leptos::prelude::*;
use leptos_icons::Icon;

use hypercolor_types::config::HypercolorConfig;

use crate::api;
use crate::components::settings_controls::*;
use crate::components::software_conflict_banner::SoftwareConflictsState;
use crate::driver_settings::{DiscoveryDriverSetting, discovery_driver_settings};
use crate::icons::*;
use crate::tauri_bridge::{
    self, PawnIoHelperOptions, PawnIoSupportStatus, bundled_payload_ready, smbus_support_ready,
};
use crate::toasts;

use super::read_config;

const OPENRGB_DRIVER: &str = "openrgb";

// ── Device Discovery ───────────────────────────────────────────────────────

#[component]
pub fn DiscoverySection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    #[prop(into)] driver_modules: Signal<Vec<api::DriverSummary>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
) -> impl IntoView {
    let mdns = Signal::derive(move || read_config(config, |cfg| cfg.discovery.mdns_enabled));
    let scan_interval =
        Signal::derive(move || read_config(config, |cfg| cfg.discovery.scan_interval_secs as f64));
    // OpenRGB has its own block below the list, with everything it needs.
    let discovery_drivers = Signal::derive(move || {
        let mut drivers = discovery_driver_settings(&driver_modules.get());
        drivers.retain(|driver| driver.id != OPENRGB_DRIVER);
        drivers.sort_by_key(|driver| !matches!(driver.id.as_str(), "usb" | "smbus"));
        drivers
    });
    let openrgb = Memo::new(move |_| {
        driver_modules.with(|drivers| {
            drivers
                .iter()
                .find(|driver| driver.descriptor.id == OPENRGB_DRIVER)
                .map(|driver| format!("{}.enabled", driver.config_key))
        })
    });
    let driver_enabled = move |id: String| {
        // Read through the inventory rather than the row's snapshot: a keyed
        // `For` keeps the view when only the item's data changes, so a
        // snapshot would freeze at its first value.
        Signal::derive(move || {
            driver_modules.with(|drivers| {
                drivers
                    .iter()
                    .find(|driver| driver.descriptor.id == id)
                    .is_some_and(|driver| driver.enabled)
            })
        })
    };
    view! {
        <SettingsSection id="discovery" title="Finding devices" icon=LuRadar>
            <HardwareSupportPanel />
            <SettingToggle
                label="Find network lights"
                description="Spots Hue, WLED, Nanoleaf, and other lights on your network as soon as they appear."
                key="discovery.mdns_enabled"
                value=mdns
                on_change=on_change
            />
            <Show when=move || discovery_drivers.with(|drivers| !drivers.is_empty())>
                <div class="setting-row pt-3">
                    <h3 class="text-sm font-medium text-fg-primary">"What to look for"</h3>
                    <p class="mt-0.5 text-xs text-fg-secondary">"Turn off anything you don't own."</p>
                    <div class="setting-group mt-2 grid grid-cols-1 gap-x-8 @md:grid-cols-2">
                        <For
                            each=move || discovery_drivers.get()
                            key=|setting| setting.id.clone()
                            children=move |setting| {
                                let value = driver_enabled(setting.id.clone());
                                view! {
                                    <DiscoveryDriverRow
                                        setting=setting
                                        value=value
                                        on_change=on_change
                                    />
                                }
                            }
                        />
                    </div>
                </div>
            </Show>
            {move || openrgb.get().map(|enabled_key| view! {
                <super::openrgb::OpenRgbCard
                    enabled_key=enabled_key
                    enabled=driver_enabled(OPENRGB_DRIVER.to_owned())
                    on_change=on_change
                />
            })}
            <AdvancedDisclosure>
                <SettingNumberInput
                    label="Look for new devices every"
                    description="How long Hypercolor waits between searches."
                    key="discovery.scan_interval_secs"
                    value=scan_interval
                    on_change=on_change
                    min=30.0 max=3600.0 step=30.0
                    unit="seconds"
                />
            </AdvancedDisclosure>
            <SectionReset section_label="Finding devices" on_reset=Callback::new(move |()| on_reset.run("discovery".to_string())) />
        </SettingsSection>
    }
}

#[component]
fn HardwareSupportPanel() -> impl IntoView {
    let native_available = tauri_bridge::is_tauri_available();
    let status = LocalResource::new(tauri_bridge::detect_pawnio_support);
    let (installing, set_installing) = signal(false);
    let (reboot_required, set_reboot_required) = signal(false);
    let install = move |_| {
        if installing.get_untracked() {
            return;
        }

        set_installing.set(true);
        leptos::task::spawn_local(async move {
            let result = tauri_bridge::launch_pawnio_helper(PawnIoHelperOptions::default()).await;
            set_installing.set(false);

            match result {
                Ok(result) => {
                    if result.exit_code == Some(3010) {
                        // Windows Installer reboot-required convention —
                        // PawnIO's signed kernel driver finishes binding
                        // its SCM service entry on the next boot. Surface
                        // a persistent banner instead of pretending the
                        // install is fully live.
                        set_reboot_required.set(true);
                        toasts::toast_success("Support installed. Restart Windows to finish.");
                    } else {
                        set_reboot_required.set(false);
                        toasts::toast_success("Motherboard and memory support installed");
                    }
                    status.refetch();
                    // Kick a device-discovery rescan so SMBus motherboard /
                    // DRAM devices that were unreachable before PawnIO is
                    // installed surface without requiring a daemon restart.
                    if let Err(error) = api::devices::discover_devices().await {
                        leptos::logging::warn!(
                            "post-install device rescan request failed: {error}"
                        );
                    }
                }
                Err(error) => {
                    toasts::toast_error(&format!(
                        "Couldn't install motherboard and memory support: {error}"
                    ));
                    status.refetch();
                }
            }
        });
    };

    view! {
        <Show when=move || native_available>
            <Show when=move || reboot_required.get()>
                <div
                    class="my-2 flex items-center gap-2 rounded-lg border border-edge-subtle bg-surface-raised px-3 py-2 text-xs text-status-warning"
                    role="status"
                >
                    <Icon icon=LuTriangleAlert width="13px" height="13px" />
                    <span>
                        "Restart Windows to finish. Motherboard and memory lights won't respond until you do."
                    </span>
                </div>
            </Show>
            {move || match status.get() {
                None => view! {
                    <HardwareSupportFrame>
                        <div class="flex items-center gap-2 text-xs text-fg-secondary">
                            <Icon icon=LuLoader width="13px" height="13px" />
                            "Checking motherboard and memory support"
                        </div>
                    </HardwareSupportFrame>
                }.into_any(),
                Some(Ok(None)) => ().into_any(),
                Some(Err(error)) => view! {
                    <HardwareSupportFrame>
                        <div class="flex items-center gap-2 text-xs text-status-error">
                            <Icon icon=LuTriangleAlert width="13px" height="13px" />
                            {format!("Couldn't check motherboard and memory support: {error}")}
                        </div>
                    </HardwareSupportFrame>
                }.into_any(),
                Some(Ok(Some(current))) if !current.platform_supported => ().into_any(),
                Some(Ok(Some(current)))
                    if current
                        .motherboard
                        .as_ref()
                        .is_some_and(|board| !board.is_likely_rgb_capable()) =>
                {
                    // Detected motherboard from a vendor without known
                    // Hypercolor RGB support — don't surface the install panel
                    // at all. Network devices (Hue/WLED/etc.) still work
                    // without PawnIO.
                    ().into_any()
                }
                Some(Ok(Some(current))) => view! {
                    <HardwareSupportStatusPanel
                        status=current
                        installing=installing
                        on_install=Callback::new(install)
                    />
                }.into_any(),
            }}
        </Show>
    }
}

#[component]
fn HardwareSupportStatusPanel(
    status: PawnIoSupportStatus,
    #[prop(into)] installing: Signal<bool>,
    on_install: Callback<()>,
) -> impl IntoView {
    let ready = smbus_support_ready(&status);
    let payload_ready = bundled_payload_ready(&status);
    let can_install = status.install_available && !ready;
    let service_running = status.smbus_service.state.as_deref() == Some("RUNNING");
    let install_label = if ready { "Installed" } else { "Install" };

    let board_summary = status
        .motherboard
        .as_ref()
        .filter(|board| board.is_likely_rgb_capable())
        .map(|board| format!("Found {} {}.", board.manufacturer, board.product));

    // The daemon's own scan, so this card and the Devices page agree on
    // what is running. Dismissals on the Devices page don't apply here:
    // installing SMBus support beside a running SMBus tool is risky either
    // way.
    let conflict_warning = expect_context::<SoftwareConflictsState>().smbus_warning();

    view! {
        <HardwareSupportFrame>
            <SettingRow
                label="Motherboard and memory lighting"
                description="Windows needs a small driver before Hypercolor can reach these lights."
                policy=RowPolicy::local()
                keywords="smbus pawnio ram dram support"
            >
                <button
                    type="button"
                    class=if ready { SETTINGS_BUTTON } else { SETTINGS_BUTTON_ACCENT }
                    disabled=move || ready || !can_install || installing.get()
                    on:click=move |_| on_install.run(())
                >
                    {ready.then(|| view! { <Icon icon=LuCheck width="12px" height="12px" /> })}
                    {move || if installing.get() { "Installing…" } else { install_label }}
                </button>
            </SettingRow>
            {board_summary.map(|summary| view! {
                <p class="text-xs text-fg-secondary">{summary}</p>
            })}
            {move || conflict_warning.get().map(|warning| view! {
                <p class="mt-1.5 flex items-center gap-1.5 text-xs text-status-warning">
                    <Icon icon=LuTriangleAlert width="12px" height="12px" />
                    <span>{warning}</span>
                </p>
            })}
            <AdvancedDisclosure label="Details">
                <SettingBlock
                    keywords="Motherboard and memory lighting smbus pawnio ram dram support driver service installer"
                    class="grid grid-cols-1 gap-x-8 pb-1 text-xs @md:grid-cols-2"
                >
                    <SupportFact label="PawnIO driver" ready=status.pawnio_runtime_installed />
                    <SupportFact label="SMBus service installed" ready=status.smbus_service.installed />
                    <SupportFact label="SMBus service running" ready=service_running />
                    <SupportFact label="Installer included" ready=payload_ready />
                </SettingBlock>
            </AdvancedDisclosure>
        </HardwareSupportFrame>
    }
}

#[component]
fn HardwareSupportFrame(children: Children) -> impl IntoView {
    view! {
        <div class="my-2 rounded-lg border border-edge-subtle bg-surface-raised px-3 py-1">
            {children()}
        </div>
    }
}

#[component]
fn SupportFact(label: &'static str, ready: bool) -> impl IntoView {
    view! {
        <div class="flex items-center justify-between gap-4 py-1">
            <span class="text-fg-secondary">{label}</span>
            <span class="text-fg-primary">{if ready { "Yes" } else { "No" }}</span>
        </div>
    }
}

#[component]
fn DiscoveryDriverRow(
    setting: DiscoveryDriverSetting,
    #[prop(into)] value: Signal<bool>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let key = setting.key.clone();
    let (label, facts) = driver_copy(&setting);
    view! {
        <SettingBlock
            keywords=format!("{label} {facts} {} {}", setting.id, setting.label)
            class="flex items-start justify-between gap-4 py-2"
        >
            <div class="min-w-0">
                <div class="text-sm text-fg-primary">{label.clone()}</div>
                {(!facts.is_empty()).then(|| view! {
                    <div class="text-xs text-fg-secondary">{facts}</div>
                })}
            </div>
            <Switch
                label=label
                checked=value
                on_toggle=Callback::new(move |()| {
                    on_change.run((key.clone(), serde_json::json!(!value.get_untracked())));
                })
            />
        </SettingBlock>
    }
}

/// What a row calls a driver, and the line under it. The daemon names its
/// two local transports after the bus they use; people know them by what is
/// plugged in.
fn driver_copy(setting: &DiscoveryDriverSetting) -> (String, String) {
    match setting.id.as_str() {
        "usb" => {
            return (
                "USB devices".to_owned(),
                "Keyboards, mice, fans, and lighting hubs".to_owned(),
            );
        }
        "smbus" => {
            return (
                "Motherboard and memory".to_owned(),
                "Lights built into the board and RAM".to_owned(),
            );
        }
        _ => {}
    }
    let facts = setting
        .transport_labels
        .iter()
        .filter(|transport| !setting.label.contains(transport.as_str()))
        .map(String::as_str)
        .chain(setting.supports_pairing.then_some("needs pairing"))
        .chain(setting.hint)
        .collect::<Vec<_>>()
        .join(", ");
    (setting.label.clone(), facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(id: &str, label: &str, transports: &[&str]) -> DiscoveryDriverSetting {
        DiscoveryDriverSetting {
            id: id.to_owned(),
            label: label.to_owned(),
            key: format!("drivers.{id}.enabled"),
            enabled: true,
            transport_labels: transports.iter().map(|&label| label.to_owned()).collect(),
            supports_pairing: false,
            hint: None,
        }
    }

    #[test]
    fn local_transports_are_named_for_what_is_plugged_in() {
        for (id, label) in [("usb", "USB Transport"), ("smbus", "SMBus Transport")] {
            let (name, facts) = driver_copy(&setting(id, label, &["USB"]));
            assert!(!name.contains("Transport"), "{name}");
            assert!(!facts.is_empty());
        }
    }

    #[test]
    fn a_driver_s_line_never_repeats_its_name() {
        let (_, facts) = driver_copy(&setting("adalight", "Adalight Serial", &["Serial"]));
        assert_eq!(facts, "");

        let mut hue = setting("hue", "Philips Hue", &["Network"]);
        hue.supports_pairing = true;
        assert_eq!(driver_copy(&hue).1, "Network, needs pairing");
    }
}
