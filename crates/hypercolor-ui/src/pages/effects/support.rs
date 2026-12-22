use leptos::prelude::*;

use hypercolor_leptos_ext::events::document as browser_document;
use hypercolor_types::control::ControlValue;

use crate::control_value_json::hex_to_rgba_json;

#[derive(Clone, Copy)]
struct PoisonousThemePalette {
    bg: &'static str,
    colors: [&'static str; 3],
}

fn poisonous_theme_palette(theme: &str) -> Option<PoisonousThemePalette> {
    match theme {
        "Poison" => Some(PoisonousThemePalette {
            bg: "#130032",
            colors: ["#6000fc", "#b300ff", "#8a42ff"],
        }),
        "Blacklight" => Some(PoisonousThemePalette {
            bg: "#06050d",
            colors: ["#ff58c8", "#30e5ff", "#f4f24e"],
        }),
        "Radioactive" => Some(PoisonousThemePalette {
            bg: "#060b05",
            colors: ["#7bff00", "#00ff9d", "#f3ff52"],
        }),
        "Nightshade" => Some(PoisonousThemePalette {
            bg: "#0b0615",
            colors: ["#8d5cff", "#ff4fd1", "#56d8ff"],
        }),
        "Cotton Candy" => Some(PoisonousThemePalette {
            bg: "#110816",
            colors: ["#ff74c5", "#79ecff", "#ffe869"],
        }),
        _ => None,
    }
}

fn is_poisonous_color_control(control_name: &str) -> bool {
    matches!(control_name, "bgColor" | "color1" | "color2" | "color3")
}

fn control_text_value(value: &ControlValue) -> Option<&str> {
    match value {
        ControlValue::Text(text) | ControlValue::Enum(text) => Some(text.as_str()),
        _ => None,
    }
}

pub(super) fn expand_control_updates(
    active_effect_name: Option<&str>,
    current_values: &std::collections::HashMap<String, ControlValue>,
    control_name: &str,
    value: &serde_json::Value,
) -> Vec<(String, serde_json::Value)> {
    let mut updates = vec![(control_name.to_owned(), value.clone())];

    if active_effect_name != Some("Poisonous") {
        return updates;
    }

    if control_name == "theme"
        && let Some(theme_name) = value.as_str()
        && let Some(palette) = poisonous_theme_palette(theme_name)
    {
        for (name, hex) in [
            ("bgColor", palette.bg),
            ("color1", palette.colors[0]),
            ("color2", palette.colors[1]),
            ("color3", palette.colors[2]),
        ] {
            if let Some(color_value) = hex_to_rgba_json(hex) {
                updates.push((name.to_owned(), color_value));
            }
        }
    }

    if is_poisonous_color_control(control_name) {
        let active_theme = current_values
            .get("theme")
            .and_then(control_text_value)
            .unwrap_or("Poison");
        if active_theme != "Custom" {
            updates.push(("theme".to_owned(), serde_json::json!("Custom")));
        }
    }

    updates
}

fn toggle_body_resizing(active: bool) {
    if let Some(body) = browser_document().and_then(|d| d.body()) {
        if active {
            let _ = body.class_list().add_1("resizing");
        } else {
            let _ = body.class_list().remove_1("resizing");
        }
    }
}

/// The start, move, and end callbacks of a resize handle.
///
/// `width` is what the column shows and `chosen` what a person dragged it
/// to, `None` while the page decides. The choice is kept as it was dragged,
/// so a column squeezed by a small window gets its width back in a large
/// one. A cancelled drag, which reports no movement, restores the choice.
pub(super) fn drag_callbacks(
    width: Memo<f64>,
    chosen: RwSignal<Option<f64>>,
    range: Signal<(f64, f64)>,
    storage_key: &'static str,
) -> (Callback<()>, Callback<f64>, Callback<()>) {
    let start = StoredValue::new((0.0_f64, None::<f64>));

    let on_start = Callback::new(move |()| {
        start.set_value((width.get_untracked(), chosen.get_untracked()));
        toggle_body_resizing(true);
    });
    let on_drag = Callback::new(move |delta_x: f64| {
        let (from, before) = start.get_value();
        if delta_x.abs() < f64::EPSILON {
            chosen.set(before);
            return;
        }
        let (low, high) = range.get_untracked();
        chosen.set(Some((from - delta_x).clamp(low, high)));
    });
    let on_end = Callback::new(move |()| {
        toggle_body_resizing(false);
        if let Some(width) = chosen.get_untracked() {
            crate::storage::set(storage_key, &width.to_string());
        }
    });

    (on_start, on_drag, on_end)
}
