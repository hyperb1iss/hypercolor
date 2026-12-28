//! One place on the home network: a host and a port.
//!
//! A web viewport may show an address at home once its owner allows that
//! exact address. The page check, the connection guard, the saved answers,
//! and the interface all compare addresses, so they are all written one way
//! here.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Longest host name DNS can carry.
const MAX_HOST_LEN: usize = 253;

/// A host and a port, such as `homeassistant.lan:8123` or `[fd00::5]:80`.
///
/// Names are lowercase and lose a trailing dot, since both spellings reach
/// the same place. IP addresses are in their shortest form.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HomeAddress {
    host: String,
    port: u16,
}

impl HomeAddress {
    /// The address of `port` on `host`. An IPv6 host may be in brackets.
    ///
    /// # Errors
    ///
    /// Refuses a host no connection can be opened to, and port zero.
    pub fn new(host: &str, port: u16) -> Result<Self, InvalidHomeAddress> {
        normal_host(host)
            .filter(|_| port != 0)
            .map(|host| Self { host, port })
            .ok_or_else(|| InvalidHomeAddress(format!("{host}:{port}")))
    }

    /// The host, without brackets around an IPv6 address.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }
}

/// The one spelling of `host`, or `None` when it names no host.
fn normal_host(host: &str) -> Option<String> {
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    if let Ok(ip) = bare.unwrap_or(host).parse::<Ipv6Addr>() {
        return Some(ip.to_string());
    }
    if bare.is_some() {
        return None;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(ip.to_string());
    }
    let labels: Vec<&str> = host.split('.').collect();
    let well_formed = host.len() <= MAX_HOST_LEN
        && labels.iter().all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        // A host that ends in a number is an IPv4 address in another
        // spelling. A URL never carries one, so an answer under that
        // spelling could not match anything.
        && !labels.last().is_some_and(|label| is_number(label));
    well_formed.then(|| host.to_ascii_lowercase())
}

/// Whether a URL reads `label` as a number, decimal or hexadecimal.
fn is_number(label: &str) -> bool {
    let hex = label
        .strip_prefix("0x")
        .or_else(|| label.strip_prefix("0X"));
    match hex {
        Some(digits) => digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
        None => label.bytes().all(|byte| byte.is_ascii_digit()),
    }
}

/// The scheme with its `://`, if the text has one, and the host with its
/// port. The rest of a URL can hold a password or a token.
#[must_use]
pub fn split_site(url: &str) -> (&str, &str) {
    let url = url.trim();
    let (scheme, rest) = url
        .find("://")
        .map_or(("", url), |end| url.split_at(end + "://".len()));
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let site = authority
        .rsplit_once('@')
        .map_or(authority, |(_, site)| site);
    (scheme, site)
}

impl fmt::Display for HomeAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(formatter, "[{}]:{}", self.host, self.port)
        } else {
            write!(formatter, "{}:{}", self.host, self.port)
        }
    }
}

impl From<HomeAddress> for String {
    fn from(address: HomeAddress) -> Self {
        address.to_string()
    }
}

impl TryFrom<String> for HomeAddress {
    type Error = InvalidHomeAddress;

    fn try_from(address: String) -> Result<Self, Self::Error> {
        address.parse()
    }
}

/// Why a text is not an address a web viewport can be allowed to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidHomeAddress(String);

impl fmt::Display for InvalidHomeAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "'{}' is not an address; name a host and a port, such as homeassistant.lan:8123",
            self.0
        )
    }
}

impl std::error::Error for InvalidHomeAddress {}

impl FromStr for HomeAddress {
    type Err = InvalidHomeAddress;

    fn from_str(address: &str) -> Result<Self, Self::Err> {
        let address = address.trim();
        let invalid = || InvalidHomeAddress(address.to_owned());
        let (host, port) = address.rsplit_once(':').ok_or_else(invalid)?;
        // An unbracketed IPv6 address has no way to say where it ends.
        if host.contains(':') && !host.starts_with('[') {
            return Err(invalid());
        }
        let port = Some(port)
            .filter(|port| port.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|port| port.parse().ok())
            .ok_or_else(invalid)?;
        Self::new(host, port).map_err(|_| invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> HomeAddress {
        text.parse().expect("test address should parse")
    }

    #[test]
    fn spellings_of_one_place_are_one_address() {
        for (spelling, normal) in [
            ("HomeAssistant.LAN:8123", "homeassistant.lan:8123"),
            ("homeassistant.lan.:8123", "homeassistant.lan:8123"),
            (" nas:5000 ", "nas:5000"),
            ("192.168.1.8:80", "192.168.1.8:80"),
            ("192.168.1.8.:80", "192.168.1.8:80"),
            ("[FD00:0:0::5]:80", "[fd00::5]:80"),
            ("localhost:3000", "localhost:3000"),
            ("3dprinter:8080", "3dprinter:8080"),
            ("nas.3lan:8080", "nas.3lan:8080"),
            ("0xnas:80", "0xnas:80"),
        ] {
            assert_eq!(address(spelling).to_string(), normal, "{spelling}");
        }
        assert_eq!(
            HomeAddress::new("[fd00::5]", 80),
            HomeAddress::new("fd00:0::5", 80)
        );
        assert_eq!(address("[fd00::5]:80").host(), "fd00::5");
    }

    #[test]
    fn another_host_or_port_is_another_address() {
        assert_ne!(
            address("homeassistant.lan:8123"),
            address("homeassistant.lan:80")
        );
        assert_ne!(
            address("homeassistant.lan:8123"),
            address("homeassistant:8123")
        );
    }

    #[test]
    fn texts_that_name_no_place_are_refused() {
        for text in [
            "",
            "homeassistant.lan",
            "homeassistant.lan:",
            "homeassistant.lan:0",
            "homeassistant.lan:+80",
            "homeassistant.lan:65536",
            "http://homeassistant.lan:8123",
            "homeassistant.lan:8123/lovelace",
            ":8123",
            "nas..lan:80",
            "*.lan:80",
            "user@nas.lan:80",
            "0x7f.1:80",
            "127.0.0.0x1:80",
            "nas.0x:80",
            "nas.42:80",
            "127.1:80",
            "2130706433:80",
            "fd00::5:80",
            "[nas.lan]:80",
            "[fd00::5:80",
            "bücher.lan:80",
        ] {
            assert!(text.parse::<HomeAddress>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn an_address_travels_as_text() {
        let saved = serde_json::to_string(&address("Nas.lan:5000")).expect("serialize");
        assert_eq!(saved, r#""nas.lan:5000""#);
        assert_eq!(
            serde_json::from_str::<HomeAddress>(r#""NAS.lan:5000""#).expect("deserialize"),
            address("nas.lan:5000")
        );
        assert!(serde_json::from_str::<HomeAddress>(r#""nas.lan""#).is_err());
    }
}
