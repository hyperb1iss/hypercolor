//! Effect metadata, controls, and lifecycle types.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, VariantNames};
use uuid::Uuid;

use hypercolor_color::LinearRgba;

use crate::control::{ControlValue, ControlValueInvalid, EffectJsonValueError};
use crate::effect_network::{EffectNetwork, PrivateInput};
use crate::spatial::NormalizedRect;

// ── EffectId ──────────────────────────────────────────────────────────────────

/// Opaque stable identifier for an effect, wrapping a UUID.
///
/// The effect source owns its generation policy. Loaders may derive a stable
/// UUID from source identity or accept an explicitly authored UUID; callers
/// must not infer UUID version or creation time from this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct EffectId(pub Uuid);

impl EffectId {
    /// Create a new `EffectId` from a `Uuid`.
    #[must_use]
    pub fn new(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Return the inner `Uuid`.
    #[must_use]
    pub fn as_uuid(&self) -> &Uuid {
        &self.0
    }
}

impl fmt::Display for EffectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<Uuid> for EffectId {
    fn from(uuid: Uuid) -> Self {
        Self(uuid)
    }
}

// ── EffectCategory ────────────────────────────────────────────────────────────

/// Primary classification categories for the effect taxonomy.
///
/// An effect can belong to multiple categories. Used for discovery
/// and filtering in the effect browser UI.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    EnumString,
    Display,
    VariantNames,
    Default,
)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum EffectCategory {
    /// Slow, set-and-forget (aurora, breathing, gradient).
    #[default]
    Ambient,
    /// Music-reactive (spectrum, beat pulse, waveform).
    Audio,
    /// Algorithmic/mathematical (voronoi, fractals, CA).
    Generative,
    /// Physics simulations (fire, meteors, bubbles).
    Particle,
    /// Environmental compositions (cyberpunk city, underwater).
    Scenic,
    /// Input-responsive (keystroke ripple, heatmap).
    Interactive,
    /// Playful/seasonal (corner hunt, snowfall, dragonfire).
    Fun,
    /// Live feeds and sampled external surfaces (web pages, cameras, capture).
    Source,
    /// Functional (solid color, off, system monitor).
    Utility,
    /// Full-fidelity HTML display faces for LCD surfaces.
    Display,
}

impl EffectCategory {
    /// Canonical wire spelling for this category.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ambient => "ambient",
            Self::Audio => "audio",
            Self::Generative => "generative",
            Self::Particle => "particle",
            Self::Scenic => "scenic",
            Self::Interactive => "interactive",
            Self::Fun => "fun",
            Self::Source => "source",
            Self::Utility => "utility",
            Self::Display => "display",
        }
    }
}

// ── EffectSource ──────────────────────────────────────────────────────────────

/// Identifies the rendering path and source location for an effect.
///
/// Determines which renderer handles the effect: a compiled-in CPU builtin
/// or Servo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EffectSource {
    /// Compiled-in native Rust renderer, resolved by name from
    /// `effect::builtin`. The path identifies the builtin, not a shader.
    Native {
        /// Path to the shader file, relative to the effects root.
        #[cfg_attr(feature = "schema", schema(value_type = String))]
        path: PathBuf,
    },
    /// HTML/Canvas/WebGL effect rendered by `ServoRenderer`.
    Html {
        /// Path to the `.html` file on disk.
        #[cfg_attr(feature = "schema", schema(value_type = String))]
        path: PathBuf,
    },
    /// GPU compute or fragment shader in raw SPIR-V or WGSL.
    Shader {
        /// Path to the shader source file.
        #[cfg_attr(feature = "schema", schema(value_type = String))]
        path: PathBuf,
    },
}

impl EffectSource {
    /// Returns the path to the primary source file.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Native { path } | Self::Html { path } | Self::Shader { path } => path,
        }
    }

    /// Returns the source file stem when it is valid UTF-8.
    #[must_use]
    pub fn source_stem(&self) -> Option<&str> {
        self.path().file_stem()?.to_str()
    }
}

