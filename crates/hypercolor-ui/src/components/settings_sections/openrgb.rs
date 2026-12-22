//! OpenRGB, the fallback for hardware Hypercolor can't drive itself.
use hypercolor_types::api::system::{OpenRgbInstallHint, OpenRgbStatus};
use leptos::prelude::*;

use crate::components::settings_controls::*;
use crate::{api, tauri_bridge};

use super::stored_options;

#[component]
pub(super) fn OpenRgbCard(
    /// The config key that turns the bridge on and off.
    enabled_key: String,
    enabled: Signal<bool>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let status = api::openrgb::status_resource();
    let ready = Memo::new(move |_| status.get().and_then(Result::ok));
    let missing = Memo::new(move |_| {
        ready.with(|status| {
            status
                .as_ref()
                .is_some_and(|status| status.binary_path.is_none())
        })
    });
    // The desktop app knows this computer's package managers better than
    // the daemon does, so its hints win when it has some.
    let app_hints = api::daemon_resource(move || {
        let missing = missing.get();
        async move {
            if missing {
                tauri_bridge::openrgb_install_hints().await
            } else {
                Ok(None)
            }
        }
    });
    let hints = Signal::derive(move || match app_hints.get() {
        Some(Ok(Some(hints))) => hints,
        _ => ready.with(|status| {
            status
                .as_ref()
                .map(|status| status.install_hints.clone())
                .unwrap_or_default()
        }),
    });
    let mode = Signal::derive(move || {
        ready.with(|status| {
            status
                .as_ref()
                .and_then(|status| status.bridge_config.settings.get("ownership"))
                .and_then(|ownership| ownership.get("mode"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("disabled")
                .to_owned()
        })
    });
    let mode_options = stored_options(&[
        ("disabled", "None yet"),
        ("open_rgb_owned", "Everything it finds"),
        ("detector_partitioned", "Types in the settings file"),
    ]);
    let line = Memo::new(move |_| match status.get() {
        None => "Checking OpenRGB…".to_owned(),
        Some(Err(error)) => format!("Couldn't check OpenRGB: {error}"),
        Some(Ok(status)) => openrgb_line(&status),
    });

    view! {
        <SettingToggle
            label="OpenRGB"
            description="Lights up devices Hypercolor can't control on its own, through the free OpenRGB app. Hypercolor always handles the ones it can."
            key=enabled_key
            value=enabled
            on_change=on_change
        />
        <Show when=move || enabled.get()>
            <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 pb-3">
                <p class="min-w-0 flex-1 text-xs text-fg-secondary" role="status">
                    {move || line.get()}
                </p>
                <button
                    type="button"
                    class=SETTINGS_BUTTON
                    on:click=move |_| {
                        status.refetch();
                        app_hints.refetch();
                    }
                >
                    "Check again"
                </button>
            </div>
            <SettingDropdown
                label="Devices for OpenRGB"
                description="Only devices Hypercolor doesn't already control are used."
                key="drivers.openrgb.ownership.mode"
                value=mode
                options=mode_options
                on_change=on_change
            />
            {move || ready.get().map(|status| view! { <OpenRgbPermissions status=status /> })}
        </Show>
        <Show when=move || missing.get()>
            <AdvancedDisclosure label="How to install OpenRGB">
                <SettingBlock
                    keywords="OpenRGB install package download"
                    class="space-y-3 pb-3 text-xs wrap-anywhere"
                >
                    <p class="text-fg-secondary">
                        "Install it on the computer running Hypercolor. Use whichever of these fits your system."
                    </p>
                    {move || hints.get().into_iter().map(install_hint).collect_view()}
                </SettingBlock>
            </AdvancedDisclosure>
        </Show>
        <Show when=move || enabled.get()>
            <AdvancedDisclosure label="OpenRGB connection details">
                <SettingBlock keywords="OpenRGB connection details server version">
                    {move || ready.get().map(|status| view! { <OpenRgbDetails status=status /> })}
                </SettingBlock>
            </AdvancedDisclosure>
        </Show>
    }
}

/// Where OpenRGB stands, in one sentence with the fix in it.
fn openrgb_line(status: &OpenRgbStatus) -> String {
    let reachable = status.probes.iter().filter(|probe| probe.reachable);
    let devices = reachable
        .clone()
        .filter_map(|probe| probe.controller_count)
        .sum::<u32>();
    if reachable.count() > 0 {
        return match devices {
            0 => "Connected. OpenRGB hasn't found any devices yet.".to_owned(),
            1 => "Connected. OpenRGB sees 1 device.".to_owned(),
            devices => format!("Connected. OpenRGB sees {devices} devices."),
        };
    }
    if status.binary_path.is_none() {
        "OpenRGB isn't installed yet.".to_owned()
    } else {
        "OpenRGB isn't running. Start it with the command \u{201c}hypercolor openrgb start\u{201d}, then check again."
            .to_owned()
    }
}

fn install_hint(hint: OpenRgbInstallHint) -> impl IntoView {
    view! {
        <div>
            <code class="block text-fg-primary">{hint.command}</code>
            <p class="mt-0.5 text-fg-secondary">{hint.note}</p>
        </div>
    }
}

#[component]
fn OpenRgbPermissions(status: OpenRgbStatus) -> impl IntoView {
    status
        .permission_checks
        .into_iter()
        .filter(|check| !check.ok)
        .map(|check| {
            view! {
                <div class="pb-3 text-xs wrap-anywhere">
                    <p class="text-status-warning">{check.detail}</p>
                    {check.remedy.map(|remedy| view! {
                        <code class="mt-0.5 block text-fg-secondary">{remedy}</code>
                    })}
                </div>
            }
        })
        .collect_view()
}

#[component]
fn OpenRgbDetails(status: OpenRgbStatus) -> impl IntoView {
    view! {
        <dl class="space-y-2 pb-3 text-xs wrap-anywhere">
            {status.binary_version.map(|version| view! {
                <OpenRgbFact label="Installed version" value=version />
            })}
            {status.probes.into_iter().map(|probe| {
                let protocol = probe.protocol_version
                    .map(|version| format!(", protocol {version}"))
                    .unwrap_or_default();
                let answer = if probe.reachable { "answering" } else { "no answer" };
                let error = probe.error.map(|error| format!(". {error}")).unwrap_or_default();
                view! {
                    <OpenRgbFact label="Server" value=format!("{}, {answer}{protocol}{error}", probe.endpoint) />
                }
            }).collect_view()}
            <OpenRgbFact
                label="Left to Hypercolor"
                value=format!("{} of its devices", status.output_disabled_count)
            />
        </dl>
    }
}

#[component]
fn OpenRgbFact(label: &'static str, value: String) -> impl IntoView {
    view! {
        <div class="flex items-start justify-between gap-4">
            <dt class="shrink-0 text-fg-secondary">{label}</dt>
            <dd class="min-w-0 text-right text-fg-primary">{value}</dd>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(json: serde_json::Value) -> OpenRgbStatus {
        serde_json::from_value(json).expect("status fixture")
    }

    fn fixture(binary: Option<&str>, probes: serde_json::Value) -> OpenRgbStatus {
        status(serde_json::json!({
            "compiled": true, "enabled": true, "platform": "linux", "binary_path": binary,
            "bridge_config": { "enabled": true }, "install_hints": [], "probes": probes,
            "permission_checks": [], "coverage": [], "output_disabled_count": 0,
        }))
    }

    #[test]
    fn the_status_line_names_the_next_step() {
        let refused = serde_json::json!([{ "endpoint": "127.0.0.1:6742", "reachable": false }]);
        assert!(openrgb_line(&fixture(None, refused.clone())).contains("isn't installed"));
        assert!(
            openrgb_line(&fixture(Some("/usr/bin/openrgb"), refused)).contains("isn't running")
        );
    }

    #[test]
    fn the_status_line_counts_devices_across_servers() {
        let probes =
            |counts: &[u32]| {
                counts
                .iter()
                .map(|count| serde_json::json!({
                    "endpoint": "127.0.0.1:6742", "reachable": true, "controller_count": count,
                }))
                .collect::<Vec<_>>()
                .into()
            };
        assert!(openrgb_line(&fixture(None, probes(&[0]))).contains("hasn't found any"));
        assert!(openrgb_line(&fixture(None, probes(&[1]))).ends_with("sees 1 device."));
        assert!(openrgb_line(&fixture(None, probes(&[2, 3]))).ends_with("sees 5 devices."));
    }
}
