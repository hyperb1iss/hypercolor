//! MCP (Model Context Protocol) HTTP server for Hypercolor.
//!
//! Exposes Hypercolor tools, resources, skills, and prompt templates over the
//! MCP Streamable HTTP transport using `rmcp`.

pub mod fuzzy;
pub mod prompts;
pub mod resources;
pub mod selector;
pub mod skills;
pub mod tools;

mod control_payload;
mod device_payload;
mod payload;
mod results;

use std::future::ready;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use hypercolor_types::config::McpConfig;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{
    ErrorData, ServerHandler,
    model::{
        Annotations, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        GetPromptRequestParams, GetPromptResponse, GetPromptResult, GetSkillRequestParams,
        GetSkillResult, Implementation, JsonObject, ListPromptsResult, ListResourceTemplatesResult,
        ListResourcesResult, ListSkillsResult, ListToolsResult, PaginatedRequestParams, Prompt,
        PromptArgument, PromptMessage, ReadResourceRequestParams, ReadResourceResponse,
        ReadResourceResult, Resource, ResourceContents, Role, ServerCapabilities, ServerConfig,
        Tool, ToolAnnotations,
    },
    service::{RequestContext, RoleServer},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::app_state::AppState;

/// Build the MCP HTTP router mounted at the configured base path.
#[allow(
    clippy::needless_pass_by_value,
    reason = "the router takes shared ownership of app state through cloned Arcs"
)]
pub fn build_router(state: Arc<AppState>, config: &McpConfig) -> Router<Arc<AppState>> {
    let path = normalize_base_path(&config.base_path);
    let service_state = Arc::clone(&state);
    let mount_path = path.clone();
    let service: StreamableHttpService<HypercolorMcpServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || {
                Ok(HypercolorMcpServer::new(
                    Arc::clone(&service_state),
                    mount_path.clone(),
                ))
            },
            Arc::default(),
            http_config(config),
        );

    Router::new().nest_service(&path, service)
}

fn http_config(config: &McpConfig) -> StreamableHttpServerConfig {
    // `StreamableHttpServerConfig` is #[non_exhaustive]; mutate a default
    // instead of using a struct expression.
    let mut http = StreamableHttpServerConfig::default();
    http.sse_keep_alive =
        (config.sse_keep_alive_secs > 0).then_some(Duration::from_secs(config.sse_keep_alive_secs));
    // rmcp 3 serves the 2026-07-28 protocol statelessly regardless; the
    // flag now only governs sessions for clients on older protocol versions.
    http.legacy_session_mode = config.stateful_mode;
    http.json_response = config.json_response;
    http.cancellation_token = CancellationToken::new();
    // rmcp's own list knows only loopback names, so it refuses an agent on
    // another computer even with a key. `enforce_security` checks the host
    // of every request that carries no credential, against the names this
    // daemon really has.
    http.allowed_hosts.clear();
    http
}

pub(crate) fn normalize_base_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/mcp".to_owned();
    }

    let normalized = if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    };

    if normalized.len() > 1 {
        normalized.trim_end_matches('/').to_owned()
    } else {
        normalized
    }
}

#[derive(Clone)]
struct HypercolorMcpServer {
    state: Arc<AppState>,
    /// Where the transport is mounted, reported as the audit path.
    mount_path: String,
    tools: Vec<tools::ToolDefinition>,
    resources: Vec<resources::ResourceDefinition>,
    prompts: Vec<prompts::PromptDefinition>,
}

impl HypercolorMcpServer {
    fn new(state: Arc<AppState>, mount_path: String) -> Self {
        Self {
            state,
            mount_path,
            tools: tools::build_tool_definitions(),
            resources: resources::build_resource_definitions(),
            prompts: prompts::build_prompt_definitions(),
        }
    }

    fn mutates(&self, tool: &str) -> bool {
        self.tools
            .iter()
            .any(|definition| definition.name == tool && !definition.read_only)
    }

