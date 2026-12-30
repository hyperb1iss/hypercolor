//! Effect endpoints — `/api/v1/effects/*`.

use std::collections::{HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use tracing::{info, warn};

use hypercolor_core::effect::console::EffectConsoleJournal;
use hypercolor_core::effect::{
    HtmlControlKind, ParsedHtmlEffectMetadata, is_page_control_name, parse_html_effect_metadata,
};
use hypercolor_types::api::scene::{
    ApplyEffectRequest as SceneApplyEffectRequest, ApplyEffectResponse as SceneApplyEffectResponse,
    TransitionType,
};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{EffectCategory, EffectMetadata};
use hypercolor_types::library::PresetId;

use crate::api::envelope;
use crate::app_state::AppState;
use crate::domain;
// One definition of the source spelling, shared with the `source`
// catalog filter: a second one here would let a listing narrow on values
// the payload never reports.
use crate::api::extract::{ApiJson, ApiMultipart, ApiPath, ApiQuery, ApiRequestExtension};
use crate::api::security::RequestAuthContext;
use crate::domain::effect::RequestedTransition;
use crate::domain::effect::guest::{EffectAuthor, guest_effects_dir, guest_refusals};
use crate::domain::{DomainError, MutationContext, ResourceKind};
use crate::resource_summary::{
    EffectListIncludes, effect_cover_image_url, effect_network_access, effect_summary,
    is_runnable_source,
};

// ── Request / Response Types ─────────────────────────────────────────────

/// Largest HTML effect the install routes accept.
pub(crate) const MAX_EFFECT_UPLOAD_BYTES: usize = 1024 * 1024;
/// A cover URL names its image, so a matching `v` may be cached for good.
const COVER_CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// An unversioned or outdated request must revalidate against the `ETag`.
const COVER_CACHE_REVALIDATE: &str = "no-cache";
// Wire contracts live in hypercolor-types::api::effects — shared with the
// web UI and the TUI.
pub use hypercolor_types::api::effects::{
    EffectCapabilitySet, EffectConsoleEntry, EffectConsoleLevel, EffectConsoleResponse,
    EffectDetailResponse, EffectListResponse, EffectNetworkAccess, EffectPresetListResponse,
    EffectPresetOrigin, EffectPresetSummary, EffectSourceKind, EffectSummary,
    InstalledEffectResponse, RescanResponse, SetEffectNetworkAccessRequest,
    SetWebViewportHomeAddressRequest, WebViewportHomeAddresses,
};

struct ResolvedEffectPreset {
    id: PresetId,
    controls: HashMap<String, ControlValue>,
}

// ── Handlers ─────────────────────────────────────────────────────────────

/// Query string for `GET /api/v1/effects`.
///
/// Every field narrows the catalog; omitted fields do not. `include` is
/// a comma-separated list of expansions (`controls`, `presets`) that add
/// optional fields to each summary.
///
/// Parameters this type does not name stay ignored.
#[derive(Debug, Clone, Default, serde::Deserialize, utoipa::IntoParams)]
pub struct EffectListQuery {
    /// Exact effect category.
    #[serde(default)]
    pub category: Option<EffectCategory>,
    /// Declared audio reactivity.
    #[serde(default)]
    pub audio_reactive: Option<bool>,
    /// Declared screen reactivity.
    #[serde(default)]
    pub screen_reactive: Option<bool>,
    /// Declared input reactivity.
    #[serde(default)]
    pub input_reactive: Option<bool>,
    /// Rendering implementation.
    #[serde(default)]
    pub source: Option<EffectSourceKind>,
    /// Case-insensitive substring over name, description, author, tags.
    #[serde(default)]
    pub q: Option<String>,
    /// Comma-separated expansions: `controls`, `presets`.
    #[serde(default)]
    pub include: Option<String>,
}

/// `GET /api/v1/effects` — the effect catalog, narrowed server-side.
pub async fn list_effects(
    State(state): State<Arc<AppState>>,
    ApiQuery(query): ApiQuery<EffectListQuery>,
) -> Response {
    let includes = match EffectListIncludes::parse(query.include.as_deref()) {
        Ok(includes) => includes,
        Err(error) => return error.into_response(),
    };
    let catalog_query =
        match domain::effect::EffectCatalogQuery::parse(None, None, query.q.as_deref()) {
            Ok(parsed) => domain::effect::EffectCatalogQuery {
                category: query.category,
                audio_reactive: query.audio_reactive,
                screen_reactive: query.screen_reactive,
                input_reactive: query.input_reactive,
                source: query.source.map(|source| source.as_str().to_owned()),
                ..parsed
            },
            Err(error) => return error.into_response(),
        };

    let catalog = domain::effect::list_catalog(&state.domains.effects, &catalog_query).await;
    // Naming covers may read cover files after a change; keep it off the
    // async workers.
    let items: Vec<EffectSummary> = match tokio::task::spawn_blocking(move || {
        catalog
            .iter()
            .map(|meta| effect_summary(meta, includes))
            .collect()
    })
    .await
    {
        Ok(items) => items,
        Err(_) => {
            return DomainError::service_unavailable(
                "The effect catalog is unavailable; try again",
            )
            .into_response();
        }
    };

    let total = items.len();
    envelope::ok(EffectListResponse {
        items,
        total: u64::try_from(total).expect("effect count fits in u64"),
        page: None,
    })
}

/// `GET /api/v1/effects/{id}` — Get a single effect's metadata.
pub async fn get_effect(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> Response {
    let Some(meta) = state.domains.effects.resolve_metadata(&id).await else {
        return DomainError::not_found(ResourceKind::Effect, &id).into_response();
    };

    let probe = meta.clone();
    let cover_image_url = tokio::task::spawn_blocking(move || effect_cover_image_url(&probe))
        .await
        .unwrap_or(None);

    let network = effect_network_access(&meta);
    envelope::ok(EffectDetailResponse {
        network,
        id: meta.id.to_string(),
        name: meta.name,
        description: meta.description,
        author: meta.author,
        category: meta.category,
        source: EffectSourceKind::from(&meta.source),
        runnable: is_runnable_source(&meta.source),
        tags: meta.tags,
        version: meta.version,
        audio_reactive: meta.audio_reactive,
        controls: meta.controls,
        presets: meta.presets,
        cover_image_url,
    })
}

/// `PUT /api/v1/effects/{id}/network-access` saves the owner's answer to an
/// effect that asks for network access.
///
/// Letting an effect out is the owner's decision alone, so it takes the
/// credential screen capture does. An effect, an agent, or a page in a
/// browser on this network cannot answer for them.
pub async fn set_effect_network_access(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    ApiRequestExtension(auth_context): ApiRequestExtension<RequestAuthContext>,
    ApiJson(answer): ApiJson<SetEffectNetworkAccessRequest>,
) -> Response {
    if !auth_context.can_protected_control() {
        return DomainError::forbidden(
            "Allowing an effect onto the network requires a control credential",
        )
        .into_response();
    }
    match state.domains.effects.set_network_access(&id, &answer).await {
        Ok(metadata) => envelope::ok(effect_network_access(&metadata).unwrap_or_default()),
        Err(error) => error.into_response(),
    }
}

/// Which viewport to answer about.
#[derive(Debug, Clone, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct WebViewportHomeAddressesQuery {
    /// The URL of one web viewport. The part up to the port is enough.
    pub url: Option<String>,
}

/// `GET /api/v1/web-viewport/home-addresses` lists the addresses at home
/// that web viewports may show.
pub async fn get_web_viewport_home_addresses(
    State(state): State<Arc<AppState>>,
    ApiQuery(query): ApiQuery<WebViewportHomeAddressesQuery>,
) -> Response {
    envelope::ok(
        state
            .domains
            .effects
            .web_viewport_home_addresses(query.url.as_deref()),
    )
}

/// `PUT /api/v1/web-viewport/home-addresses` saves the owner's answer about
/// one address at home.
///
/// Any page at that address can then be shown on the lights, so this takes
/// the credential that lets an effect onto the network.
pub async fn set_web_viewport_home_address(
    State(state): State<Arc<AppState>>,
    ApiRequestExtension(auth_context): ApiRequestExtension<RequestAuthContext>,
    ApiJson(answer): ApiJson<SetWebViewportHomeAddressRequest>,
) -> Response {
    if !auth_context.can_protected_control() {
        return DomainError::forbidden(
            "Allowing a web viewport to show an address at home requires a control credential",
        )
        .into_response();
    }
    match state
        .domains
        .effects
        .set_web_viewport_home_address(answer)
        .await
    {
        Ok(addresses) => envelope::ok(addresses),
        Err(error) => error.into_response(),
    }
}

/// `GET /api/v1/effects/{id}/presets` lists bundled and saved presets.
pub async fn list_effect_presets(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> Response {
    let Some(metadata) = state.domains.effects.resolve_metadata(&id).await else {
        return DomainError::not_found(ResourceKind::Effect, &id).into_response();
    };
    let items = effect_preset_stack(state.as_ref(), &metadata).await;
    let total = items.len();

    envelope::ok(EffectPresetListResponse {
        items,
        total: u64::try_from(total).expect("effect preset count fits in u64"),
        page: None,
    })
}

/// `POST /api/v1/effects/{id}/presets/{preset}/apply` applies one preset.
pub async fn apply_effect_preset(
    State(state): State<Arc<AppState>>,
    ApiPath((id, preset_id)): ApiPath<(String, String)>,
    headers: HeaderMap,
    body: Option<ApiJson<SceneApplyEffectRequest>>,
) -> Response {
    let Ok(preset) = preset_id.parse::<PresetId>() else {
        return DomainError::not_found(ResourceKind::Preset, &preset_id).into_response();
    };
    let mut request = body.map(|ApiJson(body)| body).unwrap_or_default();
    request.preset_id = Some(preset);

    start_effect(&state, id, &headers, request, MissingPreset::Refuse).await
}

/// What becomes of a request that names a preset nobody has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MissingPreset {
    /// The preset is what was asked for.
    Refuse,
    /// The request carries its own values, and the preset only says where
    /// they came from. A client remembers both and learns of a deleted
    /// preset no other way, so it would never start this effect again.
    Forget,
}

/// `POST /api/v1/effects/{id}/apply` — Start rendering an effect.
pub async fn apply_effect(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
    body: Option<ApiJson<SceneApplyEffectRequest>>,
) -> Response {
    let request = body.map(|ApiJson(body)| body).unwrap_or_default();
    let carries_values = request
        .controls
        .as_ref()
        .is_some_and(|controls| !controls.is_empty());
    let missing_preset = if carries_values {
        MissingPreset::Forget
    } else {
        MissingPreset::Refuse
    };
    start_effect(&state, id, &headers, request, missing_preset).await
}

async fn start_effect(
    state: &Arc<AppState>,
    id: String,
    headers: &HeaderMap,
    request: SceneApplyEffectRequest,
    missing_preset: MissingPreset,
) -> Response {
    let transition = match request.transition.unwrap_or_default() {
        TransitionType::Cut => RequestedTransition::cut(),
    };
    let fence = match crate::api::scene::parse_if_match(headers) {
        Ok(fence) => fence,
        Err(error) => return error.into_response(),
    };

    // Validate before the scene commit or output wake so a refusal leaves
    // the rig unchanged.
    let Some(metadata) = state.domains.effects.resolve_for_mutation(&id).await else {
        return DomainError::not_found(ResourceKind::Effect, &id).into_response();
    };

    info!(
        requested = %id,
        effect_id = %metadata.id,
        effect = %metadata.name,
        source = EffectSourceKind::from(&metadata.source).as_str(),
        "Applying effect via API"
    );
    if metadata.category == EffectCategory::Display {
        return DomainError::validation(format!(
            "Effect '{}' is a display face and must be assigned to a display device, not applied to the LED pipeline",
            metadata.name
        ))
        .into_response();
    }

    let resolved_preset = match request.preset_id.as_ref() {
        None => None,
        Some(preset_ref) => {
            let preset_ref = preset_ref.to_string();
            let preset = resolve_effect_preset(state.as_ref(), &metadata, &preset_ref).await;
            if preset.is_none() {
                if let Some(saved) =
                    state
                        .library_store()
                        .list_presets()
                        .await
                        .into_iter()
                        .find(|saved| {
                            saved.id.to_string() == preset_ref
                                || saved.name.eq_ignore_ascii_case(&preset_ref)
                        })
                {
                    return DomainError::validation(format!(
                        "Preset '{}' targets effect '{}', not '{}'",
                        saved.name, saved.effect_id, metadata.id
                    ))
                    .into_response();
                }
                if missing_preset == MissingPreset::Refuse {
                    return DomainError::not_found(ResourceKind::Preset, &preset_ref)
                        .into_response();
                }
            }
            preset
        }
    };

    // Explicit controls win; otherwise the preset seeds the layer.
    let requested_controls = request.controls.unwrap_or_default();
    let controls = if requested_controls.is_empty()
        && let Some(preset) = resolved_preset.as_ref()
    {
        preset.controls.clone()
    } else {
        requested_controls.into_iter().collect()
    };
    let control_count = controls.len();

    // Commit before waking output. A wake failure rides in the 200 because
    // the scene mutation is already real.
    let applied = match domain::effect::apply_effect(
        &state.domains.effects,
        domain::effect::ApplyEffect {
            effect: metadata.clone(),
            controls,
            preset_id: resolved_preset.as_ref().map(|preset| preset.id),
            target_zone: request.zone,
            fence,
            transition,
            brightness: request.brightness,
            enabled: request.enabled,
            wake_output: true,
            unattended: false,
        },
        MutationContext::api(),
    )
    .await
    {
        Ok(applied) => applied,
        Err(error) => return error.into_response(),
    };

    if let Some(error) = applied.commit.retry_error() {
        // Admitted and converging, not failed: the retry supervisor
        // owns the bytes. The caller gets its success.
        warn!(%error, "Scene write has not proven durable yet; retry remains active");
    }

    log_effect_apply_completion(
        applied
            .previous_effect
            .as_ref()
            .map(|effect| effect.name.as_str()),
        &applied.effect.name,
        control_count,
        &[],
    );

    let revision = applied.commit.revision();
    let response = envelope::ok(SceneApplyEffectResponse {
        zone: crate::domain::scene_tree::zone_resource(&applied.zone, applied.scene),
        transition: TransitionType::Cut,
        output: applied.output,
    });
    crate::api::scene::with_revision(state.scene_manager.run_epoch(), response, revision)
}

/// Query string for `GET /api/v1/effects/{id}/cover`.
#[derive(Debug, Clone, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EffectCoverQuery {
    /// The SHA-256 the cover URL names. When it matches the cover served,
    /// the response may be cached forever.
    #[serde(default)]
    pub v: Option<String>,
}

