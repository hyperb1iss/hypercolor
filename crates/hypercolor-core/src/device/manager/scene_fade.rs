//! Scene transitions on the physical LEDs.
//!
//! The router is where a frame's outputs become a device's LEDs, so a
//! transition blends there: each LED moves from the color it showed when the
//! transition began to the one the incoming scene gives it, whatever either
//! scene calls the output that drives it.
//!
//! A transition that moves part of the rig leaves the other LEDs out, one by
//! one: an LED goes with the output that wrote it last, so a device that two
//! zones share fades only where it should.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use hypercolor_types::canvas::Rgb;
use hypercolor_types::scene::{ColorInterpolation, UnassignedBehavior, Zone};

use super::routing::routed_range;
use super::{BackendDeviceKey, BackendManager};
use crate::device::output_queue::{DeviceStagingBuffer, LedFade, LedFrame};
use crate::scene::{TransitionIdentity, TransitionScope, interpolate_color};
use crate::spatial::is_led_sampled_zone;

const BLACK: [u8; 3] = [0, 0, 0];

/// One frame of a scene transition.
#[derive(Debug, Clone)]
pub struct SceneFade {
    pub transition: TransitionIdentity,
    /// Eased progress: every LED shows its old color at 0 and its new one
    /// at 1.
    pub progress: f32,
    pub color_interpolation: ColorInterpolation,
    /// The part of the rig that fades.
    pub scope: TransitionScope,
}

impl SceneFade {
    /// The color `progress` of the way from `from` to `to`.
    #[must_use]
    pub fn blend(&self, from: [u8; 3], to: [u8; 3]) -> [u8; 3] {
        self.mix(from, to, self.progress)
    }

    /// `from` and `to` in shares of `1 - share` and `share`. The ends, and a
    /// color that does not change, are exact.
    fn mix(&self, from: [u8; 3], to: [u8; 3], share: f32) -> [u8; 3] {
        if from == to || share <= 0.0 {
            return from;
        }
        if share >= 1.0 {
            return to;
        }
        let mixed = interpolate_color(
            &Rgb::new(from[0], from[1], from[2]).to_linear(),
            &Rgb::new(to[0], to[1], to[2]).to_linear(),
            share,
            &self.color_interpolation,
        )
        .to_encoded();
        [mixed.r, mixed.g, mixed.b]
    }

    /// Blend one LED's color and the zone brightness it shows at. Each color
    /// has the share of the light it gives at this point of the fade, so a
    /// color fades in or out at its own scene's brightness and never shows
    /// brighter than that scene did.
    fn blend_led(&self, from: ([u8; 3], f32), to: ([u8; 3], f32)) -> ([u8; 3], f32) {
        let progress = self.progress.clamp(0.0, 1.0);
        let incoming = to.1 * progress;
        let scale = from.1.mul_add(1.0 - progress, incoming);
        let share = if scale > 0.0 {
            incoming / scale
        } else {
            progress
        };
        (self.mix(from.0, to.0, share), scale)
    }
}

/// The outputs and LEDs of a transition that moves part of the rig, kept
/// until the scene's zones, the device mappings, or the scope change.
#[derive(Debug)]
struct ScopedLeds {
    scope: TransitionScope,
    zones: Arc<[Zone]>,
    mapping_generation: u64,
    /// Whether the zone that holds each output is in the scope.
    outputs: HashMap<String, bool>,
    /// The LEDs the scope's zones hold on each device, lit or not: those of a
    /// zone that renders nothing are written as unassigned ones or not at all.
    leds: HashMap<BackendDeviceKey, Vec<Range<usize>>>,
}

impl ScopedLeds {
    fn is_for(
        &self,
        scope: &TransitionScope,
        zones: &Arc<[Zone]>,
        mapping_generation: u64,
    ) -> bool {
        Arc::ptr_eq(&self.zones, zones)
            && self.mapping_generation == mapping_generation
            && self.scope == *scope
    }
}