// ── EffectState ───────────────────────────────────────────────────────────────

/// Lifecycle state of an effect in the registry.
///
/// Tracks the effect from initial discovery through rendering and teardown.
/// Only one effect (or composition) can be `Running` at a time per render loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EffectState {
    /// Source files discovered, metadata being parsed and validated.
    #[default]
    Loading,
    /// Renderer being initialized: builtin resource setup or HTML loading (Servo).
    Initializing,
    /// Actively rendering frames to the canvas.
    Running,
    /// Renderer alive but not producing frames (used during transitions/crossfades).
    Paused,
    /// Renderer being torn down, GPU/Servo resources being freed.
    Destroying,
}

// ── GradientStop ──────────────────────────────────────────────────────────────

/// A single stop in a color gradient.
///
/// Position is normalized `0.0..=1.0` along the gradient axis.
/// Color is stored as linear RGBA (`[f32; 4]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GradientStop {
    /// Position along the gradient axis, `0.0` = start, `1.0` = end.
    #[cfg_attr(feature = "schema", schema(minimum = 0.0, maximum = 1.0))]
    pub position: f32,
    /// Linear RGBA color at this stop.
    pub color: [f32; 4],
}

// ── ControlType ───────────────────────────────────────────────────────────────

/// Widget kind for a user-facing effect control.
///
/// Each variant maps to a specific UI component in the control panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ControlType {
    /// Numeric slider with optional step quantization.
    Slider,
    /// On/off toggle switch.
    Toggle,
    /// RGBA color picker dialog.
    ColorPicker,
    /// Multi-stop gradient editor.
    GradientEditor,
    /// Selection from a fixed set of labeled options.
    Dropdown,
    /// Free-form single-line text input.
    TextInput,
    /// User media asset picker.
    Asset,
    /// Interactive rectangular viewport picker.
    Rect,
}

// ── ControlKind ───────────────────────────────────────────────────────────────

/// Semantic control kind declared by an effect source.
///
/// This keeps `LightScript` metadata semantics intact even when
/// multiple kinds map to the same UI widget type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    /// Generic numeric value.
    #[default]
    Number,
    /// Boolean on/off value.
    Boolean,
    /// Hex or structured color value.
    Color,
    /// Named option from a fixed set.
    Combobox,
    /// Sensor selector value (for example CPU/GPU metrics).
    Sensor,
    /// Hue wheel numeric value.
    Hue,
    /// Area/region scalar value.
    Area,
    /// Free-form text value.
    Text,
    /// Normalized rectangular viewport value.
    Rect,
    /// Unknown/unmapped kind from source metadata.
    Other(String),
}

