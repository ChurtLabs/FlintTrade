//! The live scanner: NSE's shares ranked by what they are doing now.
//!
//! `GET /api/v1/prices/scan?list=gainers` reads every NSE share's price of
//! the day from Upstox, five hundred to an ask, and ranks them with
//! [`flinttrade_core::scan::list`]. The prices are read when someone asks
//! and kept for [`FRESH`], however many screens look, so that Upstox's limit
//! on asks is never near.
//!
//! What a list needs beyond the day's prices comes from NSE's daily files:
//! each share's highest and lowest price in a year, how much of it is traded
//! in a usual day, and which shares split or gave a bonus. A share whose
//! price fell because it split is not a loser, so it is left out that day. A
//! share that can't be ranked is counted, never shown as zero.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::data::nse_market_day::Breadth;
use flinttrade_core::data::nse_year_range::{self, YearRange};
use flinttrade_core::instrument::InstrumentId as RulesInstrument;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::scan::list::{Filter, Ranking, Snapshot, ranked};
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::market::Exchange;
use flinttrade_engine::session::{Session, session};
use flinttrade_feed::listed::{Listed, Share};
use flinttrade_feed::subscribe::key_for;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Map, Value, json};
use time::Date;

use crate::engine;
use crate::link::decode;
use crate::listed::{ListedBook, refuse, success};
use crate::nse_days::{DailyRoutes, changes_shares};
use crate::nse_lists::NseArchive;
use crate::prices::hub::Clock;
use crate::prices::{PriceService, query};
use crate::reply::Body;
use crate::upstox::{Fault, Upstox, price, traded};

/// The lists' path.
pub const SCAN_PATH: &str = "/api/v1/prices/scan";
/// How long prices serve before they are read again.
const FRESH: time::Duration = time::Duration::seconds(15);
/// The rows given when none is asked for, and the most.
const ROWS: usize = 50;
const ROWS_MOST: usize = 200;
/// The days a usual day's volume is taken from, and the fewest a share must
/// have traded on.
const USUAL_DAYS: time::Duration = time::Duration::days(30);
const USUAL_LEAST: usize = 10;
/// How long before its day NSE tells of an action.
const TOLD_BEFORE: time::Duration = time::Duration::days(7);
/// The oldest year range used, in days, and how long after a try for a newer
/// one it is tried again.
const RANGE_AGE: usize = 7;
const RANGE_RETRY: time::Duration = time::Duration::HOUR;

/// One share's day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Day {
    /// When it last traded.
    pub traded: Date,
    pub last: Decimal,
    close: Option<Decimal>,
    pub open: Option<Decimal>,
    pub high: Option<Decimal>,
    pub low: Option<Decimal>,
    pub volume: Option<u64>,
    /// The day's lowest and highest price allowed.
    limits: Option<(Decimal, Decimal)>,
}

impl Day {
    /// A day so far that was not read from a quote: its opening, high and
    /// low, its last price and the shares traded.
    pub fn so_far(on: Date, [open, high, low, last]: [Decimal; 4], volume: Option<u64>) -> Self {
        Self {
            traded: on,
            last,
            close: None,
            open: Some(open),
            high: Some(high),
            low: Some(low),
            volume,
            limits: None,
        }
    }

    /// One share in Upstox's answer; `None` when it never traded or its last
    /// trade does not read.
    pub fn read(quote: &Value) -> Option<Self> {
        let traded = traded(quote)?;
        let ohlc = |name| price(quote.get("ohlc")?.get(name));
        let limits =
            price(quote.get("lower_circuit_limit")).zip(price(quote.get("upper_circuit_limit")));
        // The limits stand around the exchange's own base price, so a close
        // outside them is from before a split or a bonus.
        let close = price(quote.get("prev_close_price"))
            .filter(|close| limits.is_none_or(|(low, high)| (low..=high).contains(close)));
        Some(Self {
            traded,
            last: price(quote.get("last_price"))?,
            close,
            open: ohlc("open"),
            high: ohlc("high"),
            low: ohlc("low"),
            volume: quote.get("volume").and_then(Value::as_u64),
            limits,
        })
    }
}

/// Every share's day, by Upstox's key.
struct Taken {
    at: IstDateTime,
    days: HashMap<String, Day>,
    /// The day they are of: the last one any share traded on.
    day: Option<Date>,
}

fn changed(actions: Vec<(String, String)>) -> HashSet<String> {
    let changing = |(symbol, purpose): (String, String)| changes_shares(&purpose).then_some(symbol);
    actions.into_iter().filter_map(changing).collect()
}

/// The shares that changed on one day.
type Changed = HashSet<String>;

