//! Coalesces zone brightness key repeats into a few PATCHes a second.
//!
//! A held brightness key fires 25 to 30 presses a second. Each press moves
//! the zone's value on screen at once and records the newest wanted value
//! here. A zone has at most one PATCH on the wire, so writes land in the
//! order they were made, and sends again only once `window` has passed
//! since its last send, so a held key costs a handful of requests a second
//! however fast the terminal repeats it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::state::SceneDocument;

/// The shortest gap between two brightness PATCHes for one zone.
pub const ZONE_BRIGHTNESS_SEND_WINDOW: Duration = Duration::from_millis(100);

/// Values within this of each other are the same brightness.
const SAME_BRIGHTNESS: f32 = 0.000_5;

/// Per-zone brightness writes waiting for, or riding, the wire.
#[derive(Debug, Default)]
pub struct ZoneBrightnessQueue {
    zones: BTreeMap<String, Slot>,
}

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    /// The newest value asked for and not yet sent.
    wanted: Option<f32>,
    /// The value the PATCH on the wire carries.
    in_flight: Option<f32>,
    /// When the last PATCH for this zone went out.
    last_sent: Option<Instant>,
}

impl ZoneBrightnessQueue {
    /// Ask for `brightness` on `zone_id`, replacing any value not yet sent.
    pub fn request(&mut self, zone_id: &str, brightness: f32) {
        self.zones.entry(zone_id.to_owned()).or_default().wanted = Some(brightness);
    }

    /// The writes due at `now`: one per zone with a wanted value, no PATCH
    /// on the wire, and `window` passed since its last send. Each returned
    /// value is marked in flight until [`Self::settle`] hears back.
    pub fn take_due(&mut self, now: Instant, window: Duration) -> Vec<(String, f32)> {
        let mut due = Vec::new();
        self.zones.retain(|zone_id, slot| {
            let window_open = slot
                .last_sent
                .is_none_or(|sent| now.saturating_duration_since(sent) >= window);
            if slot.in_flight.is_none()
                && window_open
                && let Some(brightness) = slot.wanted.take()
            {
                slot.in_flight = Some(brightness);
                slot.last_sent = Some(now);
                due.push((zone_id.clone(), brightness));
            }
            // A quiet slot is kept until its window closes, so a press
            // right after a write still waits its turn.
            slot.wanted.is_some() || slot.in_flight.is_some() || !window_open
        });
        due
    }

    /// The PATCH for `zone_id` came back. A failure also drops the value
    /// still waiting, since the scene refetch that follows a failure is
    /// the truth to resume from.
    pub fn settle(&mut self, zone_id: &str, succeeded: bool) {
        if let Some(slot) = self.zones.get_mut(zone_id) {
            slot.in_flight = None;
            if !succeeded {
                slot.wanted = None;
            }
        }
    }

    /// The brightness this client is still writing for `zone_id`: the
    /// value waiting to go out, else the one on the wire.
    #[must_use]
    pub fn pending(&self, zone_id: &str) -> Option<f32> {
        let slot = self.zones.get(zone_id)?;
        slot.wanted.or(slot.in_flight)
    }

    /// Whether any zone still has a write waiting or on the wire.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.zones
            .values()
            .all(|slot| slot.wanted.is_none() && slot.in_flight.is_none())
    }

    /// Lay this client's unconfirmed values over a scene from the daemon,
    /// so a refetch that raced a held key does not snap the zone back.
    /// Returns the scene unchanged, without a copy, when nothing differs.
    #[must_use]
    pub fn overlay(&self, scene: &Arc<SceneDocument>) -> Arc<SceneDocument> {
        let mut scene = Arc::clone(scene);
        for index in 0..scene.zones.len() {
            let Some(brightness) = self.pending(&scene.zones[index].id.to_string()) else {
                continue;
            };
            if (scene.zones[index].brightness - brightness).abs() > SAME_BRIGHTNESS {
                Arc::make_mut(&mut scene).zones[index].brightness = brightness;
            }
        }
        scene
    }

    /// Forget every write, as when the daemon connection drops.
    pub fn clear(&mut self) {
        self.zones.clear();
    }
}
