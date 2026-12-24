use std::borrow::Cow;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use hypercolor_types::canvas::{Canvas, Rgba};
use hypercolor_types::control::{ControlDeltaBatch, ControlValue};
use hypercolor_types::effect::{
    ControlDefinition, EffectCategory, EffectMetadata, EffectSource, PreviewSource,
};
use hypercolor_types::viewport::{FitMode, ViewportRect};

use super::common::{
    builtin_effect_id, dropdown_control, rect_control, slider_control, text_control,
};
use crate::effect::servo::{
    ServoProducerRole, ServoRenderStatus, ServoSessionHandle, SessionConfig,
    note_servo_session_error,
};
use crate::effect::traits::{EffectRenderer, FrameInput, prepare_target_canvas};
use crate::spatial::sample_viewport;

const URL_LOAD_DEBOUNCE: Duration = Duration::from_millis(250);
const BLANK_URL: &str = "about:blank";

pub struct WebViewportRenderer {
    session: Option<ServoSessionHandle>,
    url: String,
    viewport: ViewportRect,
    fit_mode: FitMode,
    brightness: f32,
    refresh_interval_secs: f32,
    render_width: u32,
    render_height: u32,
    scroll_x: i32,
    scroll_y: i32,
    /// Last `(scroll_x, scroll_y)` we dispatched to Servo. Lets us
    /// skip injecting the `window.scrollTo` script on frames where
    /// scroll hasn't changed — keeps the JS cost off the happy path
    /// and avoids redundant work for pages sitting at the top.
    last_applied_scroll: Option<(i32, i32)>,
    last_refresh_time_secs: Option<f64>,
    url_dirty_at: Option<Instant>,
    loaded_url: Option<String>,
    preview_canvas: Option<Canvas>,
    load_failed: Option<String>,
}

/// Matches Spec 46 § 8.1 — both axes share the same 0..32768 upper
/// bound so the control definition and the renderer clamp stay
/// symmetric.
const SCROLL_AXIS_MAX: f32 = 32768.0;

