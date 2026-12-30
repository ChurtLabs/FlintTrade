//! What the straddle widget shows, worked out by `flinttrade-core` and put
//! in words with `flinttrade-view`.
//!
//! Through the session, minute by minute: the at-the-money straddle's
//! premium (its strike following the money), a custom straddle or strangle
//! on any two strikes, the future, the synthetic future from put-call
//! parity (`forward::from_put_call_parity`) and the at-the-money IV on that
//! forward (the core's implied volatility, which says why when there is
//! none). The futures basis through the session: the future and the
//! synthetic future less spot, where spot is the future less its cost of
//! carry at the market's rate to expiry (the core's `forward::from_carry`,
//! read backwards), so the future trades at fair value. Now: the IV smile
//! (`chain::smile::iv_smile`) and the day P&L of the chosen straddle, as if
//! its legs were opened at the session's first minute. Every option price
//! is the market's, on the 0.05 step. Nothing here draws.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::chain::smile::iv_smile;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::forward::from_carry;
use flinttrade_core::options::implied::NoIv;
use flinttrade_view::{
    en_in,
    words::{self, desk, no_iv},
};
use rust_decimal::prelude::ToPrimitive as _;
use time::Date;

use crate::analytics::{self, Iv};
use crate::candles::{Candle, Series, decimal};
use crate::chain_view::{LIVE_PARITY_RATE, expiry_cutoff};
use crate::feed::{CANDLE_SECONDS, Feed, LOT};
use crate::instrument::Instrument;
use crate::live::prices::LivePrices;
use crate::oi_book::StrikeOi;
use crate::underlying::{Strike, Underlying, nearest, step_along};

/// Strikes either side of the money whose prices give the synthetic future.
const PARITY_EACH_SIDE: i32 = 3;

/// The session's first minute, the hour and the minute.
const OPEN: (u8, u8) = (9, 15);

/// The custom straddle's two strikes. Equal strikes make a straddle,
/// different ones a strangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Legs {
    /// The call's strike.
    pub call: Strike,
    /// The put's strike.
    pub put: Strike,
}

impl Legs {
    /// Both legs at `strike`.
    #[must_use]
    pub const fn straddle(strike: Strike) -> Self {
        Self {
            call: strike,
            put: strike,
        }
    }

    /// Whether the legs share a strike.
    #[must_use]
    pub fn is_straddle(self) -> bool {
        self.call == self.put
    }
}

/// Which premium the widget follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    /// The at-the-money straddle, its strike moving with the money.
    #[default]
    Atm,
    /// The custom legs.
    Custom,
}

/// One minute of the session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    /// The minute's last moment (or now, for the minute under way).
    pub time: IstDateTime,
    /// The future's close.
    pub future: f64,
    /// The synthetic future from put-call parity.
    pub synthetic: Option<f64>,
    /// Spot: the future less its carry to expiry.
    pub spot: Option<f64>,
    /// The strike nearest the future.
    pub atm_strike: Strike,
    /// The at-the-money call's price.
    pub atm_call: Option<f64>,
    /// The at-the-money put's price.
    pub atm_put: Option<f64>,
    /// The custom call's price.
    pub call: Option<f64>,
    /// The custom put's price.
    pub put: Option<f64>,
    /// The at-the-money IV on the synthetic future.
    pub atm_iv: Iv,
}

impl Point {
    /// The future less spot.
    #[must_use]
    pub fn basis(&self) -> Option<f64> {
        self.spot.map(|s| self.future - s)
    }

    /// The synthetic future less spot.
    #[must_use]
    pub fn synthetic_basis(&self) -> Option<f64> {
        self.synthetic.zip(self.spot).map(|(f, s)| f - s)
    }

    /// The call's and the put's price of `strategy`, once both have one.
    #[must_use]
    pub fn legs(&self, strategy: Strategy) -> Option<(f64, f64)> {
        match strategy {
            Strategy::Atm => self.atm_call.zip(self.atm_put),
            Strategy::Custom => self.call.zip(self.put),
        }
    }

    /// The premium of `strategy`, once both its legs have a price.
    #[must_use]
    pub fn premium(&self, strategy: Strategy) -> Option<f64> {
        self.legs(strategy).map(|(call, put)| call + put)
    }
}

/// The market now, as the widget reads it: the live prices, or the test
/// market's.
#[derive(Clone, Debug)]
pub struct Now {
    /// The moment.
    pub at: IstDateTime,
    /// The options' last moment.
    pub cutoff: IstDateTime,
    /// The rate the forward is worked out at.
    pub rate: RiskFreeRate,
    /// The future's price.
    pub future: f64,
    /// Units in a lot.
    pub lot: u32,
    /// What the options are written on.
    pub underlying: Underlying,
    /// The strikes listed for the expiry, lowest first.
    pub listed: Vec<Strike>,
    /// Every strike with a price on both sides, lowest first.
    pub quotes: Vec<analytics::Quote>,
    /// Open interest by strike, where the smile's rows take it.
    pub oi: Vec<StrikeOi>,
}

impl Now {
    /// The test market now.
    #[must_use]
    pub fn from_feed(feed: &Feed) -> Self {
        Self {
            at: feed.now(),
            cutoff: feed.expiry,
            rate: feed.rate(),
            future: feed.ltp,
            lot: LOT,
            underlying: Underlying::NIFTY,
            listed: feed.listed(),
            quotes: feed
                .chain
                .iter()
                .map(|r| (r.strike, r.call.ltp, r.put.ltp))
                .collect(),
            oi: feed.oi.now(),
        }
    }

