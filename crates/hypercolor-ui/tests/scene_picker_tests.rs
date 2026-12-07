//! The scene picker's rows, offers, checklists, and what each one sends.

#[path = "support/rig.rs"]
mod rig;

use std::collections::BTreeSet;

use hypercolor_types::api::scene::SceneDocument;
use hypercolor_types::api::scenes::SceneSummary;
use hypercolor_types::scene::SceneMutationMode;
use hypercolor_ui::api::{SceneSwitch, blank_scene_request, save_scene_request};
use hypercolor_ui::components::scene_picker::model::{
    MenuItem, NewSceneStart, NoZones, SceneAction, SceneRow, SceneZones, ZoneMark,
    active_saved_scene_id, active_scene_label, menu_items, scene_actions, scene_rows,
    take_off_ticks, trigger_locked,
};
use hypercolor_ui::zones::surface::{surfaces_from_zones, target_zone};

use rig::{
    DEFAULT, DESK, EVENING, MOVIE, SHELF, Shows, THEATER, live, live_everywhere, live_one_zone,
    summary,
};

const WHOLE_RIG: [&str; 3] = [DESK, SHELF, THEATER];

/// Evening covers the whole rig and is editable; Movie Night covers the
/// theater and is locked.
fn library() -> Vec<SceneSummary> {
    vec![
        summary(EVENING, SceneMutationMode::Live, &WHOLE_RIG),
        summary(MOVIE, SceneMutationMode::Snapshot, &[THEATER]),
    ]
}

/// Evening on everywhere, then Movie Night over the theater.
fn movie_over_evening() -> SceneDocument {
    live(
        MOVIE,
        &[
            (DESK, Shows::Live(EVENING)),
            (SHELF, Shows::Live(EVENING)),
            (THEATER, Shows::Locked(MOVIE)),
        ],
    )
}

fn row(rows: &[SceneRow], id: &str) -> SceneRow {
    let token = if id == DEFAULT { "" } else { id };
    rows.iter()
        .find(|row| row.token() == token)
        .expect("the list holds the scene")
        .clone()
}

fn ids(zones: &[ZoneMark]) -> Vec<&str> {
    zones.iter().map(|zone| zone.id.as_str()).collect()
}

fn ticks(zones: &[&str]) -> BTreeSet<String> {
    zones.iter().map(|zone| (*zone).to_owned()).collect()
}

fn rig_marks() -> Vec<ZoneMark> {
    surfaces_from_zones(&live_everywhere(Shows::Live(DEFAULT)).zones)
        .iter()
        .map(ZoneMark::from)
        .collect()
}

// ── The list ─────────────────────────────────────────────────────────────

#[test]
fn default_leads_the_list_and_is_on_while_nothing_else_is() {
    let rows = scene_rows(
        &library(),
        Some(&live_everywhere(Shows::Live(DEFAULT))),
        None,
    );
    assert_eq!(
        rows.iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        ["Default", "Evening", "Movie Night"]
    );
    assert!(rows[0].top && rows[0].settled);
    assert_eq!(rows[0].on_words, None, "the check says it");
    assert!(rows[1..].iter().all(|row| !row.is_on()));
}

#[test]
fn a_scene_on_everywhere_is_settled_and_default_is_off() {
    let rows = scene_rows(
        &library(),
        Some(&live_everywhere(Shows::Live(EVENING))),
        None,
    );
    let evening = row(&rows, EVENING);
    assert_eq!(evening.checked(), "true");
    assert_eq!(evening.on_words.as_deref(), Some("On in every zone"));
    assert_eq!(evening.choose(), None, "choosing it again changes nothing");
    assert!(!row(&rows, DEFAULT).is_on());
}

#[test]
fn a_scene_beneath_the_top_one_reads_as_on_where_it_shows() {
    let rows = scene_rows(&library(), Some(&movie_over_evening()), None);
    let evening = row(&rows, EVENING);
    assert!(!evening.top && evening.is_on());
    assert_eq!(evening.checked(), "mixed");
    assert_eq!(evening.on_words.as_deref(), Some("On in Desk and Shelf"));
    // It still has the theater to take back.
    assert_eq!(
        evening.choose(),
        Some(SceneSwitch::PutOn {
            scene: Some(EVENING.to_owned()),
            zones: None,
        })
    );

    let movie = row(&rows, MOVIE);
    assert!(movie.top);
    assert_eq!(movie.checked(), "true", "on in every zone it covers");
    assert_eq!(movie.on_words.as_deref(), Some("On in Theater"));
}

