//! MCP tool definitions — the daemon tools exposed to AI assistants.
//!
//! Each tool is a `ToolDefinition` with a JSON Schema input spec. Tool execution
//! is handled by `execute_tool_with_state`, which dispatches to the appropriate
//! handler in a per-cluster submodule.

use std::collections::HashMap;
use std::sync::LazyLock;

use hypercolor_types::controls::RejectedControlChange;
use jsonschema::error::ValidationErrorKind;
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::ToSchema;

use crate::app_state::AppState;
use crate::domain::DomainError;
use crate::domain::effect::guest::EffectAuthor;
use crate::domain::scene::written_by;
use crate::mcp::selector::SelectorError;

mod authoring;
mod canvas;
mod composition;
mod devices;
mod displays;
mod effects;
mod experiments;
mod leds;
mod scenes;
mod system;
mod zones;

/// Definition of a single MCP tool.
#[derive(Debug, Clone)]
pub struct ToolDefinition {
    /// Tool name in `snake_case` per MCP convention.
    pub name: String,
    /// Human-readable title for display in tool lists.
    pub title: String,
    /// Detailed description of what the tool does and how to use it.
    pub description: String,
    /// JSON Schema for the tool's input parameters.
    pub input_schema: Value,
    /// JSON Schema for the tool's structured result payload.
    pub output_schema: Value,
    /// Whether this tool only reads state (never modifies).
    pub read_only: bool,
    /// Whether this tool may overwrite state a caller cannot recover.
    ///
    /// A tool is destructive when running it discards something the
    /// client did not supply and cannot get back: the running effect's
    /// live control values, a scene's whole layer tree, a display's
    /// assigned face. A reversible value write (brightness, output
    /// power) or a pure creation (a new scene) is additive, not
    /// destructive. Meaningful only when [`Self::read_only`] is false;
    /// read-only tools declare `false`.
    pub destructive: bool,
    /// Whether repeated calls with the same input produce the same result.
    pub idempotent: bool,
}

/// One image a tool returns beside its structured payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolImage {
    /// Base64-encoded image bytes.
    pub data: String,
    /// MIME type of the decoded bytes.
    pub mime_type: &'static str,
}

/// A tool's complete result: the structured payload every tool returns, plus
/// images for the tools that produce something to look at.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResponse {
    /// Structured payload, validated against the tool's output schema.
    pub payload: Value,
    /// Images in the order the client should show them.
    pub images: Vec<ToolImage>,
}

impl ToolResponse {
    /// A payload-only response.
    #[must_use]
    pub const fn structured(payload: Value) -> Self {
        Self {
            payload,
            images: Vec::new(),
        }
    }
}

/// Build all MCP tool definitions.
pub fn build_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        effects::build_set_effect(),
        effects::build_add_layer(),
        effects::build_list_effects(),
        system::build_set_output_power(),
        scenes::build_clear_zone(),
        scenes::build_adjust_controls(),
        effects::build_set_color(),
        devices::build_get_devices(),
        devices::build_set_brightness(),
        system::build_get_status(),
        scenes::build_activate_scene(),
        scenes::build_list_scenes(),
        scenes::build_create_scene(),
        composition::build_compose_scene(),
        scenes::build_snapshot_scene(),
        scenes::build_deactivate_scene(),
        zones::build_inspect_zone(),
        zones::build_set_zone_control(),
        system::build_get_audio_state(),
        system::build_get_sensor_data(),
        displays::build_set_display_face(),
        system::build_get_layout(),
        system::build_diagnose(),
        system::build_openrgb_status(),
        canvas::build_capture_canvas(),
        leds::build_capture_leds(),
        experiments::build_cleanup(),
        authoring::build_install_effect(),
        authoring::build_get_effect_console(),
    ]
}

struct InputContract {
    schema: Value,
    validator: jsonschema::Validator,
}

static INPUT_CONTRACTS: LazyLock<Result<HashMap<String, InputContract>, String>> =
    LazyLock::new(|| {
        build_tool_definitions()
            .into_iter()
            .map(|tool| {
                jsonschema::validator_for(&tool.input_schema)
                    .map(|validator| {
                        (
                            tool.name.clone(),
                            InputContract {
                                schema: tool.input_schema,
                                validator,
                            },
                        )
                    })
                    .map_err(|error| format!("invalid input schema for {}: {error}", tool.name))
            })
            .collect()
    });

