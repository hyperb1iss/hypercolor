//! What an effect may reach over the network.
//!
//! Effects have no network access. One that needs it names the sites it
//! wants, and the owner allows exactly those.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Longest host name DNS can carry.
const MAX_HOST_LEN: usize = 253;
/// Most sites one effect may name. A prompt past this is not read.
pub const MAX_EFFECT_SITES: usize = 16;

/// A site an effect may ask to reach: a host name such as `api.weather.gov`,
/// or `*.example.com` for every host under a domain.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(value_type = String))]
#[serde(try_from = "String", into = "String")]
pub struct SiteName(String);

impl SiteName {
    /// The name as the effect wrote it, lowercased.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `host` is this site. A wildcard covers hosts under its
    /// domain and not the domain itself.
    #[must_use]
    pub fn covers(&self, host: &str) -> bool {
        let host = host.strip_suffix('.').unwrap_or(host);
        match self.0.strip_prefix('*') {
            Some(suffix) => {
                host.len() > suffix.len()
                    && host.is_char_boundary(host.len() - suffix.len())
                    && host[host.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
            }
            None => host.eq_ignore_ascii_case(&self.0),
        }
    }
}

impl fmt::Display for SiteName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<SiteName> for String {
    fn from(site: SiteName) -> Self {
        site.0
    }
}

impl TryFrom<String> for SiteName {
    type Error = InvalidSiteName;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        name.parse()
    }
}

/// Why a name cannot be a site an effect asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidSiteName(String);

impl fmt::Display for InvalidSiteName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "'{}' is not a site an effect can ask for; name a host such as api.example.com, \
             or *.example.com for every host under a domain, without a scheme, port, or path",
            self.0
        )
    }
}

impl std::error::Error for InvalidSiteName {}

impl FromStr for SiteName {
    type Err = InvalidSiteName;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        let site = name.trim().to_ascii_lowercase();
        let host = site.strip_prefix("*.").unwrap_or(&site);
        let labels: Vec<&str> = host.split('.').collect();
        let well_formed = host.len() <= MAX_HOST_LEN
            && labels.len() >= 2
            && labels.iter().all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            })
            // No top-level domain starts with a digit, and every way to
            // write an IPv4 address ends in a label that does.
            && labels
                .last()
                .is_some_and(|label| label.starts_with(|first: char| first.is_ascii_alphabetic()));
        if well_formed {
            Ok(Self(site))
        } else {
            Err(InvalidSiteName(name.trim().to_owned()))
        }
    }
}

/// The sites an effect asks to reach, and whether the owner allowed them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct EffectNetwork {
    /// Sites the effect names, sorted. Empty for an effect that never asks.
    #[serde(default)]
    pub sites: Vec<SiteName>,
    /// Whether the owner allowed these sites. The effect registry decides
    /// this from the owner's saved answers and overwrites any other value.
    #[serde(default)]
    pub allowed: bool,
}

impl EffectNetwork {
    /// Whether the effect asks for no network access.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }

    /// Whether the effect names `host` among its sites.
    #[must_use]
    pub fn names(&self, host: &str) -> bool {
        self.sites.iter().any(|site| site.covers(host))
    }
}

/// Something private an effect reads, which network access would let it send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PrivateInput {
    /// Keys, pointer, and touches.
    Keyboard,
    /// What the screen shows.
    Screen,
    /// Sound the computer hears or plays.
    Audio,
    /// What is playing.
    Media,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(name: &str) -> SiteName {
        name.parse().expect("test site should parse")
    }

    #[test]
    fn a_site_covers_only_its_own_host() {
        let api = site(" API.Weather.gov ");
        assert_eq!(api.as_str(), "api.weather.gov");
        assert!(api.covers("api.weather.gov"));
        assert!(api.covers("API.weather.gov."));
        for host in [
            "weather.gov",
            "x.api.weather.gov",
            "api.weather.gov.evil.test",
        ] {
            assert!(!api.covers(host), "{host}");
        }
    }

    #[test]
    fn a_wildcard_covers_hosts_under_its_domain() {
        let tiles = site("*.tile.test");
        assert!(tiles.covers("a.tile.test"));
        assert!(tiles.covers("a.b.tile.test"));
        for host in [
            "tile.test",
            "eviltile.test",
            "a.tile.test.evil.test",
            "é.test",
        ] {
            assert!(!tiles.covers(host), "{host}");
        }
    }

    #[test]
    fn addresses_local_names_and_urls_are_not_sites() {
        for name in [
            "",
            "*",
            "*.",
            "*.com",
            "localhost",
            "router",
            "192.168.1.1",
            "0x7f.0.0.1",
            "127.1",
            "1.2.3.0x4",
            "[::1]",
            "https://api.example.com",
            "api.example.com:8443",
            "api.example.com/path",
            "a..example.com",
            "*.*.example.com",
            "-a.example.com",
            "exämple.com",
        ] {
            assert!(name.parse::<SiteName>().is_err(), "{name}");
        }
    }
}
