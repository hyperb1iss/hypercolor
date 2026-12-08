//! The scene picker's rows, offers, checklists, and what each one sends.

#[path = "support/rig.rs"]
mod rig;

use std::collections::{BTreeSet, HashSet};

use hypercolor_types::api::scene::SceneDocument;
use hypercolor_types::api::scenes::SceneSummary;
use hypercolor_types::scene::{SceneMutationMode, ScenePriority};
use hypercolor_ui::api::{SceneSwitch, blank_scene_request, save_scene_request};
use hypercolor_ui::components::highlight::Press;
use hypercolor_ui::components::scene_picker::model::{
    MenuItem, NewSceneStart, SceneRow, SceneZones, ZoneMark, ZonesGap, active_saved_scene_id,
    active_scene_label, can_take_off, highlighted_at, menu_items, press, scene_rows,
    take_off_ticks, trigger_locked,
};
use hypercolor_ui::zones::surface::{surfaces_from_zones, target_zone};
use hypercolor_ui::zones::{Switching, stores_no_screen};

use rig::{
    DEFAULT, DESK, EVENING, LCD, MOVIE, SHELF, Shows, THEATER, live, live_everywhere,
    live_one_zone, summary, with_screen,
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

/// The rows of a library in which every scene has something to show.
fn rows_of(
    scenes: &[SceneSummary],
    active: Option<&SceneDocument>,
    focused: Option<&str>,
) -> Vec<SceneRow> {
    scene_rows(scenes, &HashSet::new(), active, focused)
}

fn outranking(mut scene: SceneSummary) -> SceneSummary {
    scene.priority = ScenePriority::USER.0 + 1;
    scene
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
    let rows = rows_of(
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
    let rows = rows_of(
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
    let rows = rows_of(&library(), Some(&movie_over_evening()), None);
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
    let default = row(&rows_of(&library(), Some(&scene), None), DEFAULT);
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
    let rows = rows_of(&library(), None, None);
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
    let rows = rows_of(&library()[..1], Some(&movie_over_evening()), None);
    assert_eq!(rows[1].label, "Movie Night");
    assert!(rows[1].top && rows[1].locked);
    assert_eq!(rows.iter().filter(|row| row.top).count(), 1);
}

#[test]
fn every_saved_scene_can_be_renamed_or_deleted_from_its_row() {
    // Evening has the desk and Movie Night, put on later, the shelf. Both
    // are settled, so choosing Evening changes nothing and could not bring
    // it to the front.
    let library = [
        summary(EVENING, SceneMutationMode::Live, &[DESK]),
        summary(MOVIE, SceneMutationMode::Live, &[SHELF]),
    ];
    let scene = live(
        MOVIE,
        &[(DESK, Shows::Live(EVENING)), (SHELF, Shows::Live(MOVIE))],
    );
    let rows = rows_of(&library, Some(&scene), Some(DESK));
    let evening = row(&rows, EVENING);
    assert!(!evening.top && evening.choose().is_none());
    assert_eq!(
        evening.edit_item(),
        Some(MenuItem::Edit(EVENING.to_owned()))
    );
    assert_eq!(
        row(&rows, MOVIE).edit_item(),
        Some(MenuItem::Edit(MOVIE.to_owned()))
    );
    assert_eq!(row(&rows, DEFAULT).edit_item(), None);
}

// ── What can't be put on ─────────────────────────────────────────────────

#[test]
fn a_scene_with_nothing_to_show_says_so_and_can_still_be_deleted() {
    // Both were made for a zone that is gone. Evening stores a screen too.
    let library = [
        summary(MOVIE, SceneMutationMode::Live, &[]),
        summary(EVENING, SceneMutationMode::Live, &[]),
    ];
    let empty = HashSet::from([MOVIE.to_owned()]);
    for scene in [
        live_everywhere(Shows::Live(DEFAULT)),
        live_one_zone(Shows::Live(DEFAULT)),
    ] {
        let rows = scene_rows(&library, &empty, Some(&scene), Some(DESK));
        let movie = row(&rows, MOVIE);
        assert_eq!(movie.choose(), None);
        assert_eq!(movie.note(), Some("Has nothing to show on this rig"));
        assert_eq!(movie.edit_item(), Some(MenuItem::Edit(MOVIE.to_owned())));
        let evening = row(&rows, EVENING);
        assert!(evening.choose().is_some() && evening.note().is_none());
    }
}

#[test]
fn only_a_stored_screen_gives_a_scene_without_zones_something_to_show() {
    let bare = live(MOVIE, &[]);
    assert!(stores_no_screen(&bare));
    assert!(!stores_no_screen(&with_screen(
        bare,
        LCD,
        Shows::Live(MOVIE)
    )));
}

#[test]
fn default_is_not_offered_where_the_scene_on_top_would_stay() {
    let ordinary = summary(EVENING, SceneMutationMode::Live, &WHOLE_RIG);
    let alarm = outranking(summary(MOVIE, SceneMutationMode::Snapshot, &WHOLE_RIG));
    let library = [ordinary, alarm];

    // The alarm has the theater. The desk can still go back to Default.
    let scene = movie_over_evening();
    let default = |focused| row(&rows_of(&library, Some(&scene), Some(focused)), DEFAULT);
    assert_eq!(default(THEATER).this_zone, None);
    assert!(default(DESK).this_zone.is_some());
    assert!(default(DESK).choose().is_some());

    // It has everything, and nothing would go back.
    for scene in [
        live_everywhere(Shows::Locked(MOVIE)),
        live_one_zone(Shows::Locked(MOVIE)),
    ] {
        let default = row(&rows_of(&library, Some(&scene), Some(DESK)), DEFAULT);
        assert_eq!(default.choose(), None);
        assert_eq!(default.note(), Some("Movie Night stays on over it"));
    }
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
    let rows = rows_of(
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
    let rows = rows_of(&[scene], Some(&live_everywhere(Shows::Live(DEFAULT))), None);
    assert_eq!(ids(&row(&rows, MOVIE).dots), [SHELF]);
}

// ── This zone only ───────────────────────────────────────────────────────

#[test]
fn a_scene_that_covers_the_focused_zone_and_others_offers_it_alone() {
    let rig = live_everywhere(Shows::Live(DEFAULT));
    let offers = |focused: Option<&str>| -> Vec<String> {
        rows_of(&library(), Some(&rig), focused)
            .into_iter()
            .filter(|row| row.this_zone.is_some())
            .map(|row| row.label)
            .collect()
    };
    // Movie Night is the theater's alone, so the row itself does that.
    assert_eq!(offers(Some(THEATER)), ["Evening"]);
    assert_eq!(offers(Some(DESK)), ["Evening"]);
    assert!(offers(None).is_empty(), "no zone is focused");

    let evening = row(&rows_of(&library(), Some(&rig), Some(DESK)), EVENING);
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
    let rows = rows_of(&library(), Some(&movie_over_evening()), Some(DESK));
    assert_eq!(row(&rows, EVENING).this_zone, None);
}

#[test]
fn this_zone_only_asks_for_that_zone_alone() {
    // Evening is on in the desk and the shelf, maybe switched off in one.
    // Naming them again would put their power and brightness back.
    let rows = rows_of(&library(), Some(&movie_over_evening()), Some(THEATER));
    for id in [EVENING, DEFAULT] {
        let (_, body) = row(&rows, id)
            .choose_this_zone()
            .expect("offered")
            .request();
        assert_eq!(
            serde_json::to_value(body).expect("serializes"),
            serde_json::json!({ "zones": [THEATER] })
        );
    }
    let (path, _) = row(&rows, DEFAULT)
        .choose_this_zone()
        .expect("offered")
        .request();
    assert_eq!(path, "/api/v1/scenes/default/activate");
}

// ── Take off ─────────────────────────────────────────────────────────────

#[test]
fn a_scene_comes_off_the_zones_that_show_it() {
    let rows = rows_of(&library(), Some(&movie_over_evening()), Some(DESK));
    let evening = row(&rows, EVENING);
    assert_eq!(ids(evening.removable()), [DESK, SHELF]);
    let off = evening.take_off(&ticks(&[SHELF])).expect("one is ticked");
    assert_eq!(off.scene_token(), EVENING);
    let (path, body) = off.request();
    assert_eq!(path, "/api/v1/scene/deactivate");
    assert_eq!(
        serde_json::to_value(body).expect("serializes"),
        serde_json::json!({ "scene": EVENING, "zones": [SHELF] }),
        "the daemon is told which scene, in case the shelf shows another by now"
    );
}

#[test]
fn a_zone_that_has_moved_on_does_not_lose_its_new_scene() {
    let rows = rows_of(&library(), Some(&movie_over_evening()), None);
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
    let rows = rows_of(&library(), Some(&movie_over_evening()), None);
    let shown = row(&rows, EVENING).shown;
    assert_eq!(take_off_ticks(&shown, Some(SHELF)), ticks(&[SHELF]));
    // The theater does not show it, so everything that does is ticked.
    assert_eq!(take_off_ticks(&shown, Some(THEATER)), ticks(&[DESK, SHELF]));
    assert_eq!(take_off_ticks(&shown, None), ticks(&[DESK, SHELF]));
}

#[test]
fn a_question_about_taking_a_scene_off_falls_once_it_is_off() {
    let on = rows_of(&library(), Some(&movie_over_evening()), None);
    assert!(can_take_off(&on, EVENING));
    let off = rows_of(
        &library(),
        Some(&live_everywhere(Shows::Live(DEFAULT))),
        None,
    );
    assert!(!can_take_off(&off, EVENING));
    assert!(!can_take_off(&on, ""), "Default comes off nowhere");
    assert!(!can_take_off(&on, "a scene that was deleted"));
}

#[test]
fn default_still_has_a_screen_to_take_back() {
    // Every zone shows Default, and a saved scene shows a face on a screen.
    let zones = [DESK, SHELF, THEATER].map(|zone| (zone, Shows::Live(DEFAULT)));
    let scene = with_screen(live(MOVIE, &zones), LCD, Shows::Live(MOVIE));
    let mut library = library();
    let default = |library: &[SceneSummary]| row(&rows_of(library, Some(&scene), None), DEFAULT);
    assert_eq!(
        default(&library).choose(),
        Some(SceneSwitch::PutOn {
            scene: None,
            zones: None,
        })
    );
    assert_eq!(default(&library).checked(), "mixed");

    // Unless that scene outranks it.
    library[1].priority = ScenePriority::USER.0 + 1;
    assert_eq!(default(&library).choose(), None);
    assert_eq!(
        default(&library).note(),
        Some("Movie Night stays on over it")
    );

    // A screen that shows Default leaves nothing to do.
    let scene = with_screen(live(DEFAULT, &zones), LCD, Shows::Live(DEFAULT));
    let rows = rows_of(&library, Some(&scene), None);
    assert_eq!(row(&rows, DEFAULT).choose(), None);
    assert_eq!(row(&rows, DEFAULT).checked(), "true");
}

// ── The menu's stops ─────────────────────────────────────────────────────

fn scene_item(id: &str) -> MenuItem {
    MenuItem::Scene(if id == DEFAULT { "" } else { id }.to_owned())
}

#[test]
fn a_rows_offers_follow_it_in_the_menu() {
    let rows = rows_of(&library(), Some(&movie_over_evening()), Some(THEATER));
    let this_zone = |scene: &str| MenuItem::ThisZone {
        scene: scene.to_owned(),
        zone: THEATER.to_owned(),
    };
    assert_eq!(
        menu_items(&rows),
        [
            scene_item(DEFAULT),
            this_zone(""),
            scene_item(EVENING),
            this_zone(EVENING),
            MenuItem::TakeOff {
                scene: EVENING.to_owned(),
                zone: None,
            },
            MenuItem::Edit(EVENING.to_owned()),
            scene_item(MOVIE),
            MenuItem::TakeOff {
                scene: MOVIE.to_owned(),
                zone: Some(THEATER.to_owned()),
            },
            MenuItem::Edit(MOVIE.to_owned()),
            MenuItem::New,
        ]
    );
}

#[test]
fn an_action_that_goes_leaves_the_highlight_on_its_row_and_runs_nothing() {
    let library = [
        summary(EVENING, SceneMutationMode::Live, &[DESK, SHELF]),
        summary(MOVIE, SceneMutationMode::Live, &[DESK, SHELF]),
    ];
    let items = |shows| {
        let scene = live(
            match shows {
                Shows::Live(id) | Shows::Locked(id) => id,
            },
            &[(DESK, shows), (SHELF, shows)],
        );
        menu_items(&rows_of(&library, Some(&scene), Some(DESK)))
    };
    let before = items(Shows::Live(EVENING));
    let take_off = MenuItem::TakeOff {
        scene: EVENING.to_owned(),
        zone: None,
    };
    let index = highlighted_at(Some(&take_off), &before).expect("offered");
    assert_eq!(
        press(Some(&take_off), &before),
        Press::Run(take_off.clone())
    );

    // Another client puts Movie Night on everywhere. Where "Take off" was,
    // the list now has "This zone only", which would put Evening back on.
    let after = items(Shows::Live(MOVIE));
    assert!(matches!(after[index], MenuItem::ThisZone { .. }));
    let row = scene_item(EVENING);
    assert_eq!(
        highlighted_at(Some(&take_off), &after).map(|index| &after[index]),
        Some(&row)
    );
    assert_eq!(
        press(Some(&take_off), &after),
        Press::Moved(row.clone()),
        "the first press only moves the highlight"
    );
    assert_eq!(press(Some(&row), &after), Press::Run(row));
}

#[test]
fn taking_a_scene_off_one_zone_is_not_taking_it_off_another() {
    let library = [summary(MOVIE, SceneMutationMode::Live, &[DESK, SHELF])];
    let items = |desk, shelf| {
        let scene = live(
            MOVIE,
            &[(DESK, Shows::Live(desk)), (SHELF, Shows::Live(shelf))],
        );
        menu_items(&rows_of(&library, Some(&scene), None))
    };
    let off_desk = MenuItem::TakeOff {
        scene: MOVIE.to_owned(),
        zone: Some(DESK.to_owned()),
    };
    assert_eq!(
        press(Some(&off_desk), &items(MOVIE, DEFAULT)),
        Press::Run(off_desk.clone())
    );
    assert_eq!(
        press(Some(&off_desk), &items(DEFAULT, MOVIE)),
        Press::Moved(scene_item(MOVIE))
    );
}

#[test]
fn a_highlight_whose_scene_was_deleted_is_nowhere() {
    let items = menu_items(&rows_of(
        &library()[..1],
        Some(&live_everywhere(Shows::Live(DEFAULT))),
        None,
    ));
    let gone = MenuItem::Edit(MOVIE.to_owned());
    assert_eq!(highlighted_at(Some(&gone), &items), None);
    assert_eq!(press(Some(&gone), &items), Press::Nothing);
    assert_eq!(press(None, &items), Press::Nothing);
}

// ── A switch on its way ──────────────────────────────────────────────────

#[test]
fn a_switch_is_on_its_way_until_its_outcome_has_been_read() {
    let mut switching = Switching {
        token: EVENING.to_owned(),
        shown_by: None,
    };
    assert!(switching.waits(Some(7)), "the daemon has not answered");
    switching.shown_by = Some(8);
    assert!(
        switching.waits(Some(7)),
        "the page shows the zones as they were"
    );
    assert!(!switching.waits(Some(8)));
    assert!(!switching.waits(Some(9)), "a later read shows it too");
}

// ── A new scene's zones ──────────────────────────────────────────────────

#[test]
fn a_new_scene_covers_the_whole_rig_until_told_otherwise() {
    let zones = SceneZones::starting_at(Some(THEATER));
    assert!(!zones.some);
    let sent = zones.request(Some(&rig_marks())).expect("complete");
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
        zones.request(Some(&rig_marks())),
        Ok(Some(vec![THEATER.to_owned()]))
    );
    zones.ticked.insert(DESK.to_owned());
    let sent = zones.request(Some(&rig_marks())).expect("complete");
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
    assert_eq!(zones.request(Some(&rig_marks())), Err(ZonesGap::NoneTicked));
}

#[test]
fn some_zones_never_turns_into_the_whole_rig() {
    let zones = |ticked: &[&str]| SceneZones {
        some: true,
        ticked: ticks(ticked),
    };
    // The rig has not been read.
    assert_eq!(zones(&[DESK]).request(None), Err(ZonesGap::Unknown));
    // The shelf was ticked and deleted, alone or beside a zone that stands.
    let one: Vec<ZoneMark> = rig_marks().into_iter().take(1).collect();
    assert_eq!(zones(&[SHELF]).request(Some(&one)), Err(ZonesGap::Gone));
    assert_eq!(
        zones(&[DESK, SHELF]).request(Some(&one)),
        Err(ZonesGap::Gone)
    );
    // One zone is left and it is the one that was ticked.
    assert_eq!(
        zones(&[DESK]).request(Some(&one)),
        Ok(Some(vec![DESK.to_owned()]))
    );
    for gap in [ZonesGap::Unknown, ZonesGap::Gone] {
        assert!(gap.words().is_some(), "{gap:?} is said in the form");
    }
    // Chosen, the whole rig needs no list of zones.
    assert_eq!(SceneZones::default().request(None), Ok(None));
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
        let rows = rows_of(&library, Some(&live_one_zone(shows)), Some(DESK));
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
            assert_eq!(row.this_zone_item(), None);
            assert_eq!(row.take_off_item(), None);
        }
    }
}

#[test]
fn a_rig_with_one_zone_saves_whole_and_reads_no_zone() {
    let one: Vec<ZoneMark> = rig_marks().into_iter().take(1).collect();
    let zones = SceneZones::starting_at(Some(DESK));
    assert_eq!(zones.request(Some(&one)), Ok(None));
    for start in [NewSceneStart::Duplicate, NewSceneStart::Blank] {
        let words = zones.describe(start, false);
        assert!(!words.to_lowercase().contains("zone"), "{words}");
        assert!(zones.describe(start, true).contains("zone"));
    }
}
