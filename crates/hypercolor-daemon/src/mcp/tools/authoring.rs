//! Effect authoring tools: `install_effect` and `get_effect_console`.
//!
//! With `capture_canvas`, these close the livecoding loop over MCP alone:
//! install a page, read what it printed, look at what it drew, repeat.

use serde_json::{Value, json};
use strum::VariantNames;

use super::{ToolDefinition, ToolError, output_schema, serialize_result};
use crate::api::effects::{EffectInstallError, MAX_EFFECT_UPLOAD_BYTES, install_html_effect};
use crate::app_state::AppState;
use crate::domain::effect::console::{
    ConsoleRead, DEFAULT_CONSOLE_LIMIT, MAX_CONSOLE_LIMIT, console_cursor, read_console,
};
use crate::domain::effect::guest::EffectAuthor;
use crate::mcp::results::InstalledEffectResult;
use crate::resource_summary::effect_network_access;
use hypercolor_core::effect::console::EffectConsoleJournal;
use hypercolor_types::api::effects::{EffectConsoleLevel, EffectConsoleResponse};

/// Each edit searches the whole page, so a request cannot ask for an
/// unlimited number of them.
const MAX_EFFECT_EDITS: usize = 64;

pub(super) fn build_install_effect() -> ToolDefinition {
    ToolDefinition {
        name: "install_effect".into(),
        title: "Install HTML Effect".into(),
        description: "Install an HTML page. For edits, use the latest private cleanup_token with ordered edits or replacement html. The page needs a <title>, a <canvas id=\"exCanvas\"> sized to the window (the engine canvas is 640x480 by default and configurable), and an inline <script>. Controls are <meta property=...> tags; the runtime exposes each as a global it reassigns on every patch, so read it every frame. Pages have no network access, so keep everything inline. A page that shows live data names its sites with <meta network-access=\"api.weather.gov\">; the result then has network.allowed false until the owner allows it in the app, which you cannot do for them. An agent from outside the owner's network cannot install a page that asks for sites or reads keys, the screen or what is playing. Validation problems come back as an invalid-parameter error that lists each one. Reusing a file_name replaces that effect in place and keeps its id, so a layer already running it reloads with the new code on its own. For a preview, use compose_scene with mutation_mode=live and this effect ID before activation. Then read get_effect_console with after=console_after for errors the new page threw, and capture_canvas to see what it draws.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "html": {
                    "type": "string",
                    "description": "Complete HTML document for the effect",
                    "minLength": 1,
                    "maxLength": MAX_EFFECT_UPLOAD_BYTES
                },
                "cleanup_token": {
                    "type": "string", "format": "uuid",
                    "description": "Private token from your last install. Targets the same page and preserves cleanup rights. Keep the new token returned after each edit."
                },
                "edits": {
                    "type":"array", "minItems":1, "maxItems":MAX_EFFECT_EDITS,
                    "description": "Instead of html, supply cleanup_token and ordered replacements. Each old string must occur exactly once.",
                    "items": {
                        "type": "object", "additionalProperties": false,
                        "properties": {
                            "old": {"type":"string","minLength":1},
                            "new": {"type":"string"}
                        },
                        "required":["old","new"]
                    }
                },
                "file_name": {
                    "type": "string",
                    "description": "Installed file name such as ember.html. Defaults to a slug of the page title. Reuse it to update the same effect in place.",
                    "minLength": 1,
                    "maxLength": 128
                }
            },
            "if": {"required":["edits"]},
            "then": {"required":["cleanup_token"], "not":{"required":["html"]}},
            "else": {"required":["html"]},
            "dependentSchemas": {"cleanup_token": {"not":{"required":["file_name"]}}},
            "additionalProperties": false
        }),
        output_schema: output_schema::<InstalledEffectResult>(),
        read_only: false,
        destructive: true,
        // Each install restarts the running page and returns a new console
        // cursor, so repeating one is not a no-op.
        idempotent: false,
    }
}

pub(super) fn build_get_effect_console() -> ToolDefinition {
    ToolDefinition {
        name: "get_effect_console".into(),
        title: "Read Effect Console".into(),
        description: "Read what HTML effect pages printed: console.log output, warnings, and uncaught script errors, oldest first. Locations point at the effect's own source file and line. Pass a previous next_seq (or install_effect's console_after) as after to read only newer output, and level=warn to skip routine logging. An agent from outside the owner's network sees only what pages from such agents printed.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "after": {
                    "type": "integer",
                    "description": "Return only messages recorded after this cursor; 0 reads everything retained",
                    "default": 0,
                    "minimum": 0
                },
                "limit": {
                    "type": "integer",
                    "description": "Most messages to return",
                    "default": DEFAULT_CONSOLE_LIMIT,
                    "minimum": 1,
                    "maximum": MAX_CONSOLE_LIMIT
                },
                "effect": {
                    "type": "string",
                    "description": "Effect id or name to narrow to"
                },
                "level": {
                    "type": "string",
                    "enum": EffectConsoleLevel::VARIANTS,
                    "description": "Lowest severity to include",
                    "default": "debug"
                }
            },
            "additionalProperties": false
        }),
        output_schema: output_schema::<EffectConsoleResponse>(),
        read_only: true,
        destructive: false,
        idempotent: true,
    }
}

