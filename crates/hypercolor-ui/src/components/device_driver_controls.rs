//! Settings a driver offers for one device, built from the control surface
//! the daemon describes. Renders nothing for a device whose driver has none.

use std::collections::BTreeMap;

use hypercolor_leptos_ext::events::Change;
use hypercolor_types::canvas::{Rgb, Rgba};
use hypercolor_types::control::{ControlValue, SecretRef};
use hypercolor_types::controls::{
    ActionConfirmationLevel, ControlAccess, ControlActionDescriptor, ControlAvailabilityState,
    ControlFieldDescriptor, ControlGroupDescriptor, ControlSurfaceDocument, ControlSurfaceScope,
    ControlValueMap, ControlValueType,
};
use leptos::prelude::*;

use crate::control_surface_view::{
    action_is_hidden, actionable_control_surfaces, control_value_summary,
    driver_owned_device_control_surfaces, field_is_hidden,
};

use crate::api;
use crate::app::WsContext;
use crate::components::device_card::{
    ACTION_BUTTON, DANGER_BUTTON, Switch, driver_identifier_label,
};
use crate::components::device_detail::SectionTitle;
use crate::components::silk_select::SilkSelect;
use crate::toasts;

type SurfacesResource = LocalResource<api::ApiResult<Vec<ControlSurfaceDocument>>>;

/// A one-line field for a number, an address, or a short text.
const TEXT_FIELD: &str = "w-full min-w-0 rounded-md border border-edge-subtle bg-surface-overlay px-2 py-1.5 text-xs \
     text-fg-primary placeholder-fg-tertiary outline-none focus:border-accent-muted pointer-coarse:min-h-11";

#[component]
pub fn DeviceDriverControls(#[prop(into)] device_id: Signal<String>) -> impl IntoView {
    let ws_ctx = expect_context::<WsContext>();
    let surfaces_resource = api::daemon_resource(move || {
        let id = device_id.get();
        async move { api::fetch_device_control_surfaces(&id, false).await }
    });
    let surface_overrides = RwSignal::new(BTreeMap::<String, ControlSurfaceDocument>::new());

    // Revisions start over with the daemon, so what an earlier connection
    // delivered can't be compared with what this one lists.
    Effect::new(move |_| {
        ws_ctx.connection_generation.track();
        surface_overrides.update(BTreeMap::clear);
    });

    Effect::new(move |_| {
        let Some(event) = ws_ctx.last_control_surface_event.get() else {
            return;
        };
        let current_device_id = device_id.get_untracked();
        if !driver_surface_event_matches_device(&event.surface_id, &current_device_id) {
            return;
        }

        let surface_id = event.surface_id.clone();
        leptos::task::spawn_local(async move {
            match api::fetch_control_surface(&surface_id).await {
                Ok(surface) => {
                    surface_overrides.update(|overrides| {
                        overrides.insert(surface.surface_id.clone(), surface);
                    });
                }
                Err(error) => {
                    leptos::logging::warn!("Driver control surface refresh failed: {error}");
                }
            }
        });
    });

    view! {
        {move || match surfaces_resource.get() {
            Some(Ok(surfaces)) => {
                let current_device_id = device_id.get();
                let surfaces = merge_control_surface_overrides(
                    surfaces,
                    surface_overrides.get(),
                    &current_device_id,
                );
                let surfaces = actionable_control_surfaces(driver_owned_device_control_surfaces(
                    surfaces,
                    &current_device_id,
                ));
                if surfaces.is_empty() {
                    ().into_any()
                } else {
                    let show_surface_titles = surfaces.len() > 1;
                    view! {
                        <section class="space-y-4 px-4 py-4">
                            <SectionTitle text="Device options" />
                            {surfaces.into_iter().map(|surface| {
                                render_surface(surface, show_surface_titles, surfaces_resource)
                            }).collect_view()}
                        </section>
                    }.into_any()
                }
            }
            Some(Err(error)) => view! {
                <section class="space-y-2 px-4 py-4">
                    <SectionTitle text="Device options" />
                    <p class="text-xs text-status-error [overflow-wrap:anywhere]">
                        {format!("Could not load the options: {error}")}
                    </p>
                    <button type="button" class=ACTION_BUTTON on:click=move |_| surfaces_resource.refetch()>
                        "Try again"
                    </button>
                </section>
            }.into_any(),
            None => ().into_any(),
        }}
    }
}

