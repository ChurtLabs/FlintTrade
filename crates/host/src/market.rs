//! How the whole market stands: shares up and down, each sector's index,
//! India VIX, what foreign and Indian funds bought and sold, who holds the
//! open futures and options, and news of shares.
//!
//! - `GET /api/v1/prices/market`: live from Upstox with the token of an
//!   account that is signed in, or else the last day's close from NSE's file
//! - `GET /api/v1/prices/funds`: the funds' buying and selling of shares a
//!   day from Upstox, and the open contracts a day from NSE. The days are
//!   saved, since Upstox gives only the last ones
//! - `GET /api/v1/prices/news?shares=ITC,INFY`: Upstox's news of NSE shares
//!
//! All are reads, and a part that could not be had is named and never given
//! as zero.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::data::nse_market_day::{Breadth, MarketDay};
use flinttrade_core::data::nse_participants::{Held, Sides};
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::subscribe::key_for;
use flinttrade_store::fund_days::{DB_NAME, Days, Fund, FundDays, FundDaysError, Traded};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::macros::time;
use time::{Date, Duration, Time, Weekday};

use crate::brief::articles;
use crate::engine;
use crate::link::decode;
use crate::listed::{ListedBook, refuse, success};
use crate::local::SignedIn;
use crate::nse_days::DailyRoutes;
use crate::prices::hub::Clock;
use crate::prices::{PriceService, query};
use crate::reply::Body;
use crate::scan::ScanRoutes;
use crate::upstox::{Fault, Upstox, number, price};

/// The market's path.
pub const MARKET_PATH: &str = "/api/v1/prices/market";
/// The funds' path.
pub const FUNDS_PATH: &str = "/api/v1/prices/funds";
/// The news' path.
pub const NEWS_PATH: &str = "/api/v1/prices/news";

/// The indices given, by NSE's names, which are Upstox's too, and what each
/// is of.
const INDICES: [(&str, &str); 23] = [
    ("Nifty 50", "market"),
    ("Nifty Next 50", "market"),
    ("NIFTY MIDCAP 100", "market"),
    ("NIFTY SMLCAP 100", "market"),
    ("Nifty 500", "market"),
    ("India VIX", "vix"),
    ("Nifty Bank", "sector"),
    ("Nifty Fin Service", "sector"),
    ("Nifty PSU Bank", "sector"),
    ("Nifty Pvt Bank", "sector"),
    ("Nifty IT", "sector"),
    ("Nifty Auto", "sector"),
    ("Nifty Pharma", "sector"),
    ("NIFTY HEALTHCARE", "sector"),
    ("Nifty FMCG", "sector"),
    ("NIFTY CONSR DURBL", "sector"),
    ("Nifty Metal", "sector"),
    ("NIFTY OIL AND GAS", "sector"),
    ("Nifty Energy", "sector"),
    ("Nifty Infra", "sector"),
    ("Nifty Realty", "sector"),
    ("Nifty Chemicals", "sector"),
    ("Nifty Media", "sector"),
];
/// The most days looked back over for one with a file.
const LOOK_BACK: u8 = 10;
/// From when the files of a day are looked for.
const MADE_FROM: Time = time!(17:00);
/// How long until NSE is asked again for a file not there, and Upstox for
/// what the funds did.
const AGAIN: Duration = Duration::minutes(30);
/// How many days of the funds' buying and selling are asked for.
const FUND_DAYS: Duration = Duration::days(45);
/// How many of the saved days are given.
const SAVED_DAYS: Duration = Duration::days(366);
/// The most shares Upstox gives news of in one ask.
const NEWS_SHARES: usize = 30;
/// The most bytes read of Upstox's news, and of the rest.
const NEWS_LIMIT: usize = 4 << 20;
const ANSWER_LIMIT: usize = 1 << 20;
/// Rupees in a crore.
const CRORE: Decimal = Decimal::from_parts(10_000_000, 0, 0, false, 0);
/// Every day the funds trade thousands of crores. An amount below this is no
/// day's total in rupees, so it is in crores already.
const LEAST_RUPEES: Decimal = Decimal::from_parts(100_000_000, 0, 0, false, 0);

/// A level and the one before.
type Level = (Decimal, Decimal);
/// What one of the files said, by its day.
type Filed<T> = (Date, Arc<T>);

/// What was last read of a file made once a day.
struct Kept<T> {
    /// The newest file there was, and the one before it where it is wanted.
    found: Vec<Filed<T>>,
    looked: Option<IstDateTime>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self {
            found: Vec::new(),
            looked: None,
        }
    }
}

