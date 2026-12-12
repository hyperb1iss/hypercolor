//! Contract tests for the Studio zone tab strip rules.

use hypercolor_types::api::scene::{ZoneMember, ZoneMemberId};
use hypercolor_types::device::DeviceId;
use hypercolor_types::scene::{DisplayFaceTarget, ZoneId, ZoneRole};

use hypercolor_ui::api::{ApiError, SceneSummary, ZoneResource};
use hypercolor_ui::pages::studio::tab_model::{
    DeleteBlock, ReorderTarget, ask_again, deletable, delete_prompt, describe_zone_failure,
    drag_target, drop_slot, fit_tab_count, full_zone_index, next_zone_name, nudge_target,
    screen_labels, split_overflow, zone_delete_prompt, zone_device_count, zone_move_index,
};

fn zone(name: &str, role: ZoneRole, devices: &[&str]) -> ZoneResource {
    ZoneResource {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: name.to_owned(),
        description: None,
        role,
        enabled: true,
        brightness: 1.0,
        color: None,
        display_target: None,
        members: devices
            .iter()
            .enumerate()
            .map(|(index, device)| ZoneMember {
                id: ZoneMemberId(format!("{name}-{index}")),
                device_id: (*device).to_owned(),
                segment: None,
                name: format!("{device} output"),
            })
            .collect(),
        layout: None,
        layers: Vec::new(),
        view_of: None,
        scene: None,
    }
}

