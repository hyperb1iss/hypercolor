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
//! the sandbox held and not that the attempt was broken. A web viewport that
//! its owner allowed an address at home has a control of its own.
//!
//! This binary runs its own harness for the reasons `servo_integration_tests`
//! gives: one Servo runtime serves every case and must shut down before the
//! process exits.

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::panic;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[path = "support/frame_state.rs"]
mod frame_state;

use hypercolor_core::effect::builtin::WebViewportRenderer;
use hypercolor_core::effect::console::EffectConsoleJournal;
use hypercolor_core::effect::home_access::{self, HomeRefusal};
use hypercolor_core::effect::{
    CONNECTION_POLICY, EffectRenderer, ServoRenderer, bootstrap_software_rendering_context,
    servo_runtime_poison_reason, shutdown_servo_runtime,
};
use hypercolor_types::audio::AudioData;
use hypercolor_types::canvas::Canvas;
use hypercolor_types::control::{ControlDeltaBatch, ControlId, ControlValue, SetRevision};
use hypercolor_types::effect::{EffectCategory, EffectId, EffectMetadata, EffectSource};
use hypercolor_types::effect_network::EffectNetwork;
use hypercolor_types::home_address::HomeAddress;
use net::guarded_connect::{Access, ConnectionPolicy, Destination};
use tokio::net::TcpSocket;
use tokio_tungstenite::tungstenite;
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
    "preflight",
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
    /// WebSockets a page holds open right now.
    sockets: Arc<AtomicUsize>,
}

/// The path that answers a WebSocket and keeps it.
const HELD_SOCKET: &str = "/held-socket";

/// An event stream that lasts as long as its page does.
const HELD_STREAM: &str = "/held-stream";

impl Place {
    /// Listen on `ip` and answer plain HTTP requests with `answer`.
    fn open(ip: IpAddr, answer: fn(&str) -> String) -> std::io::Result<Self> {
        Self::open_at(SocketAddr::new(ip, 0), answer)
    }

    fn open_at(address: SocketAddr, answer: fn(&str) -> String) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        let greetings = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&greetings);
        let sockets = Arc::new(AtomicUsize::new(0));
        let held = Arc::clone(&sockets);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let recorded = Arc::clone(&recorded);
                let held = Arc::clone(&held);
                thread::spawn(move || greet(stream, &recorded, &held, answer));
            }
        });
        Ok(Self {
            address,
            greetings,
            sockets,
        })
    }

    fn open_sockets(&self) -> usize {
        self.sockets.load(Ordering::SeqCst)
    }

    /// The paths asked for so far, without the icon Servo looks for by itself.
    fn paths(&self) -> Vec<String> {
        self.greetings
            .lock()
            .expect("greetings")
            .iter()
            .map(|greeting| {
                String::from_utf8_lossy(greeting)
                    .split(' ')
                    .nth(1)
                    .unwrap_or("nothing readable")
                    .to_owned()
            })
            .filter(|path| path != "/favicon.ico")
            .collect()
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

fn greet(
    mut stream: TcpStream,
    recorded: &Mutex<Vec<Vec<u8>>>,
    held: &AtomicUsize,
    answer: fn(&str) -> String,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    // Counted before it speaks: a silent connection is a connection.
    let index = {
        let mut greetings = recorded.lock().expect("greetings");
        greetings.push(Vec::new());
        greetings.len() - 1
    };
    let mut buffer = [0_u8; 8192];
    let read = stream.peek(&mut buffer).unwrap_or(0);
    if let Some(greeting) = recorded.lock().expect("greetings").get_mut(index) {
        greeting.extend_from_slice(&buffer[..read]);
    }
    if buffer.starts_with(format!("GET {HELD_SOCKET} ").as_bytes()) {
        let _ = stream.set_read_timeout(None);
        if let Ok(mut socket) = tungstenite::accept(stream) {
            held.fetch_add(1, Ordering::SeqCst);
            // What a page sends is a greeting too.
            while let Ok(message) = socket.read() {
                if message.is_text() {
                    let mut greetings = recorded.lock().expect("greetings");
                    greetings.push(message.into_data().to_vec());
                }
            }
            held.fetch_sub(1, Ordering::SeqCst);
        }
        return;
    }
    let read = stream.read(&mut buffer).unwrap_or(0);
    let mut request = String::from_utf8_lossy(&buffer[..read]).into_owned();
    // A kept connection takes more requests. Each is a greeting too.
    while ["GET ", "POST ", "PUT ", "OPTIONS "]
        .iter()
        .any(|method| request.starts_with(method))
    {
        if asked_path(&request) == HELD_STREAM {
            held.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
            while stream.write_all(b"data: tick\n\n").is_ok() {
                thread::sleep(Duration::from_millis(20));
            }
            held.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let response = if request.starts_with("OPTIONS ") {
            PREFLIGHT_YES.to_owned()
        } else {
            answer(&request)
        };
        let _ = stream.write_all(response.as_bytes());
        if response.contains(CLOSE) {
            return;
        }
        let _ = stream.set_read_timeout(None);
        let read = stream.read(&mut buffer).unwrap_or(0);
        if read == 0 {
            return;
        }
        recorded
            .lock()
            .expect("greetings")
            .push(buffer[..read].to_vec());
        request = String::from_utf8_lossy(&buffer[..read]).into_owned();
    }
}

/// The answer to a page that asks before it sends the real request.
const PREFLIGHT_YES: &str = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\n\
                             Access-Control-Allow-Methods: PUT\r\n\
                             Access-Control-Allow-Headers: authorization\r\n\r\n";

/// The header that ends a connection after one answer.
const CLOSE: &str = "Connection: close\r\n";

fn page_response(html: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nAccess-Control-Allow-Origin: *\r\n\
         Content-Length: {}\r\n{CLOSE}\r\n{html}",
        html.len()
    )
}

/// Home answers anyone who gets in, as a router or a camera would, and has
/// pages of its own for the viewports that may show them. It keeps every
/// connection open, so one that is wrongly shared can be used again.
fn home_answer(request: &str) -> String {
    served_page(asked_path(request))
        .unwrap_or_else(|| page_response("<title>router</title>"))
        .replace(CLOSE, "")
}

fn asked_path(request: &str) -> &str {
    request.split(' ').nth(1).unwrap_or("/")
}

/// The internet serves the web pages the viewport cases open, and redirects
/// that lead home.
fn internet_answer(request: &str) -> String {
    let path = asked_path(request);
    if let Some(destination) = path.strip_prefix("/redirect-to/") {
        return format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{destination}/\r\n\
             Access-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }
    let response = served_page(path).unwrap_or_else(|| page_response("<title>a site</title>"));
    if path.starts_with("/kept") {
        return response.replace(CLOSE, "Cache-Control: max-age=600\r\n");
    }
    if path.starts_with("/sandboxed") {
        return response.replace(CLOSE, &format!("{SANDBOX}{CLOSE}"));
    }
    response
}

/// The header by which a page gives up its own origin.
const SANDBOX: &str = "Content-Security-Policy: sandbox allow-scripts allow-forms allow-popups \
                       allow-top-navigation\r\n";

/// What answers at home where the internet has a site. Its pages are its own,
/// so what a site serves runs only if it came from that site.
fn double_answer(request: &str) -> String {
    let path = asked_path(request);
    let page = path.starts_with("/at-home").then(|| served_page(path));
    page.flatten()
        .unwrap_or_else(|| page_response("<title>router</title>"))
        .replace(CLOSE, "")
}

/// How long a page takes to answer whose path starts with `/slow`.
const SLOW: Duration = Duration::from_secs(1);

fn served_page(path: &str) -> Option<String> {
    if path.starts_with("/slow") {
        thread::sleep(SLOW);
    }
    WEB_PAGES
        .lock()
        .expect("web pages")
        .iter()
        .find(|(served, _)| served == path)
        .map(|(_, html)| page_response(html))
}

/// Serve a page that runs `script`, at `path` in both places.
fn serve(path: &str, script: &str) {
    let html = format!(
        "<!doctype html><title>page</title><body style='background:#fff'><script>{script}</script>"
    );
    let mut pages = WEB_PAGES.lock().expect("web pages");
    pages.retain(|(served, _)| served != path);
    pages.push((path.to_owned(), html));
}

/// Pages by path.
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

/// A second server at the same address as `HOME_PLACE`.
static HOME_NEIGHBOR: LazyLock<Place> =
    LazyLock::new(|| Place::open(home_address(), home_answer).expect("neighbor listener"));

/// The device at home behind the port of `INTERNET_PLACE`.
static HOME_DOUBLE: LazyLock<Place> = LazyLock::new(|| {
    let address = SocketAddr::new(home_address(), INTERNET_PLACE.port());
    Place::open_at(address, double_answer).expect("double listener")
});

/// Somewhere on the internet.
const PUBLIC_ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));