/// The year ranges, and the session they are for.
type Ranged = (Date, Arc<BTreeMap<String, YearRange>>);

/// The year ranges held: the session they are for, and when a newer file was
/// last looked for.
struct Ranges {
    session: Option<Date>,
    looked: IstDateTime,
    of: Arc<BTreeMap<String, YearRange>>,
}

/// A usual day's volume, for the lists of one day.
#[derive(Default)]
enum Usual {
    #[default]
    None,
    /// The files are being downloaded.
    Reading(Date),
    /// Read, or not to be had.
    Read(Date, Option<Arc<HashMap<String, u64>>>),
}

struct Shared {
    upstox: Upstox,
    nse: NseArchive,
    book: Arc<ListedBook>,
    daily: DailyRoutes,
    clock: Arc<dyn Clock>,
    verifier: JwtVerifier,
    taken: tokio::sync::Mutex<Option<Arc<Taken>>>,
    changed: tokio::sync::Mutex<Option<(Date, Arc<Changed>)>>,
    ranges: tokio::sync::Mutex<Option<Ranges>>,
    usual: tokio::sync::Mutex<Usual>,
}

/// The scanner's route.
#[derive(Clone)]
pub struct ScanRoutes(Arc<Shared>);

impl std::fmt::Debug for ScanRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanRoutes").finish_non_exhaustive()
    }
}

/// What was asked for.
struct Ask {
    list: Ranking,
    /// Only shares with futures and options.
    derivatives: bool,
    filter: Filter,
    rows: usize,
}

impl Ask {
    fn read(text: Option<&str>) -> Option<Self> {
        let mut values = query(text)?;
        let mut take = |name: &str| match values.remove(name) {
            Some(raw) => decode(&raw, true).map(Some),
            None => Some(None),
        };
        let list = Ranking::from_code(&take("list")??)?;
        let derivatives = match take("among")?.as_deref() {
            None | Some("all") => false,
            Some("derivatives") => true,
            Some(_) => return None,
        };
        let rows = match take("rows")? {
            None => ROWS,
            Some(rows) => rows
                .parse()
                .ok()
                .filter(|rows| (1..=ROWS_MOST).contains(rows))?,
        };
        let mut money = |name: &str| match take(name)? {
            None => Some(None),
            Some(text) => {
                let money: Decimal = text.parse().ok()?;
                (money >= Decimal::ZERO).then_some(Some(money))
            }
        };
        let filter = Filter {
            lowest_price: money("lowest_price")?,
            highest_price: money("highest_price")?,
            least_turnover: money("least_turnover")?,
            ..Filter::default()
        };
        values.is_empty().then_some(Self {
            list,
            derivatives,
            filter,
            rows,
        })
    }

    const fn needs_ranges(&self) -> bool {
        matches!(self.list, Ranking::NearYearHigh | Ranking::NearYearLow)
    }

    const fn needs_usual(&self) -> bool {
        matches!(self.list, Ranking::UnusualVolume)
    }
}

impl ScanRoutes {
    /// The lists of the shares in `book`, over Upstox and NSE's archive at
    /// these addresses. The price service holds the token and `daily` NSE's
    /// daily files. For the operator of the workspace at `root`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        (upstox, nse): (&str, &str),
        (book, prices, daily): (Arc<ListedBook>, Arc<PriceService>, DailyRoutes),
        clock: Arc<dyn Clock>,
        root: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            upstox: Upstox::new(upstox, prices)?,
            nse: NseArchive::new(nse)?,
            book,
            daily,
            clock,
            verifier: engine::verifier(root),
            taken: tokio::sync::Mutex::default(),
            changed: tokio::sync::Mutex::default(),
            ranges: tokio::sync::Mutex::default(),
            usual: tokio::sync::Mutex::default(),
        })))
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == SCAN_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let shared = Arc::clone(&self.0);
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(&shared.verifier, &request)
                .is_some_and(|session| Session::is_full_session(&session))
        })
        .await
        .unwrap_or(false);
        engine::answer(if !signed_in {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        } else if let Some(ask) = Ask::read(query.as_deref()) {
            Shared::answer(&self.0, &ask).await
        } else {
            refuse(StatusCode::BAD_REQUEST, "scan_invalid")
        })
    }
}

/// How NSE's shares stand now.
pub(crate) struct Standing {
    /// When their prices were read.
    pub(crate) at: IstDateTime,
    /// The day they are of: the last one any share traded on.
    pub(crate) day: Date,
    pub(crate) breadth: Breadth,
    /// The shares not counted: not traded that day, or with a new price
    /// after a split.
    pub(crate) left_out: usize,
    /// What could not be had.
    pub(crate) missing: Vec<&'static str>,
}

