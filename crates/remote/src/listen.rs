//! Where the gateway may listen, and whom it answers.
//!
//! Nothing is reachable from another device by default: remote access is
//! off until the user turns it on, and the host itself listens on loopback
//! only. When it is on, the gateway listens only on the computer's own
//! Tailscale addresses, which Tailscale's WireGuard tunnel encrypts end to
//! end, and answers only peers that come from Tailscale's address ranges.
//! It never listens on an unspecified address (`0.0.0.0`, `::`), on
//! loopback, or on any other network, and it opens no public tunnel.
//!
//! Tailscale gives each device an IPv4 address in the shared address space
//! `100.64.0.0/10` and an IPv6 address in its own unique local prefix
//! `fd7a:115c:a1e0::/48`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// The gateway's default port: the host's 5100 is loopback only, so the
/// tailnet listener has a port of its own.
pub const DEFAULT_PORT: u16 = 5110;

/// Why an address was refused as a place to listen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenRefused {
    /// `0.0.0.0` or `::`: every network at once.
    Unspecified,
    /// Loopback: that is the host's own address, not a remote one.
    Loopback,
    /// Not one of Tailscale's addresses.
    NotTailscale,
    /// Port 0: the address must be one the user can type on a phone.
    NoPort,
}

impl ListenRefused {
    /// What to tell the user, in en-IN wording.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Unspecified => {
                "Remote access never listens on every network at once. Give this computer's Tailscale address."
            }
            Self::Loopback => {
                "That is this computer's own address. Give its Tailscale address for remote access."
            }
            Self::NotTailscale => {
                "Remote access listens only on a Tailscale address (100.64.0.0/10 or fd7a:115c:a1e0::/48)."
            }
            Self::NoPort => "Give a port for remote access, such as 5110.",
        }
    }
}

impl std::fmt::Display for ListenRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.words())
    }
}

impl std::error::Error for ListenRefused {}

/// Whether `ip` is one of Tailscale's addresses. An IPv4 address written as
/// IPv6 (`::ffff:100.64.0.1`) is read as the IPv4 address it holds.
#[must_use]
pub fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_tailscale_v4(v4),
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map_or_else(|| is_tailscale_v6(v6), is_tailscale_v4),
    }
}

fn is_tailscale_v4(ip: Ipv4Addr) -> bool {
    // 100.64.0.0/10: the first octet 100 and the top two bits of the second 01.
    let [a, b, _, _] = ip.octets();
    a == 100 && (b & 0b1100_0000) == 0b0100_0000
}

fn is_tailscale_v6(ip: Ipv6Addr) -> bool {
    // fd7a:115c:a1e0::/48.
    let [a, b, c, ..] = ip.segments();
    a == 0xfd7a && b == 0x115c && c == 0xa1e0
}

/// Checks one address the user asked the gateway to listen on.
///
/// # Errors
///
/// When it is unspecified, loopback, not a Tailscale address, or has no port.
pub fn check_listen(addr: SocketAddr) -> Result<SocketAddr, ListenRefused> {
    let ip = addr.ip();
    if ip.is_unspecified() {
        return Err(ListenRefused::Unspecified);
    }
    if ip.is_loopback() {
        return Err(ListenRefused::Loopback);
    }
    if !is_tailscale(ip) {
        return Err(ListenRefused::NotTailscale);
    }
    if addr.port() == 0 {
        return Err(ListenRefused::NoPort);
    }
    Ok(addr)
}

/// Remote access as the user set it: off, or on at these addresses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RemoteAccess {
    /// Off: nothing listens for other devices. The default.
    #[default]
    Off,
    /// On, at these checked Tailscale addresses.
    On(Vec<SocketAddr>),
}

impl RemoteAccess {
    /// Reads what the user gave: no addresses is off. Every address must
    /// pass [`check_listen`]; one bad address refuses the whole setting, so
    /// a typo never leaves the gateway half on.
    ///
    /// # Errors
    ///
    /// The first address refused, with why.
    pub fn from_addresses(addresses: &[SocketAddr]) -> Result<Self, (SocketAddr, ListenRefused)> {
        if addresses.is_empty() {
            return Ok(Self::Off);
        }
        let mut checked = Vec::with_capacity(addresses.len());
        for addr in addresses {
            let addr = check_listen(*addr).map_err(|why| (*addr, why))?;
            if !checked.contains(&addr) {
                checked.push(addr);
            }
        }
        Ok(Self::On(checked))
    }

