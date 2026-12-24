//! Channel component editor — draft rows for strip/matrix/library components.
//!
//! Draft rows support three kinds of components:
//! - **Strip**: inline definition with editable LED count (no template needed until save)
//! - **Matrix**: inline definition with editable rows × cols
//! - **Component**: reference to a known component definition from the library (TOML)

use hypercolor_types::attachment::{
    ComponentCanvasSize, ComponentCategory, ComponentOrigin, ComponentSlot, ComponentSuggestedZone,
    ComponentTemplate,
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

/// The template a strip or matrix row was read back from, and what the row
/// said then.
#[derive(Debug, Clone)]
struct SavedTemplate {
    id: String,
    kind: ComponentDraft,
    named: bool,
}

/// A row in the channel component editor.
///
/// `row_id` and `saved_template` are intentionally excluded from equality:
/// two rows with the same content compare equal regardless of DOM identity
/// or where they were read from, which is what the dirty check wants. Only
/// content changes should count as dirty.
#[derive(Debug, Clone)]
pub struct DraftRow {
    pub row_id: u64,
    pub kind: ComponentDraft,
    pub name: String,
    pub persisted_target: Option<PersistedAttachmentTarget>,
    saved_template: Option<SavedTemplate>,
}

/// What a row binds when its channel is saved.
#[derive(Debug, Clone, PartialEq)]
pub enum RowTemplate {
    /// A template the library already has.
    Existing(String),
    /// One it does not have yet.
    New(Box<ComponentTemplate>),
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
    pub fn new_strip(led_count: u32) -> Self {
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

    /// The template this row binds: its own when it is a library component
    /// or still what was saved, else one in the library that is the same but
    /// for its id, else a new one.
    #[must_use]
    pub fn template(&self, library: &[TemplateSummary]) -> RowTemplate {
        let wanted = match &self.kind {
            ComponentDraft::Component { template_id } => {
                return RowTemplate::Existing(template_id.clone());
            }
            ComponentDraft::Strip { led_count } => strip_template(*led_count),
            ComponentDraft::Matrix { cols, rows } => matrix_template(*cols, *rows),
        };
        // A row without a name goes by its template's. Once its own name is
        // cleared, the template must not bring one back.
        let named = !self.name.trim().is_empty();
        if let Some(saved) = &self.saved_template
            && saved.kind == self.kind
            && (named || !saved.named)
        {
            return RowTemplate::Existing(saved.id.clone());
        }
        let mut listing = template_listing(&wanted);
        library
            .iter()
            .find(|existing| {
                listing.id.clone_from(&existing.id);
                **existing == listing
            })
            .map_or_else(
                || RowTemplate::New(Box::new(wanted)),
                |existing| RowTemplate::Existing(existing.id.clone()),
            )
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

fn strip_template(led_count: u32) -> ComponentTemplate {
    custom_template(
        ComponentCategory::Strip,
        LedTopology::Strip {
            count: led_count,
            direction: StripDirection::LeftToRight,
        },
        format!("Custom Strip - {led_count} LEDs"),
        format!("Custom strip, {led_count} LEDs"),
    )
}

fn matrix_template(cols: u32, rows: u32) -> ComponentTemplate {
    custom_template(
        ComponentCategory::Matrix,
        LedTopology::Matrix {
            width: cols,
            height: rows,
            serpentine: true,
            start_corner: Corner::TopLeft,
        },
        format!("Custom Matrix - {cols}\u{d7}{rows}"),
        format!("Custom {cols}\u{d7}{rows} matrix"),
    )
}

/// A template for a strip or matrix described by hand. Every row of its size
/// shares it, so it is called after the size and never after one row. The
/// library lists no layouts, and the size in these words is what tells an
/// 8×2 matrix from a 4×4 one there.
fn custom_template(
    category: ComponentCategory,
    topology: LedTopology,
    name: String,
    description: String,
) -> ComponentTemplate {
    ComponentTemplate {
        id: format!("custom-{}-{}", category.as_str(), uuid::Uuid::new_v4()),
        name,
        category,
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

/// A template as the library lists it.
#[must_use]
pub fn template_listing(template: &ComponentTemplate) -> TemplateSummary {
    TemplateSummary {
        id: template.id.clone(),
        name: template.name.clone(),
        vendor: template.vendor.clone(),
        category: template.category.clone(),
        origin: template.origin,
        led_count: template.led_count(),
        description: template.description.clone(),
        image_url: template.image_url.clone(),
        tags: template.tags.clone(),
    }
}

/// The strip or matrix that says all there is to say about a component, or
/// `None` for one whose lights this editor would lay out some other way.
fn described_by_hand(zone: &ComponentSuggestedZone) -> Option<ComponentDraft> {
    let (kind, template) = match zone.topology {
        LedTopology::Strip { count, .. } => (
            ComponentDraft::Strip { led_count: count },
            strip_template(count),
        ),
        LedTopology::Matrix { width, height, .. } => (
            ComponentDraft::Matrix {
                cols: width,
                rows: height,
            },
            matrix_template(width, height),
        ),
        _ => return None,
    };
    (zone.category == template.category
        && zone.topology == template.topology
        && zone.led_mapping == template.led_mapping)
        .then_some(kind)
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

/// Where each component on a channel is saved, in the order
/// [`expand_bindings_to_drafts`] lists them.
#[must_use]
pub fn persisted_targets(
    slot_id: &str,
    bindings: &[ComponentBindingSummary],
) -> Vec<PersistedAttachmentTarget> {
    expand_bindings_to_drafts(slot_id, bindings, &[], &[])
        .into_iter()
        .filter_map(|row| row.persisted_target)
        .collect()
}

/// Point a channel's rows at where the device now holds them: `saved` in
/// order, and each row of `drafts` that is one of them. Saving any channel
/// moves the components of the others. Rows that no longer line up with
/// what is saved point nowhere, rather than at somebody else's lights.
pub fn readdress_rows(
    saved: &mut [DraftRow],
    drafts: &mut [DraftRow],
    targets: &[PersistedAttachmentTarget],
) {
    let known = saved.len() == targets.len();
    for (index, row) in saved.iter_mut().enumerate() {
        row.persisted_target = targets.get(index).copied().filter(|_| known);
    }
    for draft in drafts {
        draft.persisted_target = saved
            .iter()
            .find(|row| row.row_id == draft.row_id)
            .and_then(|row| row.persisted_target);
    }
}

/// Expand saved bindings into draft rows. `zones` are the device's suggested
/// zones, which hold the layout of every template bound to it.
///
/// A template somebody made opens as an editable strip or matrix only when
/// that describes it in full. Any other stays the library component it is,
/// so a save cannot flatten it.
pub fn expand_bindings_to_drafts(
    slot_id: &str,
    bindings: &[ComponentBindingSummary],
    templates: &[TemplateSummary],
    zones: &[ComponentSuggestedZone],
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
        let by_hand = templates
            .iter()
            .any(|template| {
                template.id == binding.template_id && template.origin == ComponentOrigin::User
            })
            .then(|| {
                zones
                    .iter()
                    .find(|zone| zone.template_id == binding.template_id)
                    .and_then(described_by_hand)
            })
            .flatten();
        for instance in 0..binding.instances.max(1) {
            let name = binding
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
            let mut row = DraftRow::from_component(binding.template_id.clone(), name);
            row.persisted_target = Some(PersistedAttachmentTarget {
                binding_index,
                instance,
            });
            if let Some(kind) = &by_hand {
                row.kind = kind.clone();
                row.saved_template = Some(SavedTemplate {
                    id: binding.template_id.clone(),
                    kind: kind.clone(),
                    named: !row.name.trim().is_empty(),
                });
            }
            rows.push(row);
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