/// Validation errors for a control update payload.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlValidationError {
    #[error("control '{control}': expected numeric value, got {got}")]
    ExpectedNumeric { control: String, got: &'static str },
    #[error("control '{control}': numeric value is outside the effect runtime range")]
    NumericOutOfRange { control: String },
    #[error("control '{control}': integer normalization would change its canonical variant")]
    IntegerNormalizationWouldChangeVariant { control: String },
    #[error("control '{control}': expected boolean value, got {got}")]
    ExpectedBoolean { control: String, got: &'static str },
    #[error("control '{control}': expected color/text value, got {got}")]
    ExpectedColorLike { control: String, got: &'static str },
    #[error("control '{control}': expected text value, got {got}")]
    ExpectedText { control: String, got: &'static str },
    #[error("control '{control}': expected rect value, got {got}")]
    ExpectedRect { control: String, got: &'static str },
    #[error("control '{control}': expected gradient value, got {got}")]
    ExpectedGradient { control: String, got: &'static str },
    #[error("control '{control}': invalid gradient: {source}")]
    InvalidGradient {
        control: String,
        source: ControlValueInvalid,
    },
    #[error("control '{control}': invalid option '{value}', valid options: {valid:?}")]
    InvalidOption {
        control: String,
        value: String,
        valid: Vec<String>,
    },
}

/// Why a raw JSON value cannot enter one schema-defined effect control.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EffectControlAdmissionError {
    /// The raw value is not representable by the effect runtime.
    #[error("{0}")]
    Json(#[from] EffectJsonValueError),
    /// The decoded value does not satisfy the addressed control schema.
    #[error("{0}")]
    Validation(#[from] ControlValidationError),
}

fn control_value_kind(value: &ControlValue) -> &'static str {
    value.kind_name()
}

fn parse_hex_color(text: &str) -> Option<LinearRgba> {
    LinearRgba::from_hex_srgb(text.trim()).ok()
}

fn clamp_normalized_rect(rect: NormalizedRect) -> NormalizedRect {
    let width = if rect.width.is_finite() {
        rect.width.clamp(crate::viewport::MIN_VIEWPORT_EDGE, 1.0)
    } else {
        1.0
    };
    let height = if rect.height.is_finite() {
        rect.height.clamp(crate::viewport::MIN_VIEWPORT_EDGE, 1.0)
    } else {
        1.0
    };
    NormalizedRect {
        x: if rect.x.is_finite() {
            rect.x.clamp(0.0, (1.0 - width).max(0.0))
        } else {
            0.0
        },
        y: if rect.y.is_finite() {
            rect.y.clamp(0.0, (1.0 - height).max(0.0))
        } else {
            0.0
        },
        width,
        height,
    }
}

// ── ControlBinding ────────────────────────────────────────────────────────────

/// Live mapping from a system sensor reading into a control value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ControlBinding {
    /// Stable sensor label to sample from the current system snapshot.
    pub sensor: String,
    /// Lower bound of the source sensor range.
    pub sensor_min: f32,
    /// Upper bound of the source sensor range.
    pub sensor_max: f32,
    /// Lower bound of the mapped control range.
    pub target_min: f32,
    /// Upper bound of the mapped control range.
    pub target_max: f32,
    /// Minimum source-value delta required before the binding updates.
    #[serde(default)]
    pub deadband: f32,
    /// Temporal smoothing factor. `0.0` is immediate, `0.99` is very slow.
    #[serde(default)]
    pub smoothing: f32,
}

impl ControlBinding {
    /// Clamp and trim user-provided binding values into runtime-safe ranges.
    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            sensor: self.sensor.trim().to_owned(),
            sensor_min: self.sensor_min,
            sensor_max: self.sensor_max,
            target_min: self.target_min,
            target_max: self.target_max,
            deadband: if self.deadband.is_finite() {
                self.deadband.max(0.0)
            } else {
                0.0
            },
            smoothing: if self.smoothing.is_finite() {
                self.smoothing.clamp(0.0, 0.99)
            } else {
                0.0
            },
        }
    }
}

/// Live preview stream a control should bind to in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PreviewSource {
    ScreenCapture,
    WebViewport,
    EffectCanvas,
}

// ── ControlDefinition ─────────────────────────────────────────────────────────

/// A single user-facing parameter declared by an effect.
///
/// The UI generates widgets from these definitions. Admitted control
/// changes enter renderer state at a frame boundary; unchanged values
/// remain in that state without repeated control-plane injection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ControlDefinition {
    /// Stable control identifier used in API payloads and renderer globals.
    #[serde(default)]
    pub id: String,
    /// Human-readable label shown in the control panel.
    pub name: String,
    /// Semantic kind from source metadata (`LightScript`).
    #[serde(default)]
    pub kind: ControlKind,
    /// Widget kind and constraints.
    pub control_type: ControlType,
    /// Initial value. Must be compatible with `control_type`.
    pub default_value: ControlValue,
    /// Minimum numeric bound (applicable to `Slider` controls).
    #[serde(default)]
    pub min: Option<f32>,
    /// Maximum numeric bound (applicable to `Slider` controls).
    #[serde(default)]
    pub max: Option<f32>,
    /// Step increment for numeric controls. `None` means continuous.
    #[serde(default)]
    pub step: Option<f32>,
    /// Labels for `Dropdown` options.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Optional grouping for the control panel UI.
    #[serde(default)]
    pub group: Option<String>,
    /// Help text shown on hover/focus.
    #[serde(default)]
    pub tooltip: Option<String>,
    /// Optional fixed aspect ratio (`width / height`) for rect controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_lock: Option<f32>,
    /// Optional preview stream used by composite controls in the UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_source: Option<PreviewSource>,
    /// Optional live sensor mapping for this control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<ControlBinding>,
}