/// `GET /api/v1/effects/{id}/cover` — Get an effect cover image.
///
/// The image is named by the SHA-256 of its bytes: the `ETag` carries it,
/// `If-None-Match` answers 304, and a request whose `v` names the current
/// digest is cacheable forever.
pub async fn get_effect_cover(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(query): ApiQuery<EffectCoverQuery>,
    request_headers: HeaderMap,
) -> Response {
    let Some(metadata) = state.domains.effects.resolve_metadata(&id).await else {
        return DomainError::not_found(ResourceKind::Effect, &id).into_response();
    };
    let name = metadata.name.clone();
    let cover = tokio::task::spawn_blocking(move || crate::effect_covers::read_cover(&metadata))
        .await
        .ok()
        .flatten();
    let Some(cover) = cover else {
        return DomainError::not_found(ResourceKind::Asset, &name).into_response();
    };
    effect_cover_response(&cover, query.v.as_deref(), &request_headers)
}

/// Query string for `GET /api/v1/effects/console`.
#[derive(Debug, Clone, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EffectConsoleQuery {
    /// Return only messages recorded after this cursor (a previous
    /// response's `next_seq`). Omit or pass 0 for everything retained.
    #[serde(default)]
    pub after: Option<u64>,
    /// Most messages to return, 1 to 500. Defaults to 100.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Effect id or name to narrow to.
    #[serde(default)]
    pub effect: Option<String>,
    /// Lowest severity to include: `debug` (default), `log`, `warn`, or
    /// `error`.
    #[serde(default)]
    pub level: Option<EffectConsoleLevel>,
}