#[test]
fn default_reads_as_on_in_the_zones_no_saved_scene_has() {
    let scene = live(
        MOVIE,
        &[
            (DESK, Shows::Live(DEFAULT)),
            (SHELF, Shows::Live(DEFAULT)),
            (THEATER, Shows::Locked(MOVIE)),
        ],
    );
    let default = row(&scene_rows(&library(), Some(&scene), None), DEFAULT);
    assert_eq!(default.checked(), "mixed");
    assert_eq!(default.on_words.as_deref(), Some("On in Desk and Shelf"));
    assert!(
        default.choose().is_some(),
        "it can still take the theater back"
    );
    assert!(default.removable().is_empty(), "Default comes off nowhere");
}

#[test]
fn locked_scenes_carry_the_lock_marker() {
    let rows = scene_rows(&library(), None, None);
    let locked: Vec<_> = rows
        .iter()
        .filter(|row| row.locked)
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(locked, ["Movie Night"]);
}

#[test]
fn a_scene_missing_from_the_list_is_folded_in_after_default() {
    // A fresh activation can land before the list refetch does.
    let rows = scene_rows(&library()[..1], Some(&movie_over_evening()), None);
    assert_eq!(rows[1].label, "Movie Night");
    assert!(rows[1].top && rows[1].locked);
    assert_eq!(rows.iter().filter(|row| row.top).count(), 1);
}

#[test]
fn rename_and_delete_act_only_on_a_saved_scene() {
    assert_eq!(
        scene_actions(Some(&movie_over_evening())),
        [SceneAction::New, SceneAction::Rename, SceneAction::Delete]
    );
    let default = live_everywhere(Shows::Live(DEFAULT));
    assert_eq!(scene_actions(Some(&default)), [SceneAction::New]);
    assert_eq!(scene_actions(None), [SceneAction::New]);
}

// ── The trigger ──────────────────────────────────────────────────────────

#[test]
fn the_trigger_names_the_saved_scene_or_default() {
    let movie = movie_over_evening();
    let default = live_everywhere(Shows::Live(DEFAULT));
    assert_eq!(active_scene_label(Some(&movie)), "Movie Night");
    assert_eq!(active_scene_label(Some(&default)), "Default");
    assert_eq!(active_scene_label(None), "Default");
    assert_eq!(active_saved_scene_id(Some(&movie)).as_deref(), Some(MOVIE));
    assert_eq!(active_saved_scene_id(Some(&default)), None);
}

#[test]
fn the_triggers_lock_is_the_focused_zones() {
    let scene = movie_over_evening();
    let zones = surfaces_from_zones(&scene.zones);
    let locked = |focused: &str| trigger_locked(Some(&scene), target_zone(&zones, Some(focused)));
    assert!(locked(THEATER));
    assert!(!locked(DESK), "Movie Night is locked, the desk is not");

    // The desk shows a locked scene, but not the one the trigger names.
    let scene = live(
        MOVIE,
        &[
            (DESK, Shows::Locked(EVENING)),
            (THEATER, Shows::Live(MOVIE)),
        ],
    );
    let zones = surfaces_from_zones(&scene.zones);
    assert!(!trigger_locked(
        Some(&scene),
        target_zone(&zones, Some(DESK))
    ));

    let scene = live_one_zone(Shows::Locked(MOVIE));
    let zones = surfaces_from_zones(&scene.zones);
    assert!(trigger_locked(Some(&scene), target_zone(&zones, None)));
}

// ── Zone dots ────────────────────────────────────────────────────────────

#[test]
fn a_scene_for_part_of_the_rig_shows_its_zones_in_rig_order() {
    // Listed out of order by the daemon, drawn as the tabs are.
    let pair = summary(MOVIE, SceneMutationMode::Live, &[THEATER, DESK]);
    let whole = summary(EVENING, SceneMutationMode::Live, &WHOLE_RIG);
    let rows = scene_rows(
        &[pair, whole],
        Some(&live_everywhere(Shows::Live(DEFAULT))),
        None,
    );
    let movie = row(&rows, MOVIE);
    assert_eq!(ids(&movie.dots), [DESK, THEATER]);
    assert_eq!(
        movie
            .dots
            .iter()
            .map(|zone| zone.color.as_deref())
            .collect::<Vec<_>>(),
        [Some("#e135ff"), Some("#ff6ac1")]
    );
    assert_eq!(
        movie.dots_words().as_deref(),
        Some("Changes Desk and Theater only")
    );
    let evening = row(&rows, EVENING);
    assert!(evening.dots.is_empty(), "it covers the whole rig");
    assert_eq!(evening.dots_words(), None);
    assert!(row(&rows, DEFAULT).dots.is_empty());
}

