//! Attachment metadata for controller ports, layout templates, and user-defined
//! accessories.
//!
//! Attachments bridge the gap between a physical controller channel and a
//! spatial layout shape. A controller exposes one or more attachment slots
//! (ports/channels with LED ranges). A template describes a reusable accessory
//! layout such as a Strimer cable, fan ring, or AIO pump halo. Users can also
//! author their own templates in TOML and bind them to slots.

use std::collections::HashMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::device::{DeviceInfo, DeviceTopologyHint};
use crate::spatial::{LedTopology, Orientation, OutputComponent, ZoneShape};

/// The schema attachment templates and component profiles are written at.
pub const CURRENT_ATTACHMENT_SCHEMA_VERSION: u32 = 1;

fn current_attachment_schema_version() -> u32 {
    CURRENT_ATTACHMENT_SCHEMA_VERSION
}

fn bool_true() -> bool {
    true
}

fn default_binding_instances() -> u32 {
    1
}

fn other_attachment_category() -> ComponentCategory {
    ComponentCategory::Other("other".to_owned())
}

/// Stable slug form used for controller attachment slot IDs.
#[must_use]
pub fn slugify_slot_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut previous_dash = false;

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            previous_dash = false;
            continue;
        }

        if !out.is_empty() && !previous_dash {
            out.push('-');
            previous_dash = true;
        }
    }

    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        return "slot".to_owned();
    }

    trimmed.to_owned()
}

/// Return true when a controller slot ID names the same physical channel.
#[must_use]
pub fn slot_id_matches_channel_name(slot_id: &str, channel_name: &str) -> bool {
    slot_id.eq_ignore_ascii_case(channel_name)
        || slot_id.eq_ignore_ascii_case(&slugify_slot_id(channel_name))
        || slot_alias_key(slot_id) == slot_alias_key(channel_name)
}

/// Symmetric comparison for channel names and attachment slot aliases.
///
/// Two names match exactly when their [`slot_alias_key`]s are equal, so a
/// caller comparing one name against many can compute the keys once and use
/// [`slot_alias_key_matches`], which allocates nothing.
#[must_use]
pub fn channel_name_matches_slot_alias(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.eq_ignore_ascii_case(right)
                || slot_id_matches_channel_name(left, right)
                || slot_id_matches_channel_name(right, left)
        }
        (None, None) => true,
        _ => false,
    }
}

/// Canonical alias key of a channel name or slot ID: its slug with numeric
/// parts stripped of leading zeros, so `"Channel 01"` and `"channel-1"`
/// share the key `"channel-1"`.
#[must_use]
pub fn slot_alias_key(raw: &str) -> String {
    let slug = slugify_slot_id(raw);
    let mut key = String::with_capacity(slug.len());

    for part in slug.split('-').filter(|part| !part.is_empty()) {
        if !key.is_empty() {
            key.push('-');
        }

        if part.bytes().all(|byte| byte.is_ascii_digit()) {
            let canonical_number = part.trim_start_matches('0');
            key.push_str(if canonical_number.is_empty() {
                "0"
            } else {
                canonical_number
            });
        } else {
            key.push_str(part);
        }
    }

    if key.is_empty() {
        "slot".to_owned()
    } else {
        key
    }
}

/// Whether `raw`'s alias key equals `key`, a key [`slot_alias_key`] built.
///
/// Walks `raw` in place instead of building its key, so matching one name
/// against precomputed keys allocates nothing.
#[must_use]
pub fn slot_alias_key_matches(key: &str, raw: &str) -> bool {
    let mut parts = raw
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .peekable();
    if parts.peek().is_none() {
        return key == "slot";
    }
    let mut expected = key.bytes();
    for (index, part) in parts.enumerate() {
        if index > 0 && expected.next() != Some(b'-') {
            return false;
        }
        let canonical = if part.bytes().all(|byte| byte.is_ascii_digit()) {
            match part.trim_start_matches('0') {
                "" => "0",
                number => number,
            }
        } else {
            part
        };
        if !canonical
            .bytes()
            .all(|byte| expected.next() == Some(byte.to_ascii_lowercase()))
        {
            return false;
        }
    }
    expected.next().is_none()
}