fn screen(name: &str, device: DeviceId) -> ZoneResource {
    let mut zone = zone(name, ZoneRole::Display, &[]);
    zone.display_target = Some(DisplayFaceTarget::new(device));
    zone
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn the_primary_and_the_last_zone_cannot_be_deleted() {
    let main = zone("Main", ZoneRole::Primary, &["a"]);
    let keyboard = zone("Keyboard", ZoneRole::Custom, &["k"]);
    let lcd = screen("LCD", DeviceId::new());
    let zones = vec![main.clone(), lcd.clone(), keyboard.clone()];
    assert_eq!(
        deletable(&zones, &main.id.to_string()),
        Err(DeleteBlock::Primary)
    );
    assert_eq!(deletable(&zones, &keyboard.id.to_string()), Ok(()));
    // A Screen is not a zone tab, so it has nothing to delete here.
    assert_eq!(
        deletable(&zones, &lcd.id.to_string()),
        Err(DeleteBlock::Missing)
    );

    let only = zone("Solo", ZoneRole::Custom, &[]);
    let lonely = vec![only.clone(), lcd];
    assert_eq!(
        deletable(&lonely, &only.id.to_string()),
        Err(DeleteBlock::LastZone)
    );
    assert!(!DeleteBlock::Primary.reason().is_empty());
}

#[test]
fn deleting_asks_whenever_something_goes_with_the_zone() {
    let keyboard = zone("Keyboard", ZoneRole::Custom, &["k", "k", "m"]);
    assert_eq!(zone_device_count(&keyboard), 2);
    assert_eq!(delete_prompt("Keyboard", 0, 0), None, "nothing is lost");
    assert_eq!(
        delete_prompt("Keyboard", 1, 0).map(|prompt| prompt.title),
        Some("Delete \u{2018}Keyboard\u{2019}?".to_owned())
    );
    let detail = |devices, scenes| {
        delete_prompt("Keyboard", devices, scenes)
            .expect("asks first")
            .detail
    };
    assert_eq!(detail(1, 0), "1 device becomes unassigned.");
    assert_eq!(detail(2, 0), "2 devices become unassigned.");
    // Undo brings back what the zone shows, not what saved scenes held.
    assert_eq!(detail(0, 1), "1 saved scene loses what it shows here.");
    assert_eq!(
        detail(1, 3),
        "1 device becomes unassigned. 3 saved scenes lose what they show here."
    );
}

#[test]
fn a_scene_saved_while_the_question_is_open_is_asked_about() {
    let main = zone("Main", ZoneRole::Primary, &["a"]);
    let shelf = zone("Shelf", ZoneRole::Custom, &[]);
    let saved = |covers: &[&ZoneResource]| -> SceneSummary {
        serde_json::from_value(serde_json::json!({
            "id": "44444444-4444-4444-8444-444444444444", "name": "Evening",
            "covers": covers.iter().map(|zone| zone.id).collect::<Vec<_>>(),
        }))
        .expect("valid scene summary")
    };
    let zones = [main.clone(), shelf.clone()];
    let prompt =
        |scenes: &[SceneSummary]| zone_delete_prompt(&zones, scenes, &shelf.id.to_string());

    // Nothing was lost when Delete was pressed, so nothing was asked.
    assert_eq!(prompt(&[saved(&[&main])]), None);
    let one = prompt(&[saved(&[&main, &shelf])]);
    assert!(one.is_some());
    assert_eq!(ask_again(None, one.clone()), one, "one was saved since");
    assert_eq!(ask_again(one.as_ref(), one.clone()), None, "as agreed");
    let two = prompt(&[saved(&[&shelf]), saved(&[&main, &shelf])]);
    assert_eq!(ask_again(one.as_ref(), two.clone()), two);
    assert_eq!(
        ask_again(one.as_ref(), None),
        None,
        "less is lost, not more"
    );
}

#[test]
fn nudging_moves_one_tab_and_stops_at_the_edges() {
    let led = ids(&["main", "roli", "push"]);
    assert_eq!(nudge_target(&led, "main", -1), None);
    assert_eq!(nudge_target(&led, "push", 1), None);
    assert_eq!(
        nudge_target(&led, "push", -1),
        Some(ReorderTarget::Before("roli".to_owned()))
    );
    assert_eq!(
        nudge_target(&led, "main", 1),
        Some(ReorderTarget::Before("push".to_owned()))
    );
    assert_eq!(
        nudge_target(&led, "roli", 1),
        Some(ReorderTarget::AfterLast)
    );
    assert_eq!(nudge_target(&led, "missing", 1), None);
}

#[test]
fn reorder_indices_address_the_full_zone_list_with_screens_between_tabs() {
    // The live rig's shape: the primary zone, five Screens, then two
    // custom zones.
    let order = [
        ("main", true),
        ("lcd1", false),
        ("lcd2", false),
        ("lcd3", false),
        ("lcd4", false),
        ("lcd5", false),
        ("roli", true),
        ("push", true),
    ];
    // Push 2 one tab left lands before ROLI, past every Screen.
    assert_eq!(
        full_zone_index(&order, "push", &ReorderTarget::Before("roli".into())),
        Some(6)
    );
    // ROLI to the front lands at index 0.
    assert_eq!(
        full_zone_index(&order, "roli", &ReorderTarget::Before("main".into())),
        Some(0)
    );
    // Main to the end lands after the last LED zone in the list without it.
    assert_eq!(
        full_zone_index(&order, "main", &ReorderTarget::AfterLast),
        Some(7)
    );
    // Moves that change nothing send nothing.
    assert_eq!(
        full_zone_index(&order, "push", &ReorderTarget::AfterLast),
        None
    );
    assert_eq!(
        full_zone_index(&order, "roli", &ReorderTarget::Before("push".into())),
        None
    );
    assert_eq!(
        full_zone_index(&order, "ghost", &ReorderTarget::AfterLast),
        None
    );
}

#[test]
fn trailing_screens_stay_behind_a_zone_moved_to_the_end() {
    let order = [("main", true), ("keys", true), ("lcd", false)];
    assert_eq!(
        full_zone_index(&order, "main", &ReorderTarget::AfterLast),
        Some(1)
    );
}

#[test]
fn zone_move_index_reads_roles_from_zone_resources() {
    let main = zone("Main", ZoneRole::Primary, &[]);
    let lcd = screen("LCD", DeviceId::new());
    let roli = zone("ROLI", ZoneRole::Custom, &[]);
    let zones = vec![main.clone(), lcd, roli.clone()];
    assert_eq!(
        zone_move_index(
            &zones,
            &roli.id.to_string(),
            &ReorderTarget::Before(main.id.to_string())
        ),
        Some(0)
    );
}

#[test]
fn a_drag_drops_before_the_tab_it_lands_ahead_of() {
    let led = ids(&["a", "b", "c", "d", "e"]);
    let visible = ids(&["a", "b", "c"]);
    assert_eq!(drop_slot(5.0, &[10.0, 30.0]), 0);
    assert_eq!(drop_slot(20.0, &[10.0, 30.0]), 1);
    assert_eq!(drop_slot(40.0, &[10.0, 30.0]), 2);
    assert_eq!(
        drag_target(&visible, "c", 0, &led),
        Some(ReorderTarget::Before("a".to_owned()))
    );
    // Past the last visible tab, ahead of the tabs folded into overflow.
    assert_eq!(
        drag_target(&visible, "a", 2, &led),
        Some(ReorderTarget::Before("d".to_owned()))
    );
    let everything = ids(&["a", "b", "c"]);
    assert_eq!(
        drag_target(&everything, "a", 2, &everything),
        Some(ReorderTarget::AfterLast)
    );
    assert_eq!(drag_target(&ids(&["a"]), "a", 0, &ids(&["a"])), None);
}

#[test]
fn tabs_shrink_before_any_overflow() {
    // Five 88px tabs with 4px gaps need 456px.
    assert_eq!(fit_tab_count(456.0, 5, 88.0, 4.0, 84.0), 5);
    assert_eq!(fit_tab_count(10_000.0, 5, 88.0, 4.0, 84.0), 5);
    // One pixel short: the tail folds behind an 84px "more" button.
    assert_eq!(fit_tab_count(455.0, 5, 88.0, 4.0, 84.0), 4);
    assert_eq!(fit_tab_count(300.0, 5, 88.0, 4.0, 84.0), 2);
    // Never fewer than one tab, so the active tab always shows.
    assert_eq!(fit_tab_count(40.0, 5, 88.0, 4.0, 84.0), 1);
    assert_eq!(fit_tab_count(40.0, 0, 88.0, 4.0, 84.0), 0);
    assert_eq!(fit_tab_count(40.0, 1, 88.0, 4.0, 84.0), 1);
}

#[test]
fn the_active_tab_always_renders_when_the_tail_overflows() {
    assert_eq!(split_overflow(3, Some(2), 5), (vec![0, 1, 2], vec![]));
    assert_eq!(split_overflow(5, Some(1), 3), (vec![0, 1, 2], vec![3, 4]));
    assert_eq!(split_overflow(5, Some(4), 3), (vec![0, 1, 4], vec![2, 3]));
    assert_eq!(split_overflow(5, None, 2), (vec![0, 1], vec![2, 3, 4]));
    assert_eq!(split_overflow(5, Some(3), 1), (vec![3], vec![0, 1, 2, 4]));
}

#[test]
fn new_zones_take_the_first_free_default_name() {
    assert_eq!(next_zone_name(&["Main"]), "New zone");
    assert_eq!(next_zone_name(&["Main", "new zone"]), "New zone 2");
    assert_eq!(
        next_zone_name(&["New zone", "New zone 2", "New zone 4"]),
        "New zone 3"
    );
}

#[test]
fn repeated_screen_names_take_ordinals() {
    let names = |names: &[&str]| {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        screen_labels(&names(&[
            "Ableton Push 2",
            "TL LCD",
            "Pump LCD",
            "TL LCD",
            " TL LCD "
        ])),
        vec![
            "Ableton Push 2",
            "TL LCD 1",
            "Pump LCD",
            "TL LCD 2",
            "TL LCD 3"
        ]
    );
}

#[test]
fn zone_write_failures_read_as_words() {
    let http = |status: u16, message: &str| ApiError::Http {
        status,
        code: None,
        message: Some(message.to_owned()),
        details: None,
    };
    let old_daemon = http(
        422,
        "Failed to deserialize the JSON body into the target type: index: unknown field \
         `index`, expected one of `name`, `enabled`, `brightness`, `color`",
    );
    assert_eq!(
        describe_zone_failure("Couldn't reorder zones", &old_daemon),
        "This installation can't reorder zones yet. Update Hypercolor to reorder."
    );
    assert_eq!(
        describe_zone_failure(
            "Zone update failed",
            &http(
                422,
                "Failed to deserialize the JSON body into the target type: name: bad"
            )
        ),
        "Zone update failed: Hypercolor didn't accept the request"
    );
    assert_eq!(
        describe_zone_failure("Couldn't reorder zones", &http(404, "Zone not found.")),
        "Couldn't reorder zones: Zone not found"
    );
    assert_eq!(
        describe_zone_failure("Zone update failed", &ApiError::http(503, None)),
        "Zone update failed (HTTP 503)"
    );
    assert_eq!(
        describe_zone_failure("Zone update failed", &ApiError::Network("reset".into())),
        "Zone update failed: Hypercolor could not be reached"
    );
}

#[test]
fn the_menu_slider_keeps_its_own_keys_and_leaves_the_menu_its_arrows() {
    use hypercolor_ui::pages::studio::tab_model::menu_slider_keeps_key;
    // Left and Right step the slider; the page keys take bigger steps.
    for key in ["ArrowLeft", "ArrowRight", "PageUp", "PageDown"] {
        assert!(menu_slider_keeps_key(key, false, false), "{key}");
    }
    // Up, Down, Home, and End move between menu items, and Escape and Tab
    // close the menu, as they do on every other item.
    for key in ["ArrowUp", "ArrowDown", "Home", "End", "Escape", "Tab"] {
        assert!(!menu_slider_keeps_key(key, false, false), "{key}");
    }
    // Shift with Up or Down is the slider's ten-step jump.
    assert!(menu_slider_keeps_key("ArrowUp", true, false));
    assert!(menu_slider_keeps_key("ArrowDown", true, false));
    // The typed value field keeps everything but Tab.
    for key in ["ArrowUp", "Home", "Enter", "Escape", "a"] {
        assert!(menu_slider_keeps_key(key, false, true), "{key}");
    }
    assert!(!menu_slider_keeps_key("Tab", false, true));
}

#[test]
fn the_zone_menu_offers_brightness_only_once_a_second_led_zone_exists() {
    use hypercolor_ui::pages::studio::tab_model::zone_menu_offers_brightness;
    // One LED zone and its screens: the zone's brightness is the global
    // one, so the menu keeps to Rename, Color, Power, Move, and Delete.
    let lone = vec![
        zone("Main", ZoneRole::Primary, &["usb:hub"]),
        screen("LCD", DeviceId::new()),
        screen("LCD", DeviceId::new()),
    ];
    assert!(!zone_menu_offers_brightness(&lone));
    assert!(!zone_menu_offers_brightness(&[]));

    let mut two = lone;
    two.push(zone("Theater", ZoneRole::Custom, &["wled:theater"]));
    assert!(zone_menu_offers_brightness(&two));
}
