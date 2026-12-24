//! HTML effect discovery and registry loading.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tracing::{debug, warn};
use uuid::Uuid;

use hypercolor_color::LinearRgba;
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{
    ControlDefinition, ControlKind, ControlType, EffectId, EffectMetadata, EffectSource,
    EffectState, PresetTemplate,
};
use hypercolor_types::effect_network::EffectNetwork;
use hypercolor_types::viewport::ViewportRect;

use super::meta_parser::{
    HtmlControlKind, HtmlControlMetadata, HtmlPresetMetadata, parse_html_effect_metadata,
};
use super::paths::bundled_effects_root;
use super::{EffectEntry, EffectRegistry};
use crate::effect::builtin::builtin_effect_stable_id;

const HTML_EXTENSION: &str = "html";
const NATIVE_SCREEN_CAST_BUILTIN_ID: &str = "screen_cast";

pub(super) struct HtmlEffectFile {
    pub(super) entry: Option<EffectEntry>,
    pub(super) legacy_effect_ids: Vec<(EffectId, EffectId)>,
    pub(super) imported: bool,
}

/// Discovery error for a single file/path during HTML scanning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtmlDiscoveryError {
    pub path: PathBuf,
    pub message: String,
}

/// Summary report for one HTML discovery pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HtmlDiscoveryReport {
    pub scanned_files: usize,
    pub loaded_effects: usize,
    pub replaced_effects: usize,
    pub skipped_files: usize,
    pub errors: Vec<HtmlDiscoveryError>,
    /// Path-derived IDs that persisted documents must replace before use.
    pub legacy_effect_ids: HashMap<EffectId, EffectId>,
}

impl HtmlDiscoveryReport {
    /// Number of files that failed to parse/load.
    #[must_use]
    pub fn failed_files(&self) -> usize {
        self.errors.len()
    }
}

/// Returns the default effect search roots plus any extra config roots.
///
/// Search order:
/// 1. Bundled effects (`$XDG_DATA_HOME/hypercolor/effects/bundled/` or repo `effects/`)
/// 2. User effects (`$XDG_DATA_HOME/hypercolor/effects/user/`)
/// 3. Any extra directories from `[effect_engine] extra_effect_dirs` in config
#[must_use]
pub fn default_effect_search_paths(extra_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let bundled = bundled_effects_root();
    let user = super::paths::user_effects_dir();

    let mut deduped = Vec::new();
    let mut seen = HashSet::new();

    for path in [bundled, user]
        .into_iter()
        .chain(extra_dirs.iter().cloned())
    {
        let normalized = normalize_path(&path);
        if seen.insert(normalized) {
            deduped.push(path);
        }
    }

    deduped
}

/// Scan HTML effects under `search_paths` and register them into `registry`.
#[must_use]
pub fn register_html_effects(
    registry: &mut EffectRegistry,
    search_paths: &[PathBuf],
) -> HtmlDiscoveryReport {
    register_html_effects_stepped(registry, search_paths, |_, work| work())
}

/// Scan and register like [`register_html_effects`], running each unit of
/// work through `step`.
///
/// `step` receives the path being worked on (an effect root while it is
/// listed, then each effect file while it is read and registered) and must
/// call the work exactly once. A caller that reports startup progress
/// wraps the call, so a large library on a slow disk advances one file at
/// a time.
#[must_use]
pub fn register_html_effects_stepped(
    registry: &mut EffectRegistry,
    search_paths: &[PathBuf],
    mut step: impl FnMut(&Path, &mut dyn FnMut()),
) -> HtmlDiscoveryReport {
    let mut report = HtmlDiscoveryReport::default();
    let mut visited_files = HashSet::new();

    for root in search_paths {
        if !root.exists() {
            debug!(path = %root.display(), "Skipping missing HTML effect root");
            continue;
        }

        let mut listing = None;
        step(root, &mut || listing = Some(collect_html_files(root)));
        let files = match listing {
            Some(Ok(files)) => files,
            Some(Err(error)) => {
                report.errors.push(HtmlDiscoveryError {
                    path: root.clone(),
                    message: format!("failed to scan directory: {error}"),
                });
                continue;
            }
            None => continue,
        };

        for file in files {
            step(&file, &mut || {
                register_html_effect_file(registry, &mut report, &mut visited_files, &file);
            });
        }
    }

    if report.failed_files() > 0 {
        for failure in &report.errors {
            warn!(
                path = %failure.path.display(),
                error = %failure.message,
                "Failed to load HTML effect"
            );
        }
    }

    report
}

