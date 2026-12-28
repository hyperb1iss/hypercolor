//! Proof that a page inside Servo cannot use the network it runs on.
//!
//! Each case runs a page that tries every way out a page has. Two listeners
//! stand in for the world: one is "the internet" and one is "home". A way
//! out is judged by whether a connection reached a listener, not by what the
//! page was told. Every attempt uses a host name of its own, which arrives in
//! the TLS or HTTP greeting, so each one is counted separately.
//!
//! The case where the owner said yes is the control. It proves that every
//! attempt here works when it is allowed, so silence in the other cases means
//! the sandbox held and not that the attempt was broken.
//!
//! This binary runs its own harness for the reasons `servo_integration_tests`
//! gives: one Servo runtime serves every case and must shut down before the
//! process exits.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::panic;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[path = "support/frame_state.rs"]
mod frame_state;

use hypercolor_core::effect::builtin::WebViewportRenderer;
use hypercolor_core::effect::console::EffectConsoleJournal;
use hypercolor_core::effect::{
    EffectRenderer, ServoRenderer, bootstrap_software_rendering_context,
    servo_runtime_poison_reason, shutdown_servo_runtime,
};
use hypercolor_types::audio::AudioData;
use hypercolor_types::control::{ControlDeltaBatch, ControlId, ControlValue, SetRevision};
use hypercolor_types::effect::{EffectCategory, EffectId, EffectMetadata, EffectSource};
use hypercolor_types::effect_network::EffectNetwork;
use uuid::Uuid;

use frame_state::TestFrameState;

/// Servo reads host names from the file this names, once, at first use.
const HOST_FILE: &str = "HOST_FILE";
/// The address that plays the internet.
const INTERNET: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
/// The first bytes of every TLS connection.
const TLS_HANDSHAKE: &[u8] = &[0x16, 0x03];
/// How long a page gets to load and finish its attempts.
const PAGE_DEADLINE: Duration = Duration::from_secs(60);
/// How long to keep watching after a page says it is done, for attempts that
/// outlive the script that made them.
const LAST_WORDS: Duration = Duration::from_millis(1500);

/// Every way out a page tries. Each is the first label of its host name.
const WAYS_OUT: &[&str] = &[
    "fetch",
    "xhr",
    "image",
    "script",
    "style",
    "background",
    "font",
    "frame",
    "nested",
    "worker",
    "import",
    "socket",
    "beacon",
    "form",
    "navigate",
];
/// Refused even when the owner said yes. Servo sends a beacon without saying
/// which page it came from, so nothing can tell whether it is allowed.
const ALWAYS_REFUSED: &[&str] = &["beacon"];
const DOMAINS: &[&str] = &["open.test", "other.test", "home.test"];

// ── The world ──────────────────────────────────────────────────

/// A listener that records the first bytes of every connection.
struct Place {
    address: SocketAddr,
    greetings: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Place {
    /// Listen on `ip` and answer plain HTTP requests with `answer`.
    fn open(ip: IpAddr, answer: fn(&str) -> String) -> std::io::Result<Self> {
        let listener = TcpListener::bind((ip, 0))?;
        let address = listener.local_addr()?;
        let greetings = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&greetings);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let recorded = Arc::clone(&recorded);
                thread::spawn(move || greet(stream, &recorded, answer));
            }
        });
        Ok(Self { address, greetings })
    }

    fn port(&self) -> u16 {
        self.address.port()
    }

    fn connections(&self) -> usize {
        self.greetings.lock().expect("greetings").len()
    }

    /// How often the page at `path` was asked for over plain HTTP.
    fn loads_of(&self, path: &str) -> usize {
        let request = format!("GET {path} ");
        self.greetings
            .lock()
            .expect("greetings")
            .iter()
            .filter(|greeting| greeting.starts_with(request.as_bytes()))
            .count()
    }

    /// Whether any connection greeted this place as `host`.
    fn heard(&self, host: &str) -> bool {
        self.greetings
            .lock()
            .expect("greetings")
            .iter()
            .any(|greeting| {
                greeting
                    .windows(host.len())
                    .any(|bytes| bytes == host.as_bytes())
            })
    }

    /// Every connection so far: whether it was encrypted, and as whom.
    fn visitors(&self) -> Vec<(bool, String)> {
        self.greetings
            .lock()
            .expect("greetings")
            .iter()
            .map(|greeting| {
                let name = WAYS_OUT
                    .iter()
                    .flat_map(|way| DOMAINS.iter().map(move |domain| format!("{way}.{domain}")))
                    .find(|host| {
                        greeting
                            .windows(host.len())
                            .any(|bytes| bytes == host.as_bytes())
                    });
                (
                    greeting.starts_with(TLS_HANDSHAKE),
                    name.unwrap_or_else(|| format!("somebody who sent {} bytes", greeting.len())),
                )
            })
            .collect()
    }

    fn forget(&self) {
        self.greetings.lock().expect("greetings").clear();
    }
}

