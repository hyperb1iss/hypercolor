//! A zone brightness drag: what the slider shows while the scene catches
//! up, and the one step a drag hands Studio's history.

use hypercolor_ui::zones::brightness::{
    BrightnessDrag, BrightnessStep, DragNews, brightness_from_percent, brightness_percent,
    same_brightness,
};

const THEATER: &str = "theater";
const DESK: &str = "desk";

fn close(left: f32, right: f32) -> bool {
    (left - right).abs() < f32::EPSILON
}

/// One write of the drag going out and landing.
fn write(drag: &mut BrightnessDrag, value: f32) -> DragNews {
    drag.sent(THEATER, value);
    drag.answered(THEATER, true)
}

#[test]
fn percent_round_trips_and_clamps() {
    assert_eq!(brightness_percent(0.8), 80);
    assert_eq!(brightness_percent(0.004), 0);
    assert_eq!(brightness_percent(0.996), 100);
    assert_eq!(brightness_percent(1.7), 100);
    assert_eq!(brightness_percent(-0.2), 0);
    assert!(close(brightness_from_percent(35), 0.35));
    assert!(close(brightness_from_percent(250), 1.0));
    assert!(same_brightness(0.801, 0.799));
    assert!(!same_brightness(0.80, 0.81));
}

#[test]
fn a_drag_shows_its_own_value_ahead_of_the_scene() {
    let mut drag = BrightnessDrag::default();
    assert!(close(drag.shown(THEATER, 0.8), 0.8));

    drag.input(THEATER, 0.8, 0.6);
    drag.sent(THEATER, 0.6);
    assert!(drag.dragging());
    assert!(close(drag.shown(THEATER, 0.8), 0.6));
    // Another zone's slider still reads the scene.
    assert!(close(drag.shown(DESK, 0.3), 0.3));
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
    assert!(close(drag.shown(THEATER, 0.7), 0.5));

    // Resting before the trailing write has gone out still holds, and
    // names no step yet.
    assert_eq!(drag.rest(), DragNews::default());
    drag.reconcile(THEATER);
    assert!(close(drag.shown(THEATER, 0.7), 0.5));

    // The trailing write goes out and lands: the step comes out with it.
    drag.sent(THEATER, 0.5);
    drag.reconcile(THEATER);
    assert!(
        close(drag.shown(THEATER, 0.7), 0.5),
        "a write still out keeps the drag's value"
    );
    let news = drag.answered(THEATER, true);
    assert_eq!(
        news.step,
        Some(BrightnessStep {
            zone_id: THEATER.to_owned(),
            from: 0.8,
            to: 0.5,
        })
    );
    drag.reconcile(THEATER);
    // From here the scene's value is the one shown, including a change
    // made somewhere else.
    assert!(close(drag.shown(THEATER, 0.5), 0.5));
    assert!(close(drag.shown(THEATER, 0.9), 0.9));
}

#[test]
fn one_drag_comes_out_as_one_step_from_where_it_began() {
    let mut drag = BrightnessDrag::default();
    for value in [0.78, 0.74, 0.66, 0.6, 0.55, 0.52, 0.5] {
        drag.input(THEATER, 0.8, value);
        assert_eq!(write(&mut drag, value).step, None, "no step mid-drag");
    }
    assert_eq!(
        drag.rest().step,
        Some(BrightnessStep {
            zone_id: THEATER.to_owned(),
            from: 0.8,
            to: 0.5,
        })
    );
    // The drag is over: resting again names no second step.
    assert_eq!(drag.rest(), DragNews::default());
    assert_eq!(drag.rest(), DragNews::default());
    assert!(!drag.dragging());
}

#[test]
fn a_drag_that_ends_where_it_began_takes_no_step() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.6);
    write(&mut drag, 0.6);
    drag.input(THEATER, 0.8, 0.8);
    write(&mut drag, 0.8);
    assert_eq!(drag.rest().step, None);
    assert!(!drag.dragging());
}

#[test]
fn a_drag_right_after_another_begins_where_that_one_ended() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.5);
    write(&mut drag, 0.5);
    assert!(drag.rest().step.is_some());

    // The scene still says 0.8: its event for the first drag is not back.
    drag.input(THEATER, 0.8, 0.3);
    write(&mut drag, 0.3);
    let step = drag.rest().step.expect("the second drag moved the zone");
    assert!(close(step.from, 0.5));
    assert!(close(step.to, 0.3));
}

