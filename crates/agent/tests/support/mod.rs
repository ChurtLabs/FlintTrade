//! Made-up markets and records for the tests.
#![allow(dead_code, reason = "each test file uses some of it")]

use std::collections::BTreeMap;

use flinttrade_backtest::monte_carlo::Xoshiro256;
use flinttrade_backtest::replay::{Brokerage, Candle, Margin, Setup, Slippage};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::tries::{RecordError, TryHistory, TryRecord};
use time::macros::{date, offset};
use time::{Date, Duration, PrimitiveDateTime, Time};

pub const FIRST_DAY: Date = date!(2024 - 01 - 01);

pub fn at(day: Date, clock: Time) -> IstDateTime {
    IstDateTime::from_offset(PrimitiveDateTime::new(day, clock).assume_offset(offset!(+5:30)))
}

/// A number about 0 with a spread of about 1.
pub fn noise(random: &mut Xoshiro256) -> f64 {
    let sum: usize = (0..12).map(|_| random.below(1_000_000)).sum();
    sum as f64 / 1e6 - 6.0
}

/// Five-minute candles of `days` days in a row. `size` gives each candle's
/// usual return from the day's number and the candle's.
pub fn market(days: usize, seed: u64, size: impl Fn(usize, usize) -> f64) -> Vec<Candle> {
    let mut random = Xoshiro256::new(seed);
    let mut price = 1000.0_f64;
    let mut out = Vec::new();
    for number in 0..days {
        let day = FIRST_DAY + Duration::days(number as i64);
        for candle in 0..75 {
            let open_at = PrimitiveDateTime::new(day, time::macros::time!(09:15))
                .assume_offset(offset!(+5:30))
                + Duration::minutes(5 * candle as i64);
            let open = price;
            price *= (size(number, candle) * noise(&mut random)).exp();
            let money = |value: f64| Decimal::try_from(value).expect("a price").round_dp(4);
            let end_at = IstDateTime::from_offset(open_at + Duration::minutes(5));
            out.push(Candle {
                open_at: IstDateTime::from_offset(open_at),
                end_at,
                known_at: end_at,
                bar: Bar {
                    open: money(open),
                    high: money(open.max(price)),
                    low: money(open.min(price)),
                    close: money(price),
                    volume: Some(Decimal::from(1000)),
                    oi: None,
                },
            });
        }
    }
    out
}

/// A record of tries kept in memory, which writes `now_ms` beside each.
#[derive(Debug, Default)]
pub struct Tries {
    pub now_ms: i64,
    pub tried: BTreeMap<String, Vec<(String, i64)>>,
    pub opened: Vec<String>,
}

impl TryRecord for Tries {
    fn record(&mut self, playbook: &str, versions: &[&str]) -> Result<u64, RecordError> {
        let tried = self.tried.entry(playbook.to_owned()).or_default();
        for version in versions {
            if !tried.iter().any(|(old, _)| old == version) {
                tried.push(((*version).to_owned(), self.now_ms));
            }
        }
        Ok(tried.len() as u64)
    }

    fn open_sealed(&mut self, playbook: &str, _: &str, _: Date) -> Result<(), RecordError> {
        if self.opened.iter().any(|open| open == playbook) {
            return Err(RecordError::AlreadyOpened);
        }
        self.opened.push(playbook.to_owned());
        Ok(())
    }
}

impl TryHistory for Tries {
    fn first_tries(&self, playbook: &str) -> Result<Vec<(String, i64)>, RecordError> {
        Ok(self.tried.get(playbook).cloned().unwrap_or_default())
    }
}

/// An intraday share with ₹1,00,000 and no broker's charges.
pub fn share(symbol: &str) -> Setup {
    Setup {
        instrument: Instrument {
            id: InstrumentId::new(Exchange::Nse, symbol).expect("an id"),
            symbol: symbol.into(),
            underlying: symbol.into(),
            kind: InstrumentKind::Equity,
            expiry: None,
            strike: None,
            tick_size: Decimal::new(5, 2),
            settlement: Some(SettlementKind::Delivery),
            lots: LotSchedule::fixed(date!(2020 - 01 - 01), LotTerms::per_unit(1)),
            broker_quantities: Vec::new(),
        },
        product: Product::Mis,
        fund: None,
        capital: Decimal::from(100_000),
        margin: Margin::Full,
        brokerage: Brokerage::LeftOut,
        slippage: Slippage::NONE,
        square_off: Some(time::macros::time!(15:15)),
        settlement_price: None,
        cost_multiple: 1,
        late_candles: 0,
        trade_from: None,
        rules_on: None,
        perpetual: None,
        facts: BTreeMap::new(),
    }
}