fn apply_edits(mut html: String, edits: &[Value]) -> Result<String, ToolError> {
    for (index, edit) in edits.iter().enumerate() {
        let old = edit["old"]
            .as_str()
            .ok_or_else(|| ToolError::MissingParam("old".into()))?;
        let new = edit["new"]
            .as_str()
            .ok_or_else(|| ToolError::MissingParam("new".into()))?;
        let range = html
            .find(old)
            .filter(|first| Some(*first) == html.rfind(old))
            .ok_or_else(|| ToolError::InvalidParam {
                param: format!("edits.{index}.old"),
                reason: "Expected exactly one match".into(),
            })?;
        if html.len() - old.len() + new.len() > MAX_EFFECT_UPLOAD_BYTES {
            return Err(ToolError::InvalidParam {
                param: format!("edits.{index}.new"),
                reason: format!("exceeds the {MAX_EFFECT_UPLOAD_BYTES} byte limit"),
            });
        }
        html.replace_range(range..range + old.len(), new);
    }
    Ok(html)
}

pub(super) async fn handle_install_effect_with_state(
    author: EffectAuthor,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let receipt = if let Some(token) = params["cleanup_token"].as_str() {
        let key = super::experiments::parse_token(token)?;
        Some(state.domains.effects.page_receipt(author, key).await?)
    } else {
        None
    };
    let expected = receipt.as_ref();
    let edited;
    let html = if let Some(edits) = params["edits"].as_array() {
        let page = expected.ok_or_else(|| ToolError::MissingParam("cleanup_token".into()))?;
        edited = apply_edits(page.read()?, edits)?;
        edited.as_str()
    } else {
        params["html"]
            .as_str()
            .ok_or_else(|| ToolError::MissingParam("html".into()))?
    };
    let file_name = expected
        .and_then(|page| page.path.file_name()?.to_str())
        .or_else(|| params["file_name"].as_str());

    // Taken before the page loads, so the cursor covers everything the new
    // page prints from its first line on.
    let console_after = console_cursor(EffectConsoleJournal::global());
    let installed = install_html_effect(state, Some(author), file_name, html, expected)
        .await
        .map_err(|error| match error {
            EffectInstallError::Invalid(problems) => ToolError::InvalidParam {
                param: "html".into(),
                reason: format!("effect failed validation: {}", problems.join("; ")),
            },
            EffectInstallError::TooLarge => ToolError::InvalidParam {
                param: "html".into(),
                reason: format!("exceeds the {MAX_EFFECT_UPLOAD_BYTES} byte limit"),
            },
            EffectInstallError::Domain(error) => error.into(),
        })?;

    let path = match author {
        EffectAuthor::Owner => installed.source_path.display().to_string(),
        // The full path names the account on this computer.
        EffectAuthor::Guest => installed
            .source_path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
    };

    serialize_result(InstalledEffectResult {
        cleanup_token: installed.cleanup_token.map(|key| key.to_string()),
        id: installed.metadata.id.to_string(),
        network: effect_network_access(&installed.metadata),
        name: installed.metadata.name,
        path,
        controls: installed.metadata.controls.len(),
        presets: installed.metadata.presets.len(),
        replaced_existing: installed.replaced_existing,
        console_after,
    })
}

pub(super) async fn handle_get_effect_console_with_state(
    author: EffectAuthor,
    params: &Value,
    state: &AppState,
) -> Result<Value, ToolError> {
    let level = match params.get("level").and_then(Value::as_str) {
        None => EffectConsoleLevel::default(),
        Some(raw) => raw.parse().map_err(|_| ToolError::InvalidParam {
            param: "level".into(),
            reason: format!("unknown level '{raw}'"),
        })?,
    };
    let read = ConsoleRead {
        after: params.get("after").and_then(Value::as_u64).unwrap_or(0),
        limit: params
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_CONSOLE_LIMIT, |limit| {
                usize::try_from(limit).unwrap_or(usize::MAX)
            }),
        effect: params
            .get("effect")
            .and_then(Value::as_str)
            .map(str::to_owned),
        level,
        guest_pages_in: (author == EffectAuthor::Guest).then(|| state.data_dir.clone()),
    };
    serialize_result(
        read_console(&state.domains.effects, EffectConsoleJournal::global(), read).await?,
    )
}