fn register_html_effect_file(
    registry: &mut EffectRegistry,
    report: &mut HtmlDiscoveryReport,
    visited_files: &mut HashSet<PathBuf>,
    file: &Path,
) {
    report.scanned_files += 1;

    let normalized = if super::bundle::is_manifest(file) {
        match super::bundle::html_effect_bundle(file) {
            Ok(Some(bundle)) => bundle.entrypoint,
            Ok(None) => normalize_path(file),
            Err(error) => {
                report.errors.push(error);
                return;
            }
        }
    } else {
        normalize_path(file)
    };
    if !visited_files.insert(normalized) {
        report.skipped_files += 1;
        return;
    }

    let loaded = match inspect_html_effect_file(file) {
        Ok(loaded) => loaded,
        Err(error) => {
            report.errors.push(error);
            return;
        }
    };

    let Some(entry) = loaded.entry else {
        registry.remove_by_source_path(file);
        report
            .legacy_effect_ids
            .extend(registered_migrations(registry, loaded.legacy_effect_ids));
        report.skipped_files += 1;
        return;
    };

    if let Err(error) = validate_imported_identity(registry, &entry, loaded.imported) {
        report.errors.push(error);
        return;
    }

    let canonical_id = entry.metadata.id;
    for (legacy_id, migration_target) in loaded.legacy_effect_ids {
        debug_assert_eq!(migration_target, canonical_id);
        report.legacy_effect_ids.insert(legacy_id, migration_target);
    }

    registry.remove_by_source_path_except(&entry.source_path, Some(canonical_id));
    if registry.register(entry).is_some() {
        report.replaced_effects += 1;
    } else {
        report.loaded_effects += 1;
    }
}

pub(super) fn validate_imported_identity(
    registry: &EffectRegistry,
    entry: &EffectEntry,
    imported: bool,
) -> Result<(), HtmlDiscoveryError> {
    if imported
        && registry.get(&entry.metadata.id).is_some_and(|existing| {
            normalize_path(&existing.source_path) != entry.source_path
                && !super::bundle::html_effect_bundle(&existing.source_path).is_ok_and(|bundle| {
                    bundle.is_some_and(|bundle| bundle.entrypoint == entry.source_path)
                })
        })
    {
        return Err(HtmlDiscoveryError {
            path: entry.source_path.clone(),
            message: "imported effect identity is already owned by another source".to_owned(),
        });
    }
    Ok(())
}

pub(super) fn registered_migrations(
    registry: &EffectRegistry,
    migrations: impl IntoIterator<Item = (EffectId, EffectId)>,
) -> HashMap<EffectId, EffectId> {
    migrations
        .into_iter()
        .filter(|(_, canonical_id)| registry.get(canonical_id).is_some())
        .collect()
}

/// Load a single HTML effect file into a registry-ready entry.
pub fn load_html_effect_file(file: &Path) -> Result<Option<EffectEntry>, HtmlDiscoveryError> {
    inspect_html_effect_file(file).map(|loaded| loaded.entry)
}

/// What installing this page at `file` would register, without writing it.
pub fn describe_html_effect(
    file: &Path,
    raw_html: &str,
) -> Result<Option<EffectMetadata>, HtmlDiscoveryError> {
    inspect_html_effect_source(file, raw_html, SystemTime::now())
        .map(|loaded| loaded.entry.map(|entry| entry.metadata))
}

pub(super) fn inspect_html_effect_file(file: &Path) -> Result<HtmlEffectFile, HtmlDiscoveryError> {
    if super::bundle::is_pending(file) {
        return Ok(HtmlEffectFile {
            entry: None,
            legacy_effect_ids: Vec::new(),
            imported: true,
        });
    }
    let bundle_entrypoint = if super::bundle::is_manifest(file) {
        super::bundle::html_effect_bundle(file)?.map(|bundle| bundle.entrypoint)
    } else {
        None
    };
    let file = bundle_entrypoint.as_deref().unwrap_or(file);
    let raw_html = fs::read_to_string(file).map_err(|error| HtmlDiscoveryError {
        path: file.to_path_buf(),
        message: format!("failed to read file: {error}"),
    })?;

    let modified = file
        .metadata()
        .and_then(|metadata| metadata.modified())
        .unwrap_or_else(|_| SystemTime::now());

    inspect_html_effect_source(file, &raw_html, modified)
}

