//! Channel component editor — draft rows for strip/matrix/library components.
//!
//! Draft rows support three kinds of components:
//! - **Strip**: inline definition with editable LED count (no template needed until save)
//! - **Matrix**: inline definition with editable rows × cols
//! - **Component**: reference to a known component definition from the library (TOML)

use hypercolor_types::attachment::{
    ComponentCanvasSize, ComponentCategory, ComponentOrigin, ComponentSlot, ComponentTemplate,
};
use hypercolor_types::spatial::{Corner, LedTopology, StripDirection};

use crate::api::{ComponentBindingSummary, TemplateSummary};

/// A single component in the draft editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentDraft {
    /// Custom strip — LED count is user-editable, template created at save time.
    Strip { led_count: u32 },
    /// Custom matrix — dimensions are user-editable, template created at save time.
    Matrix { cols: u32, rows: u32 },
    /// Known component from the library (fans, branded strips, etc.).
    Component { template_id: String },
}

/// A row in the channel component editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersistedAttachmentTarget {
    pub binding_index: usize,
    pub instance: u32,
}

/// Mint a process-unique row ID for use as a stable `<For>` key.
///
/// Row IDs are never sent over the wire — they're just a per-session identity
/// that lets Leptos preserve input DOM (and therefore focus / cursor / scroll)
/// when the drafts vector mutates.
pub(crate) fn next_row_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// The user template an inline strip or matrix row was read back from,
/// with the shape the row had then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTemplate {
    pub template_id: String,
    pub kind: ComponentDraft,
}

/// A row in the channel component editor.
///
/// `row_id` and `saved_template` are intentionally excluded from equality:
/// two rows with the same content compare equal regardless of DOM identity
/// or where their template came from, which is what the dirty check wants.
/// Only content changes should count as dirty.
#[derive(Debug, Clone)]
pub struct DraftRow {
    pub row_id: u64,
    pub kind: ComponentDraft,
    pub name: String,
    pub persisted_target: Option<PersistedAttachmentTarget>,
    /// For an inline strip or matrix read back from a saved binding: the
    /// template it binds. Saving the row unchanged binds that template
    /// again instead of minting another.
    pub saved_template: Option<SavedTemplate>,
}

/// Which template a row binds when its channel is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateChoice {
    /// A template that exists already, bound as it is.
    Existing(String),
    /// A user template for an inline strip or matrix, created on save
    /// unless one of the same shape exists (see [`resolve_inline_template`]).
    Inline(InlineTemplate),
}

/// The user template an inline strip or matrix row stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineTemplate {
    /// The deterministic id every row of this shape shares:
    /// `custom-strip-{leds}` or `custom-matrix-{cols}x{rows}`.
    pub id: String,
    pub kind: ComponentDraft,
}

impl InlineTemplate {
    /// The template's category.
    #[must_use]
    pub fn category(&self) -> ComponentCategory {
        match self.kind {
            ComponentDraft::Matrix { .. } => ComponentCategory::Matrix,
            _ => ComponentCategory::Strip,
        }
    }

    /// How many LEDs the template drives.
    #[must_use]
    pub fn led_count(&self) -> u32 {
        match self.kind {
            ComponentDraft::Strip { led_count } => led_count,
            ComponentDraft::Matrix { cols, rows } => cols.saturating_mul(rows),
            ComponentDraft::Component { .. } => 0,
        }
    }

    /// Whether `existing` is this template's shape: the same category and
    /// LED count, so binding it drives the same LEDs.
    #[must_use]
    pub fn matches(&self, existing: &TemplateSummary) -> bool {
        existing.category == self.category() && existing.led_count == self.led_count()
    }

    /// The template to create under `id`. Rows of one shape share it, so
    /// it carries the shape's name rather than any one row's.
    #[must_use]
    pub fn template(&self, id: &str) -> ComponentTemplate {
        let (name, topology, description) = match self.kind {
            ComponentDraft::Matrix { cols, rows } => (
                format!("Custom Matrix - {cols}\u{00d7}{rows}"),
                LedTopology::Matrix {
                    width: cols,
                    height: rows,
                    serpentine: true,
                    start_corner: Corner::TopLeft,
                },
                format!("Custom {cols}\u{00d7}{rows} matrix"),
            ),
            _ => {
                let count = self.led_count();
                (
                    format!("Custom Strip - {count} LEDs"),
                    LedTopology::Strip {
                        count,
                        direction: StripDirection::LeftToRight,
                    },
                    format!("Custom strip, {count} LEDs"),
                )
            }
        };
        ComponentTemplate {
            id: id.to_owned(),
            name,
            category: self.category(),
            origin: ComponentOrigin::User,
            description,
            vendor: "Custom".to_owned(),
            default_size: ComponentCanvasSize {
                width: 0.24,
                height: 0.08,
            },
            topology,
            compatible_slots: Vec::new(),
            tags: vec!["custom".to_owned()],
            led_names: None,
            led_mapping: None,
            image_url: None,
            physical_size_mm: None,
        }
    }