static OUTPUT_CONTRACTS: LazyLock<Result<HashMap<String, jsonschema::Validator>, String>> =
    LazyLock::new(|| {
        build_tool_definitions()
            .into_iter()
            .map(|tool| {
                jsonschema::validator_for(&tool.output_schema)
                    .map(|validator| (tool.name.clone(), validator))
                    .map_err(|error| format!("invalid output schema for {}: {error}", tool.name))
            })
            .collect()
    });

fn validate_params(name: &str, params: &Value) -> Result<Value, ToolError> {
    let contracts = INPUT_CONTRACTS
        .as_ref()
        .map_err(|error| ToolError::Internal(error.clone()))?;
    let Some(contract) = contracts.get(name) else {
        return Ok(params.clone());
    };
    if let Some(param) = undeclared_parameter(&contract.schema, params, "") {
        return Err(ToolError::InvalidParam {
            reason: format!("{name} does not accept a '{param}' argument"),
            param,
        });
    }
    let errors = contract.validator.iter_errors(params).collect::<Vec<_>>();
    if let Some(error) = errors
        .iter()
        .find(|error| {
            matches!(
                error.kind(),
                ValidationErrorKind::AdditionalProperties { .. }
            )
        })
        .or_else(|| errors.first())
    {
        return Err(tool_validation_error(name, error));
    }

    let mut normalized = params.clone();
    normalize_integer_values(
        contract.schema["$defs"].as_object(),
        &contract.schema,
        &mut normalized,
        "",
    )?;
    Ok(normalized)
}

fn tool_validation_error(name: &str, error: &jsonschema::ValidationError<'_>) -> ToolError {
    match error.kind() {
        ValidationErrorKind::Required { property } => {
            let pointer = error.instance_path().to_string();
            let parent = parameter_path(&pointer);
            let property = property.as_str().unwrap_or("arguments");
            let param = parent.map_or_else(
                || property.to_owned(),
                |parent| format!("{parent}.{property}"),
            );
            ToolError::MissingParam(param)
        }
        ValidationErrorKind::AdditionalProperties { unexpected } => {
            let property = unexpected
                .first()
                .cloned()
                .unwrap_or_else(|| "arguments".to_owned());
            let pointer = error.instance_path().to_string();
            let parent = parameter_path(&pointer);
            let param =
                parent.map_or_else(|| property.clone(), |parent| format!("{parent}.{property}"));
            ToolError::InvalidParam {
                reason: format!("{name} does not accept a '{param}' argument"),
                param,
            }
        }
        _ => {
            let pointer = error.instance_path().to_string();
            let param = parameter_path(&pointer).unwrap_or_else(|| "arguments".to_owned());
            ToolError::InvalidParam {
                param,
                reason: error.masked().to_string(),
            }
        }
    }
}

fn parameter_path(pointer: &str) -> Option<String> {
    pointer
        .strip_prefix('/')
        .filter(|path| !path.is_empty())
        .map(|path| path.replace('/', "."))
}

fn undeclared_parameter(schema: &Value, instance: &Value, parameter: &str) -> Option<String> {
    if let Some(object) = instance.as_object() {
        let properties = schema["properties"].as_object();
        if schema["additionalProperties"] == Value::Bool(false) {
            for name in object.keys() {
                if !properties.is_some_and(|properties| properties.contains_key(name)) {
                    return Some(if parameter.is_empty() {
                        name.clone()
                    } else {
                        format!("{parameter}.{name}")
                    });
                }
            }
        }
        if let Some(properties) = properties {
            for (name, child_schema) in properties {
                let Some(child) = object.get(name) else {
                    continue;
                };
                let child_parameter = if parameter.is_empty() {
                    name.clone()
                } else {
                    format!("{parameter}.{name}")
                };
                if let Some(param) = undeclared_parameter(child_schema, child, &child_parameter) {
                    return Some(param);
                }
            }
        }
    }

    if let (Some(item_schema), Some(items)) = (schema.get("items"), instance.as_array()) {
        for (index, item) in items.iter().enumerate() {
            let item_parameter = if parameter.is_empty() {
                index.to_string()
            } else {
                format!("{parameter}.{index}")
            };
            if let Some(param) = undeclared_parameter(item_schema, item, &item_parameter) {
                return Some(param);
            }
        }
    }

    None
}

