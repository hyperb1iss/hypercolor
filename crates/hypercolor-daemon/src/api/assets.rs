//! User media asset endpoints — `/api/v1/assets`.

mod multipart;
pub use multipart::AssetMultipart;
use multipart::Progress;

use std::path::Path;
use std::sync::Arc;

use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::multipart::{Field, MultipartError};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use hypercolor_core::asset::{
    AssetEvent, AssetLibraryError, AssetLibraryLimits, AssetTypeHint, AssetUploadOptions,
    StagedAssetUpload,
};
use hypercolor_types::asset::AssetId;
use hypercolor_types::event::{AssetChangeKind, HypercolorEvent};

use crate::api::envelope;
use crate::api::extract::{ApiJson, ApiPath, ApiQuery};
use crate::app_state::AppState;
use crate::domain::{DomainError, ResourceKind};

pub use hypercolor_types::api::assets::{
    AssetListResponse, AssetUpdateRequest, AssetUploadQuery, AssetUploadResponse,
    DeleteAssetResponse,
};

/// Multipart framing the upload route accepts on top of the asset bytes
/// themselves.
const ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
struct ParsedUpload {
    spool: NamedTempFile,
    name: String,
    tags: Vec<String>,
    type_hint: Option<AssetTypeHint>,
}

pub async fn list_assets(State(state): State<Arc<AppState>>) -> Response {
    let library = state.asset_library.read().await;
    let items = library.records().to_vec();
    envelope::ok(AssetListResponse {
        total: u64::try_from(items.len()).expect("asset count fits in u64"),
        items,
        page: None,
    })
}

pub async fn get_asset(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<AssetId>,
) -> Response {
    let library = state.asset_library.read().await;
    let Some(record) = library.get(id).cloned() else {
        return DomainError::not_found(ResourceKind::Asset, id).into_response();
    };
    envelope::ok(record)
}