    /// `underlying`'s live prices at `at`: the nearest expiry's strikes
    /// that have a price on both sides. `None` until the engine has named
    /// the contracts and the future has a price.
    #[must_use]
    pub fn from_live(live: &LivePrices, underlying: Underlying, at: IstDateTime) -> Option<Self> {
        let chain = live.book()?.chain(underlying)?;
        let price = |instrument| live.live_quote(instrument)?.last.to_f64();
        Some(Self {
            at,
            cutoff: expiry_cutoff(underlying, chain.option_expiry?),
            rate: RiskFreeRate::new(LIVE_PARITY_RATE, at.date()).ok()?,
            future: live.options_follow(underlying)?.last.to_f64()?,
            lot: chain.option_lot.filter(|&lot| lot > 0)?,
            underlying,
            listed: chain.strikes(),
            quotes: chain
                .strikes()
                .into_iter()
                .filter_map(|strike| {
                    Some((
                        f64::from(strike),
                        price(Instrument::option(underlying, OptionKind::Call, strike))?,
                        price(Instrument::option(underlying, OptionKind::Put, strike))?,
                    ))
                })
                .collect(),
            oi: Vec::new(),
        })
    }

    /// The listed strike nearest the future.
    #[must_use]
    pub fn atm(&self) -> Strike {
        atm_of(self.future, &self.listed)
    }

    /// The price of the option at `strike`, when it has one.
    fn price(&self, kind: OptionKind, strike: Strike) -> Option<f64> {
        let (_, call, put) = self
            .quotes
            .iter()
            .find(|q| (q.0 - f64::from(strike)).abs() < 1e-6)?;
        Some(match kind {
            OptionKind::Call => *call,
            OptionKind::Put => *put,
        })
    }
}

/// The closes of one instrument's candles through a day, oldest first, for
/// the price at a minute: the last one at or before it.
struct Closes(Vec<(IstDateTime, f64)>);

impl Closes {
    fn of(series: Option<Series>, day: Date) -> Self {
        Self(
            series
                .iter()
                .flat_map(|s| s.candles.iter())
                .filter(|c| c.time.date() == day)
                .map(|c| (c.time, c.close))
                .collect(),
        )
    }

    fn at(&self, minute: IstDateTime) -> Option<f64> {
        let next = self.0.partition_point(|(time, _)| *time <= minute);
        Some(self.0.get(next.checked_sub(1)?)?.1)
    }
}

/// What the points kept were worked out for: other legs, another
/// underlying or expiry, another day, or past candles read since, and all
/// of them are worked out again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    underlying: Underlying,
    legs: Legs,
    cutoff: IstDateTime,
    day: Date,
    first: IstDateTime,
    past: u64,
}

/// The session's points, kept between ticks so only the newest minute is
/// worked out again.
#[derive(Clone, Debug, Default)]
pub struct Session {
    key: Option<Key>,
    /// One point a minute, oldest first.
    pub points: Vec<Point>,
}

/// The spot whose forward at `rate` over `years` is `future`: the future
/// less its cost of carry, from the core's `forward::from_carry` (a forward
/// is spot times its carry, so spot is the future over the carry of one
/// rupee). `None` when the core cannot price the carry.
#[must_use]
pub fn spot_of(future: f64, rate: RiskFreeRate, years: f64) -> Option<f64> {
    let carry = from_carry(1.0, rate, 0.0, years).ok()?.price;
    (future.is_finite() && future > 0.0 && carry > 0.0).then_some(future / carry)
}

fn atm_of(forward: f64, listed: &[Strike]) -> Strike {
    nearest(listed, decimal(forward)).unwrap_or(Strike::rupees(0))
}

/// `strike` and the [`PARITY_EACH_SIDE`] listed either side of it.
fn around(strike: Strike, listed: &[Strike]) -> Vec<Strike> {
    let each = i64::from(PARITY_EACH_SIDE);
    let mut near: Vec<Strike> = (-each..=each)
        .map(|steps| step_along(listed, strike, steps))
        .collect();
    near.dedup();
    near
}

/// The at-the-money IV from its call and put: the mean of both when both
/// have one, else the one there is, else the call's reason.
fn mid(call: Iv, put: Iv) -> Iv {
    match (call.value(), put.value()) {
        (Some(c), Some(p)) => Iv::Value((c + p) / 2.0),
        (Some(v), None) | (None, Some(v)) => Iv::Value(v),
        (None, None) => call,
    }
}

/// What a minute's point is worked out from.
#[derive(Clone, Copy)]
struct Minute {
    /// The minute's last moment, or now.
    at: IstDateTime,
    /// The options' last moment.
    cutoff: IstDateTime,
    rate: RiskFreeRate,
    future: f64,
    /// The index's price, when it was seen.
    spot: Option<f64>,
}

/// The last moment of the minute that starts at `start`, or `now` while it
/// is under way.
fn minute_end(start: IstDateTime, now: IstDateTime) -> IstDateTime {
    let end = IstDateTime::from_offset(
        start.as_offset() + time::Duration::seconds(CANDLE_SECONDS as i64 - 1),
    );
    if end.unix_millis() > now.unix_millis() {
        now
    } else {
        end
    }
}