    /// Start auditing a tool call that can change state. The HTTP layer
    /// skips the MCP mount because reads and writes share its POST.
    fn tool_call_audit(
        &self,
        tool: &str,
        context: &RequestContext<RoleServer>,
    ) -> crate::audit_log::AuditGuard {
        let peer = context
            .extensions
            .get::<axum::http::request::Parts>()
            .map_or_else(
                || crate::api::access_log::peer_identity(None, &axum::http::HeaderMap::new()),
                |parts| {
                    crate::api::access_log::peer_identity(
                        parts
                            .extensions
                            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
                            .map(|axum::extract::ConnectInfo(address)| *address),
                        &parts.headers,
                    )
                },
            );
        crate::audit_log::AuditGuard::new(
            self.state.audit_log.clone(),
            hypercolor_types::api::system::AuditTransport::Mcp,
            crate::audit_log::RequestLine {
                method: "tools/call",
                path: &self.mount_path,
                tool: Some(tool),
                peer: &peer,
            },
        )
    }
}

impl ServerHandler for HypercolorMcpServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_prompts()
            .enable_skills()
            .build();

        ServerConfig::new(capabilities)
            .with_server_info(
                Implementation::new("hypercolor", self.state.server_identity.version.clone())
                    .with_title("Hypercolor RGB Lighting Controller")
                    .with_description(
                        "AI-powered RGB lighting control for Linux with effects, devices, layouts, scenes, and diagnostics.",
                    )
                    .with_website_url("https://github.com/hyperb1iss/hypercolor"),
            )
            .with_instructions(
                "You are controlling Hypercolor, an RGB lighting system. Read the hypercolor-control skill (skill://hypercolor-control/SKILL.md) before changing lights and effect-livecoding (skill://effect-livecoding/SKILL.md) before writing an effect. Start with get_status or the hypercolor://state resource before making changes. Use list_effects to discover the effect catalog before applying visuals. The rig may be split into several zones, each with its own effect, brightness, and power; get_status and the hypercolor://zones resource list them by name. set_effect, set_color, set_brightness, and set_output_power take an optional zone, its ID or its exact name in any case (a part of a name is refused, and automations should store the ID): omitted, content goes to the primary zone and brightness and power apply to the whole rig. Zones stay the same under every scene; activate_scene changes the zones a scene covers, or only the ones named in zones, and leaves the rest alone. Use inspect_zone for members, layer IDs, released devices and delivery samples. Use set_zone_control only for an explicit release or reclaim of network controllers for this daemon run. A named zone preserves global pause. An unscoped effect or color can resume every enabled zone. Preview a multi-zone look with compose_scene, save it with preview=false and the returned revision and run_epoch, then use activate_scene. Use snapshot_scene for the existing look and deactivate_scene by ID to release just that scene. For livecoding, install_effect under a new name and compose_scene with mutation_mode=live and the effect ID on the target zone. This keeps scoped overlays and avoids activating an empty scene. Check get_status before tuning. Pass the latest private cleanup_token and edits to install_effect for a hot reload. Read get_effect_console from console_after. Use capture_canvas with zone for the image and capture_leds for queued RGB values. Neither proves a lamp changed. To discard an experiment deactivate it, then call cleanup with each token, scene first. Prefer structured tool arguments and resource reads over guessing current state.",
            )
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        ready(Ok(ListToolsResult::with_all_items(
            self.tools.iter().map(tool_to_mcp).collect(),
        )))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools
            .iter()
            .find(|tool| tool.name == name)
            .map(tool_to_mcp)
    }

    #[allow(
        clippy::manual_async_fn,
        reason = "the rmcp trait requires returning an opaque future from the handler"
    )]
    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + Send + '_ {
        async move {
            let tool = request.name.to_string();
            let arguments = Value::Object(request.arguments.unwrap_or_default());
            let execute = tools::execute_tool_response_with_state(&tool, &arguments, &self.state);
            let result = if self.mutates(&tool) {
                let audit = self.tool_call_audit(&tool, &context);
                let result = audit.run(execute).await;
                audit.finish(result.as_ref().map_or_else(tool_error_status, |_| 200));
                result
            } else {
                execute.await
            };
            match result {
                Ok(response) => {
                    let mut result = CallToolResult::structured(response.payload);
                    result.content.extend(
                        response
                            .images
                            .into_iter()
                            .map(|image| ContentBlock::image(image.data, image.mime_type)),
                    );
                    Ok(result.into())
                }
                Err(error) => {
                    Ok(CallToolResult::structured_error(tool_error_payload(&error)).into())
                }
            }
        }
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourcesResult, ErrorData>> + Send + '_ {
        ready(Ok(ListResourcesResult::with_all_items(
            self.resources
                .iter()
                .map(resource_to_mcp)
                .chain(skills::skill_resources())
                .collect(),
        )))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourceTemplatesResult, ErrorData>> + Send + '_ {
        ready(Ok(ListResourceTemplatesResult::with_all_items(Vec::new())))
    }

    #[allow(
        clippy::manual_async_fn,
        reason = "the rmcp trait requires returning an opaque future from the handler"
    )]
    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ReadResourceResponse, ErrorData>> + Send + '_ {
        async move {
            let uri = request.uri;
            if let Some(file) = skills::read_skill_file(&uri) {
                return Ok(file.into());
            }
            let Some(definition) = self.resources.iter().find(|resource| resource.uri == uri)
            else {
                return Err(ErrorData::resource_not_found(
                    "Resource not found",
                    Some(json!({ "uri": uri })),
                ));
            };

            let Some(payload) = resources::read_resource_with_state(&uri, &self.state).await else {
                return Err(ErrorData::resource_not_found(
                    "Resource not found",
                    Some(json!({ "uri": uri })),
                ));
            };

            let text = serde_json::to_string(&payload).map_err(|error| {
                ErrorData::internal_error(
                    "Failed to serialize resource payload",
                    Some(json!({
                        "uri": uri,
                        "reason": error.to_string()
                    })),
                )
            })?;

            Ok(ReadResourceResult::new(vec![
                ResourceContents::text(text, uri).with_mime_type(definition.mime_type.clone()),
            ])
            .into())
        }
    }

    fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListSkillsResult, ErrorData>> + Send + '_ {
        ready(Ok(skills::list_skills()))
    }

    fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetSkillResult, ErrorData>> + Send + '_ {
        ready(skills::get_skill(&request.uri))
    }

    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, ErrorData>> + Send + '_ {
        ready(Ok(ListPromptsResult::with_all_items(
            self.prompts.iter().map(prompt_to_mcp).collect(),
        )))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetPromptResponse, ErrorData>> + Send + '_ {
        ready(build_prompt_result(request).map(GetPromptResponse::from))
    }
}