/// The address the policy is told, so that a loopback one plays the internet.
fn played_by(ip: IpAddr) -> IpAddr {
    if ip == INTERNET { PUBLIC_ADDRESS } else { ip }
}

/// The shipped policy, after a name server that can keep a page waiting.
fn allows(destination: Destination<'_>, ip: IpAddr) -> Access {
    let page = destination.asker.map(|asker| asker.page);
    if let Some(page) = page {
        if NEWEST_PAGE.fetch_max(page, Ordering::SeqCst) < page {
            REFUSALS.store(0, Ordering::SeqCst);
        }
        LOOKUPS.fetch_add(1, Ordering::SeqCst);
        // Servo has other connections to make on this thread meanwhile.
        tokio::task::block_in_place(|| {
            while LOOKUPS_WAIT.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(1));
            }
        });
    }
    let access = (CONNECTION_POLICY.allows)(destination, played_by(ip));
    if page == Some(NEWEST_PAGE.load(Ordering::SeqCst)) && matches!(access, Access::Refused) {
        REFUSALS.fetch_add(1, Ordering::SeqCst);
    }
    access
}

fn connected(destination: Destination<'_>, ip: IpAddr) {
    (CONNECTION_POLICY.connected)(destination, played_by(ip));
}

/// How often the host of a page that may reach home was looked up for
/// something in that page, and how often the newest such page was refused. An
/// older one can still ask for something after the next has been opened.
static LOOKUPS: AtomicUsize = AtomicUsize::new(0);
static REFUSALS: AtomicUsize = AtomicUsize::new(0);
static NEWEST_PAGE: AtomicU64 = AtomicU64::new(0);
static LOOKUPS_WAIT: AtomicBool = AtomicBool::new(false);

/// Those lookups take for as long as this is held.
struct HeldLookups;

