//! Zone brightness drags: what a slider shows while the scene catches up,
//! the order writes reach the daemon in, and the one step a drag names.

use hypercolor_types::api::scene::SceneDocument;
use hypercolor_ui::api::Fence;
use hypercolor_ui::zones::brightness::{
    BrightnessDrags, BrightnessStep, BrightnessWrite, brightness_from_percent, brightness_percent,
    key_id, same_brightness, steps_slider,
};

const DESK: &str = "11111111-1111-4111-8111-111111111111";
const THEATER: &str = "22222222-2222-4222-8222-222222222222";
const EVENING: &str = "33333333-3333-4333-8333-333333333333";
/// A snapshot of Evening, so it holds the same zones.
const MOVIE: &str = "44444444-4444-4444-8444-444444444444";
const RUN: &str = "run-1";

/// The scene `id` as read at `revision`.
fn scene(id: &str, revision: u64, desk: f32, theater: f32) -> SceneDocument {
    let zone = |id: &str, brightness: f32| {
        serde_json::json!({ "id": id, "name": "Zone", "role": "custom", "enabled": true,
            "brightness": brightness, "members": [], "layers": [] })
    };
    serde_json::from_value(serde_json::json!({
        "id": id, "name": "Scene", "kind": "named", "is_default": false,
        "revision": revision, "run_epoch": RUN,
        "zones": [zone(DESK, desk), zone(THEATER, theater)],
    }))
    .expect("valid scene fixture")
}

fn at(revision: u64) -> Option<Fence> {
    Some(Fence {
        revision,
        run: RUN.to_owned(),
    })
}

/// The write that goes out now, which must be there.
fn send(drags: &mut BrightnessDrags, scene: &SceneDocument) -> BrightnessWrite {
    drags.next_write(Some(scene)).expect("a write is due")
}

fn step(scene: &SceneDocument, zone_id: &str, from: f32, to: f32) -> BrightnessStep {
    BrightnessStep {
        scene_id: scene.id,
        zone_id: zone_id.to_owned(),
        from,
        to,
    }
}

#[test]
fn percent_round_trips_and_clamps() {
    assert_eq!(brightness_percent(0.8), 80);
    assert_eq!(brightness_percent(0.004), 0);
    assert_eq!(brightness_percent(1.7), 100);
    assert_eq!(brightness_percent(-0.2), 0);
    assert!(same_brightness(brightness_from_percent(35), 0.35));
    assert!(same_brightness(brightness_from_percent(250), 1.0));
    assert!(same_brightness(0.801, 0.799));
    assert!(!same_brightness(0.80, 0.81));
}

#[test]
fn a_drag_has_one_write_out_and_the_newest_value_goes_next() {
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    drags.input(&read, THEATER, 0.7);
    let first = send(&mut drags, &read);
    assert_eq!(first.value, 0.7);

    // Two writes out at once could land in either order and leave the
    // lights on the older one, so these wait, and only the last is kept.
    drags.input(&read, THEATER, 0.6);
    drags.input(&read, THEATER, 0.4);
    assert_eq!(drags.next_write(Some(&read)), None);
    assert_eq!(drags.let_go(Some(THEATER)), []);

    assert_eq!(drags.answered(&first, at(2)), None, "0.4 is still to come");
    let last = send(&mut drags, &read);
    assert_eq!(last.value, 0.4);
    assert_eq!(
        drags.answered(&last, at(3)),
        Some(step(&read, THEATER, 0.8, 0.4))
    );
    assert_eq!(drags.next_write(Some(&read)), None);
}

#[test]
fn a_change_made_elsewhere_during_the_last_write_shows_when_the_drag_ends() {
    let mut drags = BrightnessDrags::default();
    let before = scene(EVENING, 1, 1.0, 0.8);
    drags.input(&before, THEATER, 0.4);
    let write = send(&mut drags, &before);
    drags.let_go(Some(THEATER));

    // Ours landed at 2 and another client's 0.9 at 3, and the read of 3 is
    // in before the answer to ours. No other read follows.
    let theirs = scene(EVENING, 3, 1.0, 0.9);
    assert_eq!(drags.shown(&theirs, THEATER), 0.4, "not known to be older");
    drags.answered(&write, at(2));
    assert_eq!(drags.shown(&theirs, THEATER), 0.9);
}

