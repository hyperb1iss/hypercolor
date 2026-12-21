use std::io::Cursor;

use hypercolor_core::asset::{
    AssetEvent, AssetLibrary, AssetLibraryError, AssetLibraryLimits, AssetScanStatus,
    AssetTypeHint, AssetUploadOptions, StagedAssetUpload, StreamUrlPolicy,
    stream_url_from_bytes_with_policy,
};
use image::{ImageBuffer, ImageFormat, Rgba};
use serde_json::json;
use tempfile::TempDir;

fn png_bytes(color: [u8; 4]) -> Vec<u8> {
    let image = ImageBuffer::from_pixel(2, 2, Rgba(color));
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("encode test png");
    bytes.into_inner()
}

#[test]
fn duplicate_uploads_dedupe_without_mutating_name() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let bytes = png_bytes([255, 0, 128, 255]);

    let first = library
        .add_bytes(&bytes, AssetUploadOptions::new("../cat?.png"))
        .expect("add first asset");
    let second = library
        .add_bytes(&bytes, AssetUploadOptions::new("renamed.png"))
        .expect("add duplicate asset");

    assert!(!first.duplicate);
    assert!(second.duplicate);
    assert_eq!(first.record.id, second.record.id);
    assert_eq!(second.record.name, "cat_.png");
    assert!(second.events.is_empty());
    assert_eq!(library.records().len(), 1);
    assert!(library.thumbnail_path(first.record.id).exists());
}

#[test]
fn corrupt_index_never_deletes_objects() {
    let tempdir = TempDir::new().expect("tempdir");
    let root = tempdir.path().join("assets");
    let mut library = AssetLibrary::open(&root).expect("open library");
    let bytes = png_bytes([80, 120, 255, 255]);
    let added = library
        .add_bytes(&bytes, AssetUploadOptions::new("logo.png"))
        .expect("add asset");
    let object_path = library
        .object_path_for_hash(&added.record.hash_sha256)
        .expect("object path");

    std::fs::write(library.index_path(), b"not valid json").expect("corrupt index");

    let rebuilt = AssetLibrary::open(&root).expect("reopen library");
    assert!(object_path.exists());
    assert_eq!(rebuilt.records().len(), 1);
    assert_eq!(rebuilt.records()[0].hash_sha256, added.record.hash_sha256);
    assert_eq!(rebuilt.records()[0].scan_status, AssetScanStatus::Unscanned);
}

#[test]
fn watcher_rebuild_preserves_existing_asset_id_to_hash() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let original_bytes = png_bytes([10, 20, 30, 255]);
    let changed_bytes = png_bytes([200, 30, 10, 255]);

    let added = library
        .add_bytes(&original_bytes, AssetUploadOptions::new("panel.png"))
        .expect("add asset");
    let original_id = added.record.id;
    let original_hash = added.record.hash_sha256.clone();
    let object_path = library
        .object_path_for_hash(&original_hash)
        .expect("object path");
    std::fs::write(&object_path, &changed_bytes).expect("mutate object in place");

    let events = library.refresh_from_disk().expect("refresh from disk");
    let original = library.get(original_id).expect("original record retained");
    let changed_hash = AssetLibrary::hash_bytes(&changed_bytes);

    assert_eq!(original.hash_sha256, original_hash);
    assert!(
        library
            .records()
            .iter()
            .any(|record| { record.id != original_id && record.hash_sha256 == changed_hash })
    );
    assert!(events.iter().any(
        |event| matches!(event, AssetEvent::Added { record } if record.hash_sha256 == changed_hash)
    ));
}

