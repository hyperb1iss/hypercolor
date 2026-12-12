//! Reusable setting control components for the Settings page.

use hypercolor_leptos_ext::events::{Change, Input};
use leptos::prelude::*;
use leptos_icons::Icon;

use crate::components::section_label::{LabelSize, LabelTone, label_class};
use crate::components::silk_select::SilkSelect;
use crate::config_state::{ConfigSchemaContext, protected_write_locked};
use crate::icons::*;

// ── Section Header ─────────────────────────────────────────────────────────

/// Large section header used between settings groups. Uses the canonical
/// `Section` size from the shared label system with a purple icon accent.
#[component]
pub fn SectionHeader(title: &'static str, icon: icondata_core::Icon) -> impl IntoView {
    view! {
        <div class="flex items-center gap-2.5 mb-5">
            <Icon icon=icon width="16px" height="16px" style="color: rgba(225, 53, 255, 0.6)" />
            <h2 class=label_class(LabelSize::Section, LabelTone::Default)>{title}</h2>
        </div>
    }
}

// ── Row Marks ──────────────────────────────────────────────────────────────

/// The marks beside a control's label, derived from the daemon's config
/// key registry, and whether the row is locked.
///
/// A key that only applies at the next daemon start gets the restart
/// badge. A capture key this session has no credential to write gets a
/// lock, and the row goes inert, so nobody is offered a change the
/// daemon would turn down.
///
/// `policy_key` names the real key to ask about when the control's own
/// key is a UI-local composite that fans out to several real ones. No
/// mark renders until the schema arrives, so the row states what the
/// daemon reports rather than what the UI guesses.
fn row_marks_for(policy_key: Option<String>, key: &str) -> (impl IntoView + use<>, Signal<bool>) {
    let key = policy_key.unwrap_or_else(|| key.to_owned());
    let schema = use_context::<ConfigSchemaContext>();
    let locked = protected_write_locked(&key);
    let restart = move || {
        schema
            .filter(|schema| schema.requires_restart(&key))
            .map(|_| restart_badge())
    };
    let lock = move || locked.get().then(lock_mark);
    ((restart, lock), locked)
}

fn lock_mark() -> impl IntoView {
    view! {
        <span
            class="inline-flex items-center"
            title="Locked in this browser. Change it from the Hypercolor app."
        >
            <Icon icon=LuLock width="11px" height="11px" style="color: rgba(139, 133, 160, 0.85)" />
        </span>
    }
}

/// One line above a section's locked rows saying why they are locked.
/// Renders only while this session cannot write capture settings.
#[component]
pub fn CaptureLockNotice(
    /// What is locked, as the start of a sentence: "Screen capture settings".
    subject: &'static str,
) -> impl IntoView {
    let locked = crate::config_state::capture_settings_locked();
    view! {
        <Show when=move || locked.get()>
            <div
                class="flex items-start gap-2 rounded-lg border border-edge-subtle bg-surface-overlay/40 px-3 py-2 mb-2 text-xs text-fg-secondary"
                role="note"
            >
                <span class="mt-px shrink-0">
                    <Icon icon=LuLock width="12px" height="12px" style="color: rgba(225, 53, 255, 0.6)" />
                </span>
                <span>
                    {crate::config_state::capture_lock_notice(subject, false)}
                </span>
            </div>
        </Show>
    }
}

fn restart_badge() -> impl IntoView {
    view! {
        <span
            class="text-[9px] font-mono px-1.5 py-0.5 rounded"
            style="color: rgba(241, 250, 140, 0.7); background: rgba(241, 250, 140, 0.08)"
        >
            "restart"
        </span>
    }
}

// ── Setting Toggle ─────────────────────────────────────────────────────────

