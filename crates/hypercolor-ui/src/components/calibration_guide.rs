//! Help on the Effects page for using the calibration effect to line the
//! layout up with the real devices: what to run, in what order, and what to
//! look for.

use std::collections::HashMap;

use hypercolor_types::control::ControlValue;
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::api;
use crate::app::EffectsContext;
use crate::components::device_card::ACTION_BUTTON;
use crate::icons::*;
use crate::toasts;

/// One pass of the calibration effect.
#[derive(Clone, Copy)]
struct Step {
    /// The bundled preset that runs it.
    preset: &'static str,
    title: &'static str,
    look_for: &'static str,
}

const STEPS: [Step; 6] = [
    Step {
        preset: "Horizontal Sweep",
        title: "Left and right",
        look_for: "Each device should light as the bar passes its spot. A strip that fills backward is reversed.",
    },
    Step {
        preset: "Vertical Sweep",
        title: "Top and bottom",
        look_for: "Upper devices should light before lower ones.",
    },
    Step {
        preset: "Corner Compass",
        title: "Rotation",
        look_for: "Each corner should light where you expect it. A wrong corner means a rotated or mirrored device.",
    },
    Step {
        preset: "Quadrant Clock",
        title: "The whole layout",
        look_for: "The four quarters should light clockwise.",
    },
    Step {
        preset: "Diagonal Crosshair",
        title: "Exact position",
        look_for: "Follow where the bars cross. Nudge any device the crossing misses.",
    },
    Step {
        preset: "Expanding Rings",
        title: "Size",
        look_for: "Rings should start in the middle and reach every edge. A cut ring means a device is too small.",
    },
];

/// What someone sees, and what is wrong when they do.
const FIXES: [(&str, &str); 4] = [
    (
        "The sweep runs backward on one device",
        "Mirror it in the layout, or turn it by 180\u{b0}.",
    ),
    (
        "Colors land in the wrong corners",
        "Rotate the device. If their order is flipped too, mirror it.",
    ),
    (
        "The crossing misses part of a device",
        "Move the device first. Resize it only if part still stays dark.",
    ),
    (
        "Rings are off center or cut off",
        "Center the device on its real spot, then make it larger.",
    ),
];

