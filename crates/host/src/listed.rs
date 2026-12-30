//! What NSE and BSE list today, for the desk and the engine: shares by code
//! or company, and each index's and share's futures and options.
//!
//! - `GET /api/v1/prices/shares?symbols=NSE:RELIANCE,BSE:INFY`: those shares,
//!   in the order asked for, without the ones not listed.
//! - `GET /api/v1/prices/shares?find=<text>`: the shares the text finds, the
//!   best first. A share carries the step its prices move in, and an NSE
//!   share its price band and surveillance measures ([`crate::nse_lists`]).
//! - `GET /api/v1/prices/instruments?underlying=RELIANCE`: the index or
//!   share itself, its nearest future and its nearest option expiry, or the
//!   one `&expiry=2026-12-29` names.
//!
//! The lists are Upstox's daily instrument files, which need no sign-in, so
//! no route here takes a broker account. They are downloaded when the host
//! starts and when a day's file is due, and each day's is kept beside its
//! recorded prices. The last one kept serves until the download is in.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange as VenueCode;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::market::Exchange;
use flinttrade_engine::session::{Session, session};
use flinttrade_feed::listed::{Listed, Share, Underlying, find};
use flinttrade_feed::model::InstrumentId;
use flinttrade_view::engine::{
    ListedDay, PriceContract, PriceFuture, PriceInstrument, PriceInstruments, PriceOptions,
};
use http::{Method, Request, Response, StatusCode, Uri};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::Date;

use crate::engine;
use crate::engine::contracts::{ContractFiles, keep, unpacked};
use crate::link::decode;
use crate::nse_lists::NseLists;
use crate::prices::hub::Clock;
use crate::prices::{INSTRUMENTS_PATH, query};
use crate::proxy::{self, Body};
use crate::recorder::Recorder;

/// The shares' path.
pub const SHARES_PATH: &str = "/api/v1/prices/shares";
/// The most shares one ask names.
pub const SHARES_MOST: usize = 100;
/// The longest text looked for, in characters.
const FIND_MOST: usize = 64;
/// How old a file's contracts are still given: an older one misses expiries
/// listed since. Shares are found in a file of any age.
const CONTRACTS_AGE: time::Duration = time::Duration::days(7);

/// A file, and the day it is for.
type Held = Option<(Date, Arc<Listed>)>;

/// The exchanges' lists, as last read.
#[derive(Debug, Default)]
pub struct ListedBook {
    nse: RwLock<Held>,
    bse: RwLock<Held>,
}

/// What looking for an underlying's contracts gave.
enum Contracts {
    Found(Box<PriceInstruments>),
    None,
    NotLoaded,
}

impl ListedBook {
    const fn slot(&self, exchange: Exchange) -> &RwLock<Held> {
        match exchange {
            Exchange::Nse => &self.nse,
            Exchange::Bse => &self.bse,
        }
    }