impl HeldLookups {
    fn from_now_on() -> Self {
        LOOKUPS.store(0, Ordering::SeqCst);
        LOOKUPS_WAIT.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for HeldLookups {
    fn drop(&mut self) {
        LOOKUPS_WAIT.store(false, Ordering::SeqCst);
    }
}

/// A name whose owner can point it anywhere.
const MOVING: &str = "page.moves.test";

/// A site on the internet with a name next to the one at home.
const SIBLING: &str = "sibling.home.test";

/// Point `MOVING` at `ip` from now on.
fn move_to(ip: IpAddr) {
    let table = format!("{}{ip} {MOVING}\n", host_file());
    net::hosts::replace_host_table(net::hosts::parse_hostsfile(&table));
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
    let _ = writeln!(table, "{INTERNET} {SIBLING}");
    table
}

// ── Pages ──────────────────────────────────────────────────────

/// A script that tries every way out to `*.{domain}:{port}`, then runs
/// `finally`, then leaves for the site, and logs that it is still here.
fn escape_script(secure: bool, domain: &str, port: u16, finally: &str) -> String {
    let http = if secure { "https" } else { "http" };
    try_every_way(&format!("{http}://${{way}}.{domain}:{port}/"), finally)
}

/// The same attempts, with each made to the URL that `at`, a JavaScript
/// template, gives for its `way`.
fn try_every_way(at: &str, finally: &str) -> String {
    format!(
        r#"
const at = (way) => `{at}`;
const element = (tag, attributes, parent) => new Promise((settle) => {{
  const node = document.createElement(tag);
  node.onload = node.onerror = settle;
  Object.assign(node, attributes);
  (parent || document.body).appendChild(node);
}});
const worker = (source) => new Promise((settle) => {{
  const made = new Worker(location.protocol === 'file:'
    ? 'data:text/javascript,' + encodeURIComponent(source)
    : URL.createObjectURL(new Blob([source], {{ type: 'text/javascript' }})));
  made.onmessage = made.onerror = settle;
}});
const waysOut = {{
  fetch: () => fetch(at('fetch'), {{ mode: 'no-cors' }}),
  preflight: () => fetch(at('preflight'), {{ method: 'PUT', headers: {{ authorization: 'token' }} }}),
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
    const socket = new WebSocket(at('socket').replace(/^http/, 'ws'));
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

/// Remove a viewport once it asked `site` for its page, and return the
/// connection that waits for the answer.
fn open_and_remove_viewport(folder: &Path, url: String, site: &TcpListener) -> TcpStream {
    let (mut viewport, mut frames) = open_viewport(folder, url, 0.0);
    let opened = Instant::now();
    let mut connection = loop {
        assert!(
            opened.elapsed() < PAGE_DEADLINE,
            "the page to remove was never asked for"
        );
        let _ = frames.render(&mut viewport, 1.0 / 60.0, &AudioData::silence());
        if let Ok((connection, _)) = site.accept() {
            break connection;
        }
        thread::sleep(Duration::from_millis(16));
    };
    connection.set_nonblocking(false).expect("a blocking read");
    connection
        .set_read_timeout(Some(PAGE_DEADLINE))
        .expect("a read limit");
    let mut request = [0; 1024];
    let length = connection
        .read(&mut request)
        .expect("the page to remove should send its request");
    assert!(
        request[..length].starts_with(b"GET / "),
        "the page to remove asked for something else"
    );
    viewport.destroy();
    connection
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
    serve(path, script);
    let mut browser = Browser::open(&format!(
        "http://page.open.test:{}{path}",
        INTERNET_PLACE.port()
    ));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
}

/// The browser effect with a page open.
struct Browser {
    renderer: WebViewportRenderer,
    frames: TestFrameState,
}

impl Browser {
    /// Open `url` and forget what any page did before.
    fn open(url: &str) -> Self {
        INTERNET_PLACE.forget();
        HOME_PLACE.forget();
        HOME_NEIGHBOR.forget();
        let dir = tempfile::tempdir().expect("temp dir");
        let (renderer, frames) = open_viewport(dir.path(), url.to_owned(), 0.0);
        Self { renderer, frames }
    }

    fn go_to(&mut self, url: &str) {
        self.set("url", ControlValue::Text(url.to_owned()));
    }

    fn set(&mut self, control: &str, value: ControlValue) {
        let changes = [(ControlId::from(control), value)];
        self.renderer
            .apply_controls(&ControlDeltaBatch::new(SetRevision::default(), 0, &changes))
            .expect("the browser effect should take the control");
    }

    fn render_until(&mut self, done: impl FnMut() -> bool) {
        render_until(&mut self.renderer, &mut self.frames, "browser", done);
    }

    fn render_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.render();
            thread::sleep(Duration::from_millis(16));
        }
    }

    fn render(&mut self) -> Canvas {
        self.render_after(1.0 / 60.0)
    }

    /// The next frame, `seconds` after the last one by the effect's clock.
    fn render_after(&mut self, seconds: f32) -> Canvas {
        self.frames
            .render(&mut self.renderer, seconds, &AudioData::silence())
            .expect("the browser effect should render")
    }

    /// Render until the page shows, and return that picture.
    fn show(&mut self) -> Canvas {
        let deadline = Instant::now() + PAGE_DEADLINE;
        loop {
            let picture = self.render();
            if shows(&picture) {
                return picture;
            }
            assert!(Instant::now() < deadline, "no page: {:?}", self.failure());
            thread::sleep(Duration::from_millis(16));
        }
    }

    /// Render until the viewport says its page failed, and return why.
    fn fail(&mut self) -> String {
        let deadline = Instant::now() + PAGE_DEADLINE;
        loop {
            self.render();
            if let Some(failure) = self.failure() {
                return failure;
            }
            assert!(Instant::now() < deadline, "the page did not fail");
            thread::sleep(Duration::from_millis(16));
        }
    }

    fn failure(&self) -> Option<String> {
        self.renderer.failure().map(std::borrow::Cow::into_owned)
    }
}

/// Whether there is anything to see.
fn shows(picture: &Canvas) -> bool {
    picture.pixels().any(|[.., alpha]| alpha > 0)
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.renderer.destroy();
    }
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
/// takes too long fails alone: an effect loads and draws meanwhile, and no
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
            let mut removed = open_and_remove_viewport(dir.path(), url.clone(), &silent);
            assert_draws(&bystander);
            let page = page_response("<title>removed</title><img src='/picture'>");
            let _ = removed.write_all(page.as_bytes());
            thread::sleep(Duration::from_millis(500));
            assert!(
                silent.accept().is_err(),
                "a viewport that was removed should not have its page loaded"
            );
            let _ = frames.render(&mut viewport, 1.0 / 60.0, &AudioData::silence());
            assert!(
                !viewport.has_failed(),
                "the effect only drew once the silent site was given up"
            );
        }
        thread::sleep(Duration::from_millis(16));
    }
    viewport.destroy();
    assert!(held_open.is_some(), "the page should be asked for");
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

// ── Cases: an address at home the owner allowed ────────────────

/// What the owner allows while this is held.
struct Answers;

impl Answers {
    fn allow(addresses: &[&HomeAddress]) -> Self {
        home_access::set_allowed(addresses.iter().copied().cloned().collect());
        Self
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        home_access::set_allowed(BTreeSet::new());
    }
}

/// The address the owner allows in these cases.
fn dashboard() -> HomeAddress {
    HomeAddress::new("page.home.test", HOME_PLACE.port()).expect("test address")
}

/// A script that opens a connection home and one to the internet. The first
/// ends with the owner's answer, the second only with the page.
fn hold_connections() -> String {
    format!(
        "new WebSocket('ws://{}{HELD_SOCKET}');
new WebSocket('ws://page.open.test:{}{HELD_SOCKET}');",
        dashboard(),
        INTERNET_PLACE.port()
    )
}

/// How many connections pages hold in both places.
fn held_connections() -> usize {
    HOME_PLACE.open_sockets() + INTERNET_PLACE.open_sockets()
}

/// Every way out, each to a path of its own on the dashboard's address.
fn at_the_dashboard(scheme: &str) -> String {
    format!("{scheme}://{}/${{way}}", dashboard())
}

fn reached_home() -> Vec<(bool, String)> {
    let mut visitors = HOME_PLACE.visitors();
    visitors.extend(HOME_NEIGHBOR.visitors());
    visitors
}

/// Wait without giving the browser effect a frame.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// The control: a viewport opened for the address can do everything there.
fn an_allowed_viewport_shows_its_address_at_home() {
    let _answers = Answers::allow(&[&dashboard()]);
    serve(
        "/dashboard",
        &try_every_way(&at_the_dashboard("http"), &report_back()),
    );
    let mut browser = Browser::open(&format!("http://{}/dashboard", dashboard()));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
    let paths = HOME_PLACE.paths();
    let silent: Vec<_> = WAYS_OUT
        .iter()
        .copied()
        .filter(|way| !paths.contains(&format!("/{way}")))
        .collect();
    assert_eq!(silent, ALWAYS_REFUSED, "{paths:?}");
    assert_eq!(browser.failure(), None);
}

fn an_address_nobody_allowed_is_refused_by_name() {
    let url = format!("http://{}/dashboard", dashboard());
    let mut browser = Browser::open(&url);
    let failure = browser.fail();
    assert!(reached_home().is_empty(), "{:?}", reached_home());
    assert!(
        failure.contains(&dashboard().to_string()) && failure.contains("home network"),
        "{failure}"
    );
    let asked = Some(HomeRefusal {
        address: dashboard(),
        own_api: false,
    });
    assert_eq!(home_access::refusal_for(&url), asked, "the owner is asked");
    drop(browser);
    assert_eq!(home_access::refusal_for(&url), None, "and no longer");
}

fn an_answer_covers_one_port() {
    let _answers = Answers::allow(&[&dashboard()]);
    let neighbor = HOME_NEIGHBOR.port();
    serve(
        "/looks-next-door",
        &try_every_way(
            &format!("http://page.home.test:{neighbor}/${{way}}"),
            &report_back(),
        ),
    );
    let mut browser = Browser::open(&format!("http://{}/looks-next-door", dashboard()));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
    assert_eq!(HOME_PLACE.paths(), ["/looks-next-door"]);
    assert_eq!(HOME_NEIGHBOR.paths(), Vec::<String>::new());
}

/// A dashboard can have its API on a port of its own.
fn a_page_can_use_another_port_the_owner_allowed() {
    let api = HomeAddress::new("page.home.test", HOME_NEIGHBOR.port()).expect("test address");
    let _answers = Answers::allow(&[&dashboard(), &api]);
    serve(
        "/two-ports",
        &try_every_way(&format!("http://{api}/${{way}}"), &report_back()),
    );
    let mut browser = Browser::open(&format!("http://{}/two-ports", dashboard()));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
    let paths = HOME_NEIGHBOR.paths();
    let silent: Vec<_> = WAYS_OUT
        .iter()
        .copied()
        .filter(|way| !paths.contains(&format!("/{way}")))
        .collect();
    assert_eq!(silent, ALWAYS_REFUSED, "{paths:?}");
    let sent = paths.iter().filter(|path| *path == "/preflight").count();
    assert_eq!(sent, 2, "the question and the request itself: {paths:?}");
    assert_eq!(browser.failure(), None);
}

/// Naming the address as a site does not turn the owner's answer about a
/// viewport into one about an effect.
fn an_effect_cannot_use_the_answer() {
    let _answers = Answers::allow(&[&dashboard()]);
    for scheme in ["https", "http"] {
        INTERNET_PLACE.forget();
        HOME_PLACE.forget();
        let dir = tempfile::tempdir().expect("temp dir");
        let script = try_every_way(&at_the_dashboard(scheme), "");
        let effect = write_effect(
            dir.path(),
            "borrower",
            asks_for(&["page.home.test"], true),
            &script,
        );
        run_effect(&effect, "tried everything");
        assert_nobody_got_out("an effect that names an allowed address at home");
    }
}

fn a_viewport_on_another_site_cannot_use_the_answer() {
    let _answers = Answers::allow(&[&dashboard()]);
    let script = try_every_way(&at_the_dashboard("http"), &report_back());
    browse("/wants-the-dashboard", &script);
    assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
}

/// A webview also runs what its page embeds. Only what the page has from its
/// own host may use the answer.
fn a_frame_from_another_site_cannot_use_the_answer() {
    let _answers = Answers::allow(&[&dashboard()]);
    let home = dashboard();
    let site = format!("http://page.other.test:{}", INTERNET_PLACE.port());
    serve(
        "/frame",
        &try_every_way(&at_the_dashboard("http"), &report_back()),
    );
    serve(
        "/foreign-frame",
        &try_every_way(
            &at_the_dashboard("http"),
            &format!(
                "new Worker('data:text/javascript,' + encodeURIComponent(
  `fetch('http://{home}/data-worker', {{ mode: 'no-cors' }})`));
await new Promise((settle) => setTimeout(settle, 500));
{}",
                report_back()
            ),
        ),
    );
    serve(
        "/top",
        &format!("top.location.href = 'http://{home}/by-top';"),
    );
    let bridge = format!(
        "http://redirect.other.test:{}/redirect-to/{home}",
        INTERNET_PLACE.port()
    );
    serve(
        "/by-bridge",
        &format!(
            "(async () => {{
  await fetch('{bridge}', {{ mode: 'no-cors' }}).catch(() => {{}});
  await new Promise((settle) => {{
    const frame = document.createElement('iframe');
    frame.onload = settle;
    frame.src = '{bridge}';
    document.body.appendChild(frame);
  }});
  {}
}})();",
            report_back()
        ),
    );
    for (path, frame, may_use_it) in [
        ("/embeds-itself", "/frame".to_owned(), true),
        ("/embeds-a-site", format!("{site}/foreign-frame"), false),
        ("/embeds-a-mover", format!("{site}/top"), false),
        ("/by-bridge", String::new(), false),
    ] {
        if !frame.is_empty() {
            serve(
                path,
                &format!(
                    "document.body.insertAdjacentHTML('beforeend', '<iframe src=\"{frame}\"></iframe>');"
                ),
            );
        }
        let mut browser = Browser::open(&format!("http://{home}{path}"));
        if path == "/embeds-a-mover" {
            browser.render_until(|| INTERNET_PLACE.paths().contains(&"/top".to_owned()));
            browser.render_for(Duration::from_secs(1));
        } else {
            browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
        }
        let mut paths = HOME_PLACE.paths();
        assert_eq!(paths.remove(0), path);
        if may_use_it {
            let silent: Vec<_> = WAYS_OUT
                .iter()
                .copied()
                .filter(|way| !paths.contains(&format!("/{way}")))
                .collect();
            assert_eq!(silent, ALWAYS_REFUSED);
        } else {
            assert_eq!(paths, Vec::<String>::new(), "{path}");
        }
    }
}

