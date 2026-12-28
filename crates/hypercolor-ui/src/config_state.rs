use std::collections::HashMap;

use hypercolor_types::config::HypercolorConfig;
use hypercolor_types::config_registry::{ApplyPolicy, ConfigKeySchemaEntry, Protection};
use leptos::prelude::*;

use crate::api::ApiError;

#[derive(Clone, Copy)]
pub struct ConfigContext {
    pub config: ReadSignal<Option<HypercolorConfig>>,
    pub set_config: WriteSignal<Option<HypercolorConfig>>,
    /// Why the last load failed, until one succeeds. Meaningful while
    /// `config` is still empty.
    pub load_error: Signal<Option<String>>,
    pub refresh: Callback<()>,
    pub audio_enabled: Memo<bool>,
}

/// The daemon's config key registry, read once per connection from
/// `GET /api/v1/config/schema`. Every live/restart affordance in the
/// settings surface derives from it rather than from a hand mirror.
#[derive(Clone, Copy)]
pub struct ConfigSchemaContext {
    pub entries: Signal<Vec<ConfigKeySchemaEntry>>,
}

impl ConfigSchemaContext {
    /// Whether a change to `key` only takes effect at the next daemon
    /// start. False while the schema is still in flight, so a badge
    /// appears once the answer is known rather than guessed.
    #[must_use]
    pub fn requires_restart(&self, key: &str) -> bool {
        self.entries
            .with(|entries| schema_requires_restart(entries, key))
    }

    /// Whether the daemon only accepts a write to `key` from a session
    /// that holds a capture credential. False while the schema is still
    /// in flight, so nothing locks on a guess.
    #[must_use]
    pub fn requires_protected_control(&self, key: &str) -> bool {
        self.entries
            .with(|entries| schema_requires_protected_control(entries, key))
    }
}

/// Whether the schema classifies `key` as boot-frozen.
#[must_use]
pub fn schema_requires_restart(entries: &[ConfigKeySchemaEntry], key: &str) -> bool {
    schema_entry_for(entries, key).is_some_and(|entry| matches!(entry.apply, ApplyPolicy::Restart))
}

/// Whether the schema says a write to `key` needs a capture credential.
///
/// Mirrors the daemon's rule over the wire projection: a `tree` entry
/// protects every key under it, and a `section_root` entry protects only
/// a write that addresses the entry itself, so the open leaves of a
/// section whose whole-section write is protected stay open.
#[must_use]
pub fn schema_requires_protected_control(entries: &[ConfigKeySchemaEntry], key: &str) -> bool {
    schema_entry_for(entries, key).is_some_and(|entry| match entry.protection {
        Protection::Open => false,
        Protection::Tree => true,
        Protection::SectionRoot => {
            key == entry.pattern.strip_suffix(".*").unwrap_or(&entry.pattern)
        }
    })
}

/// The most specific schema entry covering `key`.
///
/// Mirrors the daemon's lookup over the wire projection: the deepest
/// matching pattern wins, so an exact key beats the section it sits in,
/// and the `*` catch-all is the last resort. Depth alone settles it
/// because each root — section or `root.*` namespace — appears once.
#[must_use]
pub fn schema_entry_for<'a>(
    entries: &'a [ConfigKeySchemaEntry],
    key: &str,
) -> Option<&'a ConfigKeySchemaEntry> {
    entries
        .iter()
        .filter_map(|entry| pattern_specificity(&entry.pattern, key).map(|rank| (rank, entry)))
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, entry)| entry)
}

/// How specifically `pattern` covers `key`, or `None` when it does not.
/// Deeper patterns win; the catch-all sits below every named pattern.
fn pattern_specificity(pattern: &str, key: &str) -> Option<usize> {
    if pattern == "*" {
        return Some(0);
    }

    let root = pattern.strip_suffix(".*").unwrap_or(pattern);
    if key == root
        || key
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('.'))
    {
        return Some(root.split('.').count());
    }
    None
}

#[derive(Debug, Default)]
pub struct ConfigApplyTracker {
    next_generation: u64,
    current: HashMap<String, u64>,
}

impl ConfigApplyTracker {
    pub fn begin(&mut self, key: &str) -> u64 {
        self.next_generation = self
            .next_generation
            .checked_add(1)
            .expect("config apply generation exhausted");
        self.current.insert(key.to_owned(), self.next_generation);
        self.next_generation
    }

    pub fn finish_if_current(&mut self, key: &str, generation: u64) -> bool {
        if self.current.get(key).copied() != Some(generation) {
            return false;
        }
        self.current.remove(key);
        true
    }
}

#[must_use]
pub fn config_key_value(config: &HypercolorConfig, key: &str) -> Option<serde_json::Value> {
    let root = serde_json::to_value(config).ok()?;
    key.split('.')
        .try_fold(&root, |cursor, part| cursor.get(part))
        .cloned()
}