/// `GET /api/v1/effects/console` — What effect pages printed, after a cursor.
pub async fn get_effect_console(
    State(state): State<Arc<AppState>>,
    ApiQuery(query): ApiQuery<EffectConsoleQuery>,
) -> Response {
    let read = domain::effect::console::ConsoleRead {
        after: query.after.unwrap_or_default(),
        limit: query
            .limit
            .unwrap_or(domain::effect::console::DEFAULT_CONSOLE_LIMIT),
        effect: query.effect,
        level: query.level.unwrap_or_default(),
        guest_pages_in: None,
    };
    match domain::effect::console::read_console(
        &state.domains.effects,
        EffectConsoleJournal::global(),
        read,
    )
    .await
    {
        Ok(response) => envelope::ok(response),
        Err(error) => error.into_response(),
    }
}

/// `POST /api/v1/effects/rescan` — Manually trigger an effect registry rescan.
pub async fn rescan_effects(State(state): State<Arc<AppState>>) -> Response {
    let report = match state.domains.effects.rescan_registry().await {
        Ok(report) => report,
        Err(error) => return error.into_response(),
    };

    info!(
        added = report.added,
        removed = report.removed,
        updated = report.updated,
        "Manual effect rescan completed"
    );

    envelope::ok(RescanResponse {
        added: report.added,
        removed: report.removed,
        updated: report.updated,
    })
}