#[test]
fn a_read_taken_before_the_last_write_never_moves_the_thumb_back() {
    let mut drags = BrightnessDrags::default();
    let before = scene(EVENING, 1, 1.0, 0.8);
    drags.input(&before, THEATER, 0.7);
    let write = send(&mut drags, &before);
    drags.answered(&write, at(2));
    drags.input(&before, THEATER, 0.5);
    let write = send(&mut drags, &before);
    drags.let_go(Some(THEATER));
    drags.answered(&write, at(3));

    // A read of the scene between the two writes comes in last.
    assert_eq!(drags.shown(&scene(EVENING, 2, 1.0, 0.7), THEATER), 0.5);
    assert_eq!(drags.shown(&scene(EVENING, 3, 1.0, 0.5), THEATER), 0.5);
    assert_eq!(drags.shown(&scene(EVENING, 4, 1.0, 0.9), THEATER), 0.9);

    // Revisions of another daemon run say nothing about this one's.
    let mut restarted = scene(EVENING, 1, 1.0, 0.6);
    restarted.run_epoch = "run-2".to_owned();
    assert_eq!(drags.shown(&restarted, THEATER), 0.6);
}

#[test]
fn a_drag_on_another_zone_leaves_the_first_its_answer_and_its_step() {
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    drags.input(&read, THEATER, 0.4);
    let theater = send(&mut drags, &read);
    drags.let_go(Some(THEATER));

    // The desk does not wait for the theater.
    drags.input(&read, DESK, 0.9);
    let desk = send(&mut drags, &read);
    assert_eq!(drags.shown(&read, THEATER), 0.4);

    // Back on the theater before its answer: the same drag moves on, and
    // the answer is to its first write, not its second.
    drags.input(&read, THEATER, 0.3);
    drags.let_go(Some(THEATER));
    assert_eq!(drags.answered(&theater, at(2)), None);
    let theater = send(&mut drags, &read);
    assert_eq!(
        drags.answered(&theater, at(3)),
        Some(step(&read, THEATER, 0.8, 0.3))
    );

    assert_eq!(drags.answered(&desk, at(4)), None, "still held");
    assert_eq!(drags.let_go(Some(DESK)), [step(&read, DESK, 1.0, 0.9)]);
}

#[test]
fn a_drag_stays_in_the_scene_it_was_made_in() {
    let evening = scene(EVENING, 1, 1.0, 0.8);
    let movie = scene(MOVIE, 5, 1.0, 0.2);
    let mut drags = BrightnessDrags::default();
    drags.input(&evening, THEATER, 0.5);
    let old = send(&mut drags, &evening);
    drags.input(&evening, THEATER, 0.4);

    // The scene switches under the thumb. Its zone has the same id and its
    // own brightness, and a drag there begins from that.
    assert_eq!(drags.shown(&movie, THEATER), 0.2);
    drags.input(&movie, THEATER, 0.3);
    assert_eq!(
        drags.next_write(Some(&movie)),
        None,
        "one write out for a zone, whichever scene made it"
    );
    drags.let_go(Some(THEATER));
    assert_eq!(drags.answered(&old, at(6)), None, "0.4 never went out");

    // Evening's waiting 0.4 is not written into Movie.
    let new = send(&mut drags, &movie);
    assert_eq!((new.scene_id, new.value), (movie.id, 0.3));
    assert_eq!(drags.next_write(Some(&movie)), None);
    assert_eq!(
        drags.answered(&new, at(7)),
        Some(step(&movie, THEATER, 0.2, 0.3))
    );
}

#[test]
fn a_drag_goes_by_the_scene_its_own_zone_shows() {
    // Movie Night is on top, in the theater. The desk shows what `desk` says.
    let read = |revision, desk: &str| {
        let mut read = scene(MOVIE, revision, 0.9, 0.8);
        for (zone, shows) in read.zones.iter_mut().zip([desk, MOVIE]) {
            zone.scene = Some(
                serde_json::from_value(serde_json::json!({ "id": shows, "name": "Scene" }))
                    .expect("valid scene reference"),
            );
        }
        read
    };
    let evening = read(1, EVENING);
    let mut drags = BrightnessDrags::default();
    drags.input(&evening, DESK, 0.3);
    drags.let_go(Some(DESK));

    // Evening comes off the desk before its value went out. The scene on top
    // is the same, and the value is still not Default's.
    let mut default = read(2, "00000000-0000-0000-0000-000000000000");
    default.zones[0].brightness = 1.0;
    assert_eq!(drags.shown(&default, DESK), 1.0);
    assert_eq!(drags.next_write(Some(&default)), None);

    // A scene that goes on in the theater alone leaves the desk's drag be.
    drags.input(&evening, DESK, 0.3);
    let mut elsewhere = read(2, EVENING);
    elsewhere.id = default.zones[0].scene.as_ref().expect("a scene").id;
    assert_eq!(drags.shown(&elsewhere, DESK), 0.3);
    let write = send(&mut drags, &elsewhere);
    assert_eq!(write.scene_id.to_string(), EVENING);
}

