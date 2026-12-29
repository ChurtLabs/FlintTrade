//! Test data: open interest for the test market's chain
//! ([`crate::feed::Feed::test_market`]). The shipped desk builds none.
//!
//! Nothing here comes from an exchange. Each expiry starts with a seeded
//! profile around the test future: calls built up above it and puts
//! below, more at round strikes. Through the session the figures drift as
//! writers add out-of-the-money contracts and in-the-money ones are closed,
//! with seeded noise, every few market seconds. The figures are in
//! contracts, and the test market says so ([`OI_UNIT`]), so the core's GEX
//! and max pain have a unit to work with.
//!
//! A snapshot is kept at the session's open and every
//! [`SNAPSHOT_SECONDS`] after, for the change in open interest through the
//! day.

// Only the test market builds a book, so outside the tests it is unused.
#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "only the tests build a market until a price feed exists"
    )
)]

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::oi::{OiUnit, OpenInterest};

use crate::feed::{Rng, STRIKE_STEP};
use crate::underlying::Strike;

/// The unit the open interest is in: contracts (lots).
pub const OI_UNIT: OiUnit = OiUnit::Contracts;
/// Market seconds between snapshots: 15 minutes.
pub const SNAPSHOT_SECONDS: u64 = 900;
/// Market seconds between changes to the figures.
pub const STEP_SECONDS: u64 = 5;
/// The size of a typical strike's open interest, in contracts.
const BASE: f64 = 90_000.0;
/// The fewest contracts a strike keeps open.
const FLOOR: f64 = 50.0;
/// Steps in a session, for spreading the day's drift.
const STEPS_PER_SESSION: f64 = (crate::feed::SESSION_SECONDS / STEP_SECONDS) as f64;
/// Kept apart from the price walk's numbers, so adding open interest did
/// not change the test prices.
const STREAM: u64 = 0x9E37_79B9_7F4A_7C15;

/// One strike's open interest and the day's traded contracts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrikeOi {
    /// The strike, in rupees.
    pub strike: Strike,
    /// Call open interest, in contracts.
    pub call: u64,
    /// Put open interest, in contracts.
    pub put: u64,
    /// Call contracts traded this session.
    pub call_volume: u64,
    /// Put contracts traded this session.
    pub put_volume: u64,
}

impl StrikeOi {
    /// The call's open interest with its unit.
    #[must_use]
    pub const fn call_oi(&self) -> OpenInterest {
        OpenInterest {
            value: self.call,
            unit: OI_UNIT,
        }
    }

    /// The put's open interest with its unit.
    #[must_use]
    pub const fn put_oi(&self) -> OpenInterest {
        OpenInterest {
            value: self.put,
            unit: OI_UNIT,
        }
    }
}

/// The chain's open interest at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// When it was taken.
    pub at: IstDateTime,
    /// Every strike, lowest first.
    pub strikes: Vec<StrikeOi>,
}

/// The open interest of the test chain.
#[derive(Clone, Debug)]
pub struct OiBook {
    rng: Rng,
    strikes: Vec<Strike>,
    call: Vec<f64>,
    put: Vec<f64>,
    call_volume: Vec<f64>,
    put_volume: Vec<f64>,
    /// This session's snapshots: the open first, then every
    /// [`SNAPSHOT_SECONDS`].
    pub snapshots: Vec<Snapshot>,
}

impl OiBook {
    /// The open interest for `strikes` (lowest first) on the market seeded
    /// with `seed`. Nothing is open until [`Self::open_session`].
    #[must_use]
    pub fn new(seed: u64, strikes: &[f64]) -> Self {
        let n = strikes.len();
        Self {
            rng: Rng::new(seed ^ STREAM),
            strikes: strikes
                .iter()
                .map(|&k| Strike::rupees(k.round() as u32))
                .collect(),
            call: vec![0.0; n],
            put: vec![0.0; n],
            call_volume: vec![0.0; n],
            put_volume: vec![0.0; n],
            snapshots: Vec::new(),
        }
    }