/// Preserve JSON Schema's mathematical integer semantics for Serde readers.
///
/// Values such as `50.0` satisfy an `integer` schema, but Serde retains their
/// floating representation and `as_u64` rejects them. Normalizing only the
/// schema-approved integer nodes prevents handlers from silently substituting
/// defaults for valid calls.
fn normalize_integer_values(
    definitions: Option<&serde_json::Map<String, Value>>,
    schema: &Value,
    instance: &mut Value,
    parameter: &str,
) -> Result<(), ToolError> {
    let schema = definitions.map_or(schema, |defs| resolve_definition(schema, defs));
    // Utoipa describes an optional integer as ["integer", "null"].
    let kind = &schema["type"];
    if kind == "integer"
        || kind.as_array().is_some_and(|types| {
            types.iter().any(|ty| ty == "integer") && !types.iter().any(|ty| ty == "number")
        })
    {
        let Value::Number(number) = instance else {
            return Ok(());
        };
        if number.as_i64().is_some() || number.as_u64().is_some() {
            return Ok(());
        }

        let value = number.as_f64().ok_or_else(|| ToolError::InvalidParam {
            param: parameter.to_owned(),
            reason: "integer cannot be represented by the daemon".into(),
        })?;
        let normalized = if (0.0..18_446_744_073_709_551_616.0).contains(&value) {
            serde_json::Number::from(value as u64)
        } else if (-9_223_372_036_854_775_808.0..0.0).contains(&value) {
            serde_json::Number::from(value as i64)
        } else {
            return Err(ToolError::InvalidParam {
                param: parameter.to_owned(),
                reason: "integer is outside the daemon's supported range".into(),
            });
        };
        *instance = Value::Number(normalized);
        return Ok(());
    }

    if let (Some(properties), Some(instance)) =
        (schema["properties"].as_object(), instance.as_object_mut())
    {
        for (name, child_schema) in properties {
            let Some(child) = instance.get_mut(name) else {
                continue;
            };
            let child_parameter = if parameter.is_empty() {
                name.clone()
            } else {
                format!("{parameter}.{name}")
            };
            normalize_integer_values(definitions, child_schema, child, &child_parameter)?;
        }
    }

    if let (Some(item_schema), Some(items)) = (schema.get("items"), instance.as_array_mut()) {
        for (index, item) in items.iter_mut().enumerate() {
            let item_parameter = if parameter.is_empty() {
                index.to_string()
            } else {
                format!("{parameter}.{index}")
            };
            normalize_integer_values(definitions, item_schema, item, &item_parameter)?;
        }
    }

    Ok(())
}

pub(super) fn output_schema<T: ToSchema>() -> Value {
    let mut definitions = Vec::new();
    T::schemas(&mut definitions);

    let mut root = serde_json::to_value(T::schema())
        .expect("utoipa output schemas should serialize to JSON values");
    rewrite_schema_refs(&mut root);

    let mut definitions: serde_json::Map<String, Value> = definitions
        .into_iter()
        .map(|(name, schema)| {
            let mut schema = serde_json::to_value(schema)
                .expect("utoipa referenced schemas should serialize to JSON values");
            rewrite_schema_refs(&mut schema);
            (name, schema)
        })
        .collect();

    let open_definitions = definitions.clone();
    merge_flattened_objects(&mut root, &open_definitions);
    for schema in definitions.values_mut() {
        merge_flattened_objects(schema, &open_definitions);
    }

    close_typed_objects(&mut root);
    for schema in definitions.values_mut() {
        close_typed_objects(schema);
    }

    if !definitions.is_empty() {
        root.as_object_mut()
            .expect("MCP output schemas must have an object root")
            .insert("$defs".to_owned(), Value::Object(definitions));
    }

    root
}

