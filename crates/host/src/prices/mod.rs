//! Live prices for the desk, from the broker's own feed run in the engine.
//!
//! The host runs the broker's market data client (Upstox's official SDK)
//! itself, with the account's access token, which it takes from Flask over
//! the private link ([`crate::link`]) and keeps in memory only. The desk
//! never sees the token or any broker type: it reads FlintTrade's common
//! price model as server-sent events.
//!
//! - `GET /api/v1/prices/stream?account=<adapter>/<account>&instruments=<ids>&detail=<last|greeks|depth>[&greeks=<ids>][&depth=<ids>]`:
//!   the stream. `instruments` is a comma-separated list of FlintTrade ids
//!   (`NFO:35000,NSE_INDEX:Nifty%2050`), at most
//!   [`flinttrade_view::engine::route::PRICE_STREAM_MOST`], each wanted at
//!   `detail`; the optional `greeks` and `depth` lists raise some of them
//!   to that detail ([`StreamAsk::parse`]). Every desk stream on one
//!   account shares one broker connection ([`hub`]), which holds each
//!   instrument at the most detail any stream wants it in.
//! - `GET /api/v1/prices/instruments?account=<adapter>/<account>&underlying=NIFTY`:
//!   the index, its nearest future and nearest option expiry's contracts,
//!   by FlintTrade's ids, from Flask's `feed-instruments`.
//!
//! Both need the desk's operator session, checked by Flask exactly as for
//! any account read (the session, `admin.accounts.read`, the account's
//! ACL): the host forwards the desk's session headers on the private link
//! before it answers. An open stream checks the session again every few
//! minutes and ends with `stopped: session_ended` once Flask refuses it.
//! Server-sent events, not a WebSocket: the stream only flows one way, a
//! hyper body can stream it with no upgrade or extra crate, and the proxy
//! already carries Flask's event streams the same way.

pub mod delta;
pub mod dhan;
pub mod greeks;
pub mod groww;
pub mod hub;
pub mod indmoney;
pub mod keys;
pub mod kotakneo;
pub mod socket;
pub mod source;
pub mod times;
pub mod tradesmart;
pub mod upstox;
pub mod wire;
pub mod zerodha;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use flinttrade_core::brokers::Broker;
use flinttrade_core::session::SpecialSession;
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_feed::subscribe::instrument_for;
use flinttrade_view::engine::route::PRICE_STREAM_MOST;
use flinttrade_view::engine::{
    Answer, FeedInstruments, FeedState, FeedStatus, PriceContract, PriceFuture, PriceInstrument,
    PriceInstruments, PriceOptions, StopReason,
};
use http::{HeaderMap, HeaderValue, Method, Response, StatusCode};
use http_body_util::BodyExt as _;
use http_body_util::channel::Channel;
use hyper::body::Frame;

use self::delta::{DELTA_SOCKET, DeltaFeed};
use self::dhan::{DHAN_DEPTH_SOCKET, DHAN_SOCKET, DhanFeed};
use self::greeks::Chains;
use self::groww::{GROWW_PASS, GROWW_SOCKET, GrowwFeed};
use self::hub::{Clock, Hub, HubConfig};
use self::indmoney::{INDMONEY_SOCKET, IndMoneyFeed};
use self::kotakneo::{KOTAK_SOCKET, KotakNeoFeed};
use self::socket::Pace;
use self::source::{Feeds, SharedConnector, Unfit};
use self::tradesmart::{TRADESMART_SOCKET, TradeSmartFeed};
use self::upstox::{UpstoxConnector, UpstoxFeed};
use self::zerodha::ZerodhaFeed;
use crate::brokers::names::Names;
use crate::link::{AccessToken, AccountRef, DeskSession, EngineLink, LinkRefusal, decode};
use crate::proxy::{self, Body};
use crate::recorder::Recorder;

/// The stream's path.
pub const STREAM_PATH: &str = "/api/v1/prices/stream";
/// The instruments' path.
pub const INSTRUMENTS_PATH: &str = "/api/v1/prices/instruments";

/// How often the recorder looks for an account signed in or renewed.
const SESSIONS_LOOK: Duration = Duration::from_secs(10);