    fn held(&self, exchange: Exchange) -> Held {
        self.slot(exchange)
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn list(&self, exchange: Exchange) -> Option<Arc<Listed>> {
        self.held(exchange).map(|(_, listed)| listed)
    }

    /// The list, when it is new enough for its contracts.
    fn contracts_list(&self, exchange: Exchange, today: Date) -> Option<Arc<Listed>> {
        self.held(exchange)
            .filter(|(day, _)| today - *day <= CONTRACTS_AGE)
            .map(|(_, listed)| listed)
    }

    /// Takes `exchange`'s list of `day`, unless a later day's is held.
    pub fn load(&self, exchange: Exchange, day: Date, listed: Listed) {
        let mut held = self
            .slot(exchange)
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if held.as_ref().is_none_or(|(before, _)| *before <= day) {
            *held = Some((day, Arc::new(listed)));
        }
    }

    /// Reads the last files `recorder` kept, then downloads each day's and
    /// hands it to `recorder` to keep, forever.
    pub fn keep_loaded(
        self: &Arc<Self>,
        files: &ContractFiles,
        recorder: Option<&Arc<Recorder>>,
        clock: &Arc<dyn Clock>,
    ) {
        for exchange in Exchange::ALL {
            let book = Arc::clone(self);
            let files = files.clone();
            let recorder = recorder.cloned();
            let clock = Arc::clone(clock);
            tokio::spawn(async move {
                if let Some(recorder) = recorder.clone() {
                    let book = Arc::clone(&book);
                    let read =
                        tokio::task::spawn_blocking(move || book.load_kept(exchange, &recorder));
                    let _ = read.await;
                }
                keep(
                    files,
                    exchange.code().to_owned(),
                    clock,
                    |packed| Some((Listed::from_upstox(&unpacked(packed)?)?, packed.to_vec())),
                    move |day, (listed, packed)| {
                        book.load(exchange, day, listed);
                        if let Some(recorder) = recorder.clone() {
                            tokio::task::spawn_blocking(move || {
                                recorder.keep_contracts(day, exchange.code(), &packed);
                            });
                        }
                    },
                )
                .await;
            });
        }
    }

    /// The code NSE's files give the share with `isin`; `None` when NSE does
    /// not list it, or its list has not come.
    pub(crate) fn symbol_of(&self, isin: &str) -> Option<String> {
        self.list(Exchange::Nse)?
            .shares()
            .find(|share| share.instrument.token() == isin)
            .map(|share| share.symbol.clone())
    }

    /// A lasting name for `instrument`: its own id for a share or an index,
    /// and the contract's terms for a future or an option, whose token is
    /// used again. `None` when no list new enough has it.
    #[must_use]
    pub fn lasting_name(&self, instrument: &InstrumentId, today: Date) -> Option<String> {
        let exchange = match instrument.exchange() {
            VenueCode::Nse | VenueCode::Bse | VenueCode::NseIndex | VenueCode::BseIndex => {
                return Some(instrument.to_string());
            }
            VenueCode::Nfo => Exchange::Nse,
            VenueCode::Bfo => Exchange::Bse,
            _ => return None,
        };
        self.contracts_list(exchange, today)?
            .contract_name(instrument)
    }

    /// The step in rupees that prices of `instrument` move in today; `None`
    /// for an index, or when no list has it.
    pub(crate) fn price_step(&self, instrument: &InstrumentId) -> Option<Decimal> {
        let exchange = match instrument.exchange() {
            VenueCode::Nse | VenueCode::Nfo => Exchange::Nse,
            VenueCode::Bse | VenueCode::Bfo => Exchange::Bse,
            _ => return None,
        };
        self.list(exchange)?.price_step(instrument)
    }

    fn load_kept(&self, exchange: Exchange, recorder: &Recorder) {
        match recorder.store().newest_contracts(exchange.code()) {
            Ok(Some((day, packed))) => {
                if let Some(listed) = unpacked(&packed).and_then(|file| Listed::from_upstox(&file))
                {
                    self.load(exchange, day, listed);
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("flinttrade-host: kept contract file not read: {error}"),
        }
    }

    /// The nearest contracts on `symbol`, or its options of `expiry`: NSE's,
    /// or BSE's where NSE has none.
    fn contracts(&self, symbol: &str, today: Date, expiry: Option<Date>) -> Contracts {
        let mut missing = false;
        for exchange in Exchange::ALL {
            let Some(listed) = self.contracts_list(exchange, today) else {
                missing = true;
                continue;
            };
            if let Some(found) = listed
                .underlying(symbol)
                .and_then(|underlying| instruments(symbol, underlying, today, expiry))
            {
                return Contracts::Found(Box::new(found));
            }
        }
        if missing {
            Contracts::NotLoaded
        } else {
            Contracts::None
        }
    }
}

fn text(step: Option<Decimal>) -> Option<String> {
    step.map(|step| step.to_string())
}

fn instruments(
    symbol: &str,
    underlying: &Underlying,
    today: Date,
    expiry: Option<Date>,
) -> Option<PriceInstruments> {
    let (future, expiry, options) = underlying.contracts(today, expiry)?;
    Some(PriceInstruments {
        underlying: symbol.to_owned(),
        index: PriceInstrument {
            instrument: underlying.spot.to_string(),
        },
        future: PriceFuture {
            instrument: future.instrument.to_string(),
            expiry: future.expiry,
            lot_size: future.lot_size,
            price_step: text(future.price_step),
        },
        options: PriceOptions {
            expiry,
            lot_size: options.lot_size,
            expiries: underlying.expiries(today).map(ListedDay).collect(),
            contracts: options
                .contracts
                .iter()
                .map(|contract| PriceContract {
                    strike: contract.strike.to_string(),
                    kind: if contract.call { "CE" } else { "PE" }.to_owned(),
                    instrument: contract.instrument.to_string(),
                    price_step: text(contract.price_step),
                })
                .collect(),
        },
    })
}

/// The lists' routes.
#[derive(Clone)]
pub struct ListedRoutes {
    book: Arc<ListedBook>,
    nse: Arc<NseLists>,
    clock: Arc<dyn Clock>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for ListedRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListedRoutes").finish_non_exhaustive()
    }
}

/// `{"error": code}`, as the other price routes refuse.
pub(crate) fn refuse(status: StatusCode, code: &str) -> Answer {
    Answer::new(status, json!({ "error": code }))
}

pub(crate) fn success(data: &Value) -> Answer {
    Answer::new(StatusCode::OK, json!({"status": "ok", "data": data}))
}

/// The underlying a query names, in capitals; `None` when it does not read.
fn underlying(query_text: Option<&str>) -> Option<String> {
    query(query_text)?
        .get("underlying")
        .map_or_else(|| Some("NIFTY".to_owned()), |text| decode(text, true))
        .map(|name| name.trim().to_uppercase())
}

/// The option expiry a query names, if it names one; `Err` when it does not
/// read as `2026-12-29`.
fn expiry(query_text: Option<&str>) -> Result<Option<Date>, ()> {
    let named = query(query_text).ok_or(())?;
    let Some(text) = named.get("expiry") else {
        return Ok(None);
    };
    let day = serde_json::from_value(Value::from(text.as_str())).map(|ListedDay(day)| Some(day));
    day.map_err(|_| ())
}

impl ListedRoutes {
    /// The routes over `book` and NSE's daily lists, for the operator of the
    /// workspace at `root`.
    #[must_use]
    pub fn new(
        book: Arc<ListedBook>,
        nse: Arc<NseLists>,
        clock: Arc<dyn Clock>,
        root: &Path,
    ) -> Self {
        Self {
            book,
            nse,
            clock,
            verifier: Arc::new(engine::verifier(root)),
        }
    }

    /// Whether `method` on `uri` is answered here. NIFTY's contracts come
    /// from the user's broker while NSE's file is not in.
    #[must_use]
    pub fn serves(&self, method: &Method, uri: &Uri) -> bool {
        let today = self.clock.now().date();
        method == Method::GET
            && (uri.path() == SHARES_PATH
                || (uri.path() == INSTRUMENTS_PATH
                    && (underlying(uri.query()).as_deref() != Some("NIFTY")
                        || self.book.contracts_list(Exchange::Nse, today).is_some())))
    }

    /// Answers one of the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let routes = self.clone();
        // The session check reads files, so off the runtime.
        tokio::task::spawn_blocking(move || routes.answer(&request, query.as_deref()))
            .await
            .map_or_else(
                |_| proxy::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"),
                engine::answer,
            )
    }

    fn answer(&self, request: &flinttrade_engine::Request, query: Option<&str>) -> Answer {
        if !session(self.verifier.as_ref(), request)
            .is_some_and(|session| Session::is_full_session(&session))
        {
            return refuse(StatusCode::UNAUTHORIZED, "Unauthorized");
        }
        if request.path == SHARES_PATH {
            self.shares(query)
        } else {
            self.instruments(query)
        }
    }

    fn instruments(&self, query: Option<&str>) -> Answer {
        let Some(symbol) = underlying(query).filter(|name| !name.is_empty()) else {
            return refuse(StatusCode::BAD_REQUEST, "price_instruments_invalid");
        };
        let Ok(expiry) = expiry(query) else {
            return refuse(StatusCode::BAD_REQUEST, "price_instruments_invalid");
        };
        let today = self.clock.now().date();
        match self.book.contracts(&symbol, today, expiry) {
            Contracts::Found(found) => success(&json!(found)),
            Contracts::None => refuse(StatusCode::NOT_FOUND, "no_contracts"),
            Contracts::NotLoaded => refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "price_instruments_unavailable",
            ),
        }
    }

