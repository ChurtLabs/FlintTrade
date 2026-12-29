//! A strategy file on the replay: how its entries, exits and closes fill, and
//! what they cost.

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
use flinttrade_core::orders::brokerage::Fee;
use flinttrade_strategy::code;
use flinttrade_strategy::file::StrategyFile;
use flinttrade_strategy::orders::{Fill, FillReason, OrderState};
use flinttrade_strategy::plain::{PlainFiller, PlainRules, trades};
use flinttrade_strategy::runner::{Runner, SkipReason, replay};
use time::macros::{date, time};
use time::{Date, Duration, Time};

const DAY: Date = date!(2026 - 06 - 01);

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn later(from: IstDateTime, minutes: i64) -> IstDateTime {
    IstDateTime::from_offset(from.as_offset() + Duration::minutes(minutes))
}

/// Five-minute candles from `from` on `day`, known the moment they end.
fn candles_from(day: Date, from: Time, rows: &[[&str; 4]]) -> Vec<Candle> {
    (0_i64..)
        .zip(rows)
        .map(|(index, [open, high, low, close])| {
            let open_at = later(IstDateTime::new(day, from), 5 * index);
            let end_at = later(open_at, 5);
            Candle {
                open_at,
                end_at,
                known_at: end_at,
                bar: Bar {
                    open: d(open),
                    high: d(high),
                    low: d(low),
                    close: d(close),
                    volume: Some(d("100000")),
                    oi: None,
                },
            }
        })
        .collect()
}

fn candles(rows: &[[&str; 4]]) -> Vec<Candle> {
    candles_from(DAY, time!(09:15), rows)
}

/// Candles whose four prices are the same.
fn flat(prices: &[&str]) -> Vec<Candle> {
    candles(&prices.iter().map(|price| [*price; 4]).collect::<Vec<_>>())
}

fn quiet(mut candle: Candle) -> Candle {
    candle.bar.volume = Some(Decimal::ZERO);
    candle
}

fn share() -> Instrument {
    Instrument {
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
    }
}

fn call(expiry: Date) -> Instrument {
    Instrument {
        id: InstrumentId::new(Exchange::Nfo, "50001").expect("id"),
        symbol: "NIFTY02JUN2625000CE".into(),
        underlying: "NIFTY".into(),
        kind: InstrumentKind::Call,
        expiry: Some(expiry),
        strike: Some(d("25000")),
        settlement: Some(SettlementKind::Cash),
        lots: LotSchedule::fixed(date!(2026 - 01 - 01), LotTerms::per_unit(65)),
        ..share()
    }
}

fn setup(product: Product) -> Setup {
    Setup {
        instrument: share(),
        product,
        capital: d("1000000"),
        margin: Margin::Full,
        brokerage: Brokerage::LeftOut,
        slippage: Slippage::NONE,
        square_off: Some(time!(15:15)),
        settlement_price: None,
        cost_multiple: 1,
        late_candles: 0,
        trade_from: None,
        rules_on: None,
        facts: Default::default(),
    }
}

/// An intraday strategy on five-minute candles from its rules, indented once.
fn intraday(before: &str, rules: &str) -> StrategyFile {
    file("intraday", before, rules)
}

fn file(holding: &str, before: &str, rules: &str) -> StrategyFile {
    let text = format!(
        "strategy(\"Test\", candle=\"5m\", holding=\"{holding}\")\n{before}\ndef on_candle():\n{rules}\n"
    );
    code::read(&text).unwrap_or_else(|problems| panic!("{problems:?}\n{text}"))
}

fn run(file: &StrategyFile, candles: &[Candle]) -> StrategyReplay {
    StrategyReplay::run(&setup(Product::Mis), candles, file).expect("run")
}

/// Every fill and refusal, as text: `09:20 entry buy 10 at 100 (1)`, the last
/// being the entry's number.
fn events(ran: &StrategyReplay) -> Vec<String> {
    ran.orders
        .iter()
        .filter_map(|update| match &update.state {
            OrderState::Filled(fill) => Some(format!(
                "{} {} {} {} at {} ({})",
                clock(fill.time),
                serde_json::to_value(fill.reason)
                    .expect("reason")
                    .as_str()
                    .expect("word"),
                fill.side.code(),
                fill.units.normalize(),
                fill.price.normalize(),
                fill.entry
            )),
            OrderState::Refused { code } => Some(format!("{code} ({})", update.number)),
            _ => None,
        })
        .collect()
}