/// How the price service behaves.
#[derive(Debug, Clone)]
pub struct ServiceConfig {
    /// How often an idle stream gets a keep-alive comment.
    pub keep_alive: Duration,
    /// How often an open stream's session is checked again.
    pub recheck: Duration,
    /// Each account's hub.
    pub hub: HubConfig,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            keep_alive: Duration::from_secs(15),
            recheck: Duration::from_secs(300),
            hub: HubConfig::default(),
        }
    }
}

/// The price routes and one hub per broker account.
pub struct PriceService {
    link: Arc<dyn EngineLink>,
    feeds: Feeds,
    clock: Arc<dyn Clock>,
    config: ServiceConfig,
    hubs: Mutex<BTreeMap<AccountRef, Arc<Hub>>>,
    recorder: OnceLock<Arc<Recorder>>,
    chains: OnceLock<Chains>,
    announced: Mutex<Vec<SpecialSession>>,
}

impl std::fmt::Debug for PriceService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PriceService").finish_non_exhaustive()
    }
}

/// Every broker FlintTrade takes live prices from, at its own address, each
/// naming instruments by the day's files in `names`.
#[must_use]
pub fn every_feed(names: &Names, clock: &Arc<dyn Clock>) -> Feeds {
    let named = |broker| keys::feed_names(names.clone(), broker);
    UpstoxFeed::only(Arc::new(UpstoxConnector::default()))
        .with(
            Broker::Zerodha.code(),
            Arc::new(ZerodhaFeed::new(named(Broker::Zerodha), Arc::clone(clock))),
        )
        .with(
            Broker::TradeSmart.code(),
            Arc::new(TradeSmartFeed::new(
                TRADESMART_SOCKET,
                named(Broker::TradeSmart),
                Arc::clone(clock),
                Pace::default(),
            )),
        )
        .with(
            Broker::Delta.code(),
            Arc::new(DeltaFeed::new(
                DELTA_SOCKET,
                named(Broker::Delta),
                Arc::clone(clock),
                Pace::default(),
            )),
        )
        .with(
            Broker::Dhan.code(),
            Arc::new(DhanFeed::new(
                DHAN_SOCKET,
                DHAN_DEPTH_SOCKET,
                named(Broker::Dhan),
                Arc::clone(clock),
                Pace::default(),
            )),
        )
        .with(
            Broker::Groww.code(),
            Arc::new(GrowwFeed::new(
                GROWW_SOCKET,
                GROWW_PASS,
                named(Broker::Groww),
                Arc::clone(clock),
                Pace::default(),
            )),
        )
        .with(
            Broker::IndMoney.code(),
            Arc::new(IndMoneyFeed::new(
                INDMONEY_SOCKET,
                named(Broker::IndMoney),
                Arc::clone(clock),
                Pace::default(),
            )),
        )
        .with(
            Broker::KotakNeo.code(),
            Arc::new(KotakNeoFeed::new(
                KOTAK_SOCKET,
                named(Broker::KotakNeo),
                Arc::clone(clock),
                Pace::default(),
            )),
        )
}

/// A JSON answer that is never cached.
fn json(status: StatusCode, body: &impl serde::Serialize) -> Response<Body> {
    let text = serde_json::to_vec(body).unwrap_or_default();
    let mut response = Response::new(proxy::full(Bytes::from(text)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

/// `{"error": code}` with `status`.
fn refuse(status: StatusCode, code: &str) -> Response<Body> {
    json(status, &serde_json::json!({ "error": code }))
}

/// The desk's answer for a refused private call: Flask's status and code,
/// never its other words.
fn refused(refusal: &LinkRefusal) -> Response<Body> {
    match refusal {
        LinkRefusal::Refused { status, code } => {
            let status = StatusCode::from_u16(*status)
                .ok()
                .filter(|s| s.is_client_error())
                .unwrap_or(StatusCode::BAD_GATEWAY);
            match code {
                Some(code) => refuse(status, code),
                None if status == StatusCode::UNAUTHORIZED => {
                    proxy::json_error(status, "Unauthorized")
                }
                None => refuse(status, "account_read_unavailable"),
            }
        }
        LinkRefusal::Unreachable => proxy::bad_gateway(),
    }
}

/// The query's values by name, decoded; `None` for a value that is not.
pub(crate) fn query(text: Option<&str>) -> Option<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for pair in text
        .unwrap_or("")
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let name = decode(name, true)?;
        if values.contains_key(&name) {
            return None;
        }
        values.insert(name, value.to_owned());
    }
    Some(values)
}

/// What a stream asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamAsk {
    /// The broker account.
    pub account: AccountRef,
    /// Each instrument and the detail wanted.
    pub wants: BTreeMap<InstrumentId, Detail>,
}

