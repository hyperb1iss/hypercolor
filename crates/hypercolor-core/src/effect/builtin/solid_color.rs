//! Solid color renderer — fills the entire canvas with a single color.
//!
//! The simplest possible effect, extended with a few utility scene layouts
//! so it also works as a diagnostic and quick composition tool.

use std::path::PathBuf;

use hypercolor_types::canvas::{BYTES_PER_PIXEL, Canvas, LinearRgba};
use hypercolor_types::control::{ControlDeltaBatch, ControlValue};
use hypercolor_types::effect::{ControlDefinition, EffectCategory, EffectMetadata, EffectSource};

use super::common::{builtin_effect_id, color_control, dropdown_control, slider_control};
use crate::effect::traits::{
    EffectRenderOutput, EffectRenderer, FrameInput, prepare_target_canvas, render_cpu_frame,
};

/// Utility scene patterns layered on top of the solid fill renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SolidPattern {
    Solid,
    VerticalSplit,
    HorizontalSplit,
    Checker,
    Quadrants,
}

impl SolidPattern {
    fn from_str(value: &str) -> Self {
        match normalize_choice(value).as_str() {
            "vertical_split" => Self::VerticalSplit,
            "horizontal_split" => Self::HorizontalSplit,
            "checker" => Self::Checker,
            "quadrants" => Self::Quadrants,
            _ => Self::Solid,
        }
    }
}

/// Fills every pixel with a single color, optionally arranged into simple patterns.
pub struct SolidColorRenderer {
    /// Current color in normalized RGBA.
    color: [f32; 4],
    /// Secondary scene color for split and checker patterns.
    secondary_color: [f32; 4],
    /// Brightness multiplier (0.0 = black, 1.0 = full color).
    brightness: f32,
    cached_frame: Option<Canvas>,
    /// Pattern mode for quick utility scenes and diagnostics.
    pattern: SolidPattern,
    /// Boundary position used by split and quadrant patterns.
    position: f32,
    /// Feather width for split patterns.
    softness: f32,
    /// Pattern scale used by checker mode.
    scale: f32,
}

impl SolidColorRenderer {
    /// Create a new solid color renderer with opaque white at full brightness.
    #[must_use]
    pub fn new() -> Self {
        Self {
            color: [1.0, 1.0, 1.0, 1.0],
            secondary_color: [0.0, 0.0, 0.0, 1.0],
            brightness: 1.0,
            cached_frame: None,
            pattern: SolidPattern::Solid,
            position: 0.5,
            softness: 0.0,
            scale: 6.0,
        }
    }

    fn pattern_mix(&self, nx: f32, ny: f32, width: f32, height: f32) -> f32 {
        match self.pattern {
            SolidPattern::Solid => 0.0,
            SolidPattern::VerticalSplit => transition_mix(nx, self.position, self.softness),
            SolidPattern::HorizontalSplit => transition_mix(ny, self.position, self.softness),
            SolidPattern::Checker => {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    clippy::as_conversions
                )]
                let cols = self.scale.max(1.0).round() as i32;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    clippy::as_conversions
                )]
                let rows = (self.scale.max(1.0) * (height / width)).max(1.0).round() as i32;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    clippy::as_conversions
                )]
                let col = (nx * cols as f32).floor() as i32;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    clippy::as_conversions
                )]
                let row = (ny * rows as f32).floor() as i32;
                if (col + row) % 2 == 0 { 0.0 } else { 1.0 }
            }
            SolidPattern::Quadrants => {
                let right = transition_mix(nx, self.position, self.softness) >= 0.5;
                let bottom = transition_mix(ny, self.position, self.softness) >= 0.5;
                if right ^ bottom { 1.0 } else { 0.0 }
            }
        }
    }
}

impl Default for SolidColorRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectRenderer for SolidColorRenderer {
    fn render_cpu_output(&mut self, input: &FrameInput<'_>) -> anyhow::Result<EffectRenderOutput> {
        let output = render_cpu_frame(self.cached_frame.take(), input, self)?;
        self.cached_frame = output.as_cpu_canvas().cloned();
        Ok(output)
    }

    fn init(&mut self, _metadata: &EffectMetadata) -> anyhow::Result<()> {
        Ok(())
    }

    #[allow(clippy::cast_precision_loss, clippy::as_conversions)]
    fn render_into(&mut self, input: &FrameInput<'_>, canvas: &mut Canvas) -> anyhow::Result<()> {
        prepare_target_canvas(canvas, input.canvas_width, input.canvas_height);
        let width = input.canvas_width.max(1) as f32;
        let height = input.canvas_height.max(1) as f32;
        let primary = LinearRgba::new(self.color[0], self.color[1], self.color[2], self.color[3]);
        let secondary = LinearRgba::new(
            self.secondary_color[0],
            self.secondary_color[1],
            self.secondary_color[2],
            self.secondary_color[3],
        );

        if self.pattern == SolidPattern::Solid {
            let mut pixel = primary;
            pixel.r *= self.brightness;
            pixel.g *= self.brightness;
            pixel.b *= self.brightness;
            canvas.fill(pixel.to_encoded());
            return Ok(());
        }

        let row_len = input.canvas_width as usize * BYTES_PER_PIXEL;
        if row_len == 0 {
            return Ok(());
        }

        for (y, row) in canvas
            .as_rgba_bytes_mut()
            .chunks_exact_mut(row_len)
            .enumerate()
        {
            let ny = (y as f32 + 0.5) / height;
            for (x, pixel_bytes) in row
                .as_chunks_mut::<BYTES_PER_PIXEL>()
                .0
                .iter_mut()
                .enumerate()
            {
                let nx = (x as f32 + 0.5) / width;
                let mix = self.pattern_mix(nx, ny, width, height);
                let mut pixel = primary.lerp(secondary, mix);
                pixel.r *= self.brightness;
                pixel.g *= self.brightness;
                pixel.b *= self.brightness;
                let rgba = pixel.to_encoded();
                pixel_bytes.copy_from_slice(&[rgba.r, rgba.g, rgba.b, rgba.a]);
            }
        }

        Ok(())
    }

