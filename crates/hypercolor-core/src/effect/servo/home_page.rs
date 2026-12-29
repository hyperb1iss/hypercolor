//! Which running page may use the owner's answer about an address at home.
//!
//! An answer names an address, and every page in the process shares one
//! connection guard, so the guard also has to know who asks. A viewport's
//! page is known by its webview, and it counts as the owner's page for as
//! long as its main frame stays on the host its owner typed.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use hypercolor_types::home_address::HomeAddress;
use net::guarded_connect::{Access, ConnectionPolicy, Destination, HomePage};
use servo::WebViewId;
use tokio::sync::watch;
use url::Url;

use crate::effect::home_access::{self, Answers, HomeRefusal};
use crate::internet_address::{Whereabouts, whereabouts};

/// What Servo asks before it opens a connection for any page.
pub const CONNECTION_POLICY: ConnectionPolicy = ConnectionPolicy {
    allows,
    connected,
    home_page,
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
    /// What connections to this host are known by, and kept in.
    connections: Arc<HomePage>,
    /// Set once this page may connect to nothing more at home, which also ends
    /// what it has open there. Its main frame left, or its host led outside.
    way_home_over: watch::Sender<bool>,
    /// Set once the main frame has gone to another host. The page there was
    /// not the owner's choice, and neither is one it leads back to.
    left: AtomicBool,
    /// Addresses at home on this host that a connection was refused to.
    refused: Mutex<Vec<HomeRefusal>>,
    /// The main frame's document that could not be fetched.
    failed_document: Mutex<Option<FailedDocument>>,
}

#[derive(Debug, Clone)]
struct FailedDocument {
    address: HomeAddress,
    /// Whether it was something from its own host that asked for it.
    is_from_host: bool,
}

/// The address at home that kept a page from loading.
pub(super) enum RefusedDocument {
    /// The page itself led there, so its owner can be asked.
    ByPage(HomeRefusal),
    /// Something from another site in the page led it there. Nobody is asked
    /// about an address that a stranger picked.
    ByOthers(HomeAddress),
}