/// `POST /api/v1/effects/install` — Validate and install a user HTML effect.
pub async fn install_effect(
    State(state): State<Arc<AppState>>,
    mut multipart: ApiMultipart,
) -> Response {
    let (file_name, file_bytes) = match next_uploaded_html_field(&mut multipart).await {
        Ok(upload) => upload,
        Err(error) => return error.into_response(),
    };

    if file_bytes.len() > MAX_EFFECT_UPLOAD_BYTES {
        return DomainError::from(EffectInstallError::TooLarge).into_response();
    }

    let Ok(html) = String::from_utf8(file_bytes) else {
        return DomainError::malformed("Uploaded effect must be valid UTF-8 HTML.").into_response();
    };

    let console_after = domain::effect::console::console_cursor(EffectConsoleJournal::global());
    match install_html_effect(state.as_ref(), None, file_name.as_deref(), &html, None).await {
        Ok(installed) => envelope::created(InstalledEffectResponse {
            id: installed.metadata.id.to_string(),
            network: effect_network_access(&installed.metadata),
            name: installed.metadata.name,
            path: installed.source_path.display().to_string(),
            controls: installed.metadata.controls.len(),
            presets: installed.metadata.presets.len(),
            console_after,
        }),
        Err(error) => DomainError::from(error).into_response(),
    }
}