/// How the active scene treats the LEDs beyond the colors of its outputs.
#[derive(Debug, Default)]
pub(super) struct SceneLeds {
    fade: Option<SceneFade>,
    /// Whose LEDs fade, when not all of them do.
    scoped: Option<ScopedLeds>,
    unassigned: UnassignedBehavior,
    /// Whether the running transition's unassigned outputs show the zone they
    /// follow.
    following: bool,
}

impl SceneLeds {
    /// How the LEDs `output_id` is about to write take part in the
    /// transition. `unassigned` is whether no zone holds the output.
    ///
    /// An unassigned output that follows a zone shows that zone outright
    /// instead of fading to it, from the first color the zone gives it once
    /// the fade moves. Until then it goes with the zone whose picture it
    /// shows, or with the rest of what no zone holds.
    pub(super) fn led_fade(
        &mut self,
        output_id: &str,
        unassigned: bool,
        colors: &[[u8; 3]],
    ) -> LedFade {
        let Some(fade) = &self.fade else {
            return LedFade::Unclaimed;
        };
        if !unassigned {
            let held = self.scoped.as_ref().and_then(|scoped| {
                let joins = scoped.outputs.get(output_id)?;
                Some(if *joins {
                    LedFade::Joins
                } else {
                    LedFade::StaysOut
                })
            });
            return held.unwrap_or_default();
        }
        let UnassignedBehavior::Fallback(followed) = &self.unassigned else {
            return LedFade::Unclaimed;
        };
        self.following |= fade.progress > 0.0 && colors.iter().any(|color| *color != BLACK);
        if self.following {
            LedFade::StaysOut
        } else if fade.scope.includes(*followed) {
            LedFade::Joins
        } else {
            LedFade::Unclaimed
        }
    }

    /// Which LEDs of `device` take part when no output of a zone wrote them:
    /// all of them when the rig does, and otherwise the ones a zone of the
    /// scope holds.
    fn unclaimed(&self, device: &BackendDeviceKey) -> (bool, &[Range<usize>]) {
        match &self.scoped {
            None => (true, &[]),
            Some(scoped) => (
                scoped.scope.includes_rig(),
                scoped.leds.get(device).map_or(&[], Vec::as_slice),
            ),
        }
    }
}

impl BackendManager {
    /// Set the transition the next scene frames are part of, and what the
    /// scene does with the LEDs it leaves unassigned. A transition the router
    /// has not seen starts from the colors on the LEDs. An LED nothing has
    /// written yet has none to fade from and shows its new color at once. A
    /// static frame, such as the off color, ends a transition, so one that
    /// resumes starts from that color.
    ///
    /// `zones` are the scene's, and say whose LEDs a transition that moves
    /// part of the rig leaves out.
    pub fn set_scene_fade(
        &mut self,
        fade: Option<SceneFade>,
        unassigned: &UnassignedBehavior,
        zones: &Arc<[Zone]>,
    ) {
        let current = self.scene_leds.fade.as_ref().map(|fade| fade.transition);
        if fade
            .as_ref()
            .is_some_and(|fade| current != Some(fade.transition))
        {
            self.output.begin_fade();
            self.scene_leds.following = false;
        }
        let scope = fade.as_ref().map(|fade| &fade.scope);
        let scope = scope.filter(|scope| **scope != TransitionScope::WholeRig);
        let generation = self.routing_mapping_generation;
        let scoped = self.scene_leds.scoped.take();
        self.scene_leds.scoped = scope.map(|scope| {
            scoped
                .filter(|scoped| scoped.is_for(scope, zones, generation))
                .unwrap_or_else(|| self.scoped_leds(scope, zones))
        });
        self.scene_leds.fade = fade;
        self.scene_leds.unassigned.clone_from(unassigned);
    }