#[component]
pub fn CalibrationGuide(
    #[prop(into)] effect_id: Signal<Option<String>>,
    #[prop(into)] control_values: Signal<HashMap<String, ControlValue>>,
    #[prop(into)] accent_rgb: Signal<String>,
) -> impl IntoView {
    let fx = expect_context::<EffectsContext>();
    let zones_ctx = expect_context::<crate::zones::ZonesContext>();

    let bundled_presets = api::daemon_resource(move || {
        let id = effect_id.get();
        async move {
            if let Some(id) = id {
                api::fetch_effect_presets(&id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|preset| preset.origin == api::EffectPresetOrigin::Bundled)
                    .collect()
            } else {
                Vec::<api::EffectPresetSummary>::new()
            }
        }
    });

    let preset_map = Memo::new(move |_| {
        bundled_presets
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|preset| (preset.name.clone(), preset))
            .collect::<HashMap<_, _>>()
    });
    // The step on screen now, whatever its speed and size were changed to.
    let running = Memo::new(move |_| {
        control_values.with(|values| {
            preset_map.with(|presets| {
                STEPS.iter().position(|step| {
                    presets.get(step.preset).is_some_and(|preset| {
                        ["pattern", "direction"].iter().all(|key| {
                            let now = control_label(values, key);
                            now.is_some() && now == control_label(&preset.controls, key)
                        })
                    })
                })
            })
        })
    });

    view! {
        <section
            class="@container rounded-xl border border-edge-subtle bg-surface-raised/80 p-3"
            style:border-top=move || format!("2px solid rgba({}, 0.2)", accent_rgb.get())
            aria-label="Calibration guide"
        >
            <h3 class="text-sm font-semibold text-fg-primary">"Line up your layout"</h3>
            <p class="mb-2 mt-0.5 text-xs leading-relaxed text-fg-secondary">
                "Run these in order and watch your devices. Fix what looks off in Studio before the next one."
            </p>
            <ol class="divide-y divide-edge-subtle/60">
                {STEPS.into_iter().enumerate().map(|(index, step)| {
                    let template = Signal::derive(move || {
                        preset_map.with(|presets| presets.get(step.preset).cloned())
                    });
                    let is_running = Memo::new(move |_| running.get() == Some(index));
                    let on_apply = move |_| {
                            let Some(template) = template.get_untracked() else {
                                toasts::toast_error("This step is not available");
                                return;
                            };
                            let Some(active_effect_id) = effect_id.get_untracked() else {
                                toasts::toast_error("Start the calibration effect first");
                                return;
                            };
                            let target_zone = zones_ctx.focused_zone_id_untracked();
                            let Some((observed_target, fence)) = zones_ctx
                                .effect_target_untracked(
                                    &active_effect_id,
                                    target_zone.as_deref(),
                                )
                            else {
                                toasts::toast_error("Start the calibration effect first");
                                return;
                            };
                            let preset_id = template.id;
                            leptos::task::spawn_local(async move {
                                match api::apply_effect_preset(
                                    &active_effect_id,
                                    &preset_id,
                                    Some(&observed_target.zone_id),
                                    &fence,
                                )
                                .await
                                {
                                    Ok(target) => {
                                        fx.adopt_replacement_target(&observed_target, target);
                                        fx.refresh_active_effect();

                                    }
                                    Err(error) => {
                                        toasts::toast_error(&format!(
                                            "Could not run this step: {error}"
                                        ));
                                    }
                                }
                            });
                        };
                    view! {
                        <li
                            class="flex items-start gap-2.5 py-2"
                            aria-current=move || is_running.get().then_some("step")
                        >
                            <span
                                class="mt-px inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-caption font-medium tabular-nums"
                                class=("bg-accent-subtle", move || is_running.get())
                                class=("text-accent", move || is_running.get())
                                class=("bg-surface-overlay", move || !is_running.get())
                                class=("text-fg-secondary", move || !is_running.get())
                            >
                                {index + 1}
                            </span>
                            <div class="min-w-0 flex-1">
                                <p class="text-xs font-medium leading-5 text-fg-primary">{step.title}</p>
                                <p class="text-xs leading-relaxed text-fg-secondary">{step.look_for}</p>
                            </div>
                            <button
                                type="button"
                                class=ACTION_BUTTON
                                aria-label=format!("Run {}", step.title)
                                on:click=on_apply
                            >
                                {move || if is_running.get() { "Running" } else { "Run" }}
                            </button>
                        </li>
                    }
                }).collect_view()}
            </ol>
            <details class="group border-t border-edge-subtle/60 pt-1">
                <summary class="glow-ring flex min-h-8 cursor-pointer list-none items-center gap-1.5 rounded text-xs text-fg-secondary hover:text-fg-primary pointer-coarse:min-h-11 [&::-webkit-details-marker]:hidden">
                    <span class="inline-flex text-fg-tertiary transition-transform duration-150 group-open:rotate-90">
                        <Icon icon=LuChevronRight width="13px" height="13px" />
                    </span>
                    "Something looks wrong"
                </summary>
                <dl class="space-y-2 pb-1 pl-5 pt-1 text-xs leading-relaxed">
                    {FIXES.into_iter().map(|(problem, fix)| view! {
                        <div>
                            <dt class="font-medium text-fg-primary">{problem}</dt>
                            <dd class="text-fg-secondary">{fix}</dd>
                        </div>
                    }).collect_view()}
                </dl>
            </details>
        </section>
    }
}

fn control_label(values: &HashMap<String, ControlValue>, key: &str) -> Option<String> {
    values.get(key).and_then(|value| match value {
        ControlValue::Enum(label) | ControlValue::Text(label) => Some(label.clone()),
        _ => None,
    })
}
