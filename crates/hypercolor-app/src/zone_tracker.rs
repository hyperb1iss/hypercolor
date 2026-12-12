//! What the tray's daemon client knows of the live scene's zones, and
//! which zone news the tray thread has to hear.
//!
//! Every message the tray thread gets rebuilds the native menu, so this
//! passes on only what changes the menu or the header: a zone list that
//! differs from the last one sent, and effect events for the zone the
//! header follows. Another LED zone's effect and a screen's face change
//! neither.

use hypercolor_types::api::scene::ZoneSummary;

use crate::state::{
    EffectInfo, StateUpdate, WsEventMessage, ZoneInfo, header_zone_index, led_zones,
};

/// What to do with an effect lifecycle event.
#[derive(Debug, Clone)]
pub enum LifecycleRoute {
    /// It names the zone the header follows: hand the tray this update.
    Header(StateUpdate),
    /// It changes nothing the tray shows.
    Quiet,
    /// It names a zone the list does not hold, such as one just created:
    /// refetch the list.
    UnknownZone,
    /// There is no zone list (a daemon without `GET /scene/zones`, or a
    /// fetch that failed). Resolve the primary zone from `GET /scene`, hand
    /// the tray this update when the event names it, and try the list again.
    Unlisted(StateUpdate),
}

/// The zone list as the daemon last gave it, and as the tray last heard it.
#[derive(Debug, Default)]
pub struct ZoneTracker {
    listing: Option<Listing>,
    /// Send the next refetched list even if it did not change.
    resend: bool,
}

#[derive(Debug)]
struct Listing {
    /// Every zone id the scene holds, screens' display zones included.
    ids: Vec<String>,
    /// The LED zones, as the tray last heard them.
    led: Vec<ZoneInfo>,
}

impl Listing {
    fn new(summaries: Vec<ZoneSummary>) -> Self {
        Self {
            ids: summaries.iter().map(|zone| zone.id.to_string()).collect(),
            led: led_zones(summaries),
        }
    }
}

impl ZoneTracker {
    /// Start over from the list a connect or resync fetched, `None` when
    /// there was none. Returns the LED zones the full state carries.
    pub fn connected(&mut self, summaries: Option<Vec<ZoneSummary>>) -> Vec<ZoneInfo> {
        self.resend = false;
        self.listing = summaries.map(Listing::new);
        self.listing
            .as_ref()
            .map_or_else(Vec::new, |listing| listing.led.clone())
    }

    /// Take a refetched list. Returns the LED zones when the tray has to
    /// hear them: they changed, or a failed write left the menu showing a
    /// check mark its click already flipped.
    pub fn refreshed(&mut self, summaries: Vec<ZoneSummary>) -> Option<Vec<ZoneInfo>> {
        let next = Listing::new(summaries);
        let changed = self
            .listing
            .as_ref()
            .is_none_or(|listing| listing.led != next.led);
        let send = changed || self.resend;
        self.resend = false;
        let led = next.led.clone();
        self.listing = Some(next);
        send.then_some(led)
    }

    /// A zone write failed: the next refetch goes to the tray even when it
    /// matches what the tray last heard.
    pub fn write_failed(&mut self) {
        self.resend = true;
    }

    /// Route an effect lifecycle event, or `None` when `message` is not one.
    pub fn route(&mut self, message: &WsEventMessage) -> Option<LifecycleRoute> {
        let (zone_id, update) = message.effect_lifecycle()?;
        let Some(listing) = self.listing.as_mut() else {
            return Some(LifecycleRoute::Unlisted(update));
        };
        let header = header_zone_index(&listing.led);
        let Some(index) = listing.led.iter().position(|zone| zone.id == zone_id) else {
            let known = listing.ids.iter().any(|id| id == zone_id);
            return Some(if known {
                LifecycleRoute::Quiet
            } else {
                LifecycleRoute::UnknownZone
            });
        };
        // Keep the list current, so the next refetch compares against what
        // the daemon runs, not what it ran at the last fetch.
        listing.led[index].effect = match &update {
            StateUpdate::EffectChanged { id, name } => Some(EffectInfo {
                id: id.clone(),
                name: name.clone(),
            }),
            _ => None,
        };
        Some(if header == Some(index) {
            LifecycleRoute::Header(update)
        } else {
            LifecycleRoute::Quiet
        })
    }
}