/// Why an HTML effect install was refused.
#[derive(Debug)]
pub(crate) enum EffectInstallError {
    /// The page is larger than [`MAX_EFFECT_UPLOAD_BYTES`].
    TooLarge,
    /// The page failed effect validation; one message per problem.
    Invalid(Vec<String>),
    /// The registry refused the install.
    Domain(DomainError),
}

impl From<EffectInstallError> for DomainError {
    fn from(error: EffectInstallError) -> Self {
        match error {
            EffectInstallError::TooLarge => Self::PayloadTooLarge {
                limit_bytes: Some(MAX_EFFECT_UPLOAD_BYTES as u64),
            },
            EffectInstallError::Invalid(errors) => Self::validation_details(
                "Uploaded effect failed validation.",
                serde_json::json!({ "errors": errors }),
            ),
            EffectInstallError::Domain(error) => error,
        }
    }
}

/// Validate one HTML effect and install it into its author's folder.
///
/// The file is named after `file_name`'s stem, or the page title when no name
/// is given. Installing over an existing stem replaces that effect in place:
/// its id is derived from the path, so scenes that use it pick up the new
/// page on their next frame instead of a `-2` copy appearing beside it.
pub(crate) async fn install_html_effect(
    state: &AppState,
    agent: Option<EffectAuthor>,
    file_name: Option<&str>,
    html: &str,
    expected: Option<&domain::effect::EffectFileVersion>,
) -> Result<domain::effect::InstalledEffect, EffectInstallError> {
    let author = agent.unwrap_or(EffectAuthor::Owner);
    if html.len() > MAX_EFFECT_UPLOAD_BYTES {
        return Err(EffectInstallError::TooLarge);
    }
    let validated = validate_uploaded_html(html).map_err(EffectInstallError::Invalid)?;
    if agent == Some(EffectAuthor::Owner)
        && hypercolor_core::effect::parse_html_effect_metadata(html)
            .builtin_id
            .is_some()
    {
        return Err(EffectInstallError::Invalid(vec![
            "MCP pages cannot declare a reserved builtin-id".to_owned(),
        ]));
    }

    let preferred_stem = file_name.and_then(uploaded_file_stem).map_or_else(
        || sanitize_effect_filename_stem(&validated.title),
        sanitize_effect_filename_stem,
    );
    let folder = match author {
        EffectAuthor::Owner => user_effects_install_dir(state),
        EffectAuthor::Guest => guest_effects_dir(&state.data_dir),
    };
    let installed_path = folder.join(format!("{preferred_stem}.html"));
    if author == EffectAuthor::Guest {
        let refusals = guest_refusals(&installed_path, html);
        if !refusals.is_empty() {
            return Err(EffectInstallError::Invalid(refusals));
        }
    }
    let effects = &state.domains.effects;
    let installed = match agent {
        Some(agent) => {
            effects
                .install_checked(&installed_path, html, Some(agent), expected)
                .await
        }
        None => effects.install_registry_file(&installed_path, html).await,
    }
    .map_err(EffectInstallError::Domain)?;

    info!(
        effect = %installed.metadata.name,
        path = %installed.source_path.display(),
        replaced_existing = installed.replaced_existing,
        "Installed uploaded effect"
    );
    Ok(installed)
}

