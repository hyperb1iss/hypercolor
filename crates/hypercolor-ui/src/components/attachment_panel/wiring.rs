//! Changing what a device has plugged in, and learning whether it took.

use std::time::Duration;

use hypercolor_types::attachment::ComponentSuggestedZone;

use super::WIRING_DEADLINE;
use crate::api::client::answered_within;
use crate::api::{self, ApiError, ApiResult};
use crate::components::attachment_editor::{DraftRow, RowTemplate, template_listing};

/// How long to wait for the device's components when a change to them went
/// unanswered. Short, because the change has used up its own time already.
const READ_BACK_DEADLINE: Duration = Duration::from_secs(5);

/// What a device holds once a change to its components is in place.
#[derive(Debug, Clone, PartialEq)]
pub struct Wired {
    pub bindings: Vec<api::ComponentBindingSummary>,
    pub suggested_zones: Vec<ComponentSuggestedZone>,
}

/// A change that is not in place.
#[derive(Debug)]
pub struct Unwired {
    pub error: ApiError,
    /// What the device was found to hold instead, when it had to be asked.
    pub bindings: Option<Vec<api::ComponentBindingSummary>>,
}

/// A binding as the daemon takes it back.
#[must_use]
pub fn rebind(binding: &api::ComponentBindingSummary) -> api::ComponentBinding {
    api::ComponentBinding {
        slot_id: binding.slot_id.clone(),
        template_id: binding.template_id.clone(),
        name: binding.name.clone(),
        enabled: binding.enabled,
        instances: binding.instances,
        led_offset: binding.led_offset,
    }
}

/// One channel's rows as the device takes them, chained from its first
/// light. A strip or matrix described by hand becomes a template first when
/// `library` has none like it, and joins the library there.
pub async fn place_rows(
    slot_id: &str,
    rows: &[DraftRow],
    library: &mut Vec<api::TemplateSummary>,
) -> ApiResult<Vec<api::ComponentBinding>> {
    let mut placed = Vec::with_capacity(rows.len());
    let mut led_offset = 0_u32;
    for row in rows {
        let template_id = match row.template(library) {
            RowTemplate::Existing(id) => id,
            RowTemplate::New(template) => {
                api::create_attachment_template(&template).await?;
                library.push(template_listing(&template));
                template.id
            }
        };
        placed.push(api::ComponentBinding {
            slot_id: slot_id.to_owned(),
            template_id,
            name: (!row.name.is_empty()).then(|| row.name.clone()),
            enabled: true,
            instances: 1,
            led_offset,
        });
        led_offset = led_offset.saturating_add(row.led_count(library).unwrap_or(0));
    }
    Ok(placed)
}

/// Replace a device's components with what `change` makes of them. The
/// device takes its whole list at once, so the caller holds
/// [`super::WIRING_WRITES`].
///
/// The daemon stores the list before it answers. When no answer comes, what
/// the device holds says whether the change is in place. A refusal is an
/// answer: a daemon that could not keep the list on disk may still show it.
pub async fn rewire(
    device_id: &str,
    change: impl FnOnce(&api::DeviceComponentsResponse) -> Vec<api::ComponentBinding>,
) -> Result<Wired, Unwired> {
    let mut sent = None;
    let write = async {
        let bindings = change(&api::fetch_device_attachments(device_id).await?);
        let request = api::UpdateAttachmentsRequest {
            bindings: sent.insert(bindings).clone(),
            validate_only: false,
        };
        api::update_device_attachments(device_id, &request).await
    };
    let error = match answered_within(write, WIRING_DEADLINE).await {
        Ok(updated) => {
            return Ok(Wired {
                bindings: updated.bindings,
                suggested_zones: updated.suggested_zones,
            });
        }
        Err(error) => error,
    };
    let unanswered = matches!(error, ApiError::Network(_) | ApiError::Parse(_));
    let Some(sent) = sent.filter(|_| unanswered) else {
        return Err(Unwired {
            error,
            bindings: None,
        });
    };
    let read = api::fetch_device_attachments(device_id);
    match answered_within(read, READ_BACK_DEADLINE).await {
        Ok(held) if holds(&held.bindings, &sent) => Ok(Wired {
            bindings: held.bindings,
            suggested_zones: held.suggested_zones,
        }),
        Ok(held) => Err(Unwired {
            error,
            bindings: Some(held.bindings),
        }),
        Err(_) => Err(Unwired {
            error,
            bindings: None,
        }),
    }
}

/// Whether `held` is what `sent` becomes once stored, which trims names and
/// drops blank ones.
fn holds(held: &[api::ComponentBindingSummary], sent: &[api::ComponentBinding]) -> bool {
    let stored = sent.iter().cloned().map(|mut binding| {
        binding.name = binding
            .name
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        binding
    });
    held.iter().map(rebind).eq(stored)
}
