//! What a broker says it charged, beside the journal's own estimates.
//!
//! `GET /api/v1/journal/charges?account=upstox/main&start_date=2026-12-01&end_date=2026-12-17`
//! asks Upstox, the only supported broker that says so for past days, with
//! that account's token. It is a read: it changes nothing at the broker, and
//! nothing of it is kept, as a broker can correct a charge days later.
//!
//! The estimate covers the trades FlintTrade kept of the same account and
//! days. On a day it did not run it kept none, so the two can differ for
//! that alone; the count of trades is given for it.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_store::broker_trades::{BrokerTradesDb, BrokerTradesError, DB_NAME};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Map, Value, json};
use time::format_description::well_known::Iso8601;
use time::{Date, Month};

use crate::engine;
use crate::link::{AccessToken, AccountRef, decode};
use crate::listed::{refuse, success};
use crate::prices::hub::Clock;
use crate::prices::{PriceService, query, upstox};
use crate::reply::Body;
use crate::upstox::{Fault, Upstox, number};

/// The charges' path.
pub const CHARGES_PATH: &str = "/api/v1/journal/charges";
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 1 << 16;
/// The most days of one question.
const MOST_DAYS: i64 = 366;
/// The wait after each ask, as for the price history.
const PACE: Duration = Duration::from_millis(250);

/// What is traded, as Upstox names it and as it is given here.
const SEGMENTS: [(&str, &str); 4] = [
    ("EQ", "shares"),
    ("FO", "futures_options"),
    ("COM", "commodities"),
    ("CD", "currency"),
];

/// Each charge, and where Upstox's answer has it.
const PARTS: [(&str, &str); 11] = [
    ("total", "/total"),
    ("brokerage", "/brokerage"),
    ("gst", "/taxes/gst"),
    ("stt", "/taxes/stt"),
    ("stamp_duty", "/taxes/stamp_duty"),
    ("exchange", "/charges/transaction"),
    ("clearing", "/charges/clearing"),
    ("ipft", "/charges/ipft"),
    ("sebi", "/charges/sebi_turnover"),
    ("depository", "/charges/demat_transaction"),
    ("others", "/charges/others"),
];

/// One segment's charges, by [`PARTS`]' order.
type Charged = [Decimal; PARTS.len()];

/// The journal's own trades of one segment.
#[derive(Debug, Clone, Copy, Default)]
struct Estimated {
    trades: usize,
    /// Trades whose charges could not be worked out.
    not_estimated: usize,
    sum: Decimal,
}

impl Estimated {
    /// The sum in rupees, when at least one trade has one.
    fn text(self) -> Option<String> {
        (self.trades > self.not_estimated).then(|| self.sum.to_string())
    }
}

fn refused(fault: Fault) -> Answer {
    let (status, code) = match fault {
        Fault::Unavailable | Fault::None => (StatusCode::BAD_GATEWAY, "charges_unavailable"),
        Fault::SignIn => (StatusCode::CONFLICT, "charges_sign_in_needed"),
        Fault::TooMany => (StatusCode::TOO_MANY_REQUESTS, "charges_busy"),
    };
    refuse(status, code)
}

/// The charges in Upstox's answer. An amount it writes as null is none; one
/// it leaves out or writes otherwise makes the whole answer unread.
fn read(answer: &[u8]) -> Option<Charged> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    if answer.get("status")? != "success" {
        return None;
    }
    let charges = answer.pointer("/data/charges_breakdown")?;
    let mut read = Charged::default();
    for (amount, (_, place)) in read.iter_mut().zip(PARTS) {
        let said = charges.pointer(place)?;
        if !said.is_null() {
            *amount = number(said)?.normalize();
        }
    }
    (!charges["total"].is_null()).then_some(read)
}