pub(super) fn inspect_html_effect_source(
    file: &Path,
    raw_html: &str,
    modified: SystemTime,
) -> Result<HtmlEffectFile, HtmlDiscoveryError> {
    if super::bundle::is_pending(file) {
        return Ok(HtmlEffectFile {
            entry: None,
            legacy_effect_ids: Vec::new(),
            imported: true,
        });
    }
    let parsed = parse_html_effect_metadata(raw_html);
    let source_path = normalize_path(file);
    let bundle = super::bundle::html_effect_bundle(file)?;
    let imported = bundle.is_some();
    if let Some(bundle) = &bundle {
        if bundle.entrypoint != source_path {
            return Ok(HtmlEffectFile {
                entry: None,
                legacy_effect_ids: Vec::new(),
                imported,
            });
        }
        if parsed.builtin_id.is_some() {
            return Err(HtmlDiscoveryError {
                path: source_path,
                message: "custom bundles cannot declare a native builtin identity".to_owned(),
            });
        }
    }
    let canonical_id = bundle.map_or_else(
        || html_effect_id(&source_path, &parsed),
        |bundle| bundle.manifest.id,
    );
    let legacy_effect_ids = html_effect_id_migrations(&source_path, canonical_id)
        .into_iter()
        .map(|legacy_id| (legacy_id, canonical_id))
        .collect();
    #[cfg(not(feature = "servo"))]
    if parsed.builtin_id.is_some() {
        return Ok(HtmlEffectFile {
            entry: None,
            legacy_effect_ids,
            imported,
        });
    }

    let effect_name = if parsed.title == "Unnamed Effect" {
        fallback_effect_name(file)
    } else {
        parsed.title.clone()
    };

    let controls: Vec<ControlDefinition> = parsed
        .controls
        .iter()
        .filter_map(control_definition_from_html)
        .collect();
    let mut presets: Vec<_> = parsed
        .presets
        .iter()
        .filter_map(|hp| preset_template_from_html(hp, &controls))
        .collect();
    let mut preset_ids = HashSet::new();
    if let Some(duplicate_id) = presets
        .iter()
        .map(|preset| preset.id)
        .find(|preset_id| !preset_ids.insert(*preset_id))
    {
        return Err(HtmlDiscoveryError {
            path: file.to_path_buf(),
            message: format!("duplicate bundled preset id: {duplicate_id}"),
        });
    }
    presets.sort_by(|a, b| a.name.cmp(&b.name));

    for problem in &parsed.refused_sites {
        warn!(path = %file.display(), "Ignored a network request: {problem}");
    }

    let metadata = EffectMetadata {
        id: canonical_id,
        name: effect_name,
        author: parsed.publisher,
        version: "0.1.0".to_owned(),
        description: parsed.description,
        category: parsed.category,
        tags: parsed.tags,
        controls,
        presets,
        audio_reactive: parsed.audio_reactive,
        screen_reactive: parsed.screen_reactive,
        input_reactive: parsed.input_reactive,
        network: EffectNetwork {
            sites: parsed.sites,
            allowed: false,
        },
        source: EffectSource::Html {
            path: source_path.clone(),
        },
        license: None,
    };

    Ok(HtmlEffectFile {
        entry: Some(EffectEntry {
            metadata,
            source_path,
            modified,
            state: EffectState::Loading,
        }),
        legacy_effect_ids,
        imported,
    })
}

fn collect_html_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut html_files = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        if super::bundle::is_pending(&dir) {
            continue;
        }
        for child in fs::read_dir(&dir)? {
            let child = child?;
            let file_type = child.file_type()?;
            let path = child.path();

            if file_type.is_dir() {
                stack.push(path);
                continue;
            }

            if file_type.is_file() && (is_html_file(&path) || super::bundle::is_manifest(&path)) {
                html_files.push(path);
            }
        }
    }

    html_files.sort();
    Ok(html_files)
}

fn is_html_file(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case(HTML_EXTENSION))
}

fn fallback_effect_name(file: &Path) -> String {
    file.file_stem()
        .and_then(OsStr::to_str)
        .map_or_else(|| "unnamed-effect".to_owned(), ToOwned::to_owned)
}

