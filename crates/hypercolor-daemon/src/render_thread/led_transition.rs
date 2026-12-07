//! The LED colors a scene transition publishes.
//!
//! The router fades the LEDs themselves, from the colors on them to the
//! incoming scene's own ([`SceneFade`]). The published frame shows the same
//! fade by output, so while one runs it is not what the scene sampled. The
//! scene's own colors are kept here instead: the router is sent them, and a
//! frame with nothing fresh to sample holds them.
//!
//! The outputs a transition leaves out are the same outputs of the same zones
//! before and after it. Their colors carry over: they are published as they
//! are sampled, a sample from before the switch included.

use std::collections::HashMap;
use std::ops::Deref;

use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::device::SceneFade;
use hypercolor_core::scene::{TransitionIdentity, TransitionScope};
use hypercolor_types::event::{FrameData, ZoneColors};
use hypercolor_types::scene::Zone;

/// The outputs a transition fades.
pub(super) struct FadingOutputs<'a> {
    scope: &'a TransitionScope,
    /// Whether the zone that holds each output is in the scope. Empty for
    /// the whole rig.
    held: HashMap<&'a str, bool>,
}

impl<'a> FadingOutputs<'a> {
    pub(super) fn new(scope: &'a TransitionScope, zones: &'a [Zone]) -> Self {
        let held = if *scope == TransitionScope::WholeRig {
            HashMap::new()
        } else {
            zones
                .iter()
                .filter(|zone| zone.display_target.is_none())
                .flat_map(|zone| {
                    let fades = scope.includes(zone.id);
                    let outputs = zone.layout.zones.iter();
                    outputs.map(move |output| (output.id.as_str(), fades))
                })
                .collect()
        };
        Self { scope, held }
    }

    fn include(&self, output_id: &str) -> bool {
        self.held
            .get(output_id)
            .copied()
            .unwrap_or_else(|| self.scope.includes_rig())
    }

    pub(super) fn include_all(&self) -> bool {
        *self.scope == TransitionScope::WholeRig
    }
}

