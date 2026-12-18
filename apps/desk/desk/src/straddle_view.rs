//! What the straddle widget shows, worked out by `flinttrade-core` and put
//! in words with `flinttrade-view`.
//!
//! Through the session, minute by minute: the at-the-money straddle's
//! premium (its strike following the money), a custom straddle or strangle
//! on any two strikes, the made-up future, the synthetic future from
//! put-call parity (`forward::from_put_call_parity`) and the at-the-money IV
//! on that forward (the core's implied volatility, which says why when
//! there is none). The futures basis through the session: the future and
//! the synthetic future less spot, where the made-up spot is the future
//! less its cost of carry at the Demo rate to expiry (the core's
//! `forward::from_carry`, read backwards), so Demo's future trades at fair
//! value. Now: the IV smile (`chain::smile::iv_smile`) and the day
//! P&L of the chosen straddle, marked with the desk's Demo [`Book`] from
//! the session's first minute. Every option price is the made-up market's
//! Black-76 price, on the 0.05 step. Nothing here draws.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::chain::smile::iv_smile;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::forward::from_carry;
use flinttrade_core::options::implied::NoIv;
use flinttrade_ui::chart::{Candle, decimal};
use flinttrade_view::{
    en_in,
    words::{self, desk, no_iv},
};
use time::Date;

use crate::analytics::{self, Iv};
use crate::demo::Book;
use crate::feed::{CANDLE_SECONDS, Feed, LOT, STRIKE_STEP};
use crate::instrument::Instrument;

/// Strikes either side of the money whose prices give the synthetic future.
const PARITY_EACH_SIDE: i32 = 3;

/// The custom straddle's two strikes. Equal strikes make a straddle,
/// different ones a strangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Legs {
    /// The call's strike.
    pub call: u32,
    /// The put's strike.
    pub put: u32,
}

impl Legs {
    /// Both legs at `strike`.
    #[must_use]
    pub const fn straddle(strike: u32) -> Self {
        Self {
            call: strike,
            put: strike,
        }
    }

