//! The market model the desk's market widgets read, and the test data that
//! fills it.
//!
//! Nothing in the shipped desk builds a [`Feed`]: the desk's
//! [`crate::market::Market`] holds none, its live prices come from the
//! engine's price stream ([`crate::live`]), and the widgets that read only this model show their
//! empty state. Only the tests build one, with
//! [`Feed::test_market`]: test data, never shown to anyone.
//!
//! The test market: a seeded random walk drives a NIFTY-like future. One
//! step is one market second. Sessions run through the trading day in IST
//! on weekdays, starting the weekday before the day given, so a test chart
//! starts with a day of history. The option chain is repriced from the
//! future with the core's Black-76. Ten test stocks walk beside the future
//! on numbers of their own, for the watchlist, heatmap and scan tests; they
//! never change the future's walk. Nothing here talks to a network or a
//! broker.

// Only the tests build a market, so outside them its parts are never used.
#![cfg_attr(
    not(test),
    allow(dead_code, reason = "only the tests build the test market")
)]

use std::collections::VecDeque;
use std::rc::Rc;

use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::{Greeks, RiskFreeRate};
use time::{Date, Duration, Time, Weekday};

use crate::candles::{Candle, Series};
use crate::chain_rows::{Quote, Row};
use crate::instrument::Instrument;
#[cfg(any(test, feature = "testing"))]
use crate::oi_book;
use crate::oi_book::OiBook;
use crate::share::{Listed, Share};
use crate::underlying::Strike;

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
/// The test market's risk-free rate: 6.5% a year, standing in for the
/// 91-day Treasury bill yield. The chain that trades now is priced on the
/// future itself, so there the rate only discounts; a later expiry's
/// forward is the future carried at the rate to that expiry.
pub const TEST_RATE: f64 = 0.065;
/// Expiries the option chain lists: the one that trades now and the next
/// ones, each [`SESSIONS_PER_EXPIRY`] sessions after the one before.
pub const EXPIRIES: usize = 4;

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

/// The test market's shares, each one's code and company. None is a real
/// company; each is a seeded random walk in the tests.
pub const TEST_SHARES: [(&str, &str); 10] = [
    ("AMBER", "Amber Motors"),
    ("BAYLF", "Bayleaf Foods"),
    ("COBLT", "Cobalt Steel"),
    ("DUNE", "Dune Software"),
    ("EGRET", "Egret Bank"),
    ("FERNH", "Fernhill Pharma"),
    ("GULLW", "Gullwing Power"),
    ("HERON", "Heron Cement"),
    ("INKWL", "Inkwell Telecom"),
    ("JASPR", "Jasper Finance"),
];

/// [`TEST_SHARES`] as NSE shares, in the same order.
#[must_use]
pub fn test_shares() -> Vec<Share> {
    TEST_SHARES
        .iter()
        .filter_map(|(code, _)| Share::new(Listed::Nse, code))
        .collect()
}

/// The test stocks' first prices, in [`TEST_SHARES`]'s order.
const STOCK_START: [f64; STOCKS] = [
    1_240.0, 486.0, 152.4, 3_310.0, 812.0, 1_675.0, 274.0, 2_290.0, 98.6, 640.0,
];
/// The test stocks' annual volatilities.
const STOCK_VOL: [f64; STOCKS] = [0.22, 0.18, 0.30, 0.26, 0.20, 0.24, 0.28, 0.19, 0.34, 0.25];
/// How many test stocks there are.
pub const STOCKS: usize = TEST_SHARES.len();
/// Mixed into the market's seed for the stocks' own numbers, so they never
/// touch the future's walk.
const STOCK_SEED: u64 = 0x5EED_0F57_0C45_0001;

/// One test stock: its own walk and candles, kept in step with the
/// future's (the same count, dropped together).
#[derive(Clone, Debug)]
pub struct Stock {
    /// Which share it is.
    pub share: Share,
    /// The last traded price.
    pub ltp: f64,
    /// The candles, oldest first.
    pub candles: VecDeque<Candle>,
    start: f64,
    vol: f64,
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

/// The whole market: the future, its option chain and the stocks. Only
/// [`Feed::test_market`] builds one.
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
    /// The chain's open interest.
    pub oi: OiBook,
    /// The stocks, in [`TEST_SHARES`]'s order.
    pub stocks: Vec<Stock>,
    stock_rng: Rng,
}