impl WebViewportRenderer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            session: None,
            url: "https://example.com".to_owned(),
            viewport: ViewportRect::full(),
            fit_mode: FitMode::Cover,
            brightness: 1.0,
            refresh_interval_secs: 0.0,
            render_width: 1280,
            render_height: 720,
            scroll_x: 0,
            scroll_y: 0,
            last_applied_scroll: None,
            last_refresh_time_secs: None,
            url_dirty_at: None,
            loaded_url: None,
            preview_canvas: None,
            load_failed: None,
        }
    }

    /// Build the list of scripts to evaluate before Servo paints the
    /// next frame. Today that's just scroll positioning; future controls
    /// can add to this list without reshaping the call sites.
    ///
    /// Absolute scroll is the contract the spec promises the UI; Servo's
    /// embedder only exposes relative scroll deltas, so we drive it
    /// through `window.scrollTo({behavior: 'instant'})`. Skipping the
    /// script when scroll hasn't changed AND is at the origin avoids
    /// wasted JS execution on every paint for pages that never scroll.
    fn pending_scripts_for_render(&self) -> Vec<String> {
        // "Never dispatched" is semantically identical to "dispatched
        // (0, 0)" — Servo starts every fresh page at the origin, so
        // asking it to scrollTo(0, 0) right after load is redundant.
        // Only emit when the requested scroll differs from the
        // baseline we can prove Servo is already at.
        let current = (self.scroll_x, self.scroll_y);
        let baseline = self.last_applied_scroll.unwrap_or((0, 0));
        if current == baseline {
            return Vec::new();
        }
        vec![format!(
            "window.scrollTo({{left: {}, top: {}, behavior: 'instant'}});",
            self.scroll_x, self.scroll_y,
        )]
    }

    fn session_config(&self) -> SessionConfig {
        SessionConfig {
            render_width: self.render_width,
            render_height: self.render_height,
            inject_engine_globals: false,
            producer_role: ServoProducerRole::SceneHtml,
        }
    }

    /// Load the current URL. An address this refuses fails like a page that
    /// cannot load, so neither is awaited.
    fn load_url_now(&mut self) -> anyhow::Result<()> {
        let url = normalize_web_url_input(&self.url);
        let valid = validate_web_url(&url);
        let accepted = valid.is_ok();
        let loaded = valid.and_then(|()| match self.session.as_mut() {
            Some(session) => session.load_url(&url),
            None => Ok(()),
        });
        self.url_dirty_at = None;
        self.load_failed = loaded.as_ref().err().map(|error| format!("{error:#}"));
        if loaded.is_ok() {
            self.url.clone_from(&url);
            self.loaded_url = Some(url);
            // Navigation resets Servo's scroll position. Force
            // our scroll to be re-applied on the next paint.
            self.last_applied_scroll = None;
        } else {
            self.loaded_url = None;
            self.preview_canvas = None;
            // A load waits on the Servo worker, and this runs on the render
            // path, so an address that was never sent to it stays away.
            if accepted && let Some(session) = self.session.as_mut() {
                let _ = session.load_url(BLANK_URL);
            }
        }
        loaded
    }

    fn maybe_load_pending_url(&mut self) -> anyhow::Result<()> {
        let should_load = self
            .url_dirty_at
            .is_some_and(|dirty_at| dirty_at.elapsed() >= URL_LOAD_DEBOUNCE)
            && self.loaded_url.as_deref() != Some(self.url.as_str());
        if should_load {
            self.load_url_now()?;
            // A frame of the old page can have landed since the URL changed.
            self.preview_canvas = None;
        }
        Ok(())
    }

    /// Whether the page at the current URL has yet to show a frame, and can.
    fn awaits_page(&self) -> bool {
        self.load_failed.is_none() && (self.url_dirty_at.is_some() || self.preview_canvas.is_none())
    }

    fn maybe_reload(&mut self, time_secs: f64) -> anyhow::Result<()> {
        if self.refresh_interval_secs <= 0.0 {
            return Ok(());
        }
        let last_refresh = self.last_refresh_time_secs.unwrap_or(time_secs);
        if time_secs - last_refresh >= f64::from(self.refresh_interval_secs) {
            self.load_url_now()?;
            self.last_refresh_time_secs = Some(time_secs);
        }
        Ok(())
    }
}

impl Default for WebViewportRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectRenderer for WebViewportRenderer {
    fn init(&mut self, metadata: &EffectMetadata) -> anyhow::Result<()> {
        self.init_with_canvas_size(metadata, 640, 480)
    }

    fn init_with_canvas_size(
        &mut self,
        _metadata: &EffectMetadata,
        _canvas_width: u32,
        _canvas_height: u32,
    ) -> anyhow::Result<()> {
        self.destroy();
        let mut session = ServoSessionHandle::new_shared(self.session_config())?;
        let url = normalize_web_url_input(&self.url);
        validate_web_url(&url)?;
        if let Err(error) = session.load_url(&url) {
            note_servo_session_error("web viewport initial URL load failed", &error);
            self.load_failed = Some(format!("{error:#}"));
            self.loaded_url = None;
            let _ = session.load_url(BLANK_URL);
        } else {
            self.url.clone_from(&url);
            self.loaded_url = Some(url);
            self.load_failed = None;
        }
        let _ = session.request_render_cpu(Vec::new())?;
        self.last_refresh_time_secs = Some(0.0);
        self.session = Some(session);
        Ok(())
    }