/// Fold `allOf` object branches into one object so the closed-object
/// rule below can hold. `#[serde(flatten)]` renders as `allOf` over the
/// flattened type and the remaining fields; closing each branch on its
/// own would reject the other branch's keys.
fn merge_flattened_objects(schema: &mut Value, definitions: &serde_json::Map<String, Value>) {
    match schema {
        Value::Object(object) => {
            for value in object.values_mut() {
                merge_flattened_objects(value, definitions);
            }
            let Some(Value::Array(branches)) = object.get("allOf") else {
                return;
            };
            let mut properties = serde_json::Map::new();
            let mut required = Vec::new();
            for branch in branches {
                let resolved = resolve_definition(branch, definitions);
                let Some(branch) = resolved.as_object() else {
                    return;
                };
                if !branch.contains_key("properties") {
                    return;
                }
                if let Some(Value::Object(fields)) = branch.get("properties") {
                    properties.extend(fields.clone());
                }
                if let Some(Value::Array(names)) = branch.get("required") {
                    required.extend(names.iter().cloned());
                }
            }
            object.remove("allOf");
            object.insert("type".to_owned(), Value::String("object".to_owned()));
            object.insert("properties".to_owned(), Value::Object(properties));
            if !required.is_empty() {
                object.insert("required".to_owned(), Value::Array(required));
            }
        }
        Value::Array(items) => {
            for item in items {
                merge_flattened_objects(item, definitions);
            }
        }
        _ => {}
    }
}

fn resolve_definition<'a>(
    schema: &'a Value,
    definitions: &'a serde_json::Map<String, Value>,
) -> &'a Value {
    schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix("#/$defs/"))
        .and_then(|name| definitions.get(name))
        .unwrap_or(schema)
}

pub(super) fn serialize_result<T: Serialize>(result: T) -> Result<Value, ToolError> {
    serde_json::to_value(result).map_err(|error| ToolError::Internal(error.to_string()))
}

fn rewrite_schema_refs(schema: &mut Value) {
    match schema {
        Value::Object(object) => {
            if let Some(reference) = object.get_mut("$ref")
                && let Some(value) = reference.as_str()
                && let Some(name) = value.strip_prefix("#/components/schemas/")
            {
                *reference = Value::String(format!("#/$defs/{name}"));
            }
            for value in object.values_mut() {
                rewrite_schema_refs(value);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_schema_refs(item);
            }
        }
        _ => {}
    }
}

fn close_typed_objects(schema: &mut Value) {
    match schema {
        Value::Object(object) => {
            if object.contains_key("properties") && !object.contains_key("additionalProperties") {
                object.insert("additionalProperties".to_owned(), Value::Bool(false));
            }
            for value in object.values_mut() {
                close_typed_objects(value);
            }
        }
        Value::Array(items) => {
            for item in items {
                close_typed_objects(item);
            }
        }
        _ => {}
    }
}

/// Execute a tool with live daemon state access, keeping only its
/// structured payload.
pub async fn execute_tool_with_state(
    name: &str,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    execute_tool_response_with_state(name, params, state)
        .await
        .map(|response| response.payload)
}

/// Execute a tool with live daemon state access, returning its payload and
/// any images it produced.
pub async fn execute_tool_response_with_state(
    name: &str,
    params: &Value,
    state: &AppState,
) -> Result<ToolResponse, ToolError> {
    execute_tool_response_as(EffectAuthor::Owner, name, params, state).await
}

/// Execute a tool for the owner, or for an agent let in from outside. The
/// caller has to know which, and to decide what else a guest may run: only
/// the effect authoring tools behave differently here.
pub async fn execute_tool_response_as(
    author: EffectAuthor,
    name: &str,
    params: &Value,
    state: &AppState,
) -> Result<ToolResponse, ToolError> {
    state
        .domains
        .requests
        .run(Box::pin(written_by(author, async {
            let params = validate_params(name, params)?;
            let response = match name {
                "capture_canvas" => {
                    canvas::handle_capture_canvas_with_state(&params, state).await?
                }
                _ => ToolResponse::structured(
                    execute_structured_tool(author, name, &params, state).await?,
                ),
            };
            validate_result(name, &response.payload)?;
            Ok(response)
        })))
        .await
        .unwrap_or_else(|| Err(ToolError::Conflict("Hypercolor is shutting down".into())))
}

