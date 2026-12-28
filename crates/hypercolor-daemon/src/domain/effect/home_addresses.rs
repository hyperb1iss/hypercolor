//! The addresses at home that the owner lets web viewports show.
//!
//! The answers live in their own file for the reason the ones about effects
//! do: any control client may write config, and config travels in backups,
//! while only the owner of this installation may open its network to a page.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use hypercolor_core::effect::RescanReport;
use hypercolor_core::effect::home_access::{self, DEFAULT_API_PORT, HomeRefusal};
use hypercolor_core::internet_address::is_this_computer;
use hypercolor_types::api::effects::{
    RefusedHomeAddress, SetWebViewportHomeAddressRequest, WebViewportHomeAddresses,
};
use hypercolor_types::home_address::HomeAddress;

use super::EffectContext;
use crate::domain::DomainError;
use crate::persistence::{serialize_json_pretty, write_atomic};

/// File name of the saved answers under the data root.
pub(crate) const HOME_ADDRESSES_FILE: &str = "web-viewport-home-addresses.json";

/// One installation's answers, and the file they are kept in.
#[derive(Debug, Clone)]
pub(crate) struct HomeAddressAnswers {
    file: PathBuf,
    allowed: Arc<Mutex<BTreeSet<HomeAddress>>>,
}

impl HomeAddressAnswers {
    /// Read the answers saved in `data_dir`. No page can use them before
    /// [`Self::put_in_force`].
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join(HOME_ADDRESSES_FILE);
        let allowed = Arc::new(Mutex::new(read_answers(&file)));
        Self { file, allowed }
    }

    /// Hold every page in this process to these answers.
    pub(crate) fn put_in_force(&self) {
        home_access::set_allowed(self.allowed());
    }

    fn allowed(&self) -> BTreeSet<HomeAddress> {
        self.allowed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Save an answer and hold pages to it. This writes a file.
    ///
    /// A yes counts once it is saved. A no counts even if saving it fails,
    /// and the error says that it may not survive a restart.
    fn set(&self, address: HomeAddress, allow: bool) -> Result<(), DomainError> {
        let mut allowed = self.allowed.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = allowed.clone();
        if allow {
            next.insert(address);
            self.save(&next)?;
            home_access::set_allowed(next.clone());
            *allowed = next;
            Ok(())
        } else {
            next.remove(&address);
            home_access::set_allowed(next.clone());
            *allowed = next;
            self.save(&allowed).map_err(|error| {
                tracing::warn!(%address, %error, "Could not save a withdrawn answer");
                DomainError::service_unavailable(format!(
                    "Web viewports can no longer show {address}, but that could not be saved. \
                     They may be able to again after a restart"
                ))
            })
        }
    }

    fn save(&self, allowed: &BTreeSet<HomeAddress>) -> Result<(), DomainError> {
        let payload =
            serialize_json_pretty(allowed).map_err(|error| DomainError::Internal(error.into()))?;
        write_atomic(&self.file, &payload).map_err(|error| DomainError::Internal(error.into()))
    }
}

/// A file that cannot be read allows nothing: the owner is asked again
/// rather than guessed at.
fn read_answers(file: &Path) -> BTreeSet<HomeAddress> {
    let raw = match std::fs::read(file) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeSet::new(),
        Err(error) => {
            tracing::warn!(
                path = %file.display(),
                %error,
                "Could not read which addresses at home web viewports may show; allowing none"
            );
            return BTreeSet::new();
        }
    };
    serde_json::from_slice(&raw).unwrap_or_else(|error| {
        tracing::warn!(
            path = %file.display(),
            %error,
            "Could not understand which addresses at home web viewports may show; allowing none"
        );
        BTreeSet::new()
    })
}

