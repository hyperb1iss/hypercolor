//! Which zone news reaches the tray thread: every message it gets rebuilds
//! the native menu, so only a changed zone list or the header zone's
//! effect events pass, a daemon with no zone list falls back to the
//! primary zone, and a failed write resends the list.

use hypercolor_app::state::{StateUpdate, WsEventMessage};
use hypercolor_app::zone_tracker::{LifecycleRoute, ZoneTracker};
use hypercolor_types::api::scene::ZoneSummary;
use serde_json::json;

const DESK: &str = "0198c5b6-5555-7000-8000-00000000000a";
const THEATER: &str = "0198c5b6-5555-7000-8000-00000000000b";
const SCREEN: &str = "0198c5b6-5555-7000-8000-00000000000c";
const NEW_ZONE: &str = "0198c5b6-5555-7000-8000-00000000000d";
const BUBBLES: &str = "0198c5b6-5555-7000-8000-0000000000e1";

fn summary(id: &str, name: &str, role: &str, enabled: bool) -> ZoneSummary {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "color": null,
        "role": role,
        "enabled": enabled,
        "brightness": 0.6,
        "member_count": 3,
        "effect": null
    }))
    .expect("zone summary fixture should decode")
}

fn listing() -> Vec<ZoneSummary> {
    vec![
        summary(DESK, "Default zone", "primary", true),
        summary(THEATER, "Theater", "custom", true),
        summary(SCREEN, "LCD", "display", true),
    ]
}

fn started(zone_id: &str) -> WsEventMessage {
    serde_json::from_value(json!({
        "type": "event",
        "event": "effect_started",
        "data": {
            "zone_id": zone_id,
            "effect": { "id": BUBBLES, "name": "Bubble Garden" }
        }
    }))
    .expect("event should parse")
}

#[test]
fn without_a_zone_list_effect_events_fall_back_to_the_primary_zone() {
    let mut tracker = ZoneTracker::default();
    // The connect-time fetch failed, or the daemon predates the route.
    assert!(tracker.connected(None).is_empty());

    for zone_id in [DESK, THEATER] {
        assert!(matches!(
            tracker.route(&started(zone_id)),
            Some(LifecycleRoute::Unlisted(StateUpdate::EffectChanged { id, .. })) if id == BUBBLES
        ));
    }

    // Once a refetch lands, the list takes over and reaches the tray.
    let zones = tracker
        .refreshed(listing())
        .expect("a first list always reaches the tray");
    assert_eq!(zones.len(), 2);
    assert!(matches!(
        tracker.route(&started(DESK)),
        Some(LifecycleRoute::Header(_))
    ));
}

#[test]
fn an_unknown_zone_refetches_the_list_and_others_stay_quiet() {
    let mut tracker = ZoneTracker::default();
    assert_eq!(tracker.connected(Some(listing())).len(), 2);

    assert!(matches!(
        tracker.route(&started(DESK)),
        Some(LifecycleRoute::Header(StateUpdate::EffectChanged { .. }))
    ));
    // Another LED zone's effect and a screen's face change nothing shown.
    assert!(matches!(
        tracker.route(&started(THEATER)),
        Some(LifecycleRoute::Quiet)
    ));
    assert!(matches!(
        tracker.route(&started(SCREEN)),
        Some(LifecycleRoute::Quiet)
    ));
    // A zone made since the last list.
    assert!(matches!(
        tracker.route(&started(NEW_ZONE)),
        Some(LifecycleRoute::UnknownZone)
    ));

    let brightness: WsEventMessage = serde_json::from_value(json!({
        "type": "event",
        "event": "brightness_changed",
        "data": { "new_value": 40 }
    }))
    .expect("event should parse");
    assert!(tracker.route(&brightness).is_none());
}

#[test]
fn an_unchanged_list_does_not_reach_the_tray() {
    let mut tracker = ZoneTracker::default();
    let _ = tracker.connected(Some(listing()));

    assert!(tracker.refreshed(listing()).is_none());

    // An effect the client already passed on is not news either.
    let _ = tracker.route(&started(THEATER));
    let mut running = listing();
    running[1] = serde_json::from_value(json!({
        "id": THEATER, "name": "Theater", "color": null, "role": "custom",
        "enabled": true, "brightness": 0.6, "member_count": 3,
        "effect": { "id": BUBBLES, "name": "Bubble Garden" }
    }))
    .expect("zone summary should decode");
    assert!(tracker.refreshed(running.clone()).is_none());

    running[1].enabled = false;
    let zones = tracker
        .refreshed(running)
        .expect("a zone turned off reaches the tray");
    assert!(!zones[1].enabled);
}

#[test]
fn a_failed_write_resends_the_list_once() {
    let mut tracker = ZoneTracker::default();
    let _ = tracker.connected(Some(listing()));

    // The click flipped the check mark, but the daemon kept the zone on.
    tracker.write_failed();
    let zones = tracker
        .refreshed(listing())
        .expect("the unchanged list goes out to reset the check mark");
    assert!(zones.iter().all(|zone| zone.enabled));

    assert!(tracker.refreshed(listing()).is_none());
}
