//! The example playbooks: what their rules do on candles made by hand.

use flinttrade_backtest::playbooks::{Playbook, daily_trend, opening_range};
use flinttrade_backtest::replay::{Brokerage, Candle, Margin, Setup, Slippage, StrategyReplay};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::code;
use flinttrade_strategy::file::{Holding, StrategyFile};
use flinttrade_strategy::orders::OrderState;
use time::macros::{date, time};
use time::{Date, Duration};

const DAY: Date = date!(2026 - 06 - 01);
/// Five-minute candles from 09:15 to 15:30.
const PER_DAY: usize = 75;

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

/// A day of five-minute candles from each one's close in rupees, opening at
/// the close before it. The day's first trade is far from the market, as some
/// real ones are. After the last given close the price stays there.
fn day(on: Date, closes: &[i64]) -> Vec<Candle> {
    let mut before = closes[0] * 3 / 2;
    (0..PER_DAY)
        .map(|at| {
            let first = IstDateTime::new(on, time!(09:15)).as_offset();
            let open_at = IstDateTime::from_offset(first + Duration::minutes(5 * at as i64));
            let end_at = IstDateTime::from_offset(open_at.as_offset() + Duration::minutes(5));
            let close = closes.get(at).copied().unwrap_or(before);
            let (open, close) = (
                Decimal::from(std::mem::replace(&mut before, close)),
                Decimal::from(close),
            );
            Candle {
                open_at,
                end_at,
                known_at: end_at,
                bar: Bar {
                    open,
                    high: open.max(close),
                    low: open.min(close),
                    close,
                    volume: Some(d("100000")),
                    oi: None,
                },
            }
        })
        .collect()
}

fn setup() -> Setup {
    Setup {
        instrument: Instrument {
            id: InstrumentId::new(Exchange::Nse, "3045").expect("id"),
            symbol: "SBIN".into(),
            underlying: "SBIN".into(),
            kind: InstrumentKind::Equity,
            expiry: None,
            strike: None,
            tick_size: d("0.05"),
            settlement: Some(SettlementKind::Delivery),
            lots: LotSchedule::fixed(date!(2020 - 01 - 01), LotTerms::per_unit(1)),
            broker_quantities: Vec::new(),
        },
        product: Product::Mis,
        fund: None,
        capital: d("100000"),
        margin: Margin::Full,
        brokerage: Brokerage::LeftOut,
        slippage: Slippage::NONE,
        square_off: Some(time!(15:20)),
        settlement_price: None,
        cost_multiple: 1,
        late_candles: 0,
        trade_from: None,
        rules_on: None,
        perpetual: None,
        facts: Default::default(),
    }
}

/// Every fill: `09:35 buy 104`.
fn fills(file: &StrategyFile, candles: &[Candle]) -> Vec<String> {
    let mut setup = setup();
    if file.prices.holding == Holding::Overnight {
        setup.product = Product::Cnc;
    }
    let ran = StrategyReplay::run(&setup, candles, file).expect("run");
    ran.orders
        .iter()
        .filter_map(|update| match &update.state {
            OrderState::Filled(fill) => {
                let at = fill.time.time();
                Some(format!(
                    "{:02}:{:02} {} {}",
                    at.hour(),
                    at.minute(),
                    fill.side.code().to_lowercase(),
                    fill.price.normalize()
                ))
            }
            _ => None,
        })
        .collect()
}

fn version<'a>(playbook: &'a Playbook, name: &str) -> &'a StrategyFile {
    &playbook
        .versions
        .iter()
        .find(|(this, _)| this == name)
        .unwrap_or_else(|| panic!("no version {name}"))
        .1
}

#[test]
fn a_close_above_the_opening_range_buys_and_is_out_by_the_square_off() {
    let playbook = opening_range();
    // The odd first trade is left out, so the range is 98 to 102.
    let candles = day(DAY, &[100, 102, 98, 101, 103, 106]);
    assert_eq!(
        fills(version(&playbook, "until 09:30"), &candles),
        ["09:40 buy 103", "15:15 sell 106"]
    );
}

