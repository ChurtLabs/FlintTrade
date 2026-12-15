//! The made-up market Demo trades.
//!
//! A seeded random walk drives a NIFTY-like future. One tick is one market
//! second, so with the default 50 ms tick a one-minute candle closes every
//! three seconds. Sessions run 09:15 to 15:30 IST on weekdays, starting the
//! weekday before the day the desk opens, so the chart starts with a day of
//! history. The option chain is repriced from the future with the core's
//! Black-76. Nothing here talks to a network or a broker.

use std::collections::VecDeque;
use std::rc::Rc;

use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::{Greeks, RiskFreeRate};
use flinttrade_ui::chain::{Quote, Row};
use flinttrade_ui::chart::{Candle, Series};
use time::{Date, Duration, Time, Weekday};

use crate::instrument::Instrument;
use crate::oi_book::{self, OiBook};

/// Candles kept in memory. Older ones are dropped.
pub const MAX_CANDLES: usize = 3_000;
/// Market seconds in one candle.
pub const CANDLE_SECONDS: u64 = 60;
/// Market seconds in one session, 09:15 to 15:30.
pub const SESSION_SECONDS: u64 = 22_500;
/// Strikes either side of the at-the-money strike.
pub const STRIKES_EACH_SIDE: usize = 20;
/// Distance between strikes.
pub const STRIKE_STEP: f64 = 50.0;
/// Units in one lot.
pub const LOT: u32 = 75;
/// The price step.
pub const TICK: f64 = 0.05;

const START_PRICE: f64 = 24_000.0;
/// Annual volatility of the walk.
const WALK_VOL: f64 = 0.14;
/// Trading seconds in a year: 252 sessions.
const SECONDS_PER_YEAR: f64 = 252.0 * SESSION_SECONDS as f64;
/// The chain expires at the close of every third session.
pub const SESSIONS_PER_EXPIRY: u64 = 3;
/// The made-up market's risk-free rate. The forward is the future itself,
/// so the rate only discounts; Demo leaves it at nothing.
pub const DEMO_RATE: f64 = 0.0;

fn hm(hour: u8, minute: u8) -> Time {
    Time::from_hms(hour, minute, 0).unwrap_or(Time::MIDNIGHT)
}

/// The session's open.
fn open_time() -> Time {
    hm(9, 15)
}

/// The session's close.
fn close_time() -> Time {
    hm(15, 30)
}

fn is_weekday(date: Date) -> bool {
    !matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday)
}

/// The next weekday after `date`.
#[must_use]
pub fn next_weekday(date: Date) -> Date {
    let mut next = date.next_day().unwrap_or(date);
    while !is_weekday(next) {
        next = next.next_day().unwrap_or(next);
    }
    next
}

/// The last weekday before `date`.
#[must_use]
pub fn previous_weekday(date: Date) -> Date {
    let mut previous = date.previous_day().unwrap_or(date);
    while !is_weekday(previous) {
        previous = previous.previous_day().unwrap_or(previous);
    }
    previous
}

/// xorshift64*: small, fast, and the same sequence on every machine.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator for `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in (0, 1).
    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    /// Standard normal by Box-Muller.
    pub fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

/// The whole made-up market, advanced one tick at a time.
#[derive(Clone, Debug)]
pub struct Feed {
    rng: Rng,
    book_seed: u64,
    rate: RiskFreeRate,
    /// Market seconds since the first session opened.
    pub seconds: u64,
    /// The date of the session `seconds` falls in.
    pub session_date: Date,
    /// The last traded price.
    pub ltp: f64,
    /// The candles, oldest first.
    pub candles: VecDeque<Candle>,
    /// Index of `candles[0]` counted from the first candle ever made.
    pub first_index: u64,
    /// The chain, lowest strike first.
    pub chain: Vec<Row>,
    /// The strike nearest the forward.
    pub atm_strike: f64,
    /// The chain's expiry cut-off.
    pub expiry: IstDateTime,
    /// The chain's made-up open interest.
    pub oi: OiBook,
}

