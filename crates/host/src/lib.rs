//! `flinttrade-host`: the engine's process, on port 5100.
//!
//! The desk starts it and asks it for everything: signing in, broker
//! accounts, prices, orders, strategies, records and settings. Each part has
//! a module of its own that answers its routes; [`Host`] puts them together.
//! What no part serves is answered with 503.
//!
//! It listens on loopback only ([`bind_loopback`]). Other devices reach it
//! through `flinttrade-remote`, and only once the user turns that on.

pub mod address;
pub mod agent_runs;
pub mod ai_models;
pub mod arbitrage;
pub mod automation;
pub mod backups;
pub mod brief;
pub mod broker_charges;
pub mod brokers;
pub mod charges;
pub mod clock_check;
pub mod coming;
pub mod companies;
pub mod crypto;
pub mod daily_backup;
mod economic_days;
pub mod engine;
pub mod erase;
pub mod flow;
pub mod history;
pub mod holidays;
pub mod journal;
pub mod keychain;
pub mod link;
pub mod listed;
mod local;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod mac_keychain;
pub mod market;
pub mod nse_days;
pub mod nse_lists;
pub mod overnight;
pub mod previous_close;
pub mod price_alerts;
pub mod prices;
pub mod recorder;
pub mod reply;
pub mod reports;
pub mod results;
pub mod scan;
pub mod signin;
pub mod status;
pub mod strategy_runs;
pub mod strategy_tests;
pub mod updates;
mod upstox;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use http::{Request, Response};
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::address::AddressRoutes;
use crate::agent_runs::AgentRuns;
use crate::ai_models::AiModels;
use crate::arbitrage::ArbitrageRoutes;
use crate::automation::Automation;
use crate::backups::BackupRoutes;
use crate::brief::BriefRoutes;
use crate::broker_charges::BrokerChargesRoutes;
use crate::brokers::BrokerRoutes;
use crate::charges::ChargeRoutes;
use crate::coming::ComingRoutes;
use crate::companies::CompanyRoutes;
use crate::crypto::CryptoRoutes;
use crate::engine::EngineRoutes;
use crate::erase::EraseRoutes;
use crate::flow::FlowRoutes;
use crate::history::HistoryRoutes;
use crate::journal::JournalRoutes;
use crate::link::AccountRef;
use crate::listed::ListedRoutes;
use crate::market::MarketRoutes;
use crate::nse_days::DailyRoutes;
use crate::overnight::Overnight;
use crate::price_alerts::AlertRoutes;
use crate::prices::PriceService;
use crate::recorder::RecorderRoutes;
use crate::reply::Body;
use crate::reports::ReportRoutes;
use crate::results::ResultsRoutes;
use crate::scan::ScanRoutes;
use crate::signin::SignInRoutes;
use crate::status::StatusRoutes;
use crate::strategy_runs::StrategyRuns;
use crate::strategy_tests::StrategyTests;
use crate::updates::UpdateRoutes;

/// What the host answers with.
#[derive(Clone, Default)]
pub struct Host {
    prices: Option<Arc<PriceService>>,
    engine: Option<Arc<EngineRoutes>>,
    backups: Option<Arc<BackupRoutes>>,
    reports: Option<Arc<ReportRoutes>>,
    address: Option<Arc<AddressRoutes>>,
    charges: Option<Arc<ChargeRoutes>>,
    sign_in: Option<Arc<SignInRoutes>>,
    recorder: Option<RecorderRoutes>,
    brokers: Option<Arc<BrokerRoutes>>,
    updates: Option<Arc<UpdateRoutes>>,
    erase: Option<Arc<EraseRoutes>>,
    listed: Option<ListedRoutes>,
    history: Option<HistoryRoutes>,
    daily: Option<DailyRoutes>,
    results: Option<ResultsRoutes>,
    broker_charges: Option<BrokerChargesRoutes>,
    coming: Option<ComingRoutes>,
    companies: Option<CompanyRoutes>,
    scan: Option<ScanRoutes>,
    market: Option<MarketRoutes>,
    arbitrage: Option<ArbitrageRoutes>,
    flow: Option<FlowRoutes>,
    crypto: Option<CryptoRoutes>,
    price_alerts: Option<Arc<AlertRoutes>>,
    brief: Option<BriefRoutes>,
    strategy_tests: Option<StrategyTests>,
    strategy_runs: Option<StrategyRuns>,
    agent_runs: Option<AgentRuns>,
    automation: Option<Automation>,
    ai_models: Option<AiModels>,
    overnight: Option<Overnight>,
    status: Option<Arc<StatusRoutes>>,
    journal: Option<Arc<JournalRoutes>>,
}

