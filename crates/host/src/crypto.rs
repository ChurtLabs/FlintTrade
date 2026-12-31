//! Delta Exchange India's perpetual futures and options, from its public
//! prices: no account is needed and nothing is sent that names one.
//!
//! `GET /api/v1/prices/crypto` lists the contracts that trade, the most traded
//! first, and with `on=<symbol>` adds what longs pay shorts at the next
//! funding time for that one. Prices are read when someone asks, or while the
//! Practice account holds a contract, and shared by every screen for a few
//! seconds. [`keep`] hands them to the engine, for the marks, the funding and
//! the liquidations of what is held.
//!
//! The rate of funding is a percent of the position's worth. The price list
//! may carry it; where it does not, it is the last candle of the exchange's
//! own `FUNDING:` series.
//!
//! `GET /api/v1/prices/crypto-options` lists the options on one coin that
//! expire on one day ([`options`]).

mod options;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{Perpetual, RUPEES_PER_DOLLAR, next_funding};
use flinttrade_core::practice::crypto_options::{CoinOption, OptionName};
use flinttrade_engine::crypto::CryptoPrices;
use flinttrade_engine::{Engine, Response as Answer};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::engine;
use crate::link::decode;
use crate::listed::{refuse, success};
use crate::local::SignedIn;
use crate::prices::hub::Clock;
use crate::prices::query;
use crate::proxy::Body;

/// The route's path.
pub const CRYPTO_PATH: &str = "/api/v1/prices/crypto";
/// The options' path.
pub const OPTIONS_PATH: &str = "/api/v1/prices/crypto-options";
/// Delta Exchange India's public address.
pub const DELTA_INDIA: &str = "https://api.india.delta.exchange";
/// How long prices serve before they are read again.
const FRESH: Duration = Duration::from_secs(4);
/// How old a price an order may be placed at.
const ORDER_FRESH: Duration = Duration::from_secs(2);
/// How long the contracts' terms, and a rate of funding, serve.
const TERMS_FRESH: Duration = Duration::from_mins(60);
const FUNDING_FRESH: Duration = Duration::from_mins(2);
/// How often what is held in Practice is marked.
const KEEP_EVERY: Duration = Duration::from_secs(5);
/// How long one ask may take.
const CALL_LIMIT: Duration = Duration::from_secs(5);
/// The most bytes read of one answer, and pages of the contracts.
const ANSWER_LIMIT: usize = 8 << 20;
const PAGES: usize = 10;
/// The usual time between two fundings.
const FUNDING_EVERY: i64 = 28_800;

/// The terms of one contract.
#[derive(Debug, Clone)]
struct Terms {
    coin: String,
    name: String,
    coins: Decimal,
    /// The step its prices move in, in dollars.
    price_step: Option<Decimal>,
    initial_pct: Decimal,
    maintenance_pct: Decimal,
    /// The position worth, in dollars, above which more margin is asked for.
    margin_grows_above: Option<Decimal>,
    funding_every: i64,
}

/// One contract as it stands.
#[derive(Debug, Clone)]
struct Now {
    mark: Decimal,
    last: Option<Decimal>,
    open: Option<Decimal>,
    high: Option<Decimal>,
    low: Option<Decimal>,
    turnover: Option<Decimal>,
    open_interest: Option<Decimal>,
    funding_pct: Option<Decimal>,
}

/// The terms of every contract, by its symbol.
type Contracts = Arc<HashMap<String, Terms>>;

struct Taken {
    read: Instant,
    at: IstDateTime,
    now: HashMap<String, Now>,
}

struct Shared {
    base: String,
    http: reqwest::Client,
    clock: Arc<dyn Clock>,
    runtime: Handle,
    terms: tokio::sync::Mutex<Option<(Instant, Contracts)>>,
    taken: tokio::sync::Mutex<Option<Arc<Taken>>>,
    funding: tokio::sync::Mutex<HashMap<String, (Instant, Option<Decimal>)>>,
    options: options::Read,
}

/// The exchange's perpetuals and options, read as they are needed.
#[derive(Clone)]
pub struct Perpetuals(Arc<Shared>);

impl std::fmt::Debug for Perpetuals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Perpetuals").finish_non_exhaustive()
    }
}

