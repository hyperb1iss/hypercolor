//! How the desktop app proves itself to a daemon it did not start.
//!
//! The app's window is a page on another origin, so the daemon refuses its
//! changes unless they carry a credential only a trusted launcher holds. A
//! daemon the app starts inherits one. A daemon that was already running,
//! such as the Linux user service, leaves a fresh one here at every start,
//! in a file only its own user can read.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

use hypercolor_persistence::{AtomicFileWriter, PersistenceError};
use hypercolor_types::service::ProtectedControlCredential;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

const LOCAL_SESSION_FILE: &str = "local-session.json";
const LOCAL_SESSION_FILE_MODE: u32 = 0o600;

/// The credential of one daemon run and the addresses that run holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalDaemonSession {
    listen: Vec<SocketAddr>,
    credential: ProtectedControlCredential,
}

/// A daemon could not leave its credential for the desktop app.
#[derive(Debug, thiserror::Error)]
pub enum LocalSessionError {
    /// The session did not serialize.
    #[error("failed to encode the local session: {0}")]
    Encode(#[from] serde_json::Error),
    /// The file could not be written.
    #[error(transparent)]
    Write(#[from] PersistenceError),
}

impl LocalDaemonSession {
    /// Where the current user's daemon leaves its session.
    #[must_use]
    pub fn path() -> PathBuf {
        super::paths::state_dir().join(LOCAL_SESSION_FILE)
    }

    /// Mint a credential for a daemon that holds `listen`.
    ///
    /// Call this once the listeners are bound. A client trusts a session only
    /// for an address it names, so an address this daemon does not hold
    /// would send the credential to whoever does.
    #[must_use]
    pub fn mint(listen: Vec<SocketAddr>) -> Self {
        Self {
            listen,
            credential: ProtectedControlCredential::generate(),
        }
    }

    /// Leave this session at `path` in place of the previous run's.
    ///
    /// The daemon accepts the credential whether or not this succeeds: a
    /// write that fails now may still be completed later.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), LocalSessionError> {
        AtomicFileWriter::with_file_mode(path, LOCAL_SESSION_FILE_MODE)?
            .write(&serde_json::to_vec(self)?)?;
        Ok(())
    }

    /// Read the session at `path`, or `None` when there is none to use.
    ///
    /// The daemon that wrote it may be gone, so ask the running one whether
    /// it accepts the credential before relying on it.
    #[must_use]
    pub fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    /// The credential this daemon run accepts.
    #[must_use]
    pub const fn credential(&self) -> &ProtectedControlCredential {
        &self.credential
    }

    /// The credential, when `base` can only reach the daemon that wrote it.
    ///
    /// Another user's daemon may hold the usual port on a shared computer,
    /// and it must never be handed this user's credential.
    #[must_use]
    pub fn credential_for(&self, base: &Url) -> Option<&ProtectedControlCredential> {
        let port = base.port_or_known_default()?;
        let held = |ip: IpAddr| {
            ip.is_loopback()
                && self.listen.iter().any(|address| {
                    address.port() == port
                        && address.is_ipv4() == ip.is_ipv4()
                        && (address.ip() == ip || address.ip().is_unspecified())
                })
        };
        let reaches_only_this_daemon = match base.host()? {
            Host::Ipv4(ip) => held(ip.into()),
            Host::Ipv6(ip) => held(ip.into()),
            // The name may resolve to either address.
            Host::Domain(name) => {
                name.eq_ignore_ascii_case("localhost")
                    && held(Ipv4Addr::LOCALHOST.into())
                    && held(Ipv6Addr::LOCALHOST.into())
            }
        };
        reaches_only_this_daemon.then_some(&self.credential)
    }
}