fn point(
    m: Minute,
    legs: Legs,
    listed: &[Strike],
    price: impl Fn(OptionKind, Strike) -> Option<f64>,
) -> Point {
    let atm = atm_of(m.future, listed);
    let quotes: Vec<analytics::Quote> = around(atm, listed)
        .into_iter()
        .filter_map(|k| {
            Some((
                f64::from(k),
                price(OptionKind::Call, k)?,
                price(OptionKind::Put, k)?,
            ))
        })
        .collect();
    let priced = analytics::price(&quotes, years_to_expiry(m.at, m.cutoff), m.rate);
    let centre = priced
        .strikes
        .iter()
        .find(|s| (s.strike - f64::from(atm)).abs() < 1e-6);
    Point {
        time: m.at,
        future: m.future,
        synthetic: priced.forward.map(|f| f.price),
        spot: m.spot,
        atm_strike: atm,
        atm_call: centre.map(|s| s.call.ltp),
        atm_put: centre.map(|s| s.put.ltp),
        call: price(OptionKind::Call, legs.call),
        put: price(OptionKind::Put, legs.put),
        atm_iv: centre.map_or(Iv::NoForward, |s| mid(s.call.iv, s.put.iv)),
    }
}

impl Session {
    /// Brings the points up to the market now, for `legs`.
    pub fn update(&mut self, feed: &Feed, legs: Legs) {
        let start = feed
            .candles
            .iter()
            .position(|c| c.time.date() == feed.session_date)
            .unwrap_or(feed.candles.len());
        let candles: Vec<&Candle> = feed.candles.iter().skip(start).collect();
        let listed = feed.listed();
        let first = candles.first().map(|c| c.time);
        let Some(first) = first else {
            self.points.clear();
            self.key = None;
            return;
        };
        let key = Key {
            underlying: Underlying::NIFTY,
            legs,
            cutoff: feed.expiry,
            day: feed.session_date,
            first,
            past: 0,
        };
        if self.key != Some(key) || self.points.len() > candles.len() {
            self.key = Some(key);
            self.points.clear();
        }
        // The newest point may be of a minute still open.
        let keep = self.points.len().saturating_sub(1);
        self.points.truncate(keep);
        self.points.extend(candles.iter().skip(keep).map(|c| {
            let at = minute_end(c.time, feed.now());
            let years = years_to_expiry(at, feed.expiry);
            let minute = Minute {
                at,
                cutoff: feed.expiry,
                rate: feed.rate(),
                future: c.close,
                spot: spot_of(c.close, feed.rate(), years),
            };
            point(minute, legs, &listed, |kind, strike| {
                Some(feed.option_at(kind, f64::from(strike), c.close, at))
            })
        }));
    }

    /// Brings the points up to `now` on `underlying`'s live prices, for
    /// `legs`: a point for every minute of the day the future has a candle
    /// of, from the first in which the legs at the money both have a
    /// price. An option that did not trade in a minute keeps the price it
    /// had.
    pub fn follow(&mut self, live: &LivePrices, legs: Legs, now: &Now) {
        let underlying = now.underlying;
        let future = live
            .series(Instrument::future(underlying))
            .map(|s| s.candles)
            .unwrap_or_default();
        // The last day the future traded: before the open that is the
        // session before.
        let day = future
            .iter()
            .last()
            .map_or_else(|| now.at.date(), |c| c.time.date());
        let of = |instrument| Closes::of(live.series(instrument), day);
        let candles: Vec<&Candle> = future.iter().filter(|c| c.time.date() == day).collect();
        let Some(first) = candles.first().map(|c| c.time) else {
            self.points.clear();
            self.key = None;
            return;
        };
        let spot = Closes::of(live.index_series(underlying), day);
        let key = Key {
            underlying,
            legs,
            cutoff: now.cutoff,
            day,
            first,
            past: live.past_reads(),
        };
        if self.key != Some(key) {
            self.key = Some(key);
            self.points.clear();
        }
        // The newest two may still change: the minute under way, and the
        // one before it, whose last trades may only now have arrived.
        let keep = self.points.len().saturating_sub(2);
        self.points.truncate(keep);
        let from = self.points.last().map(|p| p.time);
        let mut options: BTreeMap<(bool, Strike), Closes> = BTreeMap::new();
        for candle in candles {
            let at = minute_end(candle.time, now.at);
            if from.is_some_and(|from| at.unix_millis() <= from.unix_millis()) {
                continue;
            }
            let mut price = |kind: OptionKind, strike: Strike| {
                let call = kind == OptionKind::Call;
                options
                    .entry((call, strike))
                    .or_insert_with(|| {
                        of(if call {
                            Instrument::option(underlying, OptionKind::Call, strike)
                        } else {
                            Instrument::option(underlying, OptionKind::Put, strike)
                        })
                    })
                    .at(candle.time)
            };
            // Read first, as the point asks for them.
            let near = around(atm_of(candle.close, &now.listed), &now.listed)
                .into_iter()
                .chain([legs.call, legs.put]);
            let mut seen = BTreeMap::new();
            for strike in near {
                for kind in [OptionKind::Call, OptionKind::Put] {
                    seen.insert((kind == OptionKind::Call, strike), price(kind, strike));
                }
            }
            let minute = Minute {
                at,
                cutoff: now.cutoff,
                rate: now.rate,
                future: candle.close,
                spot: spot.at(candle.time),
            };
            let point = point(minute, legs, &now.listed, |kind, strike| {
                *seen.get(&(kind == OptionKind::Call, strike))?
            });
            if self.points.is_empty() && point.legs(Strategy::Atm).is_none() {
                continue;
            }
            self.points.push(point);
        }
    }
}

/// The smile now.
#[derive(Clone, Debug, PartialEq)]
pub struct SmileView {
    /// `(strike, call IV, put IV, mid IV)`, IVs in percent, lowest strike
    /// first; 0 where a side has none.
    pub points: Vec<(f64, f64, f64, f64)>,
    /// At-the-money IV, in words.
    pub atm_iv: String,
    /// The 25-delta skew, in words.
    pub skew: String,
    /// Which strikes have no IV and why, or nothing when all do.
    pub missing: Option<String>,
}