pub fn apply_config_key(config: &mut HypercolorConfig, key: &str, value: &serde_json::Value) {
    let Ok(mut root) = serde_json::to_value(&*config) else {
        return;
    };

    let parts: Vec<&str> = key.split('.').collect();
    if parts.is_empty() {
        return;
    }

    let (parents, leaf) = parts.split_at(parts.len() - 1);
    let mut cursor = &mut root;
    for &part in parents {
        let Some(obj) = cursor.as_object_mut() else {
            return;
        };
        cursor = obj
            .entry(part.to_owned())
            .or_insert_with(|| serde_json::json!({}));
    }

    if let Some(obj) = cursor.as_object_mut() {
        obj.insert(leaf[0].to_owned(), value.clone());
    }

    if let Ok(updated) = serde_json::from_value(root) {
        *config = updated;
    }
}

// ── Refused writes ──────────────────────────────────────────────────────────

/// A name for the setting behind `key`, for messages about it.
///
/// The name is the row's own label, with its subject added where the label
/// only makes sense beside its neighbours ("Smoothing" on its own could be
/// sound or screen). A key no row names reads as its words, with the
/// section's own name dropped from a leaf that repeats it.
#[must_use]
pub fn config_setting_label(key: &str) -> String {
    let named = match key {
        "audio" => "The Audio section",
        "audio.enabled" => "Audio capture",
        "audio.device" => "Audio source",
        "audio.smoothing" => "Audio smoothing",
        "audio.noise_gate" => "Quiet cutoff",
        "audio.beat_sensitivity" => "Beat threshold",
        "audio.fft_size" => "Pitch detail",
        "capture" => "The Screen capture section",
        "capture.enabled" => "Screen capture",
        "capture.source" => "Captured monitor",
        "capture.calibration" => "Capture calibration",
        "capture.smoothing" => "Screen color response",
        "capture.saturation" => "Screen color saturation",
        "capture.brightness" => "Screen color brightness",
        "capture.gamma" => "Screen color gamma",
        "capture.capture_fps" => "Screen updates",
        "capture.letterbox" => "Ignore black bars",
        "capture.letterbox_threshold" => "Black bar cutoff",
        "capture.scene_cut_threshold" => "Hard cut threshold",
        "capture.grid_cols" => "Color areas across",
        "capture.grid_rows" => "Color areas down",
        "input" => "The Keyboard and mouse section",
        "input.enabled" => "Keyboard and mouse input",
        "input.keyboard" => "Keyboard input",
        "input.mouse" => "Mouse input",
        "input.daemon_route" => "What your lights react to",
        "input.preview_route" => "What previews react to",
        "session" => "The Startup, sleep, and lock section",
        "session.enabled" => "React to sleep and lock",
        "session.on_screen_lock" => "When the screen locks",
        "session.screen_lock_brightness" => "Brightness while locked",
        "session.on_suspend" => "When the computer sleeps",
        "session.off_output_behavior" => "Lights that are off",
        "session.off_output_color" => "Color to hold",
        "network.access_mode" => "Who can connect",
        "network.client_scope" => "Which networks",
        "network.allowed_clients" => "Allowed addresses",
        "network.allow_unauthenticated_remote_access" => "Allow without an API key",
        "daemon.listen_scope" | "daemon.listen_address" => "Accept connections from",
        "daemon.port" => "Port",
        "mcp.enabled" => "AI assistants",
        "web.open_browser" => "Open the browser at startup",
        "discovery" => "The Finding devices section",
        "discovery.mdns_enabled" => "Find network lights",
        "discovery.scan_interval_secs" => "Look for new devices every",
        "daemon.target_fps" => "Frame rate",
        "daemon.canvas_width" => "Effect width",
        "daemon.canvas_height" => "Effect height",
        "effect_engine.compositor_acceleration_mode" => "Blend layers with",
        "effect_engine.effect_error_fallback" => "When an effect crashes",
        "effect_engine.extra_effect_dirs" => "Extra effect folders",
        "daemon.log_level" => "Log detail",
        "drivers.openrgb.enabled" => "OpenRGB",
        "drivers.openrgb.ownership.mode" => "Devices for OpenRGB",
        _ => return words_of(key),
    };
    named.to_owned()
}

fn words_of(key: &str) -> String {
    let mut parts = key.split('.');
    let section = parts.next().unwrap_or(key);
    let leaf = parts.next_back().unwrap_or(section);
    let leaf = leaf
        .strip_prefix(section)
        .and_then(|rest| rest.strip_prefix('_'))
        .unwrap_or(leaf);
    let words = if leaf == section {
        section.replace('_', " ")
    } else {
        format!("{} {}", section.replace('_', " "), leaf.replace('_', " "))
    };
    let mut chars = words.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// How a development stack unlocks capture settings in a browser: the
/// dev recipes print a link whose fragment carries the credential. Only
/// debug builds read that fragment, so only they mention it.
pub const DEV_CAPTURE_UNLOCK_HINT: &str =
    "Dev stack: open the protected controls link that just dev prints.";

/// What a config write was trying to do, for the message when it fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigWrite {
    /// Set a key to a new value.
    Change,
    /// Restore a key or section to its default.
    Reset,
}

