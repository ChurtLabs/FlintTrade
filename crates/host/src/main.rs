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

use flinttrade_brokers::delta::DeltaAccount;
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::tradesmart::TradeSmartAccount;
use flinttrade_brokers::upstox::UpstoxAccount;
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_host::brokers;
use flinttrade_host::child::{Backend, ChildSpec, exit_code};
use flinttrade_host::daily_backup::DailyBackup;
use flinttrade_host::engine::{self, Wiring};
use flinttrade_host::history::{History, HistoryRoutes, UPSTOX_API};
use flinttrade_host::holidays::Holidays;
use flinttrade_host::link::{EngineLink, FlaskLink, LinkSecret};
use flinttrade_host::listed::{ListedBook, ListedRoutes};
use flinttrade_host::nse_days::{BSE_FILES, DailyRoutes};
use flinttrade_host::nse_lists::{NSE_ARCHIVES, NseLists};
use flinttrade_host::prices::hub::SystemClock;
use flinttrade_host::prices::source::UpstoxConnector;
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::recorder::{Recorder, RecorderConfig, RecorderRoutes};
use flinttrade_host::results::ResultsRoutes;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::terminal::Terminal;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_remote::{Gateway, GatewayConfig, PeerRule, RemoteAccess, RemoteDir};
use flinttrade_store::{Workspace, WorkspaceLease};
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
    /// Serve the order routes here, in Rust, instead of Flask's. On by
    /// default on Linux and macOS; on Windows, where Flask still holds the
    /// workspace, off. Live stays locked on them.
    #[arg(
        long,
        env = engine::SWITCH_ENV,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolishValueParser::new(),
        default_value_t = cfg!(unix)
    )]
    rust_order_routes: bool,
    /// Serve setup, sign-in, the PIN and sign-out here instead of Flask's.
    /// Off by default. Both sides share the account's files.
    #[arg(long, env = "FLINTTRADE_RUST_SIGN_IN", default_value_t = false)]
    rust_sign_in: bool,
    /// Seconds the backend gets to stop before it is ended.
    #[arg(long, default_value_t = 30)]
    stop_grace: u64,
    /// Turn remote access on at this Tailscale address (repeat or separate
    /// with commas). Off when not given: nothing listens for other devices.
    #[arg(long, env = "FLINTTRADE_REMOTE_LISTEN", value_delimiter = ',')]
    remote_listen: Vec<SocketAddr>,
    /// A name this computer has on the tailnet (MagicDNS) that devices may use.
    #[arg(long, env = "FLINTTRADE_REMOTE_NAME", value_delimiter = ',')]
    remote_name: Vec<String>,
    /// The remote-access folder; the workspace's `remote` folder by default.
    #[arg(long, env = "FLINTTRADE_REMOTE_DIR")]
    remote_dir: Option<PathBuf>,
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
    // Held until the runtime and every task on it have ended.
    let mut lease = None;
    let ended = runtime.block_on(run(args, &mut lease));
    drop(runtime);
    drop(lease);
    match ended {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("flinttrade-host: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args, lease: &mut Option<Arc<WorkspaceLease>>) -> Result<u8> {
    // Checked before anything starts: a refused address stops the host.
    let remote = RemoteAccess::from_addresses(&args.remote_listen)
        .map_err(|(addr, why)| anyhow::anyhow!("remote access at {addr}: {why}"))?;
    let remote_dir = match (&remote, args.remote_dir.clone()) {
        (RemoteAccess::Off, _) => None,
        (_, Some(dir)) => Some(RemoteDir::at(dir)),
        (_, None) => Some(RemoteDir::of_workspace()?),
    };
    let listener = bind_loopback(args.listen).await?;
    let host_addr = listener.local_addr()?;
    let public_port = listener.local_addr()?.port();
    let terminal = args.dist.as_deref().and_then(Terminal::open);
    let secret = LinkSecret::generate()?;
    let workspace = Workspace::resolve()?;
    // A second host for this workspace stops here. Flask joins these locks;
    // on Windows, where it can't, it takes them itself.
    if cfg!(unix) {
        *lease = Some(Arc::new(WorkspaceLease::acquire_to_run(&workspace)?));
    }
    let daily_backup = DailyBackup::of(&workspace);
    daily_backup.before_start().await;
    if args.rust_sign_in {
        // Before the backend, which keeps the secret it first reads.
        flinttrade_engine::jwt::ensure_secret(workspace.root())?;
    }
    let mut backend = Backend::spawn(&ChildSpec {
        command: args.command,
        public_port,
        link_secret: Some(secret.clone()),
        shares_practice: args.rust_order_routes,
        #[cfg(unix)]
        locks: lease.as_deref().map(WorkspaceLease::share).transpose()?,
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
    let mut link: Arc<dyn EngineLink> = Arc::new(FlaskLink::new(backend.addr(), secret));
    // Where Flask holds the workspace, it keeps the broker accounts too.
    let mut accounts = None;
    if let Some(lease) = lease.as_ref() {
        let (routes, over) = brokers::start(brokers::Wiring {
            lease: Arc::clone(lease),
            brokers: vec![
                Arc::new(UpstoxAccount::live()?),
                Arc::new(ZerodhaAccount::default()),
                Arc::new(TradeSmartAccount::default()),
                Arc::new(DeltaAccount::live()?),
                Arc::new(GrowwAccount::live()?),
                Arc::new(IndMoneyAccount::live()?),
            ],
            redirect: brokers::redirect(
                std::env::var("FLINTTRADE_OAUTH_REDIRECT_URI").ok(),
                public_port,
            ),
            clock: Arc::new(SystemClock),
            flask: link,
        });
        accounts = Some(routes);
        link = over;
    }
    let prices = PriceService::new(
        link,
        Arc::new(UpstoxConnector::default()),
        Arc::new(SystemClock),
        ServiceConfig::default(),
    );
    let mut host = Host::new(terminal, backend.addr()).with_prices(Arc::clone(&prices));
    // Prices and orders go on without it.
    let recorder = Recorder::start(
        workspace.root(),
        Arc::new(SystemClock),
        RecorderConfig::default(),
    )
    .inspect_err(|error| eprintln!("flinttrade-host: price recorder not started: {error}"))
    .ok();
    if let Some(recorder) = &recorder {
        prices.record_with(Arc::clone(recorder));
        host = host.with_recorder(RecorderRoutes::new(
            Arc::clone(recorder),
            Arc::clone(&prices),
            workspace.root(),
        ));
        tokio::spawn(Arc::clone(&prices).keep_recording());
        println!("FLINTTRADE_HOST_RECORDER on");
    }
    let mut signed_in = None;
    if let Some(accounts) = accounts {
        signed_in = Some(Arc::clone(accounts.accounts()));
        host = host.with_brokers(accounts);
    }
    let listed = Arc::new(ListedBook::default());
    let files = engine::contracts::ContractFiles::new(engine::contracts::UPSTOX_FILES)?;
    listed.keep_loaded(&files, recorder.as_ref(), &(Arc::new(SystemClock) as _));
    let history = History::new(
        UPSTOX_API,
        Arc::clone(&listed),
        Arc::new(SystemClock),
        workspace.root(),
    )?;
    host = host.with_history(HistoryRoutes::new(Arc::new(history), workspace.root()));
    host = host.with_daily(DailyRoutes::new(
        NSE_ARCHIVES,
        BSE_FILES,
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    host = host.with_results(ResultsRoutes::new(
        UPSTOX_API,
        Arc::clone(&listed),
        Arc::clone(&prices),
        workspace.root(),
    )?);
    let nse_lists = Arc::new(NseLists::new(NSE_ARCHIVES, Arc::new(SystemClock))?);
    nse_lists.keep_loaded(recorder.as_ref());
    host = host.with_listed(ListedRoutes::new(
        listed,
        nse_lists,
        Arc::new(SystemClock),
        workspace.root(),
    ));
    let holidays = Arc::new(Holidays::new(
        UPSTOX_API,
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    tokio::spawn(Arc::clone(&holidays).keep_loaded(Arc::clone(&prices)));
    if args.rust_sign_in {
        host = host.with_sign_in(SignInRoutes::open(workspace.root())?);
        println!("FLINTTRADE_HOST_RUST_SIGN_IN on");
    }
    if args.rust_order_routes {
        let wiring = Wiring {
            workspace: workspace.root().to_path_buf(),
            flask: backend.addr(),
            prices,
            holidays,
            contract_files: engine::contracts::UPSTOX_FILES.to_owned(),
            ban_list: engine::contracts::NSE_BAN_LIST.to_owned(),
            margins: engine::margins::UPSTOX_MARGIN.to_owned(),
            candles: engine::closes::UPSTOX_CANDLES.to_owned(),
            settle_every: engine::SETTLE_EVERY,
            accounts: signed_in,
        };
        let routes = engine::start(&wiring, host.upstream())?;
        host = host.with_engine(routes);
        println!("FLINTTRADE_HOST_RUST_ORDER_ROUTES on");
    }
    let server = tokio::spawn(host.serve(listener, receiver.clone()));
    let mut gateways = Vec::new();
    if let Some(dir) = remote_dir {
        let listeners = flinttrade_remote::gateway::bind(&remote).await?;
        let gateway = Gateway::new(
            GatewayConfig {
                upstream: host_addr,
                dir,
                names: args.remote_name.clone(),
                peers: PeerRule::Tailscale,
            },
            remote.addresses(),
        );
        for listener in listeners {
            gateways.push(tokio::spawn(
                gateway.clone().serve(listener, receiver.clone()),
            ));
        }
        let at: Vec<String> = remote.addresses().iter().map(ToString::to_string).collect();
        println!("FLINTTRADE_REMOTE_READY listen={}", at.join(","));
    }
    println!("FLINTTRADE_HOST_READY listen={}", args.listen);
    let backing_up = tokio::spawn(daily_backup.keep());

    let status = tokio::select! {
        status = backend.wait() => status?,
        () = stop_requested() => {
            // Stop taking new connections first, so Flask's drain has an end.
            let _ = shutdown.send(true);
            backend.stop(Duration::from_secs(args.stop_grace)).await?
        }
    };
    backing_up.abort();
    let _ = shutdown.send(true);
    let _ = server.await;
    for gateway in gateways {
        let _ = gateway.await;
    }
    if let Some(recorder) = recorder {
        tokio::task::spawn_blocking(move || recorder.stop()).await?;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rust_orders(more: &[&str]) -> Result<bool, clap::Error> {
        let mut words = vec!["flinttrade-host"];
        words.extend(more);
        words.extend(["--", "flask"]);
        Args::try_parse_from(words).map(|args| args.rust_order_routes)
    }

    /// The setting is not in the environment the tests run in.
    #[test]
    fn practice_runs_here_unless_it_is_turned_off() {
        assert_eq!(rust_orders(&[]).expect("read"), cfg!(unix));
        for (word, on) in [
            ("on", true),
            ("1", true),
            ("yes", true),
            ("true", true),
            ("off", false),
            ("0", false),
            ("no", false),
            ("false", false),
        ] {
            let set = format!("--rust-order-routes={word}");
            assert_eq!(rust_orders(&[&set]).expect("read"), on, "{word}");
        }
        assert!(rust_orders(&["--rust-order-routes=maybe"]).is_err());
    }
}
