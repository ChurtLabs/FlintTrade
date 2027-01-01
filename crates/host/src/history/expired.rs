//! Past candles of futures and options that have expired.
//!
//! `GET /api/v1/prices/history?contract=NFO:NIFTY:2026-11-24:26000:CE&…`
//! names a contract by what it was, as its broker's number belongs to another
//! one by now. Its candles are kept under the same name as while it traded,
//! so days downloaded then are not asked for again.
//! `GET /api/v1/prices/expired?underlying=NFO:NIFTY` lists the days its
//! contracts expired on, and with `&expiry=` the contracts of one of them.
//!
//! Upstox gives these, for the last six months, to an account with its Plus
//! plan that is signed in. Days already kept need neither.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use flinttrade_core::Decimal;
use flinttrade_core::history::chunks::date_chunks;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::history::{Length, encoded_key};
use flinttrade_feed::model::InstrumentId;
use http::StatusCode;
use serde_json::{Value, json};
use time::Date;
use time::format_description::well_known::Iso8601;

use super::{Ask, DAILY_DAYS, Fault, History, MINUTE_DAYS, PACE};
use crate::link::{AccessToken, decode};
use crate::listed::ListedBook;
use crate::prices::query;
use crate::upstox::{Upstox, number};

const EXPIRED: &str = "/v2/expired-instruments";
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 16 << 20;
/// The most expiries whose contracts are remembered.
const REMEMBERED: usize = 64;
/// Days in one ask for one-minute candles.
const MINUTE_PART: i64 = 28;
/// Days in one ask for daily candles.
const DAILY_PART: i64 = 365;

/// What a contract is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Future,
    Option { strike: Decimal, put: bool },
}

impl Kind {
    fn read(code: &str, strike: Option<Decimal>) -> Option<Self> {
        match (code, strike) {
            ("FUT", None) => Some(Self::Future),
            ("CE" | "PE", Some(strike)) if strike > Decimal::ZERO => Some(Self::Option {
                strike: strike.normalize(),
                put: code == "PE",
            }),
            _ => None,
        }
    }
}

/// What a future or option is on, as `NFO:NIFTY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Underlying {
    pub(super) venue: &'static str,
    pub(super) symbol: String,
}

impl Underlying {
    /// Reads `NFO:NIFTY`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (venue, symbol) = text.split_once(':')?;
        Self::read(venue, symbol)
    }

    /// Where its contracts trade, and its symbol.
    pub(crate) fn parts(&self) -> (&'static str, &str) {
        (self.venue, &self.symbol)
    }

    fn read(venue: &str, symbol: &str) -> Option<Self> {
        let venue = ["NFO", "BFO"].into_iter().find(|known| *known == venue)?;
        let named =
            |byte: u8| byte.is_ascii_uppercase() || byte.is_ascii_digit() || b"&-".contains(&byte);
        (!symbol.is_empty() && symbol.bytes().all(named)).then(|| Self {
            venue,
            symbol: symbol.to_owned(),
        })
    }

    /// The instrument it is, by today's lists.
    pub(crate) fn instrument(&self, book: &ListedBook) -> Option<InstrumentId> {
        let exchange = if self.venue == "NFO" {
            Exchange::Nse
        } else {
            Exchange::Bse
        };
        let listed = book.list(exchange)?;
        listed
            .underlying(&self.symbol)
            .map(|underlying| &underlying.spot)
            .or_else(|| listed.index(&self.symbol))
            .or_else(|| listed.share(&self.symbol).map(|share| &share.instrument))
            .cloned()
    }
}

impl std::fmt::Display for Underlying {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.venue, self.symbol)
    }
}

/// An expired contract, by what it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Contract {
    pub(super) on: Underlying,
    pub(super) expiry: Date,
    pub(super) kind: Kind,
}

impl Contract {
    /// Reads the name [`ListedBook::lasting_name`] gives one.
    pub(super) fn read(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let on = Underlying::read(parts.next()?, parts.next()?)?;
        let expiry = Date::parse(parts.next()?, &Iso8601::DATE).ok()?;
        let (strike, code) = match (parts.next()?, parts.next()) {
            (code, None) => (None, code),
            (strike, Some(code)) => (Some(strike.parse().ok()?), code),
        };
        let kind = Kind::read(code, strike)?;
        parts.next().is_none().then_some(Self { on, expiry, kind })
    }