pub async fn upload_asset(
    State(state): State<Arc<AppState>>,
    ApiQuery(query): ApiQuery<AssetUploadQuery>,
    multipart: AssetMultipart,
) -> Response {
    let (root, limits, policy) = {
        let library = state.asset_library.read().await;
        (
            library.root().to_owned(),
            library.limits(),
            library.stream_url_policy().clone(),
        )
    };
    let parsed = match parse_upload(
        multipart,
        query.r#type.as_deref(),
        &root,
        limits.hard_file_cap_bytes,
    )
    .await
    {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    let mut options = AssetUploadOptions::new(parsed.name);
    options.tags = parsed.tags;
    options.type_hint = parsed.type_hint;
    options.rename_duplicate = query.rename_duplicate;

    let state_for_upload = Arc::clone(&state);
    let upsert = match tokio::task::spawn_blocking(move || {
        let upload = StagedAssetUpload::prepare(parsed.spool, options, limits, &policy)?;
        let upsert = upload.publish(&mut *state_for_upload.asset_library.blocking_write())?;
        publish_asset_events(&state_for_upload, &upsert.events);
        Ok::<_, AssetLibraryError>(upsert)
    })
    .await
    {
        Ok(Ok(upsert)) => upsert,
        Ok(Err(error)) => return asset_error(error).into_response(),
        Err(error) => return DomainError::Internal(error.into()).into_response(),
    };

    let response = AssetUploadResponse {
        record: upsert.record,
        duplicate: upsert.duplicate,
    };
    if upsert.duplicate {
        envelope::ok(response)
    } else {
        envelope::created(response)
    }
}

pub async fn update_asset(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<AssetId>,
    ApiJson(body): ApiJson<AssetUpdateRequest>,
) -> Response {
    let update = {
        let mut library = state.asset_library.write().await;
        match library.update_metadata(id, body.name, body.tags) {
            Ok(Some(update)) => update,
            Ok(None) => return DomainError::not_found(ResourceKind::Asset, id).into_response(),
            Err(error) => return asset_error(error).into_response(),
        }
    };

    if let Some(event) = &update.event {
        publish_asset_events(state.as_ref(), std::slice::from_ref(event));
    }
    envelope::ok(update.record)
}

pub async fn delete_asset(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<AssetId>,
) -> Response {
    let event = {
        let mut library = state.asset_library.write().await;
        match library.remove(id) {
            Ok(Some(event)) => event,
            Ok(None) => return DomainError::not_found(ResourceKind::Asset, id).into_response(),
            Err(error) => return asset_error(error).into_response(),
        }
    };

    publish_asset_events(state.as_ref(), std::slice::from_ref(&event));
    envelope::ok(DeleteAssetResponse { removed: id })
}

pub async fn get_asset_blob(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<AssetId>,
) -> Response {
    let (record, path) = {
        let library = state.asset_library.read().await;
        let Some(record) = library.get(id).cloned() else {
            return DomainError::not_found(ResourceKind::Asset, id).into_response();
        };
        let path = match library.object_path_for_hash(&record.hash_sha256) {
            Ok(path) => path,
            Err(error) => return asset_error(error).into_response(),
        };
        (record, path)
    };

    match tokio::fs::read(&path).await {
        Ok(bytes) => binary_response(
            record.mime_type,
            bytes,
            Some(HeaderValue::from_static("attachment")),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            DomainError::not_found(ResourceKind::Asset, format!("{id}/blob")).into_response()
        }
        Err(error) => DomainError::Internal(anyhow::anyhow!("Failed to read asset blob: {error}"))
            .into_response(),
    }
}

pub async fn get_asset_thumbnail(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<AssetId>,
) -> Response {
    let path = {
        let library = state.asset_library.read().await;
        if !library.contains(id) {
            return DomainError::not_found(ResourceKind::Asset, id).into_response();
        }
        library.thumbnail_path(id)
    };

    match tokio::fs::read(&path).await {
        Ok(bytes) => binary_response("image/webp".to_owned(), bytes, None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            DomainError::not_found(ResourceKind::Asset, format!("{id}/thumbnail")).into_response()
        }
        Err(error) => {
            DomainError::Internal(anyhow::anyhow!("Failed to read asset thumbnail: {error}"))
                .into_response()
        }
    }
}

async fn parse_upload(
    multipart: AssetMultipart,
    query_type_hint: Option<&str>,
    root: &Path,
    limit: u64,
) -> Result<ParsedUpload, DomainError> {
    let AssetMultipart {
        mut inner,
        progress,
    } = multipart;
    let mut staged_file = None;
    let mut file_name = None;
    let mut display_name = None;
    let mut tags = Vec::new();
    let mut type_hint = parse_type_hint(query_type_hint).map_err(DomainError::malformed)?;

    while let Some(mut field) = inner
        .next_field()
        .await
        .map_err(|error| progress.error("Failed to read multipart upload", error))?
    {
        progress.consumed();
        let field_name = field.name().map(ToOwned::to_owned);
        match field_name.as_deref() {
            Some("file") => {
                file_name = field.file_name().map(ToOwned::to_owned);
                let temporary = NamedTempFile::new_in(root)
                    .map_err(|error| DomainError::Internal(error.into()))?;
                let (file, path) = temporary.into_parts();
                let mut writer = tokio::fs::File::from_std(file);
                let mut length = 0_u64;
                while let Some(chunk) = progress.chunk(&mut field).await? {
                    length += chunk.len() as u64;
                    if length > limit {
                        return Err(DomainError::PayloadTooLarge {
                            limit_bytes: Some(limit),
                        });
                    }
                    writer
                        .write_all(&chunk)
                        .await
                        .map_err(|error| DomainError::Internal(error.into()))?;
                }
                writer
                    .flush()
                    .await
                    .map_err(|error| DomainError::Internal(error.into()))?;
                staged_file = Some(NamedTempFile::from_parts(writer.into_std().await, path));
            }
            Some("name") => {
                display_name = Some(bounded_field_text(field, &progress).await?);
            }
            Some("tags") => {
                let raw = bounded_field_text(field, &progress).await?;
                tags = parse_tags(&raw).map_err(DomainError::malformed)?;
            }
            Some("type") => {
                let raw = bounded_field_text(field, &progress).await?;
                type_hint = parse_type_hint(Some(&raw)).map_err(DomainError::malformed)?;
            }
            _ => while progress.chunk(&mut field).await?.is_some() {},
        }
    }

    let Some(spool) = staged_file else {
        // A multipart body missing a required part is structurally
        // incomplete, so it reads the same here as it does on the effect
        // upload route.
        return Err(DomainError::malformed(
            "Missing multipart file field named \"file\".",
        ));
    };
    let name = display_name
        .filter(|name| !name.trim().is_empty())
        .or(file_name)
        .unwrap_or_else(|| "asset".to_owned());

    Ok(ParsedUpload {
        spool,
        name,
        tags,
        type_hint,
    })
}

async fn bounded_field_text(
    mut field: Field<'_>,
    progress: &Progress,
) -> Result<String, DomainError> {
    let encoding = field
        .content_type()
        .and_then(|raw| raw.parse::<mime::Mime>().ok())
        .and_then(|mime| {
            mime.get_param(mime::CHARSET)
                .and_then(|charset| encoding_rs::Encoding::for_label(charset.as_str().as_bytes()))
        })
        .unwrap_or(encoding_rs::UTF_8);
    let mut bytes = Vec::new();
    while let Some(chunk) = progress.chunk(&mut field).await? {
        if (bytes.len() + chunk.len()) as u64 > ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES {
            return Err(DomainError::PayloadTooLarge {
                limit_bytes: Some(ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES),
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(encoding.decode(&bytes).0.into_owned())
}

fn multipart_error_response(context: &str, error: MultipartError) -> DomainError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return DomainError::PayloadTooLarge {
            limit_bytes: Some(asset_upload_body_limit_bytes()),
        };
    }
    DomainError::malformed(format!("{context}: {error}"))
}

/// The byte ceiling the asset upload route enforces: the asset library's
/// hard per-file cap plus the multipart framing allowance.
pub(crate) fn asset_upload_body_limit_bytes() -> u64 {
    AssetLibraryLimits::default()
        .hard_file_cap_bytes
        .saturating_add(ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES)
}

fn parse_type_hint(raw: Option<&str>) -> Result<Option<AssetTypeHint>, String> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(None);
    };
    if raw.eq_ignore_ascii_case("lottie") {
        return Ok(Some(AssetTypeHint::Lottie));
    }
    if raw.eq_ignore_ascii_case("stream") || raw.eq_ignore_ascii_case("livestream") {
        return Ok(Some(AssetTypeHint::Stream));
    }
    Err(format!("Unsupported asset type hint: {raw}"))
}

fn parse_tags(raw: &str) -> Result<Vec<String>, String> {
    if raw.trim_start().starts_with('[') {
        return serde_json::from_str::<Vec<String>>(raw)
            .map_err(|error| format!("Invalid JSON tags array: {error}"));
    }
    Ok(raw
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(ToOwned::to_owned)
        .collect())
}

fn asset_error(error: AssetLibraryError) -> DomainError {
    match error {
        AssetLibraryError::HardCapExceeded { hard_cap_bytes, .. } => DomainError::PayloadTooLarge {
            limit_bytes: Some(hard_cap_bytes),
        },
        AssetLibraryError::UnsupportedMediaType { reason } => {
            DomainError::unsupported_media_type(reason)
        }
        AssetLibraryError::DecodeImage(error) => {
            DomainError::validation(format!("Failed to decode image asset: {error}"))
        }
        AssetLibraryError::RestorePending => DomainError::conflict(error.to_string()),
        AssetLibraryError::InvalidHashPath { .. } | AssetLibraryError::InvalidRestoreIntent(_) => {
            DomainError::Internal(anyhow::anyhow!(error.to_string()))
        }
        AssetLibraryError::CreateDir { .. }
        | AssetLibraryError::Read { .. }
        | AssetLibraryError::Write { .. }
        | AssetLibraryError::Replace { .. }
        | AssetLibraryError::Sync { .. }
        | AssetLibraryError::ParseIndex { .. }
        | AssetLibraryError::SerializeIndex(_)
        | AssetLibraryError::PrepareIndexPersistence { .. }
        | AssetLibraryError::PersistIndex { .. }
        | AssetLibraryError::EncodeThumbnail { .. } => {
            DomainError::Internal(anyhow::anyhow!(error.to_string()))
        }
        AssetLibraryError::NotFound(id) => DomainError::not_found(ResourceKind::Asset, id),
        AssetLibraryError::IdentityConflict(id) => {
            DomainError::conflict(format!("asset {id} already refers to different content"))
        }
    }
}

fn publish_asset_events(state: &AppState, events: &[AssetEvent]) {
    for event in events {
        let (asset_id, kind) = match event {
            AssetEvent::Added { record } => (record.id, AssetChangeKind::Added),
            AssetEvent::Modified { record } => (record.id, AssetChangeKind::Modified),
            AssetEvent::Removed { asset_id } => (*asset_id, AssetChangeKind::Removed),
        };
        state
            .event_bus
            .publish(HypercolorEvent::AssetChanged { asset_id, kind });
    }
}

fn binary_response(
    content_type: String,
    bytes: Vec<u8>,
    content_disposition: Option<HeaderValue>,
) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    if let Some(content_disposition) = content_disposition {
        headers.insert(header::CONTENT_DISPOSITION, content_disposition);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    (headers, Bytes::from(bytes)).into_response()
}