impl StreamAsk {
    /// Reads the stream's query; `None` when the account, an instrument or
    /// the detail cannot be read, or there are none or too many instruments.
    ///
    /// Every instrument of `instruments` is wanted at `detail` (`last` when
    /// it is left out). The optional `greeks` and `depth` lists raise the
    /// instruments they name to that detail, so one stream can carry the
    /// option chain's strikes with their Greeks and a depth widget's
    /// instrument with its five levels beside everything else at `last`.
    /// Each instrument they name must be one of `instruments`, so the
    /// stream's count stays that of `instruments`; a list naming any other,
    /// or one that is empty or does not read, refuses the whole ask.
    #[must_use]
    pub fn parse(text: Option<&str>) -> Option<Self> {
        let values = query(text)?;
        let account = AccountRef::parse(&decode(values.get("account")?, true)?)?;
        let detail = match values.get("detail") {
            Some(code) => Detail::from_code(&decode(code, true)?)?,
            None => Detail::Last,
        };
        let mut wants = BTreeMap::new();
        for instrument in ids(values.get("instruments")?)? {
            wants.insert(instrument, detail);
        }
        if wants.is_empty() || wants.len() > PRICE_STREAM_MOST {
            return None;
        }
        for raised in [Detail::Greeks, Detail::Depth] {
            let Some(list) = values.get(raised.code()) else {
                continue;
            };
            for instrument in ids(list)? {
                let held = wants.get_mut(&instrument)?;
                *held = (*held).max(raised);
            }
        }
        Some(Self { account, wants })
    }
}

/// The instruments a comma-separated query value names; `None` when one
/// does not read.
fn ids(list: &str) -> Option<Vec<InstrumentId>> {
    list.split(',')
        .map(|raw| decode(raw, true)?.parse().ok())
        .collect()
}

/// Ends a stream's place in its hub when the stream's task ends.
struct Leave {
    hub: Arc<Hub>,
    id: u64,
}

impl Drop for Leave {
    fn drop(&mut self) {
        self.hub.detach(self.id);
    }
}

