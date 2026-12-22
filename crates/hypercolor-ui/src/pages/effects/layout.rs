//! How the Effects page divides the room it has.
//!
//! The page sits beside a sidebar and inside whatever window it was given,
//! so its columns follow the measured size of its own body rather than the
//! viewport. Two columns appear only where a usable grid and a usable
//! preview both fit; anywhere narrower the page shows one of them at a time
//! (see [`super::phone_view`]).

/// The narrowest grid worth browsing: two cards side by side.
pub const GRID_MIN: f64 = 372.0;
/// The room a resize handle takes between two columns.
pub const HANDLE: f64 = 12.0;
/// The narrowest preview column.
pub const DETAIL_MIN: f64 = 360.0;
/// The narrowest and widest preview column the page picks by itself, room
/// allowing. The controls under it flow into two columns from the lower
/// one up.
pub const DETAIL_AUTO_MIN: f64 = 412.0;
pub const DETAIL_AUTO_MAX: f64 = 760.0;
/// The most of the page the preview column takes by itself, so a wide
/// canvas does not crowd out the grid.
const DETAIL_AUTO_SHARE: f64 = 0.5;
/// The narrowest and widest controls column beside the preview.
pub const CONTROLS_MIN: f64 = 280.0;
pub const CONTROLS_MAX: f64 = 640.0;
/// The controls column's width until a person drags it.
pub const CONTROLS_AUTO: f64 = 320.0;
/// The height kept for controls under the preview.
const CONTROLS_ROOM: f64 = 300.0;
/// What the preview column holds besides the picture: the preset strip and
/// the gap below it.
const PRESET_STRIP: f64 = 70.0;
/// The least height worth scrolling controls in under a preview that stays
/// put.
const PINNED_CONTROLS_ROOM: f64 = 230.0;

/// The measured size of the page's body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Space {
    pub width: f64,
    pub height: f64,
}

impl Space {
    /// Whether the grid and the preview fit next to each other.
    #[must_use]
    pub fn fits_two_columns(self) -> bool {
        self.width >= GRID_MIN + HANDLE + DETAIL_MIN
    }

    /// Whether the controls can also have a column of their own.
    #[must_use]
    pub fn fits_three_columns(self) -> bool {
        self.width >= GRID_MIN + HANDLE + DETAIL_MIN + HANDLE + CONTROLS_MIN
    }

    /// The width of a separate controls column, `chosen` being where a
    /// person dragged it.
    #[must_use]
    pub fn controls_width(self, chosen: Option<f64>) -> f64 {
        let (low, high) = self.controls_range();
        chosen.unwrap_or(CONTROLS_AUTO).clamp(low, high)
    }

    /// How narrow and how wide a separate controls column may be dragged.
    #[must_use]
    pub fn controls_range(self) -> (f64, f64) {
        let room = self.width - GRID_MIN - HANDLE - DETAIL_MIN - HANDLE;
        (CONTROLS_MIN, room.clamp(CONTROLS_MIN, CONTROLS_MAX))
    }

    /// The width of the preview column. `beside` is what a separate
    /// controls column takes, or `None` while the controls sit under the
    /// preview.
    ///
    /// Until a person drags it, the picture gets the height left once the
    /// controls below it have a useful amount, so a tall window shows a
    /// larger picture and a short one keeps the controls on screen.
    #[must_use]
    pub fn detail_width(self, aspect: f64, chosen: Option<f64>, beside: Option<f64>) -> f64 {
        let (low, high) = self.detail_range(beside);
        let wanted = chosen.unwrap_or_else(|| {
            let below = if beside.is_some() { 0.0 } else { CONTROLS_ROOM };
            let picture = self.height - PRESET_STRIP - below;
            (picture * aspect)
                .min(self.width * DETAIL_AUTO_SHARE)
                .clamp(DETAIL_AUTO_MIN, DETAIL_AUTO_MAX)
        });
        wanted.clamp(low, high)
    }

    /// How narrow and how wide the preview column may be dragged.
    #[must_use]
    pub fn detail_range(self, beside: Option<f64>) -> (f64, f64) {
        let taken = GRID_MIN + HANDLE + beside.map_or(0.0, |controls| controls + HANDLE);
        (DETAIL_MIN, (self.width - taken).max(DETAIL_MIN))
    }

    /// Whether a preview across the whole width can stay in view while the
    /// controls scroll beneath it.
    #[must_use]
    pub fn pins_preview(self, aspect: f64) -> bool {
        aspect > 0.0 && self.height - self.width / aspect - PRESET_STRIP >= PINNED_CONTROLS_ROOM
    }
}

/// The aspect of a `(width, height)` canvas.
#[must_use]
pub fn aspect((width, height): (u32, u32)) -> f64 {
    f64::from(width.max(1)) / f64::from(height.max(1))
}