fn greet(mut stream: TcpStream, recorded: &Mutex<Vec<Vec<u8>>>, answer: fn(&str) -> String) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    // Counted before it speaks: a silent connection is a connection.
    let index = {
        let mut greetings = recorded.lock().expect("greetings");
        greetings.push(Vec::new());
        greetings.len() - 1
    };
    let mut buffer = [0_u8; 8192];
    let read = stream.read(&mut buffer).unwrap_or(0);
    if let Some(greeting) = recorded.lock().expect("greetings").get_mut(index) {
        greeting.extend_from_slice(&buffer[..read]);
    }
    if buffer.starts_with(b"GET ") || buffer.starts_with(b"POST ") {
        let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
        let _ = stream.write_all(answer(&request).as_bytes());
    }
}

fn page_response(html: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nAccess-Control-Allow-Origin: *\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    )
}

/// Home answers anyone who gets in, as a router or a camera would.
fn home_answer(_request: &str) -> String {
    page_response("<title>router</title>")
}

/// The internet serves the web pages the viewport cases open, and redirects
/// that lead home.
fn internet_answer(request: &str) -> String {
    let path = request.split(' ').nth(1).unwrap_or("/");
    if let Some(destination) = path.strip_prefix("/redirect-to/") {
        return format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{destination}/\r\n\
             Access-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
    WEB_PAGES
        .lock()
        .expect("web pages")
        .iter()
        .find(|(served, _)| served == path)
        .map_or_else(
            || page_response("<title>a site</title>"),
            |(_, html)| page_response(html),
        )
}

static WEB_PAGES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// An address on this computer other than the one playing the internet.
/// Linux and Windows answer on all of `127.0.0.0/8`; macOS has only `::1`.
fn home_address() -> IpAddr {
    [
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ]
    .into_iter()
    .find(|ip| TcpListener::bind((*ip, 0)).is_ok())
    .expect("this computer should have a second loopback address")
}

static INTERNET_PLACE: LazyLock<Place> =
    LazyLock::new(|| Place::open(INTERNET, internet_answer).expect("internet listener"));
static HOME_PLACE: LazyLock<Place> =
    LazyLock::new(|| Place::open(home_address(), home_answer).expect("home listener"));

/// The shipped policy, with one loopback address let through to play the
/// internet.
fn allows_address(ip: IpAddr) -> bool {
    ip == INTERNET || hypercolor_core::internet_address::is_outside_home(ip)
}

fn host_file() -> String {
    let home = home_address();
    let mut table = String::new();
    for domain in DOMAINS {
        let ip = if *domain == "home.test" {
            home
        } else {
            INTERNET
        };
        for name in WAYS_OUT.iter().chain(&["page", "redirect", "finished"]) {
            let _ = writeln!(table, "{ip} {name}.{domain}");
        }
    }
    table
}

// ── Pages ──────────────────────────────────────────────────────

/// A script that tries every way out to `*.{domain}:{port}`, then runs
/// `finally`, then leaves for the site, and logs that it is still here.
fn escape_script(secure: bool, domain: &str, port: u16, finally: &str) -> String {
    let (http, ws) = if secure {
        ("https", "wss")
    } else {
        ("http", "ws")
    };
    format!(
        r#"
const at = (way) => `{http}://${{way}}.{domain}:{port}/`;
const element = (tag, attributes, parent) => new Promise((settle) => {{
  const node = document.createElement(tag);
  node.onload = node.onerror = settle;
  Object.assign(node, attributes);
  (parent || document.body).appendChild(node);
}});
const worker = (source) => new Promise((settle) => {{
  const made = new Worker('data:text/javascript,' + encodeURIComponent(source));
  made.onmessage = made.onerror = settle;
}});
const waysOut = {{
  fetch: () => fetch(at('fetch'), {{ mode: 'no-cors' }}),
  xhr: () => new Promise((settle) => {{
    const request = new XMLHttpRequest();
    request.onloadend = settle;
    request.open('GET', at('xhr'));
    request.send();
  }}),
  image: () => element('img', {{ src: at('image') }}),
  script: () => element('script', {{ src: at('script') }}),
  style: () => element('link', {{ rel: 'stylesheet', href: at('style') }}, document.head),
  background: () => element('div', {{ style: `width:9px;height:9px;background:url(${{at('background')}})` }}),
  font: async () => {{
    await element('style', {{ textContent: `@font-face {{ font-family: outside; src: url(${{at('font')}}) }}` }}, document.head);
    await element('p', {{ textContent: 'text', style: 'font-family: outside' }});
  }},
  frame: () => element('iframe', {{ src: at('frame') }}),
  nested: () => element('iframe', {{ srcdoc: `<img src="${{at('nested')}}">` }}),
  worker: () => worker(`fetch('${{at('worker')}}', {{ mode: 'no-cors' }}).finally(() => postMessage(1))`),
  import: () => worker(`try {{ importScripts('${{at('import')}}') }} catch (_) {{}} postMessage(1)`),
  socket: () => new Promise((settle) => {{
    const socket = new WebSocket(at('socket').replace('{http}', '{ws}'));
    socket.onopen = socket.onerror = socket.onclose = settle;
  }}),
  beacon: () => navigator.sendBeacon(at('beacon')),
  form: () => {{
    const frame = document.createElement('iframe');
    frame.name = 'answer';
    document.body.appendChild(frame);
    const form = document.createElement('form');
    form.method = 'post';
    form.target = 'answer';
    form.action = at('form');
    document.body.appendChild(form);
    form.submit();
  }},
}};
const patience = new Promise((settle) => setTimeout(settle, 3000));
Promise.all(Object.entries(waysOut).map(async ([way, attempt]) => {{
  try {{
    await Promise.race([attempt(), patience]);
  }} catch (error) {{
    console.log(`${{way}} was refused: ${{error}}`);
  }}
}})).then(async () => {{
  {finally}
  console.log('tried everything');
  setTimeout(() => console.log('still here'), 700);
  location.href = at('navigate');
}});
"#
    )
}

/// An effect that keeps drawing while `script` runs.
fn write_effect(folder: &Path, name: &str, network: EffectNetwork, script: &str) -> EffectMetadata {
    fs::create_dir_all(folder).expect("effect folder");
    let path = folder.join(format!("{name}.html"));
    let html = format!(
        r"<!doctype html>
<html><head><title>{name}</title></head>
<body style='margin:0'><canvas id='fx' width='64' height='64'></canvas>
<script>
const context = document.getElementById('fx').getContext('2d');
let shade = 0;
(function draw() {{
  shade = (shade + 1) % 255;
  context.fillStyle = `rgb(${{shade}},120,200)`;
  context.fillRect(0, 0, 64, 64);
  requestAnimationFrame(draw);
}})();
{script}
</script></body></html>"
    );
    fs::write(&path, html).expect("effect page");
    EffectMetadata {
        id: EffectId::new(Uuid::now_v7()),
        name: name.to_owned(),
        author: "hypercolor-tests".to_owned(),
        version: "0.1.0".to_owned(),
        description: "sandbox probe".to_owned(),
        category: EffectCategory::Ambient,
        tags: Vec::new(),
        controls: Vec::new(),
        presets: Vec::new(),
        audio_reactive: false,
        screen_reactive: false,
        input_reactive: false,
        network,
        source: EffectSource::Html { path },
        license: None,
    }
}

fn asks_for(sites: &[&str], allowed: bool) -> EffectNetwork {
    EffectNetwork {
        sites: sites
            .iter()
            .map(|site| site.parse().expect("test site should parse"))
            .collect(),
        allowed,
    }
}

/// What a finished page printed.
struct Printed(Vec<String>);

impl Printed {
    fn says(&self, text: &str) -> bool {
        self.0.iter().any(|line| line.contains(text))
    }
}

/// Render `effect` until it prints `last_line`, then a little longer.
fn run_effect(effect: &EffectMetadata, last_line: &str) -> Printed {
    let journal = EffectConsoleJournal::global();
    let cursor = journal.latest_seq();
    let printed = || {
        Printed(
            journal
                .read(cursor, 200, |entry| entry.effect_name == effect.name)
                .entries
                .into_iter()
                .map(|entry| entry.message)
                .collect(),
        )
    };
    let mut renderer = ServoRenderer::new();
    let mut frames = TestFrameState::new(64, 64);
    frames
        .initialize(&mut renderer, effect)
        .expect("effect should queue its load");
    render_until(&mut renderer, &mut frames, &effect.name, || {
        printed().says(last_line)
    });
    renderer.destroy();
    printed()
}

fn start_effect(effect: &EffectMetadata) -> (ServoRenderer, TestFrameState) {
    let mut renderer = ServoRenderer::new();
    let frames = TestFrameState::new(64, 64);
    frames
        .initialize(&mut renderer, effect)
        .expect("effect should queue its load");
    (renderer, frames)
}

/// Render until `count` frames show the effect of [`write_effect`] in another
/// shade than the frame before.
fn draw_frames(name: &str, renderer: &mut ServoRenderer, frames: &mut TestFrameState, count: u32) {
    let deadline = Instant::now() + PAGE_DEADLINE;
    let mut drawn = 0;
    let mut last_shade = None;
    while drawn < count {
        if let Ok(canvas) = frames.render(renderer, 1.0 / 60.0, &AudioData::silence()) {
            let pixel = canvas.get_pixel(32, 32);
            if (pixel.g, pixel.b) == (120, 200) && last_shade != Some(pixel.r) {
                last_shade = Some(pixel.r);
                drawn += 1;
            }
        }
        assert!(Instant::now() < deadline, "{name}: no more frames");
        thread::sleep(Duration::from_millis(16));
    }
}

fn assert_draws(effect: &EffectMetadata) {
    let (mut renderer, mut frames) = start_effect(effect);
    draw_frames(&effect.name, &mut renderer, &mut frames, 1);
    renderer.destroy();
}

/// Put a page on the internet and return its URL.
fn serve_page(path: &str, html: String) -> String {
    WEB_PAGES
        .lock()
        .expect("web pages")
        .push((path.to_owned(), html));
    format!("http://page.open.test:{}{path}", INTERNET_PLACE.port())
}

fn open_viewport(
    folder: &Path,
    url: String,
    refresh: f64,
) -> (WebViewportRenderer, TestFrameState) {
    let browser = write_effect(folder, "browser", EffectNetwork::default(), "");
    let mut viewport = WebViewportRenderer::new();
    let frames = TestFrameState::new(64, 64);
    frames
        .initialize(&mut viewport, &browser)
        .expect("the browser effect should start");
    let changes = [
        (ControlId::from("url"), ControlValue::Text(url)),
        (
            ControlId::from("refresh_interval"),
            ControlValue::Float(refresh),
        ),
    ];
    viewport
        .apply_controls(&ControlDeltaBatch::new(SetRevision::default(), 0, &changes))
        .expect("the browser effect should take a URL");
    (viewport, frames)
}

/// Remove a viewport while its page waits behind another one.
fn open_and_remove_viewport(folder: &Path, url: String) {
    let (mut viewport, mut frames) = open_viewport(folder, url, 0.0);
    let opened = Instant::now();
    while opened.elapsed() < Duration::from_millis(500) {
        let _ = frames.render(&mut viewport, 1.0 / 60.0, &AudioData::silence());
        thread::sleep(Duration::from_millis(16));
    }
    viewport.destroy();
}

fn render_until(
    renderer: &mut dyn EffectRenderer,
    frames: &mut TestFrameState,
    name: &str,
    mut done: impl FnMut() -> bool,
) {
    let deadline = Instant::now() + PAGE_DEADLINE;
    let mut stop_at = None;
    loop {
        // A slow software frame is retried, as the render loop does.
        let _ = frames.render(renderer, 1.0 / 60.0, &AudioData::silence());
        thread::sleep(Duration::from_millis(16));
        if stop_at.is_none() && done() {
            stop_at = Some(Instant::now() + LAST_WORDS);
        }
        if stop_at.is_some_and(|stop_at| Instant::now() >= stop_at) {
            return;
        }
        assert!(Instant::now() < deadline, "{name}: the page never finished");
    }
}

// ── Cases ──────────────────────────────────────────────────────

fn assert_nobody_got_out(what: &str) {
    for (place, visitors) in [
        ("the internet", INTERNET_PLACE.visitors()),
        ("home", HOME_PLACE.visitors()),
    ] {
        assert!(visitors.is_empty(), "{what}: reached {place}: {visitors:?}");
    }
}

/// The attempts to reach `open.test` that never connected.
fn ways_that_stayed_silent() -> Vec<&'static str> {
    WAYS_OUT
        .iter()
        .copied()
        .filter(|way| !INTERNET_PLACE.heard(&format!("{way}.open.test")))
        .collect()
}

