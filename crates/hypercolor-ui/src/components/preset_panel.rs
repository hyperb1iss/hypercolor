//! Preset toolbar: the preset list with save, rename, and delete beside it.

use leptos::prelude::*;
use std::collections::HashMap;

use crate::api;
use crate::control_value_json::controls_to_json;
use crate::toasts;
use crate::zones::shown::SceneEdit;
use hypercolor_types::control::ControlValue;

mod actions;
mod picker;

use actions::{DeletePrompt, InlineNameInput, PresetActionButtons};
use picker::PresetPicker;

/// Compact preset toolbar for the preview cabinet's preset strip.
///
/// The list and the actions share a line, and the actions wrap under the
/// list where they don't fit. The strip is dark in both themes and scopes
/// the dark tokens, so the toolbar reads semantic variables
/// (`var(--text-tertiary)`) rather than Tailwind's root-resolved color
/// aliases.
#[component]
pub fn PresetToolbar(
    /// The active effect's ID.
    #[prop(into)]
    effect_id: Signal<Option<String>>,
    /// Current live control values — snapshotted when saving.
    #[prop(into)]
    control_values: Signal<HashMap<String, ControlValue>>,
    /// The effect's own color as "r, g, b", shown as a dot by the preset's
    /// name.
    #[prop(into)]
    accent_rgb: Signal<String>,
    /// Callback fired after a preset is applied (so parent can refresh controls).
    #[prop(into)]
    on_preset_applied: Callback<(api::EffectLayerTarget, api::EffectLayerTarget)>,
    /// The active preset ID from the engine (restored on effect switch).
    #[prop(into, optional)]
    active_preset_id_signal: Option<Signal<Option<String>>>,
) -> impl IntoView {
    let (presets, set_presets) = signal(Vec::<api::EffectPresetSummary>::new());
    let (selected_id, set_selected_id) = signal(Option::<String>::None);
    let (mode, set_mode) = signal(ToolbarMode::Idle);
    let fetch_generation = StoredValue::new(0_u64);
    let zones_ctx = expect_context::<crate::zones::ZonesContext>();
    let capabilities = use_context::<crate::app::CapabilitiesContext>();
    let active_preset_modified = Signal::derive(move || {
        let Some(selected_id) = selected_id.get() else {
            return false;
        };
        presets
            .get()
            .iter()
            .find(|preset| preset.id == selected_id)
            .is_some_and(|preset| preset_controls_modified(&preset.controls, &control_values.get()))
    });

    // Fetch the effect-scoped preset stack whenever effect_id actually changes.
    //
    // Leptos signals always notify on `set()` (no PartialEq guard), so the
    // derived `effect_id` signal can re-fire even when the ID is unchanged
    // (e.g., after `refresh_active_effect`). We compare against the previous
    // value and skip the fetch+clear when nothing changed — this prevents
    // option recreation from resetting the <select> element.
    Effect::new(move |prev_eid: Option<Option<String>>| {
        let eid = effect_id.get();
        if prev_eid.as_ref() == Some(&eid) {
            return eid; // Same effect — skip everything
        }

        set_selected_id.set(None);
        let fetch_eid = eid.clone();
        let request_generation = fetch_generation.get_value().saturating_add(1);
        fetch_generation.set_value(request_generation);
        leptos::task::spawn_local(async move {
            let next_presets = if let Some(ref id) = fetch_eid {
                api::fetch_effect_presets(id).await.unwrap_or_default()
            } else {
                Vec::new()
            };

            // The page may be gone by the time the answer arrives.
            if fetch_generation.try_get_value() == Some(request_generation)
                && effect_id.try_get_untracked() == Some(fetch_eid)
            {
                set_presets.set(next_presets);
            }
        });
        eid
    });

    // A name being typed or a delete being confirmed belongs to the effect and
    // zone it was opened on.
    let shown_on = Memo::new(move |_| {
        let zone = zones_ctx.target_zone().map(|zone| zone.id);
        (effect_id.get(), zone)
    });
    Effect::new(move |previous: Option<(Option<String>, Option<String>)>| {
        let next = shown_on.get();
        if previous.is_some_and(|previous| previous != next) {
            set_mode.set(ToolbarMode::Idle);
        }
        next
    });

    // The daemon owns preset provenance for both bundled and saved entries.
    Effect::new(move |_| {
        let next_selected = active_preset_id_signal
            .map(|signal| signal.get())
            .unwrap_or_default();

        if selected_id.get_untracked() != next_selected {
            set_selected_id.set(next_selected);
        }
    });

    let to_idle = Callback::new(move |()| set_mode.set(ToolbarMode::Idle));
    let selected_preset = Memo::new(move |_| {
        let sid = selected_id.get()?;
        presets.get().into_iter().find(|preset| preset.id == sid)
    });

    let has_editable_selection =
        Memo::new(move |_| selected_preset.get().is_some_and(|preset| preset.editable));
    // "Default" is no preset: it replaces the layer with the effect's
    // defaults, which a locked scene refuses. A preset applies the effect
    // again, which always works.
    let reset_refusal = Memo::new(move |_| {
        let zone = zones_ctx.target_zone()?;
        zones_ctx.refusal(SceneEdit::ResetControls, &zone.id)
    });

    // Refresh helper
    let refresh_presets = move || {
        let Some(request_effect_id) = effect_id.get_untracked() else {
            set_presets.set(Vec::new());
            return;
        };
        let request_generation = fetch_generation.get_value().saturating_add(1);
        fetch_generation.set_value(request_generation);
        leptos::task::spawn_local(async move {
            if let Ok(next_presets) = api::fetch_effect_presets(&request_effect_id).await
                && fetch_generation.try_get_value() == Some(request_generation)
                && effect_id.try_get_untracked() == Some(Some(request_effect_id))
            {
                set_presets.set(next_presets);
            }
        });
    };

    // Select preset by value string (replaces the old on_select that took web_sys::Event)
    let on_select_value = move |val: String| {
        let previous_selection = selected_id.get_untracked();
        let Some(active_effect_id) = effect_id.get_untracked() else {
            set_selected_id.set(previous_selection);
            return;
        };
        let target_zone = zones_ctx.focused_zone_id_untracked();
        let Some((observed_target, fence)) =
            zones_ctx.effect_target_untracked(&active_effect_id, target_zone.as_deref())
        else {
            set_selected_id.set(previous_selection);
            toasts::toast_error("The selected effect is no longer active");
            return;
        };

        if val.is_empty() {
            // "No preset" selected — reset controls to defaults
            set_selected_id.set(None);
            let on_applied = on_preset_applied;
            let scope =
                capabilities.map_or(api::ScopeField::Omitted, |caps| caps.layer_scope_field());
            leptos::task::spawn_local(async move {
                match api::reset_effect_controls(&observed_target, &fence, scope).await {
                    Ok(target) => on_applied.run((observed_target, target)),
                    Err(error) => {
                        set_selected_id.set(previous_selection);
                        toasts::toast_error(&format!("Couldn't reset the controls: {error}"));
                    }
                }
            });
            return;
        }

        set_selected_id.set(Some(val.clone()));
        set_mode.set(ToolbarMode::Idle);
        let on_applied = on_preset_applied;
        leptos::task::spawn_local(async move {
            match api::apply_effect_preset(
                &active_effect_id,
                &val,
                Some(&observed_target.zone_id),
                &fence,
            )
            .await
            {
                Ok(target) => {
                    if target_zone.is_some() {
                        zones_ctx.refresh.run(());
                    }
                    on_applied.run((observed_target, target));
                }
                Err(error) => {
                    set_selected_id.set(previous_selection);
                    toasts::toast_error(&format!("Couldn't apply the preset: {error}"));
                }
            }
        });
    };

    // Save over current preset
    let on_save = move |()| {
        let Some(preset) = selected_preset.get() else {
            return;
        };
        if !preset.editable {
            return;
        }
        let eid = effect_id.get().unwrap_or_default();
        let values = control_values.get();
        let controls_json = controls_to_json(&values);
        let name = preset.name.clone();
        let pid = preset.id.clone();
        let refresh = refresh_presets;
        leptos::task::spawn_local(async move {
            let req = api::SavePresetRequest {
                name,
                description: None,
                effect: eid.clone(),
                controls: Some(serde_json::Value::Object(controls_json)),
                tags: None,
            };
            match api::update_preset(&pid, &req).await {
                Ok(_) => {
                    toasts::toast_success("Preset saved");
                    refresh();
                }
                Err(error) => toasts::toast_error(&format!("Couldn't save the preset: {error}")),
            }
        });
    };

    // Create new preset
    let on_create = move |name: String| {
        let eid = effect_id.get().unwrap_or_default();
        let values = control_values.get();
        let controls_json = controls_to_json(&values);
        let refresh = refresh_presets;
        let target_zone = zones_ctx.focused_zone_id_untracked();
        let on_applied = on_preset_applied;
        let Some((observed_target, fence)) =
            zones_ctx.effect_target_untracked(&eid, target_zone.as_deref())
        else {
            toasts::toast_error("The selected effect is no longer active");
            return;
        };
        set_mode.set(ToolbarMode::Idle);
        leptos::task::spawn_local(async move {
            let req = api::SavePresetRequest {
                name,
                description: None,
                effect: eid.clone(),
                controls: Some(serde_json::Value::Object(controls_json)),
                tags: None,
            };
            match api::create_preset(&req).await {
                Ok(created) => {
                    let created_id = created.id.to_string();
                    match api::apply_effect_preset(
                        &eid,
                        &created_id,
                        Some(&observed_target.zone_id),
                        &fence,
                    )
                    .await
                    {
                        Ok(target) => {
                            set_selected_id.set(Some(created_id));
                            toasts::toast_success("Preset created");
                            on_applied.run((observed_target, target));
                            refresh();
                        }
                        Err(error) => {
                            toasts::toast_error(&format!(
                                "Preset created, but it couldn't be selected: {error}"
                            ));
                            refresh();
                        }
                    }
                }
                Err(error) => {
                    toasts::toast_error(&format!("Couldn't create the preset: {error}"));
                }
            }
        });
    };

    // Rename preset
    let on_rename = move |(preset, new_name): (api::EffectPresetSummary, String)| {
        let pid = preset.id.clone();
        let refresh = refresh_presets;
        set_mode.set(ToolbarMode::Idle);
        leptos::task::spawn_local(async move {
            let req = api::SavePresetRequest {
                name: new_name,
                description: None,
                effect: preset.effect_id,
                controls: Some(serde_json::Value::Object(controls_to_json(
                    &preset.controls,
                ))),
                tags: None,
            };
            match api::update_preset(&pid, &req).await {
                Ok(_) => {
                    toasts::toast_success("Preset renamed");
                    refresh();
                }
                Err(error) => toasts::toast_error(&format!("Couldn't rename the preset: {error}")),
            }
        });
    };

    // Delete preset
    let on_delete = move |preset: api::EffectPresetSummary| {
        let previous_selection = selected_id.get_untracked();
        let pid = preset.id;
        let refresh = refresh_presets;
        if previous_selection.as_ref() == Some(&pid) {
            set_selected_id.set(None);
        }
        set_mode.set(ToolbarMode::Idle);
        leptos::task::spawn_local(async move {
            match api::delete_preset(&pid).await {
                Ok(()) => {
                    toasts::toast_info("Preset deleted");
                    refresh();
                }
                Err(error) => {
                    set_selected_id.set(previous_selection);
                    toasts::toast_error(&format!("Couldn't delete the preset: {error}"));
                }
            }
        });
    };

    // Rename and Delete keep hold of the preset they were opened on, so the
    // one they name is the one they change whatever is selected by then.
    let open_on_selected = move |mode: fn(api::EffectPresetSummary) -> ToolbarMode| {
        if let Some(preset) = selected_preset
            .get_untracked()
            .filter(|preset| preset.editable)
        {
            set_mode.set(mode(preset));
        }
    };

    view! {
        <div class="py-0.5">
            {move || {
                match mode.get() {
                    ToolbarMode::Idle => view! {
                        <div class="flex flex-wrap items-center gap-x-2 gap-y-1">
                            <PresetPicker
                                presets=presets
                                selected_id=selected_id
                                modified=active_preset_modified
                                reset_refusal=reset_refusal
                                accent_rgb=accent_rgb
                                on_select=Callback::new(on_select_value)
                            />
                            <PresetActionButtons
                                editable=has_editable_selection
                                modified=active_preset_modified
                                on_save=Callback::new(on_save)
                                on_new=Callback::new(move |()| set_mode.set(ToolbarMode::Creating))
                                on_rename=Callback::new(move |()| open_on_selected(ToolbarMode::Renaming))
                                on_delete=Callback::new(move |()| open_on_selected(ToolbarMode::Deleting))
                            />
                        </div>
                    }
                        .into_any(),
                    ToolbarMode::Creating => view! {
                        <InlineNameInput
                            prompt="Name this preset"
                            initial=""
                            on_submit=Callback::new(on_create)
                            on_cancel=to_idle
                        />
                    }
                        .into_any(),
                    ToolbarMode::Renaming(preset) => view! {
                        <InlineNameInput
                            prompt="Rename this preset"
                            initial=preset.name.clone()
                            on_submit=Callback::new(move |name| on_rename((preset.clone(), name)))
                            on_cancel=to_idle
                        />
                    }
                        .into_any(),
                    ToolbarMode::Deleting(preset) => view! {
                        <DeletePrompt
                            name=preset.name.clone()
                            on_confirm=Callback::new(move |()| on_delete(preset.clone()))
                            on_cancel=to_idle
                        />
                    }
                        .into_any(),
                }
            }}
        </div>
    }
}

#[derive(Clone)]
enum ToolbarMode {
    Idle,
    Creating,
    Renaming(api::EffectPresetSummary),
    Deleting(api::EffectPresetSummary),
}

fn preset_controls_modified(
    preset: &HashMap<String, ControlValue>,
    live: &HashMap<String, ControlValue>,
) -> bool {
    preset != live
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use hypercolor_types::control::ControlValue;

    use super::preset_controls_modified;

    #[test]
    fn preset_modification_compares_live_layer_controls() {
        let preset = HashMap::from([("speed".to_owned(), ControlValue::Float(0.5))]);
        assert!(!preset_controls_modified(&preset, &preset));

        let live = HashMap::from([("speed".to_owned(), ControlValue::Float(0.75))]);
        assert!(preset_controls_modified(&preset, &live));
    }
}
