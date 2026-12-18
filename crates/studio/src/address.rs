//! Where Studio is: the address the user types, checked.
//!
//! The user installs and runs Unsloth Studio with its own installer, on
//! this computer or on another machine, and gives FlintTrade its address.
//! [`StudioAddress::parse`] reads that address and refuses any FlintTrade
//! will not send a key to:
//!
//! - Only `http://` and `https://`, with a host and an optional port. A
//!   user name or password, a path other than `/`, a query or a fragment is
//!   refused, so the address is only ever where Studio is.
//! - `https://` may name any host. The key then travels encrypted, to a
//!   server whose certificate the computer trusts.
//! - Plain `http://` sends the key unencrypted, so it is taken only for
//!   this computer (`localhost`, `127.0.0.0/8`, `::1`) and private networks:
//!   `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, IPv6 unique local
//!   addresses (`fc00::/7`) and Tailscale's `100.64.0.0/10`. It must be
//!   written as an IP address (or `localhost`), never a name: a name could
//!   resolve anywhere.
//!
//! A Studio on another machine is started there with its own `--host`
//! option on a private network such as Tailscale; FlintTrade never starts
//! it.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Studio's own default port when it is started without `--port`.
pub const DEFAULT_PORT: u16 = 8888;

/// The address the desk suggests: Studio on this computer, on its default
/// port.
pub const SUGGESTED: &str = "http://127.0.0.1:8888";

/// `http` or `https`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scheme {
    /// Unencrypted: this computer and private networks only.
    Http,
    /// Encrypted: any host.
    Https,
}

impl Scheme {
    /// `http` or `https`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    /// The port when the address names none.
    #[must_use]
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

/// The host part of an address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Host {
    /// An IP address.
    Ip(IpAddr),
    /// A host name, in lower case. Plain `http` takes only `localhost`.
    Name(String),
}

impl Host {
    /// Whether this is `localhost`, which is never looked up: it is
    /// `127.0.0.1`.
    #[must_use]
    pub fn is_localhost(&self) -> bool {
        matches!(self, Self::Name(name) if name == "localhost")
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(IpAddr::V4(v4)) => write!(f, "{v4}"),
            Self::Ip(IpAddr::V6(v6)) => write!(f, "[{v6}]"),
            Self::Name(name) => f.write_str(name),
        }
    }
}

/// Why an address was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRefused {
    /// Nothing was typed.
    Empty,
    /// Not written as `scheme://host:port`.
    NotAnAddress,
    /// A scheme other than `http` or `https`.
    Scheme,
    /// A user name or password in the address.
    UserInfo,
    /// A path other than `/`.
    Path,
    /// A query (`?`).
    Query,
    /// A fragment (`#`).
    Fragment,
    /// A host that is not an IP address or a well-formed name.
    Host,
    /// A port that is not a number from 1 to 65535.
    Port,
    /// An address no server listens on: `0.0.0.0`, `::`, a multicast or the
    /// broadcast address.
    Unusable,
    /// Plain `http` with a host name other than `localhost`.
    HttpName,
    /// Plain `http` to an address outside this computer and the private
    /// ranges.
    HttpPublic,
}

/// Studio's address: a scheme, a host and a port, checked as the module
/// says.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StudioAddress {
    scheme: Scheme,
    host: Host,
    port: u16,
}

