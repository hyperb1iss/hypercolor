//! What narrows the effect grid.

use hypercolor_types::api::effects::EffectSummary;
use hypercolor_types::effect::EffectCategory;
use hypercolor_ui::pages::effects::filters::{CATEGORIES, EffectFilter, Reaction, stored_authors};
use strum::VariantNames;

fn effect(category: &str, capabilities: serde_json::Value) -> EffectSummary {
    serde_json::from_value(serde_json::json!({
        "id": "fixture",
        "name": "Fixture",
        "description": "",
        "author": "hypercolor",
        "category": category,
        "source": "native",
        "runnable": true,
        "tags": [],
        "version": "1.0.0",
        "capabilities": capabilities,
    }))
    .expect("the fixture is a valid effect summary")
}

fn plain(category: &str) -> EffectSummary {
    effect(category, serde_json::json!({}))
}

/// The row is the whole view of the taxonomy. It once carried categories
/// no effect could match and left out real ones, so the list is hand
/// ordered and compared here as a set.
#[test]
fn the_row_offers_exactly_the_real_categories_minus_display() {
    let mut offered: Vec<&str> = CATEGORIES
        .iter()
        .map(|category| category.as_str())
        .collect();
    offered.sort_unstable();
    let mut expected: Vec<&str> = EffectCategory::VARIANTS
        .iter()
        .copied()
        .filter(|variant| *variant != "display")
        .collect();
    expected.sort_unstable();
    assert_eq!(offered, expected);
}

#[test]
fn an_empty_filter_admits_every_effect_but_never_a_face() {
    let filter = EffectFilter::default();
    for category in CATEGORIES {
        assert!(
            filter.admits(&plain(category.as_str()), false),
            "{category}"
        );
    }
    assert!(!filter.admits(&plain("display"), true));
}

#[test]
fn a_category_admits_only_its_own() {
    let filter = EffectFilter {
        category: Some(EffectCategory::Audio),
        ..EffectFilter::default()
    };
    assert!(filter.admits(&plain("audio"), false));
    assert!(!filter.admits(&plain("ambient"), false));
}

#[test]
fn reactions_admit_an_effect_with_any_of_them() {
    let sound = effect("ambient", serde_json::json!({ "audio_reactive": true }));
    let screen = effect("source", serde_json::json!({ "screen_reactive": true }));
    let keys = effect("ambient", serde_json::json!({ "input_reactive": true }));
    let filter = EffectFilter {
        reactions: [Reaction::Sound, Reaction::Screen].into(),
        ..EffectFilter::default()
    };
    assert!(filter.admits(&sound, false));
    assert!(filter.admits(&screen, false));
    assert!(!filter.admits(&keys, false));
    assert!(!filter.admits(&plain("ambient"), false));
}

#[test]
fn limits_combine() {
    let filter = EffectFilter {
        category: Some(EffectCategory::Ambient),
        favorites: true,
        authors: ["someone else".to_owned()].into(),
        ..EffectFilter::default()
    };
    assert!(!filter.admits(&plain("ambient"), true));
    let filter = EffectFilter {
        authors: ["hypercolor".to_owned()].into(),
        ..filter
    };
    assert!(filter.admits(&plain("ambient"), true));
    assert!(!filter.admits(&plain("ambient"), false));
}

#[test]
fn only_what_is_out_of_sight_counts_on_the_button() {
    let filter = EffectFilter {
        category: Some(EffectCategory::Audio),
        favorites: true,
        reactions: [Reaction::Sound].into(),
        authors: ["hypercolor".to_owned()].into(),
    };
    assert_eq!(filter.tucked_away(), 2);
}

#[test]
fn the_filter_survives_a_reload() {
    let filter = EffectFilter {
        category: Some(EffectCategory::Scenic),
        favorites: true,
        reactions: [Reaction::Input].into(),
        authors: ["a".to_owned(), "b".to_owned()].into(),
    };
    filter.remember();
    assert_eq!(EffectFilter::restore(), filter);

    EffectFilter::default().remember();
    assert_eq!(EffectFilter::restore(), EffectFilter::default());
}

#[test]
fn an_author_with_a_comma_is_still_one_author() {
    let kept = std::collections::BTreeSet::from(["Doe, Jane".to_owned(), "hypercolor".to_owned()]);
    let stored = serde_json::to_string(&kept).expect("a set of names serializes");
    assert_eq!(stored_authors(&stored), kept);
}

#[test]
fn a_filter_saved_by_an_earlier_version_is_still_read() {
    let kept = stored_authors("hypercolor,nova");
    assert_eq!(kept.into_iter().collect::<Vec<_>>(), ["hypercolor", "nova"]);
    assert!(stored_authors("").is_empty());
}
