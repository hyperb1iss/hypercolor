//! Which running page may use the owner's answer about an address at home.
//!
//! An answer names an address, and every page in the process shares one
//! connection guard, so the guard also has to know who asks. A viewport's
//! page is known by its webview, and it counts as the owner's page for as
//! long as its main frame stays on the host its owner typed.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use hypercolor_types::home_address::HomeAddress;
use net::guarded_connect::{Access, ConnectionPolicy, Destination};
use servo::WebViewId;
use url::Url;

use crate::effect::home_access::{self, Answers, HomeRefusal};
use crate::internet_address::is_outside_home;

/// What Servo asks before it opens a connection for any page.
pub const CONNECTION_POLICY: ConnectionPolicy = ConnectionPolicy {
    allows,
    may_reach_home,
    document_failed,
};

static PAGES: RwLock<Option<HashMap<WebViewId, Weak<ChosenPage>>>> = RwLock::new(None);

/// The page a viewport's owner chose, and what became of it.
#[derive(Debug)]
pub(super) struct ChosenPage {
    /// The host in the URL the owner gave. `None` for a URL without one.
    host: Option<String>,
    /// The owner's answers for this host when the load started.
    answers: Answers,
    /// Set once the main frame has gone to another host. The page there was
    /// not the owner's choice, and neither is one it leads back to.
    left: AtomicBool,
    /// Addresses at home on this host that a connection was refused to.
    refused: Mutex<Vec<HomeRefusal>>,
    /// The address the main frame's document could not be fetched from.
    failed_document: Mutex<Option<HomeAddress>>,
}

impl ChosenPage {
    fn new(url: &Url, answers: Answers) -> Self {
        Self {
            host: host_of(url),
            answers,
            left: AtomicBool::new(false),
            refused: Mutex::new(Vec::new()),
            failed_document: Mutex::new(None),
        }
    }

    /// The page at `url`, about to load in `webview`.
    pub(super) fn open(webview: WebViewId, url: &Url, answers: Answers) -> Arc<Self> {
        let page = Arc::new(Self::new(url, answers));
        let mut pages = PAGES.write().unwrap_or_else(PoisonError::into_inner);
        let pages = pages.get_or_insert_default();
        pages.retain(|_, page| page.strong_count() > 0);
        pages.insert(webview, Arc::downgrade(&page));
        page
    }

    fn of(webview: WebViewId) -> Option<Arc<Self>> {
        PAGES
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()?
            .get(&webview)?
            .upgrade()
    }

    /// The host the owner chose.
    fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// Whether the owner took back an answer this page was opened with. It
    /// may hold connections made with that answer.
    pub(super) fn lost_an_answer(&self) -> bool {
        home_access::any_withdrawn(&self.answers)
    }

    /// Whether this page may show `address`, which is at home.
    pub(super) fn may_show(&self, address: &HomeAddress) -> bool {
        self.answers.contains_key(address)
            && !self.left.load(Ordering::Acquire)
            && !self.lost_an_answer()
    }

    /// The main frame is about to load `url`.
    pub(super) fn main_frame_goes_to(&self, url: &Url) {
        if host_of(url) != self.host {
            self.left.store(true, Ordering::Release);
        }
    }

    /// The address at home that kept the page from loading, if one did.
    ///
    /// Only the document's own address counts. A page that did load cannot
    /// raise the question by connecting to a name that leads home.
    pub(super) fn home_refusal(&self) -> Option<HomeRefusal> {
        let failed = lock(&self.failed_document).clone()?;
        lock(&self.refused)
            .iter()
            .find(|refusal| refusal.address == failed)
            .cloned()
    }

    fn note_refusal(&self, refusal: HomeRefusal) {
        let mut refused = lock(&self.refused);
        if !refused.contains(&refusal) {
            // One host has only so many ports a document can fail on; the
            // latest are the ones a load is about to be judged by.
            if refused.len() == MAX_REFUSALS {
                refused.remove(0);
            }
            refused.push(refusal);
        }
    }
}

const MAX_REFUSALS: usize = 16;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The host of a URL a page loads over the network, spelled as in an answer.
fn host_of(url: &Url) -> Option<String> {
    home_access::address_of(url).map(|address| address.host().to_owned())
}

/// Whether a page may open this connection. One into the home network lasts
/// as long as the answer that lets it through.
fn allows(destination: Destination<'_>, ip: IpAddr) -> Access {
    if is_outside_home(ip) {
        return Access::Allowed;
    }
    let Ok(address) = HomeAddress::new(destination.host, destination.port) else {
        return Access::Refused;
    };
    let own_api = home_access::is_own_api(ip, destination.port);
    if destination.home
        && !own_api
        && let Some(answer) = home_access::answer_about(&address)
    {
        return Access::AllowedUntil(Box::pin(home_access::until_withdrawn(address, answer)));
    }
    note_refusal(&HomeRefusal { address, own_api });
    Access::Refused
}

fn note_refusal(refusal: &HomeRefusal) {
    let pages: Vec<_> = PAGES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .flatten()
        .filter_map(|(_, page)| page.upgrade())
        .filter(|page| page.host() == Some(refusal.address.host()))
        .collect();
    for page in pages {
        page.note_refusal(refusal.clone());
    }
}

/// Whether the page in `webview` was opened with the owner's answer for this
/// address, if there is one.
fn may_reach_home(webview: WebViewId, host: &str, port: u16) -> bool {
    HomeAddress::new(host, port)
        .is_ok_and(|address| ChosenPage::of(webview).is_some_and(|page| page.may_show(&address)))
}