/// The whole market's last close.
struct Close {
    breadth: Breadth,
    left_out: usize,
    indices: BTreeMap<String, Level>,
    missing: Vec<&'static str>,
}

struct Shared {
    upstox: Upstox,
    scan: ScanRoutes,
    daily: DailyRoutes,
    book: Arc<ListedBook>,
    clock: Arc<dyn Clock>,
    signed_in: SignedIn,
    close: tokio::sync::Mutex<Kept<Close>>,
    open: tokio::sync::Mutex<Kept<Vec<Held>>>,
    cash: tokio::sync::Mutex<Option<(IstDateTime, Arc<Days>)>>,
    /// Where the funds' days are saved.
    saved: PathBuf,
}

/// The routes.
#[derive(Clone)]
pub struct MarketRoutes(Arc<Shared>);

impl std::fmt::Debug for MarketRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarketRoutes").finish_non_exhaustive()
    }
}

impl MarketRoutes {
    /// The routes over Upstox at `upstox`, for the operator of the workspace
    /// at `root`. `scan` reads the shares' prices, `daily` NSE's files, and
    /// `prices` holds the token.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        upstox: &str,
        (scan, daily): (ScanRoutes, DailyRoutes),
        (book, prices): (Arc<ListedBook>, Arc<PriceService>),
        clock: Arc<dyn Clock>,
        root: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            upstox: Upstox::new(upstox, prices)?,
            scan,
            daily,
            book,
            clock,
            signed_in: SignedIn::new(root),
            close: tokio::sync::Mutex::default(),
            open: tokio::sync::Mutex::default(),
            cash: tokio::sync::Mutex::default(),
            saved: root.join(DB_NAME),
        })))
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && [MARKET_PATH, FUNDS_PATH, NEWS_PATH].contains(&path)
    }

    /// Saves each day of the funds in the evening, whether or not anybody
    /// looks. Runs until it is dropped.
    pub async fn keep_funds(self) {
        let mut every = tokio::time::interval(AGAIN.unsigned_abs());
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            self.save_funds().await;
        }
    }

    /// Saves what the funds did, unless the newest day is there already or
    /// nobody is signed in to Upstox.
    pub async fn save_funds(&self) {
        let Some(newest) = days_back(self.0.clock.now()).next() else {
            return;
        };
        let saved = self.0.saved(newest).await;
        if !matches!(saved.get(&newest), Some([Some(_), Some(_)])) {
            // Without an account, or while Upstox can't be had, a later
            // evening's ask brings the day too.
            let _ = self.0.cash().await;
        }
    }

    /// Answers one of the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let text = request.uri().query().map(str::to_owned);
        let request = match self.0.signed_in.read(request, peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        engine::answer(match request.path.as_str() {
            MARKET_PATH => self.0.market().await,
            FUNDS_PATH => self.0.funds().await,
            _ => self.0.news(text.as_deref()).await,
        })
    }
}

const fn why(fault: Fault) -> &'static str {
    match fault {
        Fault::SignIn => "sign_in",
        Fault::TooMany => "busy",
        Fault::Unavailable | Fault::None => "unavailable",
    }
}

/// The days back from the newest that can have a file at `now`.
fn days_back(now: IstDateTime) -> impl Iterator<Item = Date> {
    let today = now.date();
    let first = if now.time() >= MADE_FROM {
        Some(today)
    } else {
        today.previous_day()
    };
    std::iter::successors(first, |day| day.previous_day())
        .take(LOOK_BACK.into())
        .filter(|day| !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday))
}

/// Brings `kept` up to date with the newest `wanted` files, read with
/// `read`. A day read already is not read again.
async fn refresh<T, R>(
    kept: &mut Kept<T>,
    wanted: usize,
    now: IstDateTime,
    read: impl Fn(Date) -> R,
) where
    R: Future<Output = Result<Option<T>, String>>,
{
    let newest = days_back(now).next();
    let is_new = kept.found.len() == wanted && kept.found.first().map(|(day, _)| *day) == newest;
    let is_early = kept.looked.is_some_and(|looked| {
        (Duration::ZERO..AGAIN).contains(&(now.as_offset() - looked.as_offset()))
    });
    if is_new || is_early {
        return;
    }
    kept.looked = Some(now);
    let mut found = Vec::new();
    for day in days_back(now) {
        if found.len() == wanted {
            break;
        }
        if let Some(held) = kept.found.iter().find(|(of, _)| *of == day) {
            found.push((day, Arc::clone(&held.1)));
            continue;
        }
        match read(day).await {
            Ok(Some(of)) => found.push((day, Arc::new(of))),
            Ok(None) => {}
            Err(why) => {
                eprintln!("flinttrade-host: NSE's {why}");
                // The days before it would be shown as the newest.
                if found.is_empty() && !kept.found.is_empty() {
                    return;
                }
            }
        }
    }
    if !found.is_empty() {
        kept.found = found;
    }
}