/// The widget's figures, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct StraddleView {
    /// What is followed: `24,000 straddle`, `23,900 CE + 24,100 PE strangle`.
    pub name: String,
    /// The premium through the session: `(minute, premium)`.
    pub premium: Vec<(f64, f64)>,
    /// The future through the session.
    pub future: Vec<(f64, f64)>,
    /// The synthetic future through the session.
    pub synthetic: Vec<(f64, f64)>,
    /// The at-the-money IV in percent through the session, where there is
    /// one.
    pub iv: Vec<(f64, f64)>,
    /// The future less spot through the session.
    pub basis: Vec<(f64, f64)>,
    /// The synthetic future less spot through the session, where there is
    /// a synthetic future.
    pub synthetic_basis: Vec<(f64, f64)>,
    /// The minutes there are figures for.
    pub minutes: usize,
    /// Where the strike at the money moved: the minute, the premium there
    /// and whether it moved up.
    pub moves: Vec<(f64, f64, bool)>,
    /// Labels on round times: `(minute, "11:00")`.
    pub hours: Vec<(f64, String)>,
    /// The premium now.
    pub premium_now: String,
    /// The premium now, as its axis words it.
    pub last: Option<(f64, String)>,
    /// When the figures start: since the open, or since the first minute
    /// this desk has prices for.
    pub since: String,
    /// Its change since the session's first minute, and in percent.
    pub change: String,
    /// Whether the premium is up (`Some(true)`), down or flat since then.
    pub up: Option<bool>,
    /// The future now.
    pub future_now: String,
    /// The synthetic future now.
    pub synthetic_now: String,
    /// Spot now.
    pub spot_now: String,
    /// The future less spot now, in points.
    pub basis_now: String,
    /// The basis as a share of spot now.
    pub basis_percent_now: String,
    /// The synthetic future less the future now, in points.
    pub parity_gap_now: String,
    /// The strike the straddle sits at now (the call's, for a strangle).
    pub strike_now: String,
    /// The call and its price now, then the put and its.
    pub legs_now: [(String, String); 2],
    /// The premium as a share of the future.
    pub width_now: String,
    /// Whole days to expiry.
    pub days_now: String,
    /// The at-the-money IV now, or why there is none.
    pub atm_iv_now: String,
    /// Minutes in the session with no at-the-money IV.
    pub minutes_without_iv: usize,
    /// The chosen straddle's day P&L, in rupees.
    pub pnl: String,
    /// Whether the P&L is a profit (`Some(true)`), a loss or nothing.
    pub pnl_up: Option<bool>,
    /// The smile now.
    pub smile: SmileView,
}

fn rupees(value: f64) -> String {
    en_in::rupees(decimal(value), 2)
}

fn number(value: f64, places: u32) -> String {
    en_in::number(decimal(value), places)
}

fn signed(value: f64) -> String {
    en_in::signed(decimal(value), 2)
}

fn iv_text(iv: Iv) -> String {
    match iv {
        Iv::Value(v) => en_in::percent(decimal(v * 100.0), 2),
        Iv::None(why) => format!("{}: {}", desk::NO_IV, no_iv(why)),
        Iv::NoForward | Iv::NotSent => format!("{}: {}", desk::NO_IV, desk::NOT_AVAILABLE),
    }
}

/// The name of what `strategy` follows.
#[must_use]
pub fn name(strategy: Strategy, legs: Legs, atm: Strike) -> String {
    match strategy {
        Strategy::Atm => format!("{} {}", desk::ATM_STRADDLE, atm.label()),
        Strategy::Custom if legs.is_straddle() => {
            format!("{} {}", legs.call.label(), desk::STRADDLE)
        }
        Strategy::Custom => format!(
            "{} {} + {} {} {}",
            legs.call.label(),
            words::option_kind(OptionKind::Call),
            legs.put.label(),
            words::option_kind(OptionKind::Put),
            desk::STRANGLE
        ),
    }
}

/// The day P&L of `lots` of each leg of `strategy`, sold (`side` Sell) or
/// bought at the session's first minute and marked at the market `now`. For
/// the at-the-money straddle the legs are at the first minute's strike.
#[must_use]
pub fn day_pnl(
    session: &Session,
    now: &Now,
    strategy: Strategy,
    legs: Legs,
    side: Side,
    lots: u32,
) -> Option<Decimal> {
    let first = session.points.iter().find(|p| p.legs(strategy).is_some())?;
    let (call_entry, put_entry) = first.legs(strategy)?;
    let units = i64::from(lots.max(1)) * i64::from(now.lot);
    let held = match strategy {
        Strategy::Atm => Legs::straddle(first.atm_strike),
        Strategy::Custom => legs,
    };
    let signed = Decimal::from(side.sign() * units);
    let leg = |kind, strike, entry: f64| {
        Some(signed * (decimal(now.price(kind, strike)?) - decimal(entry)))
    };
    Some(leg(OptionKind::Call, held.call, call_entry)? + leg(OptionKind::Put, held.put, put_entry)?)
}

/// The minutes between the labels under a plot of `minutes`: about six of
/// them, on round times.
fn label_every(minutes: usize) -> u8 {
    match minutes {
        0..=30 => 5,
        31..=60 => 10,
        61..=90 => 15,
        91..=200 => 30,
        _ => 60,
    }
}