    fn render_into(&mut self, input: &FrameInput<'_>, canvas: &mut Canvas) -> anyhow::Result<()> {
        prepare_target_canvas(canvas, input.canvas_width, input.canvas_height);
        canvas.clear();

        if let Err(error) = self.maybe_load_pending_url() {
            note_servo_session_error("web viewport URL load failed", &error);
        } else if let Err(error) = self.maybe_reload(input.time_secs) {
            note_servo_session_error("web viewport refresh failed", &error);
        }
        // A page that failed draws nothing over the layers below it, and the
        // session still holds the page before it.
        if self.load_failed.is_some() {
            canvas.fill(Rgba::TRANSPARENT);
            return Ok(());
        }

        let mut latest_source = None::<Canvas>;
        if let Some(session) = self.session.as_mut() {
            match session.poll_frame() {
                Ok(Some(frame)) => {
                    self.preview_canvas = Some(frame.clone());
                    latest_source = Some(frame);
                }
                Ok(None) => {}
                Err(error) => {
                    note_servo_session_error("web viewport frame polling failed", &error);
                    return Err(error);
                }
            }
        }

        if latest_source.is_none() {
            latest_source = self
                .session
                .as_ref()
                .and_then(ServoSessionHandle::last_canvas)
                .cloned();
        }

        if let Some(source) = latest_source.as_ref() {
            sample_viewport(
                canvas,
                source,
                self.viewport,
                self.fit_mode,
                self.brightness,
            );
        }

        if self
            .session
            .as_ref()
            .is_some_and(ServoSessionHandle::has_pending_render)
        {
            return Ok(());
        }

        let scripts = self.pending_scripts_for_render();
        let scroll_in_scripts = (!scripts.is_empty()).then_some((self.scroll_x, self.scroll_y));

        if let Some(session) = self.session.as_mut() {
            match session.request_render_cpu(scripts) {
                Ok(ServoRenderStatus::Submitted) => {
                    if let Some(scroll) = scroll_in_scripts {
                        self.last_applied_scroll = Some(scroll);
                    }
                }
                Ok(ServoRenderStatus::Pending) => {}
                Ok(ServoRenderStatus::Saturated) => {
                    bail!("Servo worker render queue is saturated")
                }
                Err(error) => {
                    note_servo_session_error("web viewport render request failed", &error);
                    return Err(error);
                }
            }
        }

        Ok(())
    }

    fn is_warming(&self) -> bool {
        self.session.is_some() && self.awaits_page()
    }

