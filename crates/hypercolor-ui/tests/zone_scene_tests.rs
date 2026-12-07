//! Which scene a zone or a screen shows, whose lock counts, and what a
//! lock leaves alone.

#[path = "support/rig.rs"]
mod rig;

use hypercolor_ui::api::zones::PatchZoneRequest;
use hypercolor_ui::api::{SceneDocument, SceneSwitch};
use hypercolor_ui::components::zone_now_playing::with_scene;
use hypercolor_ui::pages::studio::history::{rename_is_noop, zone_patch_before};
use hypercolor_ui::pages::studio::tab_model::{ReorderTarget, deletable, zone_move_index};
use hypercolor_ui::zones::shown::{
    SceneNote, lock_notice, scene_note, screen_scene, screens_note, screens_scene,
};
use hypercolor_ui::zones::surface::{Surface, apply_zone_id, surfaces_from_zones, target_zone};

use rig::{
    DEFAULT, DESK, EVENING, LCD, LCD_TWO, MOVIE, SHELF, Shows, THEATER, live, live_one_zone,
    with_screen,
};

fn surface(scene: &SceneDocument, zone_id: &str) -> Surface {
    surfaces_from_zones(&scene.zones)
        .into_iter()
        .find(|zone| zone.id == zone_id)
        .expect("the rig has the zone")
}

/// Movie Night, locked, over the theater; Evening, editable, beneath it on
/// the desk; nothing saved on the shelf.
fn movie_over_evening() -> SceneDocument {
    live(
        MOVIE,
        &[
            (DESK, Shows::Live(EVENING)),
            (SHELF, Shows::Live(DEFAULT)),
            (THEATER, Shows::Locked(MOVIE)),
        ],
    )
}

// ── The lock follows the zone ────────────────────────────────────────────

#[test]
fn a_lock_holds_the_zones_that_show_the_locked_scene_and_no_others() {
    let scene = movie_over_evening();
    assert!(surface(&scene, THEATER).locked_scene().is_some());
    assert!(surface(&scene, DESK).locked_scene().is_none());
    assert!(surface(&scene, SHELF).locked_scene().is_none());
}

#[test]
fn a_locked_scene_beneath_an_editable_one_still_locks_its_zone() {
    // The live document carries the mode of the scene on top, which is
    // editable here. The desk is locked all the same.
    let scene = live(
        MOVIE,
        &[
            (DESK, Shows::Locked(EVENING)),
            (SHELF, Shows::Locked(EVENING)),
            (THEATER, Shows::Live(MOVIE)),
        ],
    );
    assert_eq!(
        surface(&scene, DESK)
            .locked_scene()
            .map(|scene| scene.name.as_str()),
        Some("Evening")
    );
    assert!(surface(&scene, THEATER).locked_scene().is_none());
}

#[test]
fn the_effects_page_warns_only_about_the_zone_it_edits() {
    let scene = movie_over_evening();
    let zones = surfaces_from_zones(&scene.zones);
    let notice = |focused: Option<&str>| lock_notice(target_zone(&zones, focused), true);
    assert_eq!(notice(Some(DESK)), None);
    assert_eq!(notice(None), None, "the primary zone shows Evening");
    let theater = notice(Some(THEATER)).expect("the theater shows a locked scene");
    assert_eq!(theater.scene, "Movie Night");
    assert_eq!(theater.zone_id, THEATER);
    assert_eq!(theater.action, "Return Theater to Default");
}

#[test]
fn the_warning_says_effects_and_presets_still_work() {
    let scene = movie_over_evening();
    let theater = lock_notice(Some(&surface(&scene, THEATER)), true).expect("locked");
    assert_eq!(
        format!("{}{}", theater.scene, theater.detail),
        "Movie Night is locked, so its layers and controls can't be changed. Picking an effect \
         or a preset still works, and takes the scene off Theater."
    );
}

#[test]
fn the_warnings_button_frees_one_zone_in_one_request() {
    // Taking the scene off would show the one beneath, which may be locked
    // too. Default never is.
    let scene = movie_over_evening();
    let notice = lock_notice(Some(&surface(&scene, THEATER)), true).expect("locked");
    let (path, body) = SceneSwitch::PutOn {
        scene: None,
        zones: Some(vec![notice.zone_id]),
    }
    .request();
    assert_eq!(path, "/api/v1/scenes/default/activate");
    assert_eq!(
        serde_json::to_value(body).expect("serializes"),
        serde_json::json!({ "zones": [THEATER] })
    );
}

#[test]
fn a_rig_with_one_zone_reads_no_zone_in_the_warning() {
    let scene = live_one_zone(Shows::Locked(MOVIE));
    let zones = surfaces_from_zones(&scene.zones);
    let notice = lock_notice(target_zone(&zones, None), false).expect("locked");
    assert_eq!(notice.action, "Return to Default");
    assert!(!notice.detail.contains("Desk"), "{}", notice.detail);
    assert!(!notice.detail.to_lowercase().contains("zone"));
}

// ── A screen has a lock of its own ───────────────────────────────────────

#[test]
fn a_screen_reads_the_scene_its_own_zone_names() {
    // The desk places the screen and shows Evening, but Movie Night says
    // what the screen shows, and Movie Night is locked.
    let scene = with_screen(movie_over_evening(), LCD, Shows::Locked(MOVIE));
    assert!(surface(&scene, DESK).locked_scene().is_none());
    let shown = screen_scene(&scene, LCD).expect("the rig lists the screen");
    assert_eq!(shown.name, "Movie Night");
    assert_eq!(
        screens_note(&scene, &[LCD.to_owned()], false),
        Some(SceneNote {
            name: "Movie Night".to_owned(),
            other: false,
            locked: true,
        })
    );
    assert_eq!(screen_scene(&scene, LCD_TWO), None);
}