/// `first` to `last` by financial year, each with its name at Upstox: `2627`.
fn years(first: Date, last: Date) -> Vec<(String, Date, Date)> {
    let mut parts = Vec::new();
    let mut from = first;
    while from <= last {
        let began = from.year() - i32::from(u8::from(from.month()) < 4);
        let ends = Date::from_calendar_date(began + 1, Month::March, 31).unwrap_or(last);
        let name = format!("{:02}{:02}", began % 100, (began + 1) % 100);
        parts.push((name, from, ends.min(last)));
        let Some(next) = ends.next_day() else {
            break;
        };
        from = next;
    }
    parts
}

fn day_first(day: Date) -> String {
    format!(
        "{:02}-{:02}-{}",
        day.day(),
        u8::from(day.month()),
        day.year()
    )
}

fn segment_of(exchange: &str) -> Option<&'static str> {
    Some(match Exchange::from_code(exchange).ok()? {
        Exchange::Nse | Exchange::Bse => "shares",
        Exchange::Nfo | Exchange::Bfo => "futures_options",
        Exchange::Mcx => "commodities",
        Exchange::Cds | Exchange::Bcd => "currency",
        _ => return None,
    })
}

/// The estimates for the trades kept of `account`, by segment.
fn estimates(
    root: &Path,
    account: &AccountRef,
    days: (Date, Date),
) -> Result<BTreeMap<&'static str, Estimated>, BrokerTradesError> {
    let path = root.join(DB_NAME);
    let mut found: BTreeMap<_, Estimated> = BTreeMap::new();
    if !path.is_file() {
        return Ok(found);
    }
    let selector = format!("{}:{}", account.adapter, account.account);
    for fill in BrokerTradesDb::open(&path)?.journal(days.0, days.1)? {
        let Some(segment) = segment_of(&fill.exchange).filter(|_| fill.account == selector) else {
            continue;
        };
        let of = found.entry(segment).or_default();
        of.trades += 1;
        match fill.fees {
            Some(fees) => of.sum += fees,
            None => of.not_estimated += 1,
        }
    }
    Ok(found)
}

/// The charges' route.
#[derive(Clone)]
pub struct BrokerChargesRoutes {
    upstox: Upstox,
    prices: Arc<PriceService>,
    clock: Arc<dyn Clock>,
    root: PathBuf,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for BrokerChargesRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrokerChargesRoutes")
            .finish_non_exhaustive()
    }
}

