//! What the Media page tells people about a file, and about a refusal.

use hypercolor_ui::api::ApiError;
use hypercolor_ui::components::media_detail::{parse_tags, show_failure_text};

fn refusal(message: &str, details: Option<serde_json::Value>) -> ApiError {
    ApiError::Http {
        status: 422,
        code: Some("validation_error".to_owned()),
        message: Some(message.to_owned()),
        details,
    }
}

#[test]
fn a_refusal_reads_as_the_daemon_s_sentence_without_the_status_code() {
    let error = refusal("Unsupported file type", None);
    assert_eq!(error.plain_message(), "Unsupported file type");
    assert_eq!(show_failure_text(&error), "Unsupported file type");
}

#[test]
fn a_daemon_that_never_answered_is_said_plainly() {
    let error = ApiError::Network("Failed to fetch".to_owned());
    assert!(!error.plain_message().contains("fetch"));
}

#[test]
fn the_video_limit_says_what_to_do_about_it() {
    let error = refusal(
        "Scene exceeds media producer caps: video producers 3/2",
        Some(serde_json::json!({
            "caps": { "video": 2, "livestream": 0 },
            "counts": { "video": 3, "livestream": 0 },
        })),
    );
    let text = show_failure_text(&error);
    assert!(text.contains("Studio"), "{text}");
    assert!(!text.contains("producer"), "{text}");
}

#[test]
fn tags_drop_blanks_and_the_space_around_them() {
    assert_eq!(parse_tags(" calm , night ,, "), ["calm", "night"]);
    assert!(parse_tags("  ").is_empty());
}

/// The daemon answers with every limit, so the ones that hold are in there
/// beside the one that was passed.
#[test]
fn a_livestream_limit_does_not_talk_about_videos() {
    let error = refusal(
        "Scene exceeds media producer caps: livestream producers 1/0",
        Some(serde_json::json!({
            "caps": { "video": 2, "livestream": 0 },
            "counts": { "video": 1, "livestream": 1 },
        })),
    );
    let text = show_failure_text(&error);
    assert!(!text.contains("many videos"), "{text}");
    assert_eq!(text, error.plain_message());
}