fn percent((last, before): Level) -> Option<Decimal> {
    let moved = last
        .checked_sub(before)?
        .checked_mul(Decimal::ONE_HUNDRED)?;
    Some(moved.checked_div(before)?.round_dp(2))
}

fn text(value: Decimal) -> String {
    value.normalize().to_string()
}

/// An index in Upstox's answer: its level and the close before.
fn level(quote: &Value) -> Option<Level> {
    Some((
        price(quote.get("last_price"))?,
        price(quote.get("prev_close_price"))?,
    ))
}

fn shown_indices(levels: &BTreeMap<String, Level>) -> Vec<Value> {
    INDICES
        .iter()
        .filter_map(|(name, of)| {
            let level = levels.get(*name)?;
            Some(json!({
                "name": name,
                "of": of,
                "last": text(level.0),
                "change_percent": percent(*level).map(text),
            }))
        })
        .collect()
}

fn shown_breadth(breadth: Breadth, left_out: usize) -> Value {
    json!({
        "up": breadth.up,
        "down": breadth.down,
        "same": breadth.same,
        "year_highs": breadth.year_highs,
        "year_lows": breadth.year_lows,
        "left_out": left_out,
    })
}

impl Close {
    fn new(day: &MarketDay, changed: Option<&HashSet<String>>) -> Self {
        let none = HashSet::new();
        let breadth = day.breadth(changed.unwrap_or(&none));
        let levels = day
            .indices
            .iter()
            .map(|of| (of.name.clone(), (of.close, of.previous)));
        Self {
            breadth,
            left_out: day.shares.len() - breadth.up - breadth.down - breadth.same,
            indices: levels.collect(),
            missing: changed.map_or_else(|| vec!["corporate_actions"], |_| Vec::new()),
        }
    }
}