/// The listed surfaces with every newer copy an event brought in.
fn merge_control_surface_overrides(
    mut surfaces: Vec<ControlSurfaceDocument>,
    overrides: BTreeMap<String, ControlSurfaceDocument>,
    device_id: &str,
) -> Vec<ControlSurfaceDocument> {
    for surface in &mut surfaces {
        if let Some(fresh) = overrides
            .get(&surface.surface_id)
            .filter(|fresh| fresh.revision > surface.revision)
        {
            *surface = fresh.clone();
        }
    }

    for surface in overrides.into_values() {
        let already_listed = surfaces
            .iter()
            .any(|listed| listed.surface_id == surface.surface_id);
        if !already_listed && driver_surface_event_matches_device(&surface.surface_id, device_id) {
            surfaces.push(surface);
        }
    }

    surfaces
}

fn driver_surface_event_matches_device(surface_id: &str, device_id: &str) -> bool {
    surface_id.ends_with(&format!(":device:{device_id}"))
}

fn render_surface(
    surface: ControlSurfaceDocument,
    show_title: bool,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    let title = surface_title(&surface);
    let groups = grouped_surface_items(&surface);

    view! {
        <div class="space-y-3">
            {show_title.then(|| view! {
                <p class="text-xs font-medium text-fg-primary">{title}</p>
            })}
            {groups.into_iter().map(|section| {
                render_section(surface.clone(), section, surfaces_resource)
            }).collect_view()}
        </div>
    }
}

#[derive(Clone)]
struct ControlSurfaceSection {
    id: Option<String>,
    label: Option<String>,
    ordering: i32,
    items: Vec<ControlSurfaceItem>,
}

#[derive(Clone)]
enum ControlSurfaceItem {
    Field(ControlFieldDescriptor),
    Action(ControlActionDescriptor),
}

impl ControlSurfaceItem {
    fn ordering(&self) -> i32 {
        match self {
            Self::Field(field) => field.ordering,
            Self::Action(action) => action.ordering,
        }
    }

    fn group_id(&self) -> Option<&str> {
        match self {
            Self::Field(field) => field.group_id.as_deref(),
            Self::Action(action) => action.group_id.as_deref(),
        }
    }
}

fn grouped_surface_items(surface: &ControlSurfaceDocument) -> Vec<ControlSurfaceSection> {
    let mut sections = surface
        .groups
        .iter()
        .cloned()
        .map(section_from_group)
        .collect::<Vec<_>>();
    sections.sort_by(|left, right| {
        left.ordering
            .cmp(&right.ordering)
            .then_with(|| left.label.cmp(&right.label))
    });

    let mut ungrouped = ControlSurfaceSection {
        id: None,
        label: None,
        ordering: i32::MAX,
        items: Vec::new(),
    };
    let mut items = surface
        .fields
        .iter()
        .filter(|field| !field_is_hidden(surface, field))
        .cloned()
        .map(ControlSurfaceItem::Field)
        .chain(
            surface
                .actions
                .iter()
                .filter(|action| !action_is_hidden(surface, action))
                .cloned()
                .map(ControlSurfaceItem::Action),
        )
        .collect::<Vec<_>>();
    items.sort_by_key(ControlSurfaceItem::ordering);

    for item in items {
        let Some(group_id) = item.group_id() else {
            ungrouped.items.push(item);
            continue;
        };
        if let Some(section) = sections
            .iter_mut()
            .find(|section| section.id.as_deref() == Some(group_id))
        {
            section.items.push(item);
        } else {
            ungrouped.items.push(item);
        }
    }

    sections.retain(|section| !section.items.is_empty());
    if !ungrouped.items.is_empty() {
        sections.push(ungrouped);
    }
    sections
}

fn section_from_group(group: ControlGroupDescriptor) -> ControlSurfaceSection {
    ControlSurfaceSection {
        id: Some(group.id),
        label: Some(group.label),
        ordering: group.ordering,
        items: Vec::new(),
    }
}