#[test]
fn a_screen_in_a_locked_zone_is_not_locked_by_it() {
    let scene = with_screen(movie_over_evening(), LCD, Shows::Live(EVENING));
    let note = screens_note(&scene, &[LCD.to_owned()], false).expect("Evening is not on top");
    assert!(!note.locked);
    assert_eq!(note.title(), "Shows Evening");
}

#[test]
fn one_locked_screen_speaks_for_several_edited_together() {
    let scene = with_screen(movie_over_evening(), LCD, Shows::Live(EVENING));
    let scene = with_screen(scene, LCD_TWO, Shows::Locked(MOVIE));
    let both = [LCD.to_owned(), LCD_TWO.to_owned()];
    assert_eq!(
        screens_scene(&scene, &both).map(|scene| scene.name.as_str()),
        Some("Movie Night")
    );

    let scene = with_screen(movie_over_evening(), LCD, Shows::Live(EVENING));
    let scene = with_screen(scene, LCD_TWO, Shows::Live(DEFAULT));
    assert_eq!(
        screens_scene(&scene, &both),
        None,
        "two scenes have no one name"
    );
}

#[test]
fn a_face_saved_with_its_screen_names_no_scene_but_keeps_the_lock() {
    let scene = with_screen(movie_over_evening(), LCD, Shows::Live(EVENING));
    assert_eq!(screens_note(&scene, &[LCD.to_owned()], true), None);
    let scene = with_screen(movie_over_evening(), LCD, Shows::Locked(MOVIE));
    assert!(screens_note(&scene, &[LCD.to_owned()], true).is_some_and(|note| note.locked));
}

// ── Naming the scene ─────────────────────────────────────────────────────

#[test]
fn a_zone_names_its_scene_only_when_the_picker_names_another() {
    let scene = movie_over_evening();
    let name = |zone: &str| {
        surface(&scene, zone)
            .other_scene(Some(&scene))
            .map(str::to_owned)
    };
    assert_eq!(name(THEATER), None);
    assert_eq!(name(DESK).as_deref(), Some("Evening"));
    assert_eq!(name(SHELF).as_deref(), Some("Default"));
    assert_eq!(
        with_scene("Breathing".to_owned(), name(DESK).as_deref()),
        "Breathing \u{00b7} Evening"
    );
    assert_eq!(
        with_scene("Breathing".to_owned(), name(THEATER).as_deref()),
        "Breathing"
    );
}

#[test]
fn a_rig_with_one_zone_names_no_scene_beside_it() {
    // A scene for screens alone is on top, and the zone shows Default.
    let scene = live(MOVIE, &[(DESK, Shows::Live(DEFAULT))]);
    assert_eq!(surface(&scene, DESK).other_scene(Some(&scene)), None);
    assert_eq!(
        scene_note(scene.zones[0].scene.as_ref(), Some(&scene)),
        None
    );
}

#[test]
fn an_editor_marks_a_locked_scene_even_when_the_picker_names_it() {
    let scene = movie_over_evening();
    let note = |zone: &str| scene_note(surface(&scene, zone).scene.as_ref(), Some(&scene));
    let theater = note(THEATER).expect("locked");
    assert!(theater.locked && !theater.other);
    assert_eq!(
        theater.title(),
        "Movie Night is locked. Its layers and controls can't be changed."
    );
    let desk = note(DESK).expect("another scene");
    assert!(desk.other && !desk.locked);
}

// ── What a lock leaves alone ─────────────────────────────────────────────

/// The theater under a locked scene, and the same under an editable one.
fn locked_and_not() -> [SceneDocument; 2] {
    [Shows::Locked(MOVIE), Shows::Live(MOVIE)].map(|shows| {
        live(
            MOVIE,
            &[
                (DESK, Shows::Live(DEFAULT)),
                (SHELF, Shows::Live(DEFAULT)),
                (THEATER, shows),
            ],
        )
    })
}

#[test]
fn a_lock_does_not_stop_a_rename_a_move_or_a_delete() {
    for scene in locked_and_not() {
        assert_eq!(deletable(&scene.zones, THEATER), Ok(()));
        assert!(!rename_is_noop(&scene.zones[2], "Cinema"));
        let first = ReorderTarget::Before(DESK.to_owned());
        assert_eq!(zone_move_index(&scene.zones, THEATER, &first), Some(0));
    }
}

#[test]
fn a_lock_does_not_stop_power_brightness_or_color() {
    let patch = PatchZoneRequest {
        enabled: Some(false),
        brightness: Some(0.4),
        color: Some(None),
        ..PatchZoneRequest::default()
    };
    for scene in locked_and_not() {
        // What an undo puts back, so the change is a step like any other.
        let before = zone_patch_before(&scene.zones[2], 2, &patch);
        assert_eq!(before.enabled, Some(true));
        assert_eq!(before.brightness, Some(1.0));
        assert_eq!(before.color, Some(Some("#ff6ac1".to_owned())));
    }
}

#[test]
fn an_effect_goes_to_a_locked_zone_and_not_around_it() {
    for scene in locked_and_not() {
        let zones = surfaces_from_zones(&scene.zones);
        assert_eq!(
            apply_zone_id(target_zone(&zones, Some(THEATER))).as_deref(),
            Some(THEATER)
        );
    }
}