impl ControlDefinition {
    /// Returns a stable control id.
    #[must_use]
    pub fn control_id(&self) -> &str {
        &self.id
    }

    /// Decode, validate, and normalize a raw effect-control JSON value.
    ///
    /// A numeric literal uses the control's float default even if the JSON
    /// encoder omitted its decimal point. Bare four-number arrays are
    /// admitted only for a schema-confirmed color picker.
    pub fn admit_effect_json(
        &self,
        value: &serde_json::Value,
    ) -> Result<ControlValue, EffectControlAdmissionError> {
        let parsed = if let Some(number) = value.as_f64()
            && matches!(self.default_value, ControlValue::Float(_))
        {
            crate::control::narrow_effect_f32(number)?;
            ControlValue::Float(number)
        } else if matches!(self.control_type, ControlType::ColorPicker) {
            ControlValue::try_from_effect_color_json(value)
                .or_else(|_| ControlValue::try_from_effect_json(value))?
        } else {
            ControlValue::try_from_effect_json(value)?
        };
        let normalized = self.validate_value(&parsed)?;
        normalized.try_to_effect_json()?;
        Ok(normalized)
    }

    /// Validate and normalize a control value against this definition.
    pub fn validate_value(
        &self,
        value: &ControlValue,
    ) -> Result<ControlValue, ControlValidationError> {
        let control = self.control_id().to_owned();
        if matches!(self.control_type, ControlType::GradientEditor) {
            if !matches!(value, ControlValue::Gradient(_)) {
                return Err(ControlValidationError::ExpectedGradient {
                    control,
                    got: control_value_kind(value),
                });
            }
            value
                .validate()
                .map_err(|source| ControlValidationError::InvalidGradient { control, source })?;
            return Ok(value.clone());
        }

        match self.kind {
            ControlKind::Number | ControlKind::Hue | ControlKind::Area => {
                let normalize = |mut numeric: f64| {
                    if let Some(min) = self.min {
                        numeric = numeric.max(f64::from(min));
                    }
                    if let Some(max) = self.max {
                        numeric = numeric.min(f64::from(max));
                    }
                    if let Some(step) = self.step.filter(|step| *step > 0.0) {
                        let step = f64::from(step);
                        numeric = (numeric / step).round() * step;
                    }
                    numeric
                };

                match value {
                    ControlValue::Float(value) => {
                        let Some(_) = ControlValue::Float(*value).as_effect_f32() else {
                            return Err(ControlValidationError::NumericOutOfRange { control });
                        };
                        let normalized = normalize(*value);
                        let Some(normalized) = ControlValue::Float(normalized).as_effect_f32()
                        else {
                            return Err(ControlValidationError::NumericOutOfRange { control });
                        };
                        Ok(ControlValue::Float(f64::from(normalized)))
                    }
                    ControlValue::Int(value) => {
                        let value = i32::try_from(*value).map_err(|_| {
                            ControlValidationError::NumericOutOfRange {
                                control: control.clone(),
                            }
                        })?;
                        let normalized = normalize(f64::from(value));
                        if normalized.fract() != 0.0 {
                            return Err(
                                ControlValidationError::IntegerNormalizationWouldChangeVariant {
                                    control,
                                },
                            );
                        }
                        #[expect(clippy::cast_possible_truncation, clippy::as_conversions)]
                        let normalized = normalized as i64;
                        i32::try_from(normalized).map_err(|_| {
                            ControlValidationError::NumericOutOfRange {
                                control: control.clone(),
                            }
                        })?;
                        Ok(ControlValue::Int(normalized))
                    }
                    _ => Err(ControlValidationError::ExpectedNumeric {
                        control,
                        got: control_value_kind(value),
                    }),
                }
            }
            ControlKind::Boolean => match value {
                ControlValue::Bool(flag) => Ok(ControlValue::Bool(*flag)),
                _ => Err(ControlValidationError::ExpectedBoolean {
                    control,
                    got: control_value_kind(value),
                }),
            },
            ControlKind::Combobox => {
                let candidate = match value {
                    ControlValue::Enum(option) | ControlValue::Text(option) => option.clone(),
                    _ => {
                        return Err(ControlValidationError::ExpectedText {
                            control,
                            got: control_value_kind(value),
                        });
                    }
                };

                if self.labels.is_empty()
                    || self
                        .labels
                        .iter()
                        .any(|option| option.eq_ignore_ascii_case(&candidate))
                {
                    Ok(ControlValue::Enum(candidate))
                } else {
                    Err(ControlValidationError::InvalidOption {
                        control,
                        value: candidate,
                        valid: self.labels.clone(),
                    })
                }
            }
            ControlKind::Rect => match value {
                ControlValue::Rect(rect) => Ok(ControlValue::Rect(clamp_normalized_rect(*rect))),
                _ => Err(ControlValidationError::ExpectedRect {
                    control,
                    got: control_value_kind(value),
                }),
            },
            ControlKind::Color => match value {
                ControlValue::ColorLinear(color) => Ok(ControlValue::ColorLinear(*color)),
                ControlValue::Text(text) | ControlValue::Enum(text) => {
                    if matches!(self.control_type, ControlType::ColorPicker)
                        && let Some(color) = parse_hex_color(text)
                    {
                        return Ok(ControlValue::ColorLinear(color));
                    }
                    Ok(ControlValue::Text(text.clone()))
                }
                _ => Err(ControlValidationError::ExpectedColorLike {
                    control,
                    got: control_value_kind(value),
                }),
            },
            ControlKind::Sensor | ControlKind::Text | ControlKind::Other(_) => match value {
                ControlValue::Text(text) | ControlValue::Enum(text) => {
                    Ok(ControlValue::Text(text.clone()))
                }
                _ => Err(ControlValidationError::ExpectedText {
                    control,
                    got: control_value_kind(value),
                }),
            },
        }
    }
}