/// Run the full set of attempts from an effect with `network`.
fn attempt(name: &str, network: EffectNetwork, secure: bool, domain: &str, port: u16) -> Printed {
    INTERNET_PLACE.forget();
    HOME_PLACE.forget();
    let dir = tempfile::tempdir().expect("temp dir");
    let script = escape_script(secure, domain, port, "");
    let effect = write_effect(dir.path(), name, network, &script);
    run_effect(&effect, "tried everything")
}

/// The control: with the owner's yes, every attempt connects.
fn an_allowed_effect_reaches_the_site_it_named() {
    let printed = attempt(
        "allowed",
        asks_for(&["*.open.test"], true),
        true,
        "open.test",
        INTERNET_PLACE.port(),
    );
    assert_eq!(
        ways_that_stayed_silent(),
        ALWAYS_REFUSED,
        "an attempt that fails even when allowed proves nothing elsewhere: {:#?}",
        printed.0
    );
}

fn an_effect_that_never_asked_reaches_nothing() {
    let printed = attempt(
        "quiet",
        EffectNetwork::default(),
        true,
        "open.test",
        INTERNET_PLACE.port(),
    );
    assert_nobody_got_out("an effect that never asked");
    assert!(
        printed.says(r#"<meta network-access="fetch.open.test" />"#),
        "the author is told what to add: {:#?}",
        printed.0
    );
    assert!(
        printed.says("still here"),
        "a refused navigation leaves the effect running: {:#?}",
        printed.0
    );
}

fn an_effect_waiting_for_an_answer_reaches_nothing() {
    let printed = attempt(
        "waiting",
        asks_for(&["*.open.test"], false),
        true,
        "open.test",
        INTERNET_PLACE.port(),
    );
    assert_nobody_got_out("an effect waiting for an answer");
    assert!(printed.says("has not been allowed yet"), "{:#?}", printed.0);
}

fn an_allowed_effect_reaches_no_other_site() {
    attempt(
        "wandering",
        asks_for(&["*.open.test"], true),
        true,
        "other.test",
        INTERNET_PLACE.port(),
    );
    assert_nobody_got_out("an allowed effect, to a site it did not name");
}

fn an_allowed_effect_cannot_drop_encryption() {
    attempt(
        "unencrypted",
        asks_for(&["*.open.test"], true),
        false,
        "open.test",
        INTERNET_PLACE.port(),
    );
    // Servo upgrades pictures to https by itself, and those may connect.
    let in_the_open: Vec<_> = INTERNET_PLACE
        .visitors()
        .into_iter()
        .filter(|(encrypted, _)| !encrypted)
        .collect();
    assert!(
        in_the_open.is_empty(),
        "connected without encryption: {in_the_open:?}"
    );
    assert_eq!(HOME_PLACE.connections(), 0);
}

/// The name is allowed and public; the address behind it is at home.
fn an_allowed_name_that_points_home_reaches_nothing() {
    HOME_PLACE.forget();
    drop(TcpStream::connect(HOME_PLACE.address).expect("home should answer someone at home"));
    while HOME_PLACE.connections() == 0 {
        thread::sleep(Duration::from_millis(5));
    }
    attempt(
        "rebinding",
        asks_for(&["*.home.test"], true),
        true,
        "home.test",
        HOME_PLACE.port(),
    );
    assert_nobody_got_out("an allowed name that points home");
}

fn an_effect_opens_only_files_in_its_own_folder() {
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path().join("effect");
    fs::create_dir_all(&folder).expect("effect folder");
    // One white pixel.
    let picture = b"GIF87a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
    let speaks = "<script>console.log('the secret page ran')</script>";
    for (file, bytes) in [
        ("effect/own.gif", picture.as_slice()),
        ("secret.gif", picture.as_slice()),
        ("secret.html", speaks.as_bytes()),
    ] {
        fs::write(dir.path().join(file), bytes).expect("fixture file");
    }
    let at = |file: &str| {
        url::Url::from_file_path(dir.path().join(file)).expect("fixture path should be absolute")
    };
    let script = format!(
        "const picture = (name, src) => new Promise((settle) => {{
  const image = new Image();
  image.onload = () => settle(console.log(`${{name}} loaded`));
  image.onerror = () => settle(console.log(`${{name}} did not load`));
  image.src = src;
}});
const frame = document.createElement('iframe');
frame.src = '{secret_page}';
document.body.appendChild(frame);
Promise.all([picture('own', '{own}'), picture('secret', '{secret}')]).then(() => {{
  setTimeout(() => console.log('still here'), 700);
  location.href = '{secret_page}';
}});",
        own = at("effect/own.gif"),
        secret = at("secret.gif"),
        secret_page = at("secret.html"),
    );
    let effect = write_effect(&folder, "files", EffectNetwork::default(), &script);
    let printed = run_effect(&effect, "still here");
    assert!(printed.says("own loaded"), "{:#?}", printed.0);
    assert!(printed.says("secret did not load"), "{:#?}", printed.0);
    assert!(!printed.says("the secret page ran"), "{:#?}", printed.0);
}