impl ConfigWrite {
    const fn outcome(self) -> &'static str {
        match self {
            Self::Change => "wasn't changed",
            Self::Reset => "wasn't reset",
        }
    }
}

/// What to tell someone whose write to `key` the daemon refused.
///
/// A capture setting refused for want of a credential gets a sentence
/// about where it can be changed, since the daemon's own wording names
/// machinery a person has no way to act on. Every other refusal carries
/// the daemon's message. `dev_build` adds the one way a development
/// stack hands a browser that credential.
#[must_use]
pub fn config_write_failure_message(
    key: &str,
    write: ConfigWrite,
    error: &ApiError,
    dev_build: bool,
) -> String {
    let label = config_setting_label(key);
    let outcome = write.outcome();
    if is_capture_credential_refusal(key, error) {
        let mut message = format!(
            "{label} {outcome}. Capture settings can only be changed from the Hypercolor app."
        );
        if dev_build {
            message.push(' ');
            message.push_str(DEV_CAPTURE_UNLOCK_HINT);
        }
        return message;
    }

    match error {
        ApiError::Http {
            message: Some(message),
            ..
        } => format!("{label} {outcome}: {message}"),
        other => format!("{label} {outcome}: {other}"),
    }
}

/// Whether `error` is the daemon turning down a capture-setting write
/// because the session holds no capture credential.
///
/// That refusal is a bare 403 on a protected key. A 403 that carries
/// details is some other gate speaking, and its own message names the
/// real cause: a read-only API key sent from another machine is stopped
/// by the tier check before the capture gate runs, with
/// `details.required_tier`, and telling that person to use the app would
/// send them the wrong way.
#[must_use]
pub fn is_capture_credential_refusal(key: &str, error: &ApiError) -> bool {
    let ApiError::Http {
        status: 403,
        details,
        ..
    } = error
    else {
        return false;
    };
    details.as_ref().is_none_or(serde_json::Value::is_null)
        && hypercolor_types::config_registry::requires_protected_control(key)
}

/// Toast the refusal of a write to `key`.
pub fn report_config_write_failure(key: &str, write: ConfigWrite, error: &ApiError) {
    crate::toasts::toast_error(&config_write_failure_message(
        key,
        write,
        error,
        cfg!(debug_assertions),
    ));
}

/// Why this session can't write a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigLock {
    /// The page is a Remote session. Remote reads an installation's
    /// settings and never writes them, whatever the key.
    Installation,
    /// The daemon protects the key and the page has no credential to
    /// present.
    Credential,
}

impl ConfigLock {
    /// The one rule every control that writes config follows. `remote` is
    /// whether the page is a Remote session, `protected` whether the daemon
    /// protects the key, and `may_hold_credential` whether the page has
    /// anything to present for it.
    #[must_use]
    pub const fn decide(remote: bool, protected: bool, may_hold_credential: bool) -> Option<Self> {
        if remote {
            Some(Self::Installation)
        } else if protected && !may_hold_credential {
            Some(Self::Credential)
        } else {
            None
        }
    }
}

/// Why this session can't write `key`, or `None` while it can.
///
/// Read inside a component. The answer follows the daemon connection, so
/// it settles again whenever the socket reopens, which is also when a
/// native shell hands the page its credential. With no schema or socket
/// context a local control stays unlocked and a refusal is reported
/// instead.
#[must_use]
pub fn config_write_lock(key: &str) -> Signal<Option<ConfigLock>> {
    let key = key.to_owned();
    let schema = use_context::<ConfigSchemaContext>();
    let connection_generation =
        use_context::<crate::app::WsContext>().map(|ws| ws.connection_generation);
    Signal::derive(move || {
        if let Some(connection_generation) = connection_generation {
            connection_generation.track();
        }
        ConfigLock::decide(
            crate::remote_bridge::is_available(),
            schema.is_some_and(|schema| schema.requires_protected_control(&key)),
            crate::api::client::may_hold_protected_control(),
        )
    })
}

/// What a group of settings says, once, while only the installation can
/// change them.
pub const INSTALLATION_LOCK_NOTICE: &str = "Change these on the installation itself.";

/// The line a settings section shows above its locked rows. `subject`
/// starts the sentence ("Screen capture settings"), and `dev_build` adds
/// the same hint the refusal toast carries, since a locked row never
/// reaches that toast.
#[must_use]
pub fn capture_lock_notice(subject: &str, dev_build: bool) -> String {
    let mut notice =
        format!("{subject} are locked in this browser. Change them from the Hypercolor app.");
    if dev_build {
        notice.push(' ');
        notice.push_str(DEV_CAPTURE_UNLOCK_HINT);
    }
    notice
}
