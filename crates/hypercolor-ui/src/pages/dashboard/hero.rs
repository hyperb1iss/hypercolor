//! Sizing rules for the dashboard's hero row: the live preview, with
//! Favorites beside it at the same height or below it.
//!
//! The rules read the row and the page area as measured, never the window,
//! so the sidebar can take its share without the row knowing.

/// The narrowest the preview gets beside Favorites.
pub const MIN_PREVIEW_WIDTH: f64 = 360.0;
const MAX_PREVIEW_WIDTH: f64 = 2400.0;
/// What Favorites and the splitter always keep of the row.
const FAVORITES_AND_HANDLE_WIDTH: f64 = 340.0;
/// Below this the two panes would each be too narrow, so they stack.
const STACK_BELOW: f64 = 760.0;
/// The preview's share of the row until someone drags the splitter.
const PREVIEW_SHARE: f64 = 0.6;
/// The row's share of the page area, which leaves the panel under it in
/// view, and the least height worth sharing.
const HERO_SHARE: f64 = 0.72;
const MIN_HERO_HEIGHT: f64 = 420.0;

/// Whether Favorites goes below the preview in a row this wide.
#[must_use]
pub fn stacked(available: f64) -> bool {
    available < STACK_BELOW
}

/// The widest the preview gets beside Favorites.
#[must_use]
pub fn max_preview_width(available: f64) -> f64 {
    (available - FAVORITES_AND_HANDLE_WIDTH).clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH)
}

/// The preview's width beside Favorites: the width someone `chose` with the
/// splitter, or its share of the row, inside what the row allows. A choice
/// too wide for this row is kept for a wider one.
#[must_use]
pub fn preview_width(chose: Option<f64>, available: f64) -> f64 {
    chose
        .unwrap_or(available * PREVIEW_SHARE)
        .clamp(MIN_PREVIEW_WIDTH, max_preview_width(available))
}

/// The tallest the row gets in a page area `page_height` tall.
#[must_use]
pub fn max_height(page_height: f64) -> f64 {
    (page_height * HERO_SHARE).max(MIN_HERO_HEIGHT)
}
