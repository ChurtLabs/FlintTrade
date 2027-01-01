//! Calculations on larger candles, such as a daily average in a strategy on
//! 15-minute candles.

mod common;

use common::{OPEN, candle, instrument, run, strategy};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_strategy::file::{CandleSize, StrategyFile};
use flinttrade_strategy::orders::{Account, Ask, Candle, Quantity};
use flinttrade_strategy::runner::{Runner, SavedRun};
use flinttrade_strategy::{Problem, candles_of, code};

const DAY: i64 = 86_400_000;
const QUARTER: i64 = 900_000;

/// The 15-minute candle `index` of a day, 25 of them from 09:15 to 15:30.
fn at(day: i64, index: i64, price: &str) -> Candle {
    candle(
        OPEN + day * DAY + index * QUARTER,
        [price, price, price, price],
        "10",
    )
}

fn account() -> Account {
    Account {
        position: None,
        waiting: Vec::new(),
        equity: None,
        lot_size: Decimal::ONE,
        legs: Vec::new(),
    }
}

/// The value of `x` at each candle's close, or "" when it is missing.
fn values_on(
    instrument: InstrumentId,
    before: &str,
    expr: &str,
    candles: &[Candle],
) -> Vec<String> {
    let mut runner = Runner::new(&asks(before, expr), instrument).unwrap();
    candles
        .iter()
        .map(|candle| {
            let decision = runner.on_candle(candle, &account(), &[]).unwrap();
            decision
                .requests
                .iter()
                .find_map(|request| match &request.ask {
                    Ask::Enter {
                        quantity: Quantity::Units(units),
                        ..
                    } => Some(units.normalize().to_string()),
                    _ => None,
                })
                .unwrap_or_default()
        })
        .collect()
}

fn asks(before: &str, expr: &str) -> StrategyFile {
    strategy(
        &format!("{before}\nexits(open_entries=1000)"),
        &format!("    buy(units={expr}, limit=0.01)"),
    )
}

fn values(before: &str, candles: &[Candle]) -> Vec<String> {
    values_on(instrument(), before, "x", candles)
}

#[test]
fn an_hourly_value_changes_when_its_hour_ends() {
    let candles: Vec<_> = ["1", "2", "3", "4", "5", "6", "7", "8", "9"]
        .iter()
        .zip(0..)
        .map(|(price, index)| at(0, index, price))
        .collect();
    assert_eq!(
        values("x = larger(\"60m\", close)", &candles),
        ["", "", "", "4", "4", "4", "4", "8", "8"]
    );
    assert_eq!(
        values(
            "x = larger(\"60m\", open + high * 10 + low * 100)",
            &candles
        ),
        ["", "", "", "141", "141", "141", "141", "585", "585"]
    );
    assert_eq!(
        values("x = larger(\"60m\", volume)", &candles)[3..5],
        ["40", "40"]
    );
    assert_eq!(
        values("x = larger(\"60m\", sma(close, 2))", &candles)[6..],
        ["", "6", "6"]
    );
    assert_eq!(
        values("x = larger(\"60m\", close[1])", &candles)[6..],
        ["", "4", "4"]
    );
}

#[test]
fn a_previous_value_changes_when_the_next_hour_begins() {
    let candles: Vec<_> = ["1", "2", "3", "4", "5", "6", "7", "8", "9"]
        .iter()
        .zip(0..)
        .map(|(price, index)| at(0, index, price))
        .collect();
    assert_eq!(
        values("x = larger(\"60m\", close, previous=True)", &candles),
        ["", "", "", "", "4", "4", "4", "4", "8"]
    );
}