#[test]
fn a_finished_drag_is_one_step_and_the_next_begins_where_it_ended() {
    // The scene stays at its first read throughout.
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    for (revision, value) in [(2, 0.7), (3, 0.6), (4, 0.5)] {
        drags.input(&read, THEATER, value);
        let write = send(&mut drags, &read);
        assert_eq!(drags.answered(&write, at(revision)), None, "still held");
    }
    assert_eq!(
        drags.let_go(Some(THEATER)),
        [step(&read, THEATER, 0.8, 0.5)]
    );
    assert_eq!(drags.let_go(Some(THEATER)), [], "named once");
    assert_eq!(drags.leave(), []);

    drags.input(&read, THEATER, 0.3);
    let write = send(&mut drags, &read);
    drags.let_go(Some(THEATER));
    assert_eq!(
        drags.answered(&write, at(5)),
        Some(step(&read, THEATER, 0.5, 0.3))
    );
}

#[test]
fn a_drag_that_ends_where_it_began_names_no_step() {
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    for (revision, value) in [(2, 0.6), (3, 0.8)] {
        drags.input(&read, THEATER, value);
        let write = send(&mut drags, &read);
        drags.answered(&write, at(revision));
    }
    assert_eq!(drags.let_go(Some(THEATER)), []);
}

#[test]
fn a_write_refused_under_the_thumb_ends_the_drag_with_no_step() {
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    drags.input(&read, THEATER, 0.4);
    let write = send(&mut drags, &read);
    assert_eq!(drags.answered(&write, None), None);
    // The thumb stays under the pointer, and nothing more goes out, so
    // nothing more can fail.
    drags.input(&read, THEATER, 0.35);
    assert_eq!(drags.shown(&read, THEATER), 0.35);
    assert_eq!(drags.next_write(Some(&read)), None);

    assert_eq!(drags.let_go(Some(THEATER)), []);
    assert_eq!(drags.shown(&read, THEATER), 0.8);

    // The next drag begins from the scene, and writes again.
    drags.input(&read, THEATER, 0.6);
    let write = send(&mut drags, &read);
    drags.let_go(Some(THEATER));
    assert_eq!(
        drags.answered(&write, at(2)),
        Some(step(&read, THEATER, 0.8, 0.6))
    );
}

#[test]
fn a_write_refused_after_letting_go_drops_what_waited_behind_it() {
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    drags.input(&read, THEATER, 0.4);
    let write = send(&mut drags, &read);
    drags.input(&read, THEATER, 0.3);
    drags.let_go(Some(THEATER));
    assert_eq!(drags.answered(&write, None), None);
    assert_eq!(drags.shown(&read, THEATER), 0.8);
    assert_eq!(drags.next_write(Some(&read)), None);
}

#[test]
fn a_slider_that_leaves_mid_drag_still_sends_its_last_value() {
    let read = scene(EVENING, 1, 1.0, 0.8);
    let mut drags = BrightnessDrags::default();
    drags.input(&read, THEATER, 0.5);
    let write = send(&mut drags, &read);
    drags.input(&read, THEATER, 0.45);
    assert_eq!(drags.leave(), []);
    drags.answered(&write, at(2));
    let write = send(&mut drags, &read);
    assert_eq!(
        drags.answered(&write, at(3)),
        Some(step(&read, THEATER, 0.8, 0.45))
    );
}