    fn scoped_leds(&self, scope: &TransitionScope, zones: &Arc<[Zone]>) -> ScopedLeds {
        let mut outputs = HashMap::new();
        let mut leds = HashMap::<_, Vec<_>>::new();
        for zone in zones.iter().filter(|zone| zone.display_target.is_none()) {
            let joins = scope.includes(zone.id);
            for output in zone
                .layout
                .zones
                .iter()
                .filter(|output| is_led_sampled_zone(output))
            {
                outputs.insert(output.id.clone(), joins);
                if joins && let Some(mapping) = self.device_map.get(&output.device_id) {
                    let driven = routed_range(output, mapping)
                        .map_or(0..usize::MAX, |range| range.start..range.end());
                    leds.entry((mapping.backend_id.clone(), mapping.device_id))
                        .or_default()
                        .push(driven);
                }
            }
        }
        ScopedLeds {
            scope: scope.clone(),
            zones: Arc::clone(zones),
            mapping_generation: self.routing_mapping_generation,
            outputs,
            leds,
        }
    }

    pub(super) fn end_scene_fade(&mut self) {
        self.scene_leds.fade = None;
    }
}

impl DeviceStagingBuffer {
    /// Turn the colors a scene's outputs wrote into the ones the LEDs show:
    /// under `Hold` an LED no output wrote keeps its color, and a transition
    /// blends every LED that takes part from its base. One that does not
    /// shows its target, which becomes its base in case it joins later.
    pub(super) fn apply_scene(&mut self, scene: &SceneLeds, device: &BackendDeviceKey) {
        let holds = matches!(scene.unassigned, UnassignedBehavior::Hold);
        if scene.fade.is_none() && !holds {
            return;
        }
        // LEDs the frame no longer reaches still show their last color, up to
        // the length of a device that says how long it is.
        let shown = match self.required_len {
            0 => self.shown.colors.len(),
            physical => self.shown.colors.len().min(physical),
        };
        let (every_unclaimed, held) = scene.unclaimed(device);
        let reach = if holds || every_unclaimed {
            shown
        } else {
            held.iter()
                .map(|range| range.end)
                .max()
                .unwrap_or(0)
                .min(shown)
        };
        let led_count = self.output.len().max(reach);
        self.output.resize(led_count, BLACK);
        let mut written = std::mem::take(&mut self.written_ranges);
        for led in 0..led_count {
            let mut target = (
                self.output[led],
                self.led_scale.get(led).copied().unwrap_or(1.0),
            );
            if holds
                && !written.iter().any(|range| range.contains(&led))
                && let Some(shown) = self.shown.led(led)
            {
                target = shown;
            }
            if let Some(fade) = scene.fade.as_ref()
                && let Some(base) = self.fade_base.led(led)
            {
                let joins = match self.led_fade.get(led).copied().unwrap_or_default() {
                    LedFade::Joins => true,
                    LedFade::StaysOut => false,
                    LedFade::Unclaimed => {
                        every_unclaimed || held.iter().any(|range| range.contains(&led))
                    }
                };
                if joins {
                    target = fade.blend_led(base, target);
                } else {
                    self.fade_base.set_led(led, target);
                }
            }
            self.output[led] = target.0;
            self.scale_written_range(led, led + 1, target.1);
        }
        written.clear();
        self.written_ranges = written;
        self.mark_written_range(0, led_count);
    }

    /// Record how the LEDs just written to `start..end` take part in the
    /// transition, over what an earlier write to them said. The lane stays
    /// empty until an output says anything.
    pub(super) fn fade_written_range(&mut self, start: usize, end: usize, fade: LedFade) {
        if start >= end || (self.led_fade.is_empty() && fade == LedFade::Unclaimed) {
            return;
        }
        if self.led_fade.len() < end {
            self.led_fade.resize(end, LedFade::Unclaimed);
        }
        self.led_fade[start..end].fill(fade);
    }
}

impl LedFrame {
    fn led(&self, index: usize) -> Option<([u8; 3], f32)> {
        let scale = self.scale.get(index).copied().unwrap_or(1.0);
        self.colors.get(index).map(|color| (*color, scale))
    }

    /// Replace an LED the frame has.
    fn set_led(&mut self, index: usize, (color, scale): ([u8; 3], f32)) {
        let Some(slot) = self.colors.get_mut(index) else {
            return;
        };
        *slot = color;
        if self.scale.len() <= index {
            self.scale.resize(index + 1, 1.0);
        }
        self.scale[index] = scale;
    }
}
