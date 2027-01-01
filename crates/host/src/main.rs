//! `flinttrade-host`: serves port 5100 and runs Flask behind it, or serves
//! alone what is already in Rust. See the library docs.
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

use flinttrade_brokers::BrokerAccount;
use flinttrade_brokers::delta::DeltaAccount;
use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::kotakneo::KotakNeoAccount;
use flinttrade_brokers::tradesmart::TradeSmartAccount;
use flinttrade_brokers::upstox::UpstoxAccount;
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_engine::market::LoadedMarket;
use flinttrade_host::address::{self, AddressRoutes};
use flinttrade_host::agent_runs::AgentRuns;
use flinttrade_host::ai_models::AiModels;
use flinttrade_host::arbitrage::ArbitrageRoutes;
use flinttrade_host::automation::{self, Automation};
use flinttrade_host::backups::{self, BackupRoutes};
use flinttrade_host::brief::BriefRoutes;
use flinttrade_host::broker_charges::BrokerChargesRoutes;
use flinttrade_host::brokers;
use flinttrade_host::charges::ChargeRoutes;
use flinttrade_host::child::{Backend, ChildSpec, exit_code};
use flinttrade_host::clock_check::{self, HostClockCheck};
use flinttrade_host::coming::ComingRoutes;
use flinttrade_host::companies::CompanyRoutes;
use flinttrade_host::crypto::{CryptoRoutes, DELTA_INDIA, Perpetuals};
use flinttrade_host::daily_backup::DailyBackup;
use flinttrade_host::engine::{self, Wiring};
use flinttrade_host::erase::{self, EraseRoutes};
use flinttrade_host::flow::FlowRoutes;
use flinttrade_host::history::{History, HistoryRoutes, UPSTOX_API};
use flinttrade_host::holidays::Holidays;
use flinttrade_host::journal::JournalRoutes;
use flinttrade_host::keychain::SystemKeychain;
use flinttrade_host::link::{EngineLink, FlaskLink, LinkSecret, NoFlask};
use flinttrade_host::listed::{ListedBook, ListedRoutes};
use flinttrade_host::market::MarketRoutes;
use flinttrade_host::nse_days::{BSE_FILES, DailyRoutes};
use flinttrade_host::nse_lists::{NSE_ARCHIVES, NseLists};
use flinttrade_host::overnight::Overnight;
use flinttrade_host::price_alerts::{AlertRoutes, PriceAlerts};
use flinttrade_host::prices::hub::SystemClock;
use flinttrade_host::prices::{PriceService, ServiceConfig, every_feed};
use flinttrade_host::recorder::{Recorder, RecorderConfig, RecorderRoutes};
use flinttrade_host::reports::{self, ReportRoutes, Sender};
use flinttrade_host::results::ResultsRoutes;
use flinttrade_host::scan::ScanRoutes;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::status::StatusRoutes;
use flinttrade_host::strategy_runs::StrategyRuns;
use flinttrade_host::strategy_tests::{Python, StrategyTests, script_program};
use flinttrade_host::terminal::Terminal;
use flinttrade_host::updates::{self, UpdateRoutes};
use flinttrade_host::{Host, bind_loopback};
use flinttrade_providers::place::Place;
use flinttrade_remote::{Gateway, GatewayConfig, PeerRule, RemoteAccess, RemoteDir};
use flinttrade_report::{App, Reports};
use flinttrade_store::broker_accounts::begin_settings;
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
    /// workspace, off. With no Python backend they are always on. Live stays
    /// locked on them.
    #[arg(
        long,
        env = engine::SWITCH_ENV,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolishValueParser::new(),
    )]
    rust_order_routes: Option<bool>,
    /// Serve setup, sign-in, the PIN and sign-out here instead of Flask's.
    /// Off by default. Both sides share the account's files.
    #[arg(long, env = "FLINTTRADE_RUST_SIGN_IN", default_value_t = false)]
    rust_sign_in: bool,
    /// Keep the broker vault's password in the system keychain, where there is
    /// one, when Setup makes a new vault. Used only with no Python backend,
    /// which cannot read it there. A password already in the workspace stays.
    #[arg(
        long,
        env = "FLINTTRADE_SYSTEM_KEYCHAIN",
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolishValueParser::new(),
        default_value_t = true,
    )]
    system_keychain: bool,
    /// Seconds the backend gets to stop before it is ended.
    #[arg(long, default_value_t = 30)]
    stop_grace: u64,
    /// Stop when standard input closes. The desk starts the host this way, so
    /// that it never outlives the desk, however the desk ends.
    #[arg(long, default_value_t = false)]
    stop_with_stdin: bool,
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
    /// The backend command, after `--`. Without one there is no Python: the
    /// host serves the parts that are in Rust, and the rest answers 503.
    #[arg(last = true)]
    command: Vec<String>,
}

