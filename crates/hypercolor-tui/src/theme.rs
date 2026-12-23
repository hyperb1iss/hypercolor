//! Theme accessors for the Hypercolor TUI.
//!
//! Wraps `opaline` global theme state, providing strongly-typed helpers that
//! return `ratatui::style::Color` and `ratatui::style::Style` values for the
//! active theme's tokens. Every color the TUI chooses comes from here, so the
//! theme picker recolors the whole screen.

use ratatui::style::{Color, Modifier, Style};

/// Initialize the global Opaline theme.
///
/// If `theme_name` is `Some`, loads that theme by name; otherwise defaults to
/// `"silkcircuit-neon"`.
pub fn initialize(theme_name: Option<&str>) {
    let name = theme_name.unwrap_or("silkcircuit-neon");
    if let Err(e) = opaline::load_theme_by_name(name) {
        tracing::warn!("Failed to load theme {name:?}: {e}, using default");
    }
}

// ── Color accessors ─────────────────────────────────────────────────────────

pub(crate) fn rgb_from_token(token: &str) -> (u8, u8, u8) {
    let c = opaline::current().color(token);
    (c.r, c.g, c.b)
}

fn color_from_token(token: &str) -> Color {
    let (r, g, b) = rgb_from_token(token);
    Color::Rgb(r, g, b)
}

/// Primary accent.
#[must_use]
pub fn accent_primary() -> Color {
    color_from_token("accent.primary")
}

/// Secondary accent.
#[must_use]
pub fn accent_secondary() -> Color {
    color_from_token("accent.secondary")
}

/// Tertiary accent, for values such as counts and authors.
#[must_use]
pub fn accent_tertiary() -> Color {
    color_from_token("accent.tertiary")
}

/// Primary text.
#[must_use]
pub fn text_primary() -> Color {
    color_from_token("text.primary")
}

/// Muted text.
#[must_use]
pub fn text_muted() -> Color {
    color_from_token("text.muted")
}

/// Base background.
#[must_use]
pub fn bg_base() -> Color {
    color_from_token("bg.base")
}

/// Panel background.
#[must_use]
pub fn bg_panel() -> Color {
    color_from_token("bg.panel")
}

/// Highlight background.
#[must_use]
pub fn bg_highlight() -> Color {
    color_from_token("bg.highlight")
}

/// Popup background, raised off the canvas.
#[must_use]
pub fn bg_elevated() -> Color {
    color_from_token("bg.elevated")
}

/// Lines around a pane without focus. Too faint for text in some themes.
#[must_use]
pub fn border() -> Color {
    color_from_token("border.unfocused")
}

/// Success green.
#[must_use]
pub fn success() -> Color {
    color_from_token("success")
}

/// Error red.
#[must_use]
pub fn error() -> Color {
    color_from_token("error")
}

/// Warning yellow.
#[must_use]
pub fn warning() -> Color {
    color_from_token("warning")
}

// ── Spectrum band colors ────────────────────────────────────────────────────

/// Bass spectrum color.
#[must_use]
pub fn spectrum_bass() -> Color {
    color_from_token("accent.tertiary")
}

/// Mid spectrum color.
#[must_use]
pub fn spectrum_mid() -> Color {
    color_from_token("warning")
}

/// Treble spectrum color.
#[must_use]
pub fn spectrum_treble() -> Color {
    color_from_token("accent.secondary")
}

// ── Style accessors ─────────────────────────────────────────────────────────

/// Style for focused borders — Neon Cyan fg.
#[must_use]
pub fn border_focused() -> Style {
    Style::default().fg(accent_secondary())
}

/// Style for unfocused borders — muted fg.
#[must_use]
pub fn border_unfocused() -> Style {
    Style::default().fg(border())
}

/// Title style — accent primary, bold.
#[must_use]
pub fn title_style() -> Style {
    Style::default()
        .fg(accent_primary())
        .add_modifier(Modifier::BOLD)
}

// ── Gradient utilities ─────────────────────────────────────────────────────

/// Linearly interpolate through a sequence of RGB color stops at position `t` (0.0..1.0).
#[must_use]
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn gradient_rgb(t: f32, stops: &[(u8, u8, u8)]) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let segments = (stops.len() - 1).max(1);
    let scaled = t * segments as f32;
    let idx = (scaled as usize).min(segments - 1);
    let frac = scaled - idx as f32;
    let (r1, g1, b1) = stops[idx];
    let (r2, g2, b2) = stops[(idx + 1).min(stops.len() - 1)];
    let lerp =
        |a: u8, b: u8, f: f32| -> u8 { (f32::from(a) + (f32::from(b) - f32::from(a)) * f) as u8 };
    (lerp(r1, r2, frac), lerp(g1, g2, frac), lerp(b1, b2, frac))
}

/// [`gradient_rgb`] as a terminal color.
#[must_use]
pub fn gradient_color(t: f32, stops: &[(u8, u8, u8)]) -> Color {
    let (r, g, b) = gradient_rgb(t, stops);
    Color::Rgb(r, g, b)
}

/// Title gradient: the theme's primary, tertiary, and secondary accents.
#[must_use]
pub fn brand_gradient() -> [(u8, u8, u8); 3] {
    ["accent.primary", "accent.tertiary", "accent.secondary"].map(rgb_from_token)
}

/// Spectrum gradient: bass, mid, treble.
#[must_use]
pub fn spectrum_gradient() -> [(u8, u8, u8); 3] {
    ["accent.tertiary", "warning", "accent.secondary"].map(rgb_from_token)
}

/// Effect name gradient: secondary accent into primary.
#[must_use]
pub fn effect_gradient() -> [(u8, u8, u8); 2] {
    ["accent.secondary", "accent.primary"].map(rgb_from_token)
}