    fn failure(&self) -> Option<Cow<'_, str>> {
        self.load_failed.as_deref().map(Cow::Borrowed)
    }

    fn park(&mut self) {
        // A live web page keeps animating between renders; throttling it
        // stops its self-scheduled animation frames until the next render.
        if let Some(session) = self.session.as_ref()
            && let Err(error) = session.park()
        {
            tracing::debug!(%error, "Could not throttle the parked web viewport page");
        }
    }

    fn apply_controls(&mut self, batch: &ControlDeltaBatch<'_>) -> anyhow::Result<()> {
        for (control_id, value) in batch.changes {
            match control_id.as_str() {
                "url" => {
                    if let ControlValue::Text(url) | ControlValue::Enum(url) = value {
                        let normalized = normalize_web_url_input(url);
                        if normalized != self.url {
                            self.url = normalized;
                            self.loaded_url = None;
                            self.load_failed = None;
                            self.preview_canvas = None;
                            self.url_dirty_at = Some(Instant::now());
                        }
                    }
                }
                "viewport" => {
                    if let ControlValue::Rect(rect) = value {
                        self.viewport =
                            ViewportRect::new(rect.x, rect.y, rect.width, rect.height).clamp();
                    }
                }
                "fit_mode" => {
                    if let ControlValue::Enum(mode) | ControlValue::Text(mode) = value {
                        self.fit_mode = parse_fit_mode(mode);
                    }
                }
                "brightness" => {
                    if let Some(brightness) = value.as_effect_f32() {
                        self.brightness = brightness.clamp(0.0, 2.0);
                    }
                }
                "refresh_interval" => {
                    if let Some(interval) = value.as_effect_f32() {
                        self.refresh_interval_secs = interval.max(0.0);
                    }
                }
                "render_width" => {
                    if let Some(width) = value.as_effect_f32() {
                        self.render_width = width.round().clamp(640.0, 1920.0) as u32;
                        if let Some(session) = self.session.as_mut() {
                            session.resize(self.render_width, self.render_height);
                        }
                    }
                }
                "render_height" => {
                    if let Some(height) = value.as_effect_f32() {
                        self.render_height = height.round().clamp(360.0, 1080.0) as u32;
                        if let Some(session) = self.session.as_mut() {
                            session.resize(self.render_width, self.render_height);
                        }
                    }
                }
                "scroll_x" => {
                    if let Some(v) = value.as_effect_f32() {
                        self.scroll_x = v.round().clamp(0.0, SCROLL_AXIS_MAX) as i32;
                    }
                }
                "scroll_y" => {
                    if let Some(v) = value.as_effect_f32() {
                        self.scroll_y = v.round().clamp(0.0, SCROLL_AXIS_MAX) as i32;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn preview_canvas(&self) -> Option<Canvas> {
        self.preview_canvas.clone()
    }

    fn destroy(&mut self) {
        if let Some(session) = self.session.take()
            && let Err(error) = session.close()
        {
            note_servo_session_error("web viewport session close failed", &error);
        }
        self.preview_canvas = None;
        self.loaded_url = None;
        self.url_dirty_at = None;
        self.load_failed = None;
        // Scroll is bound to the session, so a fresh session must
        // re-dispatch the current scroll on its first paint.
        self.last_applied_scroll = None;
    }
}

fn parse_fit_mode(value: &str) -> FitMode {
    match value.trim().to_ascii_lowercase().as_str() {
        "contain" => FitMode::Contain,
        "stretch" => FitMode::Stretch,
        _ => FitMode::Cover,
    }
}

fn normalize_web_url_input(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() || has_url_scheme(trimmed) {
        return trimmed.to_owned();
    }

    if looks_like_host_input(trimmed) {
        format!("{}://{trimmed}", default_scheme_for_host_input(trimmed))
    } else {
        trimmed.to_owned()
    }
}

fn validate_web_url(url: &str) -> anyhow::Result<()> {
    if url.is_empty() {
        bail!("web viewport URL is empty");
    }
    let parsed = reqwest::Url::parse(url).context("web viewport URL must be an absolute URL")?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        bail!("web viewport only allows http/https URLs");
    }

    // Match on the parsed `Host` enum rather than `host_str()`: the string
    // form brackets IPv6 literals (`[::1]`), and that bracket text never
    // parses as an `IpAddr`, so a bracketed loopback/ULA host would slip
    // straight past the SSRF guard.
    match parsed.host() {
        None => bail!("web viewport URL host is missing"),
        Some(url::Host::Domain(domain)) => {
            // A trailing dot marks a fully-qualified name that resolves
            // identically, so strip it before the localhost comparison —
            // `localhost.` must not become a bypass.
            let domain = domain.strip_suffix('.').unwrap_or(domain);
            if domain.eq_ignore_ascii_case("localhost")
                || domain.to_ascii_lowercase().ends_with(".local")
            {
                bail!("web viewport rejects local hostnames");
            }
        }
        Some(url::Host::Ipv4(v4)) => {
            if v4.is_unspecified() || is_private_or_loopback_ip(IpAddr::V4(v4)) {
                bail!("web viewport rejects loopback/private IP addresses");
            }
        }
        Some(url::Host::Ipv6(v6)) => {
            if v6.is_unspecified() || is_private_or_loopback_ip(IpAddr::V6(v6)) {
                bail!("web viewport rejects loopback/private IP addresses");
            }
        }
    }

    Ok(())
}

fn is_private_or_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            // An IPv4-mapped IPv6 literal (::ffff:127.0.0.1) connects to the
            // embedded IPv4 address, so it must be classified as IPv4 — the
            // V6 predicates below would otherwise miss it.
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return mapped.is_private() || mapped.is_loopback() || mapped.is_link_local();
            }
            v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local()
        }
    }
}

fn has_url_scheme(value: &str) -> bool {
    value.contains("://")
        || value.starts_with("file:")
        || value.starts_with("about:")
        || value.starts_with("data:")
}

fn looks_like_host_input(value: &str) -> bool {
    if value.contains(char::is_whitespace) || value.starts_with('/') || value.starts_with('#') {
        return false;
    }

    let host = value.split('/').next().unwrap_or(value);
    let host = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    let host_without_port = host.rsplit_once(':').map_or(host, |(left, right)| {
        if right.chars().all(|ch| ch.is_ascii_digit()) {
            left
        } else {
            host
        }
    });

    host_without_port.eq_ignore_ascii_case("localhost")
        || host_without_port.contains('.')
        || host_without_port.parse::<IpAddr>().is_ok()
}