impl Shared {
    async fn market(&self) -> Answer {
        let live = async {
            let standing = self.scan.standing().await?;
            let token = self.upstox.token()?;
            let keys: Vec<_> = INDICES
                .iter()
                .map(|(name, _)| format!("NSE_INDEX|{name}"))
                .collect();
            // The shares still count when the indices can't be read.
            let levels = self.upstox.quotes(&keys, &token, level).await;
            Ok::<_, Fault>((standing, levels.ok()))
        };
        let fault = match live.await {
            Ok((mut standing, levels)) => {
                if levels.is_none() {
                    standing.missing.push("indices");
                }
                let levels = levels
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(key, level)| {
                        Some((key.strip_prefix("NSE_INDEX|")?.to_owned(), level))
                    });
                return success(&json!({
                    "live": true,
                    "day": standing.day.to_string(),
                    "as_of": standing.at,
                    "breadth": shown_breadth(standing.breadth, standing.left_out),
                    "indices": shown_indices(&levels.collect()),
                    "missing": standing.missing,
                }));
            }
            Err(fault) => fault,
        };
        let mut kept = self.close.lock().await;
        refresh(&mut kept, 1, self.clock.now(), |day| self.close_of(day)).await;
        let Some((day, close)) = kept.found.first() else {
            return refuse(StatusCode::BAD_GATEWAY, "market_unavailable");
        };
        success(&json!({
            "live": false,
            "why_not_live": why(fault),
            "day": day.to_string(),
            "as_of": Value::Null,
            "breadth": shown_breadth(close.breadth, close.left_out),
            "indices": shown_indices(&close.indices),
            "missing": close.missing,
        }))
    }

    async fn close_of(&self, day: Date) -> Result<Option<Close>, String> {
        let Some(market) = self.daily.market_day(day).await? else {
            return Ok(None);
        };
        let told = (day - Duration::days(7), day);
        let changed = self.daily.actions((day, day), told).await.map(|actions| {
            actions
                .into_iter()
                .filter(|(_, purpose)| crate::nse_days::changes_shares(purpose))
                .map(|(symbol, _)| symbol)
                .collect::<HashSet<_>>()
        });
        Ok(Some(Close::new(&market, changed.as_ref())))
    }

    async fn funds(&self) -> Answer {
        let cash = self.cash().await;
        let mut kept = self.open.lock().await;
        refresh(&mut kept, 2, self.clock.now(), |day| {
            self.daily.participants(day)
        })
        .await;
        let open = kept.found.first().map(|(day, held)| {
            let before = kept.found.get(1);
            json!({
                "day": day.to_string(),
                "before": before.map(|(day, _)| day.to_string()),
                "held": held
                    .iter()
                    .map(|of| {
                        let was = before.and_then(|(_, held)| held.iter().find(|was| was.who == of.who));
                        shown_held(of, was)
                    })
                    .collect::<Vec<_>>(),
            })
        });
        drop(kept);
        let (fresh, missing) = match cash {
            Ok(days) => (Some(days), None),
            Err(fault) => (None, Some(why(fault))),
        };
        let mut days = self.saved(self.clock.now().date() - SAVED_DAYS).await;
        // Should the computer's disk refuse, the days just read still show.
        if let Some(fresh) = &fresh {
            days.extend(fresh.iter().map(|(day, of)| (*day, *of)));
        }
        let days = (fresh.is_some() || !days.is_empty()).then(|| {
            let of = |traded: Option<Traded>| {
                traded.map(|of| {
                    json!({
                        "bought": text(of.bought),
                        "sold": text(of.sold),
                        "net": text(of.bought - of.sold),
                    })
                })
            };
            days.iter()
                .rev()
                .map(|(day, [foreign, indian])| {
                    json!({"day": day.to_string(), "foreign": of(*foreign), "indian": of(*indian)})
                })
                .collect::<Vec<_>>()
        });
        success(&json!({"unit": "crore", "days": days, "why_no_days": missing, "open": open}))
    }

    /// The saved days from `from` on; none when the disk refuses.
    async fn saved(&self, from: Date) -> Days {
        let now = self.clock.now();
        self.with_saved(move |store| store.since(from, now))
            .await
            .unwrap_or_default()
    }

    async fn with_saved<T: Send + 'static>(
        &self,
        act: impl FnOnce(&mut FundDays) -> Result<T, FundDaysError> + Send + 'static,
    ) -> Option<T> {
        let path = self.saved.clone();
        let done = tokio::task::spawn_blocking(move || act(&mut FundDays::open(&path)?)).await;
        match done {
            Ok(Ok(found)) => Some(found),
            Ok(Err(error)) => {
                eprintln!(
                    "flinttrade-host: what the funds did could not be saved or read: {error}"
                );
                None
            }
            Err(_) => None,
        }
    }

    /// What the funds did with shares, a day, as Upstox says now. What is
    /// new is saved.
    async fn cash(&self) -> Result<Arc<Days>, Fault> {
        let mut held = self.cash.lock().await;
        let now = self.clock.now();
        if let Some((at, cash)) = held.as_ref()
            && (Duration::ZERO..AGAIN).contains(&(now.as_offset() - at.as_offset()))
        {
            return Ok(Arc::clone(cash));
        }
        let token = self.upstox.token()?;
        let from = now.date() - FUND_DAYS;
        let mut cash = Days::new();
        for (at, who) in ["fii", "dii"].into_iter().enumerate() {
            let path = format!("/v2/market/{who}?data_type=NSE_EQ%7CCASH&interval=1D&from={from}");
            let answer = self.upstox.get(&path, &token, ANSWER_LIMIT).await?;
            for (day, traded) in traded(&answer).ok_or(Fault::Unavailable)? {
                cash.entry(day).or_default()[at] = Some(traded);
            }
        }
        // A day still to come is a fault.
        cash.retain(|day, _| *day <= now.date());
        let figures: Vec<_> = cash
            .iter()
            .flat_map(|(day, [foreign, indian])| {
                [(Fund::Foreign, foreign), (Fund::Indian, indian)]
                    .into_iter()
                    .filter_map(|(fund, traded)| Some((*day, fund, (*traded)?)))
            })
            .collect();
        self.with_saved(move |store| store.keep(&figures, now))
            .await;
        let cash = Arc::new(cash);
        *held = Some((now, Arc::clone(&cash)));
        Ok(cash)
    }

    async fn news(&self, text: Option<&str>) -> Answer {
        let invalid = || refuse(StatusCode::BAD_REQUEST, "news_invalid");
        let asked = query(text).and_then(|values| decode(values.get("shares")?, true));
        let Some(asked) = asked else {
            return invalid();
        };
        let codes: Vec<_> = asked.split(',').filter(|code| !code.is_empty()).collect();
        if codes.is_empty() || codes.len() > NEWS_SHARES {
            return invalid();
        }
        let Some(listed) = self.book.list(Exchange::Nse) else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "price_shares_unavailable");
        };
        let mut by_key = BTreeMap::new();
        for code in codes {
            // A share that left NSE has no news, and is not worth losing
            // the rest for.
            if let Some(share) = listed.share(code)
                && let Ok(key) = key_for(&share.instrument)
            {
                by_key.insert(key, share.symbol.as_str());
            }
        }
        let found = async {
            if by_key.is_empty() {
                return Ok(Vec::new());
            }
            let token = self.upstox.token()?;
            let keys: Vec<&str> = by_key.keys().map(String::as_str).collect();
            let path = format!(
                "/v2/news?category=instrument_keys&instrument_keys={}&page_size=100",
                keys.join(",").replace('|', "%7C")
            );
            match self.upstox.get(&path, &token, NEWS_LIMIT).await {
                Ok(answer) => articles(&answer, &by_key).ok_or(Fault::Unavailable),
                Err(Fault::None) => Ok(Vec::new()),
                Err(fault) => Err(fault),
            }
        };
        let found = match found.await {
            Ok(found) => found,
            Err(fault) => {
                let (status, code) = match fault {
                    Fault::SignIn => (StatusCode::CONFLICT, "news_sign_in_needed"),
                    Fault::TooMany => (StatusCode::TOO_MANY_REQUESTS, "news_busy"),
                    Fault::Unavailable | Fault::None => {
                        (StatusCode::BAD_GATEWAY, "news_unavailable")
                    }
                };
                return refuse(status, code);
            }
        };
        let stories = found.into_iter().filter_map(|of| {
            Some(json!({
                "at": IstDateTime::from_unix_millis(of.published)?,
                "title": of.title,
                "text": of.text,
                "link": of.link,
                "symbols": of.symbols,
            }))
        });
        success(&json!({"from": "Upstox", "stories": stories.collect::<Vec<_>>()}))
    }
}

