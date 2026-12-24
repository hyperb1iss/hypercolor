//! Lenient HTML metadata extraction for LightScript-style effects.
//!
//! This parser intentionally avoids a full DOM/HTML dependency. It extracts
//! enough metadata from `<title>` and `<meta ...>` tags to populate the effect
//! registry and provide discovery/filtering in the API.

use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;

use hypercolor_types::effect::{EffectCategory, PreviewSource};
use hypercolor_types::effect_network::{MAX_EFFECT_SITES, SiteName};
use hypercolor_types::library::PresetId;

/// Upper bound on an inline cover data URI.
///
/// Every effect's metadata is parsed on each registry scan, so an oversized
/// cover would be paid for repeatedly. The SDK build warns well below this.
const MAX_COVER_DATA_URI_BYTES: usize = 1024 * 1024;

/// Parsed control type from HTML `<meta property=... type=...>` declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HtmlControlKind {
    Number,
    Boolean,
    Color,
    Combobox,
    Sensor,
    Hue,
    Area,
    Text,
    Asset,
    Rect,
    Other(String),
}

impl HtmlControlKind {
    fn from_raw(raw: &str) -> Self {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "number" => Self::Number,
            "boolean" => Self::Boolean,
            "color" => Self::Color,
            "combobox" | "dropdown" => Self::Combobox,
            "sensor" => Self::Sensor,
            "hue" => Self::Hue,
            "area" => Self::Area,
            "textfield" | "text" | "input" => Self::Text,
            "asset" => Self::Asset,
            "rect" => Self::Rect,
            _ => Self::Other(normalized),
        }
    }
}

/// Parsed control metadata from a property `<meta>` tag.
#[derive(Debug, Clone, PartialEq)]
pub struct HtmlControlMetadata {
    pub property: String,
    pub label: String,
    pub kind: HtmlControlKind,
    pub default: Option<String>,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub step: Option<f32>,
    pub values: Vec<String>,
    pub tooltip: Option<String>,
    pub group: Option<String>,
    pub aspect_lock: Option<f32>,
    pub preview_source: Option<PreviewSource>,
}

/// Parsed preset from a `<meta preset="..." ...>` tag.
#[derive(Debug, Clone, PartialEq)]
pub struct HtmlPresetMetadata {
    pub id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub controls: HashMap<String, String>,
}