/// The layout output id of one attachment component instance.
///
/// Every producer of attachment outputs (the daemon's member minting, the
/// Studio layout seed, the rig-setup generator) spells the id this way, so
/// one component keeps one identity however it entered the scene.
#[must_use]
pub fn attachment_output_id(
    layout_device_id: &str,
    slot_id: &str,
    led_start: u32,
    instance: u32,
) -> String {
    format!(
        "attachment-{}-{}-{led_start}-{instance}",
        sanitize_attachment_id_component(layout_device_id),
        sanitize_attachment_id_component(slot_id),
    )
}

fn sanitize_attachment_id_component(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Template category used for filtering and UI grouping.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum ComponentCategory {
    /// Standard fan lighting ring or fan frame.
    Fan,
    /// Generic linear strip.
    Strip,
    /// AIO pump/block accent or halo.
    Aio,
    /// Lian Li Strimer-style power cable sleeves.
    Strimer,
    /// Case accent lighting.
    Case,
    /// CPU tower coolers with integrated lighting.
    Heatsink,
    /// Radiator, case-edge, or other straight accessory strip.
    Radiator,
    /// Generic rectangular matrix or panel.
    Matrix,
    /// Generic ring or halo.
    Ring,
    /// Single-point bulb or indicator.
    Bulb,
    /// Anything that does not fit a standard preset family.
    Other(String),
}

impl ComponentCategory {
    /// Stable string form used in serialized templates and API filters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Fan => "fan",
            Self::Strip => "strip",
            Self::Aio => "aio",
            Self::Strimer => "strimer",
            Self::Case => "case",
            Self::Heatsink => "heatsink",
            Self::Radiator => "radiator",
            Self::Matrix => "matrix",
            Self::Ring => "ring",
            Self::Bulb => "bulb",
            Self::Other(value) => value.as_str(),
        }
    }

    /// Parse a serialized or user-provided category string.
    #[must_use]
    pub fn from_raw(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "fan" => Self::Fan,
            "strip" => Self::Strip,
            "aio" => Self::Aio,
            "strimer" => Self::Strimer,
            "case" => Self::Case,
            "heatsink" => Self::Heatsink,
            "radiator" => Self::Radiator,
            "matrix" => Self::Matrix,
            "ring" => Self::Ring,
            "bulb" => Self::Bulb,
            other => Self::Other(other.to_owned()),
        }
    }

    /// The outline an output of this category draws in a layout.
    #[must_use]
    pub fn zone_shape(&self) -> Option<ZoneShape> {
        match self {
            Self::Fan | Self::Aio | Self::Heatsink | Self::Ring => Some(ZoneShape::Ring),
            Self::Strip | Self::Strimer | Self::Case | Self::Radiator | Self::Matrix => {
                Some(ZoneShape::Rectangle)
            }
            Self::Bulb | Self::Other(_) => None,
        }
    }

    /// Whether two categories should be treated as the same UI/filter bucket.
    #[must_use]
    pub fn matches_category(&self, other: &Self) -> bool {
        self == other || matches!((self, other), (Self::Other(_), Self::Other(_)))
    }
}

impl Serialize for ComponentCategory {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ComponentCategory {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::from_raw(&raw))
    }
}

/// Where an attachment template came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ComponentOrigin {
    /// Shipped by Hypercolor.
    #[default]
    BuiltIn,
    /// Authored by the user or imported from a pack.
    User,
}

/// Default visual footprint for placing an attachment in the layout editor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentCanvasSize {
    /// Width as a normalized fraction of the canvas.
    pub width: f32,
    /// Height as a normalized fraction of the canvas.
    pub height: f32,
}

impl Default for ComponentCanvasSize {
    fn default() -> Self {
        Self {
            width: 0.25,
            height: 0.25,
        }
    }
}