/// A number, sent as one or as text.
fn number(value: Option<&Value>) -> Option<Decimal> {
    let text = match value? {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    text.parse()
        .ok()
        .or_else(|| Decimal::from_scientific(&text).ok())
}

fn above_zero(value: Option<&Value>) -> Option<Decimal> {
    number(value).filter(|value| *value > Decimal::ZERO)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// The list in an answer that says it went well.
fn rows(answer: &Value) -> Option<&Vec<Value>> {
    (answer.get("success") == Some(&Value::Bool(true)))
        .then(|| answer.get("result")?.as_array())
        .flatten()
}

/// Whether a contract trades, is priced in dollars and worth its coins.
fn trades(product: &Value) -> bool {
    let is = |key: &str, wanted: &str| text(product.get(key)) == Some(wanted);
    is("state", "live")
        && is("trading_status", "operational")
        && is("notional_type", "vanilla")
        && product.get("is_quanto") != Some(&Value::Bool(true))
        && text(product.pointer("/quoting_asset/symbol")).is_some_and(|coin| coin == "USD")
}

/// The terms of a perpetual that trades; `None` for any other contract.
fn terms_of(product: &Value) -> Option<(String, Terms)> {
    let is = |key: &str, wanted: &str| text(product.get(key)) == Some(wanted);
    if !is("contract_type", "perpetual_futures") || !trades(product) {
        return None;
    }
    let symbol = text(product.get("symbol"))?.to_owned();
    let coin = text(product.get("contract_unit_currency"))?.to_owned();
    let named = text(product.pointer("/underlying_asset/name"));
    let every = product.pointer("/product_specs/rate_exchange_interval");
    Some((
        symbol,
        Terms {
            name: named.unwrap_or(&coin).to_owned(),
            coin,
            coins: above_zero(product.get("contract_value"))?,
            price_step: above_zero(product.get("tick_size")),
            initial_pct: above_zero(product.get("initial_margin"))?,
            maintenance_pct: above_zero(product.get("maintenance_margin"))?,
            margin_grows_above: above_zero(product.get("max_leverage_notional")),
            funding_every: every
                .and_then(Value::as_i64)
                .filter(|every| *every > 0)
                .unwrap_or(FUNDING_EVERY),
        },
    ))
}

fn now_of(ticker: &Value) -> Option<(String, Now)> {
    Some((
        text(ticker.get("symbol"))?.to_owned(),
        Now {
            mark: above_zero(ticker.get("mark_price"))?,
            last: above_zero(ticker.get("close")),
            open: above_zero(ticker.get("open")),
            high: above_zero(ticker.get("high")),
            low: above_zero(ticker.get("low")),
            turnover: number(ticker.get("turnover_usd")),
            open_interest: number(ticker.get("oi_value_usd")),
            funding_pct: number(ticker.get("funding_rate")),
        },
    ))
}

/// The change since a day ago, in percent.
fn change(now: &Now) -> Option<Decimal> {
    let (last, open) = (now.last?, now.open?);
    Some(((last - open) / open * Decimal::ONE_HUNDRED).round_dp(2))
}

impl Perpetuals {
    /// The exchange at `base` ([`DELTA_INDIA`]), asked on `runtime`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, clock: Arc<dyn Clock>, runtime: Handle) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            clock,
            runtime,
            terms: tokio::sync::Mutex::default(),
            taken: tokio::sync::Mutex::default(),
            funding: tokio::sync::Mutex::default(),
            options: options::Read::default(),
        })))
    }

    async fn ask(&self, path: &str) -> Option<Value> {
        let request = self
            .0
            .http
            .get(format!("{}{path}", self.0.base))
            .header(http::header::ACCEPT, "application/json");
        let mut response = request.send().await.ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if answer.len() + chunk.len() > ANSWER_LIMIT {
                return None;
            }
            answer.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&answer).ok()
    }

    /// Every contract's terms; the ones read before while they cannot be.
    async fn terms(&self) -> Option<Contracts> {
        let mut held = self.0.terms.lock().await;
        if let Some((read, terms)) = held.as_ref()
            && read.elapsed() < TERMS_FRESH
        {
            return Some(Arc::clone(terms));
        }
        if let Some(found) = self.listed("perpetual_futures", terms_of).await {
            *held = Some((Instant::now(), Arc::new(found.into_iter().collect())));
        }
        held.as_ref().map(|(_, terms)| Arc::clone(terms))
    }

    /// Every contract of `kinds` that `read` takes; `None` unless the whole
    /// list came.
    async fn listed<T>(&self, kinds: &str, read: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
        let mut found = Vec::new();
        let mut after = String::new();
        for _ in 0..PAGES {
            let path = format!("/v2/products?contract_types={kinds}&page_size=500{after}");
            let answer = self.ask(&path).await?;
            found.extend(rows(&answer).into_iter().flatten().filter_map(&read));
            match text(answer.pointer("/meta/after")).filter(|next| {
                next.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_=.".contains(&b))
            }) {
                Some(next) => after = format!("&after={next}"),
                None => return Some(found),
            }
        }
        None
    }

    /// Every contract's prices, no older than `fresh`.
    async fn take(&self, fresh: Duration) -> Option<Arc<Taken>> {
        let mut held = self.0.taken.lock().await;
        if let Some(taken) = held.as_ref()
            && taken.read.elapsed() < fresh
        {
            return Some(Arc::clone(taken));
        }
        let answer = self
            .ask("/v2/tickers?contract_types=perpetual_futures")
            .await?;
        let now: HashMap<_, _> = rows(&answer)?.iter().filter_map(now_of).collect();
        if now.is_empty() {
            return None;
        }
        let taken = Arc::new(Taken {
            read: Instant::now(),
            at: self.0.clock.now(),
            now,
        });
        *held = Some(Arc::clone(&taken));
        Some(taken)
    }

    /// What longs pay shorts at the next funding time, in percent.
    async fn funding(&self, symbol: &str, now: &Now) -> Option<Decimal> {
        if now.funding_pct.is_some() {
            return now.funding_pct;
        }
        let mut held = self.0.funding.lock().await;
        if let Some((read, rate)) = held.get(symbol)
            && read.elapsed() < FUNDING_FRESH
        {
            return *rate;
        }
        let end = self.0.clock.now().as_offset().unix_timestamp();
        let start = end - 6 * 3_600;
        let answer = self
            .ask(&format!(
                "/v2/history/candles?resolution=1h&symbol=FUNDING:{symbol}&start={start}&end={end}"
            ))
            .await;
        let rate = answer.as_ref().and_then(rows).and_then(|candles| {
            let last = candles
                .iter()
                .max_by_key(|candle| candle.get("time").and_then(Value::as_i64))?;
            number(last.get("close"))
        });
        held.insert(symbol.to_owned(), (Instant::now(), rate));
        rate
    }

    /// The mark price of `symbol` in dollars; `None` when it is not one that
    /// trades, or the exchange cannot be read.
    pub(crate) async fn mark(&self, symbol: &str) -> Option<Decimal> {
        Some(self.take(FRESH).await?.now.get(symbol)?.mark)
    }

    async fn one(&self, symbol: &str, fresh: Duration) -> Option<Perpetual> {
        let terms = self.terms().await?;
        let terms = terms.get(symbol)?;
        let taken = self.take(fresh).await?;
        let now = taken.now.get(symbol)?;
        Some(Perpetual {
            symbol: symbol.to_owned(),
            coins: terms.coins,
            mark: now.mark,
            price_step: terms.price_step,
            initial_pct: terms.initial_pct,
            maintenance_pct: terms.maintenance_pct,
            funding_pct: self.funding(symbol, now).await,
            funding_every: terms.funding_every,
        })
    }

    async fn answer(&self, on: Option<&str>) -> Answer {
        let (Some(terms), Some(taken)) = (self.terms().await, self.take(FRESH).await) else {
            return refuse(StatusCode::BAD_GATEWAY, "crypto_unavailable");
        };
        let mut found: Vec<(&String, &Terms, &Now)> = terms
            .iter()
            .filter_map(|(symbol, terms)| Some((symbol, terms, taken.now.get(symbol)?)))
            .collect();
        found.sort_by(|one, other| {
            other
                .2
                .turnover
                .cmp(&one.2.turnover)
                .then_with(|| one.0.cmp(other.0))
        });
        let mut contracts = Vec::new();
        for (symbol, terms, now) in found {
            let funding = if on == Some(symbol.as_str()) {
                self.funding(symbol, now).await
            } else {
                now.funding_pct
            };
            contracts.push(json!({
                "symbol": symbol,
                "coin": terms.coin,
                "name": terms.name,
                "coins": terms.coins,
                "mark": now.mark,
                "price_step": terms.price_step,
                "last": now.last,
                "change_percent": change(now),
                "high": now.high,
                "low": now.low,
                "turnover": now.turnover,
                "open_interest": now.open_interest,
                "initial_pct": terms.initial_pct,
                "maintenance_pct": terms.maintenance_pct,
                "margin_grows_above": terms.margin_grows_above,
                "funding_pct": funding,
                "funding_every": terms.funding_every,
                "next_funding": funding_at(taken.at, terms.funding_every),
            }));
        }
        success(&json!({
            "as_of": taken.at,
            "rupees_per_dollar": RUPEES_PER_DOLLAR,
            "contracts": contracts,
        }))
    }
}