#[test]
fn a_zone_that_left_the_rig_has_no_dot() {
    let gone = "aaaaaaaa-0000-4000-8000-00000000dead";
    let scene = summary(MOVIE, SceneMutationMode::Live, &[gone, SHELF]);
    let rows = scene_rows(&[scene], Some(&live_everywhere(Shows::Live(DEFAULT))), None);
    assert_eq!(ids(&row(&rows, MOVIE).dots), [SHELF]);
}

// ── This zone only ───────────────────────────────────────────────────────

#[test]
fn a_scene_that_covers_the_focused_zone_and_others_offers_it_alone() {
    let rig = live_everywhere(Shows::Live(DEFAULT));
    let offers = |focused: Option<&str>| -> Vec<String> {
        scene_rows(&library(), Some(&rig), focused)
            .into_iter()
            .filter(|row| row.this_zone.is_some())
            .map(|row| row.label)
            .collect()
    };
    // Movie Night is the theater's alone, so the row itself does that.
    assert_eq!(offers(Some(THEATER)), ["Evening"]);
    assert_eq!(offers(Some(DESK)), ["Evening"]);
    assert!(offers(None).is_empty(), "no zone is focused");

    let evening = row(&scene_rows(&library(), Some(&rig), Some(DESK)), EVENING);
    assert_eq!(
        evening.choose_this_zone(),
        Some(SceneSwitch::PutOn {
            scene: Some(EVENING.to_owned()),
            zones: Some(vec![DESK.to_owned()]),
        })
    );
}

#[test]
fn this_zone_only_is_not_offered_for_a_zone_that_shows_the_scene() {
    let rows = scene_rows(&library(), Some(&movie_over_evening()), Some(DESK));
    assert_eq!(row(&rows, EVENING).this_zone, None);
}

#[test]
fn this_zone_only_leaves_the_zones_that_show_the_scene_alone() {
    // Putting a scene on again replaces the zones it has. Asking for the
    // theater alone would take Evening off the desk and the shelf.
    let rows = scene_rows(&library(), Some(&movie_over_evening()), Some(THEATER));
    assert_eq!(
        row(&rows, EVENING).choose_this_zone(),
        Some(SceneSwitch::PutOn {
            scene: Some(EVENING.to_owned()),
            zones: Some(vec![DESK.to_owned(), SHELF.to_owned(), THEATER.to_owned()]),
        })
    );
    // Default is beneath the rest already; only the theater is asked for.
    let default = row(&rows, DEFAULT).choose_this_zone().expect("offered");
    let (path, body) = default.request();
    assert_eq!(path, "/api/v1/scenes/default/activate");
    assert_eq!(
        serde_json::to_value(body).expect("serializes"),
        serde_json::json!({ "zones": [THEATER] })
    );
}

// ── Take off ─────────────────────────────────────────────────────────────

#[test]
fn a_scene_comes_off_the_zones_that_show_it() {
    let rows = scene_rows(&library(), Some(&movie_over_evening()), Some(DESK));
    let evening = row(&rows, EVENING);
    assert_eq!(ids(evening.removable()), [DESK, SHELF]);
    let off = evening.take_off(&ticks(&[SHELF])).expect("one is ticked");
    assert_eq!(off.scene_token(), EVENING);
    let (path, body) = off.request();
    assert_eq!(path, "/api/v1/scene/deactivate");
    assert_eq!(
        serde_json::to_value(body).expect("serializes"),
        serde_json::json!({ "zones": [SHELF] })
    );
}

#[test]
fn a_zone_that_has_moved_on_does_not_lose_its_new_scene() {
    let rows = scene_rows(&library(), Some(&movie_over_evening()), None);
    let evening = row(&rows, EVENING);
    assert_eq!(evening.take_off(&ticks(&[THEATER])), None);
    assert_eq!(evening.take_off(&ticks(&[])), None);
    assert_eq!(
        evening.take_off(&ticks(&[THEATER, DESK])),
        Some(SceneSwitch::TakeOff {
            scene: EVENING.to_owned(),
            zones: vec![DESK.to_owned()],
        })
    );
}

#[test]
fn take_off_starts_with_the_focused_zone_ticked() {
    let rows = scene_rows(&library(), Some(&movie_over_evening()), None);
    let shown = row(&rows, EVENING).shown;
    assert_eq!(take_off_ticks(&shown, Some(SHELF)), ticks(&[SHELF]));
    // The theater does not show it, so everything that does is ticked.
    assert_eq!(take_off_ticks(&shown, Some(THEATER)), ticks(&[DESK, SHELF]));
    assert_eq!(take_off_ticks(&shown, None), ticks(&[DESK, SHELF]));
}