impl ScanRoutes {
    /// Counts the shares by their prices now.
    pub(crate) async fn standing(&self) -> Result<Standing, Fault> {
        let shared = &self.0;
        let listed = shared.book.list(Exchange::Nse).ok_or(Fault::Unavailable)?;
        let taken = shared.take(&listed).await?;
        let day = taken.day.ok_or(Fault::Unavailable)?;
        let (changed, ranges) = (shared.changed_on(day).await, shared.ranges(day).await);
        let mut missing = Vec::new();
        if changed.is_none() {
            missing.push("corporate_actions");
        }
        if ranges.is_none() {
            missing.push("year_range");
        }
        let changed = changed.unwrap_or_default();
        let (mut breadth, mut left_out) = (Breadth::default(), 0);
        for share in listed.shares() {
            let key = key_for(&share.instrument).ok();
            let traded = key
                .and_then(|key| taken.days.get(&key))
                .filter(|of| of.traded == day && !changed.contains(&share.symbol));
            let Some((of, close)) = traded.and_then(|of| Some((of, of.close?))) else {
                left_out += 1;
                continue;
            };
            breadth.count(close, of.last);
            // NSE's range is of the days before.
            let range = ranges.as_ref().and_then(|(_, of)| of.get(&share.symbol));
            if let Some(range) = range {
                breadth.year_highs += usize::from(of.high.is_some_and(|high| high >= range.high));
                breadth.year_lows += usize::from(of.low.is_some_and(|low| low <= range.low));
            }
        }
        Ok(Standing {
            at: taken.at,
            day,
            breadth,
            left_out,
            missing,
        })
    }
}

/// The answer when Upstox's prices could not be read.
pub(crate) fn unread(fault: Fault) -> Answer {
    let (status, code) = match fault {
        Fault::SignIn => (StatusCode::CONFLICT, "scan_sign_in_needed"),
        Fault::TooMany => (StatusCode::TOO_MANY_REQUESTS, "scan_busy"),
        Fault::Unavailable | Fault::None => (StatusCode::BAD_GATEWAY, "scan_unavailable"),
    };
    refuse(status, code)
}

