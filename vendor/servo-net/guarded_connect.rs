/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The one place this crate opens a TCP connection for a page.
//!
//! The embedder decides which addresses pages may reach, and the decision is
//! made on the address about to be dialed. A check on the URL alone misses
//! host names that resolve to a private address, answers that change between
//! two lookups, and redirects.

use std::io;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

use net_traits::request::Request;
use servo_base::id::WebViewId;
use servo_config::pref;
use servo_url::ServoUrl;
use tokio::net::TcpStream;

use crate::request_interceptor::is_for_main_frame;

/// Where a page asks to connect to.
#[derive(Clone, Copy, Debug)]
pub struct Destination<'a> {
    /// The host as the page's URL names it.
    pub host: &'a str,
    pub port: u16,
    /// Whether [`ConnectionPolicy::may_reach_home`] said yes to the page that
    /// asks.
    pub home: bool,
}

/// What the embedder decides about the connections pages open.
#[derive(Clone, Copy)]
pub struct ConnectionPolicy {
    /// Whether a page may connect to an address its destination resolved to.
    pub allows: fn(Destination<'_>, IpAddr) -> bool,
    /// Whether the page in a webview may reach this host and port on the home
    /// network.
    pub may_reach_home: fn(WebViewId, &str, u16) -> bool,
    /// Told when the document of a webview's main frame could not be fetched
    /// from a host and port.
    pub document_failed: fn(WebViewId, &str, u16),
}

static CONNECTION_POLICY: OnceLock<ConnectionPolicy> = OnceLock::new();

/// Set the policy for every connection this process opens for a page. The
/// first call wins. Until there is one, every connection is refused.
pub fn set_connection_policy(policy: ConnectionPolicy) {
    let _ = CONNECTION_POLICY.set(policy);
}

/// Whether the page behind `request` may reach `url` on the home network.
pub(crate) fn may_reach_home(request: &Request, url: &ServoUrl) -> bool {
    match (
        CONNECTION_POLICY.get(),
        request.target_webview_id,
        url.host_str(),
        url.port_or_known_default(),
    ) {
        (Some(policy), Some(webview), Some(host), Some(port)) => {
            (policy.may_reach_home)(webview, host, port)
        },
        _ => false,
    }
}

/// Tell the embedder that `url` could not be fetched, if it is what the main
/// frame of a webview was about to show.
pub(crate) fn note_failed_load(request: &Request, url: &ServoUrl) {
    if !is_for_main_frame(request) {
        return;
    }
    if let (Some(policy), Some(webview), Some(host), Some(port)) = (
        CONNECTION_POLICY.get(),
        request.target_webview_id,
        url.host_str(),
        url.port_or_known_default(),
    ) {
        (policy.document_failed)(webview, host, port);
    }
}

/// Resolve `dialed_host` and connect to the first address that is allowed and
/// answers. The address that was checked is the address that is dialed.
///
/// `dialed_host` differs from the destination's host only when a hosts file
/// replaces it.
pub(crate) async fn connect(
    destination: Destination<'_>,
    dialed_host: &str,
) -> io::Result<TcpStream> {
    let dialed_host = dialed_host.trim_start_matches('[').trim_end_matches(']');
    let timeout = Duration::from_secs(pref!(network_connection_timeout));
    let mut last_error = None;
    for address in tokio::net::lookup_host((dialed_host, destination.port)).await? {
        if !CONNECTION_POLICY
            .get()
            .is_some_and(|policy| (policy.allows)(destination, address.ip()))
        {
            last_error = Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "pages may not connect to this address",
            ));
            continue;
        }
        match tokio::time::timeout(timeout, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => last_error = Some(error),
            Err(_) => last_error = Some(io::ErrorKind::TimedOut.into()),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "the host name has no address")
    }))
}