// ── The menu's stops ─────────────────────────────────────────────────────

#[test]
fn a_rows_offers_follow_it_in_the_menu() {
    let rows = scene_rows(&library(), Some(&movie_over_evening()), Some(THEATER));
    assert_eq!(
        menu_items(&rows, &[SceneAction::New]),
        [
            MenuItem::Scene(0),
            MenuItem::ThisZone(0),
            MenuItem::Scene(1),
            MenuItem::ThisZone(1),
            MenuItem::TakeOff(1),
            MenuItem::Scene(2),
            MenuItem::TakeOff(2),
            MenuItem::Action(SceneAction::New),
        ]
    );
}

// ── A new scene's zones ──────────────────────────────────────────────────

#[test]
fn a_new_scene_covers_the_whole_rig_until_told_otherwise() {
    let zones = SceneZones::starting_at(Some(THEATER));
    assert!(!zones.some);
    let sent = zones.request(&rig_marks()).expect("complete");
    for body in [
        serde_json::to_value(save_scene_request("Late", sent.clone())),
        serde_json::to_value(blank_scene_request("Late", sent)),
    ] {
        assert_eq!(
            body.expect("serializes"),
            serde_json::json!({ "name": "Late" }),
            "the whole rig names no zones"
        );
    }
}

#[test]
fn the_checklist_starts_with_the_focused_zone_and_sends_the_ticked_ones() {
    let mut zones = SceneZones::starting_at(Some(THEATER));
    zones.some = true;
    assert_eq!(
        zones.request(&rig_marks()),
        Ok(Some(vec![THEATER.to_owned()]))
    );
    zones.ticked.insert(DESK.to_owned());
    let sent = zones.request(&rig_marks()).expect("complete");
    assert_eq!(
        serde_json::to_value(save_scene_request("Late", sent.clone())).expect("serializes"),
        serde_json::json!({ "name": "Late", "zones": [DESK, THEATER] })
    );
    assert_eq!(
        serde_json::to_value(blank_scene_request("Late", sent)).expect("serializes"),
        serde_json::json!({ "name": "Late", "zones": [DESK, THEATER] })
    );
}

#[test]
fn an_empty_checklist_makes_no_scene() {
    let mut zones = SceneZones::starting_at(None);
    zones.some = true;
    assert_eq!(zones.request(&rig_marks()), Err(NoZones));
    // A tick on a zone that has since been deleted is no tick.
    zones.ticked = ticks(&["aaaaaaaa-0000-4000-8000-00000000dead"]);
    assert_eq!(zones.request(&rig_marks()), Err(NoZones));
}

// ── One zone ─────────────────────────────────────────────────────────────

#[test]
fn a_rig_with_one_zone_sees_no_zone_furniture() {
    let library = [
        summary(EVENING, SceneMutationMode::Live, &[DESK]),
        summary(MOVIE, SceneMutationMode::Snapshot, &[DESK]),
    ];
    for shows in [
        Shows::Live(DEFAULT),
        Shows::Live(EVENING),
        Shows::Locked(MOVIE),
    ] {
        let rows = scene_rows(&library, Some(&live_one_zone(shows)), Some(DESK));
        assert_eq!(
            rows.iter().filter(|row| row.is_on()).count(),
            1,
            "a plain choice of one scene"
        );
        for row in &rows {
            assert_eq!(row.settled, row.top);
            assert!(row.dots.is_empty() && row.shown.is_empty());
            assert_eq!(row.on_words, None);
            assert_eq!(row.this_zone, None);
            assert!(row.removable().is_empty());
        }
        assert_eq!(menu_items(&rows, &[]).len(), rows.len());
    }
}

#[test]
fn a_rig_with_one_zone_saves_whole_and_reads_no_zone() {
    let one: Vec<ZoneMark> = rig_marks().into_iter().take(1).collect();
    // The second zone can be deleted while the form is open.
    let zones = SceneZones {
        some: true,
        ticked: ticks(&[DESK]),
    };
    assert_eq!(zones.request(&one), Ok(None));
    for start in [NewSceneStart::Duplicate, NewSceneStart::Blank] {
        let words = zones.describe(start, false);
        assert!(!words.to_lowercase().contains("zone"), "{words}");
        assert!(zones.describe(start, true).contains("zones"));
    }
}