    fn apply_controls(&mut self, batch: &ControlDeltaBatch<'_>) -> anyhow::Result<()> {
        self.cached_frame = None;
        for (control_id, value) in batch.changes {
            match control_id.as_str() {
                "color" => {
                    if let ControlValue::ColorLinear(color) = value {
                        self.color = [color.r, color.g, color.b, color.a];
                    }
                }
                "secondary_color" => {
                    if let ControlValue::ColorLinear(color) = value {
                        self.secondary_color = [color.r, color.g, color.b, color.a];
                    }
                }
                "brightness" => {
                    if let Some(value) = value.as_effect_f32() {
                        self.brightness = value.clamp(0.0, 1.0);
                    }
                }
                "pattern" => {
                    if let ControlValue::Enum(choice) | ControlValue::Text(choice) = value {
                        self.pattern = SolidPattern::from_str(choice);
                    }
                }
                "position" => {
                    if let Some(value) = value.as_effect_f32() {
                        self.position = value.clamp(0.0, 1.0);
                    }
                }
                "softness" => {
                    if let Some(value) = value.as_effect_f32() {
                        self.softness = value.clamp(0.0, 0.5);
                    }
                }
                "scale" => {
                    if let Some(value) = value.as_effect_f32() {
                        self.scale = value.max(1.0);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn destroy(&mut self) {
        self.cached_frame = None;
    }
}

fn transition_mix(value: f32, pivot: f32, softness: f32) -> f32 {
    if softness <= f32::EPSILON {
        return if value >= pivot { 1.0 } else { 0.0 };
    }

    let start = (pivot - softness).max(0.0);
    let end = (pivot + softness).min(1.0);
    smoothstep(start, end, value)
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    if (edge1 - edge0).abs() <= f32::EPSILON {
        return if value >= edge1 { 1.0 } else { 0.0 };
    }

    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn normalize_choice(value: &str) -> String {
    let mut normalized = String::new();
    let mut last_was_separator = false;

    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch.to_ascii_lowercase());
            last_was_separator = false;
        } else if !last_was_separator {
            normalized.push('_');
            last_was_separator = true;
        }
    }

    normalized.trim_matches('_').to_owned()
}

fn controls() -> Vec<ControlDefinition> {
    vec![
        dropdown_control(
            "pattern",
            "Pattern",
            "Solid",
            &[
                "Solid",
                "Vertical Split",
                "Horizontal Split",
                "Checker",
                "Quadrants",
            ],
            "Pattern",
            "Switch between a plain fill and simple diagnostic scene layouts.",
        ),
        color_control(
            "color",
            "Primary Color",
            [1.0, 1.0, 1.0, 1.0],
            "Colors",
            "Main fill color for the scene.",
        ),
        color_control(
            "secondary_color",
            "Secondary Color",
            [0.0, 0.0, 0.0, 1.0],
            "Colors",
            "Used for split, checker, and quadrant diagnostic patterns.",
        ),
        slider_control(
            "position",
            "Split Position",
            0.5,
            0.0,
            1.0,
            0.01,
            "Pattern",
            "Boundary position for split and quadrant patterns.",
        ),
        slider_control(
            "softness",
            "Blend Softness",
            0.0,
            0.0,
            0.35,
            0.01,
            "Pattern",
            "Feather the split boundary into a soft scene blend.",
        ),
        slider_control(
            "scale",
            "Pattern Scale",
            6.0,
            1.0,
            16.0,
            1.0,
            "Pattern",
            "Checker cell count across the canvas width.",
        ),
        slider_control(
            "brightness",
            "Brightness",
            1.0,
            0.0,
            1.0,
            0.01,
            "Output",
            "Master output brightness.",
        ),
    ]
}

pub(super) fn metadata() -> EffectMetadata {
    EffectMetadata {
        id: builtin_effect_id("solid_color"),
        name: "Solid Color".into(),
        author: "Hypercolor".into(),
        version: "0.1.0".into(),
        description: "Solid fills plus split and checker diagnostic scene patterns".into(),
        category: EffectCategory::Ambient,
        tags: vec![
            "solid".into(),
            "scene".into(),
            "diagnostic".into(),
            "utility".into(),
        ],
        controls: controls(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network: hypercolor_types::effect_network::EffectNetwork::default(),
        source: EffectSource::Native {
            path: PathBuf::from("builtin/solid_color"),
        },
        license: Some("Apache-2.0".into()),
    }
}
