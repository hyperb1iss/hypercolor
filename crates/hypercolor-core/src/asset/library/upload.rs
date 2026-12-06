//! Finalize a private, same-filesystem upload spool into the object store.

use std::io::{Read, Seek};
use std::path::Path;

use hypercolor_types::asset::AssetId;
use image::ImageFormat;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::scan::{detect_upload_mime, scan_file_as};

use super::{
    AssetLibrary, AssetLibraryError, AssetLibraryLimits, AssetUploadOptions, AssetUpsert,
    ScannedMetadata, StreamUrlPolicy, create_dir, portable, sync_dir,
};

// Lossy WebP may retain two copies of a compressed frame. Limit encoded
// input separately from the image crate's 512 MiB decoded allocation limit.
const PREVIEW_INPUT_BYTES: u64 = 256 * 1024 * 1024;

/// A privately staged file whose digest and media scan precede library publication.
pub struct StagedAssetUpload {
    spool: NamedTempFile,
    options: AssetUploadOptions,
    hash: String,
    byte_len: u64,
    scan: Result<(ScannedMetadata, Option<image::DynamicImage>), AssetLibraryError>,
}

impl StagedAssetUpload {
    /// Hash, scan and sync a private spool off the library lock.
    pub fn prepare(
        mut spool: NamedTempFile,
        options: AssetUploadOptions,
        limits: AssetLibraryLimits,
        policy: &StreamUrlPolicy,
    ) -> Result<Self, AssetLibraryError> {
        let path = spool.path().to_owned();
        let read_error = |source| AssetLibraryError::Read {
            path: path.clone(),
            source,
        };
        let file = spool.as_file_mut();
        let byte_len = file.metadata().map_err(read_error)?.len();
        if byte_len > limits.hard_file_cap_bytes {
            return Err(AssetLibraryError::HardCapExceeded {
                byte_len,
                hard_cap_bytes: limits.hard_file_cap_bytes,
            });
        }
        file.rewind().map_err(read_error)?;
        let mut hash = Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(read_error)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        let hash = portable::digest_hex(&hash.finalize());
        let scan = detect_upload_mime(&spool, options.type_hint, policy)
            .and_then(|mime_type| {
                scan_file_as(
                    spool.as_file_mut(),
                    mime_type,
                    limits.thumbnail_size,
                    PREVIEW_INPUT_BYTES,
                )
            })
            .map_err(|error| scan_error(error, &path));
        spool
            .as_file()
            .sync_all()
            .map_err(|source| AssetLibraryError::Sync { path, source })?;
        Ok(Self {
            spool,
            options,
            hash,
            byte_len,
            scan,
        })
    }

    /// Serialize only deduplication and publication against the current index.
    pub fn publish(self, library: &mut AssetLibrary) -> Result<AssetUpsert, AssetLibraryError> {
        let Self {
            spool,
            options,
            hash,
            byte_len,
            scan,
        } = self;
        if let Some(existing) = library.index.by_hash(&hash).cloned() {
            return library.handle_duplicate(existing, options);
        }
        let (metadata, thumbnail) = scan?;
        let destination = library.object_path_for_hash(&hash)?;
        if !destination.exists() {
            let parent = destination
                .parent()
                .expect("content object has a shard directory");
            create_dir(parent)?;
            spool
                .persist(&destination)
                .map_err(|err| AssetLibraryError::Replace {
                    path: destination.clone(),
                    source: err.error,
                })?;
            sync_dir(parent)?;
        }
        let id = AssetId::default();
        if let Some(thumbnail) = thumbnail {
            let path = library.thumbnail_path(id);
            thumbnail
                .save_with_format(&path, ImageFormat::WebP)
                .map_err(|source| AssetLibraryError::EncodeThumbnail { path, source })?;
        }
        library.commit_upload(id, hash, byte_len, metadata, options, &destination)
    }
}

fn scan_error(error: anyhow::Error, path: &Path) -> AssetLibraryError {
    let error = match error.downcast::<AssetLibraryError>() {
        Ok(error) => return error,
        Err(error) => error,
    };
    if let Some(source) = error.downcast_ref::<std::io::Error>() {
        return AssetLibraryError::Read {
            path: path.to_owned(),
            source: std::io::Error::new(source.kind(), source.to_string()),
        };
    }
    if let Some(error) = error.downcast_ref::<struson::reader::ReaderError>()
        && error.is_io()
    {
        return AssetLibraryError::Read {
            path: path.to_owned(),
            source: std::io::Error::other(error.to_string()),
        };
    }
    match error.downcast::<image::ImageError>() {
        Ok(error) => AssetLibraryError::DecodeImage(error),
        Err(_) => AssetLibraryError::UnsupportedMediaType {
            reason: "unsupported or unverifiable file signature".into(),
        },
    }
}