/// Parsed metadata summary for a single HTML effect file.
#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "effect metadata naturally carries several independent renderer and capability flags"
)]
pub struct ParsedHtmlEffectMetadata {
    pub title: String,
    pub description: String,
    pub publisher: String,
    pub controls: Vec<HtmlControlMetadata>,
    pub presets: Vec<HtmlPresetMetadata>,
    pub category: EffectCategory,
    pub builtin_id: Option<String>,
    pub audio_reactive: bool,
    pub screen_reactive: bool,
    pub input_reactive: bool,
    /// Sites the page asks to reach, sorted and without repeats.
    pub sites: Vec<SiteName>,
    /// What the page named that cannot be a site, for its author.
    pub refused_sites: Vec<String>,
    pub uses_canvas2d: bool,
    pub uses_webgl: bool,
    pub uses_three_js: bool,
    pub tags: Vec<String>,
    /// Inline card artwork as a `data:image/...` URI, when the effect ships one.
    pub cover: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HtmlRendererKind {
    Canvas2d,
    Webgl,
}

/// Parse HTML effect metadata from a raw file string.
#[must_use]
pub fn parse_html_effect_metadata(html: &str) -> ParsedHtmlEffectMetadata {
    let sanitized = strip_html_comments(html);
    let lower = sanitized.to_ascii_lowercase();

    let mut description = String::new();
    let mut publisher = String::new();
    let mut title_from_meta: Option<String> = None;
    let mut explicit_category = None;
    let mut controls = Vec::new();
    let mut presets = Vec::new();
    let mut cover = None;

    for meta_tag in extract_start_tags(&sanitized, "meta") {
        let attrs = parse_tag_attributes(&meta_tag);
        if attrs.is_empty() {
            continue;
        }

        if description.is_empty() {
            if let Some(value) = attr_value(&attrs, "description") {
                description = normalize_whitespace(value);
            } else if attr_name_is(&attrs, "description")
                && let Some(content) = attr_value(&attrs, "content")
            {
                description = normalize_whitespace(content);
            }
        }

        if publisher.is_empty() {
            if let Some(value) = attr_value(&attrs, "publisher") {
                publisher = normalize_whitespace(value);
            } else if attr_name_is_any(&attrs, &["publisher", "author"])
                && let Some(content) = attr_value(&attrs, "content")
            {
                publisher = normalize_whitespace(content);
            }
        }

        if title_from_meta.is_none()
            && attr_name_is_any(&attrs, &["name", "title"])
            && let Some(content) = attr_value(&attrs, "content")
        {
            let normalized = normalize_whitespace(content);
            if !normalized.is_empty() {
                title_from_meta = Some(normalized);
            }
        }

        if explicit_category.is_none() {
            explicit_category = attr_value(&attrs, "category")
                .or_else(|| {
                    if attr_name_is(&attrs, "category") {
                        attr_value(&attrs, "content")
                    } else {
                        None
                    }
                })
                .and_then(parse_effect_category);
        }

        if cover.is_none() {
            cover = attr_value(&attrs, "cover").and_then(parse_cover_data_uri);
        }

        if let Some(preset) = parse_preset_metadata(&attrs) {
            presets.push(preset);
        } else if let Some(control) = parse_control_metadata(&attrs) {
            controls.push(control);
        }
    }

    let title = extract_title(&sanitized)
        .filter(|value| !value.is_empty())
        .or(title_from_meta)
        .unwrap_or_else(|| "Unnamed Effect".to_owned());

    if description.is_empty() {
        description.push_str("No description provided.");
    }
    if publisher.is_empty() {
        publisher.push_str("unknown");
    }

    let audio_reactive = detect_audio_meta_tag(&sanitized).unwrap_or(false);
    let screen_reactive = detect_screen_meta_tag(&sanitized).unwrap_or(false);
    let input_reactive = detect_input_meta_tag(&sanitized).unwrap_or(false);
    let (sites, refused_sites) = detect_network_access_meta_tags(&sanitized);
    let data_sources = detect_data_sources_meta_tag(&sanitized);
    let renderer_hint = detect_renderer_meta_tag(&sanitized);
    let builtin_id = detect_builtin_id_meta_tag(&sanitized);
    let uses_three_js = detect_three_js(&lower);
    let detected_webgl = uses_three_js || detect_webgl(&lower);
    let detected_canvas2d = detect_canvas2d(&lower);
    let (uses_canvas2d, uses_webgl) = match renderer_hint {
        Some(HtmlRendererKind::Canvas2d) => (true, false),
        Some(HtmlRendererKind::Webgl) => (false, true),
        None => {
            let uses_webgl = detected_webgl;
            // Bundled SDK runtime code contains a 2D fallback path for error rendering,
            // so prefer WebGL when both signatures appear in the same document.
            let uses_canvas2d = detected_canvas2d && !uses_webgl;
            (uses_canvas2d, uses_webgl)
        }
    };
    let category_basis = category_inference_text(&title, &description, &controls);
    let category = explicit_category.unwrap_or_else(|| {
        infer_category(&category_basis, &controls, audio_reactive, screen_reactive)
    });
    let tags = build_tags(
        &controls,
        category,
        audio_reactive,
        screen_reactive,
        input_reactive,
        uses_canvas2d,
        uses_webgl,
        uses_three_js,
        &data_sources,
    );

    ParsedHtmlEffectMetadata {
        title,
        description,
        publisher,
        controls,
        presets,
        category,
        builtin_id,
        audio_reactive,
        screen_reactive,
        input_reactive,
        sites,
        refused_sites,
        uses_canvas2d,
        uses_webgl,
        uses_three_js,
        tags,
        cover,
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
        .strip_prefix("meta")
        .or_else(|| trimmed.strip_prefix("META"))
        .unwrap_or(trimmed)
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
                    value.clear();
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
                    value.clear();
                    value.push_str(&body[value_start..idx]);
                }
            }
        }

        attrs.insert(key, value);
    }

    attrs
}