fn default_scheme_for_host_input(value: &str) -> &'static str {
    let host = value.split('/').next().unwrap_or(value);
    let host = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    let host_without_port = host.rsplit_once(':').map_or(host, |(left, right)| {
        if right.chars().all(|ch| ch.is_ascii_digit()) {
            left
        } else {
            host
        }
    });

    let host_lower = host_without_port.to_ascii_lowercase();
    #[allow(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "matching an mDNS hostname suffix, not a filesystem extension; the lowercase conversion above already normalizes case"
    )]
    let is_mdns_local = host_lower.ends_with(".local");
    if host_lower == "localhost" || is_mdns_local || host_without_port.parse::<IpAddr>().is_ok() {
        "http"
    } else {
        "https"
    }
}

fn controls() -> Vec<ControlDefinition> {
    vec![
        text_control(
            "url",
            "URL",
            "https://example.com",
            "Source",
            "HTTP or HTTPS URL to render through Servo.",
        ),
        rect_control(
            "viewport",
            "Viewport",
            ViewportRect::full(),
            "Source",
            "Normalized crop region sampled from the rendered page.",
            PreviewSource::WebViewport,
            None,
        ),
        dropdown_control(
            "fit_mode",
            "Fit",
            "Cover",
            &["Contain", "Cover", "Stretch"],
            "Output",
            "How the selected viewport maps into the effect canvas.",
        ),
        slider_control(
            "brightness",
            "Brightness",
            1.0,
            0.0,
            2.0,
            0.01,
            "Output",
            "Brightness multiplier applied after sampling the viewport.",
        ),
        slider_control(
            "refresh_interval",
            "Refresh",
            0.0,
            0.0,
            300.0,
            1.0,
            "Source",
            "Seconds between forced reloads. Zero disables automatic refresh.",
        ),
        slider_control(
            "render_width",
            "Render Width",
            1280.0,
            640.0,
            1920.0,
            160.0,
            "Source",
            "Servo render width before viewport sampling.",
        ),
        slider_control(
            "render_height",
            "Render Height",
            720.0,
            360.0,
            1080.0,
            90.0,
            "Source",
            "Servo render height before viewport sampling.",
        ),
        slider_control(
            "scroll_x",
            "Scroll X",
            0.0,
            0.0,
            SCROLL_AXIS_MAX,
            1.0,
            "Source",
            "Horizontal scroll offset in page pixels before sampling.",
        ),
        slider_control(
            "scroll_y",
            "Scroll Y",
            0.0,
            0.0,
            SCROLL_AXIS_MAX,
            1.0,
            "Source",
            "Vertical scroll offset in page pixels before sampling.",
        ),
    ]
}