async fn effect_preset_stack(
    state: &AppState,
    metadata: &EffectMetadata,
) -> Vec<EffectPresetSummary> {
    let mut items = metadata
        .presets
        .iter()
        .map(|preset| EffectPresetSummary {
            id: preset.id.to_string(),
            name: preset.name.clone(),
            description: preset.description.clone(),
            effect_id: metadata.id.to_string(),
            controls: preset.controls.clone(),
            tags: Vec::new(),
            origin: EffectPresetOrigin::Bundled,
            editable: false,
        })
        .collect::<Vec<_>>();

    let mut saved = state
        .library_store()
        .list_presets()
        .await
        .into_iter()
        .filter(|preset| preset.effect_id == metadata.id)
        .map(|preset| EffectPresetSummary {
            id: preset.id.to_string(),
            name: preset.name,
            description: preset.description,
            effect_id: preset.effect_id.to_string(),
            controls: preset.controls,
            tags: preset.tags,
            origin: EffectPresetOrigin::Saved,
            editable: true,
        })
        .collect::<Vec<_>>();
    saved.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    items.extend(saved);
    items
}

async fn resolve_effect_preset(
    state: &AppState,
    metadata: &EffectMetadata,
    id_or_name: &str,
) -> Option<ResolvedEffectPreset> {
    let saved = state.library_store().list_presets().await;
    if let Ok(id) = id_or_name.parse::<PresetId>() {
        if let Some(preset) = metadata.presets.iter().find(|preset| preset.id == id) {
            return Some(ResolvedEffectPreset {
                id: preset.id,
                controls: preset.controls.clone(),
            });
        }
        return saved
            .into_iter()
            .find(|preset| preset.id == id && preset.effect_id == metadata.id)
            .map(|preset| ResolvedEffectPreset {
                id: preset.id,
                controls: preset.controls,
            });
    }

    if let Some(preset) = saved.into_iter().find(|preset| {
        preset.effect_id == metadata.id && preset.name.eq_ignore_ascii_case(id_or_name)
    }) {
        return Some(ResolvedEffectPreset {
            id: preset.id,
            controls: preset.controls,
        });
    }
    metadata
        .presets
        .iter()
        .find(|preset| preset.name.eq_ignore_ascii_case(id_or_name))
        .map(|preset| ResolvedEffectPreset {
            id: preset.id,
            controls: preset.controls.clone(),
        })
}

fn log_effect_apply_completion(
    previous_effect: Option<&str>,
    effect_name: &str,
    control_count: usize,
    dropped_controls: &[String],
) {
    if let Some(previous) = previous_effect {
        info!(
            from_effect = %previous,
            to_effect = %effect_name,
            control_count,
            "Effect switch completed"
        );
    } else {
        info!(effect = %effect_name, control_count, "Effect activation completed");
    }

    if !dropped_controls.is_empty() {
        warn!(
            effect = %effect_name,
            dropped_controls = ?dropped_controls,
            "Ignored unsupported control value payloads"
        );
    }
}

fn effect_cover_response(
    cover: &crate::effect_covers::EffectCover,
    requested: Option<&str>,
    request_headers: &HeaderMap,
) -> Response {
    let identity = &cover.identity;
    let etag = identity.etag();
    let cache_control = if requested == Some(identity.sha256.as_str()) {
        COVER_CACHE_IMMUTABLE
    } else {
        COVER_CACHE_REVALIDATE
    };
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, value);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if super::if_none_match_names(request_headers, &etag) {
        return (axum::http::StatusCode::NOT_MODIFIED, headers).into_response();
    }
    if let Ok(value) = HeaderValue::from_str(&identity.content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    super::keep_from_running(&mut headers);
    (headers, cover.bytes.clone()).into_response()
}

struct ValidatedUploadedHtml {
    title: String,
}

async fn next_uploaded_html_field(
    multipart: &mut ApiMultipart,
) -> Result<(Option<String>, Vec<u8>), DomainError> {
    while let Some(field) = multipart.next_field().await.map_err(|error| {
        DomainError::malformed(format!("Failed to read multipart upload: {error}"))
    })? {
        let file_name = field.file_name().map(ToOwned::to_owned);
        let field_name = field.name().map(ToOwned::to_owned);
        if field_name.as_deref() != Some("file") || file_name.is_none() {
            continue;
        }

        let bytes = field.bytes().await.map_err(|error| {
            DomainError::malformed(format!("Failed to read uploaded file: {error}"))
        })?;
        return Ok((file_name, bytes.to_vec()));
    }

    Err(DomainError::malformed(
        "Missing multipart file field named \"file\".",
    ))
}