#[derive(Default)]
pub(crate) struct LedTransition {
    running: Option<TransitionIdentity>,
    /// Whether it has left its base.
    moved: bool,
    /// The published colors when the transition began, empty when nothing
    /// was published to fade from.
    base: Vec<ZoneColors>,
    /// The incoming scene's latest colors. Until it samples some, the outputs
    /// the transition leaves out have their own and the others are black, or
    /// there are none when it leaves none out.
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
    /// another change of scene or before it moved: the incoming colors kept
    /// here are not what is live now. `last` is the transition of the last
    /// change of scene, which is still the one here when it ran to its end.
    ///
    /// Returns whether a transition started: colors sampled before it are the
    /// outgoing scene's.
    pub(super) fn observe(
        &mut self,
        fade: Option<(&SceneFade, &FadingOutputs<'_>)>,
        last: Option<TransitionIdentity>,
        bus: &HypercolorBus,
    ) -> bool {
        let Some((fade, outputs)) = fade else {
            self.running = self
                .running
                .filter(|running| self.moved && last == Some(*running));
            return false;
        };
        let started = self.running != Some(fade.transition);
        if started {
            self.running = Some(fade.transition);
            self.base.clone_from(&bus.frame_lane().borrow().zones);
            self.incoming.clear();
            if !outputs.include_all() {
                self.incoming.clone_from(&self.base);
                for zone in &mut self.incoming {
                    if outputs.include(&zone.zone_id) {
                        zone.colors.fill([0, 0, 0]);
                    }
                }
            }
        }
        self.moved = fade.progress > 0.0;
        started
    }

    /// Give the incoming colors the `shape` a frame samples in, output by
    /// output. The outputs the transition brings in are black until they are
    /// sampled. Nothing changes when one it leaves out has no colors yet.
    #[cfg(feature = "wgpu")]
    pub(super) fn fit<'a>(
        &mut self,
        outputs: &FadingOutputs<'_>,
        shape: impl Iterator<Item = (&'a str, usize)>,
    ) {
        let fitted = shape
            .map(|(output_id, leds)| {
                let own = self
                    .incoming
                    .iter()
                    .find(|zone| zone.zone_id == output_id && zone.colors.len() == leds);
                own.cloned().or_else(|| {
                    outputs.include(output_id).then(|| ZoneColors {
                        zone_id: output_id.into(),
                        colors: vec![[0, 0, 0]; leds],
                    })
                })
            })
            .collect::<Option<Vec<_>>>();
        if let Some(fitted) = fitted {
            self.incoming = fitted;
        }
    }

    /// Take the `colors` of the outputs the transition leaves out from a
    /// sample the frame cannot use as a whole, because it was taken before
    /// the switch or of another set of zones. On the frame after a transition
    /// that is every output.
    pub(super) fn carry_over(
        &mut self,
        fade: Option<(&SceneFade, &FadingOutputs<'_>)>,
        colors: &[ZoneColors],
    ) {
        if self.running.is_none() {
            return;
        }
        for sampled in colors {
            if fade.is_none_or(|(_, outputs)| !outputs.include(&sampled.zone_id))
                && let Some(zone) = self.incoming.iter_mut().find(|zone| {
                    zone.zone_id == sampled.zone_id && zone.colors.len() == sampled.colors.len()
                })
            {
                zone.colors.clone_from(&sampled.colors);
            }
        }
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
    /// The first frame after a transition publishes the scene's own colors.
    pub(super) fn publish(
        &mut self,
        fade: Option<(&SceneFade, &FadingOutputs<'_>)>,
        holds: bool,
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
            self.incoming.clone_from(zones);
        }
        let Some((fade, outputs)) = fade else {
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
        for zone in zones
            .iter_mut()
            .filter(|zone| outputs.include(&zone.zone_id))
        {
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

#[cfg(test)]
mod tests {
    use hypercolor_core::bus::HypercolorBus;
    use hypercolor_core::device::SceneFade;
    use hypercolor_core::scene::{TransitionIdentity, TransitionScope};
    use hypercolor_types::event::{FrameData, ZoneColors};
    use hypercolor_types::scene::{ColorInterpolation, SceneId};

    use super::{FadingOutputs, LedTransition};

    const BLUE: [u8; 3] = [0, 0, 255];
    const GREEN: [u8; 3] = [0, 255, 0];

    fn lit(color: [u8; 3]) -> Vec<ZoneColors> {
        vec![ZoneColors {
            zone_id: "sconces".into(),
            colors: vec![color],
        }]
    }

    /// The frame after a transition shows the scene's own colors, even one
    /// with nothing fresh to sample: without them the last blend would stay
    /// up. A transition that was cut short has none to show. Neither depends
    /// on which scene is on top, which a scene of some zones need not be.
    #[test]
    fn the_frame_after_a_transition_shows_the_scenes_own_colors() {
        let fade = SceneFade {
            transition: TransitionIdentity {
                epoch: 1,
                from_scene: SceneId::new(),
                to_scene: SceneId::new(),
            },
            progress: 0.9,
            color_interpolation: ColorInterpolation::Srgb,
            scope: TransitionScope::WholeRig,
        };
        let outputs = FadingOutputs::new(&fade.scope, &[]);
        for (last, settles) in [(Some(fade.transition), true), (None, false)] {
            let bus = HypercolorBus::new();
            bus.frame_lane()
                .send_replace(FrameData::new(lit(BLUE), 1, 0));
            let mut transition = LedTransition::default();
            assert!(transition.observe(Some((&fade, &outputs)), Some(fade.transition), &bus));
            let mut zones = lit(GREEN);
            assert!(transition.publish(Some((&fade, &outputs)), false, &mut zones));
            assert_ne!(zones, lit(GREEN), "the last blend");

            transition.observe(None, last, &bus);
            assert_eq!(transition.publish(None, true, &mut zones), settles);
            assert_eq!(zones == lit(GREEN), settles, "{zones:?}");
        }
    }
}