#[test]
fn rebuild_moves_a_misnamed_object_to_its_hash_byte_for_byte() {
    let tempdir = TempDir::new().expect("tempdir");
    let root = tempdir.path().join("assets");
    let library = AssetLibrary::open(&root).expect("open library");
    // Large enough to span several copy chunks, with no two alike.
    let bytes: Vec<u8> = (0..300_007_u32)
        .map(|index| u8::try_from(index.wrapping_mul(2_654_435_761) >> 24).expect("high byte"))
        .collect();
    let misnamed_path = library
        .object_path_for_hash(&"0".repeat(64))
        .expect("object path");
    std::fs::create_dir_all(misnamed_path.parent().expect("shard")).expect("create shard");
    std::fs::write(&misnamed_path, &bytes).expect("write misnamed object");
    drop(library);

    let rebuilt = AssetLibrary::open(&root).expect("reopen library");
    let hash = AssetLibrary::hash_bytes(&bytes);
    let object_path = rebuilt.object_path_for_hash(&hash).expect("object path");

    assert_eq!(
        std::fs::read(object_path).expect("read moved object"),
        bytes
    );
    assert!(misnamed_path.exists(), "rebuild never deletes an object");
    assert_eq!(rebuilt.records().len(), 1);
    assert_eq!(rebuilt.records()[0].hash_sha256, hash);
    assert_eq!(rebuilt.records()[0].byte_len, bytes.len() as u64);
}

#[test]
fn refresh_from_disk_emits_modified_and_removed_events() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let bytes = png_bytes([80, 10, 220, 255]);
    let added = library
        .add_bytes(&bytes, AssetUploadOptions::new("source.png"))
        .expect("add asset");

    let raw_index = std::fs::read_to_string(library.index_path()).expect("read index");
    let mut index_json: serde_json::Value =
        serde_json::from_str(&raw_index).expect("parse index json");
    index_json["records"][0]["name"] = json!("renamed.png");
    std::fs::write(
        library.index_path(),
        serde_json::to_vec_pretty(&index_json).expect("serialize index json"),
    )
    .expect("write modified index");

    let events = library.refresh_from_disk().expect("refresh modified index");
    assert!(events.iter().any(
        |event| matches!(event, AssetEvent::Modified { record } if record.id == added.record.id && record.name == "renamed.png")
    ));

    let object_path = library
        .object_path_for_hash(&added.record.hash_sha256)
        .expect("object path");
    std::fs::remove_file(object_path).expect("remove object");
    let events = library.refresh_from_disk().expect("refresh removed object");
    assert!(events.iter().any(
        |event| matches!(event, AssetEvent::Removed { asset_id } if *asset_id == added.record.id)
    ));
}

#[test]
fn size_policy_enforces_hard_cap_and_flags_soft_caps() {
    let tempdir = TempDir::new().expect("tempdir");
    let limits = AssetLibraryLimits {
        per_asset_soft_cap_bytes: 8,
        library_soft_cap_bytes: 8,
        hard_file_cap_bytes: 16,
        thumbnail_size: 32,
    };
    let mut library =
        AssetLibrary::open_with_limits(tempdir.path().join("assets"), limits).expect("open");
    let bytes = png_bytes([1, 2, 3, 255]);

    let error = library
        .add_bytes(&bytes, AssetUploadOptions::new("too-large.png"))
        .expect_err("hard cap rejects");
    assert!(format!("{error}").contains("hard cap"));

    let limits = AssetLibraryLimits {
        hard_file_cap_bytes: 4096,
        ..limits
    };
    let mut library =
        AssetLibrary::open_with_limits(tempdir.path().join("assets-soft"), limits).expect("open");
    let added = library
        .add_bytes(&bytes, AssetUploadOptions::new("soft.png"))
        .expect("soft cap accepts");
    assert_eq!(added.record.warnings.len(), 2);
}

#[test]
fn stream_url_hint_accepts_public_http_sources() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let mut options = AssetUploadOptions::new("camera.stream");
    options.type_hint = Some(AssetTypeHint::Stream);

    let added = library
        .add_bytes(b"https://1.1.1.1/live.m3u8\n", options)
        .expect("stream URL asset should upload");

    assert_eq!(
        added.record.mime_type,
        "application/vnd.hypercolor.stream-url"
    );
}

#[test]
fn stream_url_hint_rejects_private_network_sources() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let mut options = AssetUploadOptions::new("local.stream");
    options.type_hint = Some(AssetTypeHint::Stream);

    let error = library
        .add_bytes(b"http://192.168.1.10/live.m3u8\n", options)
        .expect_err("private stream URL should reject");

    assert!(format!("{error}").contains("unsupported"));
}