async fn execute_structured_tool(
    author: EffectAuthor,
    name: &str,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    match name {
        "set_effect" => effects::handle_set_effect_with_state(params, state).await,
        "add_layer" => effects::handle_add_layer_with_state(params, state).await,
        "list_effects" => effects::handle_list_effects_with_state(params, state).await,
        "set_output_power" => system::handle_set_output_power_with_state(params, state).await,
        "clear_zone" => scenes::handle_clear_zone_with_state(params, state).await,
        "adjust_controls" => scenes::handle_adjust_controls_with_state(params, state).await,
        "set_color" => effects::handle_set_color_with_state(params, state).await,
        "get_devices" => devices::handle_get_devices_with_state(params, state).await,
        "set_brightness" => devices::handle_set_brightness_with_state(params, state).await,
        "get_status" => system::handle_get_status_with_state(state).await,
        "activate_scene" => scenes::handle_activate_scene_with_state(params, state).await,
        "list_scenes" => scenes::handle_list_scenes_with_state(params, state).await,
        "compose_scene" => composition::handle_compose_scene(author, params, state).await,
        "create_scene" => scenes::handle_create_scene_with_state(author, params, state).await,
        "snapshot_scene" => scenes::handle_snapshot_scene_with_state(author, params, state).await,
        "cleanup" => experiments::cleanup(author, params, state).await,
        "capture_leds" => leds::handle_capture_leds_with_state(params, state).await,
        "deactivate_scene" => scenes::handle_deactivate_scene_with_state(params, state).await,
        "inspect_zone" => zones::handle_inspect_zone_with_state(params, state).await,
        "set_zone_control" => zones::handle_set_zone_control_with_state(params, state).await,
        "get_audio_state" => system::handle_get_audio_state_with_state(state),
        "get_sensor_data" => system::handle_get_sensor_data_with_state(params, state),
        "set_display_face" => displays::handle_set_display_face_with_state(params, state).await,
        "get_layout" => system::handle_get_layout_with_state(state).await,
        "diagnose" => system::handle_diagnose_with_state(params, state).await,
        "install_effect" => {
            authoring::handle_install_effect_with_state(author, params, state).await
        }
        "get_effect_console" => {
            authoring::handle_get_effect_console_with_state(author, params, state).await
        }
        "openrgb_status" => serialize_result(
            crate::domain::openrgb_setup::openrgb_status(&state.domains.devices).await,
        ),
        _ => Err(ToolError::NotFound(name.to_owned())),
    }
}

fn validate_result(name: &str, result: &Value) -> Result<(), ToolError> {
    let contracts = OUTPUT_CONTRACTS
        .as_ref()
        .map_err(|error| ToolError::Internal(error.clone()))?;
    let Some(contract) = contracts.get(name) else {
        return Ok(());
    };
    if let Some(error) = contract.iter_errors(result).next() {
        tracing::error!(tool = name, %error, "MCP result violated its schema");
        return Err(ToolError::Internal(format!(
            "{name} produced a result outside its declared schema"
        )));
    }
    Ok(())
}

/// Errors that can occur during tool execution.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    /// Tool name not recognized.
    #[error("tool not found: {0}")]
    NotFound(String),
    /// Required parameter missing.
    #[error("missing required parameter: {0}")]
    MissingParam(String),
    /// Parameter has wrong type or invalid value.
    #[error("invalid parameter '{param}': {reason}")]
    InvalidParam {
        /// Parameter name.
        param: String,
        /// What was wrong with it.
        reason: String,
    },
    /// A human-friendly resource selector did not resolve uniquely.
    #[error("invalid parameter '{param}': {source}")]
    InvalidSelector {
        /// Parameter name.
        param: String,
        /// Structured selector failure.
        source: SelectorError,
    },
    /// A `zone` or `zones` argument named no lighting zone, or several.
    #[error("invalid parameter '{param}': {message}")]
    ZoneSelector {
        /// Parameter name.
        param: &'static str,
        /// The failure with the lighting zones it could have named, in
        /// scene order.
        message: String,
        /// Structured selector failure, candidates in scene order.
        selector: SelectorError,
        /// The one zone whose name contains the query, when there is one.
        suggestion: Option<String>,
    },
    /// Current daemon state rejects the requested mutation.
    #[error("operation conflict: {0}")]
    Conflict(String),
    /// Internal execution error.
    #[error("execution error: {0}")]
    Internal(String),
}