impl Feed {
    /// A market for `seed` whose history starts the weekday before `today`.
    #[must_use]
    pub fn new(seed: u64, today: Date) -> Self {
        let first = previous_weekday(today);
        let atm = (START_PRICE / STRIKE_STEP).round() * STRIKE_STEP;
        let rate = RiskFreeRate::new(DEMO_RATE, first).expect("the Demo rate is finite");
        let strikes: Vec<f64> = (0..=2 * STRIKES_EACH_SIDE)
            .map(|i| atm + (i as f64 - STRIKES_EACH_SIDE as f64) * STRIKE_STEP)
            .collect();
        let mut feed = Self {
            rng: Rng::new(seed),
            book_seed: seed,
            rate,
            seconds: 0,
            session_date: first,
            ltp: START_PRICE,
            candles: VecDeque::with_capacity(MAX_CANDLES),
            first_index: 0,
            chain: strikes
                .iter()
                .map(|&strike| Row {
                    strike,
                    call: Quote::default(),
                    put: Quote::default(),
                })
                .collect(),
            atm_strike: atm,
            expiry: IstDateTime::new(first, close_time()),
            oi: OiBook::new(seed, &strikes),
        };
        // Start with a session of history so the chart has something to show.
        for _ in 0..SESSION_SECONDS {
            feed.step();
        }
        feed.reprice();
        feed
    }

    /// The rate the made-up chain is priced and discounted at.
    #[must_use]
    pub const fn rate(&self) -> RiskFreeRate {
        self.rate
    }

    /// The market seed's own numbers for the order book, which change with
    /// every tick but never touch the price walk.
    #[must_use]
    pub fn book_seed(&self) -> u64 {
        self.book_seed
    }

    /// The market's clock: the IST moment of the last tick.
    #[must_use]
    pub fn now(&self) -> IstDateTime {
        self.time_of(self.seconds.saturating_sub(1))
    }

    /// The IST moment of market second `seconds`, which must fall in the
    /// session of [`Self::session_date`].
    fn time_of(&self, seconds: u64) -> IstDateTime {
        let into = seconds % SESSION_SECONDS;
        let at = open_time() + Duration::seconds(i64::try_from(into).unwrap_or(0));
        IstDateTime::new(self.session_date, at)
    }

    /// Advances one market second. Call [`Feed::reprice`] after a batch.
    pub fn step(&mut self) {
        let sigma = WALK_VOL / SECONDS_PER_YEAR.sqrt();
        // A slow pull back toward the start keeps long runs on screen.
        let drift = (START_PRICE - self.ltp) / START_PRICE * 1e-4;
        self.ltp *= (drift + sigma * self.rng.normal()).exp();
        self.ltp = (self.ltp / TICK).round() * TICK;
        let volume = u64::from(LOT) * (1 + self.rng.next_u64() % 40);

        if self.seconds > 0 && self.seconds.is_multiple_of(SESSION_SECONDS) {
            self.session_date = next_weekday(self.session_date);
        }
        let into = self.seconds % SESSION_SECONDS;
        if into == 0 {
            let session = self.seconds / SESSION_SECONDS;
            let new_expiry = session.is_multiple_of(SESSIONS_PER_EXPIRY);
            let at = self.time_of(self.seconds);
            self.oi.open_session(at, self.ltp, new_expiry);
        } else {
            if into.is_multiple_of(oi_book::STEP_SECONDS) {
                self.oi.step(self.ltp);
            }
            if into.is_multiple_of(oi_book::SNAPSHOT_SECONDS) {
                let at = self.time_of(self.seconds);
                self.oi.snapshot(at);
            }
        }
        if self.seconds.is_multiple_of(CANDLE_SECONDS) || self.candles.is_empty() {
            if self.candles.len() == MAX_CANDLES {
                self.candles.pop_front();
                self.first_index += 1;
            }
            let time = self.time_of(self.seconds);
            self.candles.push_back(Candle {
                time,
                open: self.ltp,
                high: self.ltp,
                low: self.ltp,
                close: self.ltp,
                volume,
            });
        } else if let Some(c) = self.candles.back_mut() {
            c.high = c.high.max(self.ltp);
            c.low = c.low.min(self.ltp);
            c.close = self.ltp;
            c.volume += volume;
        }
        self.seconds += 1;
    }

    /// The cut-off of the chain that trades now: the close of the last
    /// session of each run of [`SESSIONS_PER_EXPIRY`], counting from the
    /// first session.
    #[must_use]
    pub fn current_expiry(&self) -> IstDateTime {
        let session = (self.seconds.saturating_sub(1)) / SESSION_SECONDS;
        let left = SESSIONS_PER_EXPIRY - 1 - session % SESSIONS_PER_EXPIRY;
        let mut date = self.session_date;
        for _ in 0..left {
            date = next_weekday(date);
        }
        IstDateTime::new(date, close_time())
    }

