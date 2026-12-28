//! What a page inside Servo may load.
//!
//! Servo asks before every load a page makes: each fetch, image, script,
//! frame, worker, WebSocket, redirect hop, and navigation. This decides. The
//! address behind a host name is checked separately, when the connection
//! opens; see [`crate::internet_address`].

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hypercolor_types::effect_network::EffectNetwork;
use hypercolor_types::home_address::HomeAddress;
use url::Url;

use super::home_page::ChosenPage;
use crate::effect::home_access;

/// What the page in a session may load.
#[derive(Debug, Clone, Default)]
pub(super) enum PageAccess {
    /// No page yet: a blank document and nothing else.
    #[default]
    Blank,
    /// An effect or face: its own files, and the sites its owner allowed.
    Effect(EffectAccess),
    /// A web page the owner chose: anything on the web, no files, and the
    /// addresses at home that the owner allowed on the host they chose.
    Web(Arc<ChosenPage>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EffectAccess {
    /// The file Servo loads, which may be a prepared copy.
    page: PathBuf,
    /// The folder the effect's author put its files in.
    folder: Option<PathBuf>,
    network: EffectNetwork,
}

/// Why a load was refused, in words for the effect's author.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The effect never asked for this site.
    NotRequested(String),
    /// The effect asked and the owner has not said yes.
    NotAllowed(String),
    /// A site the effect may reach, over a connection others can read.
    NotEncrypted(String),
    /// An address at home that the owner allowed for another page.
    AtHome(HomeAddress),
    /// A file outside the effect's folder.
    OutsideFolder,
    /// A scheme no page may use here.
    Scheme(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRequested(host) => write!(
                formatter,
                "Blocked a connection to {host}. Effects have no network access until they ask \
                 for a site by name: <meta network-access=\"{host}\" />"
            ),
            Self::NotAllowed(host) => write!(
                formatter,
                "Blocked a connection to {host}. This effect asks for it, and it has not been \
                 allowed yet. Allow it on the effect's page in Hypercolor."
            ),
            Self::NotEncrypted(host) => write!(
                formatter,
                "Blocked an unencrypted connection to {host}. Use https or wss."
            ),
            Self::AtHome(address) => write!(
                formatter,
                "Blocked a connection to {address}. It is on the home network, and only a web \
                 viewport opened for that address can show it."
            ),
            Self::OutsideFolder => formatter
                .write_str("Blocked a file. An effect can load files from its own folder only."),
            Self::Scheme(scheme) => {
                write!(
                    formatter,
                    "Blocked a load. Pages cannot use {scheme}: here."
                )
            }
        }
    }
}

impl PageAccess {
    /// Access for the effect authored at `source` and loaded from `page`.
    pub(super) fn effect(source: &Path, page: &Path, network: EffectNetwork) -> Self {
        Self::Effect(EffectAccess {
            page: canonical(page),
            folder: canonical(source).parent().map(Path::to_path_buf),
            network,
        })
    }

    /// Whether the page may load `url`.
    pub(super) fn check(&self, url: &Url) -> Result<(), Refusal> {
        match url.scheme() {
            // Bytes the page already holds.
            "data" | "blob" if !matches!(self, Self::Blank) => return Ok(()),
            "about" if matches!(url.path(), "blank" | "srcdoc") => return Ok(()),
            _ => {}
        }
        match self {
            Self::Blank => Err(Refusal::Scheme(url.scheme().to_owned())),
            Self::Effect(effect) => effect.check(url),
            Self::Web(page) => match url.scheme() {
                "http" | "https" | "ws" | "wss" => {
                    refuse_allowed_home(url, |address| page.may_show(address))
                }
                scheme => Err(Refusal::Scheme(scheme.to_owned())),
            },
        }
    }
}

impl EffectAccess {
    fn check(&self, url: &Url) -> Result<(), Refusal> {
        match url.scheme() {
            "file" => self.check_file(url),
            scheme @ ("http" | "https" | "ws" | "wss") => {
                let host = url.host_str().unwrap_or_default().to_owned();
                if !self.network.names(&host) {
                    Err(Refusal::NotRequested(host))
                } else if !self.network.allowed {
                    Err(Refusal::NotAllowed(host))
                } else if matches!(scheme, "http" | "ws") {
                    Err(Refusal::NotEncrypted(host))
                } else {
                    refuse_allowed_home(url, |_| false)
                }
            }
            scheme => Err(Refusal::Scheme(scheme.to_owned())),
        }
    }