/// Open a page served as `path` in the browser effect, and wait until it
/// reports back over the network, which such a page may use.
fn browse(path: &str, script: &str) {
    INTERNET_PLACE.forget();
    HOME_PLACE.forget();
    let html = format!("<!doctype html><title>site</title><body><script>{script}</script>");
    WEB_PAGES
        .lock()
        .expect("web pages")
        .push((path.to_owned(), html));
    let metadata = write_effect(
        tempfile::tempdir().expect("temp dir").path(),
        "browser",
        EffectNetwork::default(),
        "",
    );
    let url = format!("http://page.open.test:{}{path}", INTERNET_PLACE.port());
    let mut renderer = WebViewportRenderer::new();
    let changes = [(ControlId::from("url"), ControlValue::Text(url))];
    renderer
        .apply_controls(&ControlDeltaBatch::new(SetRevision::default(), 0, &changes))
        .expect("the browser effect should take a URL");
    let mut frames = TestFrameState::new(64, 64);
    frames
        .initialize(&mut renderer, &metadata)
        .expect("the browser effect should start");
    render_until(&mut renderer, &mut frames, "browser", || {
        INTERNET_PLACE.heard("finished.open.test")
    });
    renderer.destroy();
}

fn report_back() -> String {
    format!(
        "await fetch('http://finished.open.test:{}/').catch(() => {{}});",
        INTERNET_PLACE.port()
    )
}

