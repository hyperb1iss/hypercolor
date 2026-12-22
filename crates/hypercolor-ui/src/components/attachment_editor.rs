//! Channel component editor — draft rows for strip/matrix/library components.
//!
//! Draft rows support three kinds of components:
//! - **Strip**: inline definition with editable LED count (no template needed until save)
//! - **Matrix**: inline definition with editable rows × cols
//! - **Component**: reference to a known component definition from the library (TOML)

use hypercolor_types::attachment::ComponentSlot;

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

/// A row in the channel component editor.
///
/// `row_id` is intentionally excluded from equality: two rows with the same
/// content compare equal regardless of DOM identity, which is what the dirty
/// check wants. Only content changes should count as dirty.
#[derive(Debug, Clone)]
pub struct DraftRow {
    pub row_id: u64,
    pub kind: ComponentDraft,
    pub name: String,
    pub persisted_target: Option<PersistedAttachmentTarget>,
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
        }
    }

    pub(crate) fn new_matrix(cols: u32, rows: u32) -> Self {
        Self {
            row_id: next_row_id(),
            kind: ComponentDraft::Matrix { cols, rows },
            name: String::new(),
            persisted_target: None,
        }
    }

    pub fn from_component(template_id: String, name: String) -> Self {
        Self {
            row_id: next_row_id(),
            kind: ComponentDraft::Component { template_id },
            name,
            persisted_target: None,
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

/// Where each component on a channel is saved, in the order
/// [`expand_bindings_to_drafts`] lists them.
#[must_use]
pub fn persisted_targets(
    slot_id: &str,
    bindings: &[ComponentBindingSummary],
) -> Vec<PersistedAttachmentTarget> {
    expand_bindings_to_drafts(slot_id, bindings, &[])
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

/// Expand saved bindings into draft rows.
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
                // Reconstruct as inline strip/matrix based on category
                let category = tmpl.map(|t| t.category.as_str()).unwrap_or("strip");
                match category {
                    "matrix" => {
                        // We don't know the exact dims from the summary, approximate
                        let total = binding.effective_led_count;
                        let side = (total as f32).sqrt().ceil() as u32;
                        rows.push(DraftRow {
                            row_id: next_row_id(),
                            kind: ComponentDraft::Matrix {
                                cols: side,
                                rows: total.div_ceil(side).max(1),
                            },
                            name: base_name,
                            persisted_target: Some(PersistedAttachmentTarget {
                                binding_index,
                                instance,
                            }),
                        });
                    }
                    _ => {
                        rows.push(DraftRow {
                            row_id: next_row_id(),
                            kind: ComponentDraft::Strip {
                                led_count: binding.effective_led_count,
                            },
                            name: base_name,
                            persisted_target: Some(PersistedAttachmentTarget {
                                binding_index,
                                instance,
                            }),
                        });
                    }
                }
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
