//! The appearance choice: what is stored, what is shown, and the inline
//! script that has to agree with both before the app loads.

use hypercolor_ui::theme::{LIGHT_MEDIA_QUERY, THEME_STORAGE_KEY, ThemeChoice};

#[test]
fn nobody_leaves_dark_without_choosing_to() {
    assert_eq!(ThemeChoice::from_stored(None), ThemeChoice::Dark);
    assert_eq!(ThemeChoice::from_stored(Some("")), ThemeChoice::Dark);
    assert_eq!(ThemeChoice::from_stored(Some("sepia")), ThemeChoice::Dark);
    assert_eq!(ThemeChoice::Dark.resolve(true), "dark");
}

#[test]
fn every_choice_survives_a_round_trip_through_storage() {
    for choice in [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System] {
        assert_eq!(ThemeChoice::from_stored(Some(choice.as_str())), choice);
    }
}

#[test]
fn only_the_system_choice_follows_the_operating_system() {
    for system_is_light in [false, true] {
        assert_eq!(ThemeChoice::Dark.resolve(system_is_light), "dark");
        assert_eq!(ThemeChoice::Light.resolve(system_is_light), "light");
    }
    assert_eq!(ThemeChoice::System.resolve(false), "dark");
    assert_eq!(ThemeChoice::System.resolve(true), "light");
}

#[test]
fn the_inline_script_reads_the_same_key_choice_and_query() {
    let index = include_str!("../index.html");
    assert!(index.contains(&format!("localStorage.getItem('{THEME_STORAGE_KEY}')")));
    assert!(index.contains(&format!("=== '{}'", ThemeChoice::System.as_str())));
    assert!(index.contains(&format!("matchMedia('{LIGHT_MEDIA_QUERY}')")));
}