    /// The contract `text` asks for, and the days and length of its candles.
    /// The days end with the one it expired on.
    pub(super) fn ask(text: Option<&str>, today: Date) -> Option<(Self, Length, (Date, Date))> {
        let values = query(text)?;
        if values.contains_key("instrument") {
            return None;
        }
        let contract = Self::read(&decode(values.get("contract")?, true)?)?;
        let (length, from, to) = Ask::days(&values)?;
        let to = to.min(contract.expiry);
        let most = match length {
            Length::Minute => MINUTE_DAYS,
            Length::Day => DAILY_DAYS,
        };
        let fits = contract.expiry < today && from <= to && (to - from).whole_days() < most;
        fits.then_some((contract, length, (from, to)))
    }
}

/// The name [`ListedBook::lasting_name`] gave it while it traded.
impl std::fmt::Display for Contract {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:", self.on, self.expiry)?;
        match self.kind {
            Kind::Future => f.write_str("FUT"),
            Kind::Option { strike, put } => {
                write!(f, "{strike}:{}", if put { "PE" } else { "CE" })
            }
        }
    }
}

/// One contract as Upstox lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Known {
    pub(super) kind: Kind,
    /// Upstox's key, ready for a path.
    key: String,
    pub(super) lot_size: u32,
}

impl Known {
    fn read(row: &Value, expiry: Date) -> Option<Self> {
        let text = |name: &str| row.get(name)?.as_str();
        if text("expiry")? != expiry.to_string() {
            return None;
        }
        let kind = text("instrument_type")?;
        let strike = match kind {
            "FUT" => None,
            _ => Some(number(row.get("strike_price")?)?),
        };
        let key = text("instrument_key")?;
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_|-".contains(&byte);
        if key.is_empty() || !key.bytes().all(plain) {
            return None;
        }
        Some(Self {
            kind: Kind::read(kind, strike)?,
            key: key.replace('|', "%7C"),
            lot_size: u32::try_from(row.get("lot_size")?.as_u64()?).ok()?,
        })
    }
}

type Group = (String, Date, bool);

/// Upstox's expired contracts, with an account that is signed in.
pub(super) struct Expired {
    upstox: Upstox,
    /// The contracts of an expiry, which change no more.
    known: Mutex<HashMap<Group, Arc<Vec<Known>>>>,
}

impl Expired {
    pub(super) fn new(upstox: Upstox) -> Self {
        Self {
            upstox,
            known: Mutex::default(),
        }
    }

    async fn get(&self, path: &str, token: &AccessToken) -> Result<Vec<u8>, Fault> {
        let answer = self.upstox.ask(path, token, ANSWER_LIMIT).await;
        tokio::time::sleep(PACE).await;
        answer.map_err(|status| match status {
            // The sign-in itself is refused with 401.
            Some(StatusCode::FORBIDDEN) => Fault::Plan,
            Some(StatusCode::UNAUTHORIZED) => Fault::SignIn,
            Some(StatusCode::TOO_MANY_REQUESTS) => Fault::TooMany,
            Some(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND) => Fault::Unknown,
            _ => Fault::Unavailable,
        })
    }

    /// The rows of the answer to `path`; none when Upstox knows of none.
    async fn rows(&self, path: &str, token: &AccessToken) -> Result<Vec<Value>, Fault> {
        let answer = match self.get(path, token).await {
            Err(Fault::Unknown) => return Ok(Vec::new()),
            answer => answer?,
        };
        let answer: Value = serde_json::from_slice(&answer).map_err(|_| Fault::Unavailable)?;
        if answer["status"] != "success" {
            return Err(Fault::Unavailable);
        }
        answer["data"].as_array().cloned().ok_or(Fault::Unavailable)
    }

    /// The days before `today` that contracts on `on` expired on.
    async fn days(
        &self,
        on: &InstrumentId,
        today: Date,
        token: &AccessToken,
    ) -> Result<Vec<Date>, Fault> {
        let key = encoded_key(on).map_err(|_| Fault::Unknown)?;
        let path = format!("{EXPIRED}/expiries?instrument_key={key}");
        let rows = self.rows(&path, token).await?;
        let mut days: Vec<_> = rows
            .iter()
            .filter_map(|row| Date::parse(row.as_str()?, &Iso8601::DATE).ok())
            .filter(|day| *day < today)
            .collect();
        days.sort_unstable();
        days.dedup();
        Ok(days)
    }