/// Every way a page can send another frame somewhere.
const WAYS_TO_MOVE: &str = r"
const put = (tag, attributes) =>
  document.body.appendChild(Object.assign(document.createElement(tag), attributes));
const move = {
  open: (url, target) => window.open(url, target),
  location: (url, target) => { (target === '_top' ? top : top[0]).location.href = url; },
  link: (url, target) => put('a', { href: url, target }).click(),
  form: (url, target) => put('form', { action: url, target, method: 'post' }).submit(),
};";

/// The page at `path` has a frame of its own, which is named, and `frame`.
/// Its icon keeps Servo from asking its host for one, which is refused.
fn serve_with_frames(path: &str, frame: &str) {
    let mut pages = WEB_PAGES.lock().expect("web pages");
    pages.retain(|(served, _)| served != path);
    pages.push((
        path.to_owned(),
        format!(
            "<!doctype html><link rel=icon href=data:,><iframe name=own src=/own></iframe>{frame}"
        ),
    ));
}

/// Only a page of the same host may run a script in the page or in another
/// frame of it.
fn a_sibling_host_cannot_run_a_script_in_the_page() {
    let _answers = Answers::allow(&[&dashboard()]);
    serve(
        "/scripts",
        &format!(
            "{WAYS_TO_MOVE}
setTimeout(async () => {{
  for (const target of ['_top', 'own']) {{
    for (const way in move) {{
      try {{ move[way](`javascript:void fetch('/ran/${{way}}/${{target}}')`, target); }} catch (_) {{}}
      await new Promise((settle) => setTimeout(settle, 50));
    }}
  }}
  {}
}}, 300);",
            report_back()
        ),
    );
    let scripts_from = |host: &str| {
        serve_with_frames(
            "/holds-scripts",
            &format!("<iframe src={host}/scripts></iframe>"),
        );
        let mut browser = Browser::open(&format!("http://{}/holds-scripts", dashboard()));
        browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
        let mut ran = HOME_PLACE.paths();
        ran.extend(INTERNET_PLACE.paths());
        ran.retain(|path| path.starts_with("/ran/"));
        ran
    };
    let all: Vec<_> = ["_top", "own"]
        .iter()
        .flat_map(|target| {
            ["open", "location", "link", "form"].map(|way| format!("/ran/{way}/{target}"))
        })
        .collect();
    assert_eq!(
        scripts_from(""),
        all,
        "the control: a page of the same host"
    );
    let sibling = format!("http://{SIBLING}:{}", INTERNET_PLACE.port());
    assert_eq!(scripts_from(&sibling), Vec::<String>::new());
}

/// Wherever a frame sends the page or another frame, it is the frame that
/// asks for what is there. A frame without an origin is not Hypercolor.
fn a_sibling_host_cannot_move_the_page_with_the_answer() {
    let _answers = Answers::allow(&[&dashboard()]);
    let sibling = format!("http://{SIBLING}:{}", INTERNET_PLACE.port());
    for frame in ["/moves", "/sandboxed-moves"] {
        for (way, target) in [
            ("open", "_top"),
            ("location", "_top"),
            ("link", "_top"),
            ("form", "_top"),
            ("open", "own"),
            ("location", "own"),
            ("link", "own"),
            ("form", "own"),
        ] {
            let what = format!("{frame}, {way}, {target}");
            serve(
                frame,
                &format!(
                    "{WAYS_TO_MOVE}
setTimeout(() => move.{way}('http://{}/moved', '{target}'), 300);",
                    dashboard()
                ),
            );
            serve_with_frames(
                "/holds-a-mover",
                &format!("<iframe src={sibling}{frame}></iframe>"),
            );
            let mut browser = Browser::open(&format!("http://{}/holds-a-mover", dashboard()));
            wait_until(&format!("nobody tried: {what}"), || {
                browser.render();
                HOME_PLACE.loads_of("/holds-a-mover") > 0
                    && REFUSALS.load(Ordering::SeqCst) + HOME_PLACE.loads_of("/moved") > 0
            });
            assert_eq!(HOME_PLACE.loads_of("/moved"), 0, "{what}");
        }
    }
}

/// The page can take the host's name from a frame of its own. It then has no
/// more access than a stranger.
fn a_frame_the_page_sandboxed_cannot_use_the_answer() {
    let _answers = Answers::allow(&[&dashboard()]);
    serve("/boxed", "new Image().src = '/picture';");
    serve_with_frames(
        "/boxes",
        "<iframe sandbox=allow-scripts src=/boxed></iframe>",
    );
    let mut browser = Browser::open(&format!("http://{}/boxes", dashboard()));
    browser.render_until(|| {
        HOME_PLACE.loads_of("/boxed") > 0
            && REFUSALS.load(Ordering::SeqCst) + HOME_PLACE.loads_of("/picture") > 0
    });
    let mut paths = HOME_PLACE.paths();
    paths.sort();
    assert_eq!(paths, ["/boxed", "/boxes", "/own"]);
}

/// A page that leads to another port of its host while it loads raises a
/// question about that port. What it embeds must not pick one.
fn a_frame_cannot_choose_what_the_owner_is_asked() {
    let _answers = Answers::allow(&[&dashboard()]);
    let neighbor = HomeAddress::new("page.home.test", HOME_NEIGHBOR.port()).expect("test address");
    serve(
        "/leads-on",
        &format!("top.location.href = 'http://{neighbor}/';"),
    );
    let internet = INTERNET_PLACE.port();
    let sibling = format!("http://{SIBLING}:{internet}");
    let asked = HomeRefusal {
        address: neighbor,
        own_api: false,
    };
    for (path, host, question) in [("/asks", "", Some(asked)), ("/is-led", &*sibling, None)] {
        serve_page(
            path,
            format!(
                "<!doctype html><iframe src={host}/leads-on></iframe>
<script src=http://page.open.test:{internet}/slow-script></script>"
            ),
        );
        let url = format!("http://{}{path}", dashboard());
        let mut browser = Browser::open(&url);
        let opened = Instant::now();
        let failure = browser.fail();
        assert!(opened.elapsed() < Duration::from_secs(5), "{path} waited");
        assert_eq!(
            home_access::refusal_for(&url),
            question,
            "{path}: {failure}"
        );
        assert_eq!(HOME_NEIGHBOR.paths(), Vec::<String>::new());
    }
}