    /// Links are followed before the comparison, so neither `..` nor a
    /// symbolic link in the effect's folder leads out of it.
    fn check_file(&self, url: &Url) -> Result<(), Refusal> {
        // A file URL with a host is a network share.
        if url.host().is_some() {
            return Err(Refusal::OutsideFolder);
        }
        let path = url
            .to_file_path()
            .ok()
            .and_then(|path| path.canonicalize().ok())
            .ok_or(Refusal::OutsideFolder)?;
        let inside = path == self.page
            || self
                .folder
                .as_ref()
                .is_some_and(|folder| path != *folder && path.starts_with(folder));
        if inside {
            Ok(())
        } else {
            Err(Refusal::OutsideFolder)
        }
    }
}

/// Refuse an address at home that the owner allowed, unless it was for this
/// page. One that nobody allowed is refused when its connection opens, which
/// is the first time a host name is known to lead home.
fn refuse_allowed_home(
    url: &Url,
    may_show: impl FnOnce(&HomeAddress) -> bool,
) -> Result<(), Refusal> {
    match home_access::address_of(url) {
        Some(address) if home_access::is_allowed(&address) && !may_show(&address) => {
            Err(Refusal::AtHome(address))
        }
        _ => Ok(()),
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("test URL should parse")
    }

    fn file_url(path: &Path) -> Url {
        Url::from_file_path(path).expect("test path should be absolute")
    }

    fn network(sites: &[&str], allowed: bool) -> EffectNetwork {
        EffectNetwork {
            sites: sites
                .iter()
                .map(|site| site.parse().expect("test site should parse"))
                .collect(),
            allowed,
        }
    }

    fn web(chosen: &str) -> PageAccess {
        PageAccess::Web(ChosenPage::detached(chosen))
    }

    struct Fixture {
        dir: tempfile::TempDir,
        access: PageAccess,
    }

    fn effect(network: EffectNetwork) -> Fixture {
        let dir = tempfile::tempdir().expect("temp dir");
        for folder in ["effect/art", "runtime", "effect-other"] {
            std::fs::create_dir_all(dir.path().join(folder)).expect("fixture folder");
        }
        for file in [
            "effect/page.html",
            "effect/art/sky.png",
            "runtime/copy.html",
            "runtime/other.html",
            "effect-other/page.html",
            "secret.txt",
        ] {
            std::fs::write(dir.path().join(file), "x").expect("fixture file");
        }
        let access = PageAccess::effect(
            &dir.path().join("effect/page.html"),
            &dir.path().join("runtime/copy.html"),
            network,
        );
        Fixture { dir, access }
    }

    #[test]
    fn an_effect_reads_its_own_folder_and_no_other_file() {
        let Fixture { dir, access } = effect(EffectNetwork::default());
        for file in [
            "effect/page.html",
            "effect/art/sky.png",
            "runtime/copy.html",
        ] {
            assert_eq!(
                access.check(&file_url(&dir.path().join(file))),
                Ok(()),
                "{file}"
            );
        }
        for file in [
            "secret.txt",
            "effect",
            "effect-other/page.html",
            "runtime/other.html",
            "effect/missing.png",
        ] {
            assert_eq!(
                access.check(&file_url(&dir.path().join(file))),
                Err(Refusal::OutsideFolder),
                "{file}"
            );
        }
        let climbing = format!("file://{}/effect/%2e%2e/secret.txt", dir.path().display());
        assert_eq!(access.check(&url(&climbing)), Err(Refusal::OutsideFolder));
        assert_eq!(
            access.check(&url("file://nas/share/photo.png")),
            Err(Refusal::OutsideFolder)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_folder_does_not_lead_out_of_it() {
        let Fixture { dir, access } = effect(EffectNetwork::default());
        let link = dir.path().join("effect/link.txt");
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), &link).expect("symlink");
        assert_eq!(access.check(&file_url(&link)), Err(Refusal::OutsideFolder));
    }

    #[test]
    fn an_effect_reaches_only_sites_it_named_and_the_owner_allowed() {
        let quiet = effect(EffectNetwork::default()).access;
        let asking = effect(network(&["api.example.com"], false)).access;
        let allowed = effect(network(&["api.example.com", "*.tile.test"], true)).access;
        let api = url("https://api.example.com/now");
        let host = || "api.example.com".to_owned();

        assert_eq!(quiet.check(&api), Err(Refusal::NotRequested(host())));
        assert_eq!(asking.check(&api), Err(Refusal::NotAllowed(host())));
        assert_eq!(allowed.check(&api), Ok(()));
        assert_eq!(
            allowed.check(&url("wss://api.example.com:8443/live")),
            Ok(())
        );
        assert_eq!(allowed.check(&url("https://a.tile.test/1.png")), Ok(()));

        for plain in ["http://api.example.com/now", "ws://api.example.com/live"] {
            assert_eq!(
                allowed.check(&url(plain)),
                Err(Refusal::NotEncrypted(host())),
                "{plain}"
            );
        }
        for elsewhere in [
            "https://evil.test/",
            "https://api.example.com@evil.test/",
            "http://192.168.1.1/",
            "http://127.0.0.1:9420/api/v1/system",
            "https://[::1]/",
        ] {
            assert!(
                matches!(
                    allowed.check(&url(elsewhere)),
                    Err(Refusal::NotRequested(_))
                ),
                "{elsewhere}"
            );
        }
    }

    #[test]
    fn a_web_page_reaches_the_web_and_no_files() {
        for address in [
            "https://example.com/",
            "http://example.com/",
            "wss://example.com/",
        ] {
            assert_eq!(
                web("https://example.com").check(&url(address)),
                Ok(()),
                "{address}"
            );
        }
        for address in [
            "file:///etc/passwd",
            "ftp://example.com/",
            "servo:preferences",
        ] {
            assert!(
                web("https://example.com").check(&url(address)).is_err(),
                "{address}"
            );
        }
    }

    #[test]
    fn an_allowed_address_at_home_belongs_to_the_viewport_opened_for_it() {
        let _answers =
            home_access::TestAnswers::allow(&["dashboard.lan:8123", "dashboard.lan:443"]);
        let page = ChosenPage::detached("http://dashboard.lan:8123/lovelace");
        let own = PageAccess::Web(Arc::clone(&page));
        let effect = effect(network(&["dashboard.lan"], true)).access;
        for address in [
            "https://dashboard.lan/",
            "wss://dashboard.lan/api",
            "https://Dashboard.lan./",
        ] {
            assert_eq!(own.check(&url(address)), Ok(()), "{address}");
            for other in [&web("https://example.com"), &effect] {
                assert!(
                    matches!(other.check(&url(address)), Err(Refusal::AtHome(_))),
                    "{address}"
                );
            }
        }

        page.main_frame_goes_to(&url("http://dashboard.lan:8123/next"));
        assert_eq!(own.check(&url("ws://dashboard.lan:8123/")), Ok(()));
        page.main_frame_goes_to(&url("https://example.com/"));
        page.main_frame_goes_to(&url("http://dashboard.lan:8123/back"));
        assert!(
            own.check(&url("ws://dashboard.lan:8123/")).is_err(),
            "coming back is not the owner's choice"
        );
    }

    #[test]
    fn a_blank_session_loads_nothing() {
        assert_eq!(PageAccess::Blank.check(&url("about:blank")), Ok(()));
        for address in [
            "https://example.com/",
            "file:///etc/passwd",
            "data:text/html,x",
        ] {
            assert!(PageAccess::Blank.check(&url(address)).is_err(), "{address}");
        }
    }

    #[test]
    fn every_page_may_use_bytes_it_already_holds() {
        let effect = effect(EffectNetwork::default()).access;
        for access in [&effect, &web("https://example.com")] {
            for address in ["data:image/png;base64,AA==", "blob:null/1", "about:srcdoc"] {
                assert_eq!(access.check(&url(address)), Ok(()), "{address}");
            }
            assert!(access.check(&url("about:memory")).is_err());
        }
    }
}