impl BrokerChargesRoutes {
    /// The route over Upstox at `base`, for the operator of the workspace at
    /// `root`. `prices` holds the accounts' tokens.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        base: &str,
        prices: Arc<PriceService>,
        clock: Arc<dyn Clock>,
        root: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            upstox: Upstox::new(base, Arc::clone(&prices))?,
            prices,
            clock,
            root: root.to_path_buf(),
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == CHARGES_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let verifier = Arc::clone(&self.verifier);
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(verifier.as_ref(), &request)
                .is_some_and(|session| Session::is_full_session(&session))
        })
        .await
        .unwrap_or(false);
        engine::answer(if signed_in {
            self.answer(query.as_deref()).await
        } else {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        })
    }

    async fn answer(&self, text: Option<&str>) -> Answer {
        let Some((account, days)) = self.asked(text) else {
            return refuse(StatusCode::BAD_REQUEST, "charges_invalid");
        };
        if account.adapter != upstox::ADAPTER {
            return refuse(StatusCode::NOT_FOUND, "no_charges");
        }
        let Some(token) = self.prices.token_of(&account) else {
            return refused(Fault::SignIn);
        };
        let mut charged = BTreeMap::new();
        for (theirs, ours) in SEGMENTS {
            match self.charged(theirs, days, &token).await {
                Ok(amounts) => drop(charged.insert(ours, amounts)),
                // Upstox does not say what it answers for a segment the
                // account is not open for.
                Err(Fault::None) => {}
                Err(fault) => return refused(fault),
            }
        }
        if charged.is_empty() {
            return refused(Fault::Unavailable);
        }
        let (root, of) = (self.root.clone(), account.clone());
        let estimated = tokio::task::spawn_blocking(move || estimates(&root, &of, days)).await;
        let estimated = match estimated {
            Ok(Ok(estimated)) => estimated,
            Ok(Err(error)) => {
                eprintln!("flinttrade-host: the brokers' trades were not read: {error}");
                return refuse(StatusCode::INTERNAL_SERVER_ERROR, "charges_trades_unread");
            }
            Err(_) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, "charges_trades_unread"),
        };
        success(&told(&account, days, &charged, &estimated))
    }

    /// The account and the days `text` asks for.
    fn asked(&self, text: Option<&str>) -> Option<(AccountRef, (Date, Date))> {
        let values = query(text)?;
        let value = |name| decode(values.get(name)?, true);
        let day = |name| Date::parse(&value(name)?, &Iso8601::DATE).ok();
        let account = AccountRef::parse(&value("account")?)?;
        let (first, last) = (day("start_date")?, day("end_date")?);
        let fits = first <= last
            && last <= self.clock.now().date()
            && (last - first).whole_days() < MOST_DAYS;
        fits.then_some((account, (first, last)))
    }

    /// What Upstox charged in `segment` on `days`.
    async fn charged(
        &self,
        segment: &str,
        days: (Date, Date),
        token: &AccessToken,
    ) -> Result<Charged, Fault> {
        let mut sum = Charged::default();
        for (year, from, to) in years(days.0, days.1) {
            let path = format!(
                "/v2/trade/profit-loss/charges?segment={segment}&financial_year={year}\
                 &from_date={}&to_date={}",
                day_first(from),
                day_first(to)
            );
            let answer = self.upstox.get(&path, token, ANSWER_LIMIT).await;
            tokio::time::sleep(PACE).await;
            let read = read(&answer?).ok_or(Fault::Unavailable)?;
            for (sum, amount) in sum.iter_mut().zip(read) {
                *sum += amount;
            }
        }
        Ok(sum)
    }
}

fn told(
    account: &AccountRef,
    days: (Date, Date),
    charged: &BTreeMap<&str, Charged>,
    estimated: &BTreeMap<&str, Estimated>,
) -> Value {
    let mut segments = Vec::new();
    let mut unread = Vec::new();
    let mut all = Estimated::default();
    let mut total = Decimal::ZERO;
    for (_, name) in SEGMENTS {
        let of = estimated.get(name).copied().unwrap_or_default();
        let Some(amounts) = charged.get(name) else {
            unread.push(name);
            continue;
        };
        if of.trades == 0 && amounts.iter().all(Decimal::is_zero) {
            continue;
        }
        total += amounts[0];
        all.trades += of.trades;
        all.not_estimated += of.not_estimated;
        all.sum += of.sum;
        let parts: Map<String, Value> = PARTS
            .iter()
            .zip(amounts)
            .map(|((part, _), amount)| ((*part).to_owned(), json!(amount.to_string())))
            .collect();
        segments.push(json!({
            "segment": name,
            "charged": parts,
            "estimated": of.text(),
            "trades": of.trades,
            "not_estimated": of.not_estimated,
        }));
    }
    json!({
        "account": format!("{}/{}", account.adapter, account.account),
        "start_date": days.0.to_string(),
        "end_date": days.1.to_string(),
        "segments": segments,
        "total": { "charged": total.to_string(), "estimated": all.text() },
        "unread": unread,
    })
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_financial_year_starts_in_april() {
        assert_eq!(
            years(date!(2099 - 12 - 31), date!(2100 - 04 - 01)),
            [
                (
                    "9900".to_owned(),
                    date!(2099 - 12 - 31),
                    date!(2100 - 03 - 31)
                ),
                (
                    "0001".to_owned(),
                    date!(2100 - 04 - 01),
                    date!(2100 - 04 - 01)
                ),
            ]
        );
    }
}