fn clock(at: IstDateTime) -> String {
    format!("{:02}:{:02}", at.time().hour(), at.time().minute())
}

fn fills(ran: &StrategyReplay) -> Vec<&Fill> {
    ran.orders
        .iter()
        .filter_map(|update| match &update.state {
            OrderState::Filled(fill) => Some(fill),
            _ => None,
        })
        .collect()
}

#[test]
fn an_order_fills_at_the_next_open_and_pays_its_charges() {
    let rules = "    if candle_number == 0:\n        buy(units=10)\n    if candle_number == 2:\n        close_position()";
    let ran = run(
        &intraday("", rules),
        &flat(&["100", "101", "102", "103", "104"]),
    );
    assert_eq!(
        events(&ran),
        [
            "09:20 entry buy 10 at 101 (1)",
            "09:30 close sell 10 at 103 (1)"
        ]
    );
    let charges: Decimal = fills(&ran).iter().map(|fill| fill.charges).sum();
    assert!(charges > Decimal::ZERO);
    assert_eq!(charges, ran.replay.charges);
    assert_eq!(ran.replay.net, d("20") - charges);
    assert_eq!(ran.replay.trades.len(), 1);
}

#[test]
fn slippage_is_in_the_price_and_told() {
    let mut setup = setup(Product::Mis);
    setup.slippage.ticks = 2;
    let rules = "    if candle_number == 0:\n        buy(units=10)";
    let ran = StrategyReplay::run(&setup, &flat(&["100", "101", "102"]), &intraday("", rules))
        .expect("run");
    assert_eq!(fills(&ran)[0].price, d("101.10"));
    assert_eq!(fills(&ran)[0].slippage, d("1"));
}

#[test]
fn a_new_entry_replaces_a_waiting_one_of_the_same_name() {
    let rules = "    if candle_number == 0:\n        buy(units=10, limit=90)\n    if candle_number == 1:\n        buy(units=5, limit=95)";
    let ran = run(
        &intraday("", rules),
        &candles(&[
            ["100"; 4],
            ["100"; 4],
            ["100", "100", "85", "100"],
            ["100"; 4],
        ]),
    );
    assert_eq!(events(&ran)[0], "09:30 entry buy 5 at 95 (2)");
    assert_eq!(fills(&ran).len(), 2, "one entry and the day's end");
}

#[test]
fn an_opposite_entry_closes_first_and_one_too_many_is_refused() {
    let rules = "    if candle_number == 0:\n        buy(units=10, id=\"a\")\n        buy(units=10, id=\"b\")\n    if candle_number == 2:\n        sell(units=4)";
    let ran = run(
        &intraday("", rules),
        &flat(&["100", "101", "102", "103", "104"]),
    );
    assert_eq!(
        events(&ran)[..4],
        [
            "09:20 entry buy 10 at 101 (1)",
            "too_many_entries (2)",
            "09:30 reverse sell 10 at 103 (1)",
            "09:30 entry sell 4 at 103 (3)"
        ]
    );
}

#[test]
fn a_share_sale_for_delivery_closes_but_never_opens_a_short() {
    let rules = "    if candle_number == 0:\n        buy(units=10)\n    if candle_number == 1:\n        sell(units=10)";
    let ran = StrategyReplay::run(
        &setup(Product::Cnc),
        &flat(&["100", "101", "102", "103"]),
        &file("overnight", "", rules),
    )
    .expect("run");
    assert_eq!(
        events(&ran),
        [
            "09:20 entry buy 10 at 101 (1)",
            "09:25 reverse sell 10 at 102 (1)",
            "short_delivery (2)"
        ]
    );
}

#[test]
fn an_entry_the_money_does_not_cover_is_refused() {
    let rules = "    if candle_number == 0:\n        buy(units=20000)";
    let ran = run(&intraday("", rules), &flat(&["100", "101", "102"]));
    assert_eq!(events(&ran), ["not_enough_money (1)"]);
}