/// The HTTP status an audit entry reports for a failed tool call.
const fn tool_error_status(error: &tools::ToolError) -> u16 {
    match error {
        tools::ToolError::NotFound(_) => 404,
        tools::ToolError::MissingParam(_)
        | tools::ToolError::InvalidParam { .. }
        | tools::ToolError::InvalidSelector { .. }
        | tools::ToolError::ZoneSelector { .. } => 400,
        tools::ToolError::Conflict(_) => 409,
        tools::ToolError::Internal(_) => 500,
    }
}

fn tool_error_payload(error: &tools::ToolError) -> Value {
    let mut payload = serde_json::Map::from_iter([
        ("code".to_owned(), json!(error.error_code())),
        ("message".to_owned(), json!(error.to_string())),
    ]);
    if let Some(details) = error.details() {
        payload.insert("details".to_owned(), details);
    }
    Value::Object(payload)
}

fn tool_to_mcp(tool: &tools::ToolDefinition) -> Tool {
    Tool::new_with_raw(
        tool.name.clone(),
        Some(tool.description.clone().into()),
        Arc::new(schema_object(&tool.input_schema)),
    )
    .with_title(tool.title.clone())
    .with_raw_output_schema(Arc::new(schema_object(&tool.output_schema)))
    .with_annotations(
        ToolAnnotations::new()
            .read_only(tool.read_only)
            .destructive(tool.destructive)
            .idempotent(tool.idempotent)
            .open_world(false),
    )
}

fn resource_to_mcp(resource: &resources::ResourceDefinition) -> Resource {
    let mut mcp_resource = Resource::new(resource.uri.clone(), resource.name.clone())
        .with_title(resource.name.clone())
        .with_description(resource.description.clone())
        .with_mime_type(resource.mime_type.clone());
    mcp_resource.annotations = Some(
        Annotations::default()
            .with_audience(vec![Role::Assistant])
            .with_priority(resource.priority),
    );
    mcp_resource
}