#[test]
fn stream_url_hint_accepts_configured_private_network_sources() {
    let tempdir = TempDir::new().expect("tempdir");
    let policy = StreamUrlPolicy::from_private_network_allowlist(["192.168.1.0/24", "fd00::/8"]);
    let mut library =
        AssetLibrary::open_with_stream_url_policy(tempdir.path().join("assets"), policy)
            .expect("open library");
    let mut options = AssetUploadOptions::new("local.stream");
    options.type_hint = Some(AssetTypeHint::Stream);

    let added = library
        .add_bytes(b"http://192.168.1.10/live.m3u8\n", options)
        .expect("configured private stream URL should upload");

    assert_eq!(
        added.record.mime_type,
        "application/vnd.hypercolor.stream-url"
    );
    assert_eq!(
        stream_url_from_bytes_with_policy(
            b"http://[fd00::42]/live.m3u8\n",
            library.stream_url_policy()
        ),
        Some("http://[fd00::42]/live.m3u8".to_owned())
    );
}

#[test]
fn stream_url_hint_rejects_localhost_sources() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let mut options = AssetUploadOptions::new("localhost.stream");
    options.type_hint = Some(AssetTypeHint::Stream);

    let error = library
        .add_bytes(b"http://localhost:8080/live.m3u8\n", options)
        .expect_err("localhost stream URL should reject");

    assert!(format!("{error}").contains("unsupported"));
}

#[test]
fn stream_url_hint_rejects_ipv4_mapped_ipv6_private_sources() {
    let tempdir = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(tempdir.path().join("assets")).expect("open library");
    let mut options = AssetUploadOptions::new("mapped.stream");
    options.type_hint = Some(AssetTypeHint::Stream);

    let error = library
        .add_bytes(b"http://[::ffff:192.168.1.10]/live.m3u8\n", options)
        .expect_err("IPv4-mapped private source should reject");

    assert!(format!("{error}").contains("unsupported"));
}

#[test]
fn stream_url_hint_matches_mapped_ipv6_exact_allowlist_entries() {
    let tempdir = TempDir::new().expect("tempdir");
    let policy = StreamUrlPolicy::from_private_network_allowlist(["::ffff:192.168.1.10"]);
    let mut library =
        AssetLibrary::open_with_stream_url_policy(tempdir.path().join("assets"), policy)
            .expect("open library");
    let mut options = AssetUploadOptions::new("mapped-allowlist.stream");
    options.type_hint = Some(AssetTypeHint::Stream);

    let added = library
        .add_bytes(b"http://192.168.1.10/live.m3u8\n", options)
        .expect("plain IPv4 source should match a mapped-IPv6 exact allowlist entry");

    assert_eq!(
        added.record.mime_type,
        "application/vnd.hypercolor.stream-url"
    );
}

#[test]
fn portable_import_preserves_ids_and_shared_content_across_reopen_and_removal() {
    use hypercolor_types::asset::AssetId;
    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("open library");
    let bytes = png_bytes([30, 60, 90, 255]);
    let a = AssetId::new();
    let b = AssetId::new();
    library
        .import_bytes(a, &bytes, AssetUploadOptions::new("A"))
        .expect("restore first identity");
    library
        .import_bytes(b, &bytes, AssetUploadOptions::new("B"))
        .expect("restore second identity");
    let repeated = library
        .import_bytes(a, &bytes, AssetUploadOptions::new("A"))
        .expect("repeat restore");
    assert!(repeated.events.is_empty());
    assert_eq!(library.records().len(), 2);
    let object = library
        .object_path_for_hash(&AssetLibrary::hash_bytes(&bytes))
        .expect("object path");
    drop(library);
    let mut reopened = AssetLibrary::open(root.path()).expect("reopen");
    reopened
        .rebuild_index_from_objects()
        .expect("reconcile aliases");
    assert!(reopened.contains(a));
    assert!(reopened.contains(b));
    reopened.remove(a).expect("remove first identity");
    assert!(object.exists());
    assert!(reopened.contains(b));
    reopened.remove(b).expect("remove last identity");
    assert!(!object.exists());
}