impl Args {
    /// Whether the order routes are served here. With no Python backend nothing
    /// else can serve them. Beside one they are unless the user says
    /// otherwise, but not on Windows, where Flask holds the workspace.
    fn rust_order_routes(&self) -> bool {
        self.command.is_empty() || self.rust_order_routes.unwrap_or(cfg!(unix))
    }
}

fn main() -> ExitCode {
    if let Some(done) = updates::helper_mode()
        .or_else(erase::helper_mode)
        .or_else(backups::helper_mode)
    {
        return done;
    }
    let args = Args::parse();
    if let Some(folder) = reports::folder() {
        flinttrade_report::crash::record_crashes(App::Engine, folder);
    }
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
    let mut parent = args.stop_with_stdin.then(stdin_closed);
    let listener = bind_loopback(args.listen).await?;
    let host_addr = listener.local_addr()?;
    let public_port = listener.local_addr()?.port();
    let terminal = args.dist.as_deref().and_then(Terminal::open);
    let secret = LinkSecret::generate()?;
    let workspace = Workspace::resolve()?;
    // A second host for this workspace stops here. Flask joins these locks;
    // on Windows, where it can't, it takes them itself.
    if cfg!(unix) || args.command.is_empty() {
        let held = lease.insert(Arc::new(WorkspaceLease::acquire_to_run(&workspace)?));
        updates::recover(&workspace, held)?;
        backups::finish_restore(&workspace, held);
    }
    // Beside a Python backend both sides keep the built-in rules and charges,
    // as Python cannot read newer ones.
    let rules = args
        .command
        .is_empty()
        .then(|| updates::start_rules(&workspace));
    let notices = updates::safety_notices(&workspace);
    let daily_backup = DailyBackup::of(&workspace);
    daily_backup.before_start().await;
    let alone = args.command.is_empty();
    if alone && args.system_keychain {
        flinttrade_store::account::use_keychain(Box::new(SystemKeychain::default()));
    }
    let rust_order_routes = args.rust_order_routes();
    let rust_sign_in = args.rust_sign_in || alone;
    if rust_sign_in {
        // Before the backend, which keeps the secret it first reads.
        flinttrade_engine::jwt::ensure_secret(workspace.root())?;
    }
    let grace = Duration::from_secs(args.stop_grace);
    let mut backend = None;
    if !alone {
        let started = backend.insert(Backend::spawn(&ChildSpec {
            command: args.command,
            public_port,
            link_secret: Some(secret.clone()),
            shares_practice: rust_order_routes,
            #[cfg(unix)]
            locks: lease.as_deref().map(WorkspaceLease::share).transpose()?,
        })?);
        tokio::select! {
            ready = started.wait_ready(Duration::from_secs(args.ready_timeout)) => {
                if let Some(status) = ready? {
                    return Ok(exit_code(status));
                }
            }
            () = stop_requested(&mut parent) => {
                let status = started.stop(grace).await?;
                return Ok(exit_code(status));
            }
        }
    }
    let flask = backend.as_ref().map(Backend::addr);

    let (shutdown, receiver) = watch::channel(false);
    let mut link: Arc<dyn EngineLink> = match flask {
        Some(flask) => Arc::new(FlaskLink::new(flask, secret)),
        None => Arc::new(NoFlask),
    };
    // Where Flask holds the workspace, it keeps the broker accounts too.
    let mut accounts = None;
    let names = brokers::names::Names::default();
    if let Some(lease) = lease.as_ref() {
        let mut signed_in_here: Vec<Arc<dyn BrokerAccount>> = vec![
            Arc::new(UpstoxAccount::live()?),
            Arc::new(ZerodhaAccount::default()),
            Arc::new(TradeSmartAccount::default()),
            Arc::new(DeltaAccount::live()?),
            Arc::new(GrowwAccount::live()?),
            Arc::new(IndMoneyAccount::live()?),
        ];
        if alone {
            // Without them no broker account can be kept.
            if let Err(error) = begin_settings(lease) {
                eprintln!("flinttrade-host: the first settings could not be written: {error}");
            }
            // Flask signs in to these where it runs.
            signed_in_here.push(Arc::new(DhanAccount::live()?));
            signed_in_here.push(Arc::new(KotakNeoAccount::live()?));
        }
        let (routes, over) = brokers::start(brokers::Wiring {
            lease: Arc::clone(lease),
            brokers: signed_in_here,
            redirect: brokers::redirect(
                std::env::var("FLINTTRADE_OAUTH_REDIRECT_URI").ok(),
                public_port,
            ),
            clock: Arc::new(SystemClock),
            flask: link,
            names: names.clone(),
        });
        accounts = Some(routes);
        link = over;
    }
    let prices = PriceService::new(
        link,
        every_feed(&names, &(Arc::new(SystemClock) as _)),
        Arc::new(SystemClock),
        ServiceConfig::default(),
    );
    let mut host = match flask {
        Some(flask) => Host::new(terminal, flask),
        None => Host::alone(terminal),
    }
    .with_prices(Arc::clone(&prices));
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
    prices.work_out_greeks(listed.chains());
    let files = engine::contracts::ContractFiles::new(engine::contracts::UPSTOX_FILES)?;
    listed.keep_loaded(&files, recorder.as_ref(), &(Arc::new(SystemClock) as _));
    let history = History::new(
        UPSTOX_API,
        Arc::clone(&listed),
        Arc::new(SystemClock),
        workspace.root(),
    )?
    .with_accounts(Arc::clone(&prices))?
    .with_crypto(DELTA_INDIA);
    let history = Arc::new(history);
    let daily = DailyRoutes::new(
        NSE_ARCHIVES,
        BSE_FILES,
        Arc::new(SystemClock),
        workspace.root(),
    )?;
    host = host.with_strategy_tests(StrategyTests::new(
        Arc::clone(&history),
        (Arc::clone(&listed), daily.clone()),
        workspace.root(),
        script_program()?,
        Python::DOWNLOADS,
    )?);
    let overnight = Overnight::new(
        Arc::clone(&history),
        Arc::new(SystemClock),
        workspace.root(),
    );
    host = host.with_overnight(overnight.clone());
    tokio::spawn(overnight.keep());
    host = host.with_history(HistoryRoutes::new(Arc::clone(&history), workspace.root()));
    let scan = ScanRoutes::new(
        (UPSTOX_API, NSE_ARCHIVES),
        (Arc::clone(&listed), Arc::clone(&prices), daily.clone()),
        Arc::new(SystemClock),
        workspace.root(),
    )?;
    let market = MarketRoutes::new(
        UPSTOX_API,
        (scan.clone(), daily.clone()),
        (Arc::clone(&listed), Arc::clone(&prices)),
        Arc::new(SystemClock),
        workspace.root(),
    )?;
    tokio::spawn(market.clone().keep_funds());
    host = host.with_market(market);
    host = host.with_scan(scan);
    host = host.with_arbitrage(ArbitrageRoutes::new(
        UPSTOX_API,
        (Arc::clone(&listed), Arc::clone(&prices)),
        ChargeRoutes::new(&workspace),
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    host = host.with_flow(FlowRoutes::new(Arc::clone(&prices), workspace.root()));
    let perpetuals = Perpetuals::new(
        DELTA_INDIA,
        Arc::new(SystemClock),
        tokio::runtime::Handle::current(),
    )?;
    let alerts = PriceAlerts::open(workspace.root(), Arc::new(SystemClock));
    host = host.with_price_alerts(AlertRoutes::new(alerts.clone(), workspace.root()));
    host = host.with_crypto(CryptoRoutes::new(perpetuals.clone(), workspace.root()));
    host = host.with_brief(BriefRoutes::new(
        UPSTOX_API,
        (Arc::clone(&listed), Arc::clone(&prices), daily.clone()),
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    host = host.with_daily(daily.clone());
    host = host.with_results(ResultsRoutes::new(
        UPSTOX_API,
        Arc::clone(&listed),
        Arc::clone(&prices),
        workspace.root(),
    )?);
    host = host.with_broker_charges(BrokerChargesRoutes::new(
        UPSTOX_API,
        Arc::clone(&prices),
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    let nse_lists = Arc::new(NseLists::new(NSE_ARCHIVES, Arc::new(SystemClock))?);
    nse_lists.keep_loaded(recorder.as_ref());
    let holidays = Arc::new(Holidays::new(
        UPSTOX_API,
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    let listed_routes = ListedRoutes::new(
        Arc::clone(&listed),
        Arc::clone(&nse_lists),
        Arc::new(SystemClock),
        workspace.root(),
    );
    host = host.with_listed(listed_routes.with_holidays(Arc::clone(&holidays)));
    tokio::spawn(Arc::clone(&holidays).keep_loaded(Arc::clone(&prices)));
    host = host.with_coming(ComingRoutes::new(
        UPSTOX_API,
        (daily.clone(), Arc::clone(&holidays)),
        Arc::clone(&prices),
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    host = host.with_companies(CompanyRoutes::new(
        NSE_ARCHIVES,
        Arc::new(SystemClock),
        workspace.root(),
    )?);
    let mut status = alone.then(|| StatusRoutes::new(&workspace, signed_in.clone()));
    if alone {
        host = host.with_journal(JournalRoutes::new(&workspace));
    }
    if rust_sign_in {
        let routes = if alone {
            SignInRoutes::open_alone(workspace.root())?
        } else {
            SignInRoutes::open(workspace.root())?
        };
        host = host.with_sign_in(routes);
        println!("FLINTTRADE_HOST_RUST_SIGN_IN on");
    }
    let mut automating = None;
    if rust_order_routes {
        let (prices_too, holidays_too) = (Arc::clone(&prices), Arc::clone(&holidays));
        let accounts = signed_in.clone();
        let clock_check = Arc::new(HostClockCheck::default());
        tokio::spawn(Arc::clone(&clock_check).keep(clock_check::SERVICE.to_owned()));
        status = status.map(|status| status.with_clock_check(Arc::clone(&clock_check)));
        let wiring = Wiring {
            clock_check,
            notices: notices.clone(),
            workspace: workspace.root().to_path_buf(),
            flask,
            prices,
            holidays,
            contract_files: engine::contracts::UPSTOX_FILES.to_owned(),
            kite_instruments: engine::contracts::KITE_INSTRUMENTS.to_owned(),
            tradesmart_files: engine::contracts::TRADESMART_FILES.to_owned(),
            dhan_instruments: engine::contracts::DHAN_INSTRUMENTS.to_owned(),
            groww_instruments: engine::contracts::GROWW_INSTRUMENTS.to_owned(),
            indmoney_instruments: engine::contracts::INDMONEY_INSTRUMENTS.to_owned(),
            ban_list: engine::contracts::NSE_BAN_LIST.to_owned(),
            margins: engine::margins::UPSTOX_MARGIN.to_owned(),
            quotes: engine::day_limits::UPSTOX_QUOTES.to_owned(),
            nse_lists,
            candles: engine::closes::UPSTOX_CANDLES.to_owned(),
            daily: Some(daily),
            settle_every: engine::SETTLE_EVERY,
            crypto: perpetuals,
            alerts,
            accounts: signed_in,
        };
        let routes = engine::start(&wiring, host.upstream())?;
        if alone {
            // With Python running, its own agent answers.
            let models = AiModels::new(
                workspace.root(),
                routes.decision_model(),
                Arc::new(Place::of),
                Arc::new(SystemClock),
                tokio::runtime::Handle::current(),
            )?;
            host = host.with_ai_models(models.clone());
            host = host.with_agent_runs(AgentRuns::open(
                Arc::clone(routes.engine()),
                Arc::clone(&history),
                Arc::new(models),
                workspace.root(),
                Arc::new(SystemClock),
            )?);
        }
        let runs = StrategyRuns::new(
            Arc::clone(routes.engine()),
            Arc::clone(&history),
            workspace.root(),
            Arc::new(SystemClock),
        );
        host = host.with_strategy_runs(runs.clone());
        if alone {
            // With Python running, its own scheduler answers.
            let market = Arc::new(LoadedMarket::new());
            tokio::spawn(engine::calendar::keep_loaded(
                holidays_too,
                Arc::clone(&market),
                Arc::new(SystemClock),
            ));
            let parts = automation::Parts {
                engine: Arc::clone(routes.engine()),
                runs,
                history,
                book: listed,
                prices: prices_too,
                market,
                accounts,
                clock: Arc::new(SystemClock),
            };
            let found = Automation::open(workspace.root(), parts, (UPSTOX_API, NSE_ARCHIVES))?;
            host = host.with_automation(found.clone());
            automating = Some(tokio::spawn(found.keep()));
        }
        status = status.map(|status| status.with_decision_model(routes.decision_model()));
        host = host.with_engine(routes);
        println!("FLINTTRADE_HOST_RUST_ORDER_ROUTES on");
    }
    if let Some(status) = status {
        host = host.with_status(status);
    }
    host = host.with_backups(BackupRoutes::of(&workspace));
    let sender =
        reports::folder().map(|folder| Sender::new(Reports::at(folder), reports::RECEIVER));
    if let Some(sender) = &sender {
        host = host.with_reports(ReportRoutes::new(&workspace, sender.clone()));
    }
    if let Some(rules) = &rules {
        host = host.with_updates(UpdateRoutes::new(
            &workspace,
            rules.clone(),
            notices.clone(),
        ));
    }
    host = host.with_erase(EraseRoutes::new(&workspace));
    host = host.with_charges(ChargeRoutes::new(&workspace));
    host = host.with_address(AddressRoutes::new(&workspace, address::SERVICE));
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
    println!("FLINTTRADE_HOST_READY listen={host_addr}");
    let backing_up = tokio::spawn(daily_backup.keep());
    let reporting = sender.map(|sender| tokio::spawn(sender.keep_sending()));
    let started = tokio::spawn(updates::say_started(workspace.clone()));
    let looking = rules.map(|rules| tokio::spawn(updates::keep_looking(workspace, rules, notices)));

    let code = if let Some(backend) = &mut backend {
        let status = tokio::select! {
            status = backend.wait() => status?,
            () = stop_requested(&mut parent) => {
                // Stop taking new connections first, so Flask's drain has an end.
                let _ = shutdown.send(true);
                backend.stop(grace).await?
            }
        };
        exit_code(status)
    } else {
        stop_requested(&mut parent).await;
        0
    };
    backing_up.abort();
    if let Some(automating) = automating {
        automating.abort();
    }
    if let Some(reporting) = reporting {
        reporting.abort();
    }
    started.abort();
    if let Some(looking) = looking {
        looking.abort();
    }
    let _ = shutdown.send(true);
    let _ = server.await;
    for gateway in gateways {
        let _ = gateway.await;
    }
    if let Some(recorder) = recorder {
        tokio::task::spawn_blocking(move || recorder.stop()).await?;
    }
    Ok(code)
}

/// Turns true once standard input has closed.
fn stdin_closed() -> watch::Receiver<bool> {
    let (closed, receiver) = watch::channel(false);
    // Its own thread: a runtime waits for its blocking reads when it ends.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = closed.send(true);
    });
    receiver
}

/// Resolves when the parent is gone, if it is watched, or when asked to stop.
async fn stop_requested(parent: &mut Option<watch::Receiver<bool>>) {
    let gone = async {
        match parent {
            Some(closed) => {
                let _ = closed.wait_for(|closed| *closed).await;
            }
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = gone => {}
        () = signalled() => {}
    }
}

/// Resolves on Ctrl+C, or on SIGTERM where there is one.
async fn signalled() {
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
        Args::try_parse_from(words).map(|args| args.rust_order_routes())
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

    #[test]
    fn without_python_the_orders_are_always_served_here() {
        let alone = |more: &[&str]| {
            Args::try_parse_from([&["flinttrade-host"], more].concat())
                .expect("read")
                .rust_order_routes()
        };
        assert!(alone(&[]));
        assert!(alone(&["--rust-order-routes=off"]));
    }
}
