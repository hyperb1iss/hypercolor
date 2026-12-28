//! Which addresses belong to the internet, and which belong to home.
//!
//! Content that comes from strangers (effect pages, web pages, stream URLs)
//! may reach the internet but never the network Hypercolor runs on: its
//! router, cameras, storage, and Hypercolor's own API live there. The
//! question is asked about the address a connection is about to use, because
//! a host name says nothing about where it points.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use tracing::warn;

/// Address blocks outside the public IPv4 internet (IANA special-purpose
/// registry, plus multicast and the reserved top block).
const NOT_INTERNET_V4: &[(Ipv4Addr, u8)] = &[
    (Ipv4Addr::UNSPECIFIED, 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 3),
];

/// The only IPv6 block assigned to the internet.
const INTERNET_V6: (Ipv6Addr, u8) = (Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0), 3);

/// Blocks inside [`INTERNET_V6`] that tunnel elsewhere or name no one:
/// protocol assignments (Teredo among them), documentation, and 6to4.
const NOT_INTERNET_V6: &[(Ipv6Addr, u8)] = &[
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23),
    (Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16),
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20),
];

/// The well-known NAT64 prefix, whose last 32 bits are an IPv4 address.
const NAT64: (Ipv6Addr, u8) = (Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96);

/// Largest IPv6 block a provider hands one home. Every address in ours is
/// treated as ours, since IPv6 devices at home hold public addresses.
const HOME_PREFIX_V6: u8 = 48;

/// Whether `ip` is an address on the public internet.
///
/// This knows only the registries. An IPv6 device at home also passes; see
/// [`whereabouts`].
#[must_use]
pub fn is_internet(ip: IpAddr) -> bool {
    match unwrap_v4(ip) {
        IpAddr::V4(ip) => !NOT_INTERNET_V4.iter().any(|block| contains_v4(*block, ip)),
        IpAddr::V6(ip) => {
            contains_v6(INTERNET_V6, ip)
                && !NOT_INTERNET_V6.iter().any(|block| contains_v6(*block, ip))
        }
    }
}

/// Where an address is, seen from this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whereabouts {
    /// On the internet, and in no network this computer is part of.
    Outside,
    /// In a network this computer is part of, or not on the internet at all.
    Home,
    /// One of the two. The networks this computer is part of cannot be read.
    Unknown,
}

/// Where `ip` is, seen from this computer.
#[must_use]
pub fn whereabouts(ip: IpAddr) -> Whereabouts {
    whereabouts_among(ip, own_networks)
}

fn whereabouts_among(
    ip: IpAddr,
    own_networks: impl FnOnce() -> io::Result<Vec<(IpAddr, u8)>>,
) -> Whereabouts {
    if !is_internet(ip) {
        return Whereabouts::Home;
    }
    match own_networks() {
        Ok(own) if is_in_own_network(ip, &own) => Whereabouts::Home,
        Ok(_) => Whereabouts::Outside,
        Err(error) => {
            warn!(%error, "Local networks could not be read");
            Whereabouts::Unknown
        }
    }
}

/// This computer's addresses, each with the length of its network prefix.
fn own_networks() -> io::Result<Vec<(IpAddr, u8)>> {
    let interfaces = if_addrs::get_if_addrs()?;
    Ok(interfaces
        .iter()
        .map(|interface| match &interface.addr {
            if_addrs::IfAddr::V4(own) => (IpAddr::V4(own.ip), own.prefixlen),
            if_addrs::IfAddr::V6(own) => (IpAddr::V6(own.ip), own.prefixlen),
        })
        .collect())
}

/// Whether a connection to `ip` stays on this computer. True when its own
/// addresses cannot be read, since the answer guards Hypercolor's own API.
#[must_use]
pub fn is_this_computer(ip: IpAddr) -> bool {
    let ip = unwrap_v4(ip);
    // The unspecified address connects to loopback.
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    match if_addrs::get_if_addrs() {
        Ok(interfaces) => interfaces
            .iter()
            .any(|interface| unwrap_v4(interface.ip()) == ip),
        Err(error) => {
            warn!(%error, "This computer's addresses could not be read; treating one as its own");
            true
        }
    }
}

fn is_in_own_network(ip: IpAddr, own: &[(IpAddr, u8)]) -> bool {
    let ip = unwrap_v4(ip);
    own.iter().any(|(own_ip, prefix)| match (ip, own_ip) {
        // A zero-length mask describes a tunnel, not a network.
        (IpAddr::V4(ip), IpAddr::V4(own_ip)) => *prefix > 0 && contains_v4((*own_ip, *prefix), ip),
        (IpAddr::V6(ip), IpAddr::V6(own_ip)) => {
            is_internet(IpAddr::V6(*own_ip))
                && *prefix > 0
                && contains_v6((*own_ip, (*prefix).min(HOME_PREFIX_V6)), ip)
        }
        _ => false,
    })
}