impl Host {
    /// A host with no parts yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Serves the order routes from `engine`.
    #[must_use]
    pub fn with_engine(mut self, engine: EngineRoutes) -> Self {
        self.engine = Some(Arc::new(engine));
        self
    }

    /// Answers the sign-in routes.
    #[must_use]
    pub fn with_sign_in(mut self, routes: SignInRoutes) -> Self {
        self.sign_in = Some(Arc::new(routes));
        self
    }

    /// Signs in to and reads broker accounts with `routes`.
    #[must_use]
    pub fn with_brokers(mut self, routes: BrokerRoutes) -> Self {
        self.brokers = Some(Arc::new(routes));
        self
    }

    /// Serves the backup routes too.
    #[must_use]
    pub fn with_backups(mut self, routes: BackupRoutes) -> Self {
        self.backups = Some(Arc::new(routes));
        self
    }

    /// Serves the problem and crash report routes too.
    #[must_use]
    pub fn with_reports(mut self, routes: ReportRoutes) -> Self {
        self.reports = Some(Arc::new(routes));
        self
    }

    /// Serves what an order costs, and the user's own brokerage, too.
    #[must_use]
    pub fn with_charges(mut self, routes: ChargeRoutes) -> Self {
        self.charges = Some(Arc::new(routes));
        self
    }

    /// Serves the user's choice of AI providers and models too.
    #[must_use]
    pub fn with_ai_models(mut self, routes: AiModels) -> Self {
        self.ai_models = Some(routes);
        self
    }

    /// Serves the check of this computer's internet address too.
    #[must_use]
    pub fn with_address(mut self, routes: AddressRoutes) -> Self {
        self.address = Some(Arc::new(routes));
        self
    }

    /// Serves "Delete everything" too.
    #[must_use]
    pub fn with_erase(mut self, routes: EraseRoutes) -> Self {
        self.erase = Some(Arc::new(routes));
        self
    }

    /// Serves the update routes too.
    #[must_use]
    pub fn with_updates(mut self, routes: UpdateRoutes) -> Self {
        self.updates = Some(Arc::new(routes));
        self
    }

    /// Answers how the engine stands.
    #[must_use]
    pub fn with_status(mut self, routes: StatusRoutes) -> Self {
        self.status = Some(Arc::new(routes));
        self
    }

    /// Answers the trade journal and the audit log.
    #[must_use]
    pub fn with_journal(mut self, routes: JournalRoutes) -> Self {
        self.journal = Some(Arc::new(routes));
        self
    }

    /// Serves the live price routes from `prices` too.
    #[must_use]
    pub fn with_prices(mut self, prices: Arc<PriceService>) -> Self {
        self.prices = Some(prices);
        self
    }

    /// Serves the price recorder's routes.
    #[must_use]
    pub fn with_recorder(mut self, routes: RecorderRoutes) -> Self {
        self.recorder = Some(routes);
        self
    }

    /// Names shares and contracts from the exchanges' own lists.
    #[must_use]
    pub fn with_listed(mut self, routes: ListedRoutes) -> Self {
        self.listed = Some(routes);
        self
    }

    /// Serves past candles.
    #[must_use]
    pub fn with_history(mut self, routes: HistoryRoutes) -> Self {
        self.history = Some(routes);
        self
    }

    /// Serves what NSE's daily files say of past days.
    #[must_use]
    pub fn with_daily(mut self, routes: DailyRoutes) -> Self {
        self.daily = Some(routes);
        self
    }

    /// Writes the morning brief's question and keeps its answer.
    #[must_use]
    pub fn with_brief(mut self, routes: BriefRoutes) -> Self {
        self.brief = Some(routes);
        self
    }

    /// Ranks NSE's shares by their live prices.
    #[must_use]
    pub fn with_scan(mut self, routes: ScanRoutes) -> Self {
        self.scan = Some(routes);
        self
    }

    /// Gives how the whole market stands, and news of shares.
    #[must_use]
    pub fn with_market(mut self, routes: MarketRoutes) -> Self {
        self.market = Some(routes);
        self
    }

    /// Gives the gap between each share and its future.
    #[must_use]
    pub fn with_arbitrage(mut self, routes: ArbitrageRoutes) -> Self {
        self.arbitrage = Some(routes);
        self
    }

    /// Gives what was bought and sold at each price.
    #[must_use]
    pub fn with_flow(mut self, routes: FlowRoutes) -> Self {
        self.flow = Some(routes);
        self
    }

    /// Keeps the user's price alerts.
    #[must_use]
    pub fn with_price_alerts(mut self, routes: AlertRoutes) -> Self {
        self.price_alerts = Some(Arc::new(routes));
        self
    }