fn prompt_to_mcp(prompt: &prompts::PromptDefinition) -> Prompt {
    let arguments = prompt
        .arguments
        .iter()
        .map(|argument| {
            let mut prompt_argument = PromptArgument::new(argument.name.clone())
                .with_description(argument.description.clone());
            if argument.required {
                prompt_argument = prompt_argument.with_required(true);
            }
            prompt_argument
        })
        .collect::<Vec<_>>();

    Prompt::new(
        prompt.name.clone(),
        Some(prompt.description.clone()),
        Some(arguments),
    )
    .with_title(prompt.title.clone())
}

fn build_prompt_result(request: GetPromptRequestParams) -> Result<GetPromptResult, ErrorData> {
    let name = request.name;
    let arguments = Value::Object(request.arguments.unwrap_or_default());

    let payload = prompts::get_prompt_messages(&name, &arguments).ok_or_else(|| {
        ErrorData::invalid_params("Prompt not found", Some(json!({ "name": name })))
    })?;

    let description = payload
        .get("description")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let messages = payload
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ErrorData::internal_error(
                "Prompt payload missing messages array",
                Some(json!({ "name": name })),
            )
        })?
        .iter()
        .map(prompt_message_from_value)
        .collect::<Result<Vec<_>, _>>()?;

    let mut result = GetPromptResult::new(messages);
    if let Some(description) = description {
        result = result.with_description(description);
    }
    Ok(result)
}

fn prompt_message_from_value(value: &Value) -> Result<PromptMessage, ErrorData> {
    let Some(message) = value.as_object() else {
        return Err(ErrorData::internal_error(
            "Prompt message was not an object",
            Some(json!({ "message": value })),
        ));
    };

    let role = match message.get("role").and_then(Value::as_str) {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        Some(other) => {
            return Err(ErrorData::internal_error(
                "Prompt message used an unsupported role",
                Some(json!({ "role": other })),
            ));
        }
        None => {
            return Err(ErrorData::internal_error(
                "Prompt message missing role",
                Some(json!({ "message": value })),
            ));
        }
    };

    let Some(content) = message.get("content").and_then(Value::as_object) else {
        return Err(ErrorData::internal_error(
            "Prompt message missing content object",
            Some(json!({ "message": value })),
        ));
    };

    match content.get("type").and_then(Value::as_str) {
        Some("text") => {
            let Some(text) = content.get("text").and_then(Value::as_str) else {
                return Err(ErrorData::internal_error(
                    "Prompt text content missing text field",
                    Some(json!({ "message": value })),
                ));
            };
            Ok(PromptMessage::new_text(role, text))
        }
        Some("resource") => {
            let Some(resource) = content.get("resource").and_then(Value::as_object) else {
                return Err(ErrorData::internal_error(
                    "Prompt resource content missing resource object",
                    Some(json!({ "message": value })),
                ));
            };
            let Some(uri) = resource.get("uri").and_then(Value::as_str) else {
                return Err(ErrorData::internal_error(
                    "Prompt resource content missing uri",
                    Some(json!({ "message": value })),
                ));
            };

            let mut link = Resource::new(uri.to_owned(), uri.to_owned()).with_title(uri);
            if let Some(mime_type) = resource.get("mimeType").and_then(Value::as_str) {
                link = link.with_mime_type(mime_type);
            }

            Ok(PromptMessage::new(role, ContentBlock::resource_link(link)))
        }
        Some(other) => Err(ErrorData::internal_error(
            "Prompt message used an unsupported content type",
            Some(json!({ "type": other })),
        )),
        None => Err(ErrorData::internal_error(
            "Prompt message content missing type",
            Some(json!({ "message": value })),
        )),
    }
}

fn schema_object(value: &Value) -> JsonObject {
    match value.as_object() {
        Some(object) => object.clone(),
        None => JsonObject::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_base_path;

    #[test]
    fn normalize_base_path_uses_default_for_empty_values() {
        assert_eq!(normalize_base_path(""), "/mcp");
        assert_eq!(normalize_base_path("   "), "/mcp");
        assert_eq!(normalize_base_path("/"), "/mcp");
    }

    #[test]
    fn normalize_base_path_adds_leading_slash_and_trims_trailing_slash() {
        assert_eq!(normalize_base_path("mcp"), "/mcp");
        assert_eq!(normalize_base_path("/mcp/"), "/mcp");
        assert_eq!(normalize_base_path("/nested/mcp///"), "/nested/mcp");
    }
}
