//! Addresses at home the owner lets a web viewport show.
//!
//! Pages never reach the home network, with one exception: a web viewport
//! may show an address there once its owner allows that exact host and port.
//! This holds the answers for the whole process, because the connection guard
//! inside Servo serves every page in it. What a single page may do with an
//! answer is decided where the page runs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::IpAddr;
use std::sync::{LazyLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use anyhow::{Context, bail};
use hypercolor_types::home_address::{HomeAddress, split_site};
use tokio::sync::watch;
use url::Url;

use crate::internet_address::{is_internet, is_this_computer};

/// The port Hypercolor's API listens on unless its owner moves it. Another
/// installation at home may well answer there too.
pub const DEFAULT_API_PORT: u16 = 9420;

/// The owner's answers for some addresses, each under a number that is given
/// only once. An address they stop and allow again gets a new one.
pub type Answers = BTreeMap<HomeAddress, u64>;

struct HomeAccess {
    allowed: Answers,
    last_answer: u64,
    /// Ports this installation's own API listens on.
    api_ports: BTreeSet<u16>,
    /// Addresses at home that viewports are being refused right now, by the
    /// site each viewport was given, and by how many viewports.
    refused: BTreeMap<HomeAddress, (HomeRefusal, usize)>,
}

static HOME_ACCESS: RwLock<HomeAccess> = RwLock::new(HomeAccess {
    allowed: Answers::new(),
    last_answer: 0,
    api_ports: BTreeSet::new(),
    refused: BTreeMap::new(),
});

/// Told whenever the answers change.
static ANSWERS_CHANGED: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::Sender::new(()));

fn read() -> RwLockReadGuard<'static, HomeAccess> {
    HOME_ACCESS.read().unwrap_or_else(PoisonError::into_inner)
}

fn write() -> RwLockWriteGuard<'static, HomeAccess> {
    HOME_ACCESS.write().unwrap_or_else(PoisonError::into_inner)
}

/// Replace every answer. Running viewports follow at once: one that may now
/// show its address loads it, and one that no longer may is closed.
pub fn set_allowed(allowed: BTreeSet<HomeAddress>) {
    {
        let mut access = write();
        if access.allowed.keys().eq(&allowed) {
            return;
        }
        access.last_answer += 1;
        let answer = access.last_answer;
        let before = std::mem::take(&mut access.allowed);
        access.allowed = allowed
            .into_iter()
            .map(|address| {
                let answer = before.get(&address).copied().unwrap_or(answer);
                (address, answer)
            })
            .collect();
    }
    ANSWERS_CHANGED.send_replace(());
    #[cfg(feature = "servo")]
    super::servo::home_answers_changed();
}

/// Say where this installation's own API listens, which no page may reach.
pub fn set_api_ports(ports: impl IntoIterator<Item = u16>) {
    write().api_ports = ports.into_iter().collect();
}

/// Whether the owner took back any of `answers`, even if they allowed the
/// address again since.
#[must_use]
pub fn any_withdrawn(answers: &Answers) -> bool {
    let access = read();
    answers
        .iter()
        .any(|(address, answer)| access.allowed.get(address) != Some(answer))
}

/// Whether the owner lets a web viewport show `address`.
#[must_use]
pub fn is_allowed(address: &HomeAddress) -> bool {
    answer_about(address).is_some()
}

/// The number of the owner's answer about `address`, if they allow it.
#[must_use]
pub fn answer_about(address: &HomeAddress) -> Option<u64> {
    read().allowed.get(address).copied()
}

/// Done once the owner took back this `answer` about `address`.
pub async fn until_withdrawn(address: HomeAddress, answer: u64) {
    let mut changes = ANSWERS_CHANGED.subscribe();
    while answer_about(&address) == Some(answer) {
        if changes.changed().await.is_err() {
            return;
        }
    }
}

/// The owner's answers for the host in a viewport's `url`. A page may use
/// only the ones its load started with.
#[must_use]
pub fn answers_for(url: &str) -> Answers {
    let Some(site) = site_of(url) else {
        return Answers::new();
    };
    read()
        .allowed
        .iter()
        .filter(|(address, _)| address.host() == site.host())
        .map(|(address, answer)| (address.clone(), *answer))
        .collect()
}

/// Whether this installation's own API may answer on `port`.
#[must_use]
pub fn is_own_api_port(port: u16) -> bool {
    port == DEFAULT_API_PORT || read().api_ports.contains(&port)
}

/// Whether a connection to `port` at `ip`, an address at home, would reach a
/// Hypercolor API.
#[must_use]
pub fn is_own_api(ip: IpAddr, port: u16) -> bool {
    port == DEFAULT_API_PORT || (read().api_ports.contains(&port) && is_this_computer(ip))
}