    /// The futures, or the options, of `on` that expired on `expiry`.
    async fn contracts(
        &self,
        on: &InstrumentId,
        expiry: Date,
        futures: bool,
        token: &AccessToken,
    ) -> Result<Arc<Vec<Known>>, Fault> {
        let key = encoded_key(on).map_err(|_| Fault::Unknown)?;
        let group = (key, expiry, futures);
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = known().get(&group) {
            return Ok(Arc::clone(held));
        }
        let kind = if futures { "future" } else { "option" };
        let path = format!(
            "{EXPIRED}/{kind}/contract?instrument_key={}&expiry_date={expiry}",
            group.0
        );
        let rows = self.rows(&path, token).await?;
        let mut read: Vec<_> = rows
            .iter()
            .filter_map(|row| Known::read(row, expiry))
            .collect();
        if read.is_empty() && !rows.is_empty() {
            return Err(Fault::Unavailable);
        }
        read.sort_by_key(|contract| contract.kind);
        let read = Arc::new(read);
        if !read.is_empty() {
            let mut held = known();
            if held.len() >= REMEMBERED {
                held.clear();
            }
            held.insert(group, Arc::clone(&read));
        }
        Ok(read)
    }
}

/// An expired option, for a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PastOption {
    pub strike: Decimal,
    pub put: bool,
    pub lot_size: u32,
}