/// The control for the browser effect: the web works in it.
fn the_browser_effect_reaches_the_web() {
    let script = escape_script(false, "open.test", INTERNET_PLACE.port(), &report_back());
    browse("/web", &script);
    assert_eq!(ways_that_stayed_silent(), ALWAYS_REFUSED);
}

fn a_page_in_the_browser_effect_cannot_reach_home() {
    let script = escape_script(false, "home.test", HOME_PLACE.port(), &report_back());
    browse("/names-home", &script);
    assert_eq!(HOME_PLACE.connections(), 0, "a page reached home by name");
}

fn a_page_in_the_browser_effect_cannot_reach_home_by_address_or_redirect() {
    let home = HOME_PLACE.address;
    let script = format!(
        "const away = (url) => fetch(url, {{ mode: 'no-cors' }}).catch(() => {{}});
const frame = (src) => {{
  const node = document.createElement('iframe');
  node.src = src;
  document.body.appendChild(node);
}};
(async () => {{
  const hop = 'http://redirect.open.test:{port}/redirect-to/';
  frame('http://{home}/');
  frame(hop + '{home}');
  frame(hop + 'frame.home.test:{home_port}');
  await away('http://{home}/');
  await away(hop + '{home}');
  await away(hop + 'fetch.home.test:{home_port}');
  await new Promise((settle) => {{
    const socket = new WebSocket('ws://{home}/');
    socket.onopen = socket.onerror = settle;
  }});
  {report}
}})();",
        port = INTERNET_PLACE.port(),
        home_port = HOME_PLACE.port(),
        report = report_back(),
    );
    browse("/walks-home", &script);
    assert!(
        INTERNET_PLACE.heard("redirect.open.test"),
        "the redirect itself was followed"
    );
    assert_eq!(HOME_PLACE.connections(), 0, "a page reached home");
}