/// Controller/slot matcher for a reusable template.
///
/// Empty matcher fields are wildcards. If a template has no compatibility
/// entries at all, it is considered globally compatible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentCompatibility {
    /// Controller driver or protocol identifiers.
    #[serde(default)]
    pub controller_ids: Vec<String>,
    /// Optional model identifiers, such as `prism_s`.
    #[serde(default)]
    pub models: Vec<String>,
    /// Optional slot identifiers, such as `gpu`.
    #[serde(default)]
    pub slots: Vec<String>,
}

impl ComponentCompatibility {
    /// Whether this matcher accepts the given controller/slot tuple.
    #[must_use]
    pub fn matches(
        &self,
        controller_id: &str,
        controller_model: Option<&str>,
        slot_id: &str,
    ) -> bool {
        matches_filter(&self.controller_ids, controller_id)
            && matches_optional_filter(&self.models, controller_model)
            && matches_filter(&self.slots, slot_id)
    }
}

/// Reusable attachment layout template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentTemplate {
    /// Stable template identifier.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// UI grouping category.
    pub category: ComponentCategory,
    /// Built-in or user-authored template.
    #[serde(default)]
    pub origin: ComponentOrigin,
    /// Optional descriptive text.
    #[serde(default)]
    pub description: String,
    /// Accessory vendor or ecosystem (e.g. `Lian Li`, `Corsair`).
    #[serde(default)]
    pub vendor: String,
    /// Default visual size when dropped into a layout.
    #[serde(default)]
    pub default_size: ComponentCanvasSize,
    /// Physical LED topology for this attachment.
    pub topology: LedTopology,
    /// Optional controller/slot filters.
    #[serde(default)]
    pub compatible_slots: Vec<ComponentCompatibility>,
    /// Search/filter tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional user-facing labels for each LED.
    #[serde(default)]
    pub led_names: Option<Vec<String>>,
    /// Optional spatial-index -> physical-index remapping table.
    #[serde(default)]
    pub led_mapping: Option<Vec<u32>>,
    /// Optional product/marketing image URL.
    #[serde(default)]
    pub image_url: Option<String>,
    /// Optional physical dimensions in millimeters.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Vec<f32>>, min_items = 2, max_items = 2))]
    pub physical_size_mm: Option<(f32, f32)>,
}

impl ComponentTemplate {
    /// Number of LEDs required by this template.
    #[must_use]
    pub fn led_count(&self) -> u32 {
        self.topology.led_count()
    }

    /// Whether the template can be bound to the given controller slot.
    #[must_use]
    pub fn supports_slot(
        &self,
        controller_id: &str,
        controller_model: Option<&str>,
        slot_id: &str,
    ) -> bool {
        self.compatible_slots.is_empty()
            || self
                .compatible_slots
                .iter()
                .any(|matcher| matcher.matches(controller_id, controller_model, slot_id))
    }
}

/// TOML-friendly manifest wrapper for one template file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentTemplateManifest {
    /// Schema version for migrations.
    #[serde(default = "current_attachment_schema_version")]
    pub schema_version: u32,
    /// Flattened template body.
    #[serde(flatten)]
    pub template: ComponentTemplate,
}

impl Default for ComponentTemplateManifest {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_ATTACHMENT_SCHEMA_VERSION,
            template: ComponentTemplate {
                id: String::new(),
                name: String::new(),
                category: other_attachment_category(),
                origin: ComponentOrigin::BuiltIn,
                description: String::new(),
                vendor: String::new(),
                default_size: ComponentCanvasSize::default(),
                topology: LedTopology::Point,
                compatible_slots: Vec::new(),
                tags: Vec::new(),
                led_names: None,
                led_mapping: None,
                image_url: None,
                physical_size_mm: None,
            },
        }
    }
}

/// One physical controller attachment point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentSlot {
    /// Stable slot identifier.
    pub id: String,
    /// User-facing port/channel name.
    pub name: String,
    /// Inclusive LED start index on the physical controller.
    pub led_start: u32,
    /// Number of LEDs available to the slot.
    pub led_count: u32,
    /// Template categories that make sense here.
    #[serde(default)]
    pub suggested_categories: Vec<ComponentCategory>,
    /// Explicit template IDs that should be offered regardless of category.
    #[serde(default)]
    pub allowed_templates: Vec<String>,
    /// Whether user-authored templates may be bound here.
    #[serde(default = "bool_true")]
    pub allow_custom: bool,
}