// ── PresetTemplate ────────────────────────────────────────────────────────

/// An effect-defined preset — a named snapshot of control values bundled
/// with the effect itself. Unlike user-created [`super::library::EffectPreset`]s,
/// these are authored by the effect developer and are read-only at runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PresetTemplate {
    /// Stable identifier authored by the effect or derived from its name.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub id: super::library::PresetId,
    /// Human-readable preset name (e.g. "Sunset Glow", "Deep Ocean").
    pub name: String,
    /// Optional short description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Control values that define this preset. Keys are control IDs.
    #[serde(default)]
    pub controls: HashMap<String, ControlValue>,
}

// ── EffectMetadata ────────────────────────────────────────────────────────────

/// Universal effect descriptor.
///
/// Serialized as TOML for native effects and as JSON for the REST API
/// and WebSocket protocol. This is the canonical metadata attached to
/// every effect regardless of rendering path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct EffectMetadata {
    /// Stable unique identifier.
    pub id: EffectId,
    /// Human-readable display name.
    pub name: String,
    /// Author or publisher name.
    pub author: String,
    /// Semantic version string (e.g. `"1.2.0"`).
    #[serde(default = "default_version")]
    pub version: String,
    /// Short description (max 200 chars). Shown in the effect browser.
    pub description: String,
    /// Primary classification categories.
    #[serde(default)]
    pub category: EffectCategory,
    /// Discovery and taxonomy tags. Free-form, lowercase, hyphenated.
    #[serde(default)]
    pub tags: Vec<String>,
    /// User-facing controls declared by this effect.
    #[serde(default)]
    pub controls: Vec<ControlDefinition>,
    /// Effect-defined preset snapshots. Authored by the effect developer,
    /// read-only at runtime. Shown alongside user-created presets in the UI.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<PresetTemplate>,
    /// Indicates whether the effect expects audio payload injection.
    #[serde(default)]
    pub audio_reactive: bool,
    /// Indicates whether the effect expects screen capture payload injection.
    #[serde(default)]
    pub screen_reactive: bool,
    /// Indicates whether the effect expects host input payload injection.
    #[serde(default)]
    pub input_reactive: bool,
    /// The sites the effect asks to reach, and whether the owner said yes.
    #[serde(default, skip_serializing_if = "EffectNetwork::is_empty")]
    pub network: EffectNetwork,
    /// How this effect is rendered. Determines the renderer path.
    pub source: EffectSource,
    /// SPDX license identifier (e.g. `"MIT"`, `"Apache-2.0"`).
    #[serde(default)]
    pub license: Option<String>,
}