impl EffectContext {
    /// Which addresses at home web viewports may show. With `url`, the text
    /// of one viewport's URL control, this is about that viewport.
    pub(crate) fn web_viewport_home_addresses(
        &self,
        url: Option<&str>,
    ) -> WebViewportHomeAddresses {
        let allowed = self.identity.home_addresses.allowed();
        let Some(url) = url else {
            return WebViewportHomeAddresses {
                allowed: allowed.into_iter().collect(),
                refused: None,
            };
        };
        let Some(site) = home_access::site_of(url) else {
            return WebViewportHomeAddresses::default();
        };
        let refused = home_access::refusal_for(url)
            .filter(|refusal| refusal.own_api || !allowed.contains(&refusal.address))
            .map(|refusal| RefusedHomeAddress {
                address: refusal.address,
                can_allow: !refusal.own_api,
            });
        WebViewportHomeAddresses {
            allowed: allowed
                .into_iter()
                .filter(|address| address.host() == site.host())
                .collect(),
            refused,
        }
    }

    /// Save the owner's answer about one address at home. Viewports showing
    /// it follow at once.
    ///
    /// # Errors
    ///
    /// Refuses to allow an address where Hypercolor's own API answers.
    pub(crate) async fn set_web_viewport_home_address(
        &self,
        answer: SetWebViewportHomeAddressRequest,
    ) -> Result<WebViewportHomeAddresses, DomainError> {
        let SetWebViewportHomeAddressRequest { address, allowed } = answer;
        if allowed && is_own_api(&address).await {
            let refusal = HomeRefusal {
                address,
                own_api: true,
            };
            return Err(DomainError::validation(refusal.to_string()));
        }
        let answers = self.identity.home_addresses.clone();
        let answered = address.clone();
        let saved = tokio::task::spawn_blocking(move || answers.set(answered, allowed))
            .await
            .map_err(|error| DomainError::Internal(error.into()))?;
        // Open pages hear about a no that could not be saved as well.
        self.publish_registry_update(&RescanReport {
            updated: 1,
            ..RescanReport::default()
        });
        saved?;
        tracing::info!(
            %address,
            allowed,
            "The owner answered whether web viewports may show an address at home"
        );
        let host = address.host();
        Ok(WebViewportHomeAddresses {
            allowed: self
                .identity
                .home_addresses
                .allowed()
                .into_iter()
                .filter(|address| address.host() == host)
                .collect(),
            refused: None,
        })
    }
}

/// Whether Hypercolor's own API answers at `address`. A name is looked up,
/// and checked again whenever a page connects to it.
async fn is_own_api(address: &HomeAddress) -> bool {
    if address.port() == DEFAULT_API_PORT {
        return true;
    }
    if !home_access::is_own_api_port(address.port()) {
        return false;
    }
    if let Ok(ip) = address.host().parse::<IpAddr>() {
        return is_this_computer(ip);
    }
    tokio::net::lookup_host((address.host(), address.port()))
        .await
        .is_ok_and(|mut found| found.any(|found| is_this_computer(found.ip())))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use hypercolor_types::home_address::HomeAddress;

    use super::HomeAddressAnswers;

    fn address() -> HomeAddress {
        "homeassistant.lan:8123".parse().expect("address")
    }

    #[test]
    fn only_a_yes_waits_to_be_saved() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut answers = HomeAddressAnswers::load(dir.path());
        answers.set(address(), true).expect("the answer saves");
        assert_eq!(
            HomeAddressAnswers::load(dir.path()).allowed(),
            BTreeSet::from([address()])
        );

        // Nothing can be written below a file.
        answers.file = answers.file.join("answers.json");
        answers
            .set("nas.lan:5000".parse().expect("address"), true)
            .expect_err("the answer cannot be saved");
        assert_eq!(answers.allowed(), BTreeSet::from([address()]));
        let error = answers
            .set(address(), false)
            .expect_err("the answer cannot be saved");
        assert_eq!(answers.allowed(), BTreeSet::new());
        let said = error.to_string();
        assert!(said.contains("can no longer show"), "{said}");
        assert!(said.contains("after a restart"), "{said}");
    }
}