impl StudioAddress {
    /// Reads an address the user typed, such as `http://127.0.0.1:8888`,
    /// `http://100.101.102.103:8888` or `https://studio.example.net`. Space
    /// around it is ignored, and so is one `/` at the end. Without a port,
    /// `http` means 80 and `https` 443.
    ///
    /// # Errors
    ///
    /// [`AddressRefused`] with the first reason the address is not used.
    pub fn parse(text: &str) -> Result<Self, AddressRefused> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AddressRefused::Empty);
        }
        let (scheme, rest) = text.split_once("://").ok_or(AddressRefused::NotAnAddress)?;
        let scheme = if scheme.eq_ignore_ascii_case("http") {
            Scheme::Http
        } else if scheme.eq_ignore_ascii_case("https") {
            Scheme::Https
        } else {
            return Err(AddressRefused::Scheme);
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        if authority.contains('@') {
            return Err(AddressRefused::UserInfo);
        }
        if let Some(hash) = tail.find('#')
            && !tail[..hash].contains('?')
        {
            check_path(&tail[..hash])?;
            return Err(AddressRefused::Fragment);
        }
        if let Some(question) = tail.find('?') {
            check_path(&tail[..question])?;
            return Err(AddressRefused::Query);
        }
        check_path(tail)?;
        if authority.is_empty() {
            return Err(AddressRefused::Host);
        }
        if authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        {
            return Err(AddressRefused::NotAnAddress);
        }
        let (host, port) = split_host_port(authority)?;
        let port = match port {
            None => scheme.default_port(),
            Some(text) => parse_port(text)?,
        };
        let host = parse_host(host)?;
        if let Host::Ip(ip) = host
            && unusable(ip)
        {
            return Err(AddressRefused::Unusable);
        }
        if scheme == Scheme::Http {
            match &host {
                Host::Ip(ip) if http_allowed(*ip) => {}
                Host::Ip(_) => return Err(AddressRefused::HttpPublic),
                Host::Name(_) if host.is_localhost() => {}
                Host::Name(_) => return Err(AddressRefused::HttpName),
            }
        }
        Ok(Self { scheme, host, port })
    }

    /// The scheme.
    #[must_use]
    pub const fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// The host.
    #[must_use]
    pub const fn host(&self) -> &Host {
        &self.host
    }

    /// The port.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Whether the key travels encrypted.
    #[must_use]
    pub const fn is_https(&self) -> bool {
        matches!(self.scheme, Scheme::Https)
    }

    /// Whether this is this computer: `localhost` or a loopback address.
    #[must_use]
    pub fn is_this_computer(&self) -> bool {
        match self.host {
            Host::Ip(ip) => is_loopback(ip),
            Host::Name(_) => self.host.is_localhost(),
        }
    }

    /// `scheme://host:port`, port always written, an IPv6 host in brackets.
    /// Studio serves its own interface here and its API under it.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("{}://{}:{}", self.scheme.as_str(), self.host, self.port)
    }

    /// The `Host` header: `host:port`.
    #[must_use]
    pub fn host_header(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

impl fmt::Display for StudioAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.base_url())
    }
}

impl Default for StudioAddress {
    /// [`SUGGESTED`]: Studio on this computer, on its default port.
    fn default() -> Self {
        Self {
            scheme: Scheme::Http,
            host: Host::Ip(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            port: DEFAULT_PORT,
        }
    }
}

fn check_path(path: &str) -> Result<(), AddressRefused> {
    if path.is_empty() || path == "/" {
        Ok(())
    } else {
        Err(AddressRefused::Path)
    }
}

fn split_host_port(authority: &str) -> Result<(&str, Option<&str>), AddressRefused> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']').ok_or(AddressRefused::Host)?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':').ok_or(AddressRefused::Host)?),
        };
        // `[`, the host and `]`: [`parse_host`] reads it as IPv6 only.
        return Ok((&authority[..host.len() + 2], port));
    }
    match authority.split_once(':') {
        None => Ok((authority, None)),
        Some((host, port)) if !port.contains(':') => Ok((host, Some(port))),
        // An IPv6 address must be in brackets.
        Some(_) => Err(AddressRefused::Host),
    }
}

fn parse_port(text: &str) -> Result<u16, AddressRefused> {
    if text.is_empty() || text.len() > 5 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AddressRefused::Port);
    }
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err(AddressRefused::Port),
        Ok(port) => Ok(port),
    }
}

fn parse_host(text: &str) -> Result<Host, AddressRefused> {
    if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        let ip: Ipv6Addr = inner.parse().map_err(|_| AddressRefused::Host)?;
        return Ok(Host::Ip(IpAddr::V6(ip)));
    }
    if let Ok(v4) = text.parse::<Ipv4Addr>() {
        return Ok(Host::Ip(IpAddr::V4(v4)));
    }
    let name = text.to_ascii_lowercase();
    if name.len() > 253 || !name.split('.').all(label_ok) {
        return Err(AddressRefused::Host);
    }
    // A last label that starts with a digit reads as a number to some
    // resolvers (`127.1`, `0x7f.1`), so it could reach an address the
    // checks above never saw.
    let last = name.rsplit('.').next().unwrap_or_default();
    if !last.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(AddressRefused::Host);
    }
    Ok(Host::Name(name))
}

fn label_ok(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map_or_else(|| v6.is_loopback(), |v4| v4.is_loopback()),
    }
}

fn unusable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => unusable(IpAddr::V4(v4)),
            None => v6.is_unspecified() || v6.is_multicast(),
        },
    }
}