    /// Reprices the chain from the current future.
    pub fn reprice(&mut self) {
        let forward = self.ltp;
        self.expiry = self.current_expiry();
        let years = years_to_expiry(self.now(), self.expiry);
        self.atm_strike = (forward / STRIKE_STEP).round() * STRIKE_STEP;
        let open_interest = self.oi.now();
        let units = |oi: flinttrade_core::options::oi::OpenInterest| {
            oi.in_units(u64::from(LOT)).unwrap_or(0)
        };
        for (row, oi) in self.chain.iter_mut().zip(&open_interest) {
            let iv = smile(forward, row.strike);
            row.call = quote(
                OptionKind::Call,
                (forward, row.strike, years, iv),
                self.rate,
                units(oi.call_oi()),
            );
            row.put = quote(
                OptionKind::Put,
                (forward, row.strike, years, iv),
                self.rate,
                units(oi.put_oi()),
            );
        }
    }

    /// The made-up price of `instrument` now, on the 0.05 step.
    #[must_use]
    pub fn price(&self, instrument: Instrument) -> f64 {
        match instrument.as_option() {
            None => self.ltp,
            Some((kind, strike)) => self.option_at(kind, f64::from(strike), self.ltp, self.now()),
        }
    }

    /// An option of `kind` at `strike` priced with the core's Black-76 from
    /// the future at `forward`, at the moment `at`, to the current expiry.
    #[must_use]
    pub fn option_at(&self, kind: OptionKind, strike: f64, forward: f64, at: IstDateTime) -> f64 {
        let years = years_to_expiry(at, self.expiry);
        let iv = smile(forward, strike);
        quote(kind, (forward, strike, years, iv), self.rate, 0).ltp
    }

    /// The candles for `instrument`: the future's own, or an option's
    /// repriced from them. `cache` keeps an option's candles between ticks,
    /// so only the newest candle is repriced on a tick.
    pub fn series_for(&self, instrument: Instrument, cache: &mut OptionCandles) -> Series {
        let Some((kind, strike)) = instrument.as_option() else {
            return self.series();
        };
        let key = (kind, strike, self.expiry);
        let now = self.now();
        let last_time = |c: &Candle| {
            let end = IstDateTime::from_offset(
                c.time.as_offset() + Duration::seconds(CANDLE_SECONDS as i64 - 1),
            );
            if end.unix_millis() > now.unix_millis() {
                now
            } else {
                end
            }
        };
        let reprice = |c: &Candle| {
            let at = last_time(c);
            let k = f64::from(strike);
            let p = |forward| self.option_at(kind, k, forward, at);
            let (open, high, low, close) = (p(c.open), p(c.high), p(c.low), p(c.close));
            Candle {
                time: c.time,
                open,
                high: open.max(high).max(low).max(close),
                low: open.min(high).min(low).min(close),
                close,
                volume: c.volume,
            }
        };
        if cache.key != Some(key) || cache.first_index > self.first_index {
            cache.key = Some(key);
            cache.first_index = self.first_index;
            cache.candles = Vec::with_capacity(self.candles.len());
        }
        // Candles dropped from the front of the future's are dropped here.
        let dropped = usize::try_from(self.first_index - cache.first_index).unwrap_or(usize::MAX);
        if dropped > 0 {
            cache.candles.drain(..dropped.min(cache.candles.len()));
            cache.first_index = self.first_index;
        }
        // The newest cached candle may still be open, so it is repriced too.
        let keep = cache
            .candles
            .len()
            .saturating_sub(1)
            .min(self.candles.len());
        cache.candles.truncate(keep);
        cache
            .candles
            .extend(self.candles.iter().skip(keep).map(reprice));
        Series {
            candles: Rc::new(cache.candles.clone()),
            first_index: self.first_index,
            last: self.price(instrument),
            bar_seconds: i64::try_from(CANDLE_SECONDS).unwrap_or(60),
        }
    }

    /// The candles for the chart.
    #[must_use]
    pub fn series(&self) -> Series {
        Series {
            candles: Rc::new(self.candles.iter().copied().collect()),
            first_index: self.first_index,
            last: self.ltp,
            bar_seconds: i64::try_from(CANDLE_SECONDS).unwrap_or(60),
        }
    }
}

/// An option's candles, repriced from the future's and kept between ticks.
#[derive(Clone, Debug, Default)]
pub struct OptionCandles {
    key: Option<(OptionKind, u32, IstDateTime)>,
    first_index: u64,
    candles: Vec<Candle>,
}