impl Shared {
    async fn answer(self: &Arc<Self>, ask: &Ask) -> Answer {
        let Some(listed) = self.book.list(Exchange::Nse) else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "price_shares_unavailable");
        };
        let taken = match self.take(&listed).await {
            Ok(taken) => taken,
            Err(fault) => return unread(fault),
        };
        let Some(day) = taken.day else {
            return refuse(StatusCode::BAD_GATEWAY, "scan_unavailable");
        };
        let mut missing = Vec::new();
        let mut given = |found: bool, what| {
            if !found {
                missing.push(what);
            }
        };
        let changed = self.changed_on(day).await;
        given(changed.is_some(), "corporate_actions");
        let ranges = if ask.needs_ranges() {
            let ranges = self.ranges(day).await;
            given(ranges.is_some(), "year_range");
            ranges
        } else {
            None
        };
        let usual = if ask.needs_usual() {
            match self.usual(day).await {
                Some(usual) => {
                    given(usual.is_some(), "usual_volume");
                    usual
                }
                None => return refuse(StatusCode::SERVICE_UNAVAILABLE, "scan_preparing"),
            }
        } else {
            None
        };
        let mut answer = rank(
            ask,
            &listed,
            &taken,
            &Beside {
                day,
                changed: changed.unwrap_or_default(),
                ranges,
                usual,
            },
        );
        answer["missing"] = json!(missing);
        success(&answer)
    }

    /// Every share's prices, at most [`FRESH`] old.
    async fn take(&self, listed: &Listed) -> Result<Arc<Taken>, Fault> {
        // Held while they are read, so two screens never ask twice.
        let mut held = self.taken.lock().await;
        let now = self.clock.now();
        let age = |taken: &Taken| now.as_offset() - taken.at.as_offset();
        if let Some(taken) = held
            .as_ref()
            .filter(|taken| (time::Duration::ZERO..FRESH).contains(&age(taken)))
        {
            return Ok(Arc::clone(taken));
        }
        let token = self.upstox.token()?;
        let keys: Vec<String> = listed
            .shares()
            .filter_map(|share| key_for(&share.instrument).ok())
            .collect();
        let mut days = self.upstox.quotes(&keys, &token, Day::read).await?;
        // A trade dated tomorrow is a fault, not the newest day.
        days.retain(|_, day| day.traded <= now.date());
        let day = days.values().map(|day| day.traded).max();
        let taken = Arc::new(Taken { at: now, days, day });
        *held = Some(Arc::clone(&taken));
        Ok(taken)
    }

    /// The shares that split, gave a bonus or otherwise changed on `day`.
    async fn changed_on(&self, day: Date) -> Option<Arc<Changed>> {
        let mut held = self.changed.lock().await;
        if let Some((of, changed)) = held.as_ref()
            && *of == day
        {
            return Some(Arc::clone(changed));
        }
        let told = (day - TOLD_BEFORE, day.previous_day()?);
        let changed = Arc::new(changed(self.daily.actions((day, day), told).await?));
        *held = Some((day, Arc::clone(&changed)));
        Some(changed)
    }

    /// The year ranges for `day`'s session, or the newest before it.
    async fn ranges(&self, day: Date) -> Option<Ranged> {
        let mut held = self.ranges.lock().await;
        let now = self.clock.now();
        let good = held.as_ref().is_some_and(|ranges| {
            ranges.session == Some(day)
                || (time::Duration::ZERO..RANGE_RETRY)
                    .contains(&(now.as_offset() - ranges.looked.as_offset()))
        });
        if !good {
            let (session, of) = match self.read_ranges(day).await {
                Ok((session, of)) => (Some(session), Arc::new(of)),
                Err(why) => {
                    eprintln!("flinttrade-host: NSE's year ranges: {why}");
                    let kept = held.take();
                    kept.map_or_else(Default::default, |kept| (kept.session, kept.of))
                }
            };
            *held = Some(Ranges {
                session,
                looked: now,
                of,
            });
        }
        let ranges = held.as_ref()?;
        Some((ranges.session?, Arc::clone(&ranges.of)))
    }

    async fn read_ranges(&self, day: Date) -> Result<(Date, BTreeMap<String, YearRange>), String> {
        let days = std::iter::successors(Some(day), |day| day.previous_day());
        for session in days.take(RANGE_AGE) {
            let (year, month, date) = session.to_calendar_date();
            let month = u8::from(month);
            let path = format!("content/CM_52_wk_High_low_{date:02}{month:02}{year:04}.csv");
            let Some(file) = self.nse.download(&path).await? else {
                continue;
            };
            let read = tokio::task::spawn_blocking(move || {
                nse_year_range::from_nse(&String::from_utf8_lossy(&file))
            });
            let (made, ranges) =
                read.await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| {
                        let (fault, line) = (error.fault.code(), error.line);
                        format!("{path} does not read ({fault} on line {line})")
                    })?;
            if made == session {
                return Ok((made, ranges));
            }
        }
        Err("there is no file for the last week".to_owned())
    }

    /// How much of each share is traded in a usual day before `day`: `None`
    /// while the files are being downloaded, which can take a minute the
    /// first time.
    async fn usual(self: &Arc<Self>, day: Date) -> Option<Option<Arc<HashMap<String, u64>>>> {
        let mut held = self.usual.lock().await;
        match &*held {
            Usual::Read(of, usual) if *of == day => return Some(usual.clone()),
            Usual::Reading(of) if *of == day => return None,
            _ => {}
        }
        *held = Usual::Reading(day);
        drop(held);
        let shared = Arc::clone(self);
        let reading = tokio::spawn(async move {
            let usual = shared.read_usual(day).await;
            let failed = usual.is_none();
            *shared.usual.lock().await = Usual::Read(day, usual.map(Arc::new));
            if failed {
                // Tried again after a while.
                tokio::time::sleep(Duration::from_secs(300)).await;
                let mut held = shared.usual.lock().await;
                if matches!(&*held, Usual::Read(of, None) if *of == day) {
                    *held = Usual::None;
                }
            }
        });
        drop(reading);
        None
    }

    async fn read_usual(&self, day: Date) -> Option<HashMap<String, u64>> {
        let days = (day - USUAL_DAYS, day.previous_day()?);
        let usual = self.daily.usual_volumes(days, USUAL_LEAST).await?;
        // After a split as many rupees are more shares.
        let told = (days.0 - TOLD_BEFORE, days.1);
        let changed = changed(self.daily.actions((days.0, day), told).await?);
        let usual: HashMap<_, _> = usual
            .into_iter()
            .filter(|(symbol, _)| !changed.contains(symbol))
            .collect();
        (!usual.is_empty()).then_some(usual)
    }
}

/// What is known of the shares beside their prices.
struct Beside {
    /// The day of the lists.
    day: Date,
    changed: Arc<Changed>,
    ranges: Option<Ranged>,
    usual: Option<Arc<HashMap<String, u64>>>,
}