impl ChosenPage {
    fn new(url: &Url, answers: Answers) -> Self {
        static LAST_PAGE: AtomicU64 = AtomicU64::new(0);
        let number = LAST_PAGE.fetch_add(1, Ordering::Relaxed);
        Self {
            host: host_of(url),
            answers,
            connections: Arc::new(HomePage::new(number)),
            way_home_over: watch::Sender::new(false),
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

    /// The page with this number, unless it is gone.
    fn numbered(number: u64) -> Option<Arc<Self>> {
        PAGES
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()?
            .values()
            .filter_map(Weak::upgrade)
            .find(|page| page.connections.number() == number)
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

    /// Whether this page may ask for `address`, which is at home as far as the
    /// owner's answer goes. Where it leads is known once it connects.
    pub(super) fn may_show(&self, address: &HomeAddress) -> bool {
        self.answers.contains_key(address) && self.is_the_owners_choice()
    }

    fn is_the_owners_choice(&self) -> bool {
        !self.left.load(Ordering::Acquire) && !self.lost_an_answer()
    }

    /// The number of the answer that lets this page connect to `address` at
    /// home, if it may.
    fn answer_for(&self, address: &HomeAddress) -> Option<u64> {
        self.answers
            .get(address)
            .copied()
            .filter(|_| self.is_the_owners_choice() && !*self.way_home_over.borrow())
    }

    /// The main frame is about to load `url`.
    ///
    /// The page there now runs on until the next one has loaded, which can
    /// take as long as another site likes.
    pub(super) fn main_frame_goes_to(&self, url: &Url) {
        if host_of(url) != self.host {
            self.left.store(true, Ordering::Release);
            self.way_home_over.send_replace(true);
        }
    }

    /// The address at home that kept the page from loading, if one did.
    ///
    /// Only the document's own address counts. A page that did load cannot
    /// raise the question by connecting to a name that leads home.
    pub(super) fn refused_document(&self) -> Option<RefusedDocument> {
        let failed = lock(&self.failed_document).clone()?;
        let refusal = lock(&self.refused)
            .iter()
            .find(|refusal| refusal.address == failed.address)
            .cloned()?;
        Some(if failed.is_from_host {
            RefusedDocument::ByPage(refusal)
        } else {
            RefusedDocument::ByOthers(refusal.address)
        })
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

/// Whether a page may open this connection. One into the home network ends
/// with the answer that lets it through, with the page, and once the page has
/// left its host or that host leads outside.
fn allows(destination: Destination<'_>, ip: IpAddr) -> Access {
    access_to(destination, ip, whereabouts(ip))
}

fn access_to(destination: Destination<'_>, ip: IpAddr, whereabouts: Whereabouts) -> Access {
    match whereabouts {
        Whereabouts::Outside => return Access::Allowed,
        // An answer is about an address at home, which this may not be.
        Whereabouts::Unknown => return Access::Refused,
        Whereabouts::Home => {}
    }
    let Ok(address) = HomeAddress::new(destination.host, destination.port) else {
        return Access::Refused;
    };
    let own_api = home_access::is_own_api(ip, destination.port);
    if !own_api
        && let Some(asker) = destination.asker.filter(|asker| asker.is_from_host)
        && let Some(page) = ChosenPage::numbered(asker.page)
        && let Some(answer) = page.answer_for(&address)
    {
        let way_home_over = page.way_home_over.subscribe();
        return Access::AllowedUntil(Box::pin(async move {
            tokio::select! {
                () = home_access::until_withdrawn(address, answer) => {}
                () = until_over_or_gone(way_home_over) => {}
            }
        }));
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

/// Done once the page has no way home any more, or is gone.
async fn until_over_or_gone(mut way_home_over: watch::Receiver<bool>) {
    let _ = way_home_over.wait_for(|over| *over).await;
}

/// A page keeps its way home only while its own host never led out of it.
/// Whoever answers outside wrote what runs on the page now, and could point
/// the name at anything at home next.
///
/// This counts for every port, and for what the page embeds from elsewhere: a
/// frame can hold a page from the host too, which is then as good as this one.
fn connected(destination: Destination<'_>, ip: IpAddr) {
    note_where_it_led(destination, whereabouts(ip));
}

fn note_where_it_led(destination: Destination<'_>, whereabouts: Whereabouts) {
    if whereabouts != Whereabouts::Home
        && let Some(asker) = destination.asker
        && let Some(page) = ChosenPage::numbered(asker.page)
    {
        page.way_home_over.send_replace(true);
    }
}

/// The page in `webview`, if `host` is its own and the owner's answers let it
/// reach anything there.
fn home_page(webview: WebViewId, host: &str, port: u16) -> Option<Arc<HomePage>> {
    let address = HomeAddress::new(host, port).ok()?;
    let page = ChosenPage::of(webview)?;
    (page.host() == Some(address.host()) && !page.answers.is_empty() && page.is_the_owners_choice())
        .then(|| Arc::clone(&page.connections))
}

fn document_failed(webview: WebViewId, host: &str, port: u16, is_from_host: bool) {
    if let Some(page) = ChosenPage::of(webview)
        && let Ok(address) = HomeAddress::new(host, port)
        && page.host() == Some(address.host())
    {
        *lock(&page.failed_document) = Some(FailedDocument {
            address,
            is_from_host,
        });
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
    use std::pin::Pin;
    use std::task::{Context, Waker};

    use net::guarded_connect::Asker;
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

    const OUTSIDE: IpAddr = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));

    /// What Servo asks before it looks up where `host` leads.
    fn destination(webview: WebViewId, host: &str, port: u16) -> Destination<'_> {
        let asker = (CONNECTION_POLICY.home_page)(webview, host, port).map(|page| Asker {
            page: page.number(),
            is_from_host: true,
        });
        Destination { host, port, asker }
    }

    /// The same for a frame from another site in the page.
    fn from_a_frame(mut destination: Destination<'_>) -> Destination<'_> {
        if let Some(asker) = &mut destination.asker {
            asker.is_from_host = false;
        }
        destination
    }

    /// Servo's two questions about one connection, in its order.
    fn access(webview: WebViewId, host: &str, port: u16, ip: IpAddr) -> Access {
        (CONNECTION_POLICY.allows)(destination(webview, host, port), ip)
    }

    fn is_over(end: &mut Pin<Box<dyn Future<Output = ()> + Send>>) -> bool {
        let mut context = Context::from_waker(Waker::noop());
        end.as_mut().poll(&mut context).is_ready()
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
        assert!(before.may_show(&both[0]) && !before.may_show(&both[1]));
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
        assert!(!is_over(&mut end));
        let printer = "printer.lan:80".parse().expect("address");
        home_access::set_allowed([nas.clone(), printer].into());
        assert!(!is_over(&mut end), "another answer changes nothing here");

        home_access::set_allowed([].into());
        home_access::set_allowed([nas].into());
        assert!(
            is_over(&mut end),
            "the new answer is not the one it was opened with"
        );
    }

    #[test]
    fn a_connection_home_ends_when_the_page_leaves_its_host() {
        let _answers = TestAnswers::allow(&["nas.lan:5000"]);
        let page = open(webview(16), "http://nas.lan:5000/");
        let Access::AllowedUntil(mut end) = access(webview(16), "nas.lan", 5000, AT_HOME) else {
            panic!("the owner allowed this address");
        };
        page.main_frame_goes_to(&Url::parse("http://nas.lan:5000/next").expect("URL"));
        assert!(!is_over(&mut end), "that is still its host");
        assert!(connects(webview(16), "nas.lan", 5000, AT_HOME));

        page.main_frame_goes_to(&Url::parse("https://example.com/").expect("URL"));
        assert!(is_over(&mut end));
    }

    /// Looking a name up takes a while, and the owner can choose Stop and Allow
    /// in that time.
    #[test]
    fn a_connection_on_its_way_gets_no_newer_answer() {
        let _answers = TestAnswers::allow(&["nas.lan:5000"]);
        let nas: HomeAddress = "nas.lan:5000".parse().expect("address");
        let _page = open(webview(10), "http://nas.lan:5000/");
        let on_its_way = destination(webview(10), "nas.lan", 5000);
        home_access::set_allowed([].into());
        home_access::set_allowed([nas].into());
        assert!(matches!(
            (CONNECTION_POLICY.allows)(on_its_way, AT_HOME),
            Access::Refused
        ));
    }

    #[test]
    fn a_frame_from_another_site_has_no_way_home() {
        let _answers = TestAnswers::allow(&["moves.example:80"]);
        let framed = webview(13);
        let _page = open(framed, "http://moves.example/");
        let destination = destination(framed, "moves.example", 80);
        let frame = from_a_frame(destination);
        assert!(matches!(
            (CONNECTION_POLICY.allows)(frame, AT_HOME),
            Access::Refused
        ));
        assert!(connects(framed, "moves.example", 80, AT_HOME));

        // It can load a page from the host that is not from home, though.
        (CONNECTION_POLICY.connected)(frame, OUTSIDE);
        assert!(!connects(framed, "moves.example", 80, AT_HOME));
    }

    #[test]
    fn a_page_has_no_way_home_once_its_host_leads_outside() {
        let _answers = TestAnswers::allow(&["moves.example:80", "nas.lan:80"]);
        let url = "http://moves.example/";
        let (moved, other) = (webview(11), webview(12));
        let page = open(moved, url);
        let _other = open(other, "http://nas.lan/");
        let Access::AllowedUntil(mut end) = access(moved, "moves.example", 80, AT_HOME) else {
            panic!("the owner allowed this address");
        };

        // Another site that the page uses says nothing about its own host.
        (CONNECTION_POLICY.connected)(destination(moved, "example.com", 443), OUTSIDE);
        assert!(connects(moved, "moves.example", 80, AT_HOME));
        assert!(!is_over(&mut end));

        // A port nobody was asked about counts all the same.
        assert!(connects(moved, "moves.example", 8080, OUTSIDE));
        (CONNECTION_POLICY.connected)(destination(moved, "moves.example", 8080), OUTSIDE);
        assert!(!connects(moved, "moves.example", 80, AT_HOME));
        assert!(is_over(&mut end), "what it had open ends");
        assert!(connects(moved, "moves.example", 80, OUTSIDE));
        let address = "moves.example:80".parse().expect("address");
        assert!(page.may_show(&address), "its URL is not refused for that");

        assert!(connects(other, "nas.lan", 80, AT_HOME));
        drop(page);
        let _next = open(moved, url);
        assert!(connects(moved, "moves.example", 80, AT_HOME));
    }

    /// The computer's own networks can become unreadable between two
    /// connections, or between the two questions about one.
    #[test]
    fn an_address_that_may_be_anywhere_is_refused_and_ends_the_way_home() {
        let _answers = TestAnswers::allow(&["moves.example:80"]);
        let lost = webview(14);
        let page = open(lost, "http://moves.example/");
        let destination = destination(lost, "moves.example", 80);
        for ip in [OUTSIDE, AT_HOME] {
            assert!(matches!(
                access_to(destination, ip, Whereabouts::Unknown),
                Access::Refused
            ));
        }
        (CONNECTION_POLICY.document_failed)(lost, "moves.example", 80, true);
        assert!(page.refused_document().is_none(), "nothing to ask");
        assert!(connects(lost, "moves.example", 80, AT_HOME));

        note_where_it_led(destination, Whereabouts::Unknown);
        assert!(!connects(lost, "moves.example", 80, AT_HOME));
    }

    #[test]
    fn a_stranger_in_the_page_cannot_pick_what_its_owner_is_asked() {
        let picked = webview(15);
        let page = open(picked, "http://nas.lan/");
        assert!(!connects(picked, "nas.lan", 21, AT_HOME));
        assert!(!connects(picked, "nas.lan", 22, AT_HOME));
        assert!(page.refused_document().is_none(), "no document failed");

        (CONNECTION_POLICY.document_failed)(picked, "nas.lan", 22, false);
        let Some(RefusedDocument::ByOthers(address)) = page.refused_document() else {
            panic!("the page still failed to load");
        };
        assert_eq!(address.to_string(), "nas.lan:22");

        (CONNECTION_POLICY.document_failed)(picked, "nas.lan", 22, true);
        let Some(RefusedDocument::ByPage(refusal)) = page.refused_document() else {
            panic!("the page itself led there");
        };
        assert_eq!(refusal.address, address);
    }

    #[test]
    fn a_page_that_is_gone_leaves_nothing_behind() {
        let _answers = TestAnswers::allow(&["nas.lan:5000"]);
        let gone = webview(4);
        let page = open(gone, "http://nas.lan:5000/");
        let on_its_way = destination(gone, "nas.lan", 5000);
        let Access::AllowedUntil(mut end) = access(gone, "nas.lan", 5000, AT_HOME) else {
            panic!("the owner allowed this address");
        };
        drop(page);
        assert!(is_over(&mut end));
        assert!(!connects(gone, "nas.lan", 5000, AT_HOME));
        assert!(matches!(
            (CONNECTION_POLICY.allows)(on_its_way, AT_HOME),
            Access::Refused
        ));
    }

    #[test]
    fn an_address_outside_the_home_needs_no_answer() {
        assert!(connects(webview(5), "example.com", 443, OUTSIDE));
        assert!(!connects(webview(5), "example.com", 443, AT_HOME));
    }
}