/// An address at home that a web viewport was kept from showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeRefusal {
    pub address: HomeAddress,
    /// The address is Hypercolor's own, which its owner cannot allow either.
    pub own_api: bool,
}

impl fmt::Display for HomeRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let address = &self.address;
        if self.own_api {
            write!(
                formatter,
                "{address} belongs to Hypercolor itself, and no page can be shown from there"
            )
        } else {
            write!(
                formatter,
                "{address} is on the home network, which pages cannot reach. The owner can \
                 allow this address on the viewport's controls in Hypercolor"
            )
        }
    }
}

impl std::error::Error for HomeRefusal {}

/// Keeps a viewport's refused address known for as long as it is held, so
/// the interface can ask about exactly that address.
///
/// It is found by the site the viewport was given. The two differ when that
/// site sends the viewport on to another port.
#[derive(Debug)]
pub struct RefusedViewport {
    site: HomeAddress,
}

impl RefusedViewport {
    /// Remember what the viewport given `url` was refused.
    #[must_use]
    pub fn new(url: &str, refusal: HomeRefusal) -> Self {
        let site = site_of(url).unwrap_or_else(|| refusal.address.clone());
        let mut access = write();
        let entry = access
            .refused
            .entry(site.clone())
            .or_insert_with(|| (refusal.clone(), 0));
        entry.0 = refusal;
        entry.1 += 1;
        Self { site }
    }
}

impl Drop for RefusedViewport {
    fn drop(&mut self) {
        let mut access = write();
        if let Some((_, holders)) = access.refused.get_mut(&self.site) {
            *holders -= 1;
            if *holders == 0 {
                access.refused.remove(&self.site);
            }
        }
    }
}

/// The address the text of a viewport's URL control names, if it is a web
/// address.
#[must_use]
pub fn site_of(url: &str) -> Option<HomeAddress> {
    address_of(&Url::parse(&normalize_url_input(url)).ok()?)
}

/// The address at home that a viewport given `url` is refused.
///
/// Nothing is resolved here. A name that leads home is known once a viewport
/// was refused it. An answer ends that, except where Hypercolor's own API
/// answers: its port can change after the owner allowed the address.
#[must_use]
pub fn refusal_for(url: &str) -> Option<HomeRefusal> {
    let site = site_of(url)?;
    let known = read()
        .refused
        .get(&site)
        .map(|(refusal, _)| refusal.clone());
    known
        .filter(|refusal| refusal.own_api || !is_allowed(&refusal.address))
        .or_else(|| {
            check_viewport_url(&normalize_url_input(url))
                .err()?
                .downcast()
                .ok()
        })
}

/// The host and port `url` connects to, for a URL a page can load over the
/// network.
#[must_use]
pub fn address_of(url: &Url) -> Option<HomeAddress> {
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    HomeAddress::new(url.host_str()?, url.port_or_known_default()?).ok()
}

/// Check the address a web viewport was given, before anything is loaded.
///
/// This catches what the text alone gives away. Where a host name leads is
/// checked when its connection opens.
///
/// # Errors
///
/// Fails for a text that is no web address, and with a [`HomeRefusal`] for
/// an address that is plainly at home and has not been allowed.
pub fn check_viewport_url(url: &str) -> anyhow::Result<()> {
    if url.is_empty() {
        bail!("web viewport URL is empty");
    }
    let parsed = Url::parse(url).context("web viewport URL must be an absolute URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("web viewport only allows http/https URLs");
    }
    if parsed.host().is_none() {
        bail!("web viewport URL host is missing");
    }
    let Some(address) = address_of(&parsed) else {
        return Ok(());
    };
    let ip = match address.host() {
        "localhost" => Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        host => host.parse::<IpAddr>().ok(),
    };
    let at_home = match ip {
        Some(ip) => !is_internet(ip),
        None => is_local_name(address.host()),
    };
    if !at_home {
        return Ok(());
    }
    let own_api = match ip {
        Some(ip) => is_own_api(ip, address.port()),
        None => address.port() == DEFAULT_API_PORT,
    };
    if own_api || !is_allowed(&address) {
        bail!(HomeRefusal { address, own_api });
    }
    Ok(())
}

/// Whether `host` is a name that only ever means something at home.
fn is_local_name(host: &str) -> bool {
    host.rsplit('.')
        .next()
        .is_some_and(|label| matches!(label, "local" | "localhost"))
}

/// The URL meant by the text in a viewport's URL control, which may leave
/// out the scheme.
#[must_use]
pub fn normalize_url_input(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() || has_url_scheme(trimmed) || !looks_like_host_input(trimmed) {
        return trimmed.to_owned();
    }
    format!("{}://{trimmed}", default_scheme_for_host_input(trimmed))
}

fn has_url_scheme(value: &str) -> bool {
    value.contains("://")
        || value.starts_with("file:")
        || value.starts_with("about:")
        || value.starts_with("data:")
}