#[test]
fn portable_import_refuses_conflicting_identity_without_changing_content() {
    use hypercolor_types::asset::AssetId;
    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("open library");
    let id = AssetId::new();
    let bytes = png_bytes([30, 60, 90, 255]);
    let first = library
        .import_bytes(id, &bytes, AssetUploadOptions::new("Original"))
        .expect("restore asset");
    let other = png_bytes([250, 60, 90, 255]);
    assert!(
        matches!(library.import_bytes(id, &other, AssetUploadOptions::new("Conflict")), Err(hypercolor_core::asset::AssetLibraryError::IdentityConflict(conflict)) if conflict == id)
    );
    assert_eq!(library.get(id), Some(&first.record));
    assert_eq!(library.records().len(), 1);
}

#[test]
fn staged_lottie_scans_escaped_and_duplicate_keys_across_large_strings() {
    use std::io::Write;

    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("open");
    let mut spool = tempfile::NamedTempFile::new_in(root.path()).expect("stage");
    spool.write_all(b"{\"").expect("start");
    spool.write_all(&vec![b'x'; 256 * 1024]).expect("long name");
    spool
        .write_all(br#"":"payload","\u0076":1,"v":2,"\u006cayers":[]}"#)
        .expect("fields");
    let record = StagedAssetUpload::prepare(
        spool,
        AssetUploadOptions::new("motion.json"),
        library.limits(),
        library.stream_url_policy(),
    )
    .and_then(|upload| upload.publish(&mut library))
    .expect("recognized Lottie")
    .record;
    assert_eq!(record.mime_type, "application/json");
}

#[test]
fn staged_upload_refuses_malformed_json_and_releases_the_spool() {
    use std::io::Write;

    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("open");
    let mut spool = tempfile::NamedTempFile::new_in(root.path()).expect("stage");
    spool
        .write_all(b"{\"layers\": [], \"v\": \"\xff\"}")
        .expect("write invalid UTF-8");
    let path = spool.path().to_owned();
    let mut options = AssetUploadOptions::new("motion.json");
    options.type_hint = Some(AssetTypeHint::Lottie);
    let result = StagedAssetUpload::prepare(
        spool,
        options,
        library.limits(),
        library.stream_url_policy(),
    )
    .and_then(|upload| upload.publish(&mut library));
    assert!(matches!(
        result,
        Err(AssetLibraryError::UnsupportedMediaType { .. })
    ));
    assert!(!path.exists());
    assert!(library.records().is_empty());
}

#[test]
fn staged_stream_descriptors_have_a_separate_text_limit() {
    use std::io::Write;
    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("open");
    let mut options = AssetUploadOptions::new("camera.stream");
    options.type_hint = Some(AssetTypeHint::Stream);
    for (length, accepted) in [(1024 * 1024, true), (1024 * 1024 + 1, false)] {
        let mut spool = tempfile::NamedTempFile::new_in(root.path()).expect("stage");
        spool.write_all(b"https://1.1.1.1/video\n").expect("URL");
        spool.write_all(&vec![b' '; length - 22]).expect("padding");
        assert_eq!(
            StagedAssetUpload::prepare(
                spool,
                options.clone(),
                library.limits(),
                library.stream_url_policy()
            )
            .and_then(|upload| upload.publish(&mut library))
            .is_ok(),
            accepted
        );
    }
}

#[test]
fn staged_photos_keep_dimensions_and_previews_with_trailing_data() {
    use image::DynamicImage;

    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("library");
    for (image, format) in [
        (DynamicImage::new_rgb8(5, 7), ImageFormat::Jpeg),
        (DynamicImage::new_luma8(5, 7), ImageFormat::Jpeg),
        (DynamicImage::new_rgba8(5, 7), ImageFormat::WebP),
    ] {
        let mut spool = tempfile::NamedTempFile::new_in(root.path()).expect("spool");
        image.write_to(spool.as_file_mut(), format).expect("encode");
        spool.as_file().set_len(2 * 1024 * 1024).expect("pad image");
        let record = StagedAssetUpload::prepare(
            spool,
            AssetUploadOptions::new("photo"),
            library.limits(),
            library.stream_url_policy(),
        )
        .and_then(|upload| upload.publish(&mut library))
        .expect("upload image")
        .record;
        assert_eq!(record.intrinsic_width, Some(5));
        assert_eq!(record.intrinsic_height, Some(7));
        assert_eq!(record.scan_status, AssetScanStatus::Ready);
        assert!(library.thumbnail_path(record.id).is_file());
    }
}

/// An animated upload records how many frames it holds and how long one
/// run of them lasts, whichever way it reaches the library.
#[test]
fn animated_uploads_record_their_frames_and_duration() {
    use std::io::Write as _;

    let gif = |tint: u8| {
        let mut bytes = Vec::new();
        {
            let mut encoder =
                gif::Encoder::new(&mut bytes, 1, 1, &[]).expect("test GIF encoder should start");
            for shade in [10, 20, 30] {
                let mut pixels = vec![shade, tint, 0, 255];
                let mut frame = gif::Frame::from_rgba_speed(1, 1, &mut pixels, 10);
                frame.delay = 4;
                encoder.write_frame(&frame).expect("test GIF frame");
            }
        }
        bytes
    };
    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("library");

    let direct = library
        .add_bytes(&gif(1), AssetUploadOptions::new("direct.gif"))
        .expect("upload GIF")
        .record;
    let mut spool = tempfile::NamedTempFile::new_in(root.path()).expect("spool");
    spool.write_all(&gif(2)).expect("write GIF");
    let staged = StagedAssetUpload::prepare(
        spool,
        AssetUploadOptions::new("staged.gif"),
        library.limits(),
        library.stream_url_policy(),
    )
    .and_then(|upload| upload.publish(&mut library))
    .expect("upload staged GIF")
    .record;
    let still = library
        .add_bytes(
            &png_bytes([1, 2, 3, 255]),
            AssetUploadOptions::new("still.png"),
        )
        .expect("upload PNG")
        .record;

    for record in [&direct, &staged] {
        assert_eq!(record.mime_type, "image/gif");
        assert_eq!(record.frame_count, Some(3));
        assert_eq!(record.duration_us, Some(120_000));
    }
    assert_eq!((still.frame_count, still.duration_us), (None, None));

    // A library stored before uploads recorded this reads it when opened.
    drop(library);
    let index_path = root.path().join("index.json");
    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&index_path).expect("read index"))
            .expect("parse index");
    for record in index["records"].as_array_mut().expect("index records") {
        record["frame_count"] = serde_json::Value::Null;
        record["duration_us"] = serde_json::Value::Null;
    }
    std::fs::write(
        &index_path,
        serde_json::to_vec(&index).expect("encode index"),
    )
    .expect("write index");

    let reopened = AssetLibrary::open(root.path()).expect("reopen library");
    for id in [direct.id, staged.id] {
        let record = reopened.get(id).expect("stored GIF");
        assert_eq!(record.frame_count, Some(3));
        assert_eq!(record.duration_us, Some(120_000));
    }
    let record = reopened.get(still.id).expect("stored PNG");
    assert_eq!((record.frame_count, record.duration_us), (None, None));
}

#[test]
fn staged_lottie_hint_takes_precedence_over_a_binary_marker() {
    use std::io::Write;
    let root = TempDir::new().expect("tempdir");
    let mut library = AssetLibrary::open(root.path()).expect("library");
    let mut spool = tempfile::NamedTempFile::new_in(root.path()).expect("spool");
    spool.write_all(br#""abcftypabcd""#).expect("JSON string");
    let mut options = AssetUploadOptions::new("animation");
    options.type_hint = Some(AssetTypeHint::Lottie);
    let record = StagedAssetUpload::prepare(
        spool,
        options,
        library.limits(),
        library.stream_url_policy(),
    )
    .and_then(|upload| upload.publish(&mut library))
    .expect("hinted JSON")
    .record;
    assert_eq!(record.mime_type, "application/json");
}
