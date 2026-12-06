//! Keep multipart parsing incremental even if the transport is immediately ready.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, Bytes};
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::{FromRequest, Request};
use futures_util::{StreamExt, stream};

use super::{ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES, multipart_error_response};
use crate::api::extract::ApiMultipart;
use crate::domain::DomainError;

const READ_CHUNK: usize = 64 * 1024;

/// Multipart upload with bounded parser read-ahead.
pub struct AssetMultipart {
    pub(super) inner: ApiMultipart,
    pub(super) progress: Progress,
}

pub(super) struct Progress(Arc<AtomicUsize>);

impl Progress {
    pub(super) fn consumed(&self) {
        self.0.store(0, Ordering::Relaxed);
    }

    pub(super) fn error(&self, context: &str, error: MultipartError) -> DomainError {
        if self.0.load(Ordering::Relaxed) as u64 > ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES {
            DomainError::PayloadTooLarge {
                limit_bytes: Some(ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES),
            }
        } else {
            multipart_error_response(context, error)
        }
    }

    pub(super) async fn chunk(&self, field: &mut Field<'_>) -> Result<Option<Bytes>, DomainError> {
        let next = field
            .chunk()
            .await
            .map_err(|e| self.error("Failed to read multipart field", e))?;
        self.consumed();
        Ok(next)
    }
}

impl<S: Send + Sync> FromRequest<S> for AssetMultipart {
    type Rejection = DomainError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (parts, body) = request.into_parts();
        let progress = Progress(Arc::default());
        let ahead = Arc::clone(&progress.0);
        let chunks = stream::try_unfold(
            (body.into_data_stream(), Bytes::new()),
            move |(mut input, mut pending)| {
                let ahead = Arc::clone(&ahead);
                async move {
                    // Multer drains every ready transport frame before parsing one
                    // field. Yield between slices so even an in-memory body exerts
                    // backpressure, and bound its preamble and header accumulation.
                    tokio::task::yield_now().await;
                    while pending.is_empty() {
                        let Some(frame) = input.next().await else {
                            return Ok(None);
                        };
                        pending = frame?;
                    }
                    let piece = pending.split_to(pending.len().min(READ_CHUNK));
                    let read = ahead.fetch_add(piece.len(), Ordering::Relaxed) + piece.len();
                    if read as u64 > ASSET_UPLOAD_FRAMING_ALLOWANCE_BYTES {
                        return Err(axum::Error::new(std::io::Error::other(
                            "multipart framing limit exceeded",
                        )));
                    }
                    Ok(Some((piece, (input, pending))))
                }
            },
        );
        let request = Request::from_parts(parts, Body::from_stream(chunks));
        let inner = ApiMultipart::from_request(request, state).await?;
        Ok(Self { inner, progress })
    }
}