    /// Gives the crypto exchange's perpetual futures.
    #[must_use]
    pub fn with_crypto(mut self, routes: CryptoRoutes) -> Self {
        self.crypto = Some(routes);
        self
    }

    /// Serves companies' result figures.
    #[must_use]
    pub fn with_results(mut self, routes: ResultsRoutes) -> Self {
        self.results = Some(routes);
        self
    }

    /// Serves what a broker says it charged.
    #[must_use]
    pub fn with_broker_charges(mut self, routes: BrokerChargesRoutes) -> Self {
        self.broker_charges = Some(routes);
        self
    }

    /// Serves what is coming: ex-days, results days and IPOs.
    #[must_use]
    pub fn with_coming(mut self, routes: ComingRoutes) -> Self {
        self.coming = Some(routes);
        self
    }

    /// Serves how large each company on NSE is and its sector.
    #[must_use]
    pub fn with_companies(mut self, routes: CompanyRoutes) -> Self {
        self.companies = Some(routes);
        self
    }

    /// Tests strategies on past candles.
    #[must_use]
    pub fn with_strategy_tests(mut self, routes: StrategyTests) -> Self {
        self.strategy_tests = Some(routes);
        self
    }

    /// Runs the Practice agent.
    #[must_use]
    pub fn with_agent_runs(mut self, routes: AgentRuns) -> Self {
        self.agent_runs = Some(routes);
        self
    }

    /// Runs schedules, scan alerts and the day's report.
    #[must_use]
    pub fn with_automation(mut self, routes: Automation) -> Self {
        self.automation = Some(routes);
        self
    }

    /// Starts and stops strategies on the Practice account.
    #[must_use]
    pub fn with_strategy_runs(mut self, routes: StrategyRuns) -> Self {
        self.strategy_runs = Some(routes);
        self
    }

    /// Tests versions of strategies and models while the markets are closed.
    #[must_use]
    pub fn with_overnight(mut self, routes: Overnight) -> Self {
        self.overnight = Some(routes);
        self
    }