#[test]
fn named_exits_claim_their_parts_and_the_stop_wins_a_doubtful_candle() {
    let rules = "    if candle_number == 0:
        buy(units=10, id=\"L\")
    protect(target=10, stop=20, id=\"L\", percent=50, name=\"T1\")
    protect(target=20, stop=20, id=\"L\", units=3, name=\"T2\")
    protect(target=30, stop=5, id=\"L\", name=\"rest\")";
    let ran = run(
        &intraday("", rules),
        &candles(&[
            ["100"; 4],
            ["100"; 4],
            // The first target alone.
            ["100", "111", "100", "105"],
            // The second target and the rest's stop.
            ["105", "121", "94", "105"],
            ["105"; 4],
        ]),
    );
    assert_eq!(
        events(&ran),
        [
            "09:20 entry buy 10 at 100 (1)",
            "09:30 target sell 5 at 110 (1)",
            "09:35 stop sell 2 at 95 (1)",
            "09:35 target sell 3 at 120 (1)"
        ]
    );
    assert_eq!(ran.replay.assumed_worst, 0);
}

#[test]
fn a_stop_and_target_in_one_candle_count_as_the_stop() {
    let rules = "    if candle_number == 0:\n        buy(units=10, stop=5, target=5)";
    let ran = run(
        &intraday("", rules),
        &candles(&[["100"; 4], ["100"; 4], ["100", "106", "94", "100"]]),
    );
    assert_eq!(events(&ran)[1], "09:30 stop sell 10 at 95 (1)");
    assert_eq!(ran.replay.assumed_worst, 1);
}

#[test]
fn a_part_under_one_lot_is_refused_and_claims_nothing() {
    let mut setup = setup(Product::Mis);
    setup.instrument = call(date!(2026 - 06 - 02));
    let rules = "    if candle_number == 0:
        buy(lots=1, id=\"L\")
        protect(target=5, id=\"L\", percent=50, name=\"half\")
        protect(target=10, id=\"L\", name=\"rest\")";
    let ran = StrategyReplay::run(
        &setup,
        &candles(&[["100"; 4], ["100"; 4], ["100", "111", "100", "110"]]),
        &intraday("", rules),
    )
    .expect("run");
    assert_eq!(
        events(&ran),
        [
            "09:20 entry buy 65 at 100 (1)",
            "part_too_small (2)",
            "09:30 target sell 65 at 110 (1)"
        ]
    );
}

#[test]
fn a_stop_jumped_over_fills_at_the_open() {
    let rules = "    if candle_number == 0:\n        buy(units=10, stop=5)";
    let ran = run(
        &intraday("", rules),
        &candles(&[["100"; 4], ["100"; 4], ["90", "91", "89", "90"]]),
    );
    assert_eq!(events(&ran)[1], "09:25 stop sell 10 at 90 (1)");
}

#[test]
fn a_stop_on_the_wrong_side_of_a_fill_earns_nothing() {
    // The stop is a price above the limit the entry fills at.
    let rules = "    if candle_number == 0:\n        buy(units=10, limit=95)\n        protect(stop_price=98)";
    let ran = run(
        &intraday("", rules),
        &candles(&[["100"; 4], ["100", "100", "94", "99"], ["99"; 4]]),
    );
    assert_eq!(
        events(&ran),
        [
            "09:25 entry buy 10 at 95 (1)",
            "09:25 stop sell 10 at 95 (1)"
        ]
    );
}

#[test]
fn a_trailing_stop_moves_only_when_a_candle_has_finished() {
    let rules = "    if candle_number == 0:\n        buy(units=10, trail=3)";
    let entered = [["100"; 4], ["100"; 4]];
    let check = |rows: &[[&str; 4]], expected: &str, doubts: usize| {
        let rows = [&entered[..], rows].concat();
        let ran = run(&intraday("", rules), &candles(&rows));
        assert_eq!(events(&ran)[1], expected);
        assert_eq!(ran.replay.assumed_worst, doubts, "{expected}");
    };
    // The stop is at 97 until the candle ends, then at 107.
    check(
        &[["100", "110", "99", "109"], ["108", "108", "106", "107"]],
        "09:35 trail sell 10 at 107 (1)",
        1,
    );
    // The old stop comes first when both could.
    check(
        &[["100", "110", "96", "109"]],
        "09:30 trail sell 10 at 97 (1)",
        1,
    );
    // A close already past the moved stop is sold at the close.
    check(
        &[["100", "110", "99", "101"]],
        "09:30 trail sell 10 at 101 (1)",
        1,
    );
    // A calm rise leaves no doubt.
    check(
        &[["100", "102", "100", "102"], ["102", "102", "98", "98"]],
        "09:35 trail sell 10 at 99 (1)",
        0,
    );
}

#[test]
fn a_trailing_stop_can_start_later_and_works_for_a_short() {
    let rules = "    if candle_number == 0:\n        sell(units=10, trail=3, trail_after=5)";
    let ran = run(
        &intraday("", rules),
        &candles(&[
            ["100"; 4],
            ["100"; 4],
            // Not in profit by 5 yet.
            ["100", "104", "96", "104"],
            ["96", "96", "94", "94"],
            ["94", "98", "94", "98"],
        ]),
    );
    assert_eq!(events(&ran)[1], "09:40 trail buy 10 at 97 (1)");
}

#[test]
fn protecting_again_keeps_the_best_price_of_a_trailing_stop() {
    let rules = "    if candle_number == 0:\n        buy(units=10)\n    protect(trail=3)";
    let ran = run(
        &intraday("", rules),
        &candles(&[
            ["100"; 4],
            ["100"; 4],
            ["100", "110", "100", "109"],
            ["109", "109", "108", "108"],
            ["108", "108", "100", "100"],
        ]),
    );
    assert_eq!(events(&ran)[1], "09:40 trail sell 10 at 107 (1)");
}

#[test]
fn one_entry_of_a_group_fills_the_one_nearest_the_open() {
    let check = |group: &str, row: [&str; 4]| {
        let rules = format!(
            "    if candle_number == 0:
        buy(units=1, trigger=105, id=\"up\"{group})
        sell(units=1, trigger=97, id=\"down\"{group})"
        );
        let ran = run(
            &intraday("", &rules),
            &candles(&[["100"; 4], row, ["100"; 4]]),
        );
        let mut events = events(&ran);
        events.pop();
        events
    };
    let both = ["100", "106", "95", "100"];
    assert_eq!(
        check(", group=\"g\"", both),
        ["09:25 entry sell 1 at 97 (2)"]
    );
    assert_eq!(
        check("", both),
        [
            "09:25 entry sell 1 at 97 (2)",
            "09:25 reverse buy 1 at 105 (2)",
            "09:25 entry buy 1 at 105 (1)"
        ]
    );
    // The first asked wins a tie, and a jumped price comes before both.
    assert_eq!(
        check(", group=\"g\"", ["101", "106", "95", "100"]),
        ["09:25 entry buy 1 at 105 (1)"]
    );
    assert_eq!(
        check(", group=\"g\"", ["106", "106", "95", "100"]),
        ["09:20 entry buy 1 at 106 (1)"]
    );
}

#[test]
fn a_close_covers_only_what_was_open_when_it_was_asked() {
    let rules = "    if candle_number == 0:
        buy(units=10)
    if candle_number == 1:
        close_position(percent=50)
        close_position()
        buy(units=7, id=\"new\")
    if candle_number == 2:
        close_position(\"never\")
    if candle_number == 99:
        buy(units=1, id=\"never\")";
    let ran = run(
        &intraday("exits(open_entries=2)", rules),
        &flat(&["100", "101", "102", "103", "104"]),
    );
    assert_eq!(
        events(&ran)[..5],
        [
            "09:20 entry buy 10 at 101 (1)",
            "09:25 close sell 5 at 102 (1)",
            "09:25 close sell 5 at 102 (1)",
            "09:25 entry buy 7 at 102 (4)",
            "nothing_to_close (5)"
        ]
    );
}

#[test]
fn closing_several_entries_is_one_order_and_they_share_its_cost() {
    let mut setup = setup(Product::Mis);
    setup.brokerage = Brokerage::Own(Fee {
        flat: Some(d("20")),
        ..Fee::default()
    });
    let rules = "    if candle_number == 0:\n        buy(units=30, id=\"a\")\n        buy(units=10, id=\"b\")\n    if candle_number == 1:\n        close_position()";
    let ran = StrategyReplay::run(
        &setup,
        &flat(&["100", "100", "100", "100"]),
        &intraday("exits(open_entries=2)", rules),
    )
    .expect("run");
    let fills = fills(&ran);
    let closes = &fills[2..];
    assert_eq!(closes.len(), 2);
    assert_eq!(ran.replay.fills.len(), 3);
    let shared: Decimal = closes.iter().map(|fill| fill.charges).sum();
    assert_eq!(shared, ran.replay.fills[2].charges);
    assert_eq!(closes[0].charges, (shared * d("0.75")).round_dp(2));
}

#[test]
fn a_close_of_units_in_all_takes_the_oldest_entries_first() {
    let rules = |units: u32| {
        format!(
            "    if candle_number == 0:\n        buy(units=30, id=\"a\")\n        buy(units=10, id=\"b\")\n    if candle_number == 1:\n        close_position(total_units={units})"
        )
    };
    let closed = |units: u32| {
        let file = intraday("exits(open_entries=2)", &rules(units));
        let ran = run(&file, &flat(&["100", "100", "100"]));
        assert!(ran.replay.fills.len() >= 3);
        let filled = fills(&ran);
        let closes = filled
            .iter()
            .filter(|fill| fill.reason == FillReason::Close);
        closes
            .map(|fill| (fill.entry, fill.units))
            .collect::<Vec<_>>()
    };
    let (a, b) = (1, 2);
    assert_eq!(closed(20), [(a, d("20"))]);
    assert_eq!(closed(35), [(a, d("30")), (b, d("5"))]);
    assert_eq!(closed(99), [(a, d("30")), (b, d("10"))]);
}

#[test]
fn sizes_from_equity_count_charges_and_the_open_position() {
    let rules = "    if candle_number == 0:\n        buy(units=100, id=\"a\")\n    if candle_number == 2:\n        buy(equity_percent=50, id=\"b\")";
    let file = intraday("exits(open_entries=2)", rules);
    let mut candles = flat(&["100", "100", "150", "150", "150"]);
    let ran = run(&file, &candles);
    // Half of 1,005,000 buys 3,350; the charges leave one fewer.
    assert_eq!(fills(&ran)[1].units, d("3349"));
    candles.truncate(3);
    assert_eq!(
        run(&file, &candles).replay.equity.last().expect("last").1,
        d("1005000") - run(&file, &candles).replay.charges
    );
}

#[test]
fn quiet_candles_are_hidden_but_for_the_square_off() {
    let rules = "    if candle_number == 1:\n        buy(units=10)";
    let file = intraday("exits(square_off=\"09:40\")", rules);
    let mut candles = flat(&["100", "101", "102", "103", "104", "105", "106"]);
    for quiet_one in [1, 4, 5] {
        candles[quiet_one] = quiet(candles[quiet_one]);
    }
    let ran = run(&file, &candles);
    // The second candle it sees is the third, so it buys at the fourth. The
    // candle ending 09:40 is quiet and shown, so the close is asked then.
    assert_eq!(
        events(&ran),
        [
            "09:30 entry buy 10 at 103 (1)",
            "09:45 close sell 10 at 106 (1)"
        ]
    );
    assert_eq!(ran.replay.hidden_candles, 2);
}

#[test]
fn a_candle_without_a_volume_is_shown() {
    let rules = "    if candle_number == 1:\n        buy(units=10)";
    let mut candles = flat(&["100", "101", "102", "103"]);
    candles[1].bar.volume = None;
    let ran = run(&intraday("", rules), &candles);
    assert_eq!(events(&ran)[0], "09:25 entry buy 10 at 102 (1)");
    assert_eq!(ran.replay.hidden_candles, 0);
}

#[test]
fn the_clock_squares_off_and_refuses_what_waits() {
    let rules = "    if candle_number == 0:\n        buy(units=10, id=\"a\")\n        buy(units=10, limit=50, id=\"b\")";
    let candles = candles_from(DAY, time!(15:05), &[["100"; 4]; 4]);
    let ran = run(&intraday("exits(open_entries=2)", rules), &candles);
    assert_eq!(
        events(&ran),
        [
            "15:10 entry buy 10 at 100 (1)",
            "15:15 close sell 10 at 100 (1)",
            "after_square_off (2)"
        ]
    );
}

#[test]
fn candles_before_the_first_trading_day_only_warm_up() {
    let rules = "    if sma(close, 3) > 0 and position == 0:\n        buy(units=1)";
    let mut candles = flat(&["100", "100", "100"]);
    let next = date!(2026 - 06 - 02);
    candles.extend(candles_from(next, time!(09:15), &[["100"; 4]; 3]));
    let mut setup = setup(Product::Mis);
    setup.trade_from = Some(next);
    let ran = StrategyReplay::run(&setup, &candles, &intraday("", rules)).expect("run");
    // Its average is ready on the new day's first candle.
    assert_eq!(events(&ran)[0], "09:20 entry buy 1 at 100 (1)");
    assert_eq!(fills(&ran)[0].time.date(), next);
}

#[test]
fn a_late_run_does_everything_later() {
    let rules = "    if position == 0:\n        buy(units=1, stop=5)\n    if candles_in_trade == 1:\n        close_position()";
    let mut setup = setup(Product::Mis);
    let file = intraday("exits(entries_per_day=1)", rules);
    let prices = flat(&["100", "101", "102", "103", "104", "105", "106"]);
    let run = |setup: &Setup| {
        let ran = StrategyReplay::run(setup, &prices, &file).expect("run");
        events(&ran)
            .into_iter()
            .filter(|event| event.contains(" at "))
            .collect::<Vec<_>>()
    };
    let on_time = run(&setup);
    setup.late_candles = 1;
    let late = run(&setup);
    assert!(on_time[0].starts_with("09:20 entry"), "{on_time:?}");
    assert!(late[0].starts_with("09:25 entry"), "{late:?}");
    assert!(on_time[1].starts_with("09:30 close"), "{on_time:?}");
    assert!(late[1].starts_with("09:40 close"), "{late:?}");
}

#[test]
fn an_order_larger_than_the_candle_waits() {
    let rules = "    if candle_number == 0:\n        buy(units=10, stop=5)";
    let mut candles = candles(&[
        ["100"; 4],
        ["100"; 4],
        ["100"; 4],
        ["96", "96", "90", "96"],
        ["97"; 4],
    ]);
    candles[1].bar.volume = Some(d("9"));
    candles[3].bar.volume = Some(d("9"));
    let ran = run(&intraday("", rules), &candles);
    assert_eq!(
        events(&ran),
        [
            "09:25 entry buy 10 at 100 (1)",
            "09:35 stop sell 10 at 97 (1)"
        ],
        "a stop once set off sells at the next chance"
    );
}

#[test]
fn prices_are_put_on_the_contracts_ticks() {
    let rules = "    if candle_number == 0:\n        buy(units=10, limit=99.98, stop=5.01)";
    let ran = run(
        &intraday("", rules),
        &candles(&[
            ["100"; 4],
            ["100", "100", "99", "100"],
            ["99", "99", "90", "91"],
        ]),
    );
    assert_eq!(
        events(&ran),
        [
            "09:25 entry buy 10 at 99.95 (1)",
            "09:30 stop sell 10 at 94.9 (1)"
        ]
    );
}

#[test]
fn units_that_are_not_whole_lots_are_refused() {
    let mut setup = setup(Product::Mis);
    setup.instrument = call(date!(2026 - 06 - 02));
    // The order is made on a day with lots of 65 and trades with lots of 75.
    setup.instrument.lots = LotSchedule::new(vec![
        flinttrade_core::instrument::LotRevision {
            effective_from: date!(2026 - 01 - 01),
            terms: LotTerms::per_unit(65),
        },
        flinttrade_core::instrument::LotRevision {
            effective_from: date!(2026 - 06 - 02),
            terms: LotTerms::per_unit(75),
        },
    ])
    .expect("lots");
    setup.settlement_price = Some(d("25000"));
    let mut candles = candles_from(DAY, time!(15:25), &[["100"; 4]]);
    candles.extend(candles_from(
        date!(2026 - 06 - 02),
        time!(09:15),
        &[["100"; 4]; 2],
    ));
    let rules = "    if candle_number == 0:\n        buy(units=65)";
    let ran = StrategyReplay::run(&setup, &candles, &intraday("", rules)).expect("run");
    assert_eq!(events(&ran), ["part_lot (1)"]);
}

#[test]
fn an_expiry_settles_every_entry() {
    let mut setup = setup(Product::Nrml);
    setup.instrument = call(DAY);
    setup.settlement_price = Some(d("25150"));
    let rules =
        "    if candle_number == 0:\n        buy(lots=1, id=\"a\")\n        buy(lots=2, id=\"b\")";
    let ran = StrategyReplay::run(
        &setup,
        &flat(&["100", "100", "100"]),
        &file("overnight", "exits(open_entries=2)", rules),
    )
    .expect("run");
    assert_eq!(
        events(&ran)[2..],
        [
            "09:30 close sell 65 at 150 (1)",
            "09:30 close sell 130 at 150 (2)"
        ]
    );
    assert!(ran.replay.open.is_none());
}

#[test]
fn a_run_that_does_not_fit_the_strategy_is_refused() {
    let prices = flat(&["100", "101"]);
    let refused = |setup: &Setup, candles: &[Candle], file: &StrategyFile| {
        StrategyReplay::run(setup, candles, file).expect_err("refused")
    };
    let day = intraday("", "    buy(units=1)");
    let overnight = file("overnight", "", "    buy(units=1)");
    let mis = setup(Product::Mis);
    assert!(matches!(
        refused(&setup(Product::Cnc), &prices, &day),
        PlayError::Setting(_)
    ));
    assert!(matches!(
        refused(&mis, &prices, &overnight),
        PlayError::Setting(_)
    ));
    let mut long = prices.clone();
    long[0].end_at = later(long[0].open_at, 4);
    long[1].end_at = later(long[1].open_at, 15);
    long[1].known_at = long[1].end_at;
    assert_eq!(
        refused(&mis, &long, &day),
        PlayError::CandleSize { candle: 1 }
    );
    let daily = code::read(
        "strategy(\"Test\", candle=\"1d\", holding=\"overnight\")\ndef on_candle():\n    buy(units=1)\n",
    )
    .expect("read");
    assert_eq!(
        refused(&setup(Product::Cnc), &prices, &daily),
        PlayError::CandleSize { candle: 1 }
    );
    let unread = intraday(
        "",
        "    not_converted(\"strategy.exit(qty=1)\", reason=\"part of an entry\")",
    );
    assert!(matches!(
        refused(&mis, &prices, &unread),
        PlayError::Strategy(problems) if problems.len() == 1
    ));
}

#[test]
fn entries_left_out_are_told_with_their_reason() {
    let ran = run(
        &intraday("", "    buy(units=1, stop=atr(14))"),
        &flat(&["100", "101"]),
    );
    assert_eq!(ran.skipped.len(), 2);
    assert_eq!(ran.skipped[0].1.reason, SkipReason::NoPrice);
    assert_eq!(ran.skipped[0].0, ran.replay.equity[0].0);
}

/// Eight days of made-up five-minute candles.
fn wandering() -> Vec<Candle> {
    let mut price = 1000_i64;
    let mut seed = 7_u64;
    let mut rows = Vec::new();
    for _ in 0..600 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let step = i64::try_from((seed >> 33) % 21).expect("small") - 10;
        let open = price;
        price = (price + step).max(100);
        let row = [open, open.max(price) + 3, open.min(price) - 3, price];
        rows.push(row.map(|price| format!("{price}")));
    }
    let days = rows.chunks(75).enumerate().flat_map(|(day, rows)| {
        let rows: Vec<[&str; 4]> = rows
            .iter()
            .map(|row| row.each_ref().map(|s| &**s))
            .collect();
        candles_from(
            DAY + Duration::days(i64::try_from(day).expect("small")),
            time!(09:15),
            &rows,
        )
    });
    days.collect()
}

/// Rules that use every kind of order at once.
fn busy() -> StrategyFile {
    let rules = "    if crosses_above(fast, slow):
        buy(units=30, trigger=high + 2, id=\"up\", group=\"g\", stop=12)
        buy(units=20, limit=low - 2, id=\"dip\", group=\"g\")
        protect(target=9, id=\"up\", percent=50, name=\"half\")
        protect(trail=6, trail_after=4, id=\"up\", name=\"rest\")
        protect(stop_percent=1, target=15, id=\"dip\")
    if crosses_below(fast, slow):
        sell(units=25, id=\"down\", trail=8)
    if candles_in_trade == 9:
        close_position(percent=40)
    if candles_in_trade > 20:
        close_position()";
    intraday(
        "fast = ema(close, 4)\nslow = ema(close, 11)\nexits(open_entries=3)",
        rules,
    )
}

#[test]
fn the_entries_and_the_account_agree_to_the_paisa() {
    let mut setup = setup(Product::Mis);
    setup.slippage.ticks = 1;
    let ran = StrategyReplay::run(&setup, &wandering(), &busy()).expect("run");
    let mut cash = Decimal::ZERO;
    let mut held = Decimal::ZERO;
    let (mut charges, mut slippage) = (Decimal::ZERO, Decimal::ZERO);
    for fill in fills(&ran) {
        let sign = if fill.side == flinttrade_strategy::file::Side::Buy {
            Decimal::ONE
        } else {
            -Decimal::ONE
        };
        held += sign * fill.units;
        cash -= sign * fill.units * fill.price + fill.charges;
        charges += fill.charges;
        slippage += fill.slippage;
    }
    assert!(ran.replay.trades.len() > 10, "{}", ran.replay.trades.len());
    for reason in [
        FillReason::Entry,
        FillReason::Close,
        FillReason::Reverse,
        FillReason::Stop,
        FillReason::Target,
        FillReason::Trail,
    ] {
        let mut told = fills(&ran).into_iter();
        assert!(told.any(|fill| fill.reason == reason), "no {reason:?}");
    }
    assert_eq!(held, Decimal::ZERO);
    assert_eq!(cash, ran.replay.net);
    assert_eq!(charges, ran.replay.charges);
    assert_eq!(slippage, ran.replay.slippage);
}

#[test]
fn hiding_later_candles_changes_nothing_before_them() {
    let candles = wandering();
    let full = StrategyReplay::run(&setup(Product::Mis), &candles, &busy()).expect("run");
    // Whole days, since a day cut short ends early.
    for days in 1..8 {
        let ran =
            StrategyReplay::run(&setup(Product::Mis), &candles[..days * 75], &busy()).expect("run");
        assert!(!ran.orders.is_empty() || days < 2);
        assert_eq!(ran.orders[..], full.orders[..ran.orders.len()]);
    }
}

/// With market orders alone and no costs, the replay and the plain filler
/// must agree on every trade.
#[test]
fn market_orders_fill_as_in_the_plain_filler() {
    let candles = wandering();
    let rules = "    if crosses_above(fast, slow):\n        buy(units=3, id=\"L\")\n    if crosses_below(fast, slow):\n        close_position(\"L\", percent=67)\n    if close < slow - 10:\n        close_position()";
    let file = file(
        "overnight",
        "fast = ema(close, 5)\nslow = ema(close, 20)",
        rules,
    );
    let ran = StrategyReplay::run(&setup(Product::Cnc), &candles, &file).expect("run");

    let plain_candles: Vec<_> = candles
        .iter()
        .map(|candle| flinttrade_strategy::orders::Candle {
            open_time: candle.open_at,
            close_time: candle.end_at,
            open: candle.bar.open,
            high: candle.bar.high,
            low: candle.bar.low,
            close: candle.bar.close,
            volume: candle.bar.volume.unwrap_or_default(),
        })
        .collect();
    let mut runner = Runner::new(&file, share().id).expect("runner");
    let mut filler = PlainFiller::new(PlainRules::of(&file, Decimal::ONE, None));
    let mut news = Vec::new();
    let last = replay(
        &mut runner,
        &mut filler,
        &plain_candles,
        &mut |_, told, _| {
            news.extend_from_slice(told);
        },
    )
    .expect("plain");
    news.extend(last);

    let rows = |updates: &[flinttrade_strategy::orders::OrderUpdate]| {
        trades(updates)
            .into_iter()
            .map(|trade| {
                let of = |fill: Fill| (fill.time, fill.side, fill.price, fill.units);
                (of(trade.entry), of(trade.exit))
            })
            .collect::<Vec<_>>()
    };
    let (found, expected) = (rows(&ran.orders), rows(&news));
    assert!(expected.len() > 10, "{}", expected.len());
    assert_eq!(found, expected);
    assert!(
        fills(&ran)
            .iter()
            .any(|fill| fill.reason == FillReason::Close)
    );
}
