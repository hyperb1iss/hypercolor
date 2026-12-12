//! Per-zone power and brightness: the brightness step grid, which zone the
//! brightness keys act on, the coalescing write queue, the help overlay,
//! and how the Now Playing rows and the status bar show it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hypercolor_tui::action::Action;
use hypercolor_tui::app::{help_bindings, zone_key_action};
use hypercolor_tui::chrome::StatusBar;
use hypercolor_tui::component::Component;
use hypercolor_tui::screen::ScreenId;
use hypercolor_tui::state::{
    AppState, DaemonState, EffectSummary, SceneDocument, SceneFence, ZoneResource,
    scene_has_multiple_led_zones, step_zone_brightness,
};
use hypercolor_tui::views::DashboardView;
use hypercolor_tui::zone_brightness::{KEY_RELEASE_GAP, Settled, ZoneBrightnessQueue};
use hypercolor_types::api::effects::EffectSourceKind;
use hypercolor_types::effect::EffectCategory;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::json;

const SCENE_ID: &str = "0198c5b6-3333-7000-8000-000000000001";
const DESK: &str = "0198c5b6-3333-7000-8000-00000000000a";
const THEATER: &str = "0198c5b6-3333-7000-8000-00000000000b";
const SCREEN: &str = "0198c5b6-3333-7000-8000-00000000000c";
const LAYER: &str = "0198c5b6-3333-7000-8000-0000000000aa";
const BUBBLES: &str = "0198c5b6-3333-7000-8000-0000000000e1";
const RUN_EPOCH: &str = "0198c5b6-3333-7000-8000-0000000000ff";
const WINDOW: Duration = Duration::from_millis(100);

// ── Fixtures ─────────────────────────────────────────────────────

fn zone(id: &str, name: &str, role: &str, enabled: bool, brightness: f32) -> ZoneResource {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "role": role,
        "enabled": enabled,
        "brightness": brightness,
        "members": [],
        "layers": [{
            "id": LAYER,
            "source": {"type": "effect", "effect_id": BUBBLES, "controls": {}},
            "blend": "replace",
            "opacity": 1.0
        }]
    }))
    .expect("zone fixture should decode")
}

fn scene(zones: Vec<ZoneResource>) -> Arc<SceneDocument> {
    Arc::new(
        serde_json::from_value(json!({
            "id": SCENE_ID,
            "name": "Home",
            "kind": "named",
            "is_default": false,
            "revision": 41,
            "run_epoch": RUN_EPOCH,
            "zones": zones
        }))
        .expect("scene fixture should decode"),
    )
}

/// The owner's rig: a desk, a theater, and one screen's zone.
fn two_led_zones() -> Arc<SceneDocument> {
    scene(vec![
        zone(DESK, "Default zone", "primary", true, 0.7333),
        zone(THEATER, "Theater", "custom", false, 0.6),
        zone(SCREEN, "LCD", "display", true, 1.0),
    ])
}

/// One LED zone beside a screen's zone: today's look must hold.
fn one_led_zone() -> Arc<SceneDocument> {
    scene(vec![
        zone(DESK, "Default zone", "primary", true, 0.7333),
        zone(SCREEN, "LCD", "display", true, 1.0),
    ])
}

fn state_with(scene: Arc<SceneDocument>, focused: Option<&str>) -> AppState {
    AppState {
        active_scene: Some(scene),
        focused_zone: focused.map(ToOwned::to_owned),
        effects: vec![bubbles()],
        ..AppState::default()
    }
}

fn bubbles() -> EffectSummary {
    EffectSummary {
        id: BUBBLES.to_owned(),
        name: "Bubble Garden".to_owned(),
        description: String::new(),
        author: String::new(),
        category: EffectCategory::Ambient,
        source: EffectSourceKind::Native,
        audio_reactive: false,
        tags: Vec::new(),
        controls: Vec::new(),
        presets: Vec::new(),
    }
}