/// Works out the widget's figures from `session`, brought up to date for
/// `legs`, and the market `now`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn build(
    session: &Session,
    now: &Now,
    strategy: Strategy,
    legs: Legs,
    side: Side,
    lots: u32,
) -> StraddleView {
    let points = &session.points;
    let through = |f: &dyn Fn(&Point) -> Option<f64>| -> Vec<(f64, f64)> {
        #[allow(clippy::cast_precision_loss)]
        points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| f(p).map(|v| (i as f64, v)))
            .collect()
    };
    let premium = through(&|p| p.premium(strategy));
    let every = label_every(points.len());
    #[allow(clippy::cast_precision_loss)]
    let hours = points
        .iter()
        .enumerate()
        .filter(|(_, p)| p.time.time().minute() % every == 0)
        .map(|(i, p)| (i as f64, en_in::time_hm(p.time.time())))
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let moves = points
        .windows(2)
        .enumerate()
        .filter(|(_, w)| strategy == Strategy::Atm && w[0].atm_strike != w[1].atm_strike)
        .filter_map(|(i, w)| {
            let up = w[1].atm_strike > w[0].atm_strike;
            w[1].premium(strategy).map(|v| ((i + 1) as f64, v, up))
        })
        .collect();
    let last = points.last();
    let open = premium.first().map(|&(_, v)| v);
    let latest = premium.last().map(|&(_, v)| v);
    let (change, up) = match (open, latest) {
        (Some(o), Some(n)) => {
            let moved = decimal(n) - decimal(o);
            let pct = if o > 0.0 {
                en_in::percent(decimal((n - o) / o * 100.0), 2)
            } else {
                desk::NOT_AVAILABLE.to_owned()
            };
            let up = (!moved.is_zero()).then(|| moved.is_sign_positive());
            (format!("{} ({pct})", en_in::signed(moved, 2)), up)
        }
        _ => (desk::NOT_AVAILABLE.to_owned(), None),
    };
    let since = points
        .iter()
        .find(|p| p.premium(strategy).is_some())
        .map(|p| p.time.time())
        .filter(|t| (t.hour(), t.minute()) != OPEN)
        .map_or_else(
            || desk::SINCE_OPEN.to_owned(),
            |t| format!("{} {}", desk::SINCE, en_in::time_hm(t)),
        );
    let atm = last.map_or_else(|| now.atm(), |p| p.atm_strike);
    let held = match strategy {
        Strategy::Atm => Legs::straddle(atm),
        Strategy::Custom => legs,
    };
    let prices = last.and_then(|p| p.legs(strategy));
    let not_known = || desk::NOT_AVAILABLE.to_owned();
    let leg = |kind, strike: Strike, price: Option<f64>| {
        (
            format!("{} {}", strike.label(), words::option_kind(kind)),
            price.map_or_else(not_known, rupees),
        )
    };
    let pnl = day_pnl(session, now, strategy, legs, side, lots);
    let days = (now.cutoff.date() - now.at.date()).whole_days().max(0);
    StraddleView {
        name: name(strategy, legs, atm),
        last: latest.map(|v| (v, number(v, 2))),
        premium,
        future: through(&|p| Some(p.future)),
        synthetic: through(&|p| p.synthetic),
        iv: through(&|p| p.atm_iv.value().map(|v| v * 100.0)),
        basis: through(&Point::basis),
        synthetic_basis: through(&Point::synthetic_basis),
        minutes: points.len(),
        moves,
        hours,
        premium_now: latest.map_or_else(not_known, rupees),
        since,
        change,
        up,
        future_now: last.map_or_else(not_known, |p| number(p.future, 2)),
        synthetic_now: last
            .and_then(|p| p.synthetic)
            .map_or_else(not_known, |s| number(s, 2)),
        spot_now: last
            .and_then(|p| p.spot)
            .map_or_else(not_known, |s| number(s, 2)),
        basis_now: last.and_then(Point::basis).map_or_else(not_known, signed),
        basis_percent_now: last
            .and_then(|p| p.basis().zip(p.spot))
            .filter(|(_, s)| *s > 0.0)
            .map_or_else(not_known, |(b, s)| {
                en_in::percent(decimal(b / s * 100.0), 3)
            }),
        parity_gap_now: last
            .and_then(|p| p.synthetic.map(|f| f - p.future))
            .map_or_else(not_known, signed),
        strike_now: held.call.label(),
        legs_now: [
            leg(OptionKind::Call, held.call, prices.map(|p| p.0)),
            leg(OptionKind::Put, held.put, prices.map(|p| p.1)),
        ],
        width_now: latest
            .filter(|_| now.future > 0.0)
            .map_or_else(not_known, |v| {
                en_in::percent(decimal(v / now.future * 100.0), 2)
            }),
        days_now: en_in::number(Decimal::from(days), 0),
        atm_iv_now: last.map_or_else(|| iv_text(Iv::NoForward), |p| iv_text(p.atm_iv)),
        minutes_without_iv: points.iter().filter(|p| p.atm_iv.value().is_none()).count(),
        pnl: pnl.map_or_else(not_known, |p| {
            let text = en_in::rupees(p.abs(), 2);
            if p.round_dp(2).is_zero() {
                text
            } else if p.is_sign_negative() {
                format!("-{text}")
            } else {
                format!("+{text}")
            }
        }),
        pnl_up: pnl
            .map(|p| p.round_dp(2))
            .filter(|p| !p.is_zero())
            .map(|p| p.is_sign_positive()),
        smile: smile(now),
    }
}

