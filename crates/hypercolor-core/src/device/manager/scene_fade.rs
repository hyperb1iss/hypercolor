//! Scene transitions on the physical LEDs.
//!
//! The router is where a frame's outputs become a device's LEDs, so a
//! transition blends there: each LED moves from the color it showed when the
//! transition began to the one the incoming scene gives it, whatever either
//! scene calls the output that drives it.

use hypercolor_types::canvas::Rgb;
use hypercolor_types::scene::{ColorInterpolation, UnassignedBehavior};

use super::BackendManager;
use crate::device::output_queue::{DeviceStagingBuffer, LedFrame};
use crate::scene::{TransitionIdentity, interpolate_color};

const BLACK: [u8; 3] = [0, 0, 0];

/// One frame of a scene transition.
#[derive(Debug, Clone)]
pub struct SceneFade {
    pub transition: TransitionIdentity,
    /// Eased progress: every LED shows its old color at 0 and its new one
    /// at 1.
    pub progress: f32,
    pub color_interpolation: ColorInterpolation,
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

/// How the active scene treats the LEDs beyond the colors of its outputs.
#[derive(Debug, Default)]
pub(super) struct SceneLeds {
    fade: Option<SceneFade>,
    unassigned: UnassignedBehavior,
    /// Whether the running transition's unassigned outputs show the zone they
    /// follow.
    following: bool,
}

impl SceneLeds {
    /// Whether an unassigned output shows the `colors` of the zone it follows
    /// outright instead of fading to them: from the first color the zone
    /// gives it once the fade moves, whatever it gives after that.
    pub(super) fn follows_at_once(&mut self, colors: &[[u8; 3]]) -> bool {
        self.following |= matches!(self.unassigned, UnassignedBehavior::Fallback(_))
            && self.fade.as_ref().is_some_and(|fade| fade.progress > 0.0)
            && colors.iter().any(|color| *color != BLACK);
        self.following
    }
}

impl BackendManager {
    /// Set the transition the next scene frames are part of, and what the
    /// scene does with the LEDs it leaves unassigned. A transition the router
    /// has not seen starts from the colors on the LEDs. An LED nothing has
    /// written yet has none to fade from and shows its new color at once. A
    /// static frame, such as the off color, ends a transition, so one that
    /// resumes starts from that color.
    pub fn set_scene_fade(&mut self, fade: Option<SceneFade>, unassigned: &UnassignedBehavior) {
        let current = self.scene_leds.fade.as_ref().map(|fade| fade.transition);
        if fade
            .as_ref()
            .is_some_and(|fade| current != Some(fade.transition))
        {
            self.output.begin_fade();
            self.scene_leds.following = false;
        }
        self.scene_leds.fade = fade;
        self.scene_leds.unassigned.clone_from(unassigned);
    }

    pub(super) fn end_scene_fade(&mut self) {
        self.scene_leds.fade = None;
    }
}

impl DeviceStagingBuffer {
    /// Turn the colors a scene's outputs wrote into the ones the LEDs show:
    /// under `Hold` an LED no output wrote keeps its color, and a transition
    /// blends every LED from its base.
    pub(super) fn apply_scene(&mut self, scene: &SceneLeds) {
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
        let led_count = self.output.len().max(shown);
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
                target = fade.blend_led(base, target);
            }
            self.output[led] = target.0;
            self.scale_written_range(led, led + 1, target.1);
        }
        written.clear();
        self.written_ranges = written;
        self.mark_written_range(0, led_count);
    }

    /// Leave `start..end` out of the transition: the LEDs show what was just
    /// written to them.
    pub(super) fn skip_fade(&mut self, start: usize, end: usize) {
        let base = &mut self.fade_base;
        let end = end.min(base.colors.len());
        base.scale.resize(base.scale.len().max(end), 1.0);
        for led in start..end {
            base.colors[led] = self.output[led];
            base.scale[led] = self.led_scale.get(led).copied().unwrap_or(1.0);
        }
    }
}

impl LedFrame {
    fn led(&self, index: usize) -> Option<([u8; 3], f32)> {
        let scale = self.scale.get(index).copied().unwrap_or(1.0);
        self.colors.get(index).map(|color| (*color, scale))
    }
}