impl PriceService {
    /// A service that checks sessions over `link` and opens broker
    /// connections with `feeds`.
    #[must_use]
    pub fn new(
        link: Arc<dyn EngineLink>,
        feeds: Feeds,
        clock: Arc<dyn Clock>,
        config: ServiceConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            link,
            feeds,
            clock,
            config,
            hubs: Mutex::new(BTreeMap::new()),
            recorder: OnceLock::new(),
            chains: OnceLock::new(),
            announced: Mutex::default(),
        })
    }

    /// Records every account's feed with `recorder`. Set once, before
    /// the first stream.
    pub fn record_with(&self, recorder: Arc<Recorder>) {
        let _ = self.recorder.set(recorder);
    }

    /// Works out the Greeks of options, found by `chains`, for the brokers
    /// that give none. Set once, before the first stream.
    pub fn work_out_greeks(&self, chains: Chains) {
        let _ = self.chains.set(chains);
    }

    /// Keeps the accounts signed in to here on the feed, forever, so that
    /// the recorder has prices with no desk open and no engine running.
    pub async fn keep_recording(self: Arc<Self>) {
        loop {
            self.open_kept().await;
            tokio::time::sleep(SESSIONS_LOOK).await;
        }
    }

    /// Has every account's feed, now and later, open for the special sessions
    /// `announced` by the exchanges.
    pub fn set_announced(&self, announced: &[SpecialSession]) {
        *self
            .announced
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = announced.to_vec();
        for (_, hub) in self.hubs() {
            hub.set_announced(announced);
        }
    }

    /// Has every feed look again at what is wanted of it.
    pub fn reconcile(&self) {
        for (_, hub) in self.hubs() {
            hub.reconcile();
        }
    }

    /// Ends the feed of `account`, which the user removed.
    pub fn forget(&self, account: &AccountRef) {
        let hub = self
            .hubs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(account);
        if let Some(hub) = hub {
            hub.end();
        }
    }

    /// Whether `path` is one of the price routes.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == STREAM_PATH || path == INSTRUMENTS_PATH
    }

    /// Answers a price route.
    pub async fn handle(
        self: &Arc<Self>,
        method: &Method,
        path: &str,
        query: Option<&str>,
        headers: &HeaderMap,
    ) -> Response<Body> {
        if method != Method::GET {
            return proxy::json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let Some(desk) = DeskSession::from_headers(headers) else {
            return proxy::json_error(StatusCode::UNAUTHORIZED, "Unauthorized");
        };
        if path == STREAM_PATH {
            self.stream(desk, query).await
        } else {
            self.instruments(desk, query).await
        }
    }

    /// The hub of `account`, if a stream opened one.
    #[must_use]
    pub fn hub(&self, account: &AccountRef) -> Option<Arc<Hub>> {
        self.hubs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(account)
            .cloned()
    }

    /// Every hub a stream opened, by account.
    #[must_use]
    pub fn hubs(&self) -> Vec<(AccountRef, Arc<Hub>)> {
        self.hubs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(account, hub)| (account.clone(), Arc::clone(hub)))
            .collect()
    }

    /// The token of an account at the broker `adapter` that is signed in, for
    /// a read-only question to that broker.
    #[must_use]
    pub fn token_at(&self, adapter: &str) -> Option<AccessToken> {
        self.hubs()
            .into_iter()
            .filter(|(account, _)| account.adapter == adapter)
            .find_map(|(_, hub)| hub.usable_token())
    }

    /// The token of `account`, when it is signed in, for a read-only question
    /// about that account alone.
    #[must_use]
    pub fn token_of(&self, account: &AccountRef) -> Option<AccessToken> {
        self.hubs()
            .into_iter()
            .find(|(held, _)| held == account)
            .and_then(|(_, hub)| hub.usable_token())
    }

    /// Brings in the sign-ins the host keeps, so that its own work (resting
    /// orders, margins, closing prices) has prices with no desk open.
    /// An account that is signed in there no more loses its prices.
    pub async fn open_kept(&self) {
        let Some(kept) = self.link.kept_sessions().await else {
            return;
        };
        for (account, hub) in self.hubs() {
            if !kept.iter().any(|(held, _)| *held == account) {
                hub.release();
            }
        }
        for (account, credential) in kept {
            if let Some(connector) = self.feeds.of(&account.adapter) {
                self.hub_for(&account, connector).refresh(credential);
            }
        }
    }

    fn hub_for(&self, account: &AccountRef, connector: &SharedConnector) -> Arc<Hub> {
        let mut hubs = self
            .hubs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(hubs.entry(account.clone()).or_insert_with(|| {
            let hub = Hub::new(
                Arc::clone(connector),
                Arc::clone(&self.clock),
                self.config.hub.clone(),
            );
            if let Some(recorder) = self.recorder.get() {
                hub.record(recorder.feed(&account.adapter));
            }
            if let Some(chains) = self.chains.get() {
                hub.work_out_greeks(Arc::clone(chains));
            }
            let announced = self
                .announced
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !announced.is_empty() {
                hub.set_announced(&announced);
            }
            hub
        }))
    }

    async fn stream(self: &Arc<Self>, desk: DeskSession, query: Option<&str>) -> Response<Body> {
        let Some(ask) = StreamAsk::parse(query) else {
            return refuse(StatusCode::BAD_REQUEST, "price_stream_invalid");
        };
        let credential = match self.link.feed_session(&desk, &ask.account).await {
            Ok(credential) => credential,
            Err(refusal) => return refused(&refusal),
        };
        let Some(connector) = self.feeds.of(&ask.account.adapter) else {
            return refuse(StatusCode::CONFLICT, "account_read_unsupported");
        };
        let hub = self.hub_for(&ask.account, connector);
        let attached = match hub.attach(ask.wants, credential) {
            Ok(attached) => attached,
            Err(Unfit::OverLimit) => {
                return refuse(StatusCode::CONFLICT, "price_stream_over_limit");
            }
            Err(Unfit::Unsupported(_)) => {
                return refuse(StatusCode::BAD_REQUEST, "price_stream_invalid");
            }
        };

        let (mut sender, body) = Channel::<Bytes, hyper::Error>::new(64);
        let leave = Leave {
            hub: Arc::clone(&hub),
            id: attached.id,
        };
        let service = Arc::clone(self);
        let account = ask.account;
        let mut messages = attached.messages;
        tokio::spawn(async move {
            let _leave = leave;
            let mut keep_alive = tokio::time::interval(service.config.keep_alive);
            keep_alive.tick().await;
            let mut recheck = tokio::time::interval(service.config.recheck);
            recheck.tick().await;
            loop {
                tokio::select! {
                    message = messages.recv() => {
                        let Some(message) = message else { break };
                        if sender.send(Frame::data(message)).await.is_err() {
                            break;
                        }
                    }
                    _ = keep_alive.tick() => {
                        if sender.send(Frame::data(Bytes::from_static(wire::KEEP_ALIVE))).await.is_err() {
                            break;
                        }
                    }
                    _ = recheck.tick() => {
                        match service.link.feed_session(&desk, &account).await {
                            Ok(credential) => hub.refresh(credential),
                            Err(refusal) if refusal.is_session() => {
                                let ended = FeedStatus {
                                    state: FeedState::Stopped,
                                    reason: Some(StopReason::SessionEnded),
                                    attempt: None,
                                    next_open: None,
                                };
                                let _ = sender.send(Frame::data(wire::sse(&wire::status(&ended)))).await;
                                break;
                            }
                            Err(_) => {}
                        }
                    }
                }
            }
        });

        let mut response = Response::new(body.boxed());
        let headers = response.headers_mut();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        );
        headers.insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        );
        headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
        response
    }

    async fn instruments(&self, desk: DeskSession, query: Option<&str>) -> Response<Body> {
        let ask = self::query(query).and_then(|values| {
            let account = AccountRef::parse(&decode(values.get("account")?, true)?)?;
            let underlying = match values.get("underlying") {
                Some(text) => decode(text, true)?,
                None => "NIFTY".to_owned(),
            };
            Some((account, underlying))
        });
        let Some((account, underlying)) = ask else {
            return refuse(StatusCode::BAD_REQUEST, "account_read_invalid");
        };
        let body = match self
            .link
            .feed_instruments(&desk, &account, &underlying)
            .await
        {
            Ok(body) => body,
            Err(refusal) => return refused(&refusal),
        };
        match serde_json::from_slice::<Answer<FeedInstruments>>(&body)
            .ok()
            .and_then(|answer| by_id(&answer.data))
        {
            Some(book) => json(
                StatusCode::OK,
                &Answer {
                    status: "ok".to_owned(),
                    data: book,
                },
            ),
            None => refuse(StatusCode::CONFLICT, "account_read_unavailable"),
        }
    }
}