#[component]
pub fn SettingToggle(
    #[prop(into)] label: String,
    #[prop(into)] description: String,
    #[prop(into)] key: String,
    #[prop(into)] value: Signal<bool>,
    on_change: Callback<(String, serde_json::Value)>,
    #[prop(into, optional)] policy_key: Option<String>,
) -> impl IntoView {
    let (badge, locked) = row_marks_for(policy_key, &key);
    let key_owned = key;
    view! {
        <div class="flex items-start justify-between gap-4 py-3 setting-row"
        >
            <div class="flex-1 min-w-0">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label.clone()}</span>
                    {badge}
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>
            <button
                role="switch"
                disabled=locked
                aria-label=label
                aria-checked=move || value.get().to_string()
                class="relative touch-hit-y w-11 h-6 rounded-full transition-all duration-200 shrink-0 mt-0.5 cursor-pointer disabled:cursor-not-allowed disabled:opacity-60"
                style=move || if value.get() {
                    "background: rgba(225, 53, 255, 0.5); box-shadow: 0 0 10px rgba(225, 53, 255, 0.25)"
                } else {
                    "background: rgba(139, 133, 160, 0.2)"
                }
                on:click=move |_| {
                    on_change.run((key_owned.clone(), serde_json::json!(!value.get())));
                }
            >
                <span
                    class="absolute left-0.5 top-0.5 w-5 h-5 rounded-full shadow-sm transition-transform duration-200"
                    style=move || if value.get() {
                        "transform: translateX(22px); background: rgb(225, 53, 255)"
                    } else {
                        "transform: translateX(0); background: rgba(200, 200, 210, 0.6)"
                    }
                />
            </button>
        </div>
    }
}

// ── Setting Slider ─────────────────────────────────────────────────────────

#[component]
pub fn SettingSlider(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<f64>,
    on_change: Callback<(String, serde_json::Value)>,
    min: f64,
    max: f64,
    step: f64,
    #[prop(into, optional)] policy_key: Option<String>,
    #[prop(default = 2)] decimals: usize,
    #[prop(default = false)] integer: bool,
) -> impl IntoView {
    let (badge, locked) = row_marks_for(policy_key, key);
    let key_owned = key.to_string();
    let fmt = move || {
        let v = value.get();
        if decimals == 0 {
            format!("{v:.0}")
        } else {
            format!("{v:.prec$}", prec = decimals)
        }
    };
    view! {
        // Phones stack label over a full-width slider (same shape as the
        // select row below); the desktop keeps the label|control split.
        <div class="flex flex-col gap-2 py-3 setting-row md:flex-row md:items-start md:justify-between md:gap-4"
            inert=move || locked.get()
        >
            <div class="flex-1 min-w-0">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label}</span>
                    {badge}
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>
            <div class="flex items-center gap-3 shrink-0 max-md:shrink max-md:w-full">
                <input
                    type="range"
                    aria-label=label
                    class="w-28 h-1 rounded-full appearance-none cursor-pointer max-md:w-full max-md:flex-1 max-md:h-1.5"
                    style="accent-color: rgb(225, 53, 255); background: rgba(139, 133, 160, 0.15)"
                    prop:value=move || value.get().to_string()
                    min=min.to_string()
                    max=max.to_string()
                    step=step.to_string()
                    on:change=move |ev| {
                        let event = Change::from_event(ev);
                        if let Some(val) = event.value::<f64>() {
                            let json_val = if integer {
                                serde_json::json!(val as i64)
                            } else {
                                serde_json::json!(val)
                            };
                            on_change.run((key_owned.clone(), json_val));
                        }
                    }
                />
                <span class="text-xs font-mono text-fg-tertiary tabular-nums w-12 text-right">
                    {fmt}
                </span>
            </div>
        </div>
    }
}

// ── Setting Segmented ──────────────────────────────────────────────────────

/// A segmented-button picker for discrete presets. Values are strings so it can
/// back either textual or numeric keys (numeric values should be stringified in
/// the `options` slot and the caller should set `numeric=true`).
#[component]
pub fn SettingSegmented(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(into)] options: Signal<Vec<(String, String)>>,
    on_change: Callback<(String, serde_json::Value)>,
    #[prop(into, optional)] policy_key: Option<String>,
    #[prop(default = false)] numeric: bool,
) -> impl IntoView {
    let (badge, locked) = row_marks_for(policy_key, key);
    let key_owned = key.to_string();
    view! {
        <div class="flex items-start justify-between gap-4 py-3 setting-row max-lg:flex-col max-lg:gap-2"
            inert=move || locked.get()
        >
            <div class="flex-1 min-w-0">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label}</span>
                    {badge}
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>
            <div
                role="group" aria-label=label
                class="flex flex-wrap items-center gap-0.5 p-0.5 rounded-lg"
                style="background: rgba(139, 133, 160, 0.08); border: 1px solid rgba(139, 133, 160, 0.12)"
            >
                {move || {
                    let current = value.get();
                    options.get().into_iter().map(|(val, label)| {
                        let is_selected = current == val;
                        let key_click = key_owned.clone();
                        let val_click = val.clone();
                        view! {
                            <button
                                aria-pressed=is_selected.to_string()
                                class="px-2.5 py-1 text-xs font-mono rounded-md transition-all duration-150 cursor-pointer tabular-nums"
                                style=move || if is_selected {
                                    "color: rgb(230, 237, 243); background: rgba(225, 53, 255, 0.18); box-shadow: 0 0 8px rgba(225, 53, 255, 0.15)"
                                } else {
                                    "color: rgba(139, 133, 160, 0.7); background: transparent"
                                }
                                on:click=move |_| {
                                    let json_val = if numeric {
                                        val_click.parse::<i64>()
                                            .map(|n| serde_json::json!(n))
                                            .unwrap_or_else(|_| serde_json::json!(val_click))
                                    } else {
                                        serde_json::json!(val_click)
                                    };
                                    on_change.run((key_click.clone(), json_val));
                                }
                            >
                                {label}
                            </button>
                        }
                    }).collect_view()
                }}
            </div>
        </div>
    }
}

