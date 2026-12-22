//! The order and grouping of a control panel.

use hypercolor_types::effect::ControlDefinition;
use hypercolor_ui::components::control_panel::arrange::{Row, arrange};
use serde_json::json;

fn control(id: &str, control_type: &str, group: Option<&str>) -> ControlDefinition {
    serde_json::from_value(json!({
        "id": id,
        "name": id,
        "control_type": control_type,
        "default_value": { "kind": "float", "value": 0.5 },
        "group": group,
        "preview_source": (control_type == "rect").then_some("web_viewport"),
    }))
    .expect("the fixture is a valid control")
}

fn ids(rows: &[Row]) -> Vec<Vec<&str>> {
    rows.iter()
        .map(|row| match row {
            Row::Colors(colors) => colors.iter().map(ControlDefinition::control_id).collect(),
            Row::Control(control) => vec![control.control_id()],
        })
        .collect()
}

#[test]
fn groups_keep_the_order_the_effect_gives_them() {
    let panel = arrange(vec![
        control("hue", "slider", Some("Shape")),
        control("speed", "slider", Some("Motion")),
        control("size", "slider", Some("Shape")),
        control("level", "slider", Some("Advanced")),
    ]);
    let names: Vec<_> = panel
        .groups
        .iter()
        .map(|group| group.name.as_deref())
        .collect();
    assert_eq!(names, [Some("Shape"), Some("Motion"), Some("Advanced")]);
    assert_eq!(ids(&panel.groups[0].rows), [["hue"], ["size"]]);
}

#[test]
fn a_groups_colors_gather_at_the_first() {
    let panel = arrange(vec![
        control("blend", "slider", Some("Colors")),
        control("a", "color_picker", Some("Colors")),
        control("middle", "toggle", Some("Colors")),
        control("b", "color_picker", Some("Colors")),
        control("sky", "color_picker", Some("Scene")),
    ]);
    assert_eq!(
        ids(&panel.groups[0].rows),
        [vec!["blend"], vec!["a", "b"], vec!["middle"]]
    );
    assert_eq!(ids(&panel.groups[1].rows), [["sky"]]);
}

#[test]
fn ungrouped_controls_share_one_unnamed_group() {
    let panel = arrange(vec![
        control("a", "slider", None),
        control("b", "slider", Some("General")),
    ]);
    assert_eq!(panel.groups.len(), 1);
    assert_eq!(panel.groups[0].name, None);
}

#[test]
fn a_page_region_takes_its_address_with_it() {
    let panel = arrange(vec![
        control("url", "text_input", Some("Source")),
        control("viewport", "rect", Some("Source")),
        control("scroll", "slider", Some("Source")),
    ]);
    assert_eq!(panel.wide.len(), 1);
    assert_eq!(panel.wide[0].region.control_id(), "viewport");
    assert_eq!(
        panel.wide[0]
            .url
            .as_ref()
            .map(ControlDefinition::control_id),
        Some("url")
    );
    assert_eq!(ids(&panel.groups[0].rows), [["scroll"]]);
}

#[test]
fn an_address_without_a_region_stays_a_control() {
    let panel = arrange(vec![control("url", "text_input", None)]);
    assert!(panel.wide.is_empty());
    assert_eq!(ids(&panel.groups[0].rows), [["url"]]);
}

#[test]
fn only_a_long_group_breaks_across_columns() {
    let many = |count: usize| {
        (0..count)
            .map(|index| control(&format!("c{index}"), "slider", None))
            .collect::<Vec<_>>()
    };
    assert!(arrange(many(6)).groups[0].stays_whole());
    assert!(!arrange(many(20)).groups[0].stays_whole());
}