fn document_failed(webview: WebViewId, host: &str, port: u16) {
    if let Some(page) = ChosenPage::of(webview)
        && let Ok(address) = HomeAddress::new(host, port)
        && page.host() == Some(address.host())
    {
        *lock(&page.failed_document) = Some(address);
    }
}

#[cfg(test)]
impl ChosenPage {
    /// A page no webview is showing.
    pub(super) fn detached(url: &str) -> Arc<Self> {
        let answers = home_access::answers_for(url);
        let url = Url::parse(url).expect("test URL should parse");
        Arc::new(Self::new(&url, answers))
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::task::{Context, Waker};

    use serde_json::json;

    use super::*;
    use crate::effect::home_access::TestAnswers;

    const AT_HOME: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 8));

    /// Servo hands these out only while it runs.
    fn webview(number: u32) -> WebViewId {
        serde_json::from_value(json!([number, {"namespace_id": number, "index": [1, null]}]))
            .expect("a webview id should parse")
    }

    fn open(webview: WebViewId, url: &str) -> Arc<ChosenPage> {
        let answers = home_access::answers_for(url);
        let url = Url::parse(url).expect("test URL should parse");
        ChosenPage::open(webview, &url, answers)
    }

    /// Servo's two questions about one connection, in its order.
    fn access(webview: WebViewId, host: &str, port: u16, ip: IpAddr) -> Access {
        let home = (CONNECTION_POLICY.may_reach_home)(webview, host, port);
        (CONNECTION_POLICY.allows)(Destination { host, port, home }, ip)
    }

    fn connects(webview: WebViewId, host: &str, port: u16, ip: IpAddr) -> bool {
        !matches!(access(webview, host, port, ip), Access::Refused)
    }

    /// The page check cannot refuse a name before it is known to lead home,
    /// so an answer given between the two checks reaches only this one.
    #[test]
    fn a_connection_uses_the_answer_only_for_the_page_it_was_given_for() {
        let _answers = TestAnswers::allow(&["nas.lan:5000"]);
        let (chosen, elsewhere, unknown) = (webview(1), webview(2), webview(3));
        let page = open(chosen, "http://nas.lan:5000/photos");
        let _other = open(elsewhere, "https://example.com/");

        assert!(connects(chosen, "nas.lan", 5000, AT_HOME));
        assert!(!connects(chosen, "nas.lan", 5001, AT_HOME));
        assert!(!connects(chosen, "printer.lan", 5000, AT_HOME));
        assert!(!connects(elsewhere, "nas.lan", 5000, AT_HOME));
        assert!(!connects(unknown, "nas.lan", 5000, AT_HOME));

        page.main_frame_goes_to(&Url::parse("https://example.com/").expect("URL"));
        page.main_frame_goes_to(&Url::parse("http://nas.lan:5000/").expect("URL"));
        assert!(!connects(chosen, "nas.lan", 5000, AT_HOME));
    }

    #[test]
    fn an_answer_is_only_for_pages_opened_after_it() {
        let answers = TestAnswers::allow(&["nas.lan:80"]);
        let (first, second) = (webview(6), webview(7));
        let before = open(first, "http://nas.lan/");
        let both = ["nas.lan:80", "nas.lan:5000"].map(|address| address.parse().expect("address"));
        home_access::set_allowed(both.clone().into());
        assert!(connects(first, "nas.lan", 80, AT_HOME));
        assert!(!connects(first, "nas.lan", 5000, AT_HOME));
        let after = open(second, "http://nas.lan/");
        assert!(connects(second, "nas.lan", 5000, AT_HOME));
        assert!(!before.lost_an_answer() && !after.lost_an_answer());

        home_access::set_allowed([both[0].clone()].into());
        home_access::set_allowed(both.into());
        assert!(!before.lost_an_answer(), "it never had that answer");
        assert!(after.lost_an_answer());
        assert!(!connects(second, "nas.lan", 5000, AT_HOME));
        drop(answers);
        assert!(before.lost_an_answer());
    }

    #[test]
    fn a_connection_home_ends_with_the_answer_it_was_opened_with() {
        let _answers = TestAnswers::allow(&["nas.lan:5000"]);
        let nas: HomeAddress = "nas.lan:5000".parse().expect("address");
        let _page = open(webview(8), "http://nas.lan:5000/");
        let Access::AllowedUntil(mut end) = access(webview(8), "nas.lan", 5000, AT_HOME) else {
            panic!("a connection home should not be allowed for good");
        };
        let mut over = || {
            let mut context = Context::from_waker(Waker::noop());
            end.as_mut().poll(&mut context).is_ready()
        };
        assert!(!over());
        let printer = "printer.lan:80".parse().expect("address");
        home_access::set_allowed([nas.clone(), printer].into());
        assert!(!over(), "another answer changes nothing here");

        home_access::set_allowed([].into());
        home_access::set_allowed([nas].into());
        assert!(over(), "the new answer is not the one it was opened with");
    }

    #[test]
    fn a_page_that_is_gone_leaves_nothing_behind() {
        let _answers = TestAnswers::allow(&["nas.lan:5000"]);
        let gone = webview(4);
        drop(open(gone, "http://nas.lan:5000/"));
        assert!(!connects(gone, "nas.lan", 5000, AT_HOME));
    }

    #[test]
    fn an_address_outside_the_home_needs_no_answer() {
        let outside = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
        assert!(connects(webview(5), "example.com", 443, outside));
        assert!(!connects(webview(5), "example.com", 443, AT_HOME));
    }
}