    /// Answers one request from a loopback client.
    pub async fn handle(&self, request: Request<Incoming>) -> Response<Body> {
        self.handle_from(request, SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
    }

    /// Answers one request from the client at `peer`.
    pub async fn handle_from(
        &self,
        request: Request<Incoming>,
        peer: SocketAddr,
    ) -> Response<Body> {
        let removing = AccountRef::removed_by(request.method(), request.uri().path());
        let response = self.route(request, peer).await;
        // Whoever answered it: a removed account's prices stop at once.
        if let (Some(account), Some(prices)) = (removing, &self.prices)
            && response.status().is_success()
        {
            prices.forget(&account);
        }
        response
    }

    async fn route(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        if let Some(sign_in) = &self.sign_in
            && SignInRoutes::serves(request.method(), request.uri().path())
        {
            return sign_in.handle(request, peer).await;
        }
        if let Some(brokers) = &self.brokers
            && brokers.serves(request.method(), request.uri().path())
        {
            return brokers.handle(request, peer).await;
        }
        if let Some(backups) = &self.backups
            && BackupRoutes::serves(request.uri().path())
        {
            return backups.handle(request, peer).await;
        }
        if let Some(reports) = &self.reports
            && ReportRoutes::serves(request.uri().path())
        {
            return reports.handle(request, peer).await;
        }
        if let Some(updates) = &self.updates
            && UpdateRoutes::serves(request.uri().path())
        {
            return updates.handle(request, peer).await;
        }
        if let Some(erase) = &self.erase
            && EraseRoutes::serves(request.uri().path())
        {
            return erase.handle(request, peer).await;
        }
        if let Some(charges) = &self.charges
            && ChargeRoutes::serves(request.uri().path())
        {
            return charges.handle(request, peer).await;
        }
        if let Some(address) = &self.address
            && AddressRoutes::serves(request.uri().path())
        {
            return address.handle(request, peer).await;
        }
        if let Some(status) = &self.status
            && StatusRoutes::serves(request.uri().path())
        {
            return status.handle(request, peer).await;
        }
        if let Some(journal) = &self.journal
            && JournalRoutes::serves(request.uri().path())
        {
            return journal.handle(request, peer).await;
        }
        if let Some(engine) = &self.engine
            && EngineRoutes::serves(request.method(), request.uri().path())
        {
            return engine.handle(request, peer).await;
        }
        if let Some(recorder) = &self.recorder
            && RecorderRoutes::serves(request.method(), request.uri().path())
        {
            return recorder.handle(request, peer).await;
        }
        if let Some(history) = &self.history
            && HistoryRoutes::serves(request.method(), request.uri().path())
        {
            return history.handle(request, peer).await;
        }
        if let Some(daily) = &self.daily
            && DailyRoutes::serves(request.method(), request.uri().path())
        {
            return daily.handle(request, peer).await;
        }
        if let Some(charges) = &self.broker_charges
            && BrokerChargesRoutes::serves(request.method(), request.uri().path())
        {
            return charges.handle(request, peer).await;
        }
        if let Some(results) = &self.results
            && ResultsRoutes::serves(request.method(), request.uri().path())
        {
            return results.handle(request, peer).await;
        }
        if let Some(coming) = &self.coming
            && ComingRoutes::serves(request.method(), request.uri().path())
        {
            return coming.handle(request, peer).await;
        }
        if let Some(companies) = &self.companies
            && CompanyRoutes::serves(request.method(), request.uri().path())
        {
            return companies.handle(request, peer).await;
        }
        if let Some(brief) = &self.brief
            && BriefRoutes::serves(request.uri().path())
        {
            return brief.handle(request, peer).await;
        }
        if let Some(scan) = &self.scan
            && ScanRoutes::serves(request.method(), request.uri().path())
        {
            return scan.handle(request, peer).await;
        }
        if let Some(market) = &self.market
            && MarketRoutes::serves(request.method(), request.uri().path())
        {
            return market.handle(request, peer).await;
        }
        if let Some(arbitrage) = &self.arbitrage
            && ArbitrageRoutes::serves(request.method(), request.uri().path())
        {
            return arbitrage.handle(request, peer).await;
        }
        if let Some(flow) = &self.flow
            && FlowRoutes::serves(request.method(), request.uri().path())
        {
            return flow.handle(request, peer).await;
        }
        if let Some(alerts) = &self.price_alerts
            && AlertRoutes::serves(request.uri().path())
        {
            return alerts.handle(request, peer).await;
        }
        if let Some(crypto) = &self.crypto
            && CryptoRoutes::serves(request.method(), request.uri().path())
        {
            return crypto.handle(request, peer).await;
        }
        if let Some(tests) = &self.strategy_tests
            && StrategyTests::serves(request.uri().path())
        {
            return tests.handle(request, peer).await;
        }
        if let Some(agent) = &self.agent_runs
            && AgentRuns::serves(request.uri().path())
        {
            return agent.handle(request, peer).await;
        }
        if let Some(automation) = &self.automation
            && Automation::serves(request.uri().path())
        {
            return automation.handle(request, peer).await;
        }
        if let Some(models) = &self.ai_models
            && AiModels::serves(request.uri().path())
        {
            return models.handle(request, peer).await;
        }
        if let Some(runs) = &self.strategy_runs
            && StrategyRuns::serves(request.uri().path())
        {
            return runs.handle(request, peer).await;
        }
        if let Some(overnight) = &self.overnight
            && Overnight::serves(request.uri().path())
        {
            return overnight.handle(request, peer).await;
        }
        if let Some(listed) = &self.listed
            && listed.serves(request.method(), request.uri())
        {
            return listed.handle(request, peer).await;
        }
        if let Some(prices) = &self.prices
            && PriceService::serves(request.uri().path())
        {
            return prices
                .handle(
                    request.method(),
                    request.uri().path(),
                    request.uri().query(),
                    request.headers(),
                )
                .await;
        }
        reply::not_served(&request)
    }

    /// Serves connections on `listener` until `shutdown` turns true.
    pub async fn serve(self, listener: TcpListener, mut shutdown: watch::Receiver<bool>) {
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                _ = shutdown.changed() => return,
            };
            let Ok((stream, peer)) = accepted else {
                continue;
            };
            let _ = stream.set_nodelay(true);
            let host = self.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request| {
                    let host = host.clone();
                    async move { Ok::<_, Infallible>(host.handle_from(request, peer).await) }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades()
                    .await;
            });
        }
    }
}

/// Binds `addr`, refusing anything but a loopback address.
pub async fn bind_loopback(addr: SocketAddr) -> Result<TcpListener> {
    if !addr.ip().is_loopback() {
        return Err(anyhow!(
            "the host listens on loopback only; {addr} is not a loopback address"
        ));
    }
    TcpListener::bind(addr)
        .await
        .map_err(|error| anyhow!("could not listen on {addr}: {error}"))
}

/// Reads a whole response body; for tests.
pub async fn collect(body: Body) -> Result<bytes::Bytes> {
    Ok(body.collect().await?.to_bytes())
}