impl ToolError {
    /// JSON-RPC error code for this error type.
    pub const fn error_code(&self) -> i64 {
        match self {
            Self::NotFound(_) => -32601, // Method not found
            Self::MissingParam(_)
            | Self::InvalidParam { .. }
            | Self::InvalidSelector { .. }
            | Self::ZoneSelector { .. } => -32602, // Invalid params
            Self::Conflict(_) => -32000, // Server error / state conflict
            Self::Internal(_) => -32603, // Internal error
        }
    }

    /// Build an invalid-parameter error from the shared selector policy.
    pub fn selector(param: impl Into<String>, source: SelectorError) -> Self {
        Self::InvalidSelector {
            param: param.into(),
            source,
        }
    }

    /// Structured details rendered alongside the MCP error code and message.
    #[must_use]
    pub fn details(&self) -> Option<Value> {
        match self {
            Self::MissingParam(parameter) => Some(json!({ "parameter": parameter })),
            Self::InvalidParam { param, .. } => Some(json!({ "parameter": param })),
            Self::InvalidSelector { param, source } => Some(json!({
                "kind": source.kind(),
                "parameter": param,
                "query": source.query(),
                "candidates": source.candidates(),
            })),
            Self::ZoneSelector {
                param,
                selector,
                suggestion,
                ..
            } => {
                let mut details = json!({
                    "kind": selector.kind(),
                    "parameter": param,
                    "query": selector.query(),
                    "candidates": selector.candidates(),
                });
                if let Some(suggestion) = suggestion {
                    details["suggestion"] = json!(suggestion);
                }
                Some(details)
            }
            Self::NotFound(_) | Self::Conflict(_) | Self::Internal(_) => None,
        }
    }
}

/// What a caller has to change, for the details that list it. Agents read
/// the message, where the REST API has a field for these.
fn validation_reasons(details: &crate::domain::DomainErrorDetails) -> Option<String> {
    use crate::domain::DomainErrorDetails::{Errors, RejectedControls, Segments};

    let reasons = match details {
        RejectedControls { rejected } => describe_rejections(rejected),
        Errors { errors } => errors.join(", "),
        Segments { segments } => segments.join(", "),
        _ => return None,
    };
    (!reasons.is_empty()).then_some(reasons)
}

/// Each refused control with its reason.
fn describe_rejections(rejected: &[RejectedControlChange]) -> String {
    rejected
        .iter()
        .map(|change| format!("{} ({})", change.field_id, change.error))
        .collect::<Vec<_>>()
        .join(", ")
}

impl From<DomainError> for ToolError {
    fn from(error: DomainError) -> Self {
        match error {
            DomainError::NotFound { kind, id } => Self::InvalidParam {
                param: kind.to_string(),
                reason: format!("not found: {id}"),
            },
            DomainError::Validation {
                message,
                field,
                details,
            } => Self::InvalidParam {
                param: field.unwrap_or_else(|| "request".to_owned()),
                reason: match details.as_ref().and_then(validation_reasons) {
                    Some(reasons) => format!("{message}: {reasons}"),
                    None => message,
                },
            },
            DomainError::Malformed { message } => Self::InvalidParam {
                param: "request".to_owned(),
                reason: message,
            },
            error @ (DomainError::ControlBound { .. } | DomainError::IdempotencyKeyMismatch) => {
                Self::Conflict(error.to_string())
            }
            DomainError::Conflict { message, .. }
            | DomainError::Unauthorized { message }
            | DomainError::Forbidden { message, .. }
            | DomainError::UnsupportedMediaType { message }
            | DomainError::RateLimited { message, .. }
            | DomainError::ServiceUnavailable { message, .. } => Self::Conflict(message),
            DomainError::PayloadTooLarge { limit_bytes } => Self::InvalidParam {
                param: "payload".to_owned(),
                reason: limit_bytes.map_or_else(
                    || "exceeds the route's size limit".to_owned(),
                    |limit| format!("exceeds the {limit} byte limit"),
                ),
            },
            DomainError::PreconditionFailed {
                resource,
                expected,
                current,
                ..
            } => Self::Conflict(format!(
                "{resource} version mismatch: expected {expected}, current {current}"
            )),
            DomainError::DeviceUnavailable { device_id, reason } => {
                Self::Conflict(format!("device {device_id} unavailable: {reason}"))
            }
            DomainError::Internal(error) => {
                tracing::error!(chain = format!("{error:#}"), "domain internal error (mcp)");
                Self::Internal("internal error".to_owned())
            }
        }
    }
}