fn deterministic_html_effect_id_from_key(key: &str) -> EffectId {
    let mut hash: u128 = 0x6c62_69f0_7bb0_14d9_8d4f_1283_7ec6_3b8b;

    for byte in key.bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }

    let mut bytes = hash.to_be_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    EffectId::new(Uuid::from_bytes(bytes))
}

fn deterministic_html_effect_id(source_path: &Path) -> EffectId {
    deterministic_html_effect_id_from_key(&format!("hypercolor:html:{}", source_path.display()))
}

fn stable_bundled_html_effect_id(source_path: &Path) -> Option<EffectId> {
    bundled_effect_slug(source_path).map(|slug| bundled_html_effect_id(&slug))
}

/// The id a bundled HTML effect carries, derived from its file stem alone.
///
/// A file under an `effects/bundled` or `effects/hypercolor` root hashes only
/// its lowercased stem, never the directory it was installed into, so a stem
/// names the same effect on every install and platform. The same file under
/// any other root gets a path-derived id and never matches this one.
#[must_use]
pub fn bundled_html_effect_id(stem: &str) -> EffectId {
    deterministic_html_effect_id_from_key(&format!(
        "hypercolor:html-bundled:{}",
        stem.trim().to_ascii_lowercase()
    ))
}

fn html_effect_id(
    source_path: &Path,
    parsed: &super::meta_parser::ParsedHtmlEffectMetadata,
) -> EffectId {
    parsed
        .builtin_id
        .as_deref()
        .filter(|builtin_id| *builtin_id != NATIVE_SCREEN_CAST_BUILTIN_ID)
        .map(builtin_effect_stable_id)
        .or_else(|| stable_bundled_html_effect_id(source_path))
        .unwrap_or_else(|| deterministic_html_effect_id(source_path))
}

fn html_effect_id_migrations(source_path: &Path, canonical: EffectId) -> Vec<EffectId> {
    let mut legacy_ids = Vec::new();
    let mut seen = HashSet::new();
    let mut push_legacy_id = |legacy_id: EffectId| {
        if legacy_id != canonical && seen.insert(legacy_id) {
            legacy_ids.push(legacy_id);
        }
    };

    push_legacy_id(deterministic_html_effect_id(source_path));

    if let Some(slug) = bundled_effect_slug(source_path) {
        let predecessor = match slug.as_str() {
            // The WebGL implementation replaced the original Bubble Garden.
            "bubble-garden" => Some("bubble-garden-webgl.html"),
            _ => None,
        };
        for file_name in source_path
            .file_name()
            .and_then(OsStr::to_str)
            .into_iter()
            .chain(predecessor)
        {
            let path = source_path.with_file_name(file_name);
            push_legacy_id(deterministic_html_effect_id(&path));
            for related in related_bundled_effect_paths(&path) {
                push_legacy_id(deterministic_html_effect_id(&related));
            }
            // Early loaders persisted paths relative to the bundled root.
            // Include both separators so those documents survive an OS move.
            for prefix in ["", "hypercolor/", "bundled/", "hypercolor\\", "bundled\\"] {
                push_legacy_id(deterministic_html_effect_id_from_key(&format!(
                    "hypercolor:html:{prefix}{file_name}"
                )));
            }
            if predecessor == Some(file_name)
                && let Some(stem) = Path::new(file_name).file_stem().and_then(OsStr::to_str)
            {
                push_legacy_id(bundled_html_effect_id(stem));
            }
        }
    }

    legacy_ids
}

fn bundled_effect_slug(source_path: &Path) -> Option<String> {
    if !has_bundled_effect_root_marker(source_path) {
        return None;
    }

    let file_stem = source_path.file_stem().and_then(OsStr::to_str)?.trim();
    (!file_stem.is_empty()).then(|| file_stem.to_ascii_lowercase())
}

fn has_bundled_effect_root_marker(source_path: &Path) -> bool {
    effect_bucket(source_path).is_some()
}

fn effect_bucket(source_path: &Path) -> Option<String> {
    let mut previous_was_effects = false;

    for component in source_path.components() {
        let Some(text) = component.as_os_str().to_str() else {
            previous_was_effects = false;
            continue;
        };
        let lower = text.to_ascii_lowercase();

        if previous_was_effects && matches!(lower.as_str(), "bundled" | "hypercolor") {
            return Some(lower);
        }

        previous_was_effects = lower == "effects";
    }

    None
}

