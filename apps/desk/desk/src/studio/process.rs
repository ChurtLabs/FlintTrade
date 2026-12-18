//! Studio's process: starting it, telling when it exits, stopping it, and
//! the liveness probe.
//!
//! The desk only ever stops the process it started itself. On Linux and
//! macOS Studio is started as the leader of a new process group, so Stop
//! reaches the helpers it starts too; the group is signalled only while
//! the desk's own process has not yet been seen to exit, so a number the
//! system has handed to another program is never signalled. On Windows only
//! the desk's own process is stopped.

use std::fs::{File, OpenOptions};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use flinttrade_studio::api::Liveness;
use flinttrade_studio::client::{Client, read};
use flinttrade_studio::launch::{LaunchCommand, StudioAddress};
use flinttrade_studio::watchdog::Probe;

use crate::engine::http::{self, Failure, Limits};

/// How long Studio has to stop after being asked before it is ended.
pub const STOP_GRACE: Duration = Duration::from_secs(5);

/// The liveness probe's limits: quick, since the watchdog probes often.
const PROBE_LIMITS: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(5),
    body: 64 << 10,
};

/// Opens a log for appending, making its folder.
pub fn open_log(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// The process the desk started.
#[derive(Debug)]
pub struct StudioChild {
    child: Child,
    exited: bool,
}

impl StudioChild {
    /// Starts `command` with its output appended to `log`. Its standard
    /// input is closed.
    pub fn spawn(command: &LaunchCommand, log: &Path) -> std::io::Result<Self> {
        let out = open_log(log)?;
        let err = out.try_clone()?;
        let mut cmd = Command::new(&command.program);
        cmd.args(&command.args)
            .envs(command.env.iter().map(|(k, v)| (*k, v.as_str())))
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        if let Some(home) = command.program.parent().and_then(Path::parent) {
            cmd.current_dir(home);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        Ok(Self {
            child: cmd.spawn()?,
            exited: false,
        })
    }

    /// Whether it has exited since the last look. Never blocks.
    pub fn exited(&mut self) -> bool {
        if !self.exited {
            self.exited = !matches!(self.child.try_wait(), Ok(None));
        }
        self.exited
    }

    /// Asks it to stop, waits up to `grace`, then ends it. Blocks; call it
    /// off the UI thread, or at quit.
    pub fn stop(mut self, grace: Duration) {
        if self.exited() {
            return;
        }
        self.signal("-TERM");
        let started = Instant::now();
        while started.elapsed() < grace {
            if self.exited() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.signal("-KILL");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Signals the desk's own process group (Unix), or ends the desk's own
    /// process (Windows). Only while it has not been seen to exit.
    fn signal(&mut self, which: &str) {
        if self.exited {
            return;
        }
        #[cfg(unix)]
        {
            let group = format!("-{}", self.child.id());
            let _ = Command::new("kill")
                .args([which, "--", &group])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(unix))]
        {
            let _ = which;
            let _ = self.child.kill();
        }
    }
}

/// Whether anything accepts a connection on Studio's address, before the
/// desk starts Studio there.
pub fn port_answers(address: StudioAddress) -> bool {
    let socket = SocketAddr::new(address.ip(), address.port());
    TcpStream::connect_timeout(&socket, Duration::from_millis(500)).is_ok()
}

/// What an answer to `GET /api/liveness` means.
pub fn probe_answer(answer: Result<(u16, &[u8]), Failure>) -> Probe {
    match answer {
        Err(Failure::NotRunning | Failure::TimedOut) => Probe::NoAnswer,
        // Something answered, but not in HTTP Studio speaks.
        Err(Failure::Broken(_) | Failure::TooLarge) => Probe::NotStudio,
        Ok((status, body)) => match status {
            200..=299 => match read::<Liveness>(status, body) {
                Ok(live) if live.is_live_studio() => Probe::Alive,
                _ => Probe::NotStudio,
            },
            // The pinned Studio has this route: a server without it is not
            // Studio.
            404 => Probe::NotStudio,
            _ => Probe::NoAnswer,
        },
    }
}

/// Probes Studio's liveness route. Blocks; call it off the UI thread.
pub fn probe(address: StudioAddress) -> Probe {
    let answer = http::send_studio(address, Client::new(address).liveness(), PROBE_LIMITS);
    match &answer {
        Ok(response) => probe_answer(Ok((response.status, response.body.as_slice()))),
        Err(failure) => probe_answer(Err(failure.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> &'static [u8] {
        match name {
            "liveness" => {
                include_bytes!("../../../../../crates/studio/tests/fixtures/liveness.json")
            }
            "liveness_other" => {
                include_bytes!("../../../../../crates/studio/tests/fixtures/liveness_other.json")
            }
            _ => b"",
        }
    }

    #[test]
    fn probes_tell_studio_from_another_program() {
        assert_eq!(probe_answer(Ok((200, fixture("liveness")))), Probe::Alive);
        assert_eq!(
            probe_answer(Ok((200, fixture("liveness_other")))),
            Probe::NotStudio
        );
        assert_eq!(probe_answer(Ok((200, b"<html>"))), Probe::NotStudio);
        assert_eq!(probe_answer(Ok((404, b"{}"))), Probe::NotStudio);
        assert_eq!(probe_answer(Ok((503, b"{}"))), Probe::NoAnswer);
        assert_eq!(probe_answer(Err(Failure::NotRunning)), Probe::NoAnswer);
        assert_eq!(probe_answer(Err(Failure::TimedOut)), Probe::NoAnswer);
        assert_eq!(
            probe_answer(Err(Failure::Broken("not HTTP/1"))),
            Probe::NotStudio
        );
    }

    #[test]
    fn a_closed_port_does_not_answer() {
        // Bind, read the port, then close it: nothing listens there now.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .expect("port");
        let address = StudioAddress::local(port).expect("address");
        assert!(!port_answers(address));
        assert_eq!(probe(address), Probe::NoAnswer);
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("bind");
        assert!(port_answers(address));
        drop(listener);
    }

    #[cfg(unix)]
    #[test]
    fn the_desks_own_process_is_stopped_and_seen_to_exit() {
        let dir =
            std::env::temp_dir().join(format!("flinttrade-studio-proc-{}", std::process::id()));
        let log = dir.join("studio.log");
        let command = LaunchCommand {
            program: "sh".into(),
            args: vec!["-c".to_owned(), "echo started; sleep 30".to_owned()],
            env: vec![("UNSLOTH_STUDIO_HOME", dir.to_string_lossy().into_owned())],
        };
        let mut child = StudioChild::spawn(&command, &log).expect("spawn");
        assert!(!child.exited());
        // Stopping before the shell has run its first command would kill it
        // before it writes, so wait for its line first.
        let spawned = Instant::now();
        while !std::fs::read_to_string(&log).is_ok_and(|text| text.contains("started")) {
            assert!(
                spawned.elapsed() < Duration::from_secs(10),
                "the shell never wrote its line"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let started = Instant::now();
        child.stop(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(5));
        let text = std::fs::read_to_string(&log).expect("log");
        assert!(text.contains("started"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