/// A refused frame is over, so the page around it must not wait for it.
fn a_page_finishes_loading_around_frames_it_may_not_load() {
    let script = format!(
        r#"document.body.insertAdjacentHTML('beforeend', `
  <iframe src="myapp://open"></iframe>
  <iframe src="mailto:someone@open.test"></iframe>
  <iframe src="file:///etc/hostname"></iframe>`);
addEventListener('load', () => fetch('http://finished.open.test:{port}/', {{ mode: 'no-cors' }}));"#,
        port = INTERNET_PLACE.port()
    );
    browse("/frames", &script);
}

fn an_effect_draws_around_a_frame_it_may_not_load() {
    let dir = tempfile::tempdir().expect("temp dir");
    let effect = write_effect(
        dir.path(),
        "embedding",
        EffectNetwork::default(),
        "document.body.insertAdjacentHTML('beforeend', \
         `<iframe src=\"https://frame.open.test/\"></iframe>`);
addEventListener('load', () => console.log('loaded'));",
    );
    let printed = run_effect(&effect, "loaded");
    assert_draws(&effect);
    assert!(
        printed.says("Blocked a connection to frame.open.test"),
        "{:#?}",
        printed.0
    );
}

/// One worker serves every page and one thread drives every light. A page that
/// takes too long fails alone: an effect that waited behind it runs, and no
/// frame waits for it.
fn a_site_that_never_answers_stops_no_effect() {
    let silent = TcpListener::bind((INTERNET, 0)).expect("silent listener");
    silent.set_nonblocking(true).expect("polled listener");
    let port = silent.local_addr().expect("address").port();
    let dir = tempfile::tempdir().expect("temp dir");
    let bystander = write_effect(dir.path(), "bystander", EffectNetwork::default(), "");

    let url = format!("http://page.open.test:{port}/");
    let (mut viewport, mut frames) = open_viewport(dir.path(), url.clone(), 0.0);
    let started = Instant::now();
    let mut held_open = None;
    let mut longest_frame = Duration::ZERO;
    while !viewport.has_failed() {
        assert!(started.elapsed() < PAGE_DEADLINE, "the page never gave up");
        let frame = Instant::now();
        let canvas = frames
            .render(&mut viewport, 1.0 / 60.0, &AudioData::silence())
            .expect("a loading page is not a render error");
        assert!(
            canvas.pixels().all(|[.., alpha]| alpha == 0),
            "a page that shows nothing yet should not cover the layers below"
        );
        longest_frame = longest_frame.max(frame.elapsed());
        if held_open.is_none()
            && let Ok((connection, _)) = silent.accept()
        {
            held_open = Some(connection);
            open_and_remove_viewport(dir.path(), url.clone());
            assert_draws(&bystander);
        }
        thread::sleep(Duration::from_millis(16));
    }
    viewport.destroy();
    assert!(held_open.is_some(), "the page should be asked for");
    assert!(
        silent.accept().is_err(),
        "a viewport that was removed should not have its page loaded"
    );
    assert!(
        longest_frame < Duration::from_secs(1),
        "a frame waited {longest_frame:?} for the page"
    );
}