fn validate_uploaded_html(html: &str) -> Result<ValidatedUploadedHtml, Vec<String>> {
    // Parsed from the page itself, as the loader does. The parser strips
    // comments too, and stripping twice could hide a tag the loader sees.
    let parsed = parse_html_effect_metadata(html);
    let sanitized = strip_html_comments(html);
    let mut errors = Vec::new();

    if extract_html_title(&sanitized).is_none() {
        errors.push("Missing <title> tag".to_owned());
    }
    if !has_render_surface(&sanitized) {
        errors.push("Missing required render surface".to_owned());
    }
    if extract_start_tags(&sanitized, "script").is_empty() {
        errors.push("Missing <script> tag".to_owned());
    }

    let mut seen_controls = HashSet::new();
    for control in &parsed.controls {
        if !seen_controls.insert(control.property.clone()) {
            errors.push(format!(
                "Duplicate control property \"{}\"",
                control.property
            ));
        }

        if !is_page_control_name(&control.property) {
            errors.push(format!(
                "Control \"{}\" has the name of something every page already has; rename it",
                control.property
            ));
        }

        if let HtmlControlKind::Other(kind) = &control.kind {
            errors.push(format!(
                "Control \"{}\" uses unknown type \"{}\"",
                control.property, kind
            ));
        }

        if matches!(control.kind, HtmlControlKind::Combobox) && control.values.is_empty() {
            errors.push(format!(
                "Control \"{}\" is a combobox without values",
                control.property
            ));
        }

        if let (Some(min), Some(max)) = (control.min, control.max)
            && min >= max
        {
            errors.push(format!("Control \"{}\" has min >= max", control.property));
        }
    }

    let mut seen_preset_ids = HashSet::new();
    for preset in &parsed.presets {
        let key = preset.id.as_deref().unwrap_or(&preset.name);
        let preset_id = PresetId::stable(key);
        if !seen_preset_ids.insert(preset_id) {
            errors.push(format!("Duplicate bundled preset id \"{preset_id}\""));
        }
    }

    validate_preset_json(&sanitized, &parsed, &mut errors);
    errors.extend(parsed.refused_sites);

    if errors.is_empty() {
        Ok(ValidatedUploadedHtml {
            title: parsed.title,
        })
    } else {
        Err(errors)
    }
}

fn validate_preset_json(html: &str, parsed: &ParsedHtmlEffectMetadata, errors: &mut Vec<String>) {
    let known_controls = parsed
        .controls
        .iter()
        .map(|control| control.property.as_str())
        .collect::<HashSet<_>>();

    for tag in extract_start_tags(html, "meta") {
        let attrs = parse_tag_attributes(&tag);
        let Some(preset_name) = attr_value(&attrs, "preset") else {
            continue;
        };

        let Some(raw_controls) = attr_value(&attrs, "preset-controls") else {
            errors.push(format!(
                "Preset \"{}\" is missing preset-controls JSON",
                normalize_whitespace(preset_name)
            ));
            continue;
        };

        let parsed_json =
            serde_json::from_str::<serde_json::Value>(raw_controls).map_err(|error| {
                format!(
                    "Preset \"{}\" has invalid preset-controls JSON: {error}",
                    normalize_whitespace(preset_name)
                )
            });
        let value = match parsed_json {
            Ok(value) => value,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };

        let Some(object) = value.as_object() else {
            errors.push(format!(
                "Preset \"{}\" preset-controls must be a JSON object",
                normalize_whitespace(preset_name)
            ));
            continue;
        };

        for key in object.keys() {
            if !known_controls.contains(key.as_str()) {
                warn!(
                    preset = %preset_name,
                    control = %key,
                    "Uploaded preset references unknown control"
                );
            }
        }
    }
}

fn user_effects_install_dir(state: &AppState) -> PathBuf {
    state.data_dir.join("effects").join("user")
}

fn uploaded_file_stem(file_name: &str) -> Option<&str> {
    FsPath::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
}

fn sanitize_effect_filename_stem(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_was_dash = false;

    for ch in input.trim().chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            ch.to_ascii_lowercase()
        } else {
            '-'
        };

        if mapped == '-' {
            if prev_was_dash {
                continue;
            }
            prev_was_dash = true;
            out.push(mapped);
        } else {
            prev_was_dash = false;
            out.push(mapped);
        }
    }

    while out.ends_with('-') {
        out.pop();
    }

    if out.is_empty() {
        "effect".to_owned()
    } else {
        out
    }
}

fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while let Some(start_rel) = input[cursor..].find("<!--") {
        let start = cursor + start_rel;
        out.push_str(&input[cursor..start]);

        let body_start = start + 4;
        if let Some(end_rel) = input[body_start..].find("-->") {
            cursor = body_start + end_rel + 3;
        } else {
            cursor = input.len();
            break;
        }
    }

    out.push_str(&input[cursor..]);
    out
}

fn extract_start_tags(input: &str, tag_name: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let bytes = input.as_bytes();
    let tag_bytes = tag_name.as_bytes();

    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] != b'<' {
            idx += 1;
            continue;
        }

        let mut cursor = idx + 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }

        if cursor >= bytes.len() || matches!(bytes[cursor], b'/' | b'!' | b'?') {
            idx += 1;
            continue;
        }

        let name_start = cursor;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'-')
        {
            cursor += 1;
        }

        if !eq_ignore_ascii_case_bytes(&bytes[name_start..cursor], tag_bytes) {
            idx += 1;
            continue;
        }

        let mut end = cursor;
        let mut in_single = false;
        let mut in_double = false;
        while end < bytes.len() {
            match bytes[end] {
                b'\'' if !in_double => in_single = !in_single,
                b'"' if !in_single => in_double = !in_double,
                b'>' if !in_single && !in_double => {
                    end += 1;
                    break;
                }
                _ => {}
            }
            end += 1;
        }

        let clamped_end = end.min(input.len());
        tags.push(input[idx..clamped_end].to_owned());
        idx = clamped_end;
    }

    tags
}

fn parse_tag_attributes(tag: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let trimmed = tag
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/')
        .trim();
    let body = trimmed
        .find(char::is_whitespace)
        .map_or("", |index| &trimmed[index..])
        .trim();
    let bytes = body.as_bytes();
    let mut idx = 0usize;

    while idx < bytes.len() {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }

        let key_start = idx;
        while idx < bytes.len() {
            let byte = bytes[idx];
            if byte.is_ascii_whitespace() || byte == b'=' || byte == b'/' {
                break;
            }
            idx += 1;
        }
        if idx == key_start {
            idx += 1;
            continue;
        }

        let key = body[key_start..idx].to_ascii_lowercase();
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }

        let mut value = String::new();
        if idx < bytes.len() && bytes[idx] == b'=' {
            idx += 1;
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }

            if idx < bytes.len() {
                if matches!(bytes[idx], b'"' | b'\'') {
                    let quote = bytes[idx];
                    idx += 1;
                    let value_start = idx;
                    while idx < bytes.len() && bytes[idx] != quote {
                        idx += 1;
                    }
                    value.push_str(&body[value_start..idx]);
                    if idx < bytes.len() {
                        idx += 1;
                    }
                } else {
                    let value_start = idx;
                    while idx < bytes.len() {
                        let byte = bytes[idx];
                        if byte.is_ascii_whitespace() || byte == b'/' {
                            break;
                        }
                        idx += 1;
                    }
                    value.push_str(&body[value_start..idx]);
                }
            }
        }

        attrs.insert(key, value);
    }

    attrs
}

fn attr_value<'a>(attrs: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    attrs
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn has_render_surface(html: &str) -> bool {
    has_tag_with_id(html, "canvas", "exCanvas") || has_tag_with_id(html, "div", "faceContainer")
}

fn has_tag_with_id(html: &str, tag_name: &str, expected_id: &str) -> bool {
    extract_start_tags(html, tag_name).into_iter().any(|tag| {
        parse_tag_attributes(&tag)
            .get("id")
            .is_some_and(|value| value.eq_ignore_ascii_case(expected_id))
    })
}

fn extract_html_title(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let start = find_ascii_case_insensitive(bytes, b"<title", 0)?;
    let mut open_end = start;
    while open_end < bytes.len() && bytes[open_end] != b'>' {
        open_end += 1;
    }
    if open_end >= bytes.len() {
        return None;
    }
    open_end += 1;

    let close_start = find_ascii_case_insensitive(bytes, b"</title>", open_end)?;
    let raw = &input[open_end..close_start];
    let normalized = normalize_whitespace(raw);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn find_ascii_case_insensitive(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }

    let max_start = haystack.len().checked_sub(needle.len())?;
    let mut idx = from;
    while idx <= max_start {
        if eq_ignore_ascii_case_bytes(&haystack[idx..idx + needle.len()], needle) {
            return Some(idx);
        }
        idx += 1;
    }

    None
}

fn eq_ignore_ascii_case_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }

    a.iter()
        .zip(b.iter())
        .all(|(left, right)| left.eq_ignore_ascii_case(right))
}