impl History {
    /// The days options on `on` expired on, as far back as Upstox goes.
    ///
    /// # Errors
    ///
    /// The code [`super::HISTORY_PATH`] answers with.
    pub(crate) async fn past_expiries(&self, on: &Underlying) -> Result<Vec<Date>, &'static str> {
        let asked = async {
            let (expired, instrument, token) = self.past(on)?;
            expired.days(&instrument, self.today(), &token).await
        };
        asked.await.map_err(|fault: Fault| fault.code().1)
    }

    /// The options on `on` that expired on `expiry`, by their strikes.
    ///
    /// # Errors
    ///
    /// The code [`super::HISTORY_PATH`] answers with.
    pub(crate) async fn past_options(
        &self,
        on: &Underlying,
        expiry: Date,
    ) -> Result<Vec<PastOption>, &'static str> {
        let asked = async {
            let (expired, instrument, token) = self.past(on)?;
            expired.contracts(&instrument, expiry, false, &token).await
        };
        let listed = asked.await.map_err(|fault: Fault| fault.code().1)?;
        let options = listed.iter().filter_map(|known| match known.kind {
            Kind::Option { strike, put } => Some(PastOption {
                strike,
                put,
                lot_size: known.lot_size,
            }),
            Kind::Future => None,
        });
        Ok(options.collect())
    }

    /// The minutes of an option that expired, as a trader saw them then.
    /// `None` when Upstox has none of it.
    ///
    /// # Errors
    ///
    /// The code [`super::HISTORY_PATH`] answers with.
    pub(crate) async fn past_minutes(
        &self,
        on: &Underlying,
        expiry: Date,
        option: PastOption,
        days: (Date, Date),
    ) -> Result<Option<flinttrade_lab::History>, &'static str> {
        let contract = Contract {
            on: on.clone(),
            expiry,
            kind: Kind::Option {
                strike: option.strike,
                put: option.put,
            },
        };
        match self.fill_expired(&contract, Length::Minute, days).await {
            Ok(()) => {}
            Err(Fault::Unknown) => return Ok(None),
            Err(fault) => return Err(fault.code().1),
        }
        let interval = Length::Minute.interval();
        let seen = self.named_as_seen(contract.to_string(), interval, days);
        Ok(Some(seen.await?.0))
    }

    /// What an ask for the contracts of `on` needs.
    fn past(&self, on: &Underlying) -> Result<(&Expired, InstrumentId, AccessToken), Fault> {
        let expired = self.expired.as_ref().ok_or(Fault::SignIn)?;
        let instrument = on.instrument(&self.book).ok_or(Fault::Unlisted)?;
        let token = expired.upstox.token().map_err(|_| Fault::SignIn)?;
        Ok((expired, instrument, token))
    }

    /// Downloads what is missing of `days` of `contract`.
    pub(super) async fn fill_expired(
        &self,
        contract: &Contract,
        length: Length,
        days: (Date, Date),
    ) -> Result<(), Fault> {
        let _one = self.downloading.lock().await;
        let name = contract.to_string();
        let owned = name.clone();
        let missing = self
            .with_store(move |store| store.missing(super::series(&owned, length), days))
            .await?;
        if missing.is_empty() {
            return Ok(());
        }
        let expired = self.expired.as_ref().ok_or(Fault::SignIn)?;
        let on = contract.on.instrument(&self.book).ok_or(Fault::Unlisted)?;
        let token = expired.upstox.token().map_err(|_| Fault::SignIn)?;
        let futures = contract.kind == Kind::Future;
        let listed = expired
            .contracts(&on, contract.expiry, futures, &token)
            .await?;
        let known = listed
            .iter()
            .find(|known| known.kind == contract.kind)
            .ok_or(Fault::Unknown)?;
        // Only whether it is an index is asked of it.
        let instrument = flinttrade_core::codes::Exchange::from_code(contract.on.venue)
            .ok()
            .and_then(|venue| InstrumentId::new(venue, "expired").ok())
            .ok_or(Fault::Unknown)?;
        let (unit, part) = match length {
            Length::Minute => ("1minute", MINUTE_PART),
            Length::Day => ("day", DAILY_PART),
        };
        for (from, to) in missing {
            for days in date_chunks(from, to, part).unwrap_or_default() {
                let asked_at = self.clock.now();
                let path = format!(
                    "{EXPIRED}/historical-candle/{}/{unit}/{}/{}",
                    known.key, days.1, days.0
                );
                let answer = expired.get(&path, &token).await?;
                self.keep(&name, &instrument, length, days, (asked_at, &answer))
                    .await?;
            }
        }
        Ok(())
    }

    /// The candles `text` asks for, as [`super::HISTORY_PATH`] answers.
    pub(super) async fn of_expired(&self, text: Option<&str>) -> Result<Value, Fault> {
        let (contract, length, days) = Contract::ask(text, self.today()).ok_or(Fault::Invalid)?;
        self.fill_expired(&contract, length, days).await?;
        let name = contract.to_string();
        let candles = self.kept(name.clone(), length, days).await?;
        Ok(json!({
            "contract": name,
            "adjusted_for": [],
            "candles": candles.iter().map(super::row).collect::<Vec<_>>(),
        }))
    }

    /// The expired contracts `text` asks for, as [`super::EXPIRED_PATH`]
    /// answers.
    pub(super) async fn expired_list(&self, text: Option<&str>) -> Result<Value, Fault> {
        let values = query(text).ok_or(Fault::Invalid)?;
        let value = |name| {
            values
                .get(name)
                .map(|raw| decode(raw, true).unwrap_or_default())
        };
        let named = value("underlying").ok_or(Fault::Invalid)?;
        let on = Underlying::parse(&named).ok_or(Fault::Invalid)?;
        let today = self.today();
        let past = |text: &str| {
            Date::parse(text, &Iso8601::DATE)
                .ok()
                .filter(|day| *day < today)
        };
        let expiry = match value("expiry") {
            Some(text) => Some(past(&text).ok_or(Fault::Invalid)?),
            None => None,
        };
        let (expired, instrument, token) = self.past(&on)?;
        let Some(expiry) = expiry else {
            let days = expired.days(&instrument, today, &token).await?;
            if days.is_empty() {
                return Err(Fault::Unknown);
            }
            let days: Vec<_> = days.iter().map(Date::to_string).collect();
            return Ok(json!({ "underlying": on.to_string(), "expiries": days }));
        };
        let mut contracts = Vec::new();
        for futures in [true, false] {
            let listed = expired
                .contracts(&instrument, expiry, futures, &token)
                .await?;
            contracts.extend(listed.iter().map(|known| {
                let contract = Contract {
                    on: on.clone(),
                    expiry,
                    kind: known.kind,
                };
                json!({ "contract": contract.to_string(), "lot_size": known.lot_size })
            }));
        }
        if contracts.is_empty() {
            return Err(Fault::Unknown);
        }
        Ok(json!({
            "underlying": on.to_string(),
            "expiry": expiry.to_string(),
            "contracts": contracts,
        }))
    }
}
