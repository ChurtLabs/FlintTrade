//! Prints how many milliseconds a backtest of one year of one-minute candles
//! takes: one share, the opening range breakout with that day.s charges.
//! `scripts/measure-desk.py` reads the number every night.
//!
//! The prices are made up, and are the same in every run.
#![allow(clippy::print_stdout)]

use std::time::Instant;

use flinttrade_backtest::playbooks::opening_range;
use flinttrade_backtest::random::Xoshiro256;
use flinttrade_backtest::replay::{
    Brokerage, Candle, Margin, PlayError, Setup, Slippage, StrategyReplay,
};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::CandleSize;
use time::macros::{date, time};
use time::{Duration, Weekday};

const DAYS: usize = 250;
const MINUTES: i64 = 375;

/// A year of trading days, a candle a minute, in steps of 5 paise.
fn candles() -> Vec<Candle> {
    let mut random = Xoshiro256::new(7);
    let mut paise = 80_000_i64;
    let price = |paise: i64| Decimal::new(paise.max(5), 2);
    std::iter::successors(date!(2025 - 01 - 01).into(), |day: &time::Date| {
        day.next_day()
    })
    .filter(|day| !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday))
    .take(DAYS)
    .flat_map(|day| (0..MINUTES).map(move |minute| (day, minute)))
    .map(|(day, minute)| {
        let opens = IstDateTime::new(day, time!(09:15)).as_offset() + Duration::minutes(minute);
        let end_at = IstDateTime::from_offset(opens + Duration::minutes(1));
        let open = paise;
        paise += 5 * (random.below(41) as i64 - 20);
        Candle {
            open_at: IstDateTime::from_offset(opens),
            end_at,
            known_at: end_at,
            bar: Bar {
                open: price(open),
                high: price(open.max(paise) + 10),
                low: price(open.min(paise) - 10),
                close: price(paise),
                volume: Some(Decimal::from(100_000)),
                oi: None,
            },
        }
    })
    .collect()
}

fn main() -> Result<(), PlayError> {
    let setup = Setup {
        instrument: Instrument {
            id: InstrumentId::new(Exchange::Nse, "3045").expect("an id"),
            symbol: "SBIN".into(),
            underlying: "SBIN".into(),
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
        capital: Decimal::from(200_000),
        margin: Margin::Full,
        brokerage: Brokerage::LeftOut,
        slippage: Slippage::NONE,
        square_off: Some(time!(15:15)),
        settlement_price: None,
        cost_multiple: 1,
        late_candles: 0,
        trade_from: None,
        rules_on: None,
        perpetual: None,
        facts: Default::default(),
    };
    let (_, mut file) = opening_range().versions.remove(0);
    file.prices.candle = CandleSize::Minutes(1);
    let candles = candles();
    let begun = Instant::now();
    let ran = StrategyReplay::run(&setup, &candles, &file)?;
    let took = begun.elapsed();
    assert!(!ran.orders.is_empty(), "the backtest sent no order");
    println!("{:.1}", took.as_secs_f64() * 1000.0);
    Ok(())
}