// ── Setting Dropdown ───────────────────────────────────────────────────────

#[component]
pub fn SettingDropdown(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<String>,
    #[prop(into)] options: Signal<Vec<(String, String)>>,
    on_change: Callback<(String, serde_json::Value)>,
    #[prop(into, optional)] placeholder: MaybeProp<String>,
    #[prop(into, optional)] disabled: MaybeProp<bool>,
    #[prop(into, optional)] policy_key: Option<String>,
    #[prop(default = false)] numeric: bool,
) -> impl IntoView {
    let (badge, locked) = row_marks_for(policy_key, key);
    let key_owned = key.to_string();
    view! {
        <div class="flex flex-col gap-3 py-3 setting-row lg:flex-row lg:items-start lg:justify-between"
        >
            <div class="flex-1 min-w-0">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label}</span>
                    {badge}
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>
            <div class="w-full lg:w-auto lg:min-w-[16rem] lg:max-w-[55%] lg:shrink-0">
                <SilkSelect
                    value=value
                    options=options
                    aria_label=label
                    placeholder=placeholder
                    disabled=Signal::derive(move || locked.get() || disabled.get().unwrap_or(false))
                    on_change=Callback::new(move |str_val: String| {
                        let json_val = if numeric {
                            str_val.parse::<i64>()
                                .map(|n| serde_json::json!(n))
                                .unwrap_or_else(|_| serde_json::json!(str_val))
                        } else {
                            serde_json::json!(str_val)
                        };
                        on_change.run((key_owned.clone(), json_val));
                    })
                    class="bg-surface-overlay/60 border border-edge-subtle px-3 py-1.5 text-sm text-fg-primary"
                />
            </div>
        </div>
    }
}

// ── Setting Text Input ─────────────────────────────────────────────────────

#[component]
pub fn SettingTextInput(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<String>,
    on_change: Callback<(String, serde_json::Value)>,
    #[prop(into, optional)] policy_key: Option<String>,
    #[prop(default = "")] placeholder: &'static str,
) -> impl IntoView {
    let (badge, locked) = row_marks_for(policy_key, key);
    let key_owned = key.to_string();
    view! {
        <div class="flex items-start justify-between gap-4 py-3 setting-row max-lg:flex-col max-lg:gap-2"
            inert=move || locked.get()
        >
            <div class="flex-1 min-w-0">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label}</span>
                    {badge}
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>
            <input
                type="text"
                aria-label=label
                class="bg-surface-overlay/60 border border-edge-subtle rounded-lg px-3 py-1.5 text-sm text-fg-primary
                       placeholder-fg-tertiary/40 focus:outline-none focus:border-accent-muted shrink-0 w-48"
                prop:value=move || value.get()
                placeholder=placeholder
                on:change=move |ev| {
                    let event = Change::from_event(ev);
                    if let Some(value) = event.value_string() {
                        on_change.run((key_owned.clone(), serde_json::json!(value)));
                    }
                }
            />
        </div>
    }
}

// ── Setting Number Input ───────────────────────────────────────────────────