fn funding_at(now: IstDateTime, every: i64) -> Option<IstDateTime> {
    IstDateTime::from_unix_millis(next_funding(now, every).checked_mul(1_000)?)
}

impl CryptoPrices for Perpetuals {
    fn perpetual(&self, symbol: &str) -> Option<Perpetual> {
        self.0.runtime.block_on(self.one(symbol, ORDER_FRESH))
    }

    fn option(&self, symbol: &str) -> Option<CoinOption> {
        let name = OptionName::read(symbol)?;
        self.0
            .runtime
            .block_on(self.option_now(symbol, &name, ORDER_FRESH))
    }
}

/// Hands `engine` the prices of what its Practice account holds, for as long
/// as the host runs. A read that fails is tried again at the next beat.
pub(crate) async fn keep(engine: Arc<Engine>, prices: Perpetuals) {
    let mut every = tokio::time::interval(KEEP_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        keep_options(&engine, &prices).await;
        let asked = Arc::clone(&engine);
        let held = tokio::task::spawn_blocking(move || asked.practice_perpetuals()).await;
        let held = held.unwrap_or_default();
        let mut found = Vec::new();
        for symbol in &held {
            found.extend(prices.one(symbol, FRESH).await);
        }
        if found.is_empty() && !held.is_empty() {
            continue;
        }
        let engine = Arc::clone(&engine);
        let _ = tokio::task::spawn_blocking(move || engine.on_crypto(&found)).await;
    }
}