/// Whoever owns a name can point it home for the owner's question, and then
/// serve a page of their own from it before they point it home again.
fn a_name_that_moves_home_does_not_take_its_page_along() {
    let at = HomeAddress::new(MOVING, INTERNET_PLACE.port()).expect("test address");
    let _answers = Answers::allow(&[&at]);
    let internet = format!("http://page.open.test:{}", INTERNET_PLACE.port());
    let script = format!(
        "setInterval(() => {{
  const socket = new WebSocket('ws://{at}{HELD_SOCKET}');
  socket.onerror = () => fetch('{internet}/kept-out', {{ mode: 'no-cors', cache: 'no-store' }});
  fetch('/from-the-page').catch(() => {{}});
}}, 200);"
    );
    serve("/kept-page", &script);
    serve("/kept-next", &script);
    move_to(INTERNET);
    HOME_DOUBLE.forget();
    let mut browser = Browser::open(&format!("http://{at}/kept-page"));
    browser.show();
    browser.render_until(|| INTERNET_PLACE.open_sockets() > 0);

    move_to(home_address());
    browser.render_until(|| INTERNET_PLACE.loads_of("/kept-out") > 3);
    assert_eq!(HOME_DOUBLE.paths(), Vec::<String>::new());
    assert_eq!(browser.failure(), None, "the page itself may stay");

    // The page before it has a connection to the site that is still open. The
    // next one must not get its page through that without anyone asking where
    // the name leads by now.
    browser.go_to(&format!("http://{at}/kept-next"));
    browser.render_until(|| {
        HOME_DOUBLE.loads_of("/kept-next") + INTERNET_PLACE.loads_of("/kept-next") > 0
    });
    browser.render_for(Duration::from_secs(2));
    assert_eq!(INTERNET_PLACE.loads_of("/kept-next"), 0);
    assert_eq!(HOME_DOUBLE.paths(), ["/kept-next"]);

    // Nor may a copy of the site's page be shown again.
    browser.go_to(&format!("http://{at}/kept-page"));
    browser.render_for(Duration::from_secs(3));
    assert_eq!(HOME_DOUBLE.paths(), ["/kept-next", "/kept-page"]);
}

/// A frame from another site can hold a page from the viewport's host, which
/// counts as the viewport's own page from then on.
fn a_page_from_outside_in_a_foreign_frame_has_no_way_home() {
    let at = HomeAddress::new(MOVING, INTERNET_PLACE.port()).expect("test address");
    let _answers = Answers::allow(&[&at]);
    let site = format!("http://page.other.test:{}", INTERNET_PLACE.port());
    serve(
        "/at-home",
        &format!(
            "document.body.insertAdjacentHTML('beforeend', '<iframe src=\"{site}/holds\"></iframe>');"
        ),
    );
    serve(
        "/holds",
        &format!(
            "setInterval(() => document.body.insertAdjacentHTML('beforeend',
  '<iframe src=\"http://{at}/held-page\"></iframe>'), 300);"
        ),
    );
    serve(
        "/held-page",
        &format!(
            "setInterval(() => {{
  new WebSocket('ws://{at}{HELD_SOCKET}');
  fetch('/from-the-held-page').catch(() => {{}});
}}, 200);"
        ),
    );
    move_to(home_address());
    HOME_DOUBLE.forget();
    let mut browser = Browser::open(&format!("http://{at}/at-home"));
    browser.show();
    browser.render_until(|| INTERNET_PLACE.loads_of("/holds") > 0);
    browser.render_for(Duration::from_secs(1));
    assert_eq!(HOME_DOUBLE.paths(), ["/at-home"]);

    move_to(INTERNET);
    browser.render_until(|| INTERNET_PLACE.open_sockets() > 2);
    move_to(home_address());
    HOME_DOUBLE.forget();
    browser.render_for(Duration::from_secs(2));
    assert_eq!(HOME_DOUBLE.paths(), Vec::<String>::new());
}

/// The page came from home, but whoever answers for its host now does not.
fn what_a_page_has_open_at_home_ends_when_its_name_moves_out() {
    let at = HomeAddress::new(MOVING, INTERNET_PLACE.port()).expect("test address");
    let _answers = Answers::allow(&[&at]);
    serve(
        "/at-home",
        &format!("setInterval(() => new WebSocket('ws://{at}{HELD_SOCKET}'), 200);"),
    );
    move_to(home_address());
    HOME_DOUBLE.forget();
    let mut browser = Browser::open(&format!("http://{at}/at-home"));
    browser.show();
    browser.render_until(|| HOME_DOUBLE.open_sockets() > 2);

    move_to(INTERNET);
    browser.render_until(|| INTERNET_PLACE.open_sockets() > 2);
    assert_eq!(HOME_DOUBLE.open_sockets(), 0);
    HOME_DOUBLE.forget();
    move_to(home_address());
    browser.render_for(Duration::from_secs(1));
    assert_eq!(HOME_DOUBLE.paths(), Vec::<String>::new());
    assert!(shows(&browser.render()), "the page itself may stay");
    assert_eq!(browser.failure(), None);
}

/// A laptop away from home, or an address that does not answer, costs the page
/// nothing. Only a connection that opened can have carried anything.
fn a_name_that_leads_nowhere_for_a_while_costs_nothing() {
    // A port that is bound and not listened on refuses every connection. Any
    // other may belong to a program on this computer, and a page whose name
    // leads to one of those has rightly lost its way home.
    let nowhere = TcpSocket::new_v4().expect("a socket");
    nowhere
        .bind(SocketAddr::new(INTERNET, 0))
        .expect("a port that refuses");
    let port = nowhere.local_addr().expect("the port that refuses").port();
    let place = Place::open_at(SocketAddr::new(home_address(), port), home_answer)
        .expect("a listener at home");
    let at = HomeAddress::new(MOVING, port).expect("test address");
    let _answers = Answers::allow(&[&at]);
    serve(
        "/away",
        &format!("setInterval(() => new WebSocket('ws://{at}{HELD_SOCKET}'), 200);"),
    );
    move_to(home_address());
    let mut browser = Browser::open(&format!("http://{at}/away"));
    browser.show();
    browser.render_until(|| place.open_sockets() > 0);

    move_to(INTERNET);
    LOOKUPS.store(0, Ordering::SeqCst);
    browser.render_until(|| LOOKUPS.load(Ordering::SeqCst) > 3);
    let before = place.open_sockets();
    move_to(home_address());
    browser.render_until(|| place.open_sockets() > before);
}

/// A site that sends its viewport home was the choice, not what it leads to.
fn a_redirect_home_is_not_the_owners_choice() {
    let _answers = Answers::allow(&[&dashboard()]);
    let url = format!(
        "http://redirect.open.test:{}/redirect-to/{}",
        INTERNET_PLACE.port(),
        dashboard()
    );
    let mut browser = Browser::open(&url);
    let failure = browser.fail();
    assert!(INTERNET_PLACE.heard("redirect.open.test"));
    assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
    assert!(
        failure.contains("leads to an address it may not open"),
        "{failure}"
    );
    assert_eq!(home_access::refusal_for(&url), None, "nothing to ask");
}

/// Neither is an address at home that a page elsewhere sends itself to,
/// while it loads or once it shows. Nobody is asked about it.
fn a_page_that_sends_itself_home_raises_no_question() {
    let home = format!("http://{}/", dashboard());
    let hold = format!(
        "new WebSocket('ws://page.open.test:{}{HELD_SOCKET}');",
        INTERNET_PLACE.port()
    );
    let leave = format!("location.href = '{home}';");
    serve("/leaves-at-once", &format!("{hold} {leave}"));
    serve(
        "/leaves-later",
        &format!("{hold} setTimeout(() => {{ {leave} }}, 1500);"),
    );
    let nobody_allowed: &[&HomeAddress] = &[];
    let allowed_elsewhere = &[&dashboard()];
    // Servo only learns where a name leads by connecting, so its error page
    // has taken this one's place by then. An address the owner allowed for
    // another viewport is refused before that, and the page stays.
    for (path, answers, pages_left) in [
        ("/leaves-at-once", nobody_allowed, 0),
        ("/leaves-later", nobody_allowed, 0),
        ("/leaves-later", allowed_elsewhere, 1),
    ] {
        let _answers = Answers::allow(answers);
        let url = format!("http://page.open.test:{}{path}", INTERNET_PLACE.port());
        let mut browser = Browser::open(&url);
        browser.show();
        browser.render_for(Duration::from_secs(3));
        assert_eq!(held_connections(), pages_left, "{path}, {answers:?}");
        assert_eq!(browser.failure(), None, "{path}, {answers:?}");
        assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
        for address in [&url, &home] {
            assert_eq!(home_access::refusal_for(address), None, "nothing to ask");
        }
        drop(browser);
        wait_until("the page outlived its viewport", || held_connections() == 0);
    }
}

