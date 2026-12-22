//! Audio controls and a signal check using the current effect's demand.

use leptos::prelude::*;

use hypercolor_types::config::HypercolorConfig;

use crate::api::InputSourceStatus;
use crate::app::WsContext;
use crate::components::settings_controls::*;
use crate::icons::*;
use crate::ws::messages::ConnectionState;

use super::{SettingsStatus, read_config};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    Off,
    Disabled,
    Offline,
    Checking,
    Idle,
    Denied,
    Missing,
    NoMonitor,
    Stale,
    Unavailable,
    Listening,
}

impl Capture {
    fn from_source(source: &InputSourceStatus) -> Self {
        match source
            .lifecycle_issue
            .as_ref()
            .or(source.issue.as_ref())
            .map(|issue| issue.code.as_str())
        {
            Some("audio_permission_denied") => return Self::Denied,
            Some("audio_device_lost") => return Self::Missing,
            Some("audio_loopback_unavailable") => return Self::NoMonitor,
            _ => {}
        }
        if source.denied_resource_count > 0 {
            Self::Denied
        } else if matches!(source.state.as_str(), "failed" | "unavailable") {
            Self::Unavailable
        } else if !source.demanded {
            Self::Idle
        } else if source.freshness == "stale" {
            Self::Stale
        } else if source.freshness == "awaiting_sample" || source.state == "starting" {
            Self::Checking
        } else if matches!(source.state.as_str(), "live" | "degraded") {
            Self::Listening
        } else {
            Self::Unavailable
        }
    }

    fn hint(self, signal: bool) -> &'static str {
        match self {
            Self::Off => "Audio capture is off.",
            Self::Disabled => "Choose an audio device to receive a signal.",
            Self::Offline => "Disconnected. Waiting for Hypercolor to reconnect.",
            Self::Checking => "Checking audio...",
            Self::Idle => {
                "Idle. Apply an audio effect like Iris, then play music to check the levels."
            }
            Self::Denied => {
                "Audio access denied. Allow Hypercolor to record audio in system settings."
            }
            Self::Missing => "Device unavailable. Reconnect it or choose another source.",
            Self::NoMonitor => "Playback unavailable. Choose another source to use audio effects.",
            Self::Stale => "Signal stopped. Check the device connection or change the source.",
            Self::Unavailable => "Audio unavailable. Check the source and try again.",
            Self::Listening if signal => "Signal detected",
            Self::Listening => "Quiet. Play music to check the levels.",
        }
    }
}

#[component]
fn LevelBar(
    label: &'static str,
    #[prop(into)] value: Signal<f32>,
    color: &'static str,
) -> impl IntoView {
    view! {
        <div class="flex items-center gap-2 min-w-0">
            <span class="text-caption font-mono text-fg-secondary w-10 shrink-0 uppercase">{label}</span>
            <div role="meter" aria-label=label aria-valuemin="0" aria-valuemax="100"
                aria-valuenow=move || format!("{:.0}", (value.get() * 100.0).clamp(0.0,100.0))
                class="flex-1 h-1.5 rounded-full overflow-hidden bg-edge-subtle">
                <div class=format!("h-full rounded-full motion-safe:transition-[width] duration-100 {color}")
                    style:width=move || format!("{}%", (value.get() * 100.0).clamp(0.0,100.0)) />
            </div>
        </div>
    }
}

#[component]
fn AudioVuMeter(enabled: Signal<bool>, device: Signal<String>) -> impl IntoView {
    let ws = expect_context::<WsContext>();
    let status = expect_context::<SettingsStatus>();
    let capture = Memo::new(move |_| {
        if !enabled.get() {
            Capture::Off
        } else if device.get() == "none" {
            Capture::Disabled
        } else if ws.connection_state.get() != ConnectionState::Connected {
            Capture::Offline
        } else {
            status.with(|status| match status {
                None => Capture::Checking,
                Some(Err(_)) => Capture::Unavailable,
                Some(Ok(status)) => status
                    .input
                    .sources
                    .iter()
                    .find(|s| s.kind == "audio" && !s.retired)
                    .map_or(Capture::Missing, Capture::from_source),
            })
        }
    });
    let sample = Signal::derive(move || {
        if capture.get() == Capture::Listening {
            ws.audio_level.get()
        } else {
            Default::default()
        }
    });
    let hint = Memo::new(move |_| capture.get().hint(sample.get().level > 0.01));
    view! {
        <div class="rounded-lg bg-surface-overlay/40 border border-edge-subtle p-3 my-2 space-y-3">
            <div class="flex gap-3 items-center justify-between text-xs text-fg-secondary">
                <span data-testid="audio-hint">{move || hint.get()}</span>
                <Show when=move || capture.get() == Capture::Listening>
                    <span class="font-mono tabular-nums shrink-0 flex items-center gap-2">
                        <span class="rounded-full w-2 h-2 bg-edge-subtle"
                            class=("bg-accent!", move || sample.get().beat) />
                        {move || {
                            let level = sample.get().level;
                            if level > 0.001 { format!("{:.0} dB", 20.0 * level.log10()) } else { "< -60 dB".to_owned() }
                        }}
                    </span>
                </Show>
            </div>
            <Show when=move || enabled.get() && device.get() != "none">
                <div class="grid grid-cols-1 lg:grid-cols-3 gap-x-4 gap-y-2">
                    <div class="lg:col-span-3">
                        <LevelBar label="Level" value=Signal::derive(move || sample.get().level) color="bg-status-info" />
                    </div>
                    <LevelBar label="Bass" value=Signal::derive(move || sample.get().bass) color="bg-accent" />
                    <LevelBar label="Mid" value=Signal::derive(move || sample.get().mid) color="bg-status-success" />
                    <LevelBar label="High" value=Signal::derive(move || sample.get().treble) color="bg-status-warning" />
                </div>
            </Show>
        </div>
    }
}