fn parse_control_metadata(attrs: &HashMap<String, String>) -> Option<HtmlControlMetadata> {
    let property = attr_value(attrs, "property")?;
    if property.is_empty() {
        return None;
    }

    let raw_type = attr_value(attrs, "type").unwrap_or("number");
    let kind = HtmlControlKind::from_raw(raw_type);

    let label = attr_value(attrs, "label").map_or_else(|| property.to_owned(), ToOwned::to_owned);

    Some(HtmlControlMetadata {
        property: property.to_owned(),
        label,
        kind,
        default: attr_value(attrs, "default").map(ToOwned::to_owned),
        min: parse_f32_attr(attrs, "min"),
        max: parse_f32_attr(attrs, "max"),
        step: parse_f32_attr(attrs, "step"),
        values: parse_csv_attr(attrs, "values"),
        tooltip: attr_value(attrs, "tooltip").map(ToOwned::to_owned),
        group: attr_value(attrs, "group").map(ToOwned::to_owned),
        aspect_lock: parse_f32_attr(attrs, "aspectlock"),
        preview_source: parse_preview_source_attr(attrs, "preview"),
    })
}

/// Parse a `<meta preset="Name" preset-description="..." preset-controls='{"k":"v"}'>` tag.
fn parse_preset_metadata(attrs: &HashMap<String, String>) -> Option<HtmlPresetMetadata> {
    let name = attr_value(attrs, "preset")?;
    if name.is_empty() {
        return None;
    }

    let description = attr_value(attrs, "preset-description").map(normalize_whitespace);

    // Controls are stored as a JSON object in the preset-controls attribute.
    let controls = attr_value(attrs, "preset-controls")
        .and_then(|json_str| {
            serde_json::from_str::<serde_json::Value>(json_str)
                .ok()
                .and_then(|v| v.as_object().cloned())
        })
        .map(|obj| {
            obj.into_iter()
                .map(|(k, v)| {
                    let s = match &v {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    (k, s)
                })
                .collect()
        })
        .unwrap_or_default();

    Some(HtmlPresetMetadata {
        id: attr_value(attrs, "preset-id")
            .map(PresetId::normalize_key)
            .filter(|id| !id.is_empty()),
        name: normalize_whitespace(name),
        description,
        controls,
    })
}

fn parse_f32_attr(attrs: &HashMap<String, String>, key: &str) -> Option<f32> {
    attr_value(attrs, key)?.parse::<f32>().ok()
}

fn parse_csv_attr(attrs: &HashMap<String, String>, key: &str) -> Vec<String> {
    attr_value(attrs, key)
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<String>>()
        })
        .unwrap_or_default()
}

fn parse_preview_source_attr(attrs: &HashMap<String, String>, key: &str) -> Option<PreviewSource> {
    match attr_value(attrs, key)?.trim().to_ascii_lowercase().as_str() {
        "screen" | "screen_capture" => Some(PreviewSource::ScreenCapture),
        "web" | "web_viewport" => Some(PreviewSource::WebViewport),
        "canvas" | "effect_canvas" => Some(PreviewSource::EffectCanvas),
        _ => None,
    }
}