fn daemon() -> DaemonState {
    DaemonState {
        running: true,
        brightness: 35,
        fps_target: 60.0,
        fps_actual: 60.0,
        device_count: 3,
        total_leds: 82,
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn dashboard(scene: Arc<SceneDocument>, focused: Option<&str>) -> DashboardView {
    let mut view = DashboardView::new();
    for action in [
        Action::EffectsUpdated(Arc::new(vec![bubbles()])),
        Action::DaemonStateUpdated(Box::new(daemon())),
        Action::ActiveSceneUpdated(scene),
        Action::ZoneFocusChanged(focused.map(ToOwned::to_owned)),
    ] {
        view.update(&action)
            .expect("dashboard should take the update");
    }
    view
}

fn lines(buffer: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.y + area.height)
        .map(|y| {
            (area.x..area.x + area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// The Now Playing panel's content column, rendered at 160x40.
fn now_playing(view: &DashboardView) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(160, 40)).expect("terminal");
    terminal
        .draw(|frame| view.render(frame, Rect::new(0, 0, 160, 40)))
        .expect("dashboard should render");
    // Inside the panel border plus its two-cell padding.
    let panel = lines(terminal.backend().buffer(), Rect::new(3, 1, 58, 11));
    panel
        .into_iter()
        .map(|line| line.trim_end_matches('\u{2502}').trim_end().to_owned())
        .collect()
}

fn status_line(state: &AppState) -> String {
    let mut terminal = Terminal::new(TestBackend::new(160, 1)).expect("terminal");
    terminal
        .draw(|frame| {
            StatusBar.render(
                frame,
                Rect::new(0, 0, 160, 1),
                state,
                ScreenId::Dashboard,
                &[ScreenId::Dashboard],
            );
        })
        .expect("status bar should render");
    lines(terminal.backend().buffer(), Rect::new(0, 0, 160, 1)).remove(0)
}

// ── The step grid ────────────────────────────────────────────────

#[test]
fn brightness_steps_land_on_the_five_percent_grid() {
    let step = |current: f32, up: bool| (step_zone_brightness(current, up) * 100.0).round();

    assert_eq!(step(0.7333, true), 75.0);
    assert_eq!(step(0.7333, false), 70.0);
    assert_eq!(step(0.75, true), 80.0);
    assert_eq!(step(0.75, false), 70.0);
    assert_eq!(step(0.03, false), 0.0);
    assert_eq!(step(0.0, false), 0.0);
    assert_eq!(step(0.98, true), 100.0);
    assert_eq!(step(1.0, true), 100.0);
}

// ── Which zone the keys act on ───────────────────────────────────

#[test]
fn zone_brightness_keys_need_two_led_zones_and_an_led_target() {
    assert!(scene_has_multiple_led_zones(&two_led_zones()));
    assert!(!scene_has_multiple_led_zones(&one_led_zone()));

    let default_target = state_with(two_led_zones(), None);
    assert_eq!(
        default_target
            .zone_brightness_target()
            .map(|zone| zone.name.as_str()),
        Some("Default zone")
    );

    let theater = state_with(two_led_zones(), Some(THEATER));
    assert_eq!(
        theater
            .zone_brightness_target()
            .map(|zone| zone.name.as_str()),
        Some("Theater")
    );

    let screen = state_with(two_led_zones(), Some(SCREEN));
    assert!(screen.zone_brightness_target().is_none());

    let single = state_with(one_led_zone(), None);
    assert!(single.zone_brightness_target().is_none());
}

#[test]
fn a_brightness_write_adopts_its_revision_only_when_it_was_the_only_commit() {
    let mut state = state_with(two_led_zones(), None);

    assert!(state.adopt_own_commit(&SceneFence::new(RUN_EPOCH, 42)));
    assert_eq!(
        state.active_scene.as_ref().map(|scene| scene.revision),
        Some(42)
    );

    // Another writer committed in between: only a refetch may claim 44.
    assert!(!state.adopt_own_commit(&SceneFence::new(RUN_EPOCH, 44)));
    // A fence from another daemon run never matches.
    assert!(!state.adopt_own_commit(&SceneFence::new("0198c5b6-3333-7000-8000-0000000000fe", 43)));
    assert_eq!(
        state.active_scene.as_ref().map(|scene| scene.revision),
        Some(42)
    );
}

// ── Coalescing ───────────────────────────────────────────────────

#[test]
fn held_key_repeats_coalesce_into_one_write_per_window() {
    let mut queue = ZoneBrightnessQueue::default();
    let start = Instant::now();

    // Three repeats inside one render tick: one write, the newest value.
    queue.request(DESK, 0.70, 0.75);
    queue.request(DESK, 0.75, 0.80);
    queue.request(DESK, 0.80, 0.85);
    assert_eq!(queue.take_due(start, WINDOW), vec![(DESK.to_owned(), 0.85)]);

    // More repeats while it is on the wire wait for it.
    queue.request(DESK, 0.85, 0.90);
    queue.request(DESK, 0.90, 0.95);
    assert!(
        queue
            .take_due(start + Duration::from_millis(30), WINDOW)
            .is_empty()
    );
    assert_eq!(queue.pending(DESK), Some(0.95));

    // It came back fast, but the window still holds the next write.
    assert_eq!(queue.settle(DESK, true, 41), Settled::Written);
    assert!(
        queue
            .take_due(start + Duration::from_millis(40), WINDOW)
            .is_empty()
    );

    assert_eq!(
        queue.take_due(start + WINDOW, WINDOW),
        vec![(DESK.to_owned(), 0.95)]
    );
    queue.settle(DESK, true, 42);
    assert!(queue.is_idle());
    assert!(queue.take_due(start + WINDOW * 3, WINDOW).is_empty());
}

#[test]
fn zones_write_independently_and_a_failure_drops_the_waiting_value() {
    let mut queue = ZoneBrightnessQueue::default();
    let start = Instant::now();

    queue.request(DESK, 0.45, 0.5);
    queue.request(THEATER, 0.3, 0.25);
    let mut due = queue.take_due(start, WINDOW);
    due.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        due,
        vec![(DESK.to_owned(), 0.5), (THEATER.to_owned(), 0.25)]
    );

    queue.request(DESK, 0.5, 0.55);
    assert_eq!(
        queue.settle(DESK, false, 41),
        Settled::Refused {
            revert_to: Some(0.45),
            report: true,
        }
    );
    assert_eq!(queue.pending(DESK), None);
    assert!(queue.take_due(start + WINDOW, WINDOW).is_empty());
    assert_eq!(queue.pending(THEATER), Some(0.25));
}

#[test]
fn a_refetch_keeps_values_still_being_written() {
    let mut queue = ZoneBrightnessQueue::default();
    let daemon_scene = two_led_zones();

    let untouched = queue.land(&daemon_scene);
    assert!(Arc::ptr_eq(&untouched, &daemon_scene));

    queue.request(THEATER, 0.6, 0.9);
    let overlaid = queue.land(&daemon_scene);
    let theater = overlaid
        .zones
        .iter()
        .find(|zone| zone.name == "Theater")
        .expect("theater zone");
    assert!((theater.brightness - 0.9).abs() < f32::EPSILON);
    assert!((daemon_scene.zones[1].brightness - 0.6).abs() < f32::EPSILON);
}

// ── Keys and help ────────────────────────────────────────────────

#[test]
fn a_refused_write_reverts_reports_once_and_stops_the_held_key() {
    let mut queue = ZoneBrightnessQueue::default();
    let start = Instant::now();
    let repeat = Duration::from_millis(33);

    // A snapshot-locked scene: the first write of a held key is refused.
    assert!(queue.press(THEATER, true, start));
    queue.request(THEATER, 0.6, 0.65);
    assert_eq!(queue.take_due(start, WINDOW).len(), 1);
    assert!(queue.press(THEATER, true, start + repeat));
    queue.request(THEATER, 0.65, 0.7);
    assert_eq!(
        queue.settle(THEATER, false, 41),
        Settled::Refused {
            revert_to: Some(0.6),
            report: true,
        }
    );

    // The value waiting behind it went too, and the held key stops.
    assert_eq!(queue.pending(THEATER), None);
    assert!(!queue.press(THEATER, true, start + repeat * 2));
    assert!(!queue.press(THEATER, true, start + repeat * 3));
    assert!(queue.take_due(start + WINDOW * 2, WINDOW).is_empty());

    // The refetch that follows carries the same revision: still stopped.
    let _ = queue.land(&two_led_zones());
    assert!(!queue.press(THEATER, true, start + repeat * 4));

    // Let go and press again: the key works again, and one hold reports
    // a refusal once however many writes it loses.
    queue.release();
    assert!(queue.press(THEATER, true, start + repeat * 5));
    queue.request(THEATER, 0.6, 0.65);
    assert_eq!(queue.take_due(start + WINDOW * 3, WINDOW).len(), 1);
    assert!(matches!(
        queue.settle(THEATER, false, 41),
        Settled::Refused { report: true, .. }
    ));
    assert!(matches!(
        queue.settle(THEATER, false, 41),
        Settled::Refused { report: false, .. }
    ));
}

#[test]
fn a_refused_hold_resumes_after_a_pause_or_a_newer_scene() {
    let mut queue = ZoneBrightnessQueue::default();
    let start = Instant::now();

    assert!(queue.press(THEATER, false, start));
    queue.request(THEATER, 0.6, 0.55);
    let _ = queue.take_due(start, WINDOW);
    let _ = queue.settle(THEATER, false, 40);
    assert!(!queue.press(THEATER, false, start + Duration::from_millis(30)));

    // The scene moved on (unlocked elsewhere): a refetch at a newer
    // revision lets the held key go on.
    let _ = queue.land(&two_led_zones());
    assert!(queue.press(THEATER, false, start + Duration::from_millis(60)));

    // A gap longer than any repeat delay is a fresh press.
    let _ = queue.settle(THEATER, false, 41);
    assert!(!queue.press(THEATER, false, start + Duration::from_millis(90)));
    assert!(queue.press(
        THEATER,
        false,
        start + Duration::from_millis(90) + KEY_RELEASE_GAP
    ));
}

#[test]
fn a_held_key_stays_on_the_zone_it_started_on() {
    let mut queue = ZoneBrightnessQueue::default();
    let start = Instant::now();

    assert!(queue.press(THEATER, true, start));
    // Theater was deleted mid-hold and the target fell back to the desk.
    assert!(!queue.press(DESK, true, start + Duration::from_millis(33)));
    // The other key is another press.
    assert!(queue.press(DESK, false, start + Duration::from_millis(66)));
}

#[test]
fn a_timed_out_write_frees_the_zone() {
    let mut queue = ZoneBrightnessQueue::default();
    let start = Instant::now();

    queue.request(DESK, 0.7, 0.75);
    assert_eq!(queue.take_due(start, WINDOW).len(), 1);

    // Until it settles, the zone's one slot on the wire stays taken.
    queue.request(DESK, 0.75, 0.8);
    assert!(queue.take_due(start + WINDOW * 5, WINDOW).is_empty());

    assert!(matches!(
        queue.settle(DESK, false, 41),
        Settled::Refused {
            revert_to: Some(0.7),
            ..
        }
    ));
    assert!(queue.is_idle());
    // Nothing stays laid over the daemon's value.
    let scene = two_led_zones();
    assert!(Arc::ptr_eq(&queue.land(&scene), &scene));

    queue.request(DESK, 0.7, 0.75);
    assert_eq!(
        queue.take_due(start + WINDOW * 6, WINDOW),
        vec![(DESK.to_owned(), 0.75)]
    );
}

#[test]
fn zone_brightness_keys_act_only_with_two_led_zones() {
    for live in [false, true] {
        assert!(matches!(
            zone_key_action(KeyCode::Char('['), live),
            Some(Action::CycleZoneFocus { forward: false })
        ));
        assert!(matches!(
            zone_key_action(KeyCode::Char(']'), live),
            Some(Action::CycleZoneFocus { forward: true })
        ));
    }
    assert!(zone_key_action(KeyCode::Char('{'), false).is_none());
    assert!(zone_key_action(KeyCode::Char('}'), false).is_none());
    assert!(matches!(
        zone_key_action(KeyCode::Char('{'), true),
        Some(Action::StepZoneBrightness { up: false })
    ));
    assert!(matches!(
        zone_key_action(KeyCode::Char('}'), true),
        Some(Action::StepZoneBrightness { up: true })
    ));

    assert!(state_with(two_led_zones(), None).has_zone_brightness());
    assert!(!state_with(one_led_zone(), None).has_zone_brightness());
    let single = help_bindings(false, &[ScreenId::Dashboard], false);
    assert!(single.iter().all(|(keys, _)| keys != "{/}"), "{single:?}");
}

#[test]
fn help_names_the_zone_keys_and_power_is_on_off() {
    let bindings = help_bindings(false, &[ScreenId::Dashboard, ScreenId::EffectBrowser], true);
    let find = |key: &str| {
        bindings
            .iter()
            .find(|(keys, _)| keys == key)
            .map(|(_, what)| what.as_str())
    };

    assert_eq!(find("[/]"), Some("Cycle zone (view + edit)"));
    assert_eq!(find("{/}"), Some("Zone brightness -/+"));
    assert_eq!(find("x"), Some("Zone on/off (dashboard)"));
    assert!(
        bindings
            .iter()
            .all(|(_, what)| !what.to_ascii_lowercase().contains("pause"))
    );
    // Every line fits the 40-column overlay: 2 border + 12 key column.
    assert!(bindings.iter().all(|(_, what)| what.chars().count() <= 26));
}

#[test]
fn x_turns_the_target_zone_on_or_off() {
    let mut view = dashboard(two_led_zones(), Some(THEATER));

    match view.handle_key_event(key(KeyCode::Char('x'))) {
        Ok(Some(Action::SetZoneEnabled { zone_id, enabled })) => {
            assert_eq!(zone_id, THEATER);
            assert!(enabled, "Theater is off, so x turns it on");
        }
        other => panic!("expected a zone power action, got {other:?}"),
    }
    // The zone brightness keys belong to the app, not the dashboard.
    for code in [KeyCode::Char('{'), KeyCode::Char('}')] {
        assert!(matches!(view.handle_key_event(key(code)), Ok(None)));
    }
}

// ── Rendering ────────────────────────────────────────────────────

#[test]
fn now_playing_rows_show_each_led_zones_brightness_beside_its_dot() {
    let rows = now_playing(&dashboard(two_led_zones(), Some(THEATER)));

    let rule = "\u{2500}".repeat(58);
    let expected = [
        "",
        "\u{25B6} Bubble Garden",
        rule.as_str(),
        "  \u{25C9}  73% Default zone \u{2014} Bubble Garden",
        "\u{25B8} \u{25CB}  60% Theater \u{2014} Bubble Garden [off]",
        "  \u{25C9}      LCD \u{2014} Bubble Garden",
        rule.as_str(),
        "[/] zone \u{00B7} {/} bright \u{00B7} x on/off",
        rows[8].as_str(),
        "FPS     60 / 60",
    ];
    assert_eq!(rows[..10], expected, "{rows:#?}");
    assert!(rows[8].starts_with("Rig "), "{}", rows[8]);
    assert!(rows[8].ends_with(" 35%"), "{}", rows[8]);
}

#[test]
fn one_led_zone_keeps_todays_rows_and_gauge() {
    let rows = now_playing(&dashboard(one_led_zone(), None));

    assert_eq!(
        rows[3],
        "\u{25B8} \u{25C9} Default zone \u{2014} Bubble Garden"
    );
    assert_eq!(rows[4], "  \u{25C9} LCD \u{2014} Bubble Garden");
    assert!(rows.iter().all(|row| !row.contains("73%")), "{rows:#?}");
    assert_eq!(rows[6], "[/] cycle zone \u{00B7} x zone on/off");
    assert!(rows[7].starts_with("Bright "), "{}", rows[7]);
}

#[test]
fn status_bar_shows_the_target_zones_brightness_once_zones_have_their_own() {
    let theater = status_line(&state_with(two_led_zones(), Some(THEATER)));
    assert!(theater.contains("\u{25B8} Theater 60% [off]"), "{theater}");

    let single = status_line(&state_with(one_led_zone(), None));
    assert!(
        single.contains("\u{25B8} Default zone \u{2500} Home"),
        "{single}"
    );
    assert!(!single.contains('%'), "{single}");
}