#[test]
fn a_day_ends_with_its_session() {
    let candles = [
        at(0, 0, "1"),
        at(0, 23, "2"),
        at(0, 24, "3"),
        at(1, 0, "4"),
        at(1, 24, "5"),
    ];
    assert_eq!(
        values("x = larger(\"1d\", close)", &candles),
        ["", "", "3", "3", "5"]
    );
    assert_eq!(
        values("x = larger(\"1d\", close, previous=True)", &candles),
        ["", "", "", "3", "3"]
    );
    // The last hour is half an hour long.
    assert_eq!(
        values("x = larger(\"60m\", close)", &candles),
        ["", "2", "3", "3", "5"]
    );
}

#[test]
fn a_day_without_its_last_candle_ends_with_the_next_one() {
    let candles = [at(0, 0, "1"), at(0, 20, "2"), at(1, 0, "4"), at(1, 1, "5")];
    assert_eq!(
        values("x = larger(\"1d\", close)", &candles),
        ["", "", "2", "2"]
    );
}

#[test]
fn a_candle_after_the_close_is_not_part_of_the_day() {
    let candles = [at(0, 24, "3"), at(0, 25, "9"), at(1, 0, "4")];
    assert_eq!(
        values("x = larger(\"1d\", high)", &candles),
        ["3", "3", "3"]
    );
}

#[test]
fn a_week_ends_on_friday_or_when_the_next_one_begins() {
    // Thursday, Friday, Monday, Wednesday, then the next Monday.
    let candles = [
        at(0, 0, "1"),
        at(1, 24, "2"),
        at(4, 0, "3"),
        at(6, 24, "4"),
        at(11, 0, "5"),
    ];
    assert_eq!(
        values("x = larger(\"1w\", close)", &candles),
        ["", "2", "2", "2", "4"]
    );
}

#[test]
fn a_month_ends_on_its_last_weekday_or_when_the_next_one_begins() {
    // 1, 29 and 30 January (a Friday, the month's last trading day), 2 and 27
    // February, 2 March, and 1 April: no candle came on 31 March.
    let candles = [
        at(0, 0, "1"),
        at(28, 24, "2"),
        at(29, 24, "3"),
        at(32, 0, "4"),
        at(57, 24, "5"),
        at(60, 0, "6"),
        at(90, 0, "7"),
    ];
    assert_eq!(
        values("x = larger(\"1mo\", close)", &candles),
        ["", "", "3", "3", "5", "5", "6"]
    );
    // Quarters and years follow the calendar.
    assert_eq!(
        values("x = larger(\"3mo\", close)", &candles),
        ["", "", "", "", "", "", "6"]
    );
    let file = code::read("strategy(\"T\", candle=\"1d\", holding=\"overnight\")\nx = larger(\"12mo\", close)\ndef on_candle():\n    pass\n").unwrap();
    assert!(code::write(&file).contains("larger(\"12mo\", close)"));
}

/// The values of `x` when `other` has candles of its own.
fn values_with(before: &str, candles: &[Candle], other: &[Candle]) -> Vec<String> {
    let mut runner = Runner::new(&asks(before, "x"), instrument()).unwrap();
    let wanted: Vec<_> = runner.others().iter().map(ToString::to_string).collect();
    assert_eq!(wanted, ["NSE:NIFTY"]);
    for candle in other {
        runner.give(0, candle);
    }
    candles
        .iter()
        .map(|candle| {
            let decision = runner.on_candle(candle, &account(), &[]).unwrap();
            match decision.requests.first().map(|request| &request.ask) {
                Some(Ask::Enter {
                    quantity: Quantity::Units(units),
                    ..
                }) => units.normalize().to_string(),
                _ => String::new(),
            }
        })
        .collect()
}

#[test]
fn another_instruments_value_is_the_last_one_known_at_that_moment() {
    let own: Vec<_> = (0..4).map(|index| at(0, index, "1")).collect();
    // It has no second candle, and one after the last of the strategy's own.
    let other = [
        at(0, 0, "10"),
        at(0, 2, "30"),
        at(0, 3, "40"),
        at(0, 4, "50"),
    ];
    assert_eq!(
        values_with("x = other(\"NSE:NIFTY\", \"15m\", close)", &own, &other),
        ["10", "10", "30", "40"]
    );
    assert_eq!(
        values_with("x = other(\"NSE:NIFTY\", \"60m\", close)", &own, &other),
        ["", "", "", "40"]
    );
    assert_eq!(
        values_with(
            "n = other(\"NSE:NIFTY\", \"15m\", sma(close, 2))\nx = n + close",
            &own,
            &other
        ),
        ["", "", "21", "36"]
    );
}

