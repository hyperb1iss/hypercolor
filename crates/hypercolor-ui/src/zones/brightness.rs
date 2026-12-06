//! One zone's brightness while a slider drags it.
//!
//! A drag writes as it goes, so the lights follow the thumb, and the scene
//! catches up a moment behind. The slider shows the drag's own value until
//! every write it sent has been answered, so the thumb never jumps back to
//! a value the drag already left; after that the scene's value is the one
//! shown again. When the drag comes to rest it names one step, from where
//! it began to where it ended, which is what Studio's history records.
//! Kept Leptos-free for tests.

/// Brightness as a slider and its readout show it: a whole percent.
#[must_use]
pub fn brightness_percent(brightness: f32) -> u8 {
    // The clamp holds the product inside 0..=100, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let percent = (brightness.clamp(0.0, 1.0) * 100.0).round() as u8;
    percent
}

/// The brightness a whole percent names.
#[must_use]
pub fn brightness_from_percent(percent: u8) -> f32 {
    f32::from(percent.min(100)) / 100.0
}

/// Whether two brightness values read the same on a slider.
#[must_use]
pub fn same_brightness(left: f32, right: f32) -> bool {
    brightness_percent(left) == brightness_percent(right)
}

/// The one step a finished drag took.
#[derive(Debug, Clone, PartialEq)]
pub struct BrightnessStep {
    pub zone_id: String,
    /// The brightness the drag began from.
    pub from: f32,
    /// The brightness it came to rest on.
    pub to: f32,
}

/// One zone's brightness drag: where it began, the value it holds ahead
/// of the scene, and the writes it has out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BrightnessDrag {
    /// The zone everything below belongs to.
    zone_id: Option<String>,
    /// Where the running drag began; `None` between drags.
    origin: Option<f32>,
    /// The value shown ahead of the scene.
    held: Option<f32>,
    /// The last value a write went out with.
    sent: Option<f32>,
    /// Writes sent and not answered yet.
    in_flight: u32,
}

impl BrightnessDrag {
    /// The drag passed through `value` on `zone_id`, whose scene value is
    /// `confirmed`. The first value of a drag begins it from what the
    /// slider showed, so a drag right after another one starts where that
    /// one ended even before the scene has caught up.
    pub fn input(&mut self, zone_id: &str, confirmed: f32, value: f32) {
        if !self.owns(zone_id) {
            *self = Self {
                zone_id: Some(zone_id.to_owned()),
                ..Self::default()
            };
        }
        if self.origin.is_none() {
            self.origin = Some(self.held.unwrap_or(confirmed));
        }
        self.held = Some(value);
    }

    /// The drag came to rest on `value`. The step it took, once, when it
    /// moved the zone at all; a drag that ends where it began took none.
    pub fn settle(&mut self, value: f32) -> Option<BrightnessStep> {
        let zone_id = self.zone_id.clone()?;
        let from = self.origin.take()?;
        self.held = Some(value);
        (!same_brightness(from, value)).then_some(BrightnessStep {
            zone_id,
            from,
            to: value,
        })
    }

    /// A write of `value` went out for `zone_id`.
    pub fn sent(&mut self, zone_id: &str, value: f32) {
        if self.owns(zone_id) {
            self.sent = Some(value);
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// A write for `zone_id` was answered. One that failed gives the
    /// scene's value back to the slider, unless a drag is still running.
    pub fn answered(&mut self, zone_id: &str, landed: bool) {
        if !self.owns(zone_id) {
            return;
        }
        self.in_flight = self.in_flight.saturating_sub(1);
        if !landed && !self.dragging() {
            self.held = None;
        }
    }

    /// The scene's value for `zone_id` moved. It is shown again once the
    /// drag is over and the scene has answered everything the drag held:
    /// a scene read that lands between two writes is already old.
    pub fn reconcile(&mut self, zone_id: &str) {
        if !self.owns(zone_id) || self.dragging() || self.in_flight > 0 {
            return;
        }
        let all_sent = match (self.held, self.sent) {
            (Some(held), Some(sent)) => same_brightness(held, sent),
            (Some(_), None) => false,
            (None, _) => true,
        };
        if all_sent {
            self.held = None;
        }
    }

    /// What a slider on `zone_id` shows when the scene says `confirmed`.
    #[must_use]
    pub fn shown(&self, zone_id: &str, confirmed: f32) -> f32 {
        if self.owns(zone_id) {
            self.held.unwrap_or(confirmed)
        } else {
            confirmed
        }
    }

    /// Whether a drag is running.
    #[must_use]
    pub fn dragging(&self) -> bool {
        self.origin.is_some()
    }

    fn owns(&self, zone_id: &str) -> bool {
        self.zone_id.as_deref() == Some(zone_id)
    }
}