    /// Whether the legs share a strike.
    #[must_use]
    pub const fn is_straddle(self) -> bool {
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
    /// The made-up future's close.
    pub future: f64,
    /// The synthetic future from put-call parity.
    pub synthetic: Option<f64>,
    /// The made-up spot: the future less its carry to expiry.
    pub spot: Option<f64>,
    /// The strike nearest the future.
    pub atm_strike: u32,
    /// The at-the-money call's price.
    pub atm_call: f64,
    /// The at-the-money put's price.
    pub atm_put: f64,
    /// The custom call's price.
    pub call: f64,
    /// The custom put's price.
    pub put: f64,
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

    /// The premium of `strategy`.
    #[must_use]
    pub fn premium(&self, strategy: Strategy) -> f64 {
        match strategy {
            Strategy::Atm => self.atm_call + self.atm_put,
            Strategy::Custom => self.call + self.put,
        }
    }
}

/// The session's points, kept between ticks so only the newest minute is
/// worked out again.
#[derive(Clone, Debug, Default)]
pub struct Session {
    key: Option<(Legs, IstDateTime, Date, IstDateTime)>,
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
    (future.is_finite() && future > 0.0 && carry > 0.0).then(|| future / carry)
}

fn atm_of(forward: f64) -> u32 {
    ((forward / STRIKE_STEP).round() * STRIKE_STEP) as u32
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

fn point(feed: &Feed, candle: &Candle, legs: Legs) -> Point {
    let end = IstDateTime::from_offset(
        candle.time.as_offset() + time::Duration::seconds(CANDLE_SECONDS as i64 - 1),
    );
    let now = feed.now();
    let at = if end.unix_millis() > now.unix_millis() {
        now
    } else {
        end
    };
    let forward = candle.close;
    let atm = atm_of(forward);
    let price = |kind, strike: u32| feed.option_at(kind, f64::from(strike), forward, at);
    let quotes: Vec<analytics::Quote> = (-PARITY_EACH_SIDE..=PARITY_EACH_SIDE)
        .filter_map(|i| {
            let k = i64::from(atm) + i64::from(i) * STRIKE_STEP as i64;
            let k = u32::try_from(k).ok().filter(|&k| k > 0)?;
            Some((
                f64::from(k),
                price(OptionKind::Call, k),
                price(OptionKind::Put, k),
            ))
        })
        .collect();
    let years = years_to_expiry(at, feed.expiry);
    let priced = analytics::price(&quotes, years, feed.rate());
    let centre = priced
        .strikes
        .iter()
        .find(|s| (s.strike - f64::from(atm)).abs() < 1e-6);
    Point {
        time: at,
        future: forward,
        synthetic: priced.forward.map(|f| f.price),
        spot: spot_of(forward, feed.rate(), years),
        atm_strike: atm,
        atm_call: centre.map_or(0.0, |s| s.call.ltp),
        atm_put: centre.map_or(0.0, |s| s.put.ltp),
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
        let first = candles.first().map(|c| c.time);
        let Some(first) = first else {
            self.points.clear();
            self.key = None;
            return;
        };
        let key = (legs, feed.expiry, feed.session_date, first);
        if self.key != Some(key) || self.points.len() > candles.len() {
            self.key = Some(key);
            self.points.clear();
        }
        // The newest point may be of a minute still open.
        let keep = self.points.len().saturating_sub(1);
        self.points.truncate(keep);
        self.points
            .extend(candles.iter().skip(keep).map(|c| point(feed, c, legs)));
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
    /// The made-up future through the session.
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
    /// Labels on the hour: `(minute, "11:00")`.
    pub hours: Vec<(f64, String)>,
    /// The premium now.
    pub premium_now: String,
    /// Its change since the session's first minute, and in percent.
    pub change: String,
    /// Whether the premium is up (`Some(true)`), down or flat since then.
    pub up: Option<bool>,
    /// The future now.
    pub future_now: String,
    /// The synthetic future now.
    pub synthetic_now: String,
    /// The made-up spot now.
    pub spot_now: String,
    /// The future less spot now, in points.
    pub basis_now: String,
    /// The basis as a share of spot now.
    pub basis_percent_now: String,
    /// The synthetic future less the future now, in points.
    pub parity_gap_now: String,
    /// The strike the straddle sits at now (the call's, for a strangle).
    pub strike_now: String,
    /// Each leg and its price now.
    pub legs_now: String,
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

fn strike_word(strike: u32) -> String {
    en_in::number(Decimal::from(strike), 0)
}

fn iv_text(iv: Iv) -> String {
    match iv {
        Iv::Value(v) => en_in::percent(decimal(v * 100.0), 2),
        Iv::None(why) => format!("{}: {}", desk::NO_IV, no_iv(why)),
        Iv::NoForward => format!("{}: {}", desk::NO_IV, desk::NOT_AVAILABLE),
    }
}

/// The name of what `strategy` follows.
#[must_use]
pub fn name(strategy: Strategy, legs: Legs, atm: u32) -> String {
    match strategy {
        Strategy::Atm => format!("{} {}", desk::ATM_STRADDLE, strike_word(atm)),
        Strategy::Custom if legs.is_straddle() => {
            format!("{} {}", strike_word(legs.call), desk::STRADDLE)
        }
        Strategy::Custom => format!(
            "{} {} + {} {} {}",
            strike_word(legs.call),
            words::option_kind(OptionKind::Call),
            strike_word(legs.put),
            words::option_kind(OptionKind::Put),
            desk::STRANGLE
        ),
    }
}

/// The day P&L of `lots` of each leg of `strategy`, sold (`side` Sell) or
/// bought at the session's first minute and marked at the market now. For
/// the at-the-money straddle the legs are at the first minute's strike.
#[must_use]
pub fn day_pnl(
    session: &Session,
    feed: &Feed,
    strategy: Strategy,
    legs: Legs,
    side: Side,
    lots: u32,
) -> Option<Decimal> {
    let first = session.points.first()?;
    let units = i64::from(lots.max(1)) * i64::from(LOT);
    let (call_strike, put_strike, call_entry, put_entry) = match strategy {
        Strategy::Atm => (
            first.atm_strike,
            first.atm_strike,
            first.atm_call,
            first.atm_put,
        ),
        Strategy::Custom => (legs.call, legs.put, first.call, first.put),
    };
    let leg = |instrument: Instrument, entry: f64| {
        let mut book = Book::default();
        book.fill(side, units, decimal(entry));
        book.pnl(decimal(feed.price(instrument)))
    };
    Some(
        leg(
            Instrument::Call {
                strike: call_strike,
            },
            call_entry,
        ) + leg(Instrument::Put { strike: put_strike }, put_entry),
    )
}

/// Works out the widget's figures from `session`, brought up to date for
/// `legs`.
#[must_use]
pub fn build(
    session: &Session,
    feed: &Feed,
    strategy: Strategy,
    legs: Legs,
    side: Side,
    lots: u32,
) -> StraddleView {
    let points = &session.points;
    #[allow(clippy::cast_precision_loss)]
    let at = |i: usize| i as f64;
    let premium: Vec<(f64, f64)> = points
        .iter()
        .enumerate()
        .map(|(i, p)| (at(i), p.premium(strategy)))
        .collect();
    let future = points
        .iter()
        .enumerate()
        .map(|(i, p)| (at(i), p.future))
        .collect();
    let synthetic = points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.synthetic.map(|s| (at(i), s)))
        .collect();
    let iv = points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.atm_iv.value().map(|v| (at(i), v * 100.0)))
        .collect();
    let basis = points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.basis().map(|b| (at(i), b)))
        .collect();
    let synthetic_basis = points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.synthetic_basis().map(|b| (at(i), b)))
        .collect();
    let hours = points
        .iter()
        .enumerate()
        .filter(|(_, p)| p.time.time().minute() == 0)
        .map(|(i, p)| (at(i), en_in::time_hm(p.time.time())))
        .collect();
    let last = points.last();
    let open = points.first().map(|p| p.premium(strategy));
    let now = last.map(|p| p.premium(strategy));
    let (change, up) = match (open, now) {
        (Some(o), Some(n)) => {
            let moved = decimal(n) - decimal(o);
            let pct = if o > 0.0 {
                en_in::percent(decimal((n - o) / o * 100.0), 2)
            } else {
                desk::NOT_AVAILABLE.to_owned()
            };
            let up = if moved.is_zero() {
                None
            } else {
                Some(moved.is_sign_positive())
            };
            (format!("{} ({pct})", en_in::signed(moved, 2)), up)
        }
        _ => (desk::NOT_AVAILABLE.to_owned(), None),
    };
    let atm = last.map_or_else(|| atm_of(feed.ltp), |p| p.atm_strike);
    let (call_strike, put_strike, call_price, put_price) = match (strategy, last) {
        (Strategy::Atm, Some(p)) => (p.atm_strike, p.atm_strike, p.atm_call, p.atm_put),
        (Strategy::Custom, Some(p)) => (legs.call, legs.put, p.call, p.put),
        (_, None) => (atm, atm, 0.0, 0.0),
    };
    let legs_now = format!(
        "{} {} {} · {} {} {}",
        strike_word(call_strike),
        words::option_kind(OptionKind::Call),
        rupees(call_price),
        strike_word(put_strike),
        words::option_kind(OptionKind::Put),
        rupees(put_price)
    );
    let pnl = day_pnl(session, feed, strategy, legs, side, lots);
    StraddleView {
        name: name(strategy, legs, atm),
        premium,
        future,
        synthetic,
        iv,
        basis,
        synthetic_basis,
        hours,
        premium_now: now.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), rupees),
        change,
        up,
        future_now: last.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |p| number(p.future, 2)),
        synthetic_now: last
            .and_then(|p| p.synthetic)
            .map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |s| number(s, 2)),
        spot_now: last
            .and_then(|p| p.spot)
            .map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |s| number(s, 2)),
        basis_now: last
            .and_then(Point::basis)
            .map_or_else(|| desk::NOT_AVAILABLE.to_owned(), signed),
        basis_percent_now: last
            .and_then(|p| p.basis().zip(p.spot))
            .filter(|(_, s)| *s > 0.0)
            .map_or_else(
                || desk::NOT_AVAILABLE.to_owned(),
                |(b, s)| en_in::percent(decimal(b / s * 100.0), 3),
            ),
        parity_gap_now: last
            .and_then(|p| p.synthetic.map(|f| f - p.future))
            .map_or_else(|| desk::NOT_AVAILABLE.to_owned(), signed),
        strike_now: strike_word(call_strike),
        legs_now,
        atm_iv_now: last.map_or_else(|| iv_text(Iv::NoForward), |p| iv_text(p.atm_iv)),
        minutes_without_iv: points.iter().filter(|p| p.atm_iv.value().is_none()).count(),
        pnl: pnl.map_or_else(
            || desk::NOT_AVAILABLE.to_owned(),
            |p| {
                let text = en_in::rupees(p.abs(), 2);
                if p.round_dp(2).is_zero() {
                    text
                } else if p.is_sign_negative() {
                    format!("-{text}")
                } else {
                    format!("+{text}")
                }
            },
        ),
        pnl_up: pnl
            .map(|p| p.round_dp(2))
            .filter(|p| !p.is_zero())
            .map(|p| p.is_sign_positive()),
        smile: smile(feed),
    }
}