impl Beside {
    /// The year's highest and lowest price of a share, today's included. A
    /// price far outside it is a share NSE has not adjusted yet.
    fn range(&self, symbol: &str, day: &Day) -> Option<YearRange> {
        let range = self.ranges.as_ref()?.1.get(symbol)?;
        let far = Decimal::new(125, 2);
        if self.changed.contains(symbol)
            || day.last > range.high.checked_mul(far)?
            || day.last.checked_mul(far)? < range.low
        {
            return None;
        }
        Some(YearRange {
            high: day.high.map_or(range.high, |high| high.max(range.high)),
            low: day.low.map_or(range.low, |low| low.min(range.low)),
        })
    }
}

fn rank(ask: &Ask, listed: &Listed, taken: &Taken, beside: &Beside) -> Value {
    let mut untraded = 0;
    let mut among = 0;
    let mut found: HashMap<RulesInstrument, (&Share, &Day)> = HashMap::new();
    let mut snapshots = Vec::new();
    for share in listed.shares() {
        if ask.derivatives && listed.underlying(&share.symbol).is_none() {
            continue;
        }
        among += 1;
        let day = key_for(&share.instrument)
            .ok()
            .and_then(|key| taken.days.get(&key))
            .filter(|day| day.traded == beside.day);
        let id = RulesInstrument::new(share.instrument.exchange(), share.instrument.token());
        let (Some(day), Ok(id)) = (day, id) else {
            untraded += 1;
            continue;
        };
        let changed = beside.changed.contains(&share.symbol);
        let range = beside.range(&share.symbol, day);
        let usual = beside.usual.as_ref().and_then(|of| of.get(&share.symbol));
        snapshots.push(Snapshot {
            id: id.clone(),
            // A share that did not trade in the last minute still has the
            // price it was read with.
            at: taken.at,
            last: day.last,
            base: day.close.filter(|_| !changed),
            open: day.open,
            high: day.high,
            low: day.low,
            volume: day.volume,
            usual_volume: usual.map(|usual| Decimal::from(*usual)),
            year_high: range.map(|range| range.high),
            year_low: range.map(|range| range.low),
        });
        found.insert(id, (share, day));
    }
    let list = ranked(&snapshots, ask.list, &ask.filter, taken.at, ask.rows);
    let known: HashMap<_, _> = snapshots.iter().map(|of| (&of.id, of)).collect();
    let rows = list.rows.iter().filter_map(|row| {
        let (share, day) = found.get(&row.id)?;
        Some(shown(share, day, known.get(&row.id)?, row.figure))
    });
    json!({
        "list": ask.list.code(),
        "day": beside.day.to_string(),
        "as_of": taken.at,
        "year_range_for": beside.ranges.as_ref().map(|(session, _)| session.to_string()),
        "shares": among,
        "rows": rows.collect::<Vec<_>>(),
        "left_out": {
            "untraded": untraded,
            "unknown": list.left_out.unknown,
            "filtered": list.left_out.filtered,
        },
    })
}

fn shown(share: &Share, day: &Day, of: &Snapshot, figure: Decimal) -> Value {
    let text = |value: Option<Decimal>| value.map(|value| value.normalize().to_string());
    let change = of.base.and_then(|base| {
        let moved = of
            .last
            .checked_sub(base)?
            .checked_mul(Decimal::ONE_HUNDRED)?;
        Some(moved.checked_div(base)?.round_dp(2))
    });
    let mut row = Map::new();
    let mut put = |name: &str, value: Value| row.insert(name.to_owned(), value);
    put("exchange", json!(share.instrument.exchange().code()));
    put("symbol", json!(share.symbol));
    put("company", json!(share.company));
    put("instrument", json!(share.instrument));
    put("figure", json!(text(Some(figure.round_dp(2)))));
    put("last", json!(text(Some(of.last))));
    put("change_percent", json!(text(change)));
    put("previous_close", json!(text(of.base)));
    put("open", json!(text(of.open)));
    put("high", json!(text(of.high)));
    put("low", json!(text(of.low)));
    put("volume", json!(of.volume));
    put(
        "lower_limit",
        json!(text(day.limits.map(|limits| limits.0))),
    );
    put(
        "upper_limit",
        json!(text(day.limits.map(|limits| limits.1))),
    );
    if of.year_high.is_some() {
        put("year_high", json!(text(of.year_high)));
        put("year_low", json!(text(of.year_low)));
    }
    if of.usual_volume.is_some() {
        put("usual_volume", json!(text(of.usual_volume)));
    }
    Value::Object(row)
}