    /// Opens a session at `at` with the future at `forward`. A new expiry
    /// starts from a fresh seeded profile; otherwise the open interest
    /// carries over from the close. The day's volume starts at nothing.
    pub fn open_session(&mut self, at: IstDateTime, forward: f64, new_expiry: bool) {
        if new_expiry {
            for i in 0..self.strikes.len() {
                let k = f64::from(self.strikes[i]);
                let wall = if self.strikes[i].paise().is_multiple_of(500 * 100) {
                    1.5
                } else {
                    1.0
                };
                let bump = |centre: f64| 0.25 + (-((k - centre) / 600.0).powi(2)).exp();
                self.call[i] =
                    BASE * bump(forward + 300.0) * wall * (0.85 + 0.3 * self.rng.uniform());
                self.put[i] =
                    BASE * bump(forward - 300.0) * wall * (0.85 + 0.3 * self.rng.uniform());
            }
        }
        self.call_volume.fill(0.0);
        self.put_volume.fill(0.0);
        self.snapshots.clear();
        self.snapshot(at);
    }

    /// Moves the figures on by one step with the future at `forward`:
    /// out-of-the-money contracts are added, in-the-money ones closed, most
    /// near the money, with seeded noise.
    pub fn step(&mut self, forward: f64) {
        for i in 0..self.strikes.len() {
            let k = f64::from(self.strikes[i]);
            let away = (k - forward) / STRIKE_STEP;
            let activity = (-away.abs() / 8.0).exp();
            let grow = BASE * 0.15 / STEPS_PER_SESSION * activity;
            let noise = BASE * 0.004 * activity;
            // Calls are out of the money above the future, puts below.
            let (call_drift, put_drift) = if away > 0.0 {
                (grow, -0.5 * grow)
            } else {
                (-0.5 * grow, grow)
            };
            let call_change = call_drift + noise * self.rng.normal();
            let put_change = put_drift + noise * self.rng.normal();
            self.call[i] = (self.call[i] + call_change).max(FLOOR);
            self.put[i] = (self.put[i] + put_change).max(FLOOR);
            let traded = BASE * 0.01 * activity;
            self.call_volume[i] += call_change.abs() * 2.0 + traded * self.rng.uniform();
            self.put_volume[i] += put_change.abs() * 2.0 + traded * self.rng.uniform();
        }
    }

    /// Keeps the figures now as a snapshot taken at `at`.
    pub fn snapshot(&mut self, at: IstDateTime) {
        let strikes = self.now();
        self.snapshots.push(Snapshot { at, strikes });
    }