#[component]
pub fn SettingNumberInput(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] value: Signal<f64>,
    on_change: Callback<(String, serde_json::Value)>,
    min: f64,
    max: f64,
    step: f64,
    #[prop(into, optional)] policy_key: Option<String>,
    #[prop(default = true)] integer: bool,
) -> impl IntoView {
    let (badge, locked) = row_marks_for(policy_key, key);
    let key_owned = key.to_string();
    let key_dec = key.to_string();
    let key_inc = key.to_string();
    let commit = move |v: f64| {
        let clamped = v.clamp(min, max);
        if integer {
            serde_json::json!(clamped as i64)
        } else {
            serde_json::json!(clamped)
        }
    };
    view! {
        <div class="flex items-start justify-between gap-4 py-3 setting-row max-lg:flex-col max-lg:gap-2"
            inert=move || locked.get()
        >
            <div class="flex-1 min-w-0">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label}</span>
                    {badge}
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>
            <div class="flex items-center gap-1 shrink-0">
                <button
                    aria-label=format!("Decrease {label}")
                    class="w-7 h-7 rounded-md flex items-center justify-center text-fg-tertiary
                           hover:text-fg-primary hover:bg-surface-hover/40 transition-colors"
                    on:click=move |_| {
                        let val = commit(value.get() - step);
                        on_change.run((key_dec.clone(), val));
                    }
                >
                    <Icon icon=LuMinus width="12px" height="12px" />
                </button>
                <input
                    type="number"
                    aria-label=label
                    class="bg-surface-overlay/60 border border-edge-subtle rounded-lg px-2 py-1 text-sm text-fg-primary
                           text-center font-mono tabular-nums w-20 focus:outline-none focus:border-accent-muted
                           [appearance:textfield] [&::-webkit-outer-spin-button]:appearance-none [&::-webkit-inner-spin-button]:appearance-none"
                    prop:value=move || {
                        if integer { format!("{:.0}", value.get()) } else { format!("{}", value.get()) }
                    }
                    min=min.to_string()
                    max=max.to_string()
                    step=step.to_string()
                    on:change=move |ev| {
                        let event = Change::from_event(ev);
                        if let Some(v) = event.value::<f64>() {
                            let val = commit(v);
                            on_change.run((key_owned.clone(), val));
                        }
                    }
                />
                <button
                    aria-label=format!("Increase {label}")
                    class="w-7 h-7 rounded-md flex items-center justify-center text-fg-tertiary
                           hover:text-fg-primary hover:bg-surface-hover/40 transition-colors"
                    on:click=move |_| {
                        let val = commit(value.get() + step);
                        on_change.run((key_inc.clone(), val));
                    }
                >
                    <Icon icon=LuPlus width="12px" height="12px" />
                </button>
            </div>
        </div>
    }
}

// ── Setting Path List ──────────────────────────────────────────────────────

#[component]
pub fn SettingPathList(
    label: &'static str,
    description: &'static str,
    key: &'static str,
    #[prop(into)] paths: Signal<Vec<String>>,
    on_change: Callback<(String, serde_json::Value)>,
) -> impl IntoView {
    let key_owned = key.to_string();
    let key_add = key.to_string();
    let key_add_btn = key.to_string();
    let (new_path, set_new_path) = signal(String::new());

    view! {
        <div class="py-3 setting-row">
            <div class="mb-3">
                <div class="flex items-center gap-2">
                    <span class="text-sm text-fg-primary font-medium">{label}</span>
                </div>
                <div class="text-xs text-fg-secondary mt-0.5">{description}</div>
            </div>

            // Current paths
            <div class="space-y-1.5 mb-3">
                {move || {
                    let current_paths = paths.get();
                    if current_paths.is_empty() {
                        view! {
                            <div class="text-xs text-fg-tertiary/50 italic px-3 py-2">"No custom directories"</div>
                        }.into_any()
                    } else {
                        let key_for_remove = key_owned.clone();
                        current_paths.into_iter().enumerate().map(move |(i, path)| {
                            let key_rm = key_for_remove.clone();
                            view! {
                                <div class="flex items-center gap-2 px-3 py-1.5 rounded-lg bg-surface-overlay/30 group">
                                    <Icon icon=LuFolder width="13px" height="13px" style="color: rgba(128, 255, 234, 0.5)" />
                                    <span class="text-xs text-fg-secondary font-mono flex-1 truncate">{path.clone()}</span>
                                    <button
                                        aria-label=format!("Remove {path}")
                                        class="touch-reveal touch-hit relative w-5 h-5 rounded flex items-center justify-center text-fg-tertiary/30
                                               hover:text-status-error transition-colors opacity-0 group-hover:opacity-100"
                                        on:click=move |_| {
                                            let mut updated = paths.get();
                                            if i < updated.len() {
                                                updated.remove(i);
                                                on_change.run((key_rm.clone(), serde_json::json!(updated)));
                                            }
                                        }
                                    >
                                        <Icon icon=LuX width="12px" height="12px" />
                                    </button>
                                </div>
                            }
                        }).collect_view().into_any()
                    }
                }}
            </div>

            // Add new path
            <div class="flex items-center gap-2">
                <input
                    type="text"
                    aria-label=label
                    class="min-w-0 flex-1 bg-surface-overlay/40 border border-edge-subtle rounded-lg px-3 py-1.5 text-xs text-fg-primary
                           font-mono placeholder-fg-tertiary/30 focus:outline-none focus:border-accent-muted"
                    placeholder="Path to effects directory"
                    prop:value=move || new_path.get()
                    on:input=move |ev| {
                        let event = Input::from_event(ev);
                        if let Some(value) = event.value_string() {
                            set_new_path.set(value);
                        }
                    }
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" {
                            let path = new_path.get().trim().to_string();
                            if !path.is_empty() {
                                let mut current = paths.get();
                                current.push(path);
                                on_change.run((key_add.clone(), serde_json::json!(current)));
                                set_new_path.set(String::new());
                            }
                        }
                    }
                />
                <button
                    aria-label="Add effects directory"
                    class="w-7 h-7 rounded-lg flex items-center justify-center border border-edge-subtle
                           text-fg-tertiary hover:text-accent hover:border-accent-muted transition-colors"
                    on:click=move |_| {
                        let path = new_path.get().trim().to_string();
                        if !path.is_empty() {
                            let mut current = paths.get();
                            current.push(path);
                            on_change.run((key_add_btn.clone(), serde_json::json!(current)));
                            set_new_path.set(String::new());
                        }
                    }
                >
                    <Icon icon=LuPlus width="14px" height="14px" />
                </button>
            </div>
        </div>
    }
}

