//! Coalesces zone brightness key repeats into a few PATCHes a second.
//!
//! A held brightness key fires 25 to 30 presses a second. Each press moves
//! the zone's value on screen at once and records the newest wanted value
//! here. A zone has at most one PATCH on the wire, so writes land in the
//! order they were made, and sends again only once `window` has passed
//! since its last send, so a held key costs a handful of requests a second
//! however fast the terminal repeats it.
//!
//! A held key stays on the zone it started on, and a refused write stops
//! it: the zone shows its last confirmed value again at once, the refusal
//! is reported once, and the key does nothing more until it is let go or
//! a refetch shows the scene moved on.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::state::SceneDocument;

/// The shortest gap between two brightness PATCHes for one zone.
pub const ZONE_BRIGHTNESS_SEND_WINDOW: Duration = Duration::from_millis(100);

/// A gap between two presses of one key shorter than this means the key
/// is still held. Terminals wait up to about 660 ms before the first
/// repeat, so the gap has to be longer than that. Any other key, or a
/// longer gap, means it was let go.
pub const KEY_RELEASE_GAP: Duration = Duration::from_millis(750);

/// Values within this of each other are the same brightness.
const SAME_BRIGHTNESS: f32 = 0.000_5;

/// Per-zone brightness writes waiting for, or riding, the wire.
#[derive(Debug, Default)]
pub struct ZoneBrightnessQueue {
    zones: BTreeMap<String, Slot>,
    hold: Option<Hold>,
}

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    /// The newest value asked for and not yet sent.
    wanted: Option<f32>,
    /// The value the PATCH on the wire carries.
    in_flight: Option<f32>,
    /// When the last PATCH for this zone went out.
    last_sent: Option<Instant>,
    /// The zone's brightness as the daemon last confirmed it.
    confirmed: f32,
}

/// The brightness key being held.
#[derive(Debug, Clone)]
struct Hold {
    zone_id: String,
    up: bool,
    last_press: Instant,
    /// The scene revision a write of this hold was refused at; the hold
    /// does nothing more until a refetch lands at another revision.
    refused_at: Option<u64>,
    /// Whether this hold already reported a refusal.
    reported: bool,
}

/// How a zone brightness write came back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Settled {
    /// The daemon took the value.
    Written,
    /// The daemon refused the value or never answered.
    Refused {
        /// The zone's last confirmed brightness, to show again at once.
        revert_to: Option<f32>,
        /// Whether to say so: once per held key.
        report: bool,
    },
}

impl ZoneBrightnessQueue {
    /// A brightness key press for `zone_id` at `now`. Returns whether it
    /// may step the zone: not while a held key's write is refused, and not
    /// when the target moved to another zone under a held key, as when the
    /// held zone is deleted or the scene switches.
    pub fn press(&mut self, zone_id: &str, up: bool, now: Instant) -> bool {
        if let Some(hold) = self.hold.as_mut()
            && hold.up == up
            && now.saturating_duration_since(hold.last_press) < KEY_RELEASE_GAP
        {
            hold.last_press = now;
            return hold.zone_id == zone_id && hold.refused_at.is_none();
        }
        self.hold = Some(Hold {
            zone_id: zone_id.to_owned(),
            up,
            last_press: now,
            refused_at: None,
            reported: false,
        });
        true
    }

    /// Another key was pressed, so the brightness key is no longer held.
    pub fn release(&mut self) {
        self.hold = None;
    }

    /// Ask for `brightness` on `zone_id`, whose shown value is `current`,
    /// replacing any value not yet sent.
    pub fn request(&mut self, zone_id: &str, current: f32, brightness: f32) {
        self.zones
            .entry(zone_id.to_owned())
            .or_insert_with(|| Slot {
                confirmed: current,
                ..Slot::default()
            })
            .wanted = Some(brightness);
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

    /// The PATCH for `zone_id` came back, against a scene the client holds
    /// at `revision`. A refusal or a timeout clears the slot, drops the
    /// value still waiting, and stops the held key on that zone.
    pub fn settle(&mut self, zone_id: &str, succeeded: bool, revision: u64) -> Settled {
        let slot = self.zones.get_mut(zone_id);
        if succeeded {
            if let Some(slot) = slot
                && let Some(written) = slot.in_flight.take()
            {
                slot.confirmed = written;
            }
            return Settled::Written;
        }

        let revert_to = slot.map(|slot| {
            slot.in_flight = None;
            slot.wanted = None;
            slot.confirmed
        });
        let mut report = true;
        if let Some(hold) = self.hold.as_mut().filter(|hold| hold.zone_id == zone_id) {
            report = !hold.reported;
            hold.reported = true;
            hold.refused_at = Some(revision);
        }
        Settled::Refused { revert_to, report }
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

    /// Take a scene from the daemon: record its values as confirmed, lay
    /// this client's unconfirmed values over it so a refetch that raced a
    /// held key does not snap the zone back, and let a refused hold go on
    /// once the scene has moved past the revision it was refused at.
    /// Returns the scene unchanged, without a copy, when nothing differs.
    #[must_use]
    pub fn land(&mut self, scene: &Arc<SceneDocument>) -> Arc<SceneDocument> {
        if let Some(hold) = self.hold.as_mut()
            && hold
                .refused_at
                .is_some_and(|revision| revision != scene.revision)
        {
            hold.refused_at = None;
        }

        let mut scene = Arc::clone(scene);
        for index in 0..scene.zones.len() {
            let Some(slot) = self.zones.get_mut(&scene.zones[index].id.to_string()) else {
                continue;
            };
            slot.confirmed = scene.zones[index].brightness;
            let Some(brightness) = slot.wanted.or(slot.in_flight) else {
                continue;
            };
            if (scene.zones[index].brightness - brightness).abs() > SAME_BRIGHTNESS {
                Arc::make_mut(&mut scene).zones[index].brightness = brightness;
            }
        }
        scene
    }

    /// Forget every write and the held key, as when the daemon connection
    /// drops.
    pub fn clear(&mut self) {
        self.zones.clear();
        self.hold = None;
    }
}