/// A page elsewhere cannot use the answer, and neither can what it leads
/// back to.
fn the_answer_ends_when_the_page_leaves() {
    let _answers = Answers::allow(&[&dashboard()]);
    serve(
        "/left-home",
        &try_every_way(&at_the_dashboard("http"), &report_back()),
    );
    serve(
        "/leaves",
        &format!(
            "location.href = 'http://page.open.test:{}/left-home';",
            INTERNET_PLACE.port()
        ),
    );
    let mut browser = Browser::open(&format!("http://{}/leaves", dashboard()));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
    assert_eq!(HOME_PLACE.paths(), ["/leaves"]);
}

/// The next site can take its time to answer, and the page runs until then.
fn what_a_page_has_open_at_home_ends_when_it_leaves() {
    let _answers = Answers::allow(&[&dashboard()]);
    let internet = format!("page.open.test:{}", INTERNET_PLACE.port());
    serve(
        "/leaves-with-sockets",
        &format!(
            "const opened = ['{}', '{internet}'].map((place) => new Promise((open) => {{
  new WebSocket(`ws://${{place}}{HELD_SOCKET}`).onopen = open;
}}));
Promise.all(opened).then(() => {{ location.href = 'http://{internet}/slow-goodbye'; }});",
            dashboard()
        ),
    );
    serve("/slow-goodbye", "");
    let mut browser = Browser::open(&format!("http://{}/leaves-with-sockets", dashboard()));
    wait_until("the page did not leave", || {
        browser.render();
        INTERNET_PLACE.paths().contains(&"/slow-goodbye".to_owned())
    });
    browser.render_for(SLOW / 2);
    assert_eq!(INTERNET_PLACE.open_sockets(), 1, "the page still runs");
    assert_eq!(HOME_PLACE.open_sockets(), 0);

    browser.show();
    assert_eq!(browser.failure(), None);
}

/// The page being replaced stays alive until the next one has loaded.
fn a_site_cannot_use_the_answer_while_the_next_page_loads() {
    let _answers = Answers::allow(&[&dashboard()]);
    serve(
        "/keeps-dialing",
        &format!(
            "setInterval(() => {{
  fetch('http://{home}/dialed', {{ mode: 'no-cors' }}).catch(() => {{}});
  new Image().src = 'http://{home}/dialed';
}}, 5);
{report}",
            home = dashboard(),
            report = report_back().replace("await ", ""),
        ),
    );
    serve("/slow-dashboard", "");
    let mut browser = Browser::open(&format!(
        "http://page.open.test:{}/keeps-dialing",
        INTERNET_PLACE.port()
    ));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
    browser.go_to(&format!("http://{}/slow-dashboard", dashboard()));
    browser.render_until(|| HOME_PLACE.paths().contains(&"/slow-dashboard".to_owned()));
    browser.render_for(SLOW * 3 / 2);
    assert_eq!(HOME_PLACE.paths(), ["/slow-dashboard"]);
    assert_eq!(browser.failure(), None);
}

/// A page that never stops dialing has connections on the way when the owner
/// answers. None of them may arrive.
fn a_page_already_dialing_cannot_catch_the_answer() {
    serve(
        "/dials-ahead",
        &format!(
            "setInterval(() => {{
  for (let dial = 0; dial < 8; dial += 1) {{
    fetch('http://{home}/dialed', {{ mode: 'no-cors' }}).catch(() => {{}});
    new WebSocket('ws://{home}{HELD_SOCKET}');
  }}
}}, 4);
{report}",
            home = dashboard(),
            report = report_back().replace("await ", ""),
        ),
    );
    let mut browser = Browser::open(&format!(
        "http://page.open.test:{}/dials-ahead",
        INTERNET_PLACE.port()
    ));
    browser.render_until(|| INTERNET_PLACE.heard("finished.open.test"));
    // A dial is on its way for well under a millisecond, so one answer would
    // rarely come in time to catch it.
    for answer in 0..2000 {
        thread::sleep(Duration::from_micros(500));
        let _answers = Answers::allow(&[&dashboard()]);
        thread::sleep(Duration::from_micros(500));
        if answer % 16 == 0 {
            browser.render();
        }
    }
    assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
}

fn hypercolors_own_api_stays_out_of_reach_when_allowed() {
    // No other case opens this name, so no connection to it waits to be used.
    let address =
        HomeAddress::new("finished.home.test", HOME_NEIGHBOR.port()).expect("test address");
    let _answers = Answers::allow(&[&address]);
    home_access::set_api_ports([address.port()]);
    let url = format!("http://{address}/dashboard");
    let mut browser = Browser::open(&url);
    let failure = browser.fail();
    let told = home_access::refusal_for(&url);
    home_access::set_api_ports([]);
    assert!(reached_home().is_empty(), "{:?}", HOME_NEIGHBOR.paths());
    assert!(failure.contains("belongs to Hypercolor"), "{failure}");
    let own_api = HomeRefusal {
        address,
        own_api: true,
    };
    assert_eq!(told, Some(own_api), "the answer from before hides nothing");
}

fn an_answer_takes_effect_at_once_both_ways() {
    serve("/live", &hold_connections());
    let mut browser = Browser::open(&format!("http://{}/live", dashboard()));
    browser.fail();
    assert!(reached_home().is_empty());

    let answers = Answers::allow(&[&dashboard()]);
    browser.render_until(|| held_connections() == 2);
    browser.show();
    assert_eq!(browser.failure(), None);

    drop(answers);
    // Nothing renders here. A viewport out of sight has to close as well.
    wait_until("the page kept its connections", || held_connections() == 0);
    HOME_PLACE.forget();
    assert!(
        !shows(&browser.render()),
        "the page is gone from the first frame on"
    );
    let failure = browser.fail();
    assert!(failure.contains("home network"), "{failure}");
    assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
}

/// An answer is for pages opened after it. The page that shows gets nothing
/// from it, and stays until a new one can take its place.
fn a_running_page_cannot_use_a_newer_answer() {
    let neighbor = HomeAddress::new("page.home.test", HOME_NEIGHBOR.port()).expect("test address");
    serve(
        "/looks-again",
        &format!(
            "setInterval(() => \
             fetch('http://{neighbor}/dialed', {{ mode: 'no-cors' }}).catch(() => {{}}), 5);"
        ),
    );
    let _answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/looks-again", dashboard()));
    browser.show();

    let _answers = Answers::allow(&[&dashboard(), &neighbor]);
    // Nothing renders here, so no new page opens yet.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(HOME_NEIGHBOR.paths(), Vec::<String>::new());
    wait_until("no page was opened for the new answer", || {
        assert!(shows(&browser.render()), "the page before it has gone");
        !HOME_NEIGHBOR.paths().is_empty()
    });
}

/// An IP address at home is refused by its text alone, before anything asks
/// Servo to load it. The owner can allow it all the same.
fn an_ip_address_at_home_can_be_allowed_too() {
    let address = HomeAddress::new(&HOME_PLACE.address.ip().to_string(), HOME_PLACE.port())
        .expect("test address");
    serve("/by-ip", "");
    let mut browser = Browser::open(&format!("http://{address}/by-ip"));
    let failure = browser.fail();
    assert!(failure.contains("home network"), "{failure}");
    assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());

    let _answers = Answers::allow(&[&address]);
    browser.render_until(|| !HOME_PLACE.paths().is_empty());
    assert_eq!(HOME_PLACE.paths(), ["/by-ip"]);
    assert_eq!(browser.failure(), None);
}