#[test]
fn a_run_with_another_instrument_carries_on_where_it_stopped() {
    let before = "x = other(\"NSE:NIFTY\", \"15m\", ema(close, 3))";
    let own: Vec<_> = (0..20).map(|index| at(0, index, "1")).collect();
    let other: Vec<_> = (0..20)
        .map(|index| at(0, index, &(100 + index * index).to_string()))
        .collect();
    let whole = values_with(before, &own, &other);
    let mut runner = Runner::new(&asks(before, "x"), instrument()).unwrap();
    for (candle, its) in own.iter().zip(&other).take(12) {
        runner.give(0, its);
        runner.on_candle(candle, &account(), &[]).unwrap();
    }
    let saved = runner.save();
    let mut runner = Runner::restore_with(
        &saved,
        instrument(),
        &own[..12],
        std::slice::from_ref(&other),
    )
    .unwrap();
    for (candle, expected) in own[12..].iter().zip(&whole[12..]) {
        let decision = runner.on_candle(candle, &account(), &[]).unwrap();
        let Ask::Enter {
            quantity: Quantity::Units(units),
            ..
        } = &decision.requests[0].ask
        else {
            panic!("no entry");
        };
        assert_eq!(&units.normalize().to_string(), expected);
    }
}

#[test]
fn a_market_whose_close_is_not_certain_ends_its_day_with_the_next_one() {
    let mcx = InstrumentId::new(Exchange::Mcx, "1").unwrap();
    // 09:00 is a quarter of an hour before OPEN; 23:15 may or may not be the
    // last candle of the evening.
    let candles = [at(0, -1, "1"), at(0, 56, "2"), at(1, -1, "3")];
    assert_eq!(
        values_on(mcx.clone(), "x = larger(\"1d\", close)", "x", &candles),
        ["", "", "2"]
    );
    // Hours are counted from the market's own opening.
    let hour: Vec<_> = (-1..4).map(|index| at(0, index, "7")).collect();
    assert_eq!(
        values_on(mcx, "x = larger(\"60m\", close)", "x", &hour),
        ["", "", "", "7", "7"]
    );
}

#[test]
fn larger_values_can_be_read_by_each_other_and_by_everything_else() {
    let candles = [at(0, 24, "3"), at(1, 24, "5"), at(4, 24, "9")];
    let before = "n = setting(2)\nd = larger(\"1d\", close * 2)\nx = larger(\"1d\", d - d[1] + n)\ny = x + d + close";
    assert_eq!(
        values_on(instrument(), before, "y", &candles),
        ["", "21", "37"]
    );
}

#[test]
fn a_run_with_larger_candles_carries_on_where_it_stopped() {
    let file = asks(
        "d = larger(\"1d\", ema(close, 2))\nh = larger(\"60m\", high, previous=True)\nx = d + h",
        "x",
    );
    let candles: Vec<_> = (0..4)
        .flat_map(|day| {
            (0..25).map(move |index| at(day, index, &(day * 25 + index + 1).to_string()))
        })
        .collect();
    let whole = run(&file, &candles).decisions;
    let mut runner = Runner::new(&file, instrument()).unwrap();
    for candle in &candles[..60] {
        runner.on_candle(candle, &account(), &[]).unwrap();
    }
    let saved = serde_json::to_string(&runner.save()).unwrap();
    let saved: SavedRun = serde_json::from_str(&saved).unwrap();
    let mut runner = Runner::restore(&saved, instrument(), &candles[..60]).unwrap();
    let ask = |requests: &[flinttrade_strategy::orders::OrderRequest]| {
        requests.first().map(|request| request.ask.clone())
    };
    for (candle, expected) in candles[60..].iter().zip(&whole[60..]) {
        let decision = runner.on_candle(candle, &account(), &[]).unwrap();
        assert!(ask(&decision.requests).is_some());
        assert_eq!(ask(&decision.requests), ask(&expected.requests));
    }
}