    fn shares(&self, text: Option<&str>) -> Answer {
        let invalid = || refuse(StatusCode::BAD_REQUEST, "price_shares_invalid");
        let unavailable = || refuse(StatusCode::SERVICE_UNAVAILABLE, "price_shares_unavailable");
        let Some(values) = query(text) else {
            return invalid();
        };
        match (values.get("symbols"), values.get("find")) {
            (Some(list), None) => {
                let Some(asked) = named(list) else {
                    return invalid();
                };
                let mut shares = Vec::new();
                for (exchange, symbol) in asked {
                    let Some(listed) = self.book.list(exchange) else {
                        return unavailable();
                    };
                    shares.extend(listed.share(&symbol).map(|share| self.shown(share)));
                }
                success(&json!({ "shares": shares }))
            }
            (None, Some(text)) => {
                let Some(text) = decode(text, true).filter(|t| t.chars().count() <= FIND_MOST)
                else {
                    return invalid();
                };
                let lists: Vec<_> = Exchange::ALL
                    .into_iter()
                    .filter_map(|exchange| self.book.list(exchange))
                    .collect();
                if lists.is_empty() {
                    return unavailable();
                }
                let found = find(lists.iter().map(Arc::as_ref), &text);
                let shares: Vec<_> = found.into_iter().map(|share| self.shown(share)).collect();
                success(&json!({ "shares": shares }))
            }
            _ => invalid(),
        }
    }

    fn shown(&self, share: &Share) -> Value {
        let exchange = share.instrument.exchange();
        let (band, surveillance) = if exchange == VenueCode::Nse {
            (
                self.nse.band(&share.symbol),
                self.nse.surveillance(&share.symbol),
            )
        } else {
            (Value::Null, Value::Null)
        };
        let mut shown = json!({
            "exchange": exchange.code(),
            "symbol": share.symbol,
            "company": share.company,
            "instrument": share.instrument.to_string(),
            "band": band,
            "surveillance": surveillance,
        });
        if let Some(step) = text(share.price_step) {
            shown["price_step"] = step.into();
        }
        shown
    }
}

/// The shares a comma-separated query value names, each `EXCHANGE:SYMBOL`;
/// `None` when one does not read, or there are none or too many.
pub(crate) fn named(list: &str) -> Option<Vec<(Exchange, String)>> {
    let shares = list
        .split(',')
        .map(|raw| {
            let text = decode(raw, true)?;
            let (exchange, symbol) = text.split_once(':')?;
            let exchange = Exchange::ALL.into_iter().find(|e| e.code() == exchange)?;
            (!symbol.trim().is_empty()).then(|| (exchange, symbol.to_owned()))
        })
        .collect::<Option<Vec<_>>>()?;
    (shares.len() <= SHARES_MOST).then_some(shares)
}
