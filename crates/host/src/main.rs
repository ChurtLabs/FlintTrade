//! `flinttrade-host`: serves port 5100 and runs Flask behind it. See the library docs.
#![allow(
    clippy::print_stdout,
    reason = "readiness is reported on standard output for the launcher"
)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use std::sync::Arc;

use flinttrade_host::child::{Backend, ChildSpec, exit_code};
use flinttrade_host::link::{FlaskLink, LinkSecret};
use flinttrade_host::prices::hub::SystemClock;
use flinttrade_host::prices::source::UpstoxConnector;
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::terminal::Terminal;
use flinttrade_host::{Host, bind_loopback};
use tokio::sync::watch;

/// Serve the React terminal on port 5100 and pass the rest to Flask.
#[derive(Debug, Parser)]
#[command(name = "flinttrade-host", version)]
struct Args {
    /// Loopback address to listen on.
    #[arg(long, default_value = "127.0.0.1:5100")]
    listen: SocketAddr,
    /// The terminal's build folder; without an index.html, Flask's API only is served.
    #[arg(long, env = "FLINTTRADE_FRONTEND_DIST")]
    dist: Option<PathBuf>,
    /// Seconds to wait for the backend's first answer.
    #[arg(long, default_value_t = 300)]
    ready_timeout: u64,
    /// Seconds the backend gets to stop before it is ended.
    #[arg(long, default_value_t = 30)]
    stop_grace: u64,
    /// The backend command, after `--`.
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("flinttrade-host: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(args)) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("flinttrade-host: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<u8> {
    let listener = bind_loopback(args.listen).await?;
    let public_port = listener.local_addr()?.port();
    let terminal = args.dist.as_deref().and_then(Terminal::open);
    let secret = LinkSecret::generate()?;
    let mut backend = Backend::spawn(&ChildSpec {
        command: args.command,
        public_port,
        link_secret: Some(secret.clone()),
    })?;

    tokio::select! {
        ready = backend.wait_ready(Duration::from_secs(args.ready_timeout)) => {
            if let Some(status) = ready? {
                return Ok(exit_code(status));
            }
        }
        () = stop_requested() => {
            let status = backend.stop(Duration::from_secs(args.stop_grace)).await?;
            return Ok(exit_code(status));
        }
    }

    let (shutdown, receiver) = watch::channel(false);
    let prices = PriceService::new(
        Arc::new(FlaskLink::new(backend.addr(), secret)),
        Arc::new(UpstoxConnector::default()),
        Arc::new(SystemClock),
        ServiceConfig::default(),
    );
    let host = Host::new(terminal, backend.addr()).with_prices(prices);
    let server = tokio::spawn(host.serve(listener, receiver));
    println!("FLINTTRADE_HOST_READY listen={}", args.listen);

    let status = tokio::select! {
        status = backend.wait() => status?,
        () = stop_requested() => {
            // Stop taking new connections first, so Flask's drain has an end.
            let _ = shutdown.send(true);
            backend.stop(Duration::from_secs(args.stop_grace)).await?
        }
    };
    let _ = shutdown.send(true);
    let _ = server.await;
    Ok(exit_code(status))
}

/// Resolves on Ctrl+C, or on SIGTERM where there is one.
async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
