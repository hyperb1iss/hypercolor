/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The one place this crate opens a TCP connection for a page.
//!
//! The embedder decides which addresses pages may reach, and the decision is
//! made on the address about to be dialed. A check on the URL alone misses
//! host names that resolve to a private address, answers that change between
//! two lookups, and redirects.

use std::future::Future;
use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{Context, Poll};
use std::time::Duration;

use hyper_util::client::legacy::connect::{Connected, Connection};
use net_traits::request::Request;
use servo_base::id::WebViewId;
use servo_config::pref;
use servo_url::ServoUrl;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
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

/// The embedder's answer about one connection.
pub enum Access {
    Refused,
    Allowed,
    /// Allowed until this is done. The connection ends then.
    AllowedUntil(Pin<Box<dyn Future<Output = ()> + Send>>),
}

/// What the embedder decides about the connections pages open.
#[derive(Clone, Copy)]
pub struct ConnectionPolicy {
    /// Whether a page may connect to an address its destination resolved to.
    pub allows: fn(Destination<'_>, IpAddr) -> Access,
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

/// A connection a page opened, which ends when the policy says so.
///
/// Closing the page is not enough for that. Servo cannot stop a running
/// script, so the script goes on using the connections it has, and a request
/// that waits for its answer is not cancelled either.
pub struct GuardedStream {
    stream: TcpStream,
    access: Access,
}

impl GuardedStream {
    /// Fails once the connection is no longer allowed. Until then, the task
    /// that polls is woken for it.
    fn poll_access(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if let Access::AllowedUntil(end) = &mut self.access &&
            end.as_mut().poll(cx).is_ready()
        {
            self.access = Access::Refused;
        }
        match self.access {
            Access::Refused => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "pages may no longer connect to this address",
            )),
            Access::Allowed | Access::AllowedUntil(_) => Ok(()),
        }
    }
}

impl AsyncRead for GuardedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll_access(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl AsyncWrite for GuardedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_access(cx)?;
        Pin::new(&mut self.stream).poll_write(cx, bytes)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.poll_access(cx)?;
        Pin::new(&mut self.stream).poll_write_vectored(cx, bytes)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

impl Connection for GuardedStream {
    fn connected(&self) -> Connected {
        self.stream.connected()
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
) -> io::Result<GuardedStream> {
    let dialed_host = dialed_host.trim_start_matches('[').trim_end_matches(']');
    let timeout = Duration::from_secs(pref!(network_connection_timeout));
    let mut last_error = None;
    for address in tokio::net::lookup_host((dialed_host, destination.port)).await? {
        let access = CONNECTION_POLICY
            .get()
            .map_or(Access::Refused, |policy| {
                (policy.allows)(destination, address.ip())
            });
        if matches!(access, Access::Refused) {
            last_error = Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "pages may not connect to this address",
            ));
            continue;
        }
        match tokio::time::timeout(timeout, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return Ok(GuardedStream { stream, access }),
            Ok(Err(error)) => last_error = Some(error),
            Err(_) => last_error = Some(io::ErrorKind::TimedOut.into()),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "the host name has no address")
    }))
}