impl ComponentSlot {
    /// Exclusive LED end index on the controller.
    #[must_use]
    pub const fn led_end_exclusive(&self) -> u32 {
        self.led_start.saturating_add(self.led_count)
    }

    /// Whether the slot can host the given template.
    #[must_use]
    pub fn supports_template(&self, template: &ComponentTemplate) -> bool {
        if template.led_count() > self.led_count {
            return false;
        }

        let explicitly_allowed = self.allowed_templates.iter().any(|id| id == &template.id);
        let category_match = self.suggested_categories.is_empty()
            || self
                .suggested_categories
                .iter()
                .any(|category| category.matches_category(&template.category));

        if !(category_match || explicitly_allowed) {
            return false;
        }

        if template.origin == ComponentOrigin::User && !self.allow_custom && !explicitly_allowed {
            return false;
        }

        true
    }
}

/// Binding from a controller slot to a chosen attachment template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentBinding {
    /// Slot receiving the attachment.
    pub slot_id: String,
    /// Template identifier selected for this slot.
    pub template_id: String,
    /// Optional user-facing override for the attachment name.
    #[serde(default)]
    pub name: Option<String>,
    /// Whether the binding is active.
    #[serde(default = "bool_true")]
    pub enabled: bool,
    /// Number of chained template instances bound to the slot.
    #[serde(default = "default_binding_instances")]
    pub instances: u32,
    /// LED offset within the slot where the binding begins.
    #[serde(default)]
    pub led_offset: u32,
}

impl ComponentBinding {
    /// Effective LED span for this binding given the bound template size.
    #[must_use]
    pub fn effective_led_count(&self, template: &ComponentTemplate) -> u32 {
        template
            .led_count()
            .saturating_mul(self.instances.max(default_binding_instances()))
    }
}

/// Attachment-derived zone suggestion for layout import and preview flows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ComponentSuggestedZone {
    /// Source slot ID on the physical controller.
    pub slot_id: String,
    /// Bound attachment template identifier.
    pub template_id: String,
    /// Bound attachment template display name.
    pub template_name: String,
    /// Final user-facing zone name for this attachment instance.
    pub name: String,
    /// Zero-based attachment instance index within the binding.
    pub instance: u32,
    /// Inclusive LED start index on the physical controller.
    pub led_start: u32,
    /// Number of LEDs consumed by this instance.
    pub led_count: u32,
    /// Attachment category for UI grouping and shape defaults.
    pub category: ComponentCategory,
    /// Suggested default layout footprint.
    pub default_size: ComponentCanvasSize,
    /// Imported topology for spatial sampling.
    pub topology: LedTopology,
    /// Optional spatial-order -> physical-order LED remapping.
    #[serde(default)]
    pub led_mapping: Option<Vec<u32>>,
}

impl ComponentSuggestedZone {
    /// The attachment record an output carries for this component.
    #[must_use]
    pub fn output_component(&self) -> OutputComponent {
        OutputComponent {
            template_id: self.template_id.clone(),
            slot_id: self.slot_id.clone(),
            instance: self.instance,
            led_start: Some(self.led_start),
            led_count: Some(self.led_count),
            led_mapping: self.led_mapping.clone(),
        }
    }

    /// The editor orientation an output of this component starts with: a
    /// ring outline turns radially, anything else follows its topology.
    #[must_use]
    pub fn output_orientation(&self) -> Option<Orientation> {
        if matches!(self.category.zone_shape(), Some(ZoneShape::Ring)) {
            return Some(Orientation::Radial);
        }
        match self.topology {
            LedTopology::Strip { .. } => Some(Orientation::Horizontal),
            LedTopology::Ring { .. } | LedTopology::ConcentricRings { .. } | LedTopology::Point => {
                Some(Orientation::Radial)
            }
            LedTopology::Matrix { .. }
            | LedTopology::PerimeterLoop { .. }
            | LedTopology::Custom { .. } => None,
        }
    }