// ── Section Reset ──────────────────────────────────────────────────────────

#[component]
pub fn SectionReset(section_label: &'static str, on_reset: Callback<()>) -> impl IntoView {
    let (confirming, set_confirming) = signal(false);
    view! {
        <div class="pt-3 mt-1">
            {move || if confirming.get() {
                view! {
                    <div class="flex items-center gap-3">
                        <span class="text-xs text-fg-tertiary">
                            {format!("Reset all {section_label} settings to defaults?")}
                        </span>
                        <button
                            class="text-xs px-2.5 py-1 rounded-md font-medium transition-colors"
                            style="color: rgb(255, 99, 99); background: rgba(255, 99, 99, 0.1)"
                            on:click=move |_| {
                                on_reset.run(());
                                set_confirming.set(false);
                            }
                        >
                            "Reset"
                        </button>
                        <button
                            class="text-xs px-2.5 py-1 rounded-md text-fg-tertiary hover:text-fg-secondary transition-colors"
                            on:click=move |_| set_confirming.set(false)
                        >
                            "Cancel"
                        </button>
                    </div>
                }.into_any()
            } else {
                view! {
                    <button
                        class="relative touch-hit-y flex items-center gap-1.5 text-xs text-fg-secondary hover:text-fg-primary transition-colors"
                        on:click=move |_| set_confirming.set(true)
                    >
                        <Icon icon=LuUndo2 width="11px" height="11px" />
                        {format!("Reset {section_label} to defaults")}
                    </button>
                }.into_any()
            }}
        </div>
    }
}

// ── Advanced Disclosure ────────────────────────────────────────────────────

/// Collapsed-by-default container for a section's tuning and plumbing
/// knobs. The everyday controls above it stay the whole visible surface;
/// opening this is a deliberate act, so the settings page reads as a
/// product, not a config editor. State is per-mount and intentionally
/// not persisted — advanced starts closed every visit.
#[component]
pub fn AdvancedDisclosure(children: Children) -> impl IntoView {
    let (open, set_open) = signal(false);

    view! {
        <div class="mt-2 border-t border-edge-subtle/40">
            <button
                class="w-full flex items-center gap-2 py-2.5 text-fg-tertiary hover:text-fg-secondary transition-colors duration-200 glow-ring rounded-md pointer-coarse:min-h-[44px]"
                on:click=move |_| set_open.update(|v| *v = !*v)
            >
                <span
                    class="flex items-center justify-center w-4 h-4 transition-transform duration-200"
                    class:rotate-90=move || open.get()
                >
                    <Icon icon=crate::icons::LuChevronRight width="13px" height="13px" />
                </span>
                <span class=label_class(LabelSize::Micro, LabelTone::Default)>"Advanced"</span>
            </button>
            <div class="pl-1" class:hidden=move || !open.get()>
                {children()}
            </div>
        </div>
    }
}