    /// The listing entry a created template answers with.
    #[must_use]
    pub fn summary(&self, id: &str) -> TemplateSummary {
        let template = self.template(id);
        TemplateSummary {
            id: template.id,
            name: template.name,
            vendor: template.vendor,
            category: template.category,
            origin: template.origin,
            led_count: self.led_count(),
            description: template.description,
            image_url: None,
            tags: template.tags,
        }
    }
}

/// How an inline row's template is had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineResolution {
    /// A template of the row's shape exists under this id; bind it.
    Reuse(String),
    /// No template holds this id yet; create it there.
    Create(String),
}

/// How many ids past the base one an inline template tries before giving
/// up: each is a template of another shape squatting on the id before it.
pub const INLINE_TEMPLATE_ID_ATTEMPTS: u32 = 8;

/// Where an inline template lives among `existing`: its deterministic id
/// when that is free or already holds a template of its shape, else the
/// first of `{id}-2`, `{id}-3`, ... that is. `None` once every attempt is
/// taken by a template of another shape.
#[must_use]
pub fn resolve_inline_template(
    inline: &InlineTemplate,
    existing: &[TemplateSummary],
) -> Option<InlineResolution> {
    (1..=INLINE_TEMPLATE_ID_ATTEMPTS).find_map(|attempt| {
        let id = if attempt == 1 {
            inline.id.clone()
        } else {
            format!("{}-{attempt}", inline.id)
        };
        match existing.iter().find(|template| template.id == id) {
            Some(template) if inline.matches(template) => Some(InlineResolution::Reuse(id)),
            Some(_) => None,
            None => Some(InlineResolution::Create(id)),
        }
    })
}

/// The deterministic template id an inline shape shares.
#[must_use]
pub fn inline_template_id(kind: &ComponentDraft) -> Option<String> {
    match kind {
        ComponentDraft::Strip { led_count } => Some(format!("custom-strip-{led_count}")),
        ComponentDraft::Matrix { cols, rows } => Some(format!("custom-matrix-{cols}x{rows}")),
        ComponentDraft::Component { .. } => None,
    }
}

/// The matrix dimensions a `custom-matrix-{cols}x{rows}` id spells.
fn matrix_dims_from_id(template_id: &str) -> Option<(u32, u32)> {
    let dims = template_id.strip_prefix("custom-matrix-")?;
    let (cols, rows) = dims.split_once('x')?;
    let rows = rows.split('-').next()?;
    Some((cols.parse().ok()?, rows.parse().ok()?))
}

impl PartialEq for DraftRow {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.name == other.name
            && self.persisted_target == other.persisted_target
    }
}

impl Eq for DraftRow {}

impl DraftRow {
    pub(crate) fn new_strip(led_count: u32) -> Self {
        Self {
            row_id: next_row_id(),
            kind: ComponentDraft::Strip { led_count },
            name: String::new(),
            persisted_target: None,
            saved_template: None,
        }
    }

    pub(crate) fn new_matrix(cols: u32, rows: u32) -> Self {
        Self {
            row_id: next_row_id(),
            kind: ComponentDraft::Matrix { cols, rows },
            name: String::new(),
            persisted_target: None,
            saved_template: None,
        }
    }

    pub fn from_component(template_id: String, name: String) -> Self {
        Self {
            row_id: next_row_id(),
            kind: ComponentDraft::Component { template_id },
            name,
            persisted_target: None,
            saved_template: None,
        }
    }

    /// Total LED count for this component.
    pub fn led_count(&self, templates: &[TemplateSummary]) -> Option<u32> {
        match &self.kind {
            ComponentDraft::Strip { led_count } => Some(*led_count),
            ComponentDraft::Matrix { cols, rows } => Some(cols * rows),
            ComponentDraft::Component { template_id } => templates
                .iter()
                .find(|t| t.id == *template_id)
                .map(|t| t.led_count),
        }
    }

    /// Whether this row is an inline strip or matrix rather than a
    /// library component.
    pub(crate) fn is_inline(&self) -> bool {
        matches!(
            self.kind,
            ComponentDraft::Strip { .. } | ComponentDraft::Matrix { .. }
        )
    }

    /// Which template saving this row binds: a library component's own,
    /// the saved template of an inline row left as it was read back, or
    /// the deterministic template of the row's inline shape.
    #[must_use]
    pub fn template_choice(&self) -> TemplateChoice {
        if let ComponentDraft::Component { template_id } = &self.kind {
            return TemplateChoice::Existing(template_id.clone());
        }
        if let Some(saved) = self
            .saved_template
            .as_ref()
            .filter(|saved| saved.kind == self.kind)
        {
            return TemplateChoice::Existing(saved.template_id.clone());
        }
        TemplateChoice::Inline(InlineTemplate {
            id: inline_template_id(&self.kind).unwrap_or_default(),
            kind: self.kind.clone(),
        })
    }