fn v4_allowed(v4: Ipv4Addr) -> bool {
    let [a, b, ..] = v4.octets();
    v4.is_loopback()
        || a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        // Tailscale's addresses: the shared address space 100.64.0.0/10.
        || (a == 100 && (64..=127).contains(&b))
}

/// Whether plain `http` may go to `ip`: this computer, or a private range.
#[must_use]
pub fn http_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_allowed(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4_allowed(v4),
            // ::1, and unique local addresses fc00::/7.
            None => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> StudioAddress {
        StudioAddress::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"))
    }

    fn refused(text: &str) -> AddressRefused {
        StudioAddress::parse(text).expect_err(text)
    }

    #[test]
    fn the_suggested_address_is_studios_default_on_this_computer() {
        let suggested = ok(SUGGESTED);
        assert_eq!(suggested, StudioAddress::default());
        assert_eq!(suggested.base_url(), "http://127.0.0.1:8888");
        assert!(suggested.is_this_computer());
        assert!(!suggested.is_https());
    }

    #[test]
    fn plain_http_is_taken_for_this_computer_and_private_ranges() {
        for (text, base) in [
            ("http://127.0.0.1:8888", "http://127.0.0.1:8888"),
            (" http://127.0.0.1:8888/ ", "http://127.0.0.1:8888"),
            ("HTTP://127.9.9.9:5120", "http://127.9.9.9:5120"),
            ("http://localhost:8888", "http://localhost:8888"),
            ("http://LocalHost:8888", "http://localhost:8888"),
            ("http://[::1]:8888", "http://[::1]:8888"),
            ("http://10.0.0.5:8888", "http://10.0.0.5:8888"),
            ("http://10.255.255.254:8888", "http://10.255.255.254:8888"),
            ("http://172.16.0.1:8888", "http://172.16.0.1:8888"),
            ("http://172.31.255.1:8888", "http://172.31.255.1:8888"),
            ("http://192.168.1.20:8888", "http://192.168.1.20:8888"),
            ("http://100.64.0.1:8888", "http://100.64.0.1:8888"),
            ("http://100.101.102.103:8888", "http://100.101.102.103:8888"),
            ("http://100.127.255.254:8888", "http://100.127.255.254:8888"),
            (
                "http://[fd7a:115c:a1e0::1]:8888",
                "http://[fd7a:115c:a1e0::1]:8888",
            ),
            ("http://[fc00::1]:8888", "http://[fc00::1]:8888"),
            (
                "http://[::ffff:192.168.1.2]:8888",
                "http://[::ffff:192.168.1.2]:8888",
            ),
            ("http://192.168.1.20", "http://192.168.1.20:80"),
        ] {
            assert_eq!(ok(text).base_url(), base, "{text}");
        }
        assert!(ok("http://localhost:8888").is_this_computer());
        assert!(ok("http://[::ffff:127.0.0.1]:1").is_this_computer());
        assert!(!ok("http://10.0.0.5:8888").is_this_computer());
    }

    #[test]
    fn plain_http_is_refused_outside_them() {
        for text in [
            "http://8.8.8.8:8888",
            "http://172.15.0.1:8888",
            "http://172.32.0.1:8888",
            "http://192.169.1.1:8888",
            "http://100.63.255.255:8888",
            "http://100.128.0.1:8888",
            "http://169.254.1.1:8888",
            "http://11.0.0.1:8888",
            "http://[2001:db8::1]:8888",
            "http://[fe80::1]:8888",
            "http://[::ffff:8.8.8.8]:8888",
        ] {
            assert_eq!(refused(text), AddressRefused::HttpPublic, "{text}");
        }
        for text in [
            "http://studio.example.net:8888",
            "http://pc2:8888",
            "http://pc2.tail1234.ts.net:8888",
            "http://localhost.example.net:8888",
        ] {
            assert_eq!(refused(text), AddressRefused::HttpName, "{text}");
        }
    }

    #[test]
    fn https_is_taken_for_any_host() {
        for (text, base) in [
            (
                "https://studio.example.net",
                "https://studio.example.net:443",
            ),
            (
                "https://Studio.Example.NET:8443/",
                "https://studio.example.net:8443",
            ),
            (
                "https://pc2.tail1234.ts.net",
                "https://pc2.tail1234.ts.net:443",
            ),
            ("https://8.8.8.8:8888", "https://8.8.8.8:8888"),
            ("https://[2001:db8::1]:8888", "https://[2001:db8::1]:8888"),
            ("https://127.0.0.1:8888", "https://127.0.0.1:8888"),
            ("https://pc2", "https://pc2:443"),
        ] {
            let address = ok(text);
            assert_eq!(address.base_url(), base, "{text}");
            assert!(address.is_https());
        }
        assert_eq!(
            ok("https://studio.example.net:8443").host_header(),
            "studio.example.net:8443"
        );
        assert_eq!(
            ok("https://[2001:db8::1]:8888").host_header(),
            "[2001:db8::1]:8888"
        );
    }

    #[test]
    fn anything_but_where_studio_is_is_refused() {
        for (text, why) in [
            ("", AddressRefused::Empty),
            ("   ", AddressRefused::Empty),
            ("127.0.0.1:8888", AddressRefused::NotAnAddress),
            ("localhost", AddressRefused::NotAnAddress),
            ("ftp://127.0.0.1:8888", AddressRefused::Scheme),
            ("ws://127.0.0.1:8888", AddressRefused::Scheme),
            ("file:///etc/passwd", AddressRefused::Scheme),
            ("http://user@127.0.0.1:8888", AddressRefused::UserInfo),
            (
                "https://user:pass@studio.example.net",
                AddressRefused::UserInfo,
            ),
            ("http://127.0.0.1:8888/api", AddressRefused::Path),
            ("http://127.0.0.1:8888//", AddressRefused::Path),
            ("http://127.0.0.1:8888/?", AddressRefused::Query),
            ("http://127.0.0.1:8888?key=x", AddressRefused::Query),
            ("http://127.0.0.1:8888#top", AddressRefused::Fragment),
            ("http://127.0.0.1:8888/#", AddressRefused::Fragment),
            ("http://127.0.0.1:8888/x#y", AddressRefused::Path),
            ("http://:8888", AddressRefused::Host),
            ("http://", AddressRefused::Host),
            ("http://127.0.0.1:", AddressRefused::Port),
            ("http://127.0.0.1:0", AddressRefused::Port),
            ("http://127.0.0.1:65536", AddressRefused::Port),
            ("http://127.0.0.1:+80", AddressRefused::Port),
            ("http://127.0.0.1:88a", AddressRefused::Port),
            ("http://::1:8888", AddressRefused::Host),
            ("http://[::1%eth0]:8888", AddressRefused::Host),
            ("http://[127.0.0.1]:8888", AddressRefused::Host),
            ("http://[::1]8888", AddressRefused::Host),
            ("https://-bad.example.net", AddressRefused::Host),
            ("https://bad_name.example.net", AddressRefused::Host),
            ("https://a..b", AddressRefused::Host),
            ("https://example.net.", AddressRefused::Host),
            ("https://127.1", AddressRefused::Host),
            ("https://0x7f.1", AddressRefused::Host),
            ("http://127.1:8888", AddressRefused::Host),
            ("http://0177.0.0.1:8888", AddressRefused::Host),
            ("http://127.0.0.1 :8888", AddressRefused::NotAnAddress),
            ("http://127.0.0.1\\@x:8888", AddressRefused::UserInfo),
            ("http://0.0.0.0:8888", AddressRefused::Unusable),
            ("https://0.0.0.0:8888", AddressRefused::Unusable),
            ("http://[::]:8888", AddressRefused::Unusable),
            ("https://224.0.0.1", AddressRefused::Unusable),
            ("https://255.255.255.255", AddressRefused::Unusable),
        ] {
            assert_eq!(StudioAddress::parse(text), Err(why), "{text:?}");
        }
    }

    #[test]
    fn the_private_ranges_are_exactly_these() {
        let allowed = |text: &str| http_allowed(text.parse().expect("ip"));
        assert!(allowed("127.0.0.1") && allowed("127.255.255.255"));
        assert!(allowed("10.0.0.0") && allowed("10.255.255.255"));
        assert!(allowed("172.16.0.0") && allowed("172.31.255.255"));
        assert!(!allowed("172.15.255.255") && !allowed("172.32.0.0"));
        assert!(allowed("192.168.0.0") && allowed("192.168.255.255"));
        assert!(!allowed("192.167.255.255") && !allowed("192.169.0.0"));
        assert!(allowed("100.64.0.0") && allowed("100.127.255.255"));
        assert!(!allowed("100.63.255.255") && !allowed("100.128.0.0"));
        assert!(allowed("::1") && allowed("fc00::") && allowed("fdff:ffff::1"));
        assert!(!allowed("fe00::1") && !allowed("fe80::1") && !allowed("2001:db8::1"));
        assert!(!allowed("0.0.0.0") && !allowed("1.1.1.1"));
    }
}
