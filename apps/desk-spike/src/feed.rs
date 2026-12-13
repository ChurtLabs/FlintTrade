//! Synthetic market feed for the spike.
//!
//! A seeded random walk drives a NIFTY-like future. One tick is one market
//! second, so with the default 50 ms tick a one-minute candle closes every
//! three seconds. The option chain is priced from the forward with Black-76
//! and a fixed expiry cut-off. Nothing here talks to a network or a broker.

use std::collections::VecDeque;

/// Candles kept in memory. Older ones are dropped.
pub const MAX_CANDLES: usize = 3_000;
/// Market seconds in one candle.
pub const CANDLE_SECONDS: u64 = 60;
/// Strikes either side of the starting at-the-money strike.
pub const STRIKES_EACH_SIDE: usize = 20;
/// Distance between strikes.
pub const STRIKE_STEP: f64 = 50.0;
/// Contracts in one lot.
pub const LOT: u32 = 75;

const START_PRICE: f64 = 24_000.0;
/// Annual volatility of the walk.
const WALK_VOL: f64 = 0.14;
/// Trading seconds in a year: 252 days of 6h15m.
const SECONDS_PER_YEAR: f64 = 252.0 * 22_500.0;
/// The chain's expiry is this many market seconds after the start.
const EXPIRY_SECONDS: f64 = 3.0 * 22_500.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candle {
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quote {
    pub ltp: f64,
    pub iv: f64,
    pub delta: f64,
    pub oi: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainRow {
    pub strike: f64,
    pub call: Quote,
    pub put: Quote,
}

/// xorshift64*: small, fast, and the same sequence on every machine.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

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

/// The whole synthetic market, advanced one tick at a time.
#[derive(Clone, Debug)]
pub struct Feed {
    rng: Rng,
    /// Market seconds since the start.
    pub seconds: u64,
    pub ltp: f64,
    pub candles: VecDeque<Candle>,
    /// Index of `candles[0]` counted from the first candle ever made.
    pub first_index: u64,
    pub chain: Vec<ChainRow>,
    pub atm_strike: f64,
}

impl Feed {
    pub fn new(seed: u64) -> Self {
        let atm = (START_PRICE / STRIKE_STEP).round() * STRIKE_STEP;
        let mut feed = Self {
            rng: Rng::new(seed),
            seconds: 0,
            ltp: START_PRICE,
            candles: VecDeque::with_capacity(MAX_CANDLES),
            first_index: 0,
            chain: (0..=2 * STRIKES_EACH_SIDE)
                .map(|i| ChainRow {
                    strike: atm + (i as f64 - STRIKES_EACH_SIDE as f64) * STRIKE_STEP,
                    call: Quote::default(),
                    put: Quote::default(),
                })
                .collect(),
            atm_strike: atm,
        };
        // Start with a day of history so the chart has something to show.
        for _ in 0..(CANDLE_SECONDS * 375) {
            feed.step();
        }
        feed.reprice();
        feed
    }

    /// Advances one market second. Call [`Feed::reprice`] after a batch.
    pub fn step(&mut self) {
        let sigma = WALK_VOL / SECONDS_PER_YEAR.sqrt();
        // A slow pull back toward the start keeps long runs on screen.
        let drift = (START_PRICE - self.ltp) / START_PRICE * 1e-4;
        self.ltp *= (drift + sigma * self.rng.normal()).exp();
        self.ltp = (self.ltp / 0.05).round() * 0.05;
        let volume = 75 * (1 + self.rng.next_u64() % 40);

        if self.seconds.is_multiple_of(CANDLE_SECONDS) || self.candles.is_empty() {
            if self.candles.len() == MAX_CANDLES {
                self.candles.pop_front();
                self.first_index += 1;
            }
            self.candles.push_back(Candle {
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

    /// Reprices the chain from the current forward.
    pub fn reprice(&mut self) {
        let forward = self.ltp;
        let t = ((EXPIRY_SECONDS - self.seconds as f64).max(60.0)) / SECONDS_PER_YEAR;
        self.atm_strike = (forward / STRIKE_STEP).round() * STRIKE_STEP;
        for row in &mut self.chain {
            let iv = smile(forward, row.strike);
            let (call, put, call_delta, put_delta) = black76(forward, row.strike, t, iv);
            let distance = ((row.strike - forward) / STRIKE_STEP).abs();
            let oi = (2_000_000.0 * (-distance / 6.0).exp()) as u64;
            row.call = Quote {
                ltp: tick(call),
                iv,
                delta: call_delta,
                oi: oi + 75 * (row.strike as u64 % 7),
            };
            row.put = Quote {
                ltp: tick(put),
                iv,
                delta: put_delta,
                oi: oi + 75 * (row.strike as u64 % 5),
            };
        }
    }
}

fn tick(price: f64) -> f64 {
    ((price / 0.05).round() * 0.05).max(0.05)
}

/// A simple volatility smile: 13% at the money, rising with log moneyness.
pub fn smile(forward: f64, strike: f64) -> f64 {
    let m = (strike / forward).ln();
    0.13 + 1.8 * m * m - 0.15 * m
}

/// Black-76 on a forward with no discounting: call, put, call delta, put delta.
pub fn black76(forward: f64, strike: f64, years: f64, vol: f64) -> (f64, f64, f64, f64) {
    let sd = vol * years.sqrt();
    let d1 = ((forward / strike).ln() + 0.5 * sd * sd) / sd;
    let d2 = d1 - sd;
    let call = forward * norm_cdf(d1) - strike * norm_cdf(d2);
    let put = strike * norm_cdf(-d2) - forward * norm_cdf(-d1);
    (call, put, norm_cdf(d1), norm_cdf(d1) - 1.0)
}

/// Standard normal CDF (Abramowitz and Stegun 7.1.26, error below 1.5e-7).
pub fn norm_cdf(x: f64) -> f64 {
    let z = x.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let poly = t
        * (0.254_829_592
            + t * (-0.284_496_736
                + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let erf = 1.0 - poly * (-z * z).exp();
    if x >= 0.0 {
        0.5 * (1.0 + erf)
    } else {
        0.5 * (1.0 - erf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_market() {
        let (mut a, mut b) = (Feed::new(7), Feed::new(7));
        for _ in 0..500 {
            a.step();
            b.step();
        }
        a.reprice();
        b.reprice();
        assert_eq!(a.ltp.to_bits(), b.ltp.to_bits());
        assert_eq!(a.candles, b.candles);
        assert_eq!(a.chain, b.chain);
    }

    #[test]
    fn candles_close_every_minute_and_hold_their_range() {
        let feed = Feed::new(1);
        assert_eq!(feed.candles.len(), 375);
        for c in &feed.candles {
            assert!(c.low <= c.open.min(c.close) && c.high >= c.open.max(c.close));
        }
    }

    #[test]
    fn put_call_parity_holds_on_the_forward() {
        let (call, put, cd, pd) = black76(24_000.0, 24_200.0, 3.0 / 252.0, 0.13);
        assert!((call - put - (24_000.0 - 24_200.0)).abs() < 1e-6);
        assert!((cd - pd - 1.0).abs() < 1e-12);
    }

    #[test]
    fn norm_cdf_matches_known_points() {
        assert!((norm_cdf(0.0) - 0.5).abs() < 1e-7);
        assert!((norm_cdf(1.96) - 0.975_002_1).abs() < 1e-6);
        assert!((norm_cdf(-1.0) - 0.158_655_3).abs() < 1e-6);
    }

    #[test]
    fn old_candles_are_dropped_past_the_limit() {
        let mut feed = Feed::new(3);
        for _ in 0..(CANDLE_SECONDS * MAX_CANDLES as u64) {
            feed.step();
        }
        assert_eq!(feed.candles.len(), MAX_CANDLES);
        assert!(feed.first_index > 0);
    }
}