fn related_bundled_effect_paths(source_path: &Path) -> Vec<PathBuf> {
    let Some(file_name) = source_path.file_name() else {
        return Vec::new();
    };

    let mut related = Vec::new();
    if let Some(bucket) = effect_bucket(source_path) {
        let sibling_bucket = match bucket.as_str() {
            "bundled" => Some("hypercolor"),
            "hypercolor" => Some("bundled"),
            _ => None,
        };
        if let Some(sibling_bucket) = sibling_bucket
            && let Some(sibling_path) = replace_effect_bucket(source_path, sibling_bucket)
        {
            related.push(sibling_path);
        }
    }

    related.push(normalize_path(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("effects")
            .join("hypercolor")
            .join(file_name),
    ));

    related
}

fn replace_effect_bucket(source_path: &Path, replacement: &str) -> Option<PathBuf> {
    let file_name = source_path.file_name()?;
    let bucket_dir = source_path.parent()?;
    let bucket = bucket_dir.file_name().and_then(OsStr::to_str)?;
    if !matches!(
        bucket.to_ascii_lowercase().as_str(),
        "bundled" | "hypercolor"
    ) {
        return None;
    }

    let effects_dir = bucket_dir.parent()?;
    let effects_dir_name = effects_dir.file_name().and_then(OsStr::to_str)?;
    if !effects_dir_name.eq_ignore_ascii_case("effects") {
        return None;
    }

    Some(normalize_path(
        &effects_dir.join(replacement).join(file_name),
    ))
}

fn normalize_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn control_definition_from_html(raw: &HtmlControlMetadata) -> Option<ControlDefinition> {
    let id = raw.property.trim().to_owned();
    if id.is_empty() {
        return None;
    }

    let name = decode_html_entities(raw.label.trim());
    let labels: Vec<String> = raw
        .values
        .iter()
        .map(|value| decode_html_entities(value.trim()))
        .filter(|value| !value.is_empty())
        .collect();

    let (kind, control_type, default_value) = match raw.kind {
        HtmlControlKind::Number => (
            ControlKind::Number,
            ControlType::Slider,
            numeric_default(raw.default.as_deref()),
        ),
        HtmlControlKind::Boolean => (
            ControlKind::Boolean,
            ControlType::Toggle,
            ControlValue::Bool(bool_default(raw.default.as_deref())),
        ),
        HtmlControlKind::Color => (
            ControlKind::Color,
            ControlType::ColorPicker,
            color_default(raw.default.as_deref()),
        ),
        HtmlControlKind::Combobox => (
            ControlKind::Combobox,
            ControlType::Dropdown,
            enum_default(raw.default.as_deref(), labels.first()),
        ),
        HtmlControlKind::Sensor => (
            ControlKind::Sensor,
            ControlType::TextInput,
            text_default(raw.default.as_deref(), ""),
        ),
        HtmlControlKind::Hue => (
            ControlKind::Hue,
            ControlType::Slider,
            numeric_default(raw.default.as_deref()),
        ),
        HtmlControlKind::Area => (
            ControlKind::Area,
            ControlType::Slider,
            numeric_default(raw.default.as_deref()),
        ),
        HtmlControlKind::Text => (
            ControlKind::Text,
            ControlType::TextInput,
            text_default(raw.default.as_deref(), ""),
        ),
        HtmlControlKind::Asset => (
            ControlKind::Text,
            ControlType::Asset,
            text_default(raw.default.as_deref(), ""),
        ),
        HtmlControlKind::Rect => (
            ControlKind::Rect,
            ControlType::Rect,
            rect_default(raw.default.as_deref()),
        ),
        HtmlControlKind::Other(ref raw_kind) => (
            ControlKind::Other(raw_kind.clone()),
            ControlType::TextInput,
            text_default(raw.default.as_deref(), ""),
        ),
    };

    Some(ControlDefinition {
        id,
        name: if name.is_empty() {
            raw.property.clone()
        } else {
            name
        },
        kind,
        control_type,
        default_value,
        min: raw.min,
        max: raw.max,
        step: raw.step,
        labels,
        group: raw.group.clone(),
        tooltip: raw
            .tooltip
            .as_ref()
            .map(|tooltip| decode_html_entities(tooltip)),
        aspect_lock: raw.aspect_lock,
        preview_source: raw.preview_source,
        binding: None,
    })
}