    /// The layout output id of this component on `layout_device_id`.
    #[must_use]
    pub fn output_id(&self, layout_device_id: &str) -> String {
        attachment_output_id(
            layout_device_id,
            &self.slot_id,
            self.led_start,
            self.instance,
        )
    }
}

/// Per-controller attachment state persisted in TOML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DeviceComponentProfile {
    /// Schema version for migrations.
    #[serde(default = "current_attachment_schema_version")]
    pub schema_version: u32,
    /// Attachment points exposed by the controller.
    #[serde(default)]
    pub slots: Vec<ComponentSlot>,
    /// Current template assignments.
    #[serde(default)]
    pub bindings: Vec<ComponentBinding>,
    /// Attachment-derived zones ready for layout import.
    #[serde(default)]
    pub suggested_zones: Vec<ComponentSuggestedZone>,
}

impl Default for DeviceComponentProfile {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_ATTACHMENT_SCHEMA_VERSION,
            slots: Vec::new(),
            bindings: Vec::new(),
            suggested_zones: Vec::new(),
        }
    }
}

impl DeviceInfo {
    /// Derive a default attachment profile from the device's discovered
    /// segments.
    ///
    /// This gives every segment a stable slot ID and LED range even before
    /// the daemon grows a dedicated attachment registry.
    #[must_use]
    pub fn default_attachment_profile(&self) -> DeviceComponentProfile {
        let mut led_start = 0_u32;
        let mut slot_ids: HashMap<String, u32> = HashMap::new();
        let slots = self
            .segments
            .iter()
            .map(|segment| {
                let slot_id = dedupe_slot_id(&mut slot_ids, &slugify_slot_id(&segment.name));
                let slot = ComponentSlot {
                    id: slot_id,
                    name: segment.name.clone(),
                    led_start,
                    led_count: segment.led_count,
                    suggested_categories: suggested_categories(&segment.topology),
                    allowed_templates: Vec::new(),
                    allow_custom: true,
                };
                led_start = led_start.saturating_add(segment.led_count);
                slot
            })
            .collect();

        DeviceComponentProfile {
            schema_version: CURRENT_ATTACHMENT_SCHEMA_VERSION,
            slots,
            bindings: Vec::new(),
            suggested_zones: Vec::new(),
        }
    }
}

fn matches_filter(filters: &[String], value: &str) -> bool {
    filters.is_empty()
        || filters
            .iter()
            .any(|candidate| candidate == "*" || candidate.eq_ignore_ascii_case(value))
}

fn matches_optional_filter(filters: &[String], value: Option<&str>) -> bool {
    if filters.is_empty() {
        return true;
    }

    value.is_some_and(|inner| matches_filter(filters, inner))
}

fn suggested_categories(topology: &DeviceTopologyHint) -> Vec<ComponentCategory> {
    match topology {
        DeviceTopologyHint::Strip => vec![
            ComponentCategory::Strip,
            ComponentCategory::Case,
            ComponentCategory::Radiator,
            other_attachment_category(),
        ],
        DeviceTopologyHint::Matrix { .. } => vec![
            ComponentCategory::Strimer,
            ComponentCategory::Matrix,
            other_attachment_category(),
        ],
        DeviceTopologyHint::Ring { .. } => vec![
            ComponentCategory::Fan,
            ComponentCategory::Aio,
            ComponentCategory::Heatsink,
            ComponentCategory::Ring,
            other_attachment_category(),
        ],
        DeviceTopologyHint::Point => {
            vec![ComponentCategory::Bulb, other_attachment_category()]
        }
        DeviceTopologyHint::Display { .. } => {
            vec![ComponentCategory::Matrix, other_attachment_category()]
        }
        DeviceTopologyHint::Custom => vec![other_attachment_category()],
    }
}

fn dedupe_slot_id(slot_ids: &mut HashMap<String, u32>, base_id: &str) -> String {
    let next_index = slot_ids
        .entry(base_id.to_owned())
        .and_modify(|count| *count = count.saturating_add(1))
        .or_insert(1);

    if *next_index == 1 {
        base_id.to_owned()
    } else {
        format!("{base_id}-{next_index}")
    }
}
