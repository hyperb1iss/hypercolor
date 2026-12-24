//! What the command palette offers for a query, and in which order.

use std::collections::HashSet;

use hypercolor_types::api::effects::EffectSourceKind;
use hypercolor_types::effect::EffectCategory;
use hypercolor_ui::api::{EffectCapabilitySet, EffectSummary};
use hypercolor_ui::components::command_palette::{
    PaletteGroup, PaletteKey, PalettePage, palette_groups,
};
use hypercolor_ui::components::scene_picker::model::SceneRow;
use hypercolor_ui::effect_search::IndexedEffect;
use hypercolor_ui::nav::nav_model;

fn effect(name: &str, tag: &str) -> IndexedEffect {
    IndexedEffect::new(EffectSummary {
        id: name.to_owned(),
        name: name.to_owned(),
        description: String::new(),
        author: "Nova".to_owned(),
        category: EffectCategory::Ambient,
        source: EffectSourceKind::Native,
        runnable: true,
        tags: vec![tag.to_owned()],
        version: "1.0.0".to_owned(),
        audio_reactive: false,
        input_reactive: false,
        capabilities: EffectCapabilitySet::default(),
        network: None,
        cover_image_url: None,
        controls: None,
        presets: None,
    })
}

fn library() -> Vec<IndexedEffect> {
    vec![
        effect("Aurora", "calm"),
        effect("Blue Wave", "storm"),
        effect("Brainstorm", "bright"),
        effect("Storm Front", "weather"),
        effect("Arc Storm", "bright"),
    ]
}

fn scene(id: Option<&str>, label: &str) -> SceneRow {
    SceneRow {
        id: id.map(str::to_owned),
        label: label.to_owned(),
        locked: false,
        top: false,
        settled: false,
        shown: Vec::new(),
        dots: Vec::new(),
        on_words: None,
        this_zone: None,
        unavailable: None,
    }
}

fn scenes() -> Vec<SceneRow> {
    vec![
        scene(None, "Default"),
        scene(Some("evening"), "Evening"),
        scene(Some("storm-watch"), "Storm watch"),
    ]
}

fn pages() -> Vec<PalettePage> {
    nav_model(&[]).into_iter().map(PalettePage::from).collect()
}

fn groups(query: &str, favorites: &[&str]) -> Vec<PaletteGroup> {
    let favorites: HashSet<String> = favorites.iter().map(|id| (*id).to_owned()).collect();
    palette_groups(query, &library(), &favorites, scenes(), pages())
}

fn titles(groups: &[PaletteGroup]) -> Vec<&'static str> {
    groups.iter().map(|group| group.title).collect()
}

fn effects_in(group: &PaletteGroup) -> Vec<String> {
    group
        .entries
        .iter()
        .filter_map(|entry| match entry.key() {
            PaletteKey::Effect(id) => Some(id),
            _ => None,
        })
        .collect()
}

#[test]
fn an_empty_query_offers_favorites_scenes_and_pages() {
    let groups = groups("  ", &["Blue Wave", "Arc Storm"]);
    assert_eq!(titles(&groups), ["Favorites", "Scenes", "Pages"]);
    assert_eq!(effects_in(&groups[0]), ["Blue Wave", "Arc Storm"]);
    // Default belongs here: it is how a saved scene comes off.
    assert_eq!(groups[1].entries.len(), 3);
    assert_eq!(groups[2].entries.len(), pages().len());
}

#[test]
fn an_empty_query_leaves_out_what_there_is_nothing_of() {
    let only_default = vec![scene(None, "Default")];
    let groups = palette_groups("", &library(), &HashSet::new(), only_default, pages());
    assert_eq!(titles(&groups), ["Pages"]);
}

#[test]
fn an_empty_query_keeps_the_pages_in_reach_of_a_long_list() {
    let many: Vec<_> = (0..30)
        .map(|n| effect(&format!("Effect {n}"), "calm"))
        .collect();
    let favorites = many.iter().map(|entry| entry.effect.id.clone()).collect();
    let groups = palette_groups("", &many, &favorites, scenes(), pages());
    assert_eq!(groups[0].entries.len(), 5);
}

#[test]
fn a_name_that_starts_with_the_query_beats_one_that_holds_it() {
    let groups = groups("storm", &[]);
    assert_eq!(titles(&groups), ["Effects", "Scenes"]);
    assert_eq!(
        effects_in(&groups[0]),
        // First word, a later word, inside a word, then only a tag.
        ["Storm Front", "Arc Storm", "Brainstorm", "Blue Wave"]
    );
}

#[test]
fn the_group_with_the_best_match_leads() {
    // "dev" starts the page's name and nothing else's.
    assert_eq!(titles(&groups("dev", &[])), ["Pages"]);
    // "eve" starts the scene's name; no effect is called that.
    assert_eq!(titles(&groups("eve", &[])), ["Scenes"]);
    // Every kind can answer; the scene and the page start with "s" too, so
    // effects keep their place at the front.
    assert_eq!(titles(&groups("s", &[]))[0], "Effects");
}

#[test]
fn a_page_outranks_effects_that_only_mention_the_query() {
    let mut effects = library();
    effects.push(effect("Zephyr", "settings"));
    let groups = palette_groups("settings", &effects, &HashSet::new(), scenes(), pages());
    assert_eq!(titles(&groups), ["Pages", "Effects"]);
}

#[test]
fn default_is_not_a_search_result() {
    assert!(groups("default", &[]).is_empty());
}

#[test]
fn an_effect_that_cannot_run_is_never_offered() {
    let mut broken = effect("Storm Broken", "bright");
    broken.effect.runnable = false;
    let favorites = HashSet::from(["Storm Broken".to_owned()]);
    for query in ["", "storm"] {
        let groups = palette_groups(
            query,
            std::slice::from_ref(&broken),
            &favorites,
            Vec::new(),
            Vec::new(),
        );
        assert!(groups.is_empty(), "{query:?}");
    }
}