fn numeric_default(raw: Option<&str>) -> ControlValue {
    let parsed = raw
        .map(str::trim)
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(0.0);
    ControlValue::Float(f64::from(parsed))
}

fn bool_default(raw: Option<&str>) -> bool {
    matches!(
        raw.map(str::trim)
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn enum_default(raw: Option<&str>, first_option: Option<&String>) -> ControlValue {
    let fallback = first_option.map(String::as_str).unwrap_or_default();
    let selected = raw.map(str::trim).filter(|value| !value.is_empty());
    let decoded = decode_html_entities(selected.unwrap_or(fallback));
    ControlValue::Enum(decoded)
}

fn color_default(raw: Option<&str>) -> ControlValue {
    let hex = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("#ffffff");
    parse_hex_color(hex).unwrap_or(ControlValue::linear_color([1.0, 1.0, 1.0, 1.0]))
}

fn parse_hex_color(hex: &str) -> Option<ControlValue> {
    let color = LinearRgba::from_hex_srgb(hex).ok()?;
    Some(ControlValue::linear_color([
        color.r, color.g, color.b, color.a,
    ]))
}

fn text_default(raw: Option<&str>, fallback: &str) -> ControlValue {
    let selected = raw.map(str::trim).filter(|value| !value.is_empty());
    let decoded = decode_html_entities(selected.unwrap_or(fallback));
    ControlValue::Text(decoded)
}

fn rect_default(raw: Option<&str>) -> ControlValue {
    parse_rect(raw.unwrap_or_default())
        .map(ControlValue::rect)
        .unwrap_or_else(|| ControlValue::rect(ViewportRect::full()))
}

/// Convert a parsed HTML preset into a typed `PresetTemplate`.
///
/// Control values in the HTML preset are raw strings — this function resolves
/// each one against the effect's control definitions so the preset uses the
/// correct typed [`ControlValue`] for each entry.
fn preset_template_from_html(
    raw: &HtmlPresetMetadata,
    control_defs: &[ControlDefinition],
) -> Option<PresetTemplate> {
    if raw.name.is_empty() {
        return None;
    }

    let mut controls = std::collections::HashMap::new();
    for (key, raw_value) in &raw.controls {
        if let Some(def) = control_defs
            .iter()
            .find(|c| c.control_id().eq_ignore_ascii_case(key))
            && let Some(typed) = parse_raw_control_value(&def.kind, raw_value)
        {
            controls.insert(key.clone(), typed);
        }
    }

    Some(PresetTemplate {
        id: hypercolor_types::library::PresetId::stable(
            raw.id.as_deref().unwrap_or(raw.name.as_str()),
        ),
        name: raw.name.clone(),
        description: raw.description.clone(),
        controls,
    })
}

/// Parse a raw string control value using the control's kind for type guidance.
fn parse_raw_control_value(kind: &ControlKind, raw: &str) -> Option<ControlValue> {
    match kind {
        ControlKind::Number | ControlKind::Hue | ControlKind::Area => raw
            .parse::<f32>()
            .ok()
            .map(|value| ControlValue::Float(f64::from(value))),
        ControlKind::Boolean => Some(ControlValue::Bool(matches!(
            raw.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ))),
        ControlKind::Color => {
            if raw.starts_with('#') {
                parse_hex_color(raw)
            } else {
                Some(ControlValue::Text(raw.to_owned()))
            }
        }
        ControlKind::Combobox => Some(ControlValue::Enum(raw.to_owned())),
        ControlKind::Rect => parse_rect(raw).map(ControlValue::rect),
        ControlKind::Sensor | ControlKind::Text | ControlKind::Other(_) => {
            Some(ControlValue::Text(raw.to_owned()))
        }
    }
}

fn parse_rect(raw: &str) -> Option<ViewportRect> {
    let mut parts = raw
        .split(',')
        .map(str::trim)
        .map(|part| part.parse::<f32>().ok());
    let rect = ViewportRect::new(
        parts.next()??,
        parts.next()??,
        parts.next()??,
        parts.next()??,
    );
    if parts.next().is_some() {
        return None;
    }
    Some(rect.clamp())
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}