    /// Where to listen: nothing when off.
    #[must_use]
    pub fn addresses(&self) -> &[SocketAddr] {
        match self {
            Self::Off => &[],
            Self::On(addresses) => addresses,
        }
    }
}

/// Which peers a running gateway answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRule {
    /// Only peers with a Tailscale address. The only rule the host uses.
    Tailscale,
    /// Loopback peers too; only the crate's own tests build a gateway so.
    #[cfg(test)]
    LoopbackForTests,
}

impl PeerRule {
    /// Whether a connection from `peer` is answered at all.
    #[must_use]
    pub fn admits(self, peer: IpAddr) -> bool {
        match self {
            Self::Tailscale => is_tailscale(peer),
            #[cfg(test)]
            Self::LoopbackForTests => is_tailscale(peer) || peer.is_loopback(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(text: &str) -> SocketAddr {
        text.parse().expect("address")
    }

    #[test]
    fn tailscale_ranges() {
        for ip in [
            "100.64.0.1",
            "100.100.100.100",
            "100.127.255.254",
            "fd7a:115c:a1e0::1",
            "fd7a:115c:a1e0:ab12:4843:cd96:6258:b240",
            "::ffff:100.64.0.1",
        ] {
            assert!(is_tailscale(ip.parse().expect("ip")), "{ip}");
        }
        for ip in [
            "100.63.255.255",
            "100.128.0.0",
            "10.0.0.1",
            "192.168.1.10",
            "172.16.0.1",
            "8.8.8.8",
            "127.0.0.1",
            "::1",
            "fd7a:115c:a1e1::1",
            "fc00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_tailscale(ip.parse().expect("ip")), "{ip}");
        }
    }

    #[test]
    fn listens_only_on_tailscale_addresses() {
        assert_eq!(
            check_listen(addr("100.101.102.103:5110")),
            Ok(addr("100.101.102.103:5110"))
        );
        assert_eq!(
            check_listen(addr("[fd7a:115c:a1e0::5]:5110")),
            Ok(addr("[fd7a:115c:a1e0::5]:5110"))
        );
        assert_eq!(
            check_listen(addr("0.0.0.0:5110")),
            Err(ListenRefused::Unspecified)
        );
        assert_eq!(
            check_listen(addr("[::]:5110")),
            Err(ListenRefused::Unspecified)
        );
        assert_eq!(
            check_listen(addr("127.0.0.1:5110")),
            Err(ListenRefused::Loopback)
        );
        assert_eq!(
            check_listen(addr("[::1]:5110")),
            Err(ListenRefused::Loopback)
        );
        assert_eq!(
            check_listen(addr("192.168.1.4:5110")),
            Err(ListenRefused::NotTailscale)
        );
        assert_eq!(
            check_listen(addr("203.0.113.9:5110")),
            Err(ListenRefused::NotTailscale)
        );
        assert_eq!(
            check_listen(addr("100.101.102.103:0")),
            Err(ListenRefused::NoPort)
        );
    }

    #[test]
    fn off_by_default_and_one_bad_address_refuses_all() {
        assert_eq!(RemoteAccess::default(), RemoteAccess::Off);
        assert!(RemoteAccess::default().addresses().is_empty());
        assert_eq!(RemoteAccess::from_addresses(&[]), Ok(RemoteAccess::Off));
        let on = RemoteAccess::from_addresses(&[addr("100.64.1.2:5110"), addr("100.64.1.2:5110")])
            .expect("on");
        assert_eq!(on.addresses(), &[addr("100.64.1.2:5110")]);
        assert_eq!(
            RemoteAccess::from_addresses(&[addr("100.64.1.2:5110"), addr("0.0.0.0:5110")]),
            Err((addr("0.0.0.0:5110"), ListenRefused::Unspecified))
        );
    }

    #[test]
    fn peers_must_come_from_tailscale() {
        assert!(PeerRule::Tailscale.admits("100.70.1.1".parse().expect("ip")));
        assert!(!PeerRule::Tailscale.admits("127.0.0.1".parse().expect("ip")));
        assert!(!PeerRule::Tailscale.admits("192.168.0.2".parse().expect("ip")));
    }
}