/// The smile now: the core's IVs of the chain's prices on the synthetic
/// future, through the core's smile.
#[must_use]
pub fn smile(feed: &Feed) -> SmileView {
    let quotes: Vec<analytics::Quote> = feed
        .chain
        .iter()
        .map(|r| (r.strike, r.call.ltp, r.put.ltp))
        .collect();
    let years = years_to_expiry(feed.now(), feed.expiry);
    let priced = analytics::price(&quotes, years, feed.rate());
    let rows = analytics::chain_rows(&priced, &feed.oi.now(), u64::from(LOT));
    let forward = priced.forward.map_or(feed.ltp, |f| f.price);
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
        let mut feed = Feed::new(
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
            call: 24_100,
            put: 23_900,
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
        assert_eq!(p.premium(Strategy::Custom), p.call + p.put);
        assert_eq!(
            p.call,
            feed.option_at(OptionKind::Call, 24_100.0, p.future, p.time)
        );
        assert_eq!(p.atm_strike, atm_of(p.future));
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
            .implied_volatility(p.atm_call)
            .expect("iv");
        let put_iv = Black76::new(OptionKind::Put, parity.price, k, years, feed.rate())
            .expect("option")
            .implied_volatility(p.atm_put)
            .expect("iv");
        assert_eq!(p.atm_iv, Iv::Value((call_iv + put_iv) / 2.0));
        // And near the made-up smile that priced it.
        assert!((call_iv - crate::feed::smile(p.future, k)).abs() < 0.01);
    }

    #[::core::prelude::v1::test]
    fn a_tick_reworks_only_the_newest_minute() {
        let mut feed = feed();
        let legs = Legs::straddle(24_000);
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
        let other = Legs::straddle(24_050);
        session.update(&feed, other);
        let mut again = Session::default();
        again.update(&feed, other);
        assert_eq!(session.points, again.points);
    }

    #[::core::prelude::v1::test]
    fn the_view_reads_in_words() {
        let feed = feed();
        let legs = Legs {
            call: 24_100,
            put: 23_900,
        };
        let mut session = Session::default();
        session.update(&feed, legs);
        let view = build(&session, &feed, Strategy::Custom, legs, Side::Sell, 1);
        assert_eq!(view.name, "24,100 CE + 23,900 PE Strangle");
        assert_eq!(view.premium.len(), 90);
        assert_eq!(view.future.len(), 90);
        assert!(view.premium_now.starts_with('₹'));
        assert!(view.legs_now.starts_with("24,100 CE ₹"));
        assert!(view.legs_now.contains(" · 23,900 PE ₹"));
        // Hours: 10:00 only, an hour and a half in.
        assert_eq!(view.hours, vec![(45.0, "10:00".to_owned())]);
        assert!(view.atm_iv_now.ends_with('%'));
        assert_eq!(view.minutes_without_iv, 0);
        assert_eq!(view.iv.len(), 90);
        let atm = build(&session, &feed, Strategy::Atm, legs, Side::Sell, 1);
        assert!(atm.name.starts_with(desk::ATM_STRADDLE));
        assert_eq!(
            name(Strategy::Custom, Legs::straddle(24_000), 0),
            "24,000 Straddle"
        );
    }

    #[::core::prelude::v1::test]
    fn the_basis_is_the_carry_to_expiry() {
        let feed = feed();
        let legs = Legs::straddle(24_000);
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
        let view = build(&session, &feed, Strategy::Atm, legs, Side::Sell, 1);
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
            &feed,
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
        let legs = Legs::straddle(24_000);
        let mut session = Session::default();
        session.update(&feed, legs);
        let first = session.points[0];
        let short = day_pnl(&session, &feed, Strategy::Custom, legs, Side::Sell, 2).expect("pnl");
        let long = day_pnl(&session, &feed, Strategy::Custom, legs, Side::Buy, 2).expect("pnl");
        assert_eq!(short, -long);
        let now = feed.price(Instrument::Call { strike: 24_000 })
            + feed.price(Instrument::Put { strike: 24_000 });
        let expected =
            (decimal(first.call) + decimal(first.put) - decimal(now)) * Decimal::from(2 * LOT);
        assert_eq!(short, expected);
        // The ATM straddle is marked at the first minute's strike.
        let atm = day_pnl(&session, &feed, Strategy::Atm, legs, Side::Sell, 1).expect("pnl");
        let k = first.atm_strike;
        let now = decimal(feed.price(Instrument::Call { strike: k }))
            + decimal(feed.price(Instrument::Put { strike: k }));
        assert_eq!(
            atm,
            (decimal(first.atm_call) + decimal(first.atm_put) - now) * Decimal::from(LOT)
        );
        assert_eq!(
            day_pnl(
                &Session::default(),
                &feed,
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
        let smile = smile(&feed);
        assert_eq!(smile.points.len(), feed.chain.len());
        assert!(smile.points.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(smile.atm_iv.ends_with('%'));
        assert!(smile.skew.ends_with('%'));
        // Near the money every strike has an IV, close to the made-up smile.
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
}
