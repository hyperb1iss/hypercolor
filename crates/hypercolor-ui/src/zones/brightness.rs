//! One zone's brightness while a slider drags it.
//!
//! A drag writes as it goes, so the lights follow the thumb, and the scene
//! catches up a moment behind. The slider shows the drag's own value until
//! every write it sent has been answered, so the thumb never jumps back to
//! a value the drag already left; after that the scene's value is the one
//! shown again. Once the drag has come to rest and every write it sent has
//! landed, it names one step, from where it began to where it ended, which
//! is what Studio's history records. History only records that step: the
//! drag's own writes already put the value there, so nothing a step does
//! can pull the lights back from a newer drag. A drag with a refused write
//! names no step and gives the slider back to the scene.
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

/// What an answer, or the drag coming to rest, hands the slider's owner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DragNews {
    /// The finished drag's one step, for history.
    pub step: Option<BrightnessStep>,
    /// The drag's first refused write: worth saying once, and reading the
    /// scene again for, however many writes of the drag fail after it.
    pub refused: bool,
}

/// One zone's brightness drag: where it began, the value it holds ahead
/// of the scene, and the writes it has out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BrightnessDrag {
    /// The zone everything below belongs to.
    zone_id: Option<String>,
    /// Where the running drag began; `None` between drags.
    origin: Option<f32>,
    /// The drag has come to rest and waits for its writes to be answered.
    resting: bool,
    /// A write of the running drag was refused.
    refused: bool,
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
    /// one ended even before the scene has caught up. A drag still waiting
    /// on its writes picks up again rather than starting a second step.
    pub fn input(&mut self, zone_id: &str, confirmed: f32, value: f32) {
        if !self.owns(zone_id) {
            *self = Self {
                zone_id: Some(zone_id.to_owned()),
                ..Self::default()
            };
        }
        if self.origin.is_none() {
            self.origin = Some(self.held.unwrap_or(confirmed));
            self.refused = false;
        }
        self.resting = false;
        self.held = Some(value);
    }

    /// The drag came to rest on the value it shows. Its step comes out here
    /// when every write it sent has already landed, or later from
    /// [`Self::answered`]. Resting a drag that rests already, or none,
    /// names nothing.
    pub fn rest(&mut self) -> DragNews {
        if self.origin.is_none() || self.resting {
            return DragNews::default();
        }
        self.resting = true;
        DragNews {
            step: self.finish(),
            refused: false,
        }
    }

    /// A write of `value` went out for `zone_id`.
    pub fn sent(&mut self, zone_id: &str, value: f32) {
        if self.owns(zone_id) {
            self.sent = Some(value);
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// A write for `zone_id` was answered: it landed, or it was refused
    /// (an error, or no answer in time).
    pub fn answered(&mut self, zone_id: &str, landed: bool) -> DragNews {
        if !self.owns(zone_id) {
            return DragNews::default();
        }
        self.in_flight = self.in_flight.saturating_sub(1);
        let first_refusal = !landed && !self.refused;
        if !landed {
            self.refused = true;
            // A refusal after the drag ended hands the slider back too.
            if self.origin.is_none() {
                self.held = None;
            }
        }
        DragNews {
            step: self.finish(),
            refused: first_refusal,
        }
    }

    /// The scene's value for `zone_id` moved. It is shown again once the
    /// drag is over and the scene has answered everything the drag held:
    /// a scene read that lands between two writes is already old.
    pub fn reconcile(&mut self, zone_id: &str) {
        if !self.owns(zone_id) || self.dragging() || self.in_flight > 0 {
            return;
        }
        if self.all_sent() {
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

    /// Whether a drag is running or waits on its writes.
    #[must_use]
    pub fn dragging(&self) -> bool {
        self.origin.is_some()
    }

    /// End a resting drag once nothing of it is out: its step when every
    /// write landed and it moved the zone, nothing when a write was
    /// refused, in which case the slider shows the scene again.
    fn finish(&mut self) -> Option<BrightnessStep> {
        if !self.resting || self.in_flight > 0 {
            return None;
        }
        if self.refused {
            self.origin = None;
            self.resting = false;
            self.held = None;
            return None;
        }
        // The drag's last value has not gone out yet; its write will.
        if !self.all_sent() {
            return None;
        }
        let from = self.origin.take()?;
        self.resting = false;
        let to = self.held?;
        let zone_id = self.zone_id.clone()?;
        (!same_brightness(from, to)).then_some(BrightnessStep { zone_id, from, to })
    }

    fn all_sent(&self) -> bool {
        match (self.held, self.sent) {
            (Some(held), Some(sent)) => same_brightness(held, sent),
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    fn owns(&self, zone_id: &str) -> bool {
        self.zone_id.as_deref() == Some(zone_id)
    }
}

/// Whether `key` steps a range input, so holding it down repeats changes.
#[must_use]
pub fn steps_slider(key: &str) -> bool {
    matches!(
        key,
        "ArrowLeft"
            | "ArrowRight"
            | "ArrowUp"
            | "ArrowDown"
            | "PageUp"
            | "PageDown"
            | "Home"
            | "End"
    )
}

/// When a slider's drag has come to rest.
///
/// A pointer says `change` once, as it lets go, but a held key says it on
/// every repeat, and waits longer before its first repeat than any settle
/// time. So a change rests only after the settle time passes with no
/// other, and never while a key that steps the slider is down. A
/// `ValueSlider` waits out the settle time itself before it commits, and
/// its commits pass through unless a key is down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestGate {
    /// A change waits to rest.
    waiting: bool,
    key_held: bool,
}

impl RestGate {
    /// The slider changed. Whether to start the settle time now.
    pub fn change(&mut self) -> bool {
        self.waiting = true;
        !self.key_held
    }

    /// The slider committed after its own settle time. Whether the drag
    /// rests now.
    pub fn commit(&mut self) -> bool {
        self.waiting = self.key_held;
        !self.key_held
    }

    /// A key that steps the slider went down (`true`), or came up or lost
    /// focus (`false`). Whether a change waited for that, so the settle
    /// time starts now.
    pub fn hold_key(&mut self, held: bool) -> bool {
        let released = self.key_held && !held;
        self.key_held = held;
        released && self.waiting
    }

    /// The settle time passed. Whether the drag rests now.
    pub fn due(&mut self) -> bool {
        !self.key_held && std::mem::take(&mut self.waiting)
    }

    /// The slider is going away, or steers another zone now: nothing waits.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}
