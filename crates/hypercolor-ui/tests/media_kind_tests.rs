//! Contract tests for the leptos-free media-kind vocabulary.

use hypercolor_ui::components::media_kind::{
    KINDS, file_count_label, format_bytes, format_timecode, kind_accent, kind_filter_label,
    kind_from_mime, kind_has_thumbnail, kind_label, media_summary,
};

#[test]
fn kind_from_mime_classifies_each_family() {
    assert_eq!(kind_from_mime("image/png", "a.png"), "image");
    assert_eq!(kind_from_mime("image/jpeg", "a.jpg"), "image");
    assert_eq!(kind_from_mime("image/webp", "a.webp"), "image");
    // GIF is its own kind, distinct from still images.
    assert_eq!(kind_from_mime("image/gif", "a.gif"), "gif");
    assert_eq!(kind_from_mime("video/mp4", "a.mp4"), "video");
    assert_eq!(kind_from_mime("video/webm", "a.webm"), "video");
    assert_eq!(kind_from_mime("application/json", "a.json"), "lottie");
    assert_eq!(kind_from_mime("application/octet-stream", "x.bin"), "other");
}

#[test]
fn kind_from_mime_falls_back_to_filename_for_lottie() {
    // A lottie uploaded without a JSON mime still resolves by extension.
    assert_eq!(
        kind_from_mime("application/octet-stream", "spinner.json"),
        "lottie"
    );
    assert_eq!(kind_from_mime("", "ANIMATION.JSON"), "lottie");
}

#[test]
fn kind_from_mime_is_case_insensitive() {
    assert_eq!(kind_from_mime("IMAGE/PNG", "A.PNG"), "image");
    assert_eq!(kind_from_mime("Video/MP4", "A.MP4"), "video");
}

#[test]
fn kind_accent_matches_category_color_map() {
    assert_eq!(kind_accent("image"), "128, 255, 234");
    assert_eq!(kind_accent("gif"), "255, 106, 193");
    assert_eq!(kind_accent("video"), "130, 170, 255");
    assert_eq!(kind_accent("lottie"), "80, 250, 123");
    assert_eq!(kind_accent("other"), "139, 133, 160");
    assert_eq!(kind_accent("unknown-kind"), "139, 133, 160");
}

#[test]
fn kind_label_is_human_readable() {
    assert_eq!(kind_label("image"), "Image");
    assert_eq!(kind_label("gif"), "GIF");
    assert_eq!(kind_label("video"), "Video");
    assert_eq!(kind_label("lottie"), "Lottie");
    assert_eq!(kind_label("other"), "File");
}

#[test]
fn only_image_families_have_thumbnails() {
    assert!(kind_has_thumbnail("image"));
    assert!(kind_has_thumbnail("gif"));
    // The daemon cannot decode these, so the card draws a placeholder.
    assert!(!kind_has_thumbnail("video"));
    assert!(!kind_has_thumbnail("lottie"));
    assert!(!kind_has_thumbnail("other"));
}

#[test]
fn format_bytes_scales_units() {
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(1024), "1.0 KB");
    assert_eq!(format_bytes(1_572_864), "1.5 MB");
    assert_eq!(format_bytes(3_221_225_472), "3.0 GB");
}

#[test]
fn format_timecode_formats_minutes_and_seconds() {
    assert_eq!(format_timecode(0.0), "0:00");
    assert_eq!(format_timecode(9.0), "0:09");
    assert_eq!(format_timecode(65.4), "1:05");
    assert_eq!(format_timecode(600.0), "10:00");
}

#[test]
fn format_timecode_guards_unloaded_media_duration() {
    // A media element reports NaN/Infinity for `duration` before metadata
    // loads, and seeking can momentarily produce a negative — all clamp to 0.
    assert_eq!(format_timecode(f64::NAN), "0:00");
    assert_eq!(format_timecode(f64::INFINITY), "0:00");
    assert_eq!(format_timecode(-3.0), "0:00");
}

#[test]
fn every_kind_has_its_own_filter_label() {
    let labels: std::collections::BTreeSet<_> =
        KINDS.iter().map(|kind| kind_filter_label(kind)).collect();
    assert_eq!(labels.len(), KINDS.len());
}

#[test]
fn file_count_says_what_a_filter_hides_and_counts_one_file_as_one() {
    assert_eq!(file_count_label(12, 12), "12 files");
    assert_eq!(file_count_label(3, 12), "3 of 12 files");
    assert_eq!(file_count_label(1, 1), "1 file");
    assert_eq!(file_count_label(0, 1), "0 of 1 file");
}

#[test]
fn a_summary_leaves_out_what_is_not_known() {
    assert_eq!(
        media_summary("video", Some(12.4), Some((1920, 1080))),
        "Video \u{00b7} 0:12 \u{00b7} 1920\u{00d7}1080"
    );
    assert_eq!(
        media_summary("image", None, Some((512, 512))),
        "Image \u{00b7} 512\u{00d7}512"
    );
    assert_eq!(media_summary("video", None, None), "Video");
    assert_eq!(media_summary("video", Some(f64::NAN), None), "Video");
}