/// The instruments by FlintTrade's ids; `None` if any key does not read.
#[must_use]
pub fn by_id(book: &FeedInstruments) -> Option<PriceInstruments> {
    let id = |key: &str| instrument_for(key).ok().map(|id| id.to_string());
    Some(PriceInstruments {
        underlying: book.underlying.clone(),
        index: PriceInstrument {
            instrument: id(&book.index.instrument_key)?,
        },
        future: PriceFuture {
            instrument: id(&book.future.instrument_key)?,
            expiry: book.future.expiry,
            lot_size: book.future.lot_size,
            price_step: None,
        },
        later_futures: Vec::new(),
        options: PriceOptions {
            expiry: book.options.expiry,
            lot_size: book.options.lot_size,
            expiries: Vec::new(),
            contracts: book
                .options
                .contracts
                .iter()
                .map(|contract| {
                    Some(PriceContract {
                        strike: contract.strike.clone(),
                        kind: contract.kind.clone(),
                        instrument: id(&contract.instrument_key)?,
                        price_step: None,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_stream_ask() {
        let ask = StreamAsk::parse(Some(
            "account=upstox%2Fmain&instruments=NFO:35000,NSE_INDEX:Nifty%2050&detail=depth",
        ))
        .expect("ask");
        assert_eq!(ask.account.to_string(), "upstox/main");
        assert_eq!(
            ask.wants
                .iter()
                .map(|(id, detail)| (id.to_string(), *detail))
                .collect::<Vec<_>>(),
            [
                ("NFO:35000".to_owned(), Detail::Depth),
                ("NSE_INDEX:Nifty 50".to_owned(), Detail::Depth),
            ]
        );
        let plain = StreamAsk::parse(Some("account=upstox/main&instruments=NFO:1")).expect("ask");
        assert_eq!(plain.wants.values().next(), Some(&Detail::Last));
        for bad in [
            None,
            Some(""),
            Some("account=upstox/main"),
            Some("instruments=NFO:1"),
            Some("account=upstox/main&instruments="),
            Some("account=upstox/main&instruments=NFO:1&detail=full"),
            Some("account=upstox/main&instruments=XX:1"),
            Some("account=upstox/main&instruments=NFO:1&instruments=NFO:2"),
            Some("account=upstox&instruments=NFO:1"),
        ] {
            assert!(StreamAsk::parse(bad).is_none(), "{bad:?}");
        }
        let many: Vec<String> = (0..=PRICE_STREAM_MOST)
            .map(|i| format!("NFO:{i}"))
            .collect();
        let text = format!("account=upstox/main&instruments={}", many.join(","));
        assert!(StreamAsk::parse(Some(&text)).is_none());
    }

    #[test]
    fn reads_each_instruments_own_detail() {
        let ask = StreamAsk::parse(Some(
            "account=upstox%2Fmain&instruments=NFO:1,NFO:2,NFO:3,NSE_INDEX:Nifty%2050\
             &detail=last&greeks=NFO:1,NFO:2&depth=NFO:2,NFO:3",
        ))
        .expect("ask");
        assert_eq!(
            ask.wants
                .iter()
                .map(|(id, detail)| (id.to_string(), *detail))
                .collect::<Vec<_>>(),
            [
                ("NFO:1".to_owned(), Detail::Greeks),
                // Named in both: the most detail.
                ("NFO:2".to_owned(), Detail::Depth),
                ("NFO:3".to_owned(), Detail::Depth),
                ("NSE_INDEX:Nifty 50".to_owned(), Detail::Last),
            ]
        );
        // A list never lowers the stream's own detail.
        let deep = StreamAsk::parse(Some(
            "account=upstox/main&instruments=NFO:1&detail=depth&greeks=NFO:1",
        ))
        .expect("ask");
        assert_eq!(deep.wants.values().next(), Some(&Detail::Depth));
        for bad in [
            // Not among the instruments.
            "account=upstox/main&instruments=NFO:1&greeks=NFO:2",
            "account=upstox/main&instruments=NFO:1&depth=NFO:1,NFO:2",
            // Empty, or not an id.
            "account=upstox/main&instruments=NFO:1&greeks=",
            "account=upstox/main&instruments=NFO:1&depth=XX:1",
            // Named twice.
            "account=upstox/main&instruments=NFO:1&greeks=NFO:1&greeks=NFO:1",
        ] {
            assert!(StreamAsk::parse(Some(bad)).is_none(), "{bad:?}");
        }
        // The count is the instruments', however many are raised.
        let many: Vec<String> = (0..PRICE_STREAM_MOST).map(|i| format!("NFO:{i}")).collect();
        let text = format!(
            "account=upstox/main&instruments={all}&greeks={all}&depth={all}",
            all = many.join(",")
        );
        let full = StreamAsk::parse(Some(&text)).expect("at the most");
        assert!(full.wants.values().all(|detail| *detail == Detail::Depth));
    }
}
