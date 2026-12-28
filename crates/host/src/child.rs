//! Running the Flask backend as a child on a private loopback port.
//!
//! Flask keeps the workspace lock it takes today: the host starts it, waits
//! until it answers, passes signals on and ends when it ends. A second host
//! for the same workspace therefore stops where a second Flask would.

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use http_body_util::Empty;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use tokio::process::{Child, Command};

use crate::link::{LINK_ENV, LinkSecret};

/// Tells Python that the host works on the Practice account too, so it takes
/// the account's lock around each change.
pub const SHARED_ENV: &str = "FLINTTRADE_PRACTICE_SHARED";

/// How the child is started.
#[derive(Debug, Clone)]
pub struct ChildSpec {
    /// The program and its arguments, like `python -m flinttrade_core.app`.
    pub command: Vec<String>,
    /// The port the host listens on, for the child's own absolute URLs.
    pub public_port: u16,
    /// The private link's secret, given to the child in its environment
    /// (always the host's own, whatever the caller's environment held).
    pub link_secret: Option<LinkSecret>,
    /// Whether the host trades the same Practice account ([`SHARED_ENV`]).
    pub shares_practice: bool,
}

/// The running child.
pub struct Backend {
    child: Child,
    addr: SocketAddr,
}

/// Picks a free loopback port for the child.
pub fn free_port() -> Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("no free loopback port")?;
    Ok(listener.local_addr()?.port())
}

impl Backend {
    /// Starts the child on a free port with the settings it needs behind
    /// the host. Settings the caller already set are left alone.
    pub fn spawn(spec: &ChildSpec) -> Result<Self> {
        let (program, args) = spec
            .command
            .split_first()
            .ok_or_else(|| anyhow!("no backend command given"))?;
        let port = free_port()?;
        let public = format!("http://127.0.0.1:{}", spec.public_port);
        let mut command = Command::new(program);
        command
            .args(args)
            .env("FLINTTRADE_BACKEND_HOST", "127.0.0.1")
            .env("FLINTTRADE_BACKEND_PORT", port.to_string())
            .env_remove(LINK_ENV)
            .env_remove(SHARED_ENV)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(secret) = &spec.link_secret {
            command.env(LINK_ENV, secret.expose());
        }
        if spec.shares_practice {
            command.env(SHARED_ENV, "true");
        }
        // Flask builds these from its own port; behind the host they must
        // name the port the browser and brokers can reach.
        if std::env::var_os("FLINTTRADE_NATIVE_POSTBACK_BASE_URL").is_none() {
            command.env("FLINTTRADE_NATIVE_POSTBACK_BASE_URL", &public);
        }
        if std::env::var_os("FLINTTRADE_OAUTH_REDIRECT_URI").is_none() {
            command.env(
                "FLINTTRADE_OAUTH_REDIRECT_URI",
                format!("{public}/api/v1/native/oauth/callback"),
            );
        }
        let child = command
            .spawn()
            .with_context(|| format!("could not start {program}"))?;
        Ok(Self {
            child,
            addr: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        })
    }

    /// Where the child listens.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Waits until `GET /api/v1/ping` answers 200, or the child ends, or
    /// `limit` passes. Returns the exit status if the child ended first.
    pub async fn wait_ready(&mut self, limit: Duration) -> Result<Option<ExitStatus>> {
        let client: Client<_, Empty<bytes::Bytes>> =
            Client::builder(TokioExecutor::new()).build_http();
        let uri: http::Uri = format!("http://{}/api/v1/ping", self.addr).parse()?;
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(Some(status));
            }
            let request = http::Request::get(uri.clone())
                .header(http::header::HOST, self.addr.to_string())
                .body(Empty::new())?;
            if let Ok(Ok(response)) =
                tokio::time::timeout(Duration::from_secs(2), client.request(request)).await
                && response.status() == http::StatusCode::OK
            {
                return Ok(None);
            }
            if started.elapsed() > limit {
                return Err(anyhow!(
                    "the backend did not answer within {} seconds",
                    limit.as_secs()
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// Waits for the child to end.
    pub async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.child.wait().await
    }

    /// Asks the child to stop as Ctrl+C or `kill` would, then waits up to
    /// `grace` before ending it.
    pub async fn stop(&mut self, grace: Duration) -> std::io::Result<ExitStatus> {
        if let Some(status) = self.child.try_wait()? {
            return Ok(status);
        }
        self.terminate();
        match tokio::time::timeout(grace, self.child.wait()).await {
            Ok(status) => status,
            Err(_) => {
                self.child.start_kill()?;
                self.child.wait().await
            }
        }
    }

    #[cfg(unix)]
    fn terminate(&mut self) {
        let pid = self
            .child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw);
        match pid {
            Some(pid) => {
                if rustix::process::kill_process(pid, rustix::process::Signal::TERM).is_err() {
                    let _ = self.child.start_kill();
                }
            }
            None => {
                let _ = self.child.start_kill();
            }
        }
    }

    #[cfg(not(unix))]
    fn terminate(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// The host's exit code for a child's exit status.
pub fn exit_code(status: ExitStatus) -> u8 {
    if let Some(code) = status.code() {
        return u8::try_from(code).unwrap_or(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return u8::try_from(128 + signal).unwrap_or(1);
        }
    }
    1
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The child gets the host's own secret, never one the caller's
    /// environment held, and none when the host gives none.
    #[tokio::test]
    async fn the_child_gets_the_hosts_link_secret_only() {
        let secret = LinkSecret::generate().expect("secret");
        let check = |expected: &str| ChildSpec {
            command: vec![
                "sh".to_owned(),
                "-c".to_owned(),
                format!("test \"${{{LINK_ENV}:-none}}\" = \"{expected}\""),
            ],
            public_port: 5100,
            link_secret: None,
            shares_practice: false,
        };
        let mut given = check(secret.expose());
        given.link_secret = Some(secret.clone());
        let status = Backend::spawn(&given)
            .expect("spawn")
            .wait()
            .await
            .expect("wait");
        assert!(status.success());
        let status = Backend::spawn(&check("none"))
            .expect("spawn")
            .wait()
            .await
            .expect("wait");
        assert!(status.success());
    }

    /// Python takes the Practice account's lock only when the host trades the
    /// account too.
    #[tokio::test]
    async fn the_child_is_told_when_the_practice_account_is_shared() {
        for (shares_practice, expected) in [(true, "true"), (false, "none")] {
            let status = Backend::spawn(&ChildSpec {
                command: vec![
                    "sh".to_owned(),
                    "-c".to_owned(),
                    format!("test \"${{{SHARED_ENV}:-none}}\" = \"{expected}\""),
                ],
                public_port: 5100,
                link_secret: None,
                shares_practice,
            })
            .expect("spawn")
            .wait()
            .await
            .expect("wait");
            assert!(status.success(), "{expected}");
        }
    }
}