/// Accept a cover attribute only when it is a self-contained image data URI.
///
/// Effects are third-party content, so a remote URL here would let an effect
/// beacon the viewer's address every time its card renders. Restricting to
/// `data:image/` keeps cover art inert.
fn parse_cover_data_uri(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.len() > MAX_COVER_DATA_URI_BYTES {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("data:image/") || !lower[..lower.find(',')?].contains(";base64") {
        return None;
    }

    Some(trimmed.to_owned())
}

/// Check for an explicit `<meta audio-reactive="true"/>` tag (emitted by the SDK build script).
/// Returns `Some(true/false)` if found, `None` if absent (fall back to heuristic).
fn detect_audio_meta_tag(html: &str) -> Option<bool> {
    detect_boolean_meta_tag(html, "audio-reactive")
}

fn detect_screen_meta_tag(html: &str) -> Option<bool> {
    detect_boolean_meta_tag(html, "screen-reactive")
}

/// Check for an explicit `<meta input-reactive="true"/>` tag (emitted by the SDK build script).
/// Returns `Some(true/false)` if found, `None` if absent.
fn detect_input_meta_tag(html: &str) -> Option<bool> {
    detect_boolean_meta_tag(html, "input-reactive")
}

const KNOWN_DATA_SOURCES: [&str; 3] = ["media", "net", "lighting"];

/// Parse `<meta data-sources="media,net,lighting"/>` (emitted by the SDK
/// build script) into the validated source names the effect opted into.
fn detect_data_sources_meta_tag(html: &str) -> Vec<String> {
    for meta_tag in extract_start_tags(html, "meta") {
        let attrs = parse_tag_attributes(&meta_tag);
        let Some(value) = attr_value(&attrs, "data-sources") else {
            continue;
        };
        return value
            .split(',')
            .filter_map(|token| {
                let token = token.trim().to_ascii_lowercase();
                KNOWN_DATA_SOURCES
                    .contains(&token.as_str())
                    .then_some(token)
            })
            .collect();
    }
    Vec::new()
}

/// Parse every `<meta network-access="api.example.com, *.example.org"/>` tag
/// into the sites the page asks for, and what it named that is not one.
fn detect_network_access_meta_tags(html: &str) -> (Vec<SiteName>, Vec<String>) {
    let mut sites = BTreeSet::new();
    let mut refused = Vec::new();
    for meta_tag in extract_start_tags(html, "meta") {
        let attrs = parse_tag_attributes(&meta_tag);
        let Some(value) = attr_value(&attrs, "network-access") else {
            continue;
        };
        for name in value
            .split([',', ' '])
            .filter(|name| !name.trim().is_empty())
        {
            match name.parse::<SiteName>() {
                Ok(site) if sites.len() < MAX_EFFECT_SITES || sites.contains(&site) => {
                    sites.insert(site);
                }
                Ok(site) => refused.push(format!(
                    "'{site}' is past the {MAX_EFFECT_SITES} sites one effect can ask for"
                )),
                Err(error) => refused.push(error.to_string()),
            }
        }
    }
    (sites.into_iter().collect(), refused)
}

fn detect_boolean_meta_tag(html: &str, attribute: &str) -> Option<bool> {
    for meta_tag in extract_start_tags(html, "meta") {
        let attrs = parse_tag_attributes(&meta_tag);
        if let Some(value) = attr_value(&attrs, attribute) {
            return Some(value.eq_ignore_ascii_case("true") || value == "1");
        }
    }
    None
}

fn detect_builtin_id_meta_tag(html: &str) -> Option<String> {
    for meta_tag in extract_start_tags(html, "meta") {
        let attrs = parse_tag_attributes(&meta_tag);
        let Some(value) = attr_value(&attrs, "builtin-id") else {
            continue;
        };
        let normalized = normalize_whitespace(value);
        if !normalized.is_empty() {
            return Some(normalized);
        }
    }
    None
}

fn detect_renderer_meta_tag(html: &str) -> Option<HtmlRendererKind> {
    for meta_tag in extract_start_tags(html, "meta") {
        let attrs = parse_tag_attributes(&meta_tag);
        let Some(value) = attr_value(&attrs, "renderer") else {
            continue;
        };

        match value.trim().to_ascii_lowercase().as_str() {
            "2d" | "canvas" | "canvas2d" => return Some(HtmlRendererKind::Canvas2d),
            "webgl" | "webgl2" => return Some(HtmlRendererKind::Webgl),
            _ => {}
        }
    }

    None
}

fn detect_three_js(lower: &str) -> bool {
    const WEBGL_MARKERS: &[&str] = &["three.", "webglrenderer", "webglrendertarget"];
    WEBGL_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn detect_webgl(lower: &str) -> bool {
    const WEBGL_MARKERS: &[&str] = &[
        "getcontext(\"webgl\"",
        "getcontext('webgl'",
        "getcontext(\"webgl2\"",
        "getcontext('webgl2'",
        "experimental-webgl",
        "webglrenderingcontext",
        "webgl2renderingcontext",
    ];
    WEBGL_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn detect_canvas2d(lower: &str) -> bool {
    const CANVAS_MARKERS: &[&str] = &[
        "getcontext(\"2d\"",
        "getcontext('2d'",
        "getcontext(\"2d'",
        "getcontext('2d\"",
    ];
    CANVAS_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn infer_category(
    lower: &str,
    _controls: &[HtmlControlMetadata],
    audio_reactive: bool,
    screen_reactive: bool,
) -> EffectCategory {
    if audio_reactive {
        return EffectCategory::Audio;
    }

    if screen_reactive {
        return EffectCategory::Utility;
    }

    if contains_any(
        lower,
        &[
            "firework",
            "meteor",
            "bubble",
            "fire",
            "ember",
            "particle",
            "spark",
            "trail",
            "confetti",
            "explosion",
        ],
    ) {
        return EffectCategory::Particle;
    }

    if contains_any(lower, &["city", "landscape", "underwater", "scenic", "sky"]) {
        return EffectCategory::Scenic;
    }

    if contains_any(
        lower,
        &["game", "gaming", "fun", "holiday", "snow", "tetris"],
    ) {
        return EffectCategory::Fun;
    }

    if contains_any(
        lower,
        &[
            "fractal",
            "voronoi",
            "plasma",
            "noise",
            "kaleido",
            "quantum",
            "neural",
            "cellular",
            "automaton",
        ],
    ) {
        return EffectCategory::Generative;
    }

    if contains_any(
        lower,
        &["status", "monitor", "clock", "temperature", "battery"],
    ) {
        return EffectCategory::Utility;
    }

    EffectCategory::Ambient
}

fn category_inference_text(
    title: &str,
    description: &str,
    controls: &[HtmlControlMetadata],
) -> String {
    let mut text = String::new();
    push_category_text(&mut text, title);
    push_category_text(&mut text, description);

    for control in controls {
        push_category_text(&mut text, &control.property);
        push_category_text(&mut text, &control.label);
        if let Some(group) = &control.group {
            push_category_text(&mut text, group);
        }
        if let Some(tooltip) = &control.tooltip {
            push_category_text(&mut text, tooltip);
        }
    }

    text.to_ascii_lowercase()
}

fn push_category_text(out: &mut String, value: &str) {
    if value.is_empty() {
        return;
    }

    out.push(' ');
    out.push_str(value);
}

fn parse_effect_category(raw: &str) -> Option<EffectCategory> {
    let normalized = raw.trim().to_ascii_lowercase();
    EffectCategory::from_str(&normalized).ok()
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

#[allow(
    clippy::fn_params_excessive_bools,
    reason = "tag generation depends on a fixed set of independent effect capability flags"
)]
#[expect(
    clippy::too_many_arguments,
    reason = "tag derivation folds every independent capability signal"
)]
fn build_tags(
    controls: &[HtmlControlMetadata],
    category: EffectCategory,
    audio_reactive: bool,
    screen_reactive: bool,
    input_reactive: bool,
    uses_canvas2d: bool,
    uses_webgl: bool,
    uses_three_js: bool,
    data_sources: &[String],
) -> Vec<String> {
    let mut tags = BTreeSet::new();
    tags.insert("html".to_owned());
    tags.insert(format!("{category}"));
    for source in data_sources {
        tags.insert(source.clone());
    }

    if uses_canvas2d {
        tags.insert("canvas2d".to_owned());
    }
    if uses_webgl {
        tags.insert("webgl".to_owned());
    }
    if uses_three_js {
        tags.insert("threejs".to_owned());
    }
    if audio_reactive {
        tags.insert("audio-reactive".to_owned());
    }
    if screen_reactive {
        tags.insert("screen".to_owned());
        tags.insert("screen-reactive".to_owned());
    }
    if input_reactive {
        tags.insert("input-reactive".to_owned());
    }

    if controls
        .iter()
        .any(|control| matches!(control.kind, HtmlControlKind::Color))
    {
        tags.insert("color-control".to_owned());
    }
    if controls
        .iter()
        .any(|control| matches!(control.kind, HtmlControlKind::Combobox))
    {
        tags.insert("combobox-control".to_owned());
    }
    if controls
        .iter()
        .any(|control| matches!(control.kind, HtmlControlKind::Sensor))
    {
        tags.insert("sensor-control".to_owned());
    }
    if controls
        .iter()
        .any(|control| matches!(control.kind, HtmlControlKind::Rect))
    {
        tags.insert("rect-control".to_owned());
    }

    tags.into_iter().collect()
}

fn extract_title(input: &str) -> Option<String> {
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
    input.split_whitespace().collect::<Vec<&str>>().join(" ")
}

fn attr_value<'a>(attrs: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    attrs
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn attr_name_is(attrs: &HashMap<String, String>, expected: &str) -> bool {
    attrs
        .get("name")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
}

fn attr_name_is_any(attrs: &HashMap<String, String>, expected: &[&str]) -> bool {
    attrs.get("name").is_some_and(|value| {
        let normalized = value.trim();
        expected
            .iter()
            .any(|candidate| normalized.eq_ignore_ascii_case(candidate))
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lightscript_style_metadata() {
        let html = r#"
<head>
  <title>Aurora</title>
  <meta description="Northern lights simulation" />
  <meta publisher="Hypercolor" />
  <meta audio-reactive="true" />
  <meta property="speed" label="Speed" type="number" default="40" min="0" max="100" />
  <meta property="cycle" label="Cycle" type="boolean" default="1" />
</head>
<script>
  const freqs = new Uint8Array(engine.audio.freq);
</script>
"#;

        let parsed = parse_html_effect_metadata(html);
        assert_eq!(parsed.title, "Aurora");
        assert_eq!(parsed.description, "Northern lights simulation");
        assert_eq!(parsed.publisher, "Hypercolor");
        assert_eq!(parsed.controls.len(), 2);
        assert!(parsed.audio_reactive);
        assert_eq!(parsed.category, EffectCategory::Audio);
        assert!(parsed.tags.contains(&"html".to_owned()));
        assert!(parsed.tags.contains(&"audio-reactive".to_owned()));
    }

    #[test]
    fn parses_name_content_metadata() {
        let html = r#"
<head>
  <meta name="name" content="Broken Cube Visualizer" />
  <meta name="description" content="3D cube visualizer" />
  <meta name="author" content="Nova" />
  <meta property="mode" label="Mode" type="combobox" values="A,B,C" default="A" />
</head>
<script>
  console.log("THREE.WebGLRenderer");
</script>
"#;

        let parsed = parse_html_effect_metadata(html);
        assert_eq!(parsed.title, "Broken Cube Visualizer");
        assert_eq!(parsed.description, "3D cube visualizer");
        assert_eq!(parsed.publisher, "Nova");
        assert_eq!(parsed.controls.len(), 1);
        assert!(parsed.uses_three_js);
        assert!(parsed.tags.contains(&"webgl".to_owned()));
    }

    #[test]
    fn ignores_meta_tags_inside_comments() {
        let html = r#"
<head>
  <title>Comment Test</title>
  <!-- <meta property="ghost" label="Ghost" type="number" default="10" /> -->
  <meta property="real" label="Real" type="number" default="1" />
</head>
"#;

        let parsed = parse_html_effect_metadata(html);
        assert_eq!(parsed.controls.len(), 1);
        assert_eq!(parsed.controls[0].property, "real");
    }

    #[test]
    fn supports_sensor_control_kind() {
        let html = r#"
<head>
  <title>Sensor Test</title>
  <meta property="userSensor1" label="Sensor" type="sensor" default="CPU Load" />
</head>
"#;

        let parsed = parse_html_effect_metadata(html);
        assert_eq!(parsed.controls.len(), 1);
        assert!(matches!(parsed.controls[0].kind, HtmlControlKind::Sensor));
        assert!(parsed.tags.contains(&"sensor-control".to_owned()));
    }

    #[test]
    fn explicit_category_meta_overrides_heuristic() {
        let html = r#"
<head>
  <title>System Monitor Face</title>
  <meta description="Display dashboard" />
  <meta category="display" />
</head>
<script>
  console.log("monitor clock widgets");
</script>
"#;

        let parsed = parse_html_effect_metadata(html);

        assert_eq!(parsed.category, EffectCategory::Display);
        assert!(parsed.tags.contains(&"display".to_owned()));
    }

    #[test]
    fn category_inference_ignores_bundled_runtime_scaffolding() {
        let html = r#"
<head>
  <title>Arc Storm</title>
  <meta description="Fractal lightning rakes a high-voltage field." />
  <meta renderer="webgl" />
</head>
<script>
  if (document.readyState === "complete" || document.readyState === "interactive") {
    boot();
  }
  this.registerUniform("iMouse", [0, 0]);
</script>
"#;

        let parsed = parse_html_effect_metadata(html);

        assert_eq!(parsed.category, EffectCategory::Generative);
        assert!(!parsed.tags.contains(&"interactive".to_owned()));
    }

    #[test]
    fn audio_reactivity_requires_explicit_meta_tag() {
        let html = r#"
<head>
  <title>Borealis</title>
  <meta description="Aurora borealis effect" />
  <meta publisher="Hypercolor"/>
</head>
<script>
  // Bundled SDK runtime includes audio infrastructure:
  engine.audio.freq; audio.levelLinear; audio.density;
</script>
"#;
        let parsed = parse_html_effect_metadata(html);
        assert!(!parsed.audio_reactive);

        let html_audio = r#"
<head>
  <title>Audio Pulse</title>
  <meta description="Audio visualizer" />
  <meta audio-reactive="true"/>
</head>
<script>engine.audio.freq;</script>
"#;
        let parsed = parse_html_effect_metadata(html_audio);
        assert!(parsed.audio_reactive);
        assert_eq!(parsed.category, EffectCategory::Audio);

        let html_false = r#"
<head>
  <title>Ambient Layers</title>
  <meta audio-reactive="false"/>
</head>
<script>engine.audio.freq;</script>
"#;
        let parsed = parse_html_effect_metadata(html_false);
        assert!(!parsed.audio_reactive);

        let html_clean = r#"
<head>
  <title>Clean Effect</title>
  <meta description="No audio" />
</head>
<script>console.log("hello");</script>
"#;
        let parsed = parse_html_effect_metadata(html_clean);
        assert!(!parsed.audio_reactive);
    }

    #[test]
    fn input_reactivity_requires_explicit_meta_tag() {
        let html_input = r#"
<head>
  <title>Keystrike</title>
  <meta description="Key presses spawn chromatic ripples" />
  <meta input-reactive="true"/>
</head>
<script>engine.keyboard.keys;</script>
"#;
        let parsed = parse_html_effect_metadata(html_input);
        assert!(parsed.input_reactive);
        assert!(parsed.tags.contains(&"input-reactive".to_owned()));

        let html_false = r#"
<head>
  <title>Calm Drift</title>
  <meta input-reactive="false"/>
</head>
<script>engine.mouse.nx;</script>
"#;
        let parsed = parse_html_effect_metadata(html_false);
        assert!(!parsed.input_reactive);
        assert!(!parsed.tags.contains(&"input-reactive".to_owned()));

        let html_clean = r#"
<head>
  <title>Plain Effect</title>
  <meta description="No input declaration" />
</head>
<script>engine.keyboard.keys; engine.mouse.down;</script>
"#;
        let parsed = parse_html_effect_metadata(html_clean);
        assert!(!parsed.input_reactive);
        assert!(!parsed.tags.contains(&"input-reactive".to_owned()));
    }

    #[test]
    fn network_access_names_sites_once_and_in_order() {
        let parsed = parse_html_effect_metadata(
            r#"<html><head>
  <meta network-access="wss.example.com, api.example.com API.example.com"/>
  <meta network-access="*.tile.test"/>
  <!-- <meta network-access="hidden.example.com"/> -->
</head></html>"#,
        );
        let sites: Vec<_> = parsed.sites.iter().map(SiteName::as_str).collect();
        assert_eq!(sites, ["*.tile.test", "api.example.com", "wss.example.com"]);
        assert!(parsed.refused_sites.is_empty());
    }

    #[test]
    fn network_access_reports_what_is_not_a_site() {
        let parsed = parse_html_effect_metadata(
            r#"<meta network-access="true, http://192.168.1.1, api.example.com"/>"#,
        );
        assert_eq!(parsed.sites.len(), 1);
        assert_eq!(parsed.refused_sites.len(), 2, "{:?}", parsed.refused_sites);
    }

    #[test]
    fn an_effect_asks_for_no_sites_by_default() {
        let parsed = parse_html_effect_metadata("<title>Quiet</title><script>1</script>");
        assert!(parsed.sites.is_empty() && parsed.refused_sites.is_empty());
    }

    #[test]
    fn network_access_is_capped() {
        let names: Vec<_> = (0..MAX_EFFECT_SITES + 3)
            .map(|n| format!("s{n}.example.com"))
            .collect();
        let parsed =
            parse_html_effect_metadata(&format!(r#"<meta network-access="{}"/>"#, names.join(",")));
        assert_eq!(parsed.sites.len(), MAX_EFFECT_SITES);
        assert_eq!(parsed.refused_sites.len(), 3);
    }
}
