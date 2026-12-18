//! Starting Studio, on this computer only.
//!
//! [`StudioAddress`] can hold only a loopback address, so the launch command
//! can never bind Studio to a network: no wildcard address, no LAN address,
//! and `--no-cloudflare` on every launch so no public tunnel is opened
//! either. Studio serves its own interface at the same address, which the
//! desk opens in the user's browser.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use crate::install::System;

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

/// What the Windows launcher runs with the environment's Python: Unsloth's
/// command line, without the current folder on `sys.path`. The same text as
/// the pinned installer's `unsloth.cmd` and Unsloth's desktop app.
pub const UNSLOTH_CLI_TRAMPOLINE: &str = "import sys, os; \
sys.path[:1] = [x for x in sys.path[:1] if getattr(sys.flags, 'safe_path', False) or x not in ('', os.getcwd())]; \
sys.argv[0] = 'unsloth'; from unsloth_cli import app; sys.exit(app())";

/// The command that starts Studio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    /// Studio's own `unsloth` in its home, or on Windows its environment's
    /// Python.
    pub program: PathBuf,
    /// The arguments.
    pub args: Vec<String>,
    /// Variables added to the environment it inherits.
    pub env: Vec<(&'static str, String)>,
    /// The folder it runs in: Studio's home.
    pub cwd: PathBuf,
}

/// Unsloth's command line in `home` with `args`: `bin/unsloth` on Linux and
/// macOS, the environment's Python with [`UNSLOTH_CLI_TRAMPOLINE`] on
/// Windows.
#[must_use]
pub fn unsloth_command(home: &Path, system: System, args: &[&str]) -> LaunchCommand {
    let (program, mut all) = match system {
        System::Linux | System::MacOs => (home.join("bin").join("unsloth"), Vec::new()),
        System::Windows => (
            windows_python(home),
            vec![
                "-X".to_owned(),
                "utf8".to_owned(),
                "-c".to_owned(),
                UNSLOTH_CLI_TRAMPOLINE.to_owned(),
            ],
        ),
    };
    all.extend(args.iter().map(|a| (*a).to_owned()));
    LaunchCommand {
        program,
        args: all,
        env: vec![("UNSLOTH_STUDIO_HOME", home.to_string_lossy().into_owned())],
        cwd: home.to_path_buf(),
    }
}

fn windows_python(home: &Path) -> PathBuf {
    home.join("unsloth_studio")
        .join("Scripts")
        .join("python.exe")
}

/// The command that starts the Studio installed in `home` at `address`,
/// serving its interface and API, logging quietly, with no public tunnel.
#[must_use]
pub fn launch_command(home: &Path, address: StudioAddress, system: System) -> LaunchCommand {
    let host = address.host();
    let port = address.port().to_string();
    unsloth_command(
        home,
        system,
        &[
            "studio",
            "--host",
            &host,
            "--port",
            &port,
            "--silent",
            "--no-cloudflare",
        ],
    )
}

/// Whether the installer finished in `home`: its launcher is there, and on
/// Windows the environment's Python too. `exists` says whether a file is
/// there; the desk passes `Path::is_file`.
#[must_use]
pub fn install_finished(home: &Path, system: System, exists: impl Fn(&Path) -> bool) -> bool {
    match system {
        System::Linux | System::MacOs => exists(&home.join("bin").join("unsloth")),
        System::Windows => {
            let bin = home.join("bin");
            exists(&windows_python(home))
                && (exists(&bin.join("unsloth.exe")) || exists(&bin.join("unsloth.cmd")))
        }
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

    const SERVE: [&str; 7] = [
        "studio",
        "--host",
        "127.0.0.1",
        "--port",
        "5120",
        "--silent",
        "--no-cloudflare",
    ];

    #[test]
    fn the_launch_binds_loopback_without_a_tunnel() {
        let home = Path::new("/w/studio/home");
        for system in [System::Linux, System::MacOs, System::Windows] {
            let command = launch_command(home, StudioAddress::default(), system);
            assert!(
                command.args.ends_with(&SERVE.map(str::to_owned)),
                "{system:?}"
            );
            assert!(
                !command
                    .args
                    .iter()
                    .any(|a| a == "--secure" || a == "--cloudflare" || a == "0.0.0.0")
            );
            assert_eq!(
                command.env,
                [("UNSLOTH_STUDIO_HOME", "/w/studio/home".to_owned())]
            );
            assert_eq!(command.cwd, home);
        }
        let unix = launch_command(home, StudioAddress::default(), System::Linux);
        assert_eq!(unix.program, Path::new("/w/studio/home/bin/unsloth"));
        assert_eq!(unix.args, SERVE);
        assert_eq!(StudioAddress::default().base_url(), "http://127.0.0.1:5120");
    }

    #[test]
    fn on_windows_the_environments_python_runs_unsloths_command_line() {
        let home = Path::new("/w/studio/home");
        let command = launch_command(home, StudioAddress::default(), System::Windows);
        assert_eq!(
            command.program,
            Path::new("/w/studio/home/unsloth_studio/Scripts/python.exe")
        );
        assert_eq!(
            command.args[..4],
            ["-X", "utf8", "-c", UNSLOTH_CLI_TRAMPOLINE]
        );
        assert_eq!(command.args[4..], SERVE);
        // Word for word the pinned install.ps1's $UnslothCliTrampoline.
        assert_eq!(
            UNSLOTH_CLI_TRAMPOLINE,
            "import sys, os; sys.path[:1] = [x for x in sys.path[:1] if \
             getattr(sys.flags, 'safe_path', False) or x not in ('', os.getcwd())]; \
             sys.argv[0] = 'unsloth'; from unsloth_cli import app; sys.exit(app())"
        );
        assert!(!UNSLOTH_CLI_TRAMPOLINE.contains('"'));
    }

    #[test]
    fn an_install_is_finished_when_its_launcher_is_there() {
        let home = Path::new("/h");
        let has = |files: &'static [&'static str]| {
            move |p: &Path| files.iter().any(|f| p == Path::new(f))
        };
        assert!(install_finished(
            home,
            System::Linux,
            has(&["/h/bin/unsloth"])
        ));
        assert!(!install_finished(home, System::Linux, has(&[])));
        assert!(!install_finished(
            home,
            System::Windows,
            has(&["/h/bin/unsloth"])
        ));
        let python = "/h/unsloth_studio/Scripts/python.exe";
        assert!(install_finished(
            home,
            System::Windows,
            has(&["/h/unsloth_studio/Scripts/python.exe", "/h/bin/unsloth.exe"])
        ));
        assert!(install_finished(
            home,
            System::Windows,
            has(&["/h/unsloth_studio/Scripts/python.exe", "/h/bin/unsloth.cmd"])
        ));
        assert!(!install_finished(home, System::Windows, |p: &Path| p == Path::new(python)));
    }
}