/// The host at the start of a text with no scheme, without its port.
fn input_host(value: &str) -> &str {
    let (_, host) = split_site(value);
    let host = match host.rsplit_once(':') {
        // An IPv6 address needs brackets before a port can follow it.
        Some((left, port))
            if port.bytes().all(|byte| byte.is_ascii_digit())
                && (!left.contains(':') || left.ends_with(']')) =>
        {
            left
        }
        _ => host,
    };
    host.strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host)
}

fn looks_like_host_input(value: &str) -> bool {
    if value.contains(char::is_whitespace) || value.starts_with('/') || value.starts_with('#') {
        return false;
    }
    let host = input_host(value);
    host.eq_ignore_ascii_case("localhost") || host.contains('.') || host.parse::<IpAddr>().is_ok()
}

fn default_scheme_for_host_input(value: &str) -> &'static str {
    let host = input_host(value).to_ascii_lowercase();
    if is_local_name(&host) || host.parse::<IpAddr>().is_ok() {
        "http"
    } else {
        "https"
    }
}

/// The owner's answers for one test. They are shared by the whole process, so
/// tests that need some take turns.
#[cfg(test)]
pub(crate) struct TestAnswers(#[expect(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
impl TestAnswers {
    pub(crate) fn allow(addresses: &[&str]) -> Self {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        set_allowed(
            addresses
                .iter()
                .map(|address| address.parse().expect("test address should parse"))
                .collect(),
        );
        Self(turn)
    }
}

#[cfg(test)]
impl Drop for TestAnswers {
    fn drop(&mut self) {
        set_allowed(BTreeSet::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> HomeAddress {
        text.parse().expect("test address should parse")
    }

    fn refusal(url: &str) -> Option<HomeRefusal> {
        check_viewport_url(url)
            .err()
            .and_then(|error| error.downcast().ok())
    }

    #[test]
    fn a_text_without_a_scheme_gets_one() {
        for (text, url) in [
            ("  https://example.com/path  ", "https://example.com/path"),
            ("http://example.com", "http://example.com"),
            ("example.com/widgets", "https://example.com/widgets"),
            ("nas.lan:5000", "https://nas.lan:5000"),
            ("localhost:3000", "http://localhost:3000"),
            ("127.0.0.1", "http://127.0.0.1"),
            ("printer.local", "http://printer.local"),
            ("192.168.1.8:8080", "http://192.168.1.8:8080"),
            ("[fd00::5]:8080/x", "http://[fd00::5]:8080/x"),
            ("[fd00::5]", "http://[fd00::5]"),
            ("192.168.1.8?token=a.b", "http://192.168.1.8?token=a.b"),
            ("me:word@192.168.1.8#x", "http://me:word@192.168.1.8#x"),
            ("/dashboard", "/dashboard"),
            ("#anchor", "#anchor"),
            ("example path", "example path"),
            ("", ""),
        ] {
            assert_eq!(normalize_url_input(text), url, "{text:?}");
        }
    }

    /// The interface asks about the site alone.
    #[test]
    fn the_site_of_a_url_leads_to_the_same_address() {
        for text in [
            "192.168.1.8?token=a.b",
            "me:word@192.168.1.8#x",
            "nas.lan/files",
            "http://nas.lan:5000/a?b",
            "https://[fd00::5]/",
            "printer.local\\x",
        ] {
            let (scheme, site) = split_site(text);
            assert!(site_of(text).is_some(), "{text}");
            assert_eq!(site_of(&format!("{scheme}{site}")), site_of(text), "{text}");
        }
    }

    #[test]
    fn an_address_at_home_is_refused_by_name() {
        for (url, expected) in [
            ("http://[::1]/", "[::1]:80"),
            ("http://[::ffff:127.0.0.1]/", "[::ffff:127.0.0.1]:80"),
            ("http://[fc00::1]/", "[fc00::1]:80"),
            ("http://[fe80::1]/", "[fe80::1]:80"),
            ("http://[::]/", "[::]:80"),
            ("http://127.0.0.1/", "127.0.0.1:80"),
            ("http://127.1/dashboard", "127.0.0.1:80"),
            ("https://192.168.1.1/", "192.168.1.1:443"),
            (
                "http://169.254.169.254/latest/meta-data/",
                "169.254.169.254:80",
            ),
            ("http://100.64.0.1/", "100.64.0.1:80"),
            ("http://[64:ff9b::c0a8:101]/", "[64:ff9b::c0a8:101]:80"),
            ("http://2130706433/", "127.0.0.1:80"),
            ("http://localhost/", "localhost:80"),
            ("http://LocalHost.:3000/", "localhost:3000"),
            ("http://printer.local/", "printer.local:80"),
            ("http://Printer.local./", "printer.local:80"),
        ] {
            let refusal = refusal(url).unwrap_or_else(|| panic!("{url} should be refused"));
            assert_eq!(refusal.address, address(expected), "{url}");
            assert!(!refusal.own_api, "{url}");
        }
    }

    #[test]
    fn an_answer_lets_one_address_through() {
        let _answers = TestAnswers::allow(&["192.168.9.4:8123", "127.0.0.1:9420"]);
        assert_eq!(refusal("http://192.168.9.4:8123/lovelace"), None);
        assert!(refusal("http://192.168.9.4/").is_some(), "another port");
        assert!(
            refusal("http://192.168.9.5:8123/").is_some(),
            "another host"
        );
        let own_api = refusal("http://127.0.0.1:9420/").expect("refused whatever was answered");
        assert!(own_api.own_api);
    }

    #[test]
    fn a_withdrawn_answer_stays_withdrawn_when_the_address_is_allowed_again() {
        let addresses = ["withdrawn.lan:80", "other.lan:80"].map(address);
        let _answers = TestAnswers::allow(&["withdrawn.lan:80", "other.lan:80"]);
        let withdrawn = answers_for("http://withdrawn.lan/");
        let other = answers_for("http://other.lan/");
        assert_eq!(withdrawn.len(), 1);
        assert!(!any_withdrawn(&withdrawn));

        set_allowed(BTreeSet::from([addresses[1].clone()]));
        set_allowed(BTreeSet::from(addresses));
        assert!(any_withdrawn(&withdrawn));
        assert!(!any_withdrawn(&answers_for("http://withdrawn.lan/")));
        assert!(!any_withdrawn(&other));
    }

    #[test]
    fn hypercolors_own_address_is_refused_for_good() {
        for url in [
            "http://127.0.0.1:9420/",
            "http://localhost:9420/api/v1/system",
            "http://0.0.0.0:9420/",
            "http://192.168.1.50:9420/",
            "http://desktop.local:9420/",
        ] {
            let refusal = refusal(url).unwrap_or_else(|| panic!("{url} should be refused"));
            assert!(refusal.own_api, "{url}");
        }
        assert!(is_own_api("192.168.1.50".parse().expect("ip"), 9420));
    }

    #[test]
    fn a_site_or_a_name_that_says_nothing_passes_the_first_check() {
        for url in [
            "https://example.com/",
            "https://example.com./path",
            "http://8.8.8.8/",
            "http://[2001:4860:4860::8888]/",
            "http://[::ffff:8.8.8.8]/",
            "http://nas.lan:5000/",
            "http://homeassistant:8123/",
        ] {
            check_viewport_url(url).unwrap_or_else(|error| panic!("{url}: {error}"));
        }
        for url in ["ftp://example.com/x", "file:///etc/passwd", "nas", ""] {
            assert!(check_viewport_url(url).is_err(), "{url:?}");
            assert_eq!(refusal(url), None, "{url:?} is no address");
        }
    }

    #[test]
    fn a_refused_viewport_is_known_until_it_moves_on() {
        let url = "http://refused-viewport.lan:8123/lovelace";
        assert_eq!(refusal_for(url), None, "nothing about the name says so");

        let refusal = HomeRefusal {
            address: address("refused-viewport.lan:8443"),
            own_api: false,
        };
        let first = RefusedViewport::new(url, refusal.clone());
        let second = RefusedViewport::new(url, refusal.clone());
        assert_eq!(refusal_for(url), Some(refusal.clone()));
        assert_eq!(
            refusal_for("http://Refused-Viewport.lan:8123"),
            Some(refusal.clone()),
            "the page on the site makes no difference"
        );
        assert_eq!(refusal_for("http://refused-viewport.lan:9000"), None);
        drop(first);
        assert_eq!(refusal_for(url), Some(refusal));
        drop(second);
        assert_eq!(refusal_for(url), None);
    }

    #[test]
    fn an_answer_ends_a_refusal_unless_the_address_is_hypercolors_own() {
        let url = "http://answered-viewport.lan:8123/";
        let _answers = TestAnswers::allow(&["answered-viewport.lan:8123"]);
        for own_api in [false, true] {
            let refusal = HomeRefusal {
                address: address("answered-viewport.lan:8123"),
                own_api,
            };
            let _viewport = RefusedViewport::new(url, refusal.clone());
            assert_eq!(refusal_for(url), own_api.then_some(refusal));
        }
    }

    #[test]
    fn an_address_the_text_gives_away_is_known_before_any_load() {
        assert_eq!(
            refusal_for("192.168.77.8:8080"),
            Some(HomeRefusal {
                address: address("192.168.77.8:8080"),
                own_api: false,
            })
        );
        assert_eq!(refusal_for("https://example.com"), None);
        assert_eq!(refusal_for("not a url"), None);
    }
}