/// The same for the options: the prices of what is held, and what the ones
/// that have expired paid once the exchange says it.
async fn keep_options(engine: &Arc<Engine>, prices: &Perpetuals) {
    let asked = Arc::clone(engine);
    let held = tokio::task::spawn_blocking(move || asked.practice_coin_options()).await;
    let held = held.unwrap_or_default();
    if held.is_empty() {
        return;
    }
    let (mut now, mut paid) = (Vec::new(), Vec::new());
    for symbol in held {
        let Some(name) = OptionName::read(&symbol) else {
            continue;
        };
        if name.settles_at() <= prices.0.clock.now() {
            let worth = prices.option_paid(&symbol, &name).await;
            paid.extend(worth.map(|worth| (symbol, worth)));
        } else {
            now.extend(prices.option_now(&symbol, &name, FRESH).await);
        }
    }
    let engine = Arc::clone(engine);
    let _ = tokio::task::spawn_blocking(move || engine.on_coin_options(&now, &paid)).await;
}

/// The routes.
#[derive(Clone)]
pub struct CryptoRoutes {
    prices: Perpetuals,
    signed_in: Arc<SignedIn>,
}

impl std::fmt::Debug for CryptoRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CryptoRoutes").finish_non_exhaustive()
    }
}

impl CryptoRoutes {
    /// `prices` for the operator of the workspace at `root`.
    #[must_use]
    pub fn new(prices: Perpetuals, root: &Path) -> Self {
        Self {
            prices,
            signed_in: Arc::new(SignedIn::new(root)),
        }
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && matches!(path, CRYPTO_PATH | OPTIONS_PATH)
    }

    /// Answers a route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let asked = request.uri().query().map(str::to_owned);
        let options = request.uri().path() == OPTIONS_PATH;
        if let Err(refused) = self.signed_in.read(request, peer).await {
            return *refused;
        }
        if options {
            return engine::answer(self.prices.options_answer(asked.as_deref()).await);
        }
        let on = query(asked.as_deref()).and_then(|mut values| {
            let on = match values.remove("on") {
                Some(raw) => Some(decode(&raw, true)?),
                None => None,
            };
            values.is_empty().then_some(on)
        });
        engine::answer(match on {
            Some(on) => self.prices.answer(on.as_deref()).await,
            None => refuse(StatusCode::BAD_REQUEST, "crypto_invalid"),
        })
    }
}