#[test]
fn moving_again_before_the_resting_write_lands_stays_one_step() {
    // The drag rests on 0.5 with its write still out, then moves on to
    // 0.4. A step for 0.5 taken now would pull the lights back from 0.4,
    // so the two make one step, from where the first began.
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.5);
    drag.sent(THEATER, 0.5);
    assert_eq!(drag.rest(), DragNews::default());
    drag.input(THEATER, 0.8, 0.4);
    assert_eq!(drag.answered(THEATER, true).step, None);
    drag.sent(THEATER, 0.4);
    assert_eq!(drag.rest(), DragNews::default());
    let step = drag
        .answered(THEATER, true)
        .step
        .expect("the drag moved the zone");
    assert!(close(step.from, 0.8));
    assert!(close(step.to, 0.4));
}

#[test]
fn a_refusal_while_the_thumb_is_held_gives_the_scene_back_and_no_step() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.4);
    drag.sent(THEATER, 0.4);
    // The refusal lands while the pointer still holds the thumb: it stays
    // under the pointer, and the refusal is news once.
    assert!(drag.answered(THEATER, false).refused);
    assert!(close(drag.shown(THEATER, 0.8), 0.4));
    drag.input(THEATER, 0.8, 0.35);
    drag.sent(THEATER, 0.35);
    assert!(!drag.answered(THEATER, false).refused, "said once per drag");

    // Letting go names no step and shows the scene again.
    assert_eq!(drag.rest().step, None);
    assert!(close(drag.shown(THEATER, 0.8), 0.8));
    assert!(!drag.dragging());

    // The next drag begins from the scene, not from the refused value.
    drag.input(THEATER, 0.8, 0.6);
    write(&mut drag, 0.6);
    let step = drag.rest().step.expect("the next drag moved the zone");
    assert!(close(step.from, 0.8));
}

#[test]
fn a_refusal_after_letting_go_gives_the_scene_back_and_no_step() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.4);
    drag.sent(THEATER, 0.4);
    assert_eq!(drag.rest(), DragNews::default());
    let news = drag.answered(THEATER, false);
    assert!(news.refused);
    assert_eq!(news.step, None);
    assert!(close(drag.shown(THEATER, 0.8), 0.8));
    assert!(!drag.dragging());
}

#[test]
fn a_slider_let_go_without_a_change_rests_on_what_it_shows() {
    // The menu holding the slider closed mid-drag: no change event came.
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.45);
    write(&mut drag, 0.45);
    let step = drag.rest().step.expect("the drag moved the zone");
    assert!(close(step.to, 0.45));
    assert!(!drag.dragging());
    assert_eq!(drag.rest(), DragNews::default(), "nothing left to rest");
}

#[test]
fn moving_to_another_zone_starts_clean() {
    let mut drag = BrightnessDrag::default();
    drag.input(THEATER, 0.8, 0.4);
    drag.sent(THEATER, 0.4);

    drag.input(DESK, 1.0, 0.9);
    // The theater's write answering late touches nothing of the desk's.
    assert_eq!(drag.answered(THEATER, true), DragNews::default());
    drag.sent(DESK, 0.9);
    drag.answered(DESK, true);
    let step = drag.rest().step.expect("the desk drag moved the desk");
    assert_eq!(step.zone_id, DESK);
    assert!(close(step.from, 1.0));
    assert!(close(drag.shown(THEATER, 0.8), 0.8));
}

#[test]
fn a_drag_never_rests_while_a_stepping_key_is_down() {
    use hypercolor_ui::zones::brightness::{RestGate, steps_slider};
    assert!(steps_slider("ArrowLeft") && steps_slider("PageDown") && steps_slider("Home"));
    assert!(!steps_slider("Enter") && !steps_slider("Tab") && !steps_slider("Shift"));

    // A pointer's one change starts the settle time, which then rests.
    let mut gate = RestGate::default();
    assert!(gate.change());
    assert!(gate.due());
    assert!(!gate.due(), "nothing waits twice");

    // Under a held key neither a change nor a ValueSlider's commit rests;
    // the release starts the settle time for what waited.
    assert!(!gate.hold_key(true));
    assert!(!gate.change());
    assert!(!gate.commit());
    assert!(!gate.due());
    assert!(gate.hold_key(false));
    assert!(gate.due());

    // A release with nothing waiting, as when an arrow moved the menu's
    // focus instead, starts nothing; a commit with no key down rests.
    assert!(!gate.hold_key(true));
    assert!(!gate.hold_key(false));
    assert!(gate.commit());
}