pub(super) fn metadata() -> EffectMetadata {
    EffectMetadata {
        id: builtin_effect_id("web_viewport"),
        name: "Web Viewport".into(),
        author: "Hypercolor".into(),
        version: "0.1.0".into(),
        description:
            "Loads a webpage in Servo and samples a draggable viewport from the rendered page."
                .into(),
        category: EffectCategory::Source,
        tags: vec![
            "web".into(),
            "browser".into(),
            "servo".into(),
            "viewport".into(),
            "source".into(),
        ],
        controls: controls(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        source: EffectSource::Native {
            path: PathBuf::from("builtin/web_viewport"),
        },
        license: Some("Apache-2.0".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        WebViewportRenderer, default_scheme_for_host_input, is_private_or_loopback_ip,
        looks_like_host_input, normalize_web_url_input, validate_web_url,
    };
    use crate::effect::traits::EffectRenderer;
    use hypercolor_types::control::{ControlDeltaBatch, ControlId, ControlValue, SetRevision};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn apply_control(renderer: &mut WebViewportRenderer, name: &str, value: ControlValue) {
        let changes = [(ControlId::from(name), value)];
        renderer
            .apply_controls(&ControlDeltaBatch::new(SetRevision::default(), 0, &changes))
            .expect("web viewport renderer should accept admitted controls");
    }

    #[test]
    fn pending_scripts_are_empty_at_origin_with_no_dispatch_history() {
        let renderer = WebViewportRenderer::new();
        // Fresh renderer: scroll is (0, 0) and nothing has been applied
        // yet. Asking Servo to scrollTo(0, 0) every paint is wasted
        // work — the helper should skip the injection entirely.
        assert!(renderer.pending_scripts_for_render().is_empty());
    }

    #[test]
    fn pending_scripts_inject_absolute_scroll_when_nonzero() {
        let mut renderer = WebViewportRenderer::new();
        apply_control(&mut renderer, "scroll_y", ControlValue::Float(240.0));
        let scripts = renderer.pending_scripts_for_render();
        assert_eq!(scripts.len(), 1);
        // Absolute `scrollTo` with behaviour: 'instant' matches the
        // spec's promise that slider commits produce non-animated
        // scroll on the next Servo paint.
        assert!(
            scripts[0].contains("window.scrollTo(")
                && scripts[0].contains("left: 0")
                && scripts[0].contains("top: 240")
                && scripts[0].contains("behavior: 'instant'"),
            "script did not match expected shape: {:?}",
            scripts[0]
        );
    }

    #[test]
    fn a_page_is_awaited_until_it_shows_a_frame_or_fails() {
        let frame = || Some(hypercolor_types::canvas::Canvas::new(1, 1));
        let mut renderer = WebViewportRenderer::new();
        assert!(renderer.awaits_page(), "nothing has landed yet");
        renderer.preview_canvas = frame();
        assert!(!renderer.awaits_page(), "the page shows");

        apply_control(
            &mut renderer,
            "url",
            ControlValue::Text("https://example.org".into()),
        );
        renderer.preview_canvas = frame();
        assert!(renderer.awaits_page(), "a late frame of the old page");
        renderer.url_dirty_at = None;
        assert!(!renderer.awaits_page(), "the new page shows");

        renderer.preview_canvas = None;
        renderer.load_failed = Some("the page cannot load".to_owned());
        assert!(!renderer.awaits_page(), "the page cannot load");
        assert_eq!(renderer.failure().as_deref(), Some("the page cannot load"));
    }

    #[test]
    fn a_refused_address_is_not_awaited() {
        for address in ["192.168.1.8:8080", "homeassistant.local:8123", ""] {
            let mut renderer = WebViewportRenderer::new();
            renderer.preview_canvas = Some(hypercolor_types::canvas::Canvas::new(1, 1));
            apply_control(&mut renderer, "url", ControlValue::Text(address.into()));
            assert!(renderer.awaits_page(), "{address:?} has not been tried yet");

            let _ = renderer.load_url_now();
            assert!(!renderer.awaits_page(), "{address:?} never loads");
            assert!(renderer.has_failed(), "{address:?} failed");

            apply_control(
                &mut renderer,
                "url",
                ControlValue::Text("https://example.org".into()),
            );
            assert!(renderer.awaits_page(), "the next address is tried");
        }
    }

    #[test]
    fn pending_scripts_skip_when_scroll_unchanged_after_dispatch() {
        let mut renderer = WebViewportRenderer::new();
        apply_control(&mut renderer, "scroll_y", ControlValue::Float(500.0));
        // Simulate a previous successful dispatch (matches what
        // `render_into` records once the scripts reach Servo).
        renderer.last_applied_scroll = Some((0, 500));
        // Same scroll, no navigation in between — re-injecting would
        // just make Servo re-parse a no-op. Helper should return empty.
        assert!(renderer.pending_scripts_for_render().is_empty());
    }

    #[test]
    fn pending_scripts_re_inject_after_navigation_reset() {
        let mut renderer = WebViewportRenderer::new();
        apply_control(&mut renderer, "scroll_y", ControlValue::Float(500.0));
        renderer.last_applied_scroll = Some((0, 500));
        // Navigation (URL load / destroy) resets the dispatch memo;
        // `last_applied_scroll` returning to None should force a
        // re-inject on the next paint so the new page lands at the
        // user's intended scroll rather than the page's top.
        renderer.last_applied_scroll = None;
        assert_eq!(renderer.pending_scripts_for_render().len(), 1);
    }

    #[test]
    fn scroll_control_values_clamp_to_axis_max() {
        let mut renderer = WebViewportRenderer::new();
        apply_control(&mut renderer, "scroll_x", ControlValue::Float(-100.0));
        apply_control(&mut renderer, "scroll_y", ControlValue::Float(99_999.0));
        assert_eq!(renderer.scroll_x, 0);
        assert_eq!(renderer.scroll_y, 32_768);
    }

    #[test]
    fn normalize_web_url_input_trims_and_preserves_schemed_urls() {
        assert_eq!(
            normalize_web_url_input("  https://example.com/path  "),
            "https://example.com/path"
        );
        assert_eq!(
            normalize_web_url_input("http://example.com"),
            "http://example.com"
        );
    }

    #[test]
    fn normalize_web_url_input_prepends_https_for_bare_hosts() {
        assert_eq!(
            normalize_web_url_input("example.com/widgets"),
            "https://example.com/widgets"
        );
        assert_eq!(
            normalize_web_url_input("localhost:9430"),
            "http://localhost:9430"
        );
        assert_eq!(
            normalize_web_url_input("192.168.1.8:8080"),
            "http://192.168.1.8:8080"
        );
    }

    #[test]
    fn host_detection_skips_relative_and_fragment_inputs() {
        assert!(looks_like_host_input("127.0.0.1:8080"));
        assert!(!looks_like_host_input("/dashboard"));
        assert!(!looks_like_host_input("#anchor"));
        assert!(!looks_like_host_input("example path"));
    }

    #[test]
    fn local_hosts_default_to_http() {
        assert_eq!(default_scheme_for_host_input("localhost:3000"), "http");
        assert_eq!(default_scheme_for_host_input("127.0.0.1"), "http");
        assert_eq!(default_scheme_for_host_input("printer.local"), "http");
        assert_eq!(default_scheme_for_host_input("example.com"), "https");
    }

    #[test]
    fn private_or_loopback_ip_detection_matches_url_policy() {
        assert!(is_private_or_loopback_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(is_private_or_loopback_ip(IpAddr::V4(Ipv4Addr::new(
            192, 168, 1, 5
        ))));
        assert!(is_private_or_loopback_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!is_private_or_loopback_ip(IpAddr::V4(Ipv4Addr::new(
            8, 8, 8, 8
        ))));

        // IPv4-mapped IPv6 literals must be classified by their embedded
        // IPv4 address so they cannot slip past the SSRF policy.
        assert!(is_private_or_loopback_ip(IpAddr::V6(
            Ipv4Addr::LOCALHOST.to_ipv6_mapped()
        )));
        assert!(is_private_or_loopback_ip(IpAddr::V6(
            Ipv4Addr::new(192, 168, 1, 1).to_ipv6_mapped()
        )));
        assert!(!is_private_or_loopback_ip(IpAddr::V6(
            Ipv4Addr::new(8, 8, 8, 8).to_ipv6_mapped()
        )));
    }

    #[test]
    fn validate_web_url_rejects_ssrf_targets() {
        // Bracketed IPv6 literals are the regression that motivated routing
        // through the parsed `Host` enum — `host_str()` would hand these to
        // `IpAddr::parse` with brackets still attached and silently allow them.
        for url in [
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[fc00::1]/",
            "http://[fe80::1]/",
            "http://[::]/",
            "http://0.0.0.0:9420/",
            "http://127.0.0.1/",
            "http://127.1/dashboard",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://2130706433/",
            "http://localhost/",
            "http://localhost./",
            "http://printer.local/",
            "http://printer.local./",
            "ftp://example.com/resource",
            "file:///etc/passwd",
        ] {
            assert!(
                validate_web_url(url).is_err(),
                "expected SSRF guard to reject {url}"
            );
        }
    }

    #[test]
    fn validate_web_url_allows_public_destinations() {
        for url in [
            "https://example.com/",
            "https://example.com./path",
            "http://8.8.8.8/",
            "http://[2001:4860:4860::8888]/",
        ] {
            assert!(
                validate_web_url(url).is_ok(),
                "expected public destination {url} to be allowed"
            );
        }
    }
}
