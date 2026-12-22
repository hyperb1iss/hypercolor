//! What the Settings page's search finds.

use hypercolor_ui::components::settings_controls::setting_matches;

const ROW: &str =
    "Screen capture Black bar cutoff How dark a bar must be. capture.letterbox_threshold";

#[test]
fn an_empty_search_matches_everything() {
    assert!(setting_matches("", ROW));
    assert!(setting_matches("   ", ROW));
}

#[test]
fn every_word_has_to_appear_in_any_order_and_case() {
    assert!(setting_matches("BLACK bar", ROW));
    assert!(setting_matches("cutoff screen", ROW));
    assert!(!setting_matches("black port", ROW));
}

#[test]
fn part_of_a_word_is_enough_while_it_is_being_typed() {
    assert!(setting_matches("capt", ROW));
    assert!(setting_matches("cut", ROW));
}

#[test]
fn a_setting_is_found_by_the_key_the_config_file_uses() {
    assert!(setting_matches("capture.letterbox_threshold", ROW));
    assert!(setting_matches("letterbox threshold", ROW));
}