// ── Audio ──────────────────────────────────────────────────────────────────

#[component]
pub fn AudioSection(
    #[prop(into)] config: Signal<Option<HypercolorConfig>>,
    on_change: Callback<(String, serde_json::Value)>,
    on_reset: Callback<String>,
    #[prop(into)] audio_devices: Signal<Vec<(String, String)>>,
    #[prop(into)] audio_device_placeholder: Signal<String>,
    #[prop(into)] audio_device_disabled: Signal<bool>,
) -> impl IntoView {
    let enabled = Signal::derive(move || read_config(config, |cfg| cfg.audio.enabled));
    let device = Signal::derive(move || read_config(config, |cfg| cfg.audio.device.clone()));
    let fft_size =
        Signal::derive(move || read_config(config, |cfg| cfg.audio.fft_size.to_string()));
    let smoothing =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.audio.smoothing)));
    let noise_gate =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.audio.noise_gate)));
    let beat_sensitivity =
        Signal::derive(move || read_config(config, |cfg| f64::from(cfg.audio.beat_sensitivity)));

    let fft_options = vec![
        ("256".to_string(), "256".to_string()),
        ("512".to_string(), "512".to_string()),
        ("1024".to_string(), "1024 (default)".to_string()),
        ("2048".to_string(), "2048".to_string()),
        ("4096".to_string(), "4096".to_string()),
    ];

    view! {
        <section id="section-audio" class="pt-5 pb-3 space-y-0">
            <SectionHeader title="Audio" icon=LuAudioLines />
            <CaptureLockNotice subject="The audio capture switch and device" />
            <SettingToggle
                label="Audio capture"
                description="Listen when an audio effect needs sound."
                key="audio.enabled"
                value=enabled
                on_change=on_change
            />
            <SettingDropdown
                label="Audio source"
                description="System Monitor follows the default playback device. To use a microphone, select it explicitly."
                key="audio.device"
                value=device
                options=audio_devices
                placeholder=audio_device_placeholder
                disabled=audio_device_disabled
                on_change=on_change
            />
            <AudioVuMeter enabled=enabled device=device />
            <AdvancedDisclosure>
                <SettingDropdown
                    label="FFT Size"
                    description="Higher values give finer frequency detail and add latency."
                    key="audio.fft_size"
                    value=fft_size
                    options=Signal::stored(fft_options)
                    on_change=on_change
                    numeric=true
                />
                <SettingSlider
                    label="Smoothing"
                    description="Temporal smoothing for spectrum analysis"
                    key="audio.smoothing"
                    value=smoothing
                    on_change=on_change
                    min=0.0 max=1.0 step=0.01
                />
                <SettingSlider
                    label="Noise Gate"
                    description="Minimum signal threshold to filter background noise"
                    key="audio.noise_gate"
                    value=noise_gate
                    on_change=on_change
                    min=0.0 max=0.5 step=0.01
                />
                <SettingSlider
                    label="Beat Threshold"
                    description="Higher values trigger only on strong hits like kicks"
                    key="audio.beat_sensitivity"
                    value=beat_sensitivity
                    on_change=on_change
                    min=0.0 max=2.0 step=0.05
                />
            </AdvancedDisclosure>
            <SectionReset section_label="Audio" on_reset=Callback::new(move |()| on_reset.run("audio".to_string())) />
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::InputSourceIssueStatus;

    #[test]
    fn stale_and_inactive_sources_do_not_reuse_a_previous_level() {
        let mut source = InputSourceStatus {
            kind: "audio".into(),
            state: "live".into(),
            freshness: "fresh".into(),
            ..InputSourceStatus::default()
        };
        assert_eq!(Capture::from_source(&source), Capture::Idle);
        source.demanded = true;
        let listening = Capture::from_source(&source);
        assert_eq!(listening, Capture::Listening);
        assert_ne!(listening.hint(false), listening.hint(true));
        source.freshness = "stale".into();
        assert_eq!(Capture::from_source(&source), Capture::Stale);
        source.lifecycle_issue = Some(InputSourceIssueStatus {
            code: "audio_permission_denied".into(),
            ..InputSourceIssueStatus::default()
        });
        assert_eq!(Capture::from_source(&source), Capture::Denied);
        source
            .lifecycle_issue
            .as_mut()
            .expect("lifecycle issue")
            .code = "audio_device_lost".into();
        assert_eq!(Capture::from_source(&source), Capture::Missing);
    }
}