fn problems(before: &str) -> Vec<Problem> {
    code::read(&format!(
        "strategy(\"T\", candle=\"15m\", holding=\"overnight\")\n{before}\ndef on_candle():\n    pass\n"
    ))
    .expect_err(before)
}

#[test]
fn mistakes_with_larger_candles_are_named() {
    for (before, expected) in [
        (
            "x = larger(\"15m\", close)",
            "larger than the strategy's own",
        ),
        (
            "x = larger(\"5m\", close)",
            "larger than the strategy's own",
        ),
        (
            "x = larger(\"20m\", close)",
            "a whole number of the strategy's own",
        ),
        (
            "y = sma(close, 2)\nx = larger(\"1d\", y)",
            "y is not worked out on 1d candles",
        ),
        (
            "y = larger(\"60m\", close)\nx = larger(\"1d\", y)",
            "y is not worked out on 1d candles",
        ),
        (
            "x = larger(\"1d\", position)",
            "a calculation can only read",
        ),
        (
            "x = larger(\"1d\")",
            "larger needs a candle size and a value",
        ),
        ("x = larger(1, close)", "a candle such as"),
        ("x = larger(\"5mo\", close)", "a candle such as"),
        (
            "x = other(\"NIFTY\", \"15m\", close)",
            "an exchange and a symbol",
        ),
        (
            "x = other(\"NSE:NIFTY\", \"5m\", close)",
            "at least as large as the strategy's own",
        ),
        (
            "y = other(\"NSE:NIFTY\", \"15m\", close)\nx = larger(\"1d\", y)",
            "y is not worked out on 1d candles",
        ),
        (
            "y = other(\"NSE:NIFTY\", \"15m\", close)\nx = other(\"NSE:TCS\", \"15m\", y)",
            "y is not worked out on 15m candles of NSE:TCS",
        ),
        (
            "x = 1 + larger(\"1d\", close)",
            "give larger(...) a name of its own",
        ),
    ] {
        let found = problems(before)[0].to_string();
        assert!(found.contains(expected), "{before}: {found}");
    }
}

#[test]
fn larger_candles_hold_what_traded_in_the_session_and_only_finished_ones() {
    // Prices rise by one each quarter of an hour.
    let mut candles: Vec<Candle> = (0..25)
        .map(|index| at(0, index, &(100 + index).to_string()))
        .collect();
    // The closing auction, after the close, and the next day's first quarter.
    candles.push(at(0, 25, "500"));
    candles.push(at(1, 0, "200"));
    let hours = candles_of(CandleSize::Minutes(60), Exchange::Nse, &candles);
    let shown: Vec<_> = hours
        .iter()
        .map(|c| {
            let quarter = (c.open_time.unix_millis() - OPEN) / QUARTER;
            (
                quarter,
                c.open.to_string(),
                c.close.to_string(),
                c.volume.to_string(),
            )
        })
        .collect();
    let row = |quarter, open: &str, close: &str, volume: &str| {
        (
            quarter,
            open.to_owned(),
            close.to_owned(),
            volume.to_owned(),
        )
    };
    assert_eq!(
        shown,
        [
            row(0, "100", "103", "40"),
            row(4, "104", "107", "40"),
            row(8, "108", "111", "40"),
            row(12, "112", "115", "40"),
            row(16, "116", "119", "40"),
            row(20, "120", "123", "40"),
            // Cut short by the close.
            row(24, "124", "124", "10"),
        ]
    );
}