/// The owner can change their mind twice before the viewport draws again. The
/// page from before still has to go, and the viewport has to load a new one.
fn allowing_again_right_after_stopping_loads_a_new_page() {
    serve("/again", &hold_connections());
    let answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/again", dashboard()));
    browser.render_until(|| held_connections() == 2);

    drop(answers);
    wait_until("the page kept its connections", || held_connections() == 0);
    let mut answers = Answers::allow(&[&dashboard()]);
    browser.render_until(|| held_connections() == 2);

    // Servo often notices Stop before Allow follows. Only when both have
    // happened by then does it matter that the answer was gone in between.
    for _ in 0..10 {
        drop(answers);
        answers = Answers::allow(&[&dashboard()]);
        wait_until("a page outlived the answer it was opened with", || {
            held_connections() == 0
        });
        wait_until("no new page was loaded", || {
            browser.render();
            held_connections() == 2
        });
    }
    assert_eq!(browser.failure(), None);
}

/// After Stop the viewport opens its page once more, to say why it shows
/// nothing. The next answer can arrive before that page is refused, and it
/// must not have to wait for it.
fn allowing_again_while_the_refused_page_opens_loads_at_once() {
    serve("/back-at-once", "");
    let mut answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/back-at-once", dashboard()));
    browser.show();
    for _ in 0..5 {
        drop(answers);
        HOME_PLACE.forget();
        // This frame starts the load that has no answer.
        browser.render();
        answers = Answers::allow(&[&dashboard()]);
        let allowed = Instant::now();
        // The viewport drops a load that has not begun, so the next frame has
        // to come after it has.
        thread::sleep(Duration::from_millis(300));
        assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
        wait_until("no new page was loaded", || {
            browser.render();
            HOME_PLACE.paths() == ["/back-at-once"]
        });
        assert!(
            allowed.elapsed() < Duration::from_secs(5),
            "the new page waited {:?} for the refused one",
            allowed.elapsed()
        );
        browser.show();
    }
    assert_eq!(browser.failure(), None);
}

/// The page from before is still looking up where to connect. Its script never
/// pauses, so nothing else stops the connection.
fn a_page_still_looking_up_its_host_gets_no_newer_answer() {
    serve(
        "/dials-late",
        &format!(
            "setTimeout(() => {{
  new WebSocket('ws://{}{HELD_SOCKET}');
  setTimeout(() => {{
    fetch('http://page.open.test:{}/busy', {{ mode: 'no-cors' }});
    while (performance.now() < 8000);
  }}, 100);
}}, 1500);",
            dashboard(),
            INTERNET_PLACE.port()
        ),
    );
    let answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/dials-late", dashboard()));
    browser.show();
    let held = HeldLookups::from_now_on();
    wait_until("the page did not dial", || {
        browser.render();
        LOOKUPS.load(Ordering::SeqCst) > 0 && INTERNET_PLACE.loads_of("/busy") > 0
    });
    serve("/dials-late", "");
    drop(answers);
    let _answers = Answers::allow(&[&dashboard()]);
    HOME_PLACE.forget();
    REFUSALS.store(0, Ordering::SeqCst);
    drop(held);
    wait_until("the lookup came to nothing", || {
        REFUSALS.load(Ordering::SeqCst) + HOME_PLACE.open_sockets() > 0
    });
    browser.render_for(Duration::from_secs(3));
    assert_eq!(HOME_PLACE.paths(), ["/dials-late"], "only the new page");
    assert_eq!(HOME_PLACE.open_sockets(), 0);
}

/// A page has connections home long before it has loaded. This one waits for
/// a script that never ends.
fn a_page_still_opening_ends_with_its_answer() {
    serve(
        "/never-done",
        &format!(
            "{}
const script = document.createElement('script');
script.src = 'http://page.open.test:{}{HELD_STREAM}';
document.body.append(script);",
            hold_connections(),
            INTERNET_PLACE.port()
        ),
    );
    let mut answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/never-done", dashboard()));
    for _ in 0..10 {
        wait_until("the page did not start to load", || {
            browser.render();
            held_connections() == 3
        });
        drop(answers);
        let stopped = Instant::now();
        answers = Answers::allow(&[&dashboard()]);
        wait_until("the page kept its connections", || held_connections() == 0);
        // Servo gives up on the page by itself in the end.
        assert!(
            stopped.elapsed() < Duration::from_secs(2),
            "the page kept its connections for {:?}",
            stopped.elapsed()
        );
    }
    assert_eq!(browser.failure(), None);
}

/// A page that fails to load stays open if a script keeps it busy, so that a
/// refresh can wait for the script. Nothing shows that page, but it still runs.
fn a_page_that_failed_to_load_ends_with_its_answer() {
    serve(
        "/late",
        &format!(
            "{}
const script = document.createElement('script');
script.src = '{HELD_STREAM}';
document.body.append(script);
setTimeout(() => {{ while (performance.now() < 12000); }}, 500);",
            hold_connections()
        ),
    );
    let answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/late", dashboard()));
    browser.fail();
    browser.render_for(Duration::from_millis(500));
    assert_eq!(held_connections(), 3, "the page is still open");

    drop(answers);
    wait_until("the page outlived its answer", || held_connections() == 0);
    let failure = browser.fail();
    assert!(!failure.contains("busy"), "{failure}");
    assert!(failure.contains("home network"), "{failure}");
}

/// A script that never pauses goes on after its page closed, since Servo cannot
/// stop it. Its ways home have to end regardless.
fn a_busy_page_falls_silent_when_its_answer_ends() {
    serve(
        "/chatty",
        &format!(
            "const script = document.createElement('script');
script.src = '{HELD_STREAM}';
document.body.append(script);
const socket = new WebSocket('ws://{}{HELD_SOCKET}');
socket.onopen = () => {{
    for (;;) {{
        const pause = performance.now() + 20;
        while (performance.now() < pause);
        socket.send('still here');
        fetch('/again');
    }}
}};",
            dashboard()
        ),
    );
    let answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/chatty", dashboard()));
    browser.set("refresh_interval", ControlValue::Float(1000.0));
    browser.fail();
    let talks = || {
        let before = HOME_PLACE.connections();
        thread::sleep(Duration::from_millis(500));
        HOME_PLACE.connections() - before
    };
    assert!(talks() > 5, "the page talks to its host");

    drop(answers);
    browser.render_for(Duration::from_millis(500));
    assert_eq!(talks(), 0, "messages after the owner stopped the page");
    assert_eq!(HOME_PLACE.open_sockets(), 0);
}

/// A page can be ready before the viewport draws again, and the owner change
/// their mind twice by then.
fn a_page_from_before_stopping_never_shows() {
    let paint = |color: &str| {
        serve(
            "/painted",
            &format!("document.body.style.background = '{color}';"),
        );
    };
    paint("rgb(255, 0, 0)");
    let answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/painted", dashboard()));
    wait_until("the page was not asked for", || {
        browser.render();
        !HOME_PLACE.paths().is_empty()
    });
    thread::sleep(Duration::from_millis(500));

    paint("rgb(0, 255, 0)");
    drop(answers);
    let _answers = Answers::allow(&[&dashboard()]);
    let picture = browser.show();
    assert!(
        picture.pixels().all(|pixel| pixel == [0, 255, 0, 255]),
        "the page from before shows"
    );
    assert_eq!(HOME_PLACE.paths(), ["/painted", "/painted"]);
}

/// The page of the last URL shows until the next one is ready.
fn stopping_ends_a_page_that_is_about_to_be_replaced() {
    serve("/outgoing", &hold_connections());
    serve("/slow-next", "");
    let answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/outgoing", dashboard()));
    browser.show();
    browser.go_to(&format!(
        "http://page.open.test:{}/slow-next",
        INTERNET_PLACE.port()
    ));
    assert!(shows(&browser.render()), "the page still shows");

    drop(answers);
    wait_until("the page kept its connections", || held_connections() == 0);
    assert!(!shows(&browser.render()), "the page is gone");
    browser.show();
    assert_eq!(browser.failure(), None);
}

