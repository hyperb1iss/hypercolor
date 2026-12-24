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

use servo_config::pref;
use tokio::net::TcpStream;

/// Whether a page may connect to an address.
pub type AddressFilter = fn(IpAddr) -> bool;

static ADDRESS_FILTER: OnceLock<AddressFilter> = OnceLock::new();

/// Set the filter for every connection this process opens for a page. The
/// first call wins. Until there is one, every connection is refused.
pub fn set_address_filter(filter: AddressFilter) {
    let _ = ADDRESS_FILTER.set(filter);
}

/// Resolve `host` and connect to the first address that is allowed and
/// answers. The address that was checked is the address that is dialed.
pub(crate) async fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let timeout = Duration::from_secs(pref!(network_connection_timeout));
    let mut last_error = None;
    for address in tokio::net::lookup_host((host, port)).await? {
        if !ADDRESS_FILTER.get().is_some_and(|allows| allows(address.ip())) {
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