/// The IPv4 address a mapped or NAT64 address delivers to, else `ip`.
fn unwrap_v4(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else {
        return ip;
    };
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return IpAddr::V4(mapped);
    }
    if contains_v6(NAT64, v6) {
        let [.., a, b, c, d] = v6.octets();
        return IpAddr::V4(Ipv4Addr::new(a, b, c, d));
    }
    ip
}

fn contains_v4((network, prefix): (Ipv4Addr, u8), ip: Ipv4Addr) -> bool {
    let mask = u32::MAX
        .checked_shl(32 - u32::from(prefix.min(32)))
        .unwrap_or(0);
    network.to_bits() & mask == ip.to_bits() & mask
}

fn contains_v6((network, prefix): (Ipv6Addr, u8), ip: Ipv6Addr) -> bool {
    let mask = u128::MAX
        .checked_shl(128 - u32::from(prefix.min(128)))
        .unwrap_or(0);
    network.to_bits() & mask == ip.to_bits() & mask
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("test address should parse")
    }

    #[test]
    fn sites_are_on_the_internet() {
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.215.14",
            "172.15.255.255",
            "172.32.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "223.255.255.255",
            "2606:4700:4700::1111",
            "2a00:1450:4001:81b::200e",
            "::ffff:1.1.1.1",
            "64:ff9b::101:101",
        ] {
            assert!(is_internet(ip(address)), "{address}");
        }
    }

    #[test]
    fn home_and_reserved_addresses_are_not_on_the_internet() {
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.8.9.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "224.0.0.251",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:192.168.1.1",
            "::ffff:127.0.0.1",
            "64:ff9b::c0a8:101",
            "64:ff9b:1::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::fb",
            "2001::1",
            "2001:db8::1",
            "2002:c0a8:101::1",
            "3fff::1",
            "4000::1",
        ] {
            assert!(!is_internet(ip(address)), "{address}");
        }
    }

    #[test]
    fn devices_at_home_are_home_even_with_public_addresses() {
        let own = [
            (ip("192.168.1.20"), 24),
            (ip("fe80::20"), 64),
            (ip("2a02:8070:1234:5600::20"), 64),
            (ip("81.2.69.140"), 28),
        ];
        for address in [
            "2a02:8070:1234:5600::99",
            "2a02:8070:1234:56ff::1",
            "81.2.69.129",
            "::ffff:81.2.69.129",
        ] {
            assert!(is_in_own_network(ip(address), &own), "{address}");
        }
        for address in ["2a02:8070:1235::1", "81.2.69.160", "2606:4700:4700::1111"] {
            assert!(!is_in_own_network(ip(address), &own), "{address}");
        }
    }

    #[test]
    fn a_tunnel_without_a_network_claims_no_address() {
        let own = [(ip("10.8.0.2"), 0), (ip("2a02:8070::1"), 0)];
        assert!(!is_in_own_network(ip("1.1.1.1"), &own));
        assert!(!is_in_own_network(ip("2606:4700:4700::1111"), &own));
    }

    #[test]
    fn this_computer_answers_on_every_address_it_has() {
        for address in [
            "127.0.0.1",
            "127.8.9.1",
            "0.0.0.0",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
        ] {
            assert!(is_this_computer(ip(address)), "{address}");
        }
        for interface in if_addrs::get_if_addrs().expect("interfaces should be readable") {
            assert!(is_this_computer(interface.ip()), "{}", interface.ip());
        }
        for address in ["1.1.1.1", "192.0.2.7", "2001:db8::7"] {
            assert!(!is_this_computer(ip(address)), "{address}");
        }
    }

    #[test]
    fn loopback_is_always_at_home() {
        assert_eq!(whereabouts(ip("127.0.0.1")), Whereabouts::Home);
        assert_eq!(whereabouts(ip("::1")), Whereabouts::Home);
    }

    /// A public address can belong to a device at home, so nobody can tell
    /// without the networks this computer is part of.
    #[test]
    fn a_public_address_is_unknown_without_the_local_networks() {
        let readable = || Ok(vec![(ip("81.2.69.140"), 28)]);
        let unreadable = || Err(io::Error::other("no networks"));
        for (address, with_them, without_them) in [
            ("81.2.69.129", Whereabouts::Home, Whereabouts::Unknown),
            ("93.184.215.14", Whereabouts::Outside, Whereabouts::Unknown),
            ("192.168.1.1", Whereabouts::Home, Whereabouts::Home),
        ] {
            let address = ip(address);
            assert_eq!(whereabouts_among(address, readable), with_them, "{address}");
            assert_eq!(
                whereabouts_among(address, unreadable),
                without_them,
                "{address}"
            );
        }
    }
}
