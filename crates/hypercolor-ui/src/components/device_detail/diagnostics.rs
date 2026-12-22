//! The facts a person needs only when something is wrong or when asking for
//! help: addresses, driver, firmware, and live output rates. Folded away.

use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api::{DeviceMetrics, DeviceSummary};
use crate::components::device_card::brand_name;
use crate::components::device_card::identity::updates_failing;
use crate::components::perf_charts::Sparkline;
use crate::device_metrics::DeviceMetricsStore;
use crate::icons::LuChevronRight;
use crate::label_utils::humanize_identifier_label;

/// How the device is attached, as a person says it.
fn transport_label(device: &DeviceSummary) -> String {
    match device.connection.transport.trim() {
        "" => "Unknown".to_owned(),
        "network" => "Network".to_owned(),
        "usb" => "USB".to_owned(),
        "smbus" => "SMBus".to_owned(),
        "bridge" => "Bridge".to_owned(),
        "midi" => "MIDI".to_owned(),
        transport => humanize_identifier_label(transport),
    }
}

/// Label and value of every fixed fact about the device, in reading order.
fn facts(device: &DeviceSummary) -> Vec<(&'static str, String)> {
    let connection = &device.connection;
    let mut facts = vec![("Connection", transport_label(device))];
    let mut shown = Vec::<&str>::new();
    for (label, value) in [
        ("Address", &connection.endpoint),
        ("Address", &connection.label),
        ("Host name", &connection.hostname),
        ("IP address", &connection.ip),
    ] {
        if let Some(value) = value.as_deref().filter(|value| !value.is_empty())
            && !shown.contains(&value)
        {
            shown.push(value);
            facts.push((label, value.to_owned()));
        }
    }
    let driver = brand_name(device).unwrap_or_else(|| device.origin.driver_id.clone());
    let backend = device.origin.backend_id.trim();
    facts.push((
        "Driver",
        if backend.is_empty() || backend == device.origin.driver_id {
            driver
        } else {
            format!("{driver} through {backend}")
        },
    ));
    if let Some(firmware) = &device.firmware_version {
        facts.push(("Firmware", firmware.clone()));
    }
    facts.push(("Reported name", device.name.clone()));
    facts.push(("Device ID", device.id.clone()));
    facts.push(("Layout ID", device.layout_device_id.clone()));
    facts
}

/// Frames reaching the device, against the frames made for it.
fn rate_line(metrics: &DeviceMetrics) -> String {
    let sent = metrics.sent_fps().max(0.0);
    let queued = metrics.queued_fps().max(sent);
    if sent < 0.5 && !updates_failing(metrics) {
        // Nothing on the device is changing, so nothing is sent.
        "Resting, nothing new to send".to_owned()
    } else {
        format!("{sent:.0} of {queued:.0} per second")
    }
}

/// A byte rate in a compact unit, by powers of 1024.
fn data_rate(bytes_per_second: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    #[allow(clippy::cast_precision_loss)]
    let rate = bytes_per_second as f64;
    if rate >= MIB {
        format!("{:.1} MB/s", rate / MIB)
    } else if rate >= KIB {
        format!("{:.1} KB/s", rate / KIB)
    } else {
        format!("{bytes_per_second} B/s")
    }
}

/// The write errors since the daemon started, with the latest one.
fn error_line(metrics: &DeviceMetrics) -> String {
    match (metrics.errors_total, &metrics.last_error) {
        (0, _) => "None".to_owned(),
        (count, Some(error)) => format!("{count}, last: {error}"),
        (count, None) => count.to_string(),
    }
}

#[component]
fn Fact(label: &'static str, #[prop(into)] value: Signal<String>) -> impl IntoView {
    view! {
        <dt class="text-fg-tertiary">{label}</dt>
        <dd class="min-w-0 text-fg-secondary [overflow-wrap:anywhere]">{move || value.get()}</dd>
    }
}

#[component]
pub(super) fn Diagnostics(device: Memo<Option<DeviceSummary>>, device_id: String) -> impl IntoView {
    let entry = use_context::<DeviceMetricsStore>().map(|store| store.entry_for(device_id));
    view! {
        <details class="group">
            <summary class="glow-ring flex min-h-11 cursor-pointer list-none items-center gap-2 px-4 py-3 text-sm text-fg-secondary hover:text-fg-primary [&::-webkit-details-marker]:hidden">
                <span class="inline-flex text-fg-tertiary transition-transform duration-150 group-open:rotate-90">
                    <Icon icon=LuChevronRight width="14px" height="14px" />
                </span>
                "Connection and diagnostics"
            </summary>
            <div class="space-y-4 px-4 pb-4 text-xs leading-relaxed">
                {entry.map(|entry| {
                    let live = Memo::new(move |_| entry.with(|e| e.as_ref().map(|e| e.current.clone())));
                    let text = move |line: fn(&DeviceMetrics) -> String| {
                        Signal::derive(move || live.with(|live| live.as_ref().map(line).unwrap_or_default()))
                    };
                    let samples = Signal::derive(move || {
                        entry.with(|entry| {
                            entry
                                .iter()
                                .flat_map(|entry| &entry.fps_samples)
                                .map(|sample| f64::from(*sample))
                                .collect::<Vec<_>>()
                        })
                    });
                    view! {
                        <Show when=move || live.with(Option::is_some)>
                            <dl class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1.5 tabular-nums">
                                <Fact label="Updates" value=text(rate_line) />
                                <Fact label="Data" value=text(|live| data_rate(live.payload_bps_estimate)) />
                                <Fact label="Errors" value=text(error_line) />
                            </dl>
                            <div class="h-8">
                                <Sparkline
                                    values=samples
                                    stroke="var(--accent)"
                                    fill=true
                                    aria_label="Updates per second over the last half minute"
                                    class="h-full w-full"
                                />
                            </div>
                        </Show>
                    }
                })}
                {move || device.get().map(|device| view! {
                    <dl class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1.5">
                        {facts(&device).into_iter().map(|(label, value)| view! {
                            <Fact label=label value=Signal::stored(value) />
                        }).collect_view()}
                    </dl>
                })}
            </div>
        </details>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> DeviceMetrics {
        DeviceMetrics::default()
    }

    #[test]
    fn data_rates_read_in_the_largest_whole_unit() {
        assert_eq!(data_rate(512), "512 B/s");
        assert_eq!(data_rate(1_536), "1.5 KB/s");
        assert_eq!(data_rate(2 * 1024 * 1024), "2.0 MB/s");
    }

    #[test]
    fn a_device_with_nothing_to_send_is_resting_not_failing() {
        assert_eq!(
            rate_line(&DeviceMetrics {
                fps_queued: 41.0,
                ..metrics()
            }),
            "Resting, nothing new to send"
        );
        assert_eq!(
            rate_line(&DeviceMetrics {
                fps_queued: 41.0,
                last_transport_failed_sequence: 9,
                last_transport_completed_sequence: 4,
                ..metrics()
            }),
            "0 of 41 per second"
        );
    }

    #[test]
    fn errors_name_the_latest_one() {
        assert_eq!(error_line(&metrics()), "None");
        assert_eq!(
            error_line(&DeviceMetrics {
                errors_total: 3,
                last_error: Some("device busy".to_owned()),
                ..metrics()
            }),
            "3, last: device busy"
        );
    }
}