/// The smile now: the core's IVs of the chain's prices on the synthetic
/// future, through the core's smile.
#[must_use]
pub fn smile(now: &Now) -> SmileView {
    let years = years_to_expiry(now.at, now.cutoff);
    let priced = analytics::price(&now.quotes, years, now.rate);
    let rows = analytics::chain_rows(&priced, &now.oi, u64::from(now.lot));
    let forward = priced.forward.map_or(now.future, |f| f.price);
    let smile = iv_smile(&rows, forward);
    let mut missing: Vec<NoIv> = Vec::new();
    let mut without = 0;
    for s in &priced.strikes {
        let reasons: Vec<NoIv> = [s.call.iv, s.put.iv]
            .iter()
            .filter_map(|iv| match iv {
                Iv::None(why) => Some(*why),
                _ => None,
            })
            .collect();
        if !reasons.is_empty() {
            without += 1;
            for r in reasons {
                if !missing.contains(&r) {
                    missing.push(r);
                }
            }
        }
    }
    let missing = (without > 0).then(|| {
        let why: Vec<&str> = missing.iter().map(|&r| no_iv(r)).collect();
        format!(
            "{} {} {} ({})",
            desk::NO_IV_AT,
            en_in::quantity(without),
            desk::STRIKES,
            why.join(", ")
        )
    });
    SmileView {
        points: smile
            .points
            .iter()
            .map(|p| (p.strike, p.call_iv, p.put_iv, p.mid_iv))
            .collect(),
        atm_iv: en_in::percent(decimal(smile.atm_iv), 2),
        skew: format!("{}%", en_in::signed(decimal(smile.skew), 2)),
        missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::options::black76::Black76;
    use flinttrade_core::options::forward::{ParityQuote, from_put_call_parity};
    use time::Month;

    fn feed() -> Feed {
        let mut feed = Feed::test_market(
            4,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        );
        // Into the next session: an hour and a half.
        for _ in 0..5_400 {
            feed.step();
        }
        feed.reprice();
        feed
    }

    #[::core::prelude::v1::test]
    fn one_point_a_minute_from_the_open_with_the_cores_figures() {
        let feed = feed();
        let mut session = Session::default();
        let legs = Legs {
            call: Strike::rupees(24_100),
            put: Strike::rupees(23_900),
        };
        session.update(&feed, legs);
        // An hour and a half from the open: 90 minutes, the last still
        // under way, the first at the session's first candle.
        assert_eq!(session.points.len(), 90);
        let first = session.points[0];
        let open = feed
            .candles
            .iter()
            .find(|c| c.time.date() == feed.session_date)
            .expect("the session's first candle");
        // A point is priced at its minute's last second.
        assert_eq!(first.time.unix_millis(), open.time.unix_millis() + 59_000);
        let p = session.points[40];
        // The premium is the legs' Black-76 prices, at the minute's end.
        assert_eq!(
            p.premium(Strategy::Custom),
            p.call.zip(p.put).map(|(c, p)| c + p)
        );
        assert_eq!(
            p.call,
            Some(feed.option_at(OptionKind::Call, 24_100.0, p.future, p.time))
        );
        assert_eq!(p.atm_strike, atm_of(p.future, &feed.listed()));
        // The synthetic future is the core's parity on those prices.
        let quotes: Vec<ParityQuote> = (-3..=3)
            .map(|i| {
                let k = f64::from(p.atm_strike) + 50.0 * f64::from(i);
                ParityQuote {
                    strike: k,
                    call: feed.option_at(OptionKind::Call, k, p.future, p.time),
                    put: feed.option_at(OptionKind::Put, k, p.future, p.time),
                }
            })
            .collect();
        let years = years_to_expiry(p.time, feed.expiry);
        let parity = from_put_call_parity(&quotes, feed.rate(), years).expect("forward");
        assert_eq!(p.synthetic, Some(parity.price));
        // The ATM IV is the core's on that forward.
        let k = f64::from(p.atm_strike);
        let call_iv = Black76::new(OptionKind::Call, parity.price, k, years, feed.rate())
            .expect("option")
            .implied_volatility(p.atm_call.expect("call"))
            .expect("iv");
        let put_iv = Black76::new(OptionKind::Put, parity.price, k, years, feed.rate())
            .expect("option")
            .implied_volatility(p.atm_put.expect("put"))
            .expect("iv");
        assert_eq!(p.atm_iv, Iv::Value((call_iv + put_iv) / 2.0));
        // And near the test market's smile that priced it.
        assert!((call_iv - crate::feed::smile(p.future, k)).abs() < 0.01);
    }

    #[::core::prelude::v1::test]
    fn a_tick_reworks_only_the_newest_minute() {
        let mut feed = feed();
        let legs = Legs::straddle(Strike::rupees(24_000));
        let mut session = Session::default();
        session.update(&feed, legs);
        for _ in 0..75 {
            feed.step();
        }
        feed.reprice();
        session.update(&feed, legs);
        let mut fresh = Session::default();
        fresh.update(&feed, legs);
        assert_eq!(session.points, fresh.points);
        // New legs start again.
        let other = Legs::straddle(Strike::rupees(24_050));
        session.update(&feed, other);
        let mut again = Session::default();
        again.update(&feed, other);
        assert_eq!(session.points, again.points);
    }

    #[::core::prelude::v1::test]
    fn the_view_reads_in_words() {
        let feed = feed();
        let legs = Legs {
            call: Strike::rupees(24_100),
            put: Strike::rupees(23_900),
        };
        let mut session = Session::default();
        session.update(&feed, legs);
        let view = build(
            &session,
            &Now::from_feed(&feed),
            Strategy::Custom,
            legs,
            Side::Sell,
            1,
        );
        assert_eq!(view.name, "24,100 CE + 23,900 PE Strangle");
        assert_eq!(view.premium.len(), 90);
        assert_eq!(view.future.len(), 90);
        assert!(view.premium_now.starts_with('₹'));
        let legs_now: Vec<&str> = view.legs_now.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(legs_now, vec!["24,100 CE", "23,900 PE"]);
        assert!(view.legs_now.iter().all(|(_, v)| v.starts_with('₹')));
        assert_eq!(
            view.last.as_ref().map(|l| l.0),
            view.premium.last().map(|p| p.1)
        );
        assert_eq!(view.since, desk::SINCE_OPEN);
        assert!(view.width_now.ends_with('%'));
        // A label every quarter of an hour, an hour and a half in.
        let times: Vec<&str> = view.hours.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(
            times,
            vec!["09:15", "09:30", "09:45", "10:00", "10:15", "10:30"]
        );
        assert_eq!(view.hours[3].0, 45.0);
        assert!(view.atm_iv_now.ends_with('%'));
        assert_eq!(view.minutes_without_iv, 0);
        assert_eq!(view.iv.len(), 90);
        let atm = build(
            &session,
            &Now::from_feed(&feed),
            Strategy::Atm,
            legs,
            Side::Sell,
            1,
        );
        assert!(atm.name.starts_with(desk::ATM_STRADDLE));
        assert_eq!(
            name(
                Strategy::Custom,
                Legs::straddle(Strike::rupees(24_000)),
                Strike::rupees(24_000)
            ),
            "24,000 Straddle"
        );
    }

    #[::core::prelude::v1::test]
    fn the_basis_is_the_carry_to_expiry() {
        let feed = feed();
        let legs = Legs::straddle(Strike::rupees(24_000));
        let mut session = Session::default();
        session.update(&feed, legs);
        let p = session.points[40];
        let years = years_to_expiry(p.time, feed.expiry);
        let spot = p.spot.expect("spot");
        // Carried to expiry by the core, the spot is the future again.
        let carried = from_carry(spot, feed.rate(), 0.0, years)
            .expect("forward")
            .price;
        assert!((carried - p.future).abs() < 1e-6);
        // So the basis is the carry: positive at a positive rate.
        let basis = p.basis().expect("basis");
        assert!(basis > 0.0);
        assert!((basis / spot - ((feed.rate().rate() * years).exp() - 1.0)).abs() < 1e-9);
        // The synthetic future sits on the future, give or take the price
        // step, so their bases nearly agree.
        let synthetic = p.synthetic.expect("synthetic");
        assert_eq!(p.synthetic_basis(), Some(synthetic - spot));
        assert!((synthetic - p.future).abs() < 1.0);
        // The view: one point a minute, signed points and a share of spot.
        let view = build(
            &session,
            &Now::from_feed(&feed),
            Strategy::Atm,
            legs,
            Side::Sell,
            1,
        );
        assert_eq!(view.basis.len(), 90);
        assert_eq!(view.synthetic_basis.len(), 90);
        assert!(view.basis.iter().all(|&(_, b)| b > 0.0));
        assert!(view.basis_now.starts_with('+'));
        assert!(view.basis_percent_now.ends_with('%'));
        assert!(!view.spot_now.is_empty() && view.spot_now != desk::NOT_AVAILABLE);
        assert_ne!(view.parity_gap_now, desk::NOT_AVAILABLE);
        // The basis shrinks toward expiry and is nothing at it.
        let rate = feed.rate();
        let gap = |days: f64| 24_000.0 - spot_of(24_000.0, rate, days / 365.0).expect("spot");
        assert!(0.0 < gap(1.0) && gap(1.0) < gap(7.0) && gap(7.0) < gap(30.0));
        assert_eq!(spot_of(24_000.0, rate, 0.0), Some(24_000.0));
        assert_eq!(spot_of(24_000.0, rate, -0.01), Some(24_000.0));
        assert_eq!(spot_of(f64::NAN, rate, 0.1), None);
        assert_eq!(spot_of(0.0, rate, 0.1), None);
        // With no session there is nothing to say.
        let empty = build(
            &Session::default(),
            &Now::from_feed(&feed),
            Strategy::Atm,
            legs,
            Side::Sell,
            1,
        );
        assert!(empty.basis.is_empty());
        for text in [
            &empty.spot_now,
            &empty.basis_now,
            &empty.basis_percent_now,
            &empty.parity_gap_now,
        ] {
            assert_eq!(text, desk::NOT_AVAILABLE);
        }
    }

    #[::core::prelude::v1::test]
    fn day_pnl_is_the_books_from_the_first_minute() {
        let feed = feed();
        let legs = Legs::straddle(Strike::rupees(24_000));
        let mut session = Session::default();
        session.update(&feed, legs);
        let first = session.points[0];
        let short = day_pnl(
            &session,
            &Now::from_feed(&feed),
            Strategy::Custom,
            legs,
            Side::Sell,
            2,
        )
        .expect("pnl");
        let long = day_pnl(
            &session,
            &Now::from_feed(&feed),
            Strategy::Custom,
            legs,
            Side::Buy,
            2,
        )
        .expect("pnl");
        assert_eq!(short, -long);
        let now =
            feed.price(Instrument::nifty_call(24_000)) + feed.price(Instrument::nifty_put(24_000));
        let expected = (decimal(first.premium(Strategy::Custom).expect("premium")) - decimal(now))
            * Decimal::from(2 * LOT);
        assert_eq!(short, expected);
        // The ATM straddle is marked at the first minute's strike.
        let atm = day_pnl(
            &session,
            &Now::from_feed(&feed),
            Strategy::Atm,
            legs,
            Side::Sell,
            1,
        )
        .expect("pnl");
        let k = first.atm_strike.whole().expect("rupees");
        let now = decimal(feed.price(Instrument::nifty_call(k)))
            + decimal(feed.price(Instrument::nifty_put(k)));
        assert_eq!(
            atm,
            (decimal(first.premium(Strategy::Atm).expect("premium")) - now) * Decimal::from(LOT)
        );
        assert_eq!(
            day_pnl(
                &Session::default(),
                &Now::from_feed(&feed),
                Strategy::Atm,
                legs,
                Side::Sell,
                1
            ),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn the_smile_is_the_cores_and_names_what_has_no_iv() {
        let feed = feed();
        let smile = smile(&Now::from_feed(&feed));
        assert_eq!(smile.points.len(), feed.chain.len());
        assert!(smile.points.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(smile.atm_iv.ends_with('%'));
        assert!(smile.skew.ends_with('%'));
        // Near the money every strike has an IV, close to the test market's smile.
        let near = smile
            .points
            .iter()
            .find(|p| (p.0 - feed.atm_strike).abs() < 1e-6)
            .expect("atm");
        assert!((near.3 / 100.0 - crate::feed::smile(feed.ltp, near.0)).abs() < 0.01);
        if let Some(missing) = &smile.missing {
            assert!(missing.starts_with(desk::NO_IV_AT));
        }
        assert!((mid(Iv::Value(0.1), Iv::Value(0.2)).value().expect("iv") - 0.15).abs() < 1e-12);
        assert_eq!(
            mid(Iv::None(NoIv::NoTimeValue), Iv::Value(0.2)),
            Iv::Value(0.2)
        );
        assert_eq!(
            mid(Iv::None(NoIv::NoTimeValue), Iv::None(NoIv::Expired)),
            Iv::None(NoIv::NoTimeValue)
        );
        assert_eq!(iv_text(Iv::None(NoIv::Expired)), "No IV: expired");
        assert_eq!(iv_text(Iv::Value(0.1234)), "12.34%");
    }

    #[::core::prelude::v1::test]
    fn the_live_straddle_starts_at_its_first_price_and_marks_the_strikes_moves() {
        use crate::live::book::{IdBook, testing::answer_for};
        use flinttrade_view::engine::PriceQuote;
        let day = Date::from_calendar_date(2026, Month::December, 14).expect("date");
        let time = |h: u8, m: u8, s: u8| {
            IstDateTime::new(day, time::Time::from_hms(h, m, s).expect("time"))
        };
        let mut answer = answer_for(
            "NIFTY",
            "NSE_INDEX:Nifty 50",
            100,
            &["23950", "24000", "24050"],
            65,
        );
        answer.options.expiry = Date::from_calendar_date(2026, Month::December, 17).expect("date");
        let mut book = IdBook::default();
        book.take_contracts(&answer);
        let mut live = LivePrices::default();
        live.set_book(book);
        let mut trade = |id: u32, price: i64, at: IstDateTime| {
            live.apply(
                &PriceQuote {
                    instrument: format!("NFO:{id}"),
                    detail: Some("last".into()),
                    snapshot: false,
                    last_price: Some(Decimal::from(price)),
                    last_quantity: Some(65),
                    last_traded_at: Some(at),
                    previous_close: None,
                    volume: None,
                    open_interest: None,
                    greeks: None,
                    depth: Vec::new(),
                },
                at,
            );
        };
        // 103 and 104 are the 24,000 call and put, 105 and 106 the 24,050's.
        trade(100, 24_000, time(10, 0, 5));
        trade(103, 90, time(10, 0, 6));
        trade(100, 24_005, time(10, 1, 5));
        trade(104, 80, time(10, 1, 6));
        trade(100, 24_010, time(10, 2, 5));
        trade(105, 60, time(10, 3, 1));
        trade(106, 100, time(10, 3, 2));
        trade(100, 24_045, time(10, 3, 5));
        let at = time(10, 3, 30);
        let now = Now::from_live(&live, Underlying::NIFTY, at).expect("the market now");
        assert_eq!((now.lot, now.quotes.len()), (65, 2));
        let legs = Legs::straddle(Strike::rupees(24_000));
        let mut session = Session::default();
        session.follow(&live, legs, &now);
        // From 10:01, when both legs had a price; 10:02 keeps them.
        let premium: Vec<Option<f64>> = session
            .points
            .iter()
            .map(|p| p.premium(Strategy::Atm))
            .collect();
        assert_eq!(premium, vec![Some(170.0), Some(170.0), Some(160.0)]);
        assert_eq!(session.points[2].time, at);
        let view = build(&session, &now, Strategy::Atm, legs, Side::Sell, 1);
        assert_eq!(view.since, "since 10:01");
        assert_eq!(view.moves, vec![(2.0, 160.0, true)]);
        assert_eq!(view.days_now, "3");
        // Sold at 170 on the 24,000 strike, still 170 there.
        assert_eq!(view.pnl_up, None);
        // The next price adds to the same points.
        session.follow(&live, legs, &now);
        assert_eq!(session.points.len(), 3);
        // Before the next day's open it still shows the last session.
        let next = Now {
            at: IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 15).expect("date"),
                time::Time::from_hms(8, 0, 0).expect("time"),
            ),
            ..now
        };
        session.follow(&live, legs, &next);
        assert_eq!(session.points.len(), 3);
        // Without the engine's contracts there is nothing.
        assert!(Now::from_live(&LivePrices::default(), Underlying::NIFTY, at).is_none());
    }
}
