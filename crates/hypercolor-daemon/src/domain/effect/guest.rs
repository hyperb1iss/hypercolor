//! Effects from agents that reach this computer from outside.
//!
//! The sandbox keeps every page off the network until its owner allows it.
//! What is left is what a page could tell the agent that wrote it, through
//! its console or the canvas, and what it could do to the owner's own
//! effects. So a guest's page gets a folder of its own, reads nothing
//! private, and takes no other effect's place.

use std::path::{Path, PathBuf};

use hypercolor_core::effect::{describe_html_effect, parse_html_effect_metadata};
use hypercolor_types::effect::{EffectMetadata, EffectSource};
use hypercolor_types::effect_network::PrivateInput;

/// Who installs an effect, or asks what effects printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectAuthor {
    /// Somebody on this computer or holding its control key.
    Owner,
    /// An agent let in from outside, whose words may not be its own.
    Guest,
}

/// Pages load files only from their own folder, so a guest's page can read
/// other guests' pages and nothing of the owner's.
pub(crate) fn guest_effects_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("effects").join("user").join("agents")
}

/// Whether a guest installed this effect.
#[must_use]
pub fn is_guest_effect(data_dir: &Path, metadata: &EffectMetadata) -> bool {
    matches!(&metadata.source, EffectSource::Html { path } if is_guest_page(data_dir, path))
}

pub(crate) fn is_guest_page(data_dir: &Path, page: &Path) -> bool {
    resolved(page).starts_with(resolved(&guest_effects_dir(data_dir)))
}

fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Why a guest may not install this page at `path`; empty when it may.
///
/// Judged by what the loader would register, so a page cannot say one thing
/// here and another once it is installed.
pub(crate) fn guest_refusals(path: &Path, html: &str) -> Vec<String> {
    const OWNER_ONLY: &str = "Only the owner can install a page that does.";
    // Asked first, because a build without Servo skips such a page and would
    // give no reason.
    if parse_html_effect_metadata(html).builtin_id.is_some() {
        return vec!["It declares a builtin-id, which only built-in effects have".to_owned()];
    }
    let metadata = match describe_html_effect(path, html) {
        Ok(Some(metadata)) => metadata,
        Ok(None) => return vec!["The page is not an effect of its own".to_owned()],
        Err(error) => return vec![error.message],
    };

    let mut refusals = Vec::new();
    if !metadata.network.is_empty() {
        let sites: Vec<_> = metadata
            .network
            .sites
            .iter()
            .map(ToString::to_string)
            .collect();
        refusals.push(format!(
            "It asks for network access to {}. {OWNER_ONLY}",
            sites.join(", ")
        ));
    }
    refusals.extend(metadata.private_inputs().into_iter().filter_map(|input| {
        let reads = match input {
            PrivateInput::Keyboard => {
                "keys and the pointer (input-reactive, or category interactive)"
            }
            PrivateInput::Screen => "the screen (screen-reactive)",
            PrivateInput::Media => "what is playing (data source media)",
            // Sound reaches a page as levels and bands, which any agent let
            // in can already read.
            PrivateInput::Audio => return None,
        };
        Some(format!("It reads {reads}. {OWNER_ONLY}"))
    }));
    refusals
}