impl EffectMetadata {
    /// Whether this effect consumes system sensor data.
    ///
    /// Sensor-aware metadata uses one of the established sensor tags or
    /// declares at least one sensor control.
    #[must_use]
    pub fn requires_sensors(&self) -> bool {
        self.tags.iter().any(|tag| {
            tag.eq_ignore_ascii_case("sensor")
                || tag.eq_ignore_ascii_case("sensors")
                || tag.eq_ignore_ascii_case("system-monitor")
        }) || self
            .controls
            .iter()
            .any(|control| matches!(control.kind, ControlKind::Sensor))
    }

    /// Whether this effect wants host keyboard/mouse data injected.
    ///
    /// Single predicate shared by renderer payload injection and capture
    /// demand: the explicit `input_reactive` capability or the `Interactive`
    /// category.
    #[must_use]
    pub fn requires_interaction(&self) -> bool {
        self.input_reactive || self.category == EffectCategory::Interactive
    }

    /// The private things this effect reads, sorted. An owner who lets the
    /// effect reach a site lets it send these there.
    #[must_use]
    pub fn private_inputs(&self) -> Vec<PrivateInput> {
        let tagged = |name: &str| self.tags.iter().any(|tag| tag.eq_ignore_ascii_case(name));
        let hears = self.audio_reactive
            || self.category == EffectCategory::Audio
            || tagged("audio")
            || tagged("audio-reactive");
        [
            (PrivateInput::Keyboard, self.requires_interaction()),
            (PrivateInput::Screen, self.screen_reactive),
            (PrivateInput::Audio, hears),
            (PrivateInput::Media, tagged("media")),
        ]
        .into_iter()
        .filter_map(|(input, reads)| reads.then_some(input))
        .collect()
    }

    /// Look up a control definition by id (case-insensitive).
    #[must_use]
    pub fn control_by_id(&self, id: &str) -> Option<&ControlDefinition> {
        self.controls
            .iter()
            .find(|control| control.control_id().eq_ignore_ascii_case(id))
    }

    /// Look up a mutable control definition by id (case-insensitive).
    pub fn control_by_id_mut(&mut self, id: &str) -> Option<&mut ControlDefinition> {
        self.controls
            .iter_mut()
            .find(|control| control.control_id().eq_ignore_ascii_case(id))
    }

    /// Match the display name using its human-readable normalized form.
    #[must_use]
    pub fn matches_lookup(&self, id_or_name: &str) -> bool {
        let lookup_key = effect_lookup_key(id_or_name);
        self.name.eq_ignore_ascii_case(id_or_name) || effect_lookup_key(&self.name) == lookup_key
    }
}

fn effect_lookup_key(value: &str) -> String {
    value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

fn default_version() -> String {
    "0.1.0".to_owned()
}
