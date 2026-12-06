//! The LED colors a scene transition publishes.
//!
//! The router fades the LEDs themselves, from the colors on them to the
//! incoming scene's own ([`SceneFade`]). The published frame shows the same
//! fade by output, so while one runs it is not what the scene sampled. The
//! scene's own colors are kept here instead: the router is sent them, and a
//! frame with nothing fresh to sample holds them.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;

use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::device::SceneFade;
use hypercolor_core::scene::TransitionIdentity;
use hypercolor_types::event::{FrameData, ZoneColors};
use hypercolor_types::scene::SceneId;

#[derive(Default)]
pub(crate) struct LedTransition {
    running: Option<TransitionIdentity>,
    /// Whether it has left its base.
    moved: bool,
    /// The published colors when the transition began, empty when nothing
    /// was published to fade from.
    base: Vec<ZoneColors>,
    /// The incoming scene's latest colors, empty until it samples some.
    incoming: Vec<ZoneColors>,
}

/// The colors a frame with nothing fresh to sample holds.
pub(super) enum HeldColors<'a> {
    Incoming(&'a [ZoneColors]),
    Published(tokio::sync::watch::Ref<'a, FrameData>),
}

impl Deref for HeldColors<'_> {
    type Target = [ZoneColors];

    fn deref(&self) -> &[ZoneColors] {
        match self {
            Self::Incoming(zones) => zones,
            Self::Published(frame) => &frame.zones,
        }
    }
}

impl LedTransition {
    /// Start a transition this has not seen from the published colors, the
    /// blend of one it interrupts included. Drop one that was cut short, by
    /// another scene or before it moved: the incoming colors kept here are not
    /// what the scene that is live now shows.
    pub(super) fn observe(
        &mut self,
        fade: Option<&SceneFade>,
        active_scene: Option<SceneId>,
        bus: &HypercolorBus,
    ) {
        let Some(fade) = fade else {
            self.running = self
                .running
                .filter(|running| self.moved && active_scene == Some(running.to_scene));
            return;
        };
        if self.running != Some(fade.transition) {
            self.running = Some(fade.transition);
            self.base.clone_from(&bus.frame_lane().borrow().zones);
            self.incoming.clear();
        }
        self.moved = fade.progress > 0.0;
    }

    pub(super) fn held<'a>(&'a self, bus: &'a HypercolorBus) -> HeldColors<'a> {
        if self.running.is_some() {
            HeldColors::Incoming(&self.incoming)
        } else {
            HeldColors::Published(bus.frame_lane().borrow())
        }
    }

    /// Blend the scene's colors in `zones` for publication, or the held ones
    /// when this frame has none of its own, and say whether a transition did.
    /// `held_outputs` hold by themselves: their zone is still loading. The
    /// first frame after a transition publishes the scene's own colors.
    pub(super) fn publish(
        &mut self,
        fade: Option<&SceneFade>,
        holds: bool,
        held_outputs: &HashSet<&str>,
        zones: &mut Vec<ZoneColors>,
    ) -> bool {
        if self.running.is_none() {
            return false;
        }
        if holds {
            // A scene with no colors yet is at the start of its fade.
            zones.clone_from(if self.incoming.is_empty() {
                &self.base
            } else {
                &self.incoming
            });
        } else {
            for zone in zones
                .iter_mut()
                .filter(|zone| held_outputs.contains(zone.zone_id.as_str()))
            {
                match self.incoming.iter().find(|last| {
                    last.zone_id == zone.zone_id && last.colors.len() == zone.colors.len()
                }) {
                    Some(last) => zone.colors.clone_from(&last.colors),
                    None => zone.colors.fill([0, 0, 0]),
                }
            }
            self.incoming.clone_from(zones);
        }
        let Some(fade) = fade else {
            self.running = None;
            return true;
        };
        if self.base.is_empty() {
            return true;
        }
        let base = self
            .base
            .iter()
            .map(|zone| (zone.zone_id.as_str(), zone.colors.as_slice()))
            .collect::<HashMap<_, _>>();
        for zone in zones {
            let from = base.get(zone.zone_id.as_str()).copied().unwrap_or(&[]);
            for (index, color) in zone.colors.iter_mut().enumerate() {
                *color = fade.blend(from.get(index).copied().unwrap_or_default(), *color);
            }
        }
        true
    }

    /// The colors to route in place of the published ones.
    pub(crate) fn routed(&self) -> Option<&[ZoneColors]> {
        self.running.is_some().then_some(self.incoming.as_slice())
    }
}