    /// Every strike's figures now, lowest strike first.
    #[must_use]
    pub fn now(&self) -> Vec<StrikeOi> {
        (0..self.strikes.len())
            .map(|i| StrikeOi {
                strike: self.strikes[i],
                call: self.call[i].round() as u64,
                put: self.put[i].round() as u64,
                call_volume: self.call_volume[i].round() as u64,
                put_volume: self.put_volume[i].round() as u64,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::underlying::Strike;
    use time::{Date, Month, Time};

    fn strikes() -> Vec<f64> {
        (0..41).map(|i| 23_000.0 + 50.0 * f64::from(i)).collect()
    }

    fn at(hour: u8, minute: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
            Time::from_hms(hour, minute, 0).expect("time"),
        )
    }

    fn opened(seed: u64) -> OiBook {
        let mut book = OiBook::new(seed, &strikes());
        book.open_session(at(9, 15), 24_000.0, true);
        book
    }

    #[::core::prelude::v1::test]
    fn the_same_seed_gives_the_same_open_interest() {
        let (mut a, mut b) = (opened(7), opened(7));
        for _ in 0..500 {
            a.step(24_010.0);
            b.step(24_010.0);
        }
        assert_eq!(a.now(), b.now());
        assert_ne!(opened(8).now(), opened(7).now());
    }

    #[::core::prelude::v1::test]
    fn calls_build_above_the_future_and_puts_below() {
        let book = opened(3);
        let now = book.now();
        assert_eq!(now.len(), 41);
        let calls_above: u64 = now
            .iter()
            .filter(|s| s.strike > Strike::rupees(24_000))
            .map(|s| s.call)
            .sum();
        let calls_below: u64 = now
            .iter()
            .filter(|s| s.strike < Strike::rupees(24_000))
            .map(|s| s.call)
            .sum();
        let puts_above: u64 = now
            .iter()
            .filter(|s| s.strike > Strike::rupees(24_000))
            .map(|s| s.put)
            .sum();
        let puts_below: u64 = now
            .iter()
            .filter(|s| s.strike < Strike::rupees(24_000))
            .map(|s| s.put)
            .sum();
        assert!(calls_above > calls_below && puts_below > puts_above);
        for s in &now {
            assert!(s.call >= FLOOR as u64 && s.put >= FLOOR as u64);
            // Nothing past a couple of lakh contracts at one strike.
            assert!(s.call < 300_000 && s.put < 300_000, "{s:?}");
            assert_eq!((s.call_volume, s.put_volume), (0, 0));
        }
        assert_eq!(book.snapshots.len(), 1);
        assert_eq!(book.snapshots.first().expect("open").strikes, now);
        assert_eq!(book.call_oi_unit(), OiUnit::Contracts);
    }

    #[::core::prelude::v1::test]
    fn the_day_moves_the_figures_but_keeps_them_sane() {
        let mut book = opened(11);
        let open = book.now();
        let steps = crate::feed::SESSION_SECONDS / STEP_SECONDS;
        for _ in 0..steps {
            book.step(24_000.0);
        }
        let close = book.now();
        assert_ne!(open, close);
        let total = |v: &[StrikeOi]| v.iter().map(|s| s.call + s.put).sum::<u64>();
        // Writers add more than is closed over a day, within reason.
        let (o, c) = (total(&open), total(&close));
        assert!(c > o && c < o * 2, "{o} to {c}");
        for (a, b) in open.iter().zip(&close) {
            assert_eq!(a.strike, b.strike);
            assert!(b.call >= FLOOR as u64 && b.put >= FLOOR as u64);
            assert!(b.call_volume > 0 && b.put_volume > 0);
        }
        // Out of the money near the money grows on the day.
        let near_call = close
            .iter()
            .find(|s| s.strike == Strike::rupees(24_200))
            .expect("strike");
        let near_call_open = open
            .iter()
            .find(|s| s.strike == Strike::rupees(24_200))
            .expect("strike");
        assert!(near_call.call > near_call_open.call);
        let near_put = close
            .iter()
            .find(|s| s.strike == Strike::rupees(23_800))
            .expect("strike");
        let near_put_open = open
            .iter()
            .find(|s| s.strike == Strike::rupees(23_800))
            .expect("strike");
        assert!(near_put.put > near_put_open.put);
    }

    #[::core::prelude::v1::test]
    fn a_new_session_carries_the_open_interest_and_a_new_expiry_does_not() {
        let mut book = opened(5);
        for _ in 0..1_000 {
            book.step(24_000.0);
        }
        book.snapshot(at(10, 0));
        assert_eq!(book.snapshots.len(), 2);
        let close = book.now();
        book.open_session(at(9, 15), 24_000.0, false);
        assert_eq!(book.snapshots.len(), 1);
        let carried = book.now();
        for (a, b) in close.iter().zip(&carried) {
            assert_eq!((a.call, a.put), (b.call, b.put));
            assert_eq!((b.call_volume, b.put_volume), (0, 0));
        }
        book.open_session(at(9, 15), 24_000.0, true);
        assert_ne!(book.now(), carried);
        assert!(
            book.now()
                .iter()
                .any(|s| s.strike == Strike::rupees(24_000))
        );
    }

    impl OiBook {
        fn call_oi_unit(&self) -> OiUnit {
            self.now()[0].call_oi().unit
        }
    }
}
