//! Shared capture pipeline controls, surfaced beside the control panel of
//! screen-reactive effects.
//!
//! These write the daemon's `capture.*` config (live-applied), not effect
//! controls: one screen pipeline feeds every screen-reactive effect and
//! layer, so the knobs are deliberately global and marked as shared. The
//! group renders in the ControlPanel idiom so it reads as part of the
//! effect's rack.

use leptos::prelude::*;

use hypercolor_types::config::HypercolorConfig;

use super::{COLUMNS, LABEL};
use crate::api;
use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::value_slider::{ValueFormat, ValueRange, ValueSlider};
use crate::config_state::{
    ConfigContext, ConfigLock, INSTALLATION_LOCK_NOTICE, apply_config_key, config_write_lock,
};

struct CaptureKnob {
    key: &'static str,
    label: &'static str,
    tooltip: &'static str,
    min: f32,
    max: f32,
    read: fn(&HypercolorConfig) -> f32,
}

/// Every knob moves by this much, and is written to two places.
const STEP: f32 = 0.05;

const CAPTURE_KNOBS: [CaptureKnob; 4] = [
    CaptureKnob {
        key: "capture.saturation",
        label: "Saturation",
        tooltip: "How vivid the colors taken from the screen are",
        min: 0.0,
        max: 2.5,
        read: |cfg| cfg.capture.saturation,
    },
    CaptureKnob {
        key: "capture.brightness",
        label: "Brightness",
        tooltip: "How bright the colors taken from the screen are",
        min: 0.0,
        max: 2.0,
        read: |cfg| cfg.capture.brightness,
    },
    CaptureKnob {
        key: "capture.gamma",
        label: "Gamma",
        tooltip: "Above 1 deepens dark scenes, below 1 lifts them",
        min: 0.4,
        max: 2.5,
        read: |cfg| cfg.capture.gamma,
    },
    CaptureKnob {
        key: "capture.smoothing",
        label: "Smoothing",
        tooltip: "Low follows the screen gently, high follows every change",
        min: 0.05,
        max: 1.0,
        read: |cfg| cfg.capture.smoothing,
    },
];

/// Shared capture tuning rack, rendered only for screen-reactive effects.
#[component]
pub fn CaptureSharedControls(
    #[prop(into)] visible: Signal<bool>,
    #[prop(into)] accent_rgb: Signal<String>,
) -> impl IntoView {
    let config_ctx = expect_context::<ConfigContext>();
    let lock = config_write_lock("capture");
    let locked = Signal::derive(move || lock.get().is_some());

    let write = move |key: &'static str, value: f32| {
        let json_value = serde_json::json!((f64::from(value) * 100.0).round() / 100.0);
        config_ctx.set_config.update(|cfg| {
            if let Some(cfg) = cfg {
                apply_config_key(cfg, key, &json_value);
            }
        });
        leptos::task::spawn_local(async move {
            if let Err(e) = api::set_config_value(key, &json_value).await {
                leptos::logging::warn!("Capture config set failed: {e}");
                crate::config_state::report_config_write_failure(
                    key,
                    crate::config_state::ConfigWrite::Change,
                    &e,
                );
                config_ctx.refresh.run(());
            }
        });
    };

    view! {
        <Show when=move || visible.get()>
            <div
                class="@container mt-1 border-t border-edge-subtle pt-2"
                role="group"
                aria-label="Screen capture"
            >
                <div class="flex flex-wrap items-baseline justify-between gap-x-3 pb-0.5">
                    <h4 class=label_class(LabelSize::Micro, LabelTone::Default)>"Screen capture"</h4>
                    <span class="text-caption text-fg-tertiary">
                        {move || match lock.get() {
                            Some(ConfigLock::Installation) => INSTALLATION_LOCK_NOTICE,
                            Some(ConfigLock::Credential) => {
                                "Locked in this browser. Change these in the Hypercolor app."
                            }
                            None => "Shared by every effect that follows your screen",
                        }}
                    </span>
                </div>
                <div class=COLUMNS class:opacity-60=move || locked.get()>
                    {move || {
                        let accent = accent_rgb.get();
                        let shipped = HypercolorConfig::default();
                        CAPTURE_KNOBS
                            .iter()
                            .map(|knob| {
                                let config = config_ctx.config;
                                let default = (knob.read)(&shipped);
                                view! {
                                    <div class="break-inside-avoid">
                                        <ValueSlider
                                            label=knob.label
                                            value=Signal::derive(move || {
                                                config.with(|cfg| cfg.as_ref().map_or(default, knob.read))
                                            })
                                            range=ValueRange {
                                                min: knob.min,
                                                max: knob.max,
                                                step: STEP,
                                            }
                                            format=ValueFormat::plain(2)
                                            default=Some(default)
                                            on_commit=Some(Callback::new(move |value| write(knob.key, value)))
                                            accent_rgb=Some(accent.clone())
                                            tooltip=Some(knob.tooltip.to_owned())
                                            label_class=LABEL
                                            stacked=true
                                            disabled=locked
                                        />
                                    </div>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </div>
        </Show>
    }
}
