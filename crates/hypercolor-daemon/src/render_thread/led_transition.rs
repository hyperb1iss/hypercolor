//! The LED colors a scene transition publishes.
//!
//! The router fades the LEDs themselves, from the colors on them to the
//! incoming scene's own ([`SceneFade`]). The published frame shows the same
//! fade by output, so while one runs it is not what the scene sampled. The
//! scene's own colors are kept here instead: the router is sent them, and a
//! frame with nothing fresh to sample holds them.
//!
//! On the GPU a sample is read back a frame or more after it was taken, and
//! holds every zone's LEDs. When the zones change in between, most of them
//! are what they were, and their part of the sample is still theirs. Colors
//! carry over output by output, from a sample taken before a switch or of
//! another set of zones. Only the outputs whose look the switch replaced wait
//! for one of their own.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;

use hypercolor_core::bus::HypercolorBus;
use hypercolor_core::device::SceneFade;
use hypercolor_core::scene::{TransitionIdentity, TransitionScope};
use hypercolor_types::event::{FrameData, ZoneColors};

#[cfg(feature = "wgpu")]
use super::frame_sampling::held_or_black;
use super::scene_snapshot::{SceneRuntimeSnapshot, whole_rig_if_complete};

#[cfg(test)]
thread_local! {
    /// The maps of fading outputs this thread has built.
    pub(super) static OUTPUT_MAPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The outputs a transition fades, kept until its scope or the zones change.
struct FadingOutputs {
    scope: TransitionScope,
    zones: (u64, u64),
    /// Whether the zone that holds each output is in the scope. Empty when
    /// every output fades, or none does.
    held: HashMap<String, bool>,
}

impl Default for FadingOutputs {
    fn default() -> Self {
        Self::none()
    }
}

impl FadingOutputs {
    fn none() -> Self {
        Self {
            scope: TransitionScope::zones([], false),
            zones: (0, 0),
            held: HashMap::new(),
        }
    }

    fn new(scope: &TransitionScope, scene: &SceneRuntimeSnapshot) -> Self {
        let held = if *scope == TransitionScope::WholeRig || scope.is_empty() {
            HashMap::new()
        } else {
            #[cfg(test)]
            OUTPUT_MAPS.with(|maps| maps.set(maps.get() + 1));
            scene
                .resolved_zones
                .iter()
                .filter(|zone| zone.display_target.is_none())
                .flat_map(|zone| {
                    let fades = scope.includes(zone.id);
                    let outputs = zone.layout.zones.iter();
                    outputs.map(move |output| (output.id.clone(), fades))
                })
                .collect()
        };
        Self {
            scope: scope.clone(),
            zones: zones_key(scene),
            held,
        }
    }

    fn are_for(&self, scope: &TransitionScope, scene: &SceneRuntimeSnapshot) -> bool {
        self.scope == *scope && (self.held.is_empty() || self.zones == zones_key(scene))
    }

    fn include(&self, output_id: &str) -> bool {
        self.held
            .get(output_id)
            .copied()
            .unwrap_or_else(|| self.scope.includes_rig())
    }
}

/// Changes with the scene's zones and with the layouts previewed over them.
const fn zones_key(scene: &SceneRuntimeSnapshot) -> (u64, u64) {
    (
        scene.resolved_zones_revision,
        scene.zone_layout_preview_generation,
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    /// The published frame is what the scene sampled last.
    #[default]
    Idle,
    Running(TransitionIdentity),
    /// No transition runs. The colors kept here stand until a sample of the
    /// zones as they are now has landed.
    Settling,
}

#[derive(Default)]
pub(crate) struct LedTransition {
    phase: Phase,
    /// Whether the running transition has left its base.
    moved: bool,
    fading: FadingOutputs,
    /// The published colors when the transition began, empty when nothing
    /// was published to fade from.
    base: Vec<ZoneColors>,
    /// The scene's own latest colors, output by output. Black for one that
    /// fades in and has not been sampled.
    incoming: Vec<ZoneColors>,
    /// The outputs whose samples from before the last switch show a look they
    /// no longer have.
    stale: HashSet<String>,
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
    /// Follow the transition into this frame: start one this has not seen from
    /// the published colors, the blend of one it interrupts included, or take
    /// out of it what was cut.
    ///
    /// Returns whether some outputs have a new look, so that a sample taken
    /// before this frame must not pass for one of them.
    pub(super) fn observe(
        &mut self,
        fade: Option<&SceneFade>,
        scene: &SceneRuntimeSnapshot,
        bus: &HypercolorBus,
    ) -> bool {
        let running = match self.phase {
            Phase::Running(transition) => Some(transition),
            Phase::Idle | Phase::Settling => None,
        };
        let Some(fade) = fade else {
            if running.is_none() {
                return false;
            }
            self.phase = Phase::Settling;
            let arrived = scene
                .arrived_transition
                .clone()
                .filter(|(transition, _)| self.moved && running == Some(*transition))
                .map_or_else(
                    || TransitionScope::zones([], false),
                    |(_, scope)| whole_rig_if_complete(scope, &scene.resolved_zones),
                );
            return self.move_only(&arrived, scene, bus);
        };
        self.moved = fade.progress > 0.0;
        if running == Some(fade.transition) {
            return self.move_only(&fade.scope, scene, bus);
        }

        self.phase = Phase::Running(fade.transition);
        self.fading = FadingOutputs::new(&fade.scope, scene);
        self.base.clone_from(&bus.frame_lane().borrow().zones);
        self.incoming.clone_from(&self.base);
        for zone in &mut self.incoming {
            if self.fading.include(&zone.zone_id) {
                zone.colors.fill([0, 0, 0]);
                self.stale.insert(zone.zone_id.clone());
            }
        }
        true
    }

    /// Have the outputs of `scope` fade and no others. One that leaves the
    /// fade holds what it shows until it is sampled, and not the colors it was
    /// on its way to. One that joins fades from what it shows.
    fn move_only(
        &mut self,
        scope: &TransitionScope,
        scene: &SceneRuntimeSnapshot,
        bus: &HypercolorBus,
    ) -> bool {
        if self.fading.are_for(scope, scene) {
            return false;
        }
        let was = std::mem::replace(&mut self.fading, FadingOutputs::new(scope, scene));
        let mut left = false;
        for shown in &bus.frame_lane().borrow().zones {
            let fades = self.fading.include(&shown.zone_id);
            if was.include(&shown.zone_id) == fades {
                continue;
            }
            let colors = if fades {
                &mut self.base
            } else {
                left = true;
                self.stale.insert(shown.zone_id.clone());
                &mut self.incoming
            };
            if let Some(zone) = colors.iter_mut().find(|zone| zone.zone_id == shown.zone_id) {
                zone.colors.clone_from(&shown.colors);
            }
        }
        left
    }

    /// Give the colors a frame holds the `shape` it samples in, output by
    /// output, and say whether they have it now. An output that has none would
    /// be black, which nothing shows before a transition leaves its base.
    /// Otherwise the colors stay as they are, and the frame cannot hold them.
    #[cfg(feature = "wgpu")]
    pub(super) fn fit<'a>(
        &mut self,
        shape: impl Iterator<Item = (&'a str, usize)> + Clone,
        bus: &HypercolorBus,
    ) -> bool {
        let black_shows = self.moved || !matches!(self.phase, Phase::Running(_));
        let fitted = {
            let held = self.held(bus);
            let is_held = |(output_id, leds): (&str, usize)| {
                held.iter()
                    .any(|zone| zone.zone_id == output_id && zone.colors.len() == leds)
            };
            if held.is_empty() || (black_shows && !shape.clone().all(is_held)) {
                return false;
            }
            shape
                .map(|(output_id, leds)| held_or_black(output_id, leds, &held))
                .collect()
        };
        self.settle_from_published(bus);
        self.incoming = fitted;
        true
    }

    /// Take what `colors` still say from a sample the frame cannot use as a
    /// whole, because it was taken of another set of zones or before the last
    /// switch. `current` is whether it was taken since. Without a transition
    /// the published colors stand in for the rest of it.
    pub(super) fn salvage(&mut self, current: bool, colors: &[ZoneColors], bus: &HypercolorBus) {
        if current {
            self.settle_from_published(bus);
        }
        self.carry_over(current, colors);
    }

    /// Keep the published colors here until the next sample lands, unless the
    /// scene's own are kept already.
    fn settle_from_published(&mut self, bus: &HypercolorBus) {
        if self.phase == Phase::Idle {
            self.phase = Phase::Settling;
            self.fading = FadingOutputs::none();
            self.incoming.clone_from(&bus.frame_lane().borrow().zones);
        }
    }

    /// Keep `colors` for the outputs they are right for. Does nothing while
    /// the published frame holds the scene's own.
    pub(super) fn carry_over(&mut self, current: bool, colors: &[ZoneColors]) {
        if self.phase == Phase::Idle {
            return;
        }
        for sampled in colors {
            if (current || !self.stale.contains(&sampled.zone_id))
                && let Some(zone) = self.incoming.iter_mut().find(|zone| {
                    zone.zone_id == sampled.zone_id && zone.colors.len() == sampled.colors.len()
                })
            {
                zone.colors.clone_from(&sampled.colors);
            }
        }
    }

    pub(super) fn held<'a>(&'a self, bus: &'a HypercolorBus) -> HeldColors<'a> {
        if self.phase == Phase::Idle {
            HeldColors::Published(bus.frame_lane().borrow())
        } else {
            HeldColors::Incoming(&self.incoming)
        }
    }

    /// Blend the scene's colors in `zones` for publication, or the held ones
    /// when this frame has none of its own, and say whether the colors to
    /// publish were made here. `sampled` is whether the whole scene was
    /// sampled as it is now.
    pub(super) fn publish(
        &mut self,
        fade: Option<&SceneFade>,
        holds: bool,
        sampled: bool,
        zones: &mut Vec<ZoneColors>,
    ) -> bool {
        if self.phase == Phase::Idle {
            return false;
        }
        if holds {
            zones.clone_from(&self.incoming);
        } else {
            self.incoming.clone_from(zones);
        }
        if sampled {
            self.stale.clear();
        }
        let Some(fade) = fade else {
            if sampled {
                self.phase = Phase::Idle;
            }
            return true;
        };
        if self.base.is_empty() {
            return true;
        }
        for (index, zone) in zones.iter_mut().enumerate() {
            if !self.fading.include(&zone.zone_id) {
                continue;
            }
            // Outputs mostly keep their place from one frame to the next.
            let is_base = |base: &&ZoneColors| base.zone_id == zone.zone_id;
            let base = self.base.get(index).filter(is_base);
            let base = base.or_else(|| self.base.iter().find(is_base));
            let from = base.map_or(&[][..], |base| &base.colors);
            for (index, color) in zone.colors.iter_mut().enumerate() {
                *color = fade.blend(from.get(index).copied().unwrap_or_default(), *color);
            }
        }
        true
    }

    /// The colors to route in place of the published ones.
    pub(crate) fn routed(&self) -> Option<&[ZoneColors]> {
        (self.phase != Phase::Idle).then_some(self.incoming.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use hypercolor_core::bus::HypercolorBus;
    use hypercolor_core::device::SceneFade;
    use hypercolor_core::scene::{TransitionIdentity, TransitionScope};
    use hypercolor_types::event::{FrameData, ZoneColors};
    use hypercolor_types::scene::{ColorInterpolation, SceneId};

    use super::{LedTransition, SceneRuntimeSnapshot};

    const BLUE: [u8; 3] = [0, 0, 255];
    const GREEN: [u8; 3] = [0, 255, 0];

    fn lit(color: [u8; 3]) -> Vec<ZoneColors> {
        vec![ZoneColors {
            zone_id: "sconces".into(),
            colors: vec![color],
        }]
    }

    /// The frames after a transition show the scene's own colors, even with
    /// nothing fresh to sample: without them the last blend would stay up. One
    /// that was cut has none to show and holds that blend. Neither depends on
    /// which scene is on top, which a scene of some zones need not be.
    #[test]
    fn the_frames_after_a_transition_show_what_arrived_with_it() {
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
        let arrived = Some((fade.transition, TransitionScope::WholeRig));
        for (arrived_transition, arrives) in [(arrived, true), (None, false)] {
            let bus = HypercolorBus::new();
            let publish = |zones: &[ZoneColors]| {
                bus.frame_lane()
                    .send_replace(FrameData::new(zones.to_vec(), 1, 0));
            };
            publish(&lit(BLUE));
            let running = SceneRuntimeSnapshot::default();
            let mut transition = LedTransition::default();
            assert!(transition.observe(Some(&fade), &running, &bus));
            let mut zones = lit(GREEN);
            assert!(transition.publish(Some(&fade), false, true, &mut zones));
            let blend = zones.clone();
            assert_ne!(blend, lit(GREEN));
            publish(&blend);

            let over = SceneRuntimeSnapshot {
                arrived_transition,
                ..SceneRuntimeSnapshot::default()
            };
            let cut = transition.observe(None, &over, &bus);
            assert_eq!(cut, !arrives, "samples of a look that is gone");
            for _ in 0..2 {
                // A sample of the abandoned look lands late.
                transition.salvage(false, &lit(GREEN), &bus);
                assert!(transition.publish(None, true, false, &mut zones));
                assert_eq!(zones, if arrives { lit(GREEN) } else { blend.clone() });
            }
            zones = lit(BLUE);
            assert!(transition.publish(None, false, true, &mut zones));
            assert!(
                !transition.publish(None, true, false, &mut zones),
                "settled"
            );
        }
    }
}