/// The days in Upstox's answer, in crores.
fn traded(answer: &[u8]) -> Option<Vec<(Date, Traded)>> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    if answer.get("status")? != "success" {
        return None;
    }
    let rows = match answer.get("data")?.get("NSE_EQ|CASH") {
        None | Some(Value::Null) => return Some(Vec::new()),
        Some(rows) => rows.as_array()?,
    };
    let crores = |amount: Decimal| {
        if amount >= LEAST_RUPEES {
            (amount / CRORE).round_dp(2)
        } else {
            amount.round_dp(2)
        }
    };
    rows.iter()
        .map(|row| {
            let day = IstDateTime::from_unix_millis(row.get("time_stamp")?.as_i64()?)?.date();
            let amount = |name| number(row.get(name)?).filter(|of| *of >= Decimal::ZERO);
            let traded = Traded {
                bought: crores(amount("buy_amount")?),
                sold: crores(amount("sell_amount")?),
            };
            Some((day, traded))
        })
        .collect()
}

fn shown_held(of: &Held, was: Option<&Held>) -> Value {
    let part = |read: fn(&Held) -> Sides| {
        let sides = read(of);
        json!({
            "long": sides.long,
            "short": sides.short,
            "net": sides.net(),
            "net_before": was.map(|was| read(was).net()),
        })
    };
    json!({
        "who": of.who.code(),
        "index_futures": part(|of| of.index_futures),
        "index_calls": part(|of| of.index_calls),
        "index_puts": part(|of| of.index_puts),
        "share_futures": part(|of| of.share_futures),
        "share_calls": part(|of| of.share_calls),
        "share_puts": part(|of| of.share_puts),
    })
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_days_files_are_looked_for_once_they_are_made() {
        // Monday the 28th.
        let first = |time| days_back(IstDateTime::new(date!(2026 - 12 - 28), time)).next();
        assert_eq!(first(time!(16:59)), Some(date!(2026 - 12 - 25)));
        assert_eq!(first(time!(17:00)), Some(date!(2026 - 12 - 28)));
    }

    #[test]
    fn the_funds_amounts_are_given_in_crores() {
        let day = |buy: f64| {
            let row = json!({"time_stamp": 1_746_633_600_000_i64, "buy_amount": buy, "sell_amount": 72_345_678_905.5});
            let answer = json!({"status": "success", "data": {"NSE_EQ|CASH": [row]}});
            traded(answer.to_string().as_bytes())
        };
        let found = day(85_234_567_890.0).expect("reads");
        assert_eq!(found[0].0, date!(2025 - 5 - 7));
        assert_eq!(found[0].1.bought, Decimal::new(852_346, 2));
        // No day's total is as small as this in rupees.
        let found = day(8523.46).expect("reads");
        assert_eq!(found[0].1.bought, Decimal::new(852_346, 2));
        assert_eq!(day(-1.0), None);
        assert_eq!(
            traded(br#"{"status":"success","data":{}}"#),
            Some(Vec::new())
        );
        assert_eq!(traded(b"<html>"), None);
    }
}