    /// Record that the row now binds `template_id` with its current shape,
    /// so saving it again unchanged binds the same template.
    pub fn remember_template(&mut self, template_id: String) {
        if self.is_inline() {
            self.saved_template = Some(SavedTemplate {
                template_id,
                kind: self.kind.clone(),
            });
        }
    }

    /// Whether this row is complete (has enough info to save).
    pub(crate) fn is_complete(&self, templates: &[TemplateSummary]) -> bool {
        match &self.kind {
            ComponentDraft::Strip { led_count } => *led_count > 0,
            ComponentDraft::Matrix { cols, rows } => *cols > 0 && *rows > 0,
            ComponentDraft::Component { template_id } => {
                templates.iter().any(|t| t.id == *template_id)
            }
        }
    }
}

/// Summary of a channel's draft state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelDraftSummary {
    pub total_leds: u32,
    pub available_leds: u32,
    pub overflow_leds: u32,
    pub has_incomplete_rows: bool,
}

impl ChannelDraftSummary {
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.has_incomplete_rows && self.overflow_leds == 0
    }
}

/// Expand saved bindings into draft rows.
#[must_use]
pub fn expand_bindings_to_drafts(
    slot_id: &str,
    bindings: &[ComponentBindingSummary],
    templates: &[TemplateSummary],
) -> Vec<DraftRow> {
    let mut relevant: Vec<_> = bindings
        .iter()
        .enumerate()
        .filter(|(_, binding)| binding.slot_id == slot_id)
        .map(|(binding_index, binding)| (binding_index, binding.clone()))
        .collect();
    relevant.sort_by(|a, b| {
        a.1.led_offset
            .cmp(&b.1.led_offset)
            .then_with(|| a.1.template_name.cmp(&b.1.template_name))
            .then_with(|| a.1.template_id.cmp(&b.1.template_id))
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut rows = Vec::new();
    for (binding_index, binding) in relevant {
        for instance in 0..binding.instances.max(1) {
            let base_name = binding
                .name
                .as_ref()
                .map(|n| {
                    if binding.instances > 1 {
                        format!("{n} {}", instance + 1)
                    } else {
                        n.clone()
                    }
                })
                .unwrap_or_default();

            // Check if this is a user-created strip/matrix template
            let tmpl = templates.iter().find(|t| t.id == binding.template_id);
            let is_user = tmpl
                .is_some_and(|t| t.origin == hypercolor_types::attachment::ComponentOrigin::User);

            if is_user {
                // Reconstruct as an inline strip/matrix based on category,
                // keeping the template it binds so an unchanged row is not
                // minted again on the next save.
                let category = tmpl.map(|t| t.category.as_str()).unwrap_or("strip");
                // One instance's LEDs: the template's own count.
                let leds = tmpl.map_or_else(
                    || binding.effective_led_count / binding.instances.max(1),
                    |t| t.led_count,
                );
                let kind = match category {
                    "matrix" => {
                        let (cols, rows) = matrix_dims_from_id(&binding.template_id)
                            .filter(|(cols, rows)| cols.saturating_mul(*rows) == leds)
                            .unwrap_or_else(|| {
                                // The summary carries no dimensions; approximate.
                                let side = (leds.max(1) as f32).sqrt().ceil() as u32;
                                (side, leds.div_ceil(side).max(1))
                            });
                        ComponentDraft::Matrix { cols, rows }
                    }
                    _ => ComponentDraft::Strip { led_count: leds },
                };
                rows.push(DraftRow {
                    row_id: next_row_id(),
                    saved_template: Some(SavedTemplate {
                        template_id: binding.template_id.clone(),
                        kind: kind.clone(),
                    }),
                    kind,
                    name: base_name,
                    persisted_target: Some(PersistedAttachmentTarget {
                        binding_index,
                        instance,
                    }),
                });
            } else {
                let mut row = DraftRow::from_component(binding.template_id.clone(), base_name);
                row.persisted_target = Some(PersistedAttachmentTarget {
                    binding_index,
                    instance,
                });
                rows.push(row);
            }
        }
    }
    rows
}

/// Summarize channel draft state for validation.
#[must_use]
pub fn summarize_channel(
    slot: &ComponentSlot,
    rows: &[DraftRow],
    templates: &[TemplateSummary],
) -> ChannelDraftSummary {
    let mut total_leds = 0_u32;
    let mut has_incomplete = false;

    for row in rows {
        if let Some(count) = row.led_count(templates) {
            total_leds = total_leds.saturating_add(count);
        } else {
            has_incomplete = true;
        }
        if !row.is_complete(templates) {
            has_incomplete = true;
        }
    }

    ChannelDraftSummary {
        total_leds,
        available_leds: slot.led_count,
        overflow_leds: total_leds.saturating_sub(slot.led_count),
        has_incomplete_rows: has_incomplete,
    }
}
