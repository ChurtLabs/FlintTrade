//! Starting Studio, on this computer only.
//!
//! [`StudioAddress`] can hold only a loopback address, so the launch command
//! can never bind Studio to a network: no wildcard address, no LAN address,
//! and `--no-cloudflare` on every launch so no public tunnel is opened
//! either. Studio serves its own interface at the same address, which the
//! desk opens in the user's browser.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

/// The port FlintTrade gives Studio unless the user picks another. Studio's
/// own default (8888) is often taken by notebooks.
pub const DEFAULT_PORT: u16 = 5120;

/// Why an address was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRefused {
    /// Not a loopback address.
    NotLoopback,
    /// Port 0, which would let the system pick one nobody knows.
    NoPort,
}

/// Where Studio listens: always a loopback address and a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StudioAddress {
    ip: IpAddr,
    port: u16,
}

impl StudioAddress {
    /// `127.0.0.1` on `port`.
    ///
    /// # Errors
    ///
    /// [`AddressRefused::NoPort`] for port 0.
    pub const fn local(port: u16) -> Result<Self, AddressRefused> {
        Self::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
    }

    /// `ip` on `port`, when `ip` is a loopback address.
    ///
    /// # Errors
    ///
    /// [`AddressRefused`] for any other address or port 0.
    pub const fn new(ip: IpAddr, port: u16) -> Result<Self, AddressRefused> {
        if port == 0 {
            return Err(AddressRefused::NoPort);
        }
        let loopback = match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => v6.is_loopback(),
        };
        if loopback {
            Ok(Self { ip, port })
        } else {
            Err(AddressRefused::NotLoopback)
        }
    }

    /// The address's IP.
    #[must_use]
    pub const fn ip(self) -> IpAddr {
        self.ip
    }

    /// The address's port.
    #[must_use]
    pub const fn port(self) -> u16 {
        self.port
    }

    /// The host as Studio's `--host` takes it.
    #[must_use]
    pub fn host(self) -> String {
        self.ip.to_string()
    }

    /// `http://host:port`, with an IPv6 host in brackets. Studio serves its
    /// interface here and its API under it.
    #[must_use]
    pub fn base_url(self) -> String {
        match self.ip {
            IpAddr::V4(v4) => format!("http://{v4}:{}", self.port),
            IpAddr::V6(v6) => format!("http://[{v6}]:{}", self.port),
        }
    }
}

impl Default for StudioAddress {
    fn default() -> Self {
        Self {
            ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: DEFAULT_PORT,
        }
    }
}

/// The command that starts Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    /// Studio's own `unsloth` in its home.
    pub program: PathBuf,
    /// The arguments.
    pub args: Vec<String>,
    /// Variables added to the environment it inherits.
    pub env: Vec<(&'static str, String)>,
}

/// The command that starts the Studio installed in `home` at `address`,
/// serving its interface and API, logging quietly, with no public tunnel.
#[must_use]
pub fn launch_command(home: &Path, address: StudioAddress) -> LaunchCommand {
    LaunchCommand {
        program: home.join("bin").join("unsloth"),
        args: vec![
            "studio".to_owned(),
            "--host".to_owned(),
            address.host(),
            "--port".to_owned(),
            address.port().to_string(),
            "--silent".to_owned(),
            "--no-cloudflare".to_owned(),
        ],
        env: vec![("UNSLOTH_STUDIO_HOME", home.to_string_lossy().into_owned())],
    }
}

/// `::1` as a [`StudioAddress`] on `port`, for computers without IPv4
/// loopback.
///
/// # Errors
///
/// [`AddressRefused::NoPort`] for port 0.
pub const fn local_v6(port: u16) -> Result<StudioAddress, AddressRefused> {
    StudioAddress::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_addresses_are_taken() {
        for ip in [
            "0.0.0.0",
            "192.168.1.5",
            "10.0.0.1",
            "::",
            "fe80::1",
            "8.8.8.8",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert_eq!(
                StudioAddress::new(ip, 5120),
                Err(AddressRefused::NotLoopback),
                "{ip}"
            );
        }
        assert!(StudioAddress::new("127.0.0.2".parse().unwrap(), 5120).is_ok());
        assert_eq!(StudioAddress::local(0), Err(AddressRefused::NoPort));
        assert_eq!(local_v6(5120).unwrap().base_url(), "http://[::1]:5120");
    }

    #[test]
    fn the_launch_binds_loopback_without_a_tunnel() {
        let command = launch_command(Path::new("/w/studio/home"), StudioAddress::default());
        assert_eq!(command.program, Path::new("/w/studio/home/bin/unsloth"));
        assert_eq!(
            command.args,
            [
                "studio",
                "--host",
                "127.0.0.1",
                "--port",
                "5120",
                "--silent",
                "--no-cloudflare"
            ]
        );
        assert!(
            !command
                .args
                .iter()
                .any(|a| a == "--secure" || a == "--cloudflare")
        );
        assert_eq!(
            command.env,
            [("UNSLOTH_STUDIO_HOME", "/w/studio/home".to_owned())]
        );
        assert_eq!(StudioAddress::default().base_url(), "http://127.0.0.1:5120");
    }
}