impl Feed {
    /// Test data: a market for `seed` whose history starts the weekday
    /// before `today`.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn test_market(seed: u64, today: Date) -> Self {
        let first = previous_weekday(today);
        let atm = (START_PRICE / STRIKE_STEP).round() * STRIKE_STEP;
        let rate = RiskFreeRate::new(TEST_RATE, first).expect("the test rate is finite");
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
            stocks: test_shares()
                .into_iter()
                .zip(STOCK_START)
                .zip(STOCK_VOL)
                .map(|((share, start), vol)| Stock {
                    share,
                    ltp: start,
                    candles: VecDeque::with_capacity(MAX_CANDLES),
                    start,
                    vol,
                })
                .collect(),
            stock_rng: Rng::new(seed ^ STOCK_SEED),
        };
        // Start with a session of history so the chart has something to show.
        for _ in 0..SESSION_SECONDS {
            feed.step();
        }
        feed.reprice();
        feed
    }

    /// The rate the chain is priced and discounted at.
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
    #[cfg(any(test, feature = "testing"))]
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
        let new_candle = self.seconds.is_multiple_of(CANDLE_SECONDS) || self.candles.is_empty();
        let time = self.time_of(self.seconds);
        self.step_stocks(new_candle, time);
        if new_candle {
            if self.candles.len() == MAX_CANDLES {
                self.candles.pop_front();
                self.first_index += 1;
            }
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

    /// Moves every test stock one market second, on the stocks' own
    /// numbers. A new candle starts at `time` when `new_candle`.
    #[cfg(any(test, feature = "testing"))]
    fn step_stocks(&mut self, new_candle: bool, time: IstDateTime) {
        for stock in &mut self.stocks {
            let sigma = stock.vol / SECONDS_PER_YEAR.sqrt();
            let drift = (stock.start - stock.ltp) / stock.start * 1e-4;
            let z = self.stock_rng.normal();
            stock.ltp = round_to_tick(stock.ltp * (drift + sigma * z).exp());
            let volume = 100 * (1 + self.stock_rng.next_u64() % 50);
            if new_candle {
                if stock.candles.len() == MAX_CANDLES {
                    stock.candles.pop_front();
                }
                stock.candles.push_back(Candle {
                    time,
                    open: stock.ltp,
                    high: stock.ltp,
                    low: stock.ltp,
                    close: stock.ltp,
                    volume,
                });
            } else if let Some(c) = stock.candles.back_mut() {
                c.high = c.high.max(stock.ltp);
                c.low = c.low.min(stock.ltp);
                c.close = stock.ltp;
                c.volume += volume;
            }
        }
    }

    /// `share`'s walk, if the test market has it.
    #[must_use]
    pub fn stock(&self, share: Share) -> Option<&Stock> {
        self.stocks.iter().find(|s| s.share == share)
    }

    /// Whether the test market trades `instrument`: NIFTY's future and
    /// options, and the shares it has.
    #[must_use]
    pub fn has(&self, instrument: Instrument) -> bool {
        match instrument {
            Instrument::Share(share) => self.stock(share).is_some(),
            _ => instrument.written_on() == Some(crate::underlying::Underlying::NIFTY),
        }
    }

    /// `share`'s company, if the test market has it.
    #[must_use]
    pub fn company(&self, share: Share) -> Option<&'static str> {
        TEST_SHARES
            .iter()
            .find(|(code, _)| share.exchange == Listed::Nse && *code == share.symbol.as_str())
            .map(|(_, company)| *company)
    }

    /// The candles of `instrument` where the market keeps them itself: the
    /// future's and each stock's. Options are repriced from the
    /// future's (see [`Self::series_for`]).
    #[must_use]
    pub fn own_candles(&self, instrument: Instrument) -> Option<&VecDeque<Candle>> {
        match instrument {
            Instrument::Future { .. } => Some(&self.candles),
            Instrument::Share(share) => self.stock(share).map(|s| &s.candles),
            Instrument::Call { .. } | Instrument::Put { .. } => None,
        }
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

    /// The strikes of the chain, lowest first.
    #[must_use]
    pub fn listed(&self) -> Vec<Strike> {
        self.chain
            .iter()
            .filter_map(|row| Strike::new(crate::candles::decimal(row.strike)))
            .collect()
    }

    /// The chain's expiries, nearest first: the one that trades now
    /// ([`Self::expiry`]) and the next ones, [`EXPIRIES`] in all. Only the
    /// first trades; the others are priced for looking
    /// at and for payoffs.
    #[must_use]
    pub fn expiries(&self) -> Vec<IstDateTime> {
        let mut out = Vec::with_capacity(EXPIRIES);
        let mut date = self.expiry.date();
        out.push(self.expiry);
        while out.len() < EXPIRIES {
            for _ in 0..SESSIONS_PER_EXPIRY {
                date = next_weekday(date);
            }
            out.push(IstDateTime::new(date, close_time()));
        }
        out
    }

    /// The forward for `expiry`: the future carried at the rate
    /// from the expiry that trades now to that one (cost of carry, with no
    /// dividend yield). The future itself for the expiry that trades now.
    #[must_use]
    pub fn forward_for(&self, expiry: IstDateTime) -> f64 {
        let now = self.now();
        let carry = years_to_expiry(now, expiry) - years_to_expiry(now, self.expiry);
        self.ltp * (self.rate.rate() * carry).exp()
    }

    /// The chain for `expiry`, lowest strike first: the one that trades now
    /// as repriced on every tick, or a later one priced the same way, with
    /// the core's Black-76 on its own forward, and no open interest (the
    /// open interest covers only the expiry that trades now).
    #[must_use]
    pub fn chain_at(&self, expiry: IstDateTime) -> Vec<Row> {
        if expiry == self.expiry {
            return self.chain.clone();
        }
        let forward = self.forward_for(expiry);
        let years = years_to_expiry(self.now(), expiry);
        self.chain
            .iter()
            .map(|row| {
                let iv = smile(forward, row.strike);
                let terms = (forward, row.strike, years, iv);
                Row {
                    strike: row.strike,
                    call: quote(OptionKind::Call, terms, self.rate, 0),
                    put: quote(OptionKind::Put, terms, self.rate, 0),
                }
            })
            .collect()
    }

    /// The price of an option of `kind` at `strike` on `expiry`,
    /// now, on the 0.05 step.
    #[must_use]
    pub fn option_price_at(&self, kind: OptionKind, strike: f64, expiry: IstDateTime) -> f64 {
        let forward = self.forward_for(expiry);
        let years = years_to_expiry(self.now(), expiry);
        let iv = smile(forward, strike);
        quote(kind, (forward, strike, years, iv), self.rate, 0).ltp
    }

    /// When the option `instrument` expires: on the day it names while that
    /// is listed, else on the expiry that trades now.
    #[must_use]
    pub fn expiry_of(&self, instrument: Instrument) -> IstDateTime {
        let listed = |day| self.expiries().into_iter().find(|e| e.date() == day);
        instrument.expiry().and_then(listed).unwrap_or(self.expiry)
    }

    /// The price of an option of `kind` at `strike` on `expiry` at the
    /// moment `at`, with the future at `future` then.
    #[must_use]
    pub fn option_then(
        &self,
        (kind, strike, expiry): (OptionKind, f64, IstDateTime),
        future: f64,
        at: IstDateTime,
    ) -> f64 {
        let years = years_to_expiry(at, expiry);
        let carry = years - years_to_expiry(at, self.expiry);
        let forward = future * (self.rate.rate() * carry).exp();
        let iv = smile(forward, strike);
        quote(kind, (forward, strike, years, iv), self.rate, 0).ltp
    }

    /// The price of `instrument` now, on the 0.05 step.
    #[must_use]
    pub fn price(&self, instrument: Instrument) -> f64 {
        match instrument {
            Instrument::Future { .. } => self.ltp,
            Instrument::Share(share) => self.stock(share).map_or(0.0, |s| s.ltp),
            Instrument::Call { strike, .. } => self.option_price_at(
                OptionKind::Call,
                f64::from(strike),
                self.expiry_of(instrument),
            ),
            Instrument::Put { strike, .. } => self.option_price_at(
                OptionKind::Put,
                f64::from(strike),
                self.expiry_of(instrument),
            ),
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
            return match instrument {
                Instrument::Share(share) => self.stock_series(share),
                _ => self.series(),
            };
        };
        let expiry = self.expiry_of(instrument);
        let key = (kind, strike, expiry);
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
            let p = |future| self.option_then((kind, k, expiry), future, at);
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

    /// The candles of `share`; none for one the market
    /// does not have.
    #[must_use]
    pub fn stock_series(&self, share: Share) -> Series {
        let stock = self.stock(share);
        Series {
            candles: Rc::new(
                stock
                    .map(|s| s.candles.iter().copied().collect())
                    .unwrap_or_default(),
            ),
            first_index: self.first_index,
            last: stock.map_or(0.0, |s| s.ltp),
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
    key: Option<(OptionKind, crate::underlying::Strike, IstDateTime)>,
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
        let (mut a, mut b) = (
            Feed::test_market(7, monday()),
            Feed::test_market(7, monday()),
        );
        for _ in 0..500 {
            a.step();
            b.step();
        }
        a.reprice();
        b.reprice();
        assert_eq!(a.ltp.to_bits(), b.ltp.to_bits());
        assert_eq!(a.candles, b.candles);
        assert_eq!(a.chain, b.chain);
        let c = Feed::test_market(8, monday());
        assert_ne!(a.candles, c.candles);
    }

    #[::core::prelude::v1::test]
    fn history_is_one_session_on_the_weekday_before() {
        let feed = Feed::test_market(1, monday());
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
        let mut feed = Feed::test_market(1, monday());
        feed.step();
        let open = feed.candles.back().expect("candle");
        assert_eq!(open.time, IstDateTime::new(monday(), hm(9, 15)));
        assert_eq!(feed.candles.len(), 376);
    }

    #[::core::prelude::v1::test]
    fn prices_stay_on_the_tick() {
        let feed = Feed::test_market(3, monday());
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
        let feed = Feed::test_market(5, monday());
        let years = years_to_expiry(feed.now(), feed.expiry);
        let discount = (-TEST_RATE * years).exp();
        // call - put = (forward - strike) discounted, up to the tick rounding.
        for row in &feed.chain {
            let parity = row.call.ltp - row.put.ltp - discount * (feed.ltp - row.strike);
            if row.call.ltp > TICK && row.put.ltp > TICK {
                assert!(parity.abs() <= TICK + 1e-9, "{} {parity}", row.strike);
            }
            // Black-76 deltas are discounted too.
            assert!((row.call.delta - row.put.delta - discount).abs() < 1e-9);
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
        let mut feed = Feed::test_market(1, monday());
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
        let mut feed = Feed::test_market(3, monday());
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
        let feed = Feed::test_market(5, monday());
        let atm = feed.atm_strike;
        let row = feed
            .chain
            .iter()
            .find(|r| (r.strike - atm).abs() < 1e-6)
            .expect("atm row");
        let strike = atm as u32;
        assert_eq!(feed.price(Instrument::NIFTY_FUT), feed.ltp);
        assert!((feed.price(Instrument::nifty_call(strike)) - row.call.ltp).abs() < 1e-9);
        assert!((feed.price(Instrument::nifty_put(strike)) - row.put.ltp).abs() < 1e-9);
    }

    #[::core::prelude::v1::test]
    fn option_candles_follow_the_future_and_update_on_each_tick() {
        let mut feed = Feed::test_market(5, monday());
        let strike = feed.atm_strike as u32;
        let call = Instrument::nifty_call(strike);
        let put = Instrument::nifty_put(strike);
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
            feed.series_for(Instrument::NIFTY_FUT, &mut cache).candles,
            feed.series().candles
        );
    }

    #[::core::prelude::v1::test]
    fn option_candles_drop_what_the_future_drops() {
        let mut feed = Feed::test_market(3, monday());
        let call = Instrument::nifty_call(feed.atm_strike as u32);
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
    fn made_up_stocks_walk_beside_the_future_without_moving_it() {
        let mut feed = Feed::test_market(9, monday());
        assert_eq!(feed.stocks.len(), STOCKS);
        assert_eq!(STOCKS, TEST_SHARES.len());
        for stock in &feed.stocks {
            // The same candles as the future: one session, the same times.
            assert_eq!(stock.candles.len(), feed.candles.len());
            for (s, f) in stock.candles.iter().zip(&feed.candles) {
                assert_eq!(s.time, f.time);
                assert!(s.low <= s.open.min(s.close) && s.high >= s.open.max(s.close));
            }
            let t = stock.ltp / TICK;
            assert!((t - t.round()).abs() < 1e-6 && stock.ltp >= TICK);
        }
        // Each stock has its own walk.
        let lasts: Vec<u64> = feed.stocks.iter().map(|s| s.ltp.to_bits()).collect();
        assert!(
            lasts
                .iter()
                .enumerate()
                .all(|(i, a)| !lasts[i + 1..].contains(a))
        );
        // The same seed gives the same stocks.
        let again = Feed::test_market(9, monday());
        for (a, b) in feed.stocks.iter().zip(&again.stocks) {
            assert_eq!(a.candles, b.candles);
        }
        // Prices, candles and series per instrument.
        let amber = Instrument::test_share(0);
        let absent = Share::new(Listed::Nse, "ABSENT").expect("share");
        assert_eq!(feed.price(amber), feed.stocks[0].ltp);
        assert_eq!(feed.price(Instrument::Share(absent)), 0.0);
        let series = feed.series_for(amber, &mut OptionCandles::default());
        assert_eq!(series.candles.len(), feed.candles.len());
        assert_eq!(series.last, feed.stocks[0].ltp);
        assert!(feed.own_candles(Instrument::nifty_call(24_000)).is_none());
        assert!(feed.stock_series(absent).candles.is_empty());
        // Dropping old candles keeps them in step.
        for _ in 0..(CANDLE_SECONDS * MAX_CANDLES as u64) {
            feed.step();
        }
        for stock in &feed.stocks {
            assert_eq!(stock.candles.len(), MAX_CANDLES);
            assert_eq!(stock.candles[0].time, feed.candles[0].time);
        }
    }

    #[::core::prelude::v1::test]
    fn the_stocks_leave_the_futures_walk_as_it_was() {
        // The future's walk reads only the market's own numbers: a market
        // with the stocks' numbers taken away walks the same way.
        let feed = Feed::test_market(11, monday());
        let mut rng = Rng::new(11);
        let mut ltp = START_PRICE;
        let sigma = WALK_VOL / SECONDS_PER_YEAR.sqrt();
        for _ in 0..SESSION_SECONDS {
            let drift = (START_PRICE - ltp) / START_PRICE * 1e-4;
            ltp *= (drift + sigma * rng.normal()).exp();
            ltp = (ltp / TICK).round() * TICK;
            let _ = rng.next_u64();
        }
        assert_eq!(ltp.to_bits(), feed.ltp.to_bits());
    }

    #[::core::prelude::v1::test]
    fn later_expiries_are_priced_on_the_carried_future() {
        let feed = Feed::test_market(5, monday());
        let expiries = feed.expiries();
        assert_eq!(expiries.len(), EXPIRIES);
        assert_eq!(expiries[0], feed.expiry);
        // Tuesday's expiry, then every third weekday after it.
        let dates: Vec<Date> = expiries.iter().map(|e| e.date()).collect();
        let day = |d: u8| Date::from_calendar_date(2026, Month::December, d).expect("date");
        assert_eq!(dates, vec![day(15), day(18), day(23), day(28)]);
        assert!(expiries.iter().all(|e| e.time() == close_time()));
        // The chain that trades now is the repriced one, on the future.
        assert_eq!(feed.chain_at(feed.expiry), feed.chain);
        assert!((feed.forward_for(feed.expiry) - feed.ltp).abs() < 1e-9);
        // A later one carries the future at the rate: F e^(r (T2 - T1)).
        let later = expiries[2];
        let now = feed.now();
        let carry = years_to_expiry(now, later) - years_to_expiry(now, feed.expiry);
        let forward = feed.forward_for(later);
        assert!((forward - feed.ltp * (TEST_RATE * carry).exp()).abs() < 1e-9);
        assert!(forward > feed.ltp);
        let chain = feed.chain_at(later);
        let discount = (-TEST_RATE * years_to_expiry(now, later)).exp();
        for (row, near) in chain.iter().zip(&feed.chain) {
            assert_eq!(row.strike, near.strike);
            assert_eq!((row.call.oi, row.put.oi), (0, 0));
            // A call on a later expiry is worth at least the near one (more
            // time, a higher forward), and parity holds on the carried
            // forward. A deep put can be worth less later: its strike is
            // discounted for longer.
            assert!(row.call.ltp >= near.call.ltp);
            if row.call.ltp > TICK && row.put.ltp > TICK {
                let parity = row.call.ltp - row.put.ltp - discount * (forward - row.strike);
                assert!(parity.abs() <= TICK + 1e-9, "{} {parity}", row.strike);
            }
            let k = row.strike;
            assert_eq!(
                feed.option_price_at(OptionKind::Call, k, later),
                row.call.ltp
            );
            assert_eq!(feed.option_price_at(OptionKind::Put, k, later), row.put.ltp);
        }
    }

    #[::core::prelude::v1::test]
    fn weekdays_skip_the_weekend() {
        let friday = Date::from_calendar_date(2026, Month::December, 11).expect("date");
        assert_eq!(next_weekday(friday), monday());
        assert_eq!(previous_weekday(monday()), friday);
    }
}
