//! When the sidebar is an icon rail, and whose choice that was.

use hypercolor_ui::components::sidebar::RailChoice;
use hypercolor_ui::storage;

const NARROW: bool = true;
const WIDE: bool = false;

fn untouched() -> RailChoice {
    storage::remove("hc-sidebar-rail");
    storage::remove("hc-sidebar-rail-narrow");
    RailChoice::load()
}

#[test]
fn a_narrow_window_starts_on_the_rail_and_a_wide_one_does_not() {
    let untouched = untouched();
    assert!(untouched.is_rail(NARROW));
    assert!(!untouched.is_rail(WIDE));
}

#[test]
fn a_choice_made_in_a_narrow_window_leaves_the_wide_one_alone() {
    let mut choice = untouched();
    choice.toggle(NARROW);
    assert!(!choice.is_rail(NARROW));
    assert!(!choice.is_rail(WIDE));

    choice.toggle(WIDE);
    assert!(choice.is_rail(WIDE));
    assert!(!choice.is_rail(NARROW));

    // Both survive a reload.
    assert_eq!(RailChoice::load(), choice);
}

#[test]
fn a_stored_word_it_cannot_read_falls_back_to_the_default() {
    storage::set("hc-sidebar-rail", "sideways");
    storage::set("hc-sidebar-rail-narrow", "");
    assert_eq!(RailChoice::load(), RailChoice::default());
}
