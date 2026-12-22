//! The device card's output list: when it folds, what the toggle says,
//! which selections open it, and what a search shows of it.

use std::collections::HashSet;

use hypercolor_ui::pages::studio::pane_model::{
    FOLD_OUTPUTS_ABOVE, fold_label, found_outputs, output_lists_fold, selection_home,
    selects_part_of,
};

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn selection(names: &[&str]) -> HashSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_small_rig_lists_its_outputs_and_a_big_one_folds_them() {
    assert!(!output_lists_fold(0));
    assert!(!output_lists_fold(FOLD_OUTPUTS_ABOVE));
    assert!(output_lists_fold(FOLD_OUTPUTS_ABOVE + 1));
}

#[test]
fn a_search_lists_the_outputs_it_names_and_no_others() {
    let outputs = [
        ids(&["Channel 1", "Strimer Plus"]),
        ids(&["Channel 2"]),
        ids(&["Channel 3", "strimer gpu"]),
    ];
    assert_eq!(
        found_outputs("strimer", &outputs),
        Some(vec![true, false, true])
    );
    assert_eq!(
        found_outputs("prism", &outputs),
        None,
        "the device's own name matched, not an output's"
    );
    assert_eq!(found_outputs("", &outputs), None);
}

#[test]
fn the_toggle_names_outputs_once_placed_and_channels_before() {
    assert_eq!(fold_label(true, 21), "21 outputs");
    assert_eq!(fold_label(false, 4), "4 channels");
}

#[test]
fn picking_one_output_selects_part_of_its_device() {
    let outputs = ids(&["a", "b", "c"]);
    assert!(selects_part_of(&outputs, &selection(&["b"])));
    assert!(selects_part_of(
        &outputs,
        &selection(&["a", "c", "elsewhere"])
    ));
}

#[test]
fn selecting_the_whole_device_or_none_of_it_is_not_a_part() {
    let outputs = ids(&["a", "b", "c"]);
    assert!(!selects_part_of(&outputs, &selection(&["a", "b", "c"])));
    assert!(!selects_part_of(&outputs, &selection(&["elsewhere"])));
    assert!(!selects_part_of(&outputs, &selection(&[])));
    assert!(!selects_part_of(&[], &selection(&["a"])));
}

#[test]
fn a_selection_is_found_at_its_device_or_at_the_one_output_it_picks() {
    use hypercolor_types::spatial::{LedTopology, NormalizedPosition, Output};
    let output = |id: &str, device: &str| Output {
        id: id.to_owned(),
        name: id.to_owned(),
        device_id: device.to_owned(),
        zone_name: None,
        position: NormalizedPosition::new(0.5, 0.5),
        size: NormalizedPosition::new(0.1, 0.1),
        rotation: 0.0,
        scale: 1.0,
        display_order: 0,
        orientation: None,
        topology: LedTopology::Point,
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        attachment: None,
        brightness: None,
    };
    let rig = [
        output("keys", "keyboard"),
        output("fan-1", "hub"),
        output("fan-2", "hub"),
    ];
    let home = |names: &[&str]| selection_home(&rig, &selection(names));
    let hub = || "hub".to_owned();
    assert_eq!(home(&["fan-1", "fan-2"]), Some((hub(), None)));
    assert_eq!(home(&["fan-2"]), Some((hub(), Some("fan-2".to_owned()))));
    assert_eq!(home(&["keys"]), Some(("keyboard".to_owned(), None)));
    assert_eq!(home(&["keys", "fan-1"]), None, "two devices");
    assert_eq!(home(&["elsewhere"]), None);
}