#[test]
fn a_close_below_the_range_sells_and_its_stop_is_the_other_side() {
    let playbook = opening_range();
    let candles = day(DAY, &[100, 102, 98, 97, 96, 99, 101, 104, 110]);
    // The stop is the range's high, and the day has no second entry.
    assert_eq!(
        fills(version(&playbook, "until 09:30"), &candles),
        ["09:35 sell 97", "09:55 buy 102"]
    );
}

#[test]
fn a_longer_range_waits_for_its_own_end() {
    let playbook = opening_range();
    let candles = day(DAY, &[100, 102, 98, 103, 104, 101, 105]);
    // Until 09:45: 98 to 104, so only the seventh candle breaks out.
    assert_eq!(
        fills(version(&playbook, "until 09:45"), &candles),
        ["09:50 buy 105", "15:15 sell 105"]
    );
    assert!(fills(version(&playbook, "until 10:15"), &candles).is_empty());
}

#[test]
fn a_target_is_twice_the_range_from_the_breakout() {
    let playbook = opening_range();
    let candles = day(DAY, &[100, 102, 98, 103, 107, 112, 120]);
    assert_eq!(
        fills(version(&playbook, "until 09:30, target 2 ranges"), &candles),
        ["09:35 buy 103", "09:45 sell 111"]
    );
}

#[test]
fn a_day_that_stays_in_its_range_or_leaves_it_late_has_no_trade() {
    let playbook = opening_range();
    let mut closes = vec![100, 102, 98];
    closes.extend([100; 60]);
    closes.push(110);
    let candles = day(DAY, &closes);
    assert!(fills(version(&playbook, "until 09:30"), &candles).is_empty());
}

#[test]
fn each_day_has_its_own_range() {
    let playbook = opening_range();
    let mut candles = day(DAY, &[100, 102, 98, 103]);
    candles.extend(day(DAY + Duration::DAY, &[200, 202, 198, 201]));
    assert_eq!(
        fills(version(&playbook, "until 09:30"), &candles),
        ["09:35 buy 103", "15:15 sell 103"]
    );
}

#[test]
fn the_simple_rule_holds_from_the_morning_to_the_square_off() {
    let candles = day(DAY, &[100, 102, 98, 103]);
    assert_eq!(
        fills(&opening_range().simple, &candles),
        ["09:20 buy 100", "15:15 sell 103"]
    );
}

/// Days at one price each, from the first of June on.
fn days(prices: &[i64]) -> Vec<Candle> {
    let on = |at: usize| DAY + Duration::days(at as i64);
    let days = prices.iter().enumerate();
    days.flat_map(|(at, price)| day(on(at), &[*price]))
        .collect()
}

#[test]
fn the_daily_trend_is_held_from_a_close_above_its_average_to_one_below() {
    // Twenty even days, then up, up, down, and one more day.
    let mut prices = vec![100; 20];
    prices.extend([110, 120, 90, 95]);
    assert_eq!(
        fills(version(&daily_trend(), "20 days"), &days(&prices)),
        ["09:20 buy 120", "09:20 sell 95"]
    );
}

#[test]
fn the_daily_trend_waits_until_its_average_is_known() {
    let prices: Vec<i64> = (100..119).collect();
    assert!(fills(version(&daily_trend(), "20 days"), &days(&prices)).is_empty());
}

#[test]
fn the_slow_simple_rule_buys_once_and_keeps_it() {
    assert_eq!(
        fills(&daily_trend().simple, &days(&[100, 90, 120])),
        ["09:20 buy 100"]
    );
}

#[test]
fn every_version_is_a_sound_file_with_its_own_name() {
    for (playbook, count) in [(opening_range(), 6), (daily_trend(), 3)] {
        sound(&playbook, count);
    }
}

fn sound(playbook: &Playbook, count: usize) {
    let names: std::collections::BTreeSet<_> =
        playbook.versions.iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), count);
    for (name, file) in &playbook.versions {
        assert_eq!(file.check(), Ok(()), "{name}");
        // Every rule can be read in the code view.
        assert_eq!(code::read(&code::write(file)).as_ref(), Ok(file), "{name}");
    }
}