fn render_section(
    surface: ControlSurfaceDocument,
    section: ControlSurfaceSection,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    let label = section.label.clone();
    let items = section.items.clone();

    view! {
        <div>
            {label.map(|label| view! {
                <p class="pb-1 text-caption font-medium text-fg-tertiary">{label}</p>
            })}
            <div class="divide-y divide-edge-subtle/60">
                {items.into_iter().map(|item| match item {
                    ControlSurfaceItem::Field(field) => {
                        render_field(surface.clone(), field, surfaces_resource).into_any()
                    }
                    ControlSurfaceItem::Action(action) => {
                        render_action(surface.clone(), action, surfaces_resource).into_any()
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

/// One option: what it is on the left, its control on the right, or below
/// when the two do not fit side by side.
fn option_row(
    label: String,
    description: Option<String>,
    note: Option<String>,
    control: AnyView,
) -> impl IntoView {
    view! {
        <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1.5 py-2">
            <div class="min-w-32 flex-1">
                <p class="text-sm leading-snug text-fg-primary">{label}</p>
                {description.map(|text| view! {
                    <p class="text-xs leading-relaxed text-fg-tertiary">{text}</p>
                })}
                {note.map(|text| view! {
                    <p class="text-xs leading-relaxed text-fg-secondary">{text}</p>
                })}
            </div>
            <div class="flex min-w-0 max-w-full justify-end">{control}</div>
        </div>
    }
}

fn render_field(
    surface: ControlSurfaceDocument,
    field: ControlFieldDescriptor,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    let field_id = field.id.clone();
    let current_value = surface.values.get(&field_id).cloned();
    let availability = surface.availability.get(&field_id).cloned();
    let availability_state = availability
        .as_ref()
        .map(|availability| availability.state)
        .unwrap_or(ControlAvailabilityState::Available);
    let availability_reason = availability.and_then(|availability| availability.reason);
    let editable = field.access != ControlAccess::ReadOnly
        && availability_state == ControlAvailabilityState::Available;
    let field_label = field.label.clone();
    let description = field.description.clone();
    let value_view = render_field_editor(
        surface.surface_id.clone(),
        field.clone(),
        current_value,
        editable,
        surfaces_resource,
    );

    option_row(field_label, description, availability_reason, value_view)
}

fn render_field_editor(
    surface_id: String,
    field: ControlFieldDescriptor,
    current_value: Option<ControlValue>,
    editable: bool,
    surfaces_resource: SurfacesResource,
) -> AnyView {
    if !editable {
        return render_read_only_value(current_value.as_ref()).into_any();
    }

    match &field.value_type {
        ControlValueType::Bool => render_bool_editor(
            surface_id,
            field.id.clone(),
            field.label.clone(),
            matches!(current_value, Some(ControlValue::Bool(true))),
            surfaces_resource,
        )
        .into_any(),
        ControlValueType::Integer { min, max, step } => render_number_editor(NumberEditorProps {
            kind: NumberEditorKind::Integer,
            surface_id,
            field_id: field.id.clone(),
            label: field.label.clone(),
            value: number_text(current_value.as_ref()),
            min: min.map(|value| value.to_string()),
            max: max.map(|value| value.to_string()),
            step: step.map_or_else(|| "1".to_string(), |value| value.to_string()),
            surfaces_resource,
        })
        .into_any(),
        ControlValueType::Float { min, max, step } => render_number_editor(NumberEditorProps {
            kind: NumberEditorKind::Float,
            surface_id,
            field_id: field.id.clone(),
            label: field.label.clone(),
            value: number_text(current_value.as_ref()),
            min: min.map(|value| value.to_string()),
            max: max.map(|value| value.to_string()),
            step: step.map_or_else(|| "0.01".to_string(), |value| value.to_string()),
            surfaces_resource,
        })
        .into_any(),
        ControlValueType::DurationMs { min, max, step } => {
            render_number_editor(NumberEditorProps {
                kind: NumberEditorKind::DurationMs,
                surface_id,
                field_id: field.id.clone(),
                label: field.label.clone(),
                value: number_text(current_value.as_ref()),
                min: min.map(|value| value.to_string()),
                max: max.map(|value| value.to_string()),
                step: step.map_or_else(|| "100".to_string(), |value| value.to_string()),
                surfaces_resource,
            })
            .into_any()
        }
        ControlValueType::Enum { options } => render_enum_editor(
            surface_id,
            field.id.clone(),
            field.label.clone(),
            enum_text(current_value.as_ref()),
            options
                .iter()
                .map(|option| (option.value.clone(), option.label.clone()))
                .collect(),
            surfaces_resource,
        )
        .into_any(),
        ControlValueType::String { .. }
        | ControlValueType::Secret
        | ControlValueType::IpAddress
        | ControlValueType::MacAddress
        | ControlValueType::ColorRgb
        | ControlValueType::ColorRgba => render_text_editor(
            text_editor_kind(&field.value_type),
            surface_id,
            field.id.clone(),
            field.label.clone(),
            value_text(current_value.as_ref()),
            surfaces_resource,
        )
        .into_any(),
        ControlValueType::Flags { .. }
        | ControlValueType::List { .. }
        | ControlValueType::Object { .. }
        | ControlValueType::Unknown => render_read_only_value(current_value.as_ref()).into_any(),
    }
}

fn render_read_only_value(current_value: Option<&ControlValue>) -> impl IntoView {
    let summary = value_text(current_value);
    view! {
        <span class="text-right text-xs text-fg-secondary [overflow-wrap:anywhere]">
            {if summary.is_empty() { "Not available".to_owned() } else { summary }}
        </span>
    }
}

fn render_bool_editor(
    surface_id: String,
    field_id: String,
    label: String,
    checked: bool,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    // Shown as asked at once; the refetch after the write settles it.
    let shown = RwSignal::new(checked);
    view! {
        <Switch
            label=label
            checked=shown
            on_change=Callback::new(move |next: bool| {
                shown.set(next);
                apply_change(
                    surface_id.clone(),
                    field_id.clone(),
                    ControlValue::Bool(next),
                    surfaces_resource,
                );
            })
        />
    }
}

struct NumberEditorProps {
    kind: NumberEditorKind,
    surface_id: String,
    field_id: String,
    label: String,
    value: String,
    min: Option<String>,
    max: Option<String>,
    step: String,
    surfaces_resource: SurfacesResource,
}

#[derive(Clone, Copy)]
enum NumberEditorKind {
    Integer,
    Float,
    DurationMs,
}

fn render_number_editor(props: NumberEditorProps) -> impl IntoView {
    let NumberEditorProps {
        kind,
        surface_id,
        field_id,
        label,
        value,
        min,
        max,
        step,
        surfaces_resource,
    } = props;
    let is_duration = matches!(kind, NumberEditorKind::DurationMs);

    let input = view! {
        <input
            type="number"
            class=format!("max-w-28 text-right tabular-nums {TEXT_FIELD}")
            aria-label=label
            prop:value=value
            min=min
            max=max
            step=step
            on:change=move |ev| {
                let Some(raw) = Change::from_event(ev).value_string() else {
                    return;
                };
                let parsed = match parse_number_value(kind, &raw) {
                    Ok(value) => value,
                    Err(error) => {
                        toasts::toast_error(&error);
                        return;
                    }
                };
                apply_change(
                    surface_id.clone(),
                    field_id.clone(),
                    parsed,
                    surfaces_resource,
                );
            }
        />
    };
    if is_duration {
        view! {
            <span class="flex items-center gap-1.5 text-xs text-fg-tertiary">{input}"ms"</span>
        }
        .into_any()
    } else {
        input.into_any()
    }
}

fn render_enum_editor(
    surface_id: String,
    field_id: String,
    label: String,
    value: String,
    options: Vec<(String, String)>,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    let shown = RwSignal::new(value);
    view! {
        <SilkSelect
            value=shown
            options=Signal::stored(options)
            on_change=Callback::new(move |next: String| {
                shown.set(next.clone());
                apply_change(
                    surface_id.clone(),
                    field_id.clone(),
                    ControlValue::Enum(next),
                    surfaces_resource,
                );
            })
            placeholder="Choose"
            class="min-w-36 rounded-lg border border-edge-subtle bg-surface-overlay px-3 py-1.5 text-xs text-fg-primary"
            fit_options=true
            aria_label=label
        />
    }
}

fn render_text_editor(
    kind: TextEditorKind,
    surface_id: String,
    field_id: String,
    label: String,
    value: String,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    let is_secret = matches!(kind, TextEditorKind::Secret);
    view! {
        <input
            type=if is_secret { "password" } else { "text" }
            class=format!("max-w-44 {TEXT_FIELD}")
            aria-label=label
            prop:value=if is_secret { String::new() } else { value }
            placeholder=if is_secret { "Saved" } else { "" }
            on:change=move |ev| {
                let Some(raw) = Change::from_event(ev).value_string() else {
                    return;
                };
                let value = match text_value(kind, raw) {
                    Ok(value) => value,
                    Err(error) => {
                        toasts::toast_error(&error);
                        return;
                    }
                };
                apply_change(
                    surface_id.clone(),
                    field_id.clone(),
                    value,
                    surfaces_resource,
                );
            }
        />
    }
}

fn render_action(
    surface: ControlSurfaceDocument,
    action: ControlActionDescriptor,
    surfaces_resource: SurfacesResource,
) -> impl IntoView {
    let action_id = action.id.clone();
    let state = surface
        .action_availability
        .get(&action_id)
        .map(|availability| availability.state)
        .unwrap_or(ControlAvailabilityState::Available);
    let enabled = state == ControlAvailabilityState::Available && action.input_fields.is_empty();
    let destructive = action
        .confirmation
        .as_ref()
        .is_some_and(|confirmation| confirmation.level == ActionConfirmationLevel::Destructive);
    let confirmation_message = action
        .confirmation
        .as_ref()
        .map(|confirmation| confirmation.message.clone());
    let (confirmation_armed, set_confirmation_armed) = signal(false);
    let surface_id = surface.surface_id.clone();
    let note = surface
        .action_availability
        .get(&action.id)
        .and_then(|availability| availability.reason.clone());
    let label = action.label.clone();
    let button = view! {
        <button
            type="button"
            class=move || if destructive || confirmation_armed.get() { DANGER_BUTTON } else { ACTION_BUTTON }
            aria-label=move || if confirmation_armed.get() {
                format!("Confirm: {label}")
            } else {
                label.clone()
            }
            disabled=!enabled
            on:click=move |_| {
                if let Some(message) = confirmation_message.clone()
                    && !confirmation_armed.get_untracked()
                {
                    set_confirmation_armed.set(true);
                    toasts::toast_info(&message);
                    return;
                }
                let surface_id = surface_id.clone();
                let action_id = action_id.clone();
                leptos::task::spawn_local(async move {
                    let result = api::invoke_control_action(
                        &surface_id,
                        &action_id,
                        ControlValueMap::new(),
                    )
                    .await;
                    let _ = set_confirmation_armed.try_set(false);
                    match result {
                        Ok(_) => {
                            toasts::toast_success("Sent to the device");
                            surfaces_resource.refetch();
                        }
                        Err(error) => {
                            toasts::toast_error(&format!("Could not do that: {error}"));
                        }
                    }
                });
            }
        >
            {move || if confirmation_armed.get() { "Confirm" } else { "Run" }}
        </button>
    };
    option_row(
        action.label.clone(),
        action.description.clone(),
        note,
        button.into_any(),
    )
}

fn apply_change(
    surface_id: String,
    field_id: String,
    value: ControlValue,
    surfaces_resource: SurfacesResource,
) {
    leptos::task::spawn_local(async move {
        if let Err(error) = value.validate() {
            toasts::toast_error(&format!("Could not change that option: {error}"));
            surfaces_resource.refetch();
            return;
        }
        let values = BTreeMap::from([(field_id, value)]);
        if let Err(error) = api::patch_control_values(&surface_id, values).await {
            toasts::toast_error(&format!("Could not change that option: {error}"));
        }
        surfaces_resource.refetch();
    });
}

fn parse_number_value(kind: NumberEditorKind, raw: &str) -> Result<ControlValue, String> {
    match kind {
        NumberEditorKind::Integer => raw
            .parse::<i64>()
            .map(ControlValue::Int)
            .map_err(|_| "Enter a whole number".to_string()),
        NumberEditorKind::Float => raw
            .parse::<f64>()
            .map(ControlValue::Float)
            .map_err(|_| "Enter a number".to_string()),
        NumberEditorKind::DurationMs => raw
            .parse::<u64>()
            .map(|value| ControlValue::Duration(std::time::Duration::from_millis(value)))
            .map_err(|_| "Enter a time in milliseconds".to_string()),
    }
}

#[derive(Clone, Copy)]
enum TextEditorKind {
    String,
    Secret,
    IpAddress,
    MacAddress,
    ColorRgb,
    ColorRgba,
}

fn text_editor_kind(value_type: &ControlValueType) -> TextEditorKind {
    match value_type {
        ControlValueType::Secret => TextEditorKind::Secret,
        ControlValueType::IpAddress => TextEditorKind::IpAddress,
        ControlValueType::MacAddress => TextEditorKind::MacAddress,
        ControlValueType::ColorRgb => TextEditorKind::ColorRgb,
        ControlValueType::ColorRgba => TextEditorKind::ColorRgba,
        _ => TextEditorKind::String,
    }
}

fn text_value(kind: TextEditorKind, raw: String) -> Result<ControlValue, String> {
    match kind {
        TextEditorKind::String => Ok(ControlValue::Text(raw)),
        TextEditorKind::Secret => Ok(ControlValue::SecretRef(SecretRef::new(raw))),
        TextEditorKind::IpAddress => ControlValue::ip(raw).map_err(|error| error.to_string()),
        TextEditorKind::MacAddress => ControlValue::mac(raw).map_err(|error| error.to_string()),
        TextEditorKind::ColorRgb => {
            let [r, g, b] = parse_color_rgb(&raw);
            Ok(ControlValue::ColorRgb(Rgb::new(r, g, b)))
        }
        TextEditorKind::ColorRgba => {
            let [r, g, b, a] = parse_color_rgba(&raw);
            Ok(ControlValue::ColorRgba(Rgba::new(r, g, b, a)))
        }
    }
}

fn parse_color_rgb(raw: &str) -> [u8; 3] {
    let bytes = parse_color_bytes(raw);
    [bytes[0], bytes[1], bytes[2]]
}

fn parse_color_rgba(raw: &str) -> [u8; 4] {
    let bytes = parse_color_bytes(raw);
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

/// Parse whatever the user has typed so far into color bytes.
///
/// This stays off the kernel's hex parser deliberately. The field is a
/// live text editor, so it sees every prefix of a color on the way to a
/// complete one, and filling channels as their digits arrive is what
/// makes the swatch track typing. The kernel's grammar is all-or-
/// nothing, and its shorthand expansion would read a half-typed "abc"
/// as a complete three-digit color.
fn parse_color_bytes(raw: &str) -> [u8; 4] {
    let hex = raw.trim().trim_start_matches('#');
    let mut out = [0_u8, 0_u8, 0_u8, 255_u8];
    for (index, channel) in out.iter_mut().enumerate() {
        let start = index * 2;
        let end = start + 2;
        if end <= hex.len()
            && let Ok(byte) = u8::from_str_radix(&hex[start..end], 16)
        {
            *channel = byte;
        }
    }
    out
}

fn number_text(value: Option<&ControlValue>) -> String {
    match value {
        Some(ControlValue::Int(value)) => value.to_string(),
        Some(ControlValue::Float(value)) => value.to_string(),
        Some(ControlValue::Duration(value)) => value.as_millis().to_string(),
        _ => String::new(),
    }
}

fn enum_text(value: Option<&ControlValue>) -> String {
    match value {
        Some(ControlValue::Enum(value)) => value.clone(),
        _ => String::new(),
    }
}

fn value_text(value: Option<&ControlValue>) -> String {
    control_value_summary(value)
}

fn surface_title(surface: &ControlSurfaceDocument) -> String {
    match &surface.scope {
        ControlSurfaceScope::Driver { driver_id }
        | ControlSurfaceScope::Device { driver_id, .. } => {
            driver_identifier_label(driver_id).unwrap_or_else(|| driver_id.to_uppercase())
        }
    }
}