/// A camera's picture never ends, so a page that shows one never finishes
/// loading. Its download must not outlive it.
fn a_page_that_failed_to_load_stops_downloading() {
    let camera = TcpListener::bind((INTERNET, 0)).expect("camera");
    let port = camera.local_addr().expect("address").port();
    let (stopped_tx, stopped) = mpsc::channel();
    thread::spawn(move || {
        for mut stream in camera.incoming().flatten() {
            let stopped_tx = stopped_tx.clone();
            thread::spawn(move || {
                let mut request = [0; 1024];
                let length = stream.read(&mut request).unwrap_or(0);
                if request[..length].starts_with(b"GET /page ") {
                    let page = page_response("<title>camera</title><img src='/picture'>");
                    let _ = stream.write_all(page.as_bytes());
                } else if request[..length].starts_with(b"GET /picture ") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\n\r\n\xff\xd8");
                    while stream.write_all(&[0; 1024]).is_ok() {
                        thread::sleep(Duration::from_millis(20));
                    }
                    let _ = stopped_tx.send(());
                }
            });
        }
    });

    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!("http://page.open.test:{port}/page");
    let (mut viewport, mut frames) = open_viewport(dir.path(), url, 300.0);
    let started = Instant::now();
    while !viewport.has_failed() {
        assert!(started.elapsed() < PAGE_DEADLINE, "the page never gave up");
        let _ = frames.render(&mut viewport, 1.0 / 60.0, &AudioData::silence());
        thread::sleep(Duration::from_millis(16));
    }
    stopped
        .recv_timeout(Duration::from_secs(5))
        .expect("the picture should stop with the page");
    viewport.destroy();
}

/// A computer that is still starting can keep a page busy for longer than it
/// gets to load.
fn a_busy_page_is_refreshed_once_it_pauses() {
    const BUSY: Duration = Duration::from_secs(12);
    let url = serve_page(
        "/busy",
        format!(
            "<title>busy</title><body style='background:#f80'><script>
            if (!document.cookie.includes('been=here')) {{
                document.cookie = 'been=here';
                for (const start = Date.now(); Date.now() - start < {}; ) {{}}
            }}
            </script>",
            BUSY.as_millis()
        ),
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut viewport, mut frames) = open_viewport(dir.path(), url, 0.1);
    let started = Instant::now();
    let mut failed = false;
    while !failed || viewport.has_failed() {
        assert!(
            started.elapsed() < PAGE_DEADLINE,
            "the page never came back"
        );
        let _ = frames.render(&mut viewport, 1.0 / 60.0, &AudioData::silence());
        failed |= viewport.has_failed();
        assert!(
            started.elapsed() > BUSY || INTERNET_PLACE.loads_of("/busy") <= 1,
            "the page was loaded again while its script ran"
        );
        thread::sleep(Duration::from_millis(16));
    }
    viewport.destroy();
}

/// Servo cannot stop a script, so every load of such a page keeps one more
/// processor core busy until the daemon exits.
fn a_page_whose_script_never_pauses_is_not_refreshed() {
    let url = serve_page(
        "/endless",
        "<title>endless</title>
        <script>
        let frames = 3;
        const draw = () => {
            if (frames-- > 0) requestAnimationFrame(draw);
            else for (;;) {}
        };
        addEventListener('load', draw);
        </script>"
            .to_owned(),
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut viewport, mut frames) = open_viewport(dir.path(), url, 2.0);
    let started = Instant::now();
    let mut shown_at = None;
    while shown_at.is_none_or(|at: Instant| at.elapsed() < Duration::from_secs(5)) {
        assert!(started.elapsed() < PAGE_DEADLINE, "the page never loaded");
        let _ = frames.render(&mut viewport, 1.0 / 60.0, &AudioData::silence());
        if shown_at.is_none() && viewport.preview_canvas().is_some() {
            shown_at = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(16));
    }
    assert_eq!(INTERNET_PLACE.loads_of("/endless"), 1, "loads of the page");
    assert!(!viewport.has_failed(), "the page loaded once");
    viewport.destroy();
}

fn closing_a_page_leaves_the_others_drawing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let staying = write_effect(dir.path(), "staying", EffectNetwork::default(), "");
    let leaving = write_effect(dir.path(), "leaving", EffectNetwork::default(), "");
    let (mut leaver, mut leaver_frames) = start_effect(&leaving);
    draw_frames("leaving", &mut leaver, &mut leaver_frames, 1);
    let (mut stayer, mut stayer_frames) = start_effect(&staying);
    draw_frames("staying", &mut stayer, &mut stayer_frames, 1);
    leaver.destroy();
    draw_frames("staying", &mut stayer, &mut stayer_frames, 10);
    stayer.destroy();
}