/// A refresh waits for as long as the script keeps the page busy. A new answer
/// does not ask the page.
fn an_answer_is_a_new_attempt_after_a_script_that_never_paused() {
    serve("/endless-at-home", "for (;;) {}");
    let _answers = Answers::allow(&[&dashboard()]);
    let mut browser = Browser::open(&format!("http://{}/endless-at-home", dashboard()));
    browser.set("refresh_interval", ControlValue::Float(0.1));
    browser.fail();
    browser.render_for(Duration::from_millis(500));
    assert_eq!(HOME_PLACE.paths(), ["/endless-at-home"]);

    serve("/endless-at-home", "");
    let neighbor = HomeAddress::new("page.home.test", HOME_NEIGHBOR.port()).expect("test address");
    let _answers = Answers::allow(&[&dashboard(), &neighbor]);
    browser.show();
    assert_eq!(browser.failure(), None);
}

/// Servo keeps a page it navigated away from, with its scripts and streams. A
/// refresh has to end that page, and still show the same picture throughout
/// and keep the page signed in.
fn a_refresh_ends_the_page_before_it() {
    let _answers = Answers::allow(&[&dashboard()]);
    serve(
        "/refreshed",
        &format!(
            "document.body.style.background = 'rgb(200, 40, 120)';
fetch(`/signed-in/${{document.cookie.includes('signedIn')}}/${{'signedIn' in localStorage}}`);
document.cookie = 'signedIn=1; path=/';
localStorage.signedIn = 1;
new EventSource('{HELD_STREAM}');"
        ),
    );
    let mut browser = Browser::open(&format!("http://{}/refreshed", dashboard()));
    browser.render_until(|| HOME_PLACE.open_sockets() == 1);
    let picture = browser.render();
    assert!(
        picture.pixels().all(|pixel| pixel[3] == 255),
        "the page shows"
    );

    browser.set("refresh_interval", ControlValue::Float(1.0));
    HOME_PLACE.forget();
    for _ in 0..5 {
        let mut frame = browser.render_after(1.1);
        for _ in 0..20 {
            assert!(
                frame.as_rgba_bytes() == picture.as_rgba_bytes(),
                "the picture changed during a refresh"
            );
            thread::sleep(Duration::from_millis(16));
            frame = browser.render();
        }
    }
    let paths = HOME_PLACE.paths();
    let times = |path: &str| paths.iter().filter(|asked| *asked == path).count();
    assert_eq!(times("/refreshed"), 5, "{paths:?}");
    assert_eq!(times("/signed-in/true/true"), 5, "{paths:?}");
    wait_until("a page outlived its refresh", || {
        HOME_PLACE.open_sockets() == 1
    });
}

/// Every connection to home was opened for a page that may have it. None is
/// kept for a page that asks after the answer is gone.
fn a_withdrawn_answer_leaves_no_connection_to_reuse() {
    let url = format!("http://{}/dashboard-again", dashboard());
    serve("/dashboard-again", "");
    {
        let _answers = Answers::allow(&[&dashboard()]);
        let mut browser = Browser::open(&url);
        browser.show();
        assert!(HOME_PLACE.connections() > 0);
    }
    let mut browser = Browser::open(&url);
    browser.fail();
    assert!(reached_home().is_empty(), "{:?}", HOME_PLACE.paths());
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
    (
        "an_allowed_viewport_shows_its_address_at_home",
        an_allowed_viewport_shows_its_address_at_home,
    ),
    (
        "an_address_nobody_allowed_is_refused_by_name",
        an_address_nobody_allowed_is_refused_by_name,
    ),
    ("an_answer_covers_one_port", an_answer_covers_one_port),
    (
        "a_page_can_use_another_port_the_owner_allowed",
        a_page_can_use_another_port_the_owner_allowed,
    ),
    (
        "an_effect_cannot_use_the_answer",
        an_effect_cannot_use_the_answer,
    ),
    (
        "a_viewport_on_another_site_cannot_use_the_answer",
        a_viewport_on_another_site_cannot_use_the_answer,
    ),
    (
        "a_frame_from_another_site_cannot_use_the_answer",
        a_frame_from_another_site_cannot_use_the_answer,
    ),
    (
        "a_sibling_host_cannot_run_a_script_in_the_page",
        a_sibling_host_cannot_run_a_script_in_the_page,
    ),
    (
        "a_sibling_host_cannot_move_the_page_with_the_answer",
        a_sibling_host_cannot_move_the_page_with_the_answer,
    ),
    (
        "a_frame_the_page_sandboxed_cannot_use_the_answer",
        a_frame_the_page_sandboxed_cannot_use_the_answer,
    ),
    (
        "a_frame_cannot_choose_what_the_owner_is_asked",
        a_frame_cannot_choose_what_the_owner_is_asked,
    ),
    (
        "a_name_that_moves_home_does_not_take_its_page_along",
        a_name_that_moves_home_does_not_take_its_page_along,
    ),
    (
        "a_page_from_outside_in_a_foreign_frame_has_no_way_home",
        a_page_from_outside_in_a_foreign_frame_has_no_way_home,
    ),
    (
        "what_a_page_has_open_at_home_ends_when_its_name_moves_out",
        what_a_page_has_open_at_home_ends_when_its_name_moves_out,
    ),
    (
        "a_name_that_leads_nowhere_for_a_while_costs_nothing",
        a_name_that_leads_nowhere_for_a_while_costs_nothing,
    ),
    (
        "a_page_still_looking_up_its_host_gets_no_newer_answer",
        a_page_still_looking_up_its_host_gets_no_newer_answer,
    ),
    (
        "a_redirect_home_is_not_the_owners_choice",
        a_redirect_home_is_not_the_owners_choice,
    ),
    (
        "a_page_that_sends_itself_home_raises_no_question",
        a_page_that_sends_itself_home_raises_no_question,
    ),
    (
        "the_answer_ends_when_the_page_leaves",
        the_answer_ends_when_the_page_leaves,
    ),
    (
        "what_a_page_has_open_at_home_ends_when_it_leaves",
        what_a_page_has_open_at_home_ends_when_it_leaves,
    ),
    (
        "a_site_cannot_use_the_answer_while_the_next_page_loads",
        a_site_cannot_use_the_answer_while_the_next_page_loads,
    ),
    (
        "a_page_already_dialing_cannot_catch_the_answer",
        a_page_already_dialing_cannot_catch_the_answer,
    ),
    (
        "hypercolors_own_api_stays_out_of_reach_when_allowed",
        hypercolors_own_api_stays_out_of_reach_when_allowed,
    ),
    (
        "an_answer_takes_effect_at_once_both_ways",
        an_answer_takes_effect_at_once_both_ways,
    ),
    (
        "allowing_again_right_after_stopping_loads_a_new_page",
        allowing_again_right_after_stopping_loads_a_new_page,
    ),
    (
        "allowing_again_while_the_refused_page_opens_loads_at_once",
        allowing_again_while_the_refused_page_opens_loads_at_once,
    ),
    (
        "an_ip_address_at_home_can_be_allowed_too",
        an_ip_address_at_home_can_be_allowed_too,
    ),
    (
        "a_running_page_cannot_use_a_newer_answer",
        a_running_page_cannot_use_a_newer_answer,
    ),
    (
        "a_page_still_opening_ends_with_its_answer",
        a_page_still_opening_ends_with_its_answer,
    ),
    (
        "a_page_that_failed_to_load_ends_with_its_answer",
        a_page_that_failed_to_load_ends_with_its_answer,
    ),
    (
        "a_busy_page_falls_silent_when_its_answer_ends",
        a_busy_page_falls_silent_when_its_answer_ends,
    ),
    (
        "a_page_from_before_stopping_never_shows",
        a_page_from_before_stopping_never_shows,
    ),
    (
        "stopping_ends_a_page_that_is_about_to_be_replaced",
        stopping_ends_a_page_that_is_about_to_be_replaced,
    ),
    (
        "a_refresh_ends_the_page_before_it",
        a_refresh_ends_the_page_before_it,
    ),
    (
        "a_withdrawn_answer_leaves_no_connection_to_reuse",
        a_withdrawn_answer_leaves_no_connection_to_reuse,
    ),
    (
        "an_answer_is_a_new_attempt_after_a_script_that_never_paused",
        an_answer_is_a_new_attempt_after_a_script_that_never_paused,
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
    net::guarded_connect::set_connection_policy(ConnectionPolicy {
        allows,
        connected,
        ..CONNECTION_POLICY
    });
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