/// One side of a strike priced with the core's Black-76. `terms` is the
/// forward, the strike, the years to the cut-off and the volatility.
fn quote(kind: OptionKind, terms: (f64, f64, f64, f64), rate: RiskFreeRate, oi: u64) -> Quote {
    let (forward, strike, years, iv) = terms;
    let Ok(option) = Black76::new(kind, forward, strike, years, rate) else {
        return Quote::default();
    };
    let price = option.price(iv).unwrap_or_else(|_| option.intrinsic());
    let delta = option.greeks(iv).map_or(0.0, |greeks: Greeks| greeks.delta);
    Quote {
        ltp: round_to_tick(price),
        iv,
        delta,
        oi,
    }
}

/// A price on the exchange's 0.05 step, never below one step.
#[must_use]
pub fn round_to_tick(price: f64) -> f64 {
    ((price / TICK).round() * TICK).max(TICK)
}

/// A simple volatility smile: 13% at the money, rising with log moneyness.
#[must_use]
pub fn smile(forward: f64, strike: f64) -> f64 {
    let m = (strike / forward).ln();
    0.13 + 1.8 * m * m - 0.15 * m
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    fn monday() -> Date {
        Date::from_calendar_date(2026, Month::December, 14).expect("date")
    }

    #[::core::prelude::v1::test]
    fn the_same_seed_gives_the_same_market() {
        let (mut a, mut b) = (Feed::new(7, monday()), Feed::new(7, monday()));
        for _ in 0..500 {
            a.step();
            b.step();
        }
        a.reprice();
        b.reprice();
        assert_eq!(a.ltp.to_bits(), b.ltp.to_bits());
        assert_eq!(a.candles, b.candles);
        assert_eq!(a.chain, b.chain);
        let c = Feed::new(8, monday());
        assert_ne!(a.candles, c.candles);
    }

    #[::core::prelude::v1::test]
    fn history_is_one_session_on_the_weekday_before() {
        let feed = Feed::new(1, monday());
        assert_eq!(feed.candles.len(), 375);
        let first = feed.candles.front().expect("candle");
        let last = feed.candles.back().expect("candle");
        let friday = Date::from_calendar_date(2026, Month::December, 11).expect("date");
        assert_eq!(first.time, IstDateTime::new(friday, hm(9, 15)));
        assert_eq!(last.time, IstDateTime::new(friday, hm(15, 29)));
        for c in &feed.candles {
            assert!(c.low <= c.open.min(c.close) && c.high >= c.open.max(c.close));
        }
    }

    #[::core::prelude::v1::test]
    fn the_next_session_opens_on_the_next_weekday() {
        let mut feed = Feed::new(1, monday());
        feed.step();
        let open = feed.candles.back().expect("candle");
        assert_eq!(open.time, IstDateTime::new(monday(), hm(9, 15)));
        assert_eq!(feed.candles.len(), 376);
    }

    #[::core::prelude::v1::test]
    fn prices_stay_on_the_tick() {
        let feed = Feed::new(3, monday());
        let ticks = feed.ltp / TICK;
        assert!((ticks - ticks.round()).abs() < 1e-6);
        for row in &feed.chain {
            for q in [row.call, row.put] {
                let t = q.ltp / TICK;
                assert!((t - t.round()).abs() < 1e-6 && q.ltp >= TICK);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn the_chain_keeps_put_call_parity_and_delta() {
        let feed = Feed::new(5, monday());
        // Undiscounted: call - put = forward - strike, up to the tick rounding.
        for row in &feed.chain {
            let parity = row.call.ltp - row.put.ltp - (feed.ltp - row.strike);
            if row.call.ltp > TICK && row.put.ltp > TICK {
                assert!(parity.abs() <= TICK + 1e-9, "{} {parity}", row.strike);
            }
            assert!((row.call.delta - row.put.delta - 1.0).abs() < 1e-9);
            assert!(row.call.delta > 0.0 && row.call.delta < 1.0);
        }
        let atm = feed
            .chain
            .iter()
            .find(|r| (r.strike - feed.atm_strike).abs() < 1e-6)
            .expect("atm row");
        assert!((atm.call.delta - 0.5).abs() < 0.1);
    }

    #[::core::prelude::v1::test]
    fn the_expiry_rolls_every_third_session() {
        let mut feed = Feed::new(1, monday());
        // Friday, Monday and Tuesday make the first run; it expires Tuesday.
        let tuesday = Date::from_calendar_date(2026, Month::December, 15).expect("date");
        assert_eq!(feed.expiry, IstDateTime::new(tuesday, close_time()));
        for _ in 0..(2 * SESSION_SECONDS) {
            feed.step();
        }
        feed.reprice();
        assert_eq!(feed.session_date, tuesday);
        assert_eq!(
            feed.now(),
            IstDateTime::new(tuesday, hm(15, 29) + Duration::seconds(59))
        );
        assert_eq!(feed.expiry, IstDateTime::new(tuesday, close_time()));
        feed.step();
        feed.reprice();
        let friday = Date::from_calendar_date(2026, Month::December, 18).expect("date");
        assert_eq!(feed.expiry, IstDateTime::new(friday, close_time()));
    }

    #[::core::prelude::v1::test]
    fn old_candles_are_dropped_past_the_limit() {
        let mut feed = Feed::new(3, monday());
        for _ in 0..(CANDLE_SECONDS * MAX_CANDLES as u64) {
            feed.step();
        }
        assert_eq!(feed.candles.len(), MAX_CANDLES);
        assert!(feed.first_index > 0);
        let series = feed.series();
        assert_eq!(series.candles.len(), MAX_CANDLES);
        assert_eq!(series.first_index, feed.first_index);
    }

    #[::core::prelude::v1::test]
    fn option_prices_come_from_the_chain_pricing() {
        let feed = Feed::new(5, monday());
        let atm = feed.atm_strike;
        let row = feed
            .chain
            .iter()
            .find(|r| (r.strike - atm).abs() < 1e-6)
            .expect("atm row");
        let strike = atm as u32;
        assert_eq!(feed.price(Instrument::Future), feed.ltp);
        assert!((feed.price(Instrument::Call { strike }) - row.call.ltp).abs() < 1e-9);
        assert!((feed.price(Instrument::Put { strike }) - row.put.ltp).abs() < 1e-9);
    }

    #[::core::prelude::v1::test]
    fn option_candles_follow_the_future_and_update_on_each_tick() {
        let mut feed = Feed::new(5, monday());
        let strike = feed.atm_strike as u32;
        let call = Instrument::Call { strike };
        let put = Instrument::Put { strike };
        let mut cache = OptionCandles::default();
        let series = feed.series_for(call, &mut cache);
        assert_eq!(series.candles.len(), feed.candles.len());
        assert_eq!(series.first_index, feed.first_index);
        for (option, future) in series.candles.iter().zip(&feed.candles) {
            assert_eq!(option.time, future.time);
            assert!(option.low <= option.open.min(option.close));
            assert!(option.high >= option.open.max(option.close));
            assert!(option.low >= TICK);
        }
        // The newest candle closes at the option's price now.
        let newest = series.candles.last().expect("candle");
        assert!((newest.close - series.last).abs() < 1e-9);
        assert!((series.last - feed.price(call)).abs() < 1e-9);

        // A tick reprices the newest candle only, and matches a fresh build.
        for _ in 0..90 {
            feed.step();
        }
        feed.reprice();
        let ticked = feed.series_for(call, &mut cache);
        let fresh = feed.series_for(call, &mut OptionCandles::default());
        assert_eq!(ticked.candles, fresh.candles);
        assert_eq!(ticked.last, feed.price(call));
        // Another instrument through the same cache starts again.
        let puts = feed.series_for(put, &mut cache);
        assert_eq!(
            puts.candles,
            feed.series_for(put, &mut OptionCandles::default()).candles
        );
        // The future's own series is unchanged by the option path.
        assert_eq!(
            feed.series_for(Instrument::Future, &mut cache).candles,
            feed.series().candles
        );
    }

    #[::core::prelude::v1::test]
    fn option_candles_drop_what_the_future_drops() {
        let mut feed = Feed::new(3, monday());
        let call = Instrument::Call {
            strike: feed.atm_strike as u32,
        };
        let mut cache = OptionCandles::default();
        let _ = feed.series_for(call, &mut cache);
        for _ in 0..(CANDLE_SECONDS * MAX_CANDLES as u64) {
            feed.step();
        }
        feed.reprice();
        let series = feed.series_for(call, &mut cache);
        assert_eq!(series.candles.len(), MAX_CANDLES);
        assert_eq!(series.first_index, feed.first_index);
        assert_eq!(series.candles[0].time, feed.candles[0].time);
    }

    #[::core::prelude::v1::test]
    fn weekdays_skip_the_weekend() {
        let friday = Date::from_calendar_date(2026, Month::December, 11).expect("date");
        assert_eq!(next_weekday(friday), monday());
        assert_eq!(previous_weekday(monday()), friday);
    }
}