#[test]
fn only_the_stepping_key_or_a_lost_focus_ends_a_held_key() {
    assert!(steps_slider("ArrowLeft") && steps_slider("PageDown") && steps_slider("Home"));
    assert!(!steps_slider("Enter") && !steps_slider("Tab") && !steps_slider("Shift"));

    // Shift renames the numpad's arrows between the press and the release;
    // an on-screen keyboard may give no code, and its keys still differ.
    let id = |key: &str, code: &str| key_id(key.to_owned(), code.to_owned());
    assert_eq!(id("ArrowRight", "Numpad6"), id("6", "Numpad6"));
    assert_ne!(id("ArrowRight", ""), id("Shift", ""));

    let read = scene(EVENING, 1, 1.0, 0.8);
    let expected = [step(&read, THEATER, 0.8, 0.9)];
    // One Shift+ArrowRight press, its write landed and its change said.
    let pressed = || {
        let mut drags = BrightnessDrags::default();
        drags.key_down("Shift", "ShiftLeft".to_owned());
        drags.key_down("ArrowRight", "ArrowRight".to_owned());
        drags.input(&read, THEATER, 0.9);
        let write = send(&mut drags, &read);
        drags.answered(&write, at(2));
        assert_eq!(drags.let_go(Some(THEATER)), [], "the key is down");
        drags
    };

    let mut drags = pressed();
    assert_eq!(drags.key_up(Some("ShiftLeft"), Some(THEATER)), []);
    assert_eq!(drags.key_up(Some("ArrowLeft"), Some(THEATER)), []);
    assert_eq!(drags.key_up(Some("ArrowRight"), Some(THEATER)), expected);

    assert_eq!(
        pressed().key_up(None, Some(THEATER)),
        expected,
        "focus left"
    );

    // With no key down the slider's word is enough.
    let mut drags = pressed();
    drags.key_up(None, Some(THEATER));
    drags.input(&read, THEATER, 0.7);
    let write = send(&mut drags, &read);
    drags.answered(&write, at(3));
    assert_eq!(
        drags.let_go(Some(THEATER)),
        [step(&read, THEATER, 0.9, 0.7)]
    );
}

/// One held arrow key, millisecond by millisecond: the press, the half
/// second before a key repeats, 23 repeats 33 ms apart, and the release.
/// `said_after` is how long the slider waits before it says it was let go:
/// nothing in the sidebar, 140 ms in the zone menu's `ValueSlider`. Writes
/// go as the controller sends them, the answers taking a while that varies.
/// Returns the steps named, and each value with when it was sent.
fn hold_an_arrow_key(said_after: u64) -> (Vec<BrightnessStep>, Vec<(u64, f32)>) {
    const PACE: u64 = 50;
    const REPEATS: std::ops::Range<u64> = 500..1_259;
    let read = scene(EVENING, 1, 1.0, 1.0);
    let mut drags = BrightnessDrags::default();
    let mut steps = Vec::new();
    let mut sent = Vec::new();
    let mut out: Option<(u64, BrightnessWrite)> = None;
    let mut says_at = None;
    let mut presses = 0_u8;
    for now in 0..3_000_u64 {
        if let Some((_, write)) = out.take_if(|(answer, _)| *answer == now) {
            steps.extend(drags.answered(&write, at(now + 2)));
        }
        if now == 0 || (REPEATS.contains(&now) && (now - REPEATS.start).is_multiple_of(33)) {
            drags.key_down("ArrowLeft", "ArrowLeft".to_owned());
            presses += 1;
            drags.input(&read, THEATER, 1.0 - f32::from(presses) / 100.0);
            says_at = Some(now + said_after);
        }
        if says_at == Some(now) {
            steps.extend(drags.let_go(Some(THEATER)));
        }
        if now == REPEATS.end {
            steps.extend(drags.key_up(Some("ArrowLeft"), Some(THEATER)));
        }
        while let Some(write) = drags.next_write(Some(&read)) {
            assert_eq!(out, None, "two writes out at once");
            let latency = [12, 90, 30, 160][sent.len() % 4];
            sent.push((now, write.value));
            out = Some((now + latency.max(PACE), write));
        }
    }
    assert_eq!(presses, 24);
    (steps, sent)
}

#[test]
fn a_held_arrow_key_is_one_step_on_either_slider() {
    for said_after in [0, 140] {
        let (steps, sent) = hold_an_arrow_key(said_after);
        let [step] = steps.as_slice() else {
            panic!("expected one step after {said_after} ms, found {steps:?}");
        };
        assert_eq!(
            (brightness_percent(step.from), brightness_percent(step.to)),
            (100, 76)
        );
        assert!(
            sent.windows(2)
                .all(|pair| pair[1].1 < pair[0].1 && pair[1].0 >= pair[0].0 + 50),
            "in order, and 50 ms apart: {sent:?}"
        );
        assert_eq!(sent.last().map(|(_, value)| *value), Some(step.to));
    }
}