pub(super) async fn find_effect_metadata(
    state: &AppState,
    primary_name: &str,
    fallback_name: &str,
) -> Option<crate::domain::effect::ResolvedEffect> {
    state
        .domains
        .effects
        .all_for_mutation()
        .await
        .into_iter()
        .find(|metadata| {
            metadata.name.eq_ignore_ascii_case(primary_name)
                || metadata.name.eq_ignore_ascii_case(fallback_name)
        })
}

pub(super) async fn resolve_effect_selector(
    state: &AppState,
    parameter: &str,
    query: &str,
) -> Result<crate::domain::effect::ResolvedEffect, ToolError> {
    let candidates = state
        .domains
        .effects
        .all_for_mutation()
        .await
        .into_iter()
        .map(|metadata| {
            crate::mcp::selector::SelectorCandidate::named(
                metadata.id.to_string(),
                metadata.name.clone(),
                metadata,
            )
        })
        .collect();
    crate::mcp::selector::resolve(query, candidates)
        .map_err(|error| ToolError::selector(parameter, error))
}

/// Convert a 0.0–1.0 brightness float to a 0–100 percentage. The
/// output service owns the conversion; MCP re-exports it so the two
/// surfaces cannot drift.
pub(crate) use crate::domain::output::brightness_percent;

/// Compute theoretical render capacity, capped at the target tier rate.
///
/// The EWMA frame time measures render *work* only (excluding the sleep between
/// frames), so `1/avg_frame_time` gives theoretical throughput. The real delivery
/// rate is bounded by the FPS tier.
pub(crate) fn render_capacity_fps(stats: &hypercolor_core::engine::RenderLoopStats) -> f32 {
    let avg_secs = stats.avg_frame_time.as_secs_f32();
    if avg_secs <= 0.0 {
        return 0.0;
    }
    let throughput = 1.0 / avg_secs;
    #[expect(clippy::cast_precision_loss, clippy::as_conversions)]
    let target = stats.tier.fps() as f32;
    throughput.min(target)
}

#[cfg(test)]
mod tests {
    use super::ToolError;
    use crate::domain::{DomainError, DomainErrorDetails, ResourceKind};

    #[test]
    fn a_refusal_lists_what_has_to_change() {
        let refusal = |details| -> String {
            ToolError::from(DomainError::validation_details("refused", details)).to_string()
        };
        let errors = refusal(DomainErrorDetails::Errors {
            errors: vec!["opacity is above 1".to_owned(), "no source".to_owned()],
        });
        assert!(
            errors.ends_with("refused: opacity is above 1, no source"),
            "{errors}"
        );
        let segments = refusal(DomainErrorDetails::Segments {
            segments: vec!["ARGB 1".to_owned(), "ARGB 2".to_owned()],
        });
        assert!(segments.ends_with("refused: ARGB 1, ARGB 2"), "{segments}");
        let nothing = refusal(DomainErrorDetails::Errors { errors: Vec::new() });
        assert!(nothing.ends_with("refused"), "{nothing}");
    }

    #[test]
    fn domain_error_projection_keeps_mcp_codes_sane() {
        let not_found: ToolError = DomainError::NotFound {
            kind: ResourceKind::Effect,
            id: "fx".to_owned(),
        }
        .into();
        assert_eq!(not_found.error_code(), -32602);

        let conflict: ToolError = DomainError::conflict("busy").into();
        assert_eq!(conflict.error_code(), -32000);

        let precondition: ToolError = DomainError::PreconditionFailed {
            resource: ResourceKind::Scene,
            expected: 1,
            current: 2,
            expected_epoch: None,
            current_epoch: None,
        }
        .into();
        assert_eq!(precondition.error_code(), -32000);
    }
}