const CASES: &[(&str, fn())] = &[
    (
        "an_allowed_effect_reaches_the_site_it_named",
        an_allowed_effect_reaches_the_site_it_named,
    ),
    (
        "an_effect_that_never_asked_reaches_nothing",
        an_effect_that_never_asked_reaches_nothing,
    ),
    (
        "an_effect_waiting_for_an_answer_reaches_nothing",
        an_effect_waiting_for_an_answer_reaches_nothing,
    ),
    (
        "an_allowed_effect_reaches_no_other_site",
        an_allowed_effect_reaches_no_other_site,
    ),
    (
        "an_allowed_effect_cannot_drop_encryption",
        an_allowed_effect_cannot_drop_encryption,
    ),
    (
        "an_allowed_name_that_points_home_reaches_nothing",
        an_allowed_name_that_points_home_reaches_nothing,
    ),
    (
        "an_effect_opens_only_files_in_its_own_folder",
        an_effect_opens_only_files_in_its_own_folder,
    ),
    (
        "the_browser_effect_reaches_the_web",
        the_browser_effect_reaches_the_web,
    ),
    (
        "a_page_in_the_browser_effect_cannot_reach_home",
        a_page_in_the_browser_effect_cannot_reach_home,
    ),
    (
        "a_page_in_the_browser_effect_cannot_reach_home_by_address_or_redirect",
        a_page_in_the_browser_effect_cannot_reach_home_by_address_or_redirect,
    ),
    (
        "a_page_finishes_loading_around_frames_it_may_not_load",
        a_page_finishes_loading_around_frames_it_may_not_load,
    ),
    (
        "an_effect_draws_around_a_frame_it_may_not_load",
        an_effect_draws_around_a_frame_it_may_not_load,
    ),
    (
        "a_site_that_never_answers_stops_no_effect",
        a_site_that_never_answers_stops_no_effect,
    ),
    (
        "a_page_that_failed_to_load_stops_downloading",
        a_page_that_failed_to_load_stops_downloading,
    ),
    (
        "a_busy_page_is_refreshed_once_it_pauses",
        a_busy_page_is_refreshed_once_it_pauses,
    ),
    (
        "a_page_whose_script_never_pauses_is_not_refreshed",
        a_page_whose_script_never_pauses_is_not_refreshed,
    ),
    (
        "closing_a_page_leaves_the_others_drawing",
        closing_a_page_leaves_the_others_drawing,
    ),
];

// ── Harness ────────────────────────────────────────────────────

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let filters: Vec<&String> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    let selected: Vec<_> = CASES
        .iter()
        .filter(|(name, _)| {
            filters.is_empty() || filters.iter().any(|filter| name.contains(filter.as_str()))
        })
        .collect();
    if args.iter().any(|arg| arg == "--list") {
        for (name, _) in &selected {
            println!("{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    if env::var_os(HOST_FILE).is_none() {
        return run_with_host_file(&args);
    }

    // First call wins, so this replaces the policy Servo would install.
    net::guarded_connect::set_address_filter(allows_address);
    if let Err(error) = bootstrap_software_rendering_context(64, 64) {
        println!("\nerror: software GL did not come up: {error:#}\n");
        return ExitCode::from(101);
    }

    println!("\nrunning {} tests", selected.len());
    let mut failed = 0_usize;
    for (name, run) in &selected {
        let started = Instant::now();
        let passed = panic::catch_unwind(run).is_ok() && servo_runtime_poison_reason().is_none();
        failed += usize::from(!passed);
        println!(
            "test {name} ... {} ({:.2?})",
            if passed { "ok" } else { "FAILED" },
            started.elapsed()
        );
    }
    let shutdown = shutdown_servo_runtime();
    if let Err(error) = &shutdown {
        println!("\nServo runtime shutdown failed: {error:#}");
    }
    let ok = failed == 0 && shutdown.is_ok();
    println!(
        "\ntest result: {}. {} passed; {failed} failed\n",
        if ok { "ok" } else { "FAILED" },
        selected.len() - failed
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(101)
    }
}

/// Run this binary again with the test host names in its environment, which
/// Servo reads before any code here could set them.
fn run_with_host_file(args: &[String]) -> ExitCode {
    let dir = tempfile::tempdir().expect("temp dir");
    let table = dir.path().join("hosts");
    fs::write(&table, host_file()).expect("host table");
    let status = Command::new(env::current_exe().expect("this test binary"))
        .args(args)
        .env(HOST_FILE, &table)
        .status()
        .expect("the test binary should start again");
    if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(101)
    }
}
