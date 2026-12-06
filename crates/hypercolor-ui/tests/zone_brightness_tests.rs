//! A zone brightness drag: what the slider shows while the scene catches
//! up, and the one step a drag hands Studio's history.

use hypercolor_ui::zones::brightness::{
    BrightnessDrag, BrightnessStep, brightness_from_percent, brightness_percent, same_brightness,
};

const THEATER: &str = "theater";
const DESK: &str = "desk";

#[test]
fn percent_round_trips_and_clamps() {
    assert_eq!(brightness_percent(0.8), 80);
    assert_eq!(brightness_percent(0.004), 0);
    assert_eq!(brightness_percent(0.996), 100);
    assert_eq!(brightness_percent(1.7), 100);
    assert_eq!(brightness_percent(-0.2), 0);
    assert!((brightness_from_percent(35) - 0.35).abs() < f32::EPSILON);
    assert!((brightness_from_percent(250) - 1.0).abs() < f32::EPSILON);
    assert!(same_brightness(0.801, 0.799));
    assert!(!same_brightness(0.80, 0.81));
}

#[test]
fn a_drag_shows_its_own_value_ahead_of_the_scene() {
    let mut drag = BrightnessDrag::default();
    assert!((drag.shown(THEATER, 0.8) - 0.8).abs() < f32::EPSILON);

    drag.input(THEATER, 0.8, 0.6);
    drag.sent(THEATER, 0.6);
    assert!(drag.dragging());
    assert!((drag.shown(THEATER, 0.8) - 0.6).abs() < f32::EPSILON);
    // Another zone's slider still reads the scene.
    assert!((drag.shown(DESK, 0.3) - 0.3).abs() < f32::EPSILON);
}

#[test]
fn a_scene_read_between_writes_never_pulls_the_thumb_back() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.7);
    drag.sent(THEATER, 0.7);
    drag.input(THEATER, 0.8, 0.5);
    drag.answered(THEATER, true);
    // The event for the first write brings 0.7 while the drag holds 0.5.
    drag.reconcile(THEATER);
    assert!((drag.shown(THEATER, 0.7) - 0.5).abs() < f32::EPSILON);

    // Resting before the trailing write has gone out still holds.
    drag.settle(0.5);
    drag.reconcile(THEATER);
    assert!((drag.shown(THEATER, 0.7) - 0.5).abs() < f32::EPSILON);

    // The trailing write goes out and lands; its event reconciles.
    drag.sent(THEATER, 0.5);
    drag.reconcile(THEATER);
    assert!(
        (drag.shown(THEATER, 0.7) - 0.5).abs() < f32::EPSILON,
        "a write still out keeps the drag's value"
    );
    drag.answered(THEATER, true);
    drag.reconcile(THEATER);
    // From here the scene's value is the one shown, including a change
    // made somewhere else.
    assert!((drag.shown(THEATER, 0.5) - 0.5).abs() < f32::EPSILON);
    assert!((drag.shown(THEATER, 0.9) - 0.9).abs() < f32::EPSILON);
}

#[test]
fn one_drag_settles_into_one_step_from_where_it_began() {
    let mut drag = BrightnessDrag::default();
    for value in [0.78, 0.74, 0.66, 0.6, 0.55, 0.52, 0.5] {
        drag.input(THEATER, 0.8, value);
        drag.sent(THEATER, value);
    }
    assert_eq!(
        drag.settle(0.5),
        Some(BrightnessStep {
            zone_id: THEATER.to_owned(),
            from: 0.8,
            to: 0.5,
        })
    );
    // The drag is over: resting again names no second step.
    assert_eq!(drag.settle(0.5), None);
    assert!(!drag.dragging());
}

#[test]
fn a_drag_that_ends_where_it_began_takes_no_step() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.6);
    drag.input(THEATER, 0.8, 0.8);
    assert_eq!(drag.settle(0.8), None);
}

#[test]
fn a_drag_right_after_another_begins_where_that_one_ended() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.5);
    drag.sent(THEATER, 0.5);
    assert!(drag.settle(0.5).is_some());

    // The scene still says 0.8: its event for the first drag is not back.
    drag.input(THEATER, 0.8, 0.3);
    let step = drag.settle(0.3).expect("the second drag moved the zone");
    assert!((step.from - 0.5).abs() < f32::EPSILON);
    assert!((step.to - 0.3).abs() < f32::EPSILON);
}

#[test]
fn a_failed_write_gives_the_scene_value_back_once_the_drag_is_over() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.4);
    drag.sent(THEATER, 0.4);
    drag.answered(THEATER, false);
    // Mid-drag the thumb stays under the pointer.
    assert!((drag.shown(THEATER, 0.8) - 0.4).abs() < f32::EPSILON);

    drag.settle(0.4);
    drag.sent(THEATER, 0.4);
    drag.answered(THEATER, false);
    assert!((drag.shown(THEATER, 0.8) - 0.8).abs() < f32::EPSILON);
}

#[test]
fn moving_to_another_zone_starts_clean() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.4);
    drag.sent(THEATER, 0.4);

    drag.input(DESK, 1.0, 0.9);
    // The theater's write answering late touches nothing of the desk's.
    drag.answered(THEATER, true);
    let step = drag.settle(0.9).expect("the desk drag moved the desk");
    assert_eq!(step.zone_id, DESK);
    assert!((step.from - 1.0).abs() < f32::EPSILON);
    assert!((drag.shown(THEATER, 0.8) - 0.8).abs() < f32::EPSILON);
}
