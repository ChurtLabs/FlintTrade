//! The runner and the plain filler, one behaviour at a time.

mod common;

use common::{OPEN, Ran, candle, candles, dec, flat, instrument, run, run_with, strategy};
use flinttrade_core::Decimal;
use flinttrade_strategy::code;
use flinttrade_strategy::file::{Side, StrategyFile};
use flinttrade_strategy::orders::{
    Account, Ask, Candle, ExitLevel, Fill, FillReason, Filler, OrderState, Quantity,
};
use flinttrade_strategy::plain::{
    NOTHING_TO_CLOSE, PART_LOT, PlainFiller, PlainRules, TOO_LARGE, trades,
};
use flinttrade_strategy::runner::{
    Decision, RestoreError, RunError, Runner, SavedRun, SkipReason, replay,
};

fn fills(ran: &Ran) -> Vec<(FillReason, Side, String)> {
    ran.updates
        .iter()
        .filter_map(|update| match &update.state {
            OrderState::Filled(Fill {
                reason,
                side,
                price,
                ..
            }) => Some((*reason, *side, price.normalize().to_string())),
            _ => None,
        })
        .collect()
}

fn filled(reason: FillReason, side: Side, price: &str) -> (FillReason, Side, String) {
    (reason, side, price.to_owned())
}

/// The value of `expr` at the close of each candle, seen through the size of
/// an order: `None` where it was missing.
fn values(
    before: &str,
    expr: &str,
    candles: &[flinttrade_strategy::orders::Candle],
) -> Vec<Option<String>> {
    let file = strategy(
        &format!("{before}\nexits(open_entries=1000)"),
        &format!("    cancel()\n    buy(units={expr}, limit=0.01)"),
    );
    run(&file, candles)
        .decisions
        .iter()
        .map(|decision| {
            decision
                .requests
                .iter()
                .find_map(|request| match &request.ask {
                    Ask::Enter {
                        quantity: Quantity::Units(units),
                        ..
                    } => Some(units.to_string()),
                    _ => None,
                })
        })
        .collect()
}

fn some(values: &[&str]) -> Vec<Option<String>> {
    values
        .iter()
        .map(|value| (!value.is_empty()).then(|| (*value).to_owned()))
        .collect()
}

#[test]
fn values_read_earlier_candles_and_miss_before_the_first() {
    let prices = flat(&["10", "11", "13", "12"]);
    let check = |before: &str, expr: &str, expected: &[&str]| {
        assert_eq!(values(before, expr, &prices), some(expected), "{expr}");
    };
    check("", "close", &["10", "11", "13", "12"]);
    check("", "close[1]", &["", "10", "11", "13"]);
    check("", "close[1][1]", &["", "", "10", "11"]);
    check("", "or_else(close[1], 7)", &["7", "10", "11", "13"]);
    check("back = setting(2)", "close[back]", &["", "", "10", "11"]);
    check("", "close[candle_number]", &["10", "10", "10", "10"]);
    check("", "sma(close, 2)", &["", "10.5", "12", "12.5"]);
    check("", "sma(close, 2)[1]", &["", "", "10.5", "12"]);
    check("", "sma(sma(close, 2), 2)", &["", "", "11.25", "12.25"]);
    check(
        "",
        "highest(high, 3) - lowest(low, 3) + 1",
        &["", "", "4", "3"],
    );
    check("", "total(close, 2)", &["", "21", "24", "25"]);
    check(
        "",
        "candles_since_highest(close, 3) + 1",
        &["", "", "1", "2"],
    );
    check(
        "",
        "candles_since_lowest(close, 2) + 1",
        &["", "2", "2", "1"],
    );
    check("", "total_today(close)", &["10", "21", "34", "46"]);
    check("", "total_so_far(close)", &["10", "21", "34", "46"]);
    check("", "mean_deviation(close, 2)", &["", "0.5", "1", "0.5"]);
    check("", "percentile(close, 2, 50)", &["", "10.5", "12", "12.5"]);
    check("", "percentile(close, 3, 25)", &["", "", "10.5", "11.5"]);
    check("", "percentile(close, 3, 100)", &["", "", "13", "13"]);
    check("", "percent_rank(close, 2)", &["", "", "100", "50"]);
    check("", "alma(close, 1)", &["10", "11", "13", "12"]);
    check("", "alma(close, 2, 0.5)", &["", "10.5", "12", "12.5"]);
    check("", "10 + change(close)", &["", "11", "12", "9"]);
    check("", "candles_since(close > 12) + 1", &["", "", "1", "2"]);
    check("", "value_when(close > 10, close)", &["", "11", "13", "12"]);
    check("", "close / 0", &["", "", "", ""]);
    check("", "-7 % 3", &["2", "2", "2", "2"]);
    check("", "candle_number + 1", &["1", "2", "3", "4"]);
    check("x = close * 2", "x[1] + 1", &["", "21", "23", "27"]);
    check(
        "",
        "2 if crosses_above(close, 12) else 3 if crosses_below(close, 12.5) else 1",
        &["1", "1", "2", "3"],
    );
}

#[test]
fn a_swing_is_read_only_once_the_candles_after_it_have_finished() {
    let prices = flat(&["10", "12", "11", "13", "9", "10", "8"]);
    let check = |expr: &str, expected: &[&str]| {
        assert_eq!(values("", expr, &prices), some(expected), "{expr}");
    };
    // The 12 is a high, known when the 11 after it has closed.
    check("swing_high(1, 1)", &["", "", "12", "12", "13", "13", "10"]);
    check("swing_low(1, 1)", &["", "", "", "11", "11", "9", "9"]);
    // Three candles before the 13 are lower; only one is before the 12.
    check("swing_high(3, 2)", &["", "", "", "", "", "13", "13"]);
    check("swing_high(1, 1)[1]", &["", "", "", "12", "12", "13", "13"]);
}

#[test]
fn the_account_s_money_and_closed_trades_can_be_read() {
    let file = strategy(
        "exits(open_entries=1)",
        "    if closed_trades < 1:\n        if position == 0:\n            buy(units=equity / 100)\n        else:\n            close_position()",
    );
    let rules = PlainRules::of(&file, Decimal::ONE, Some(dec("1000")));
    let ran = run_with(&file, rules, &flat(&["10", "11", "13", "12", "12", "12"]));
    // One trade of 1000 / 100 units, and none after it closed.
    assert_eq!(
        fills(&ran),
        [
            filled(FillReason::Entry, Side::Buy, "11"),
            filled(FillReason::Close, Side::Sell, "13"),
        ]
    );
    // Without money of its own, a size made from it is no size.
    let rules = PlainRules::of(&file, Decimal::ONE, None);
    let ran = run_with(&file, rules, &flat(&["10", "11"]));
    assert_eq!(ran.decisions[0].skipped[0].reason, SkipReason::NoSize);
}

#[test]
fn how_past_trades_went_can_be_read() {
    let words = "    if position == 0:
        buy(units=2 if candle_number > 3 else 1)
    else:
        close_position(units=1)
    sell(units=1 + won_trades, limit=900, id=\"w\")
    sell(units=1 + lost_trades, limit=900, id=\"l\")
    sell(units=100 + closed_profit, limit=900, id=\"p\")
    sell(units=100 + or_else(last_profit, 50), limit=900, id=\"r\")
    sell(units=1 + open_trades, limit=900, id=\"o\")
    sell(units=1 + or_else(candles_since_exit, 50), limit=900, id=\"s\")";
    let file = strategy("exits(open_entries=1)", words);
    let asked = |id: &str| -> Vec<String> {
        // Bought at 11, sold at 14; in and out at 14; bought 2 at 15, sold
        // one at 12 and one at 15.
        let ran = run(
            &file,
            &flat(&["10", "11", "14", "14", "14", "15", "12", "15", "15"]),
        );
        let units = ran.decisions.iter().filter_map(|decision| {
            decision
                .requests
                .iter()
                .find_map(|request| match &request.ask {
                    Ask::Enter {
                        id: named,
                        quantity: Quantity::Units(units),
                        ..
                    } if named == id => Some(units.normalize().to_string()),
                    _ => None,
                })
        });
        units.collect()
    };
    assert_eq!(asked("w"), ["1", "1", "2", "2", "2", "2", "2", "2", "2"]);
    assert_eq!(asked("l"), ["1", "1", "1", "1", "1", "1", "2", "2", "2"]);
    let profit = [
        "100", "100", "103", "103", "103", "103", "100", "100", "100",
    ];
    assert_eq!(asked("p"), profit);
    let last = ["150", "150", "103", "103", "100", "100", "97", "100", "100"];
    assert_eq!(asked("r"), last);
    assert_eq!(asked("o"), ["1", "2", "1", "2", "1", "2", "2", "1", "2"]);
    assert_eq!(asked("s"), ["51", "51", "1", "2", "1", "2", "1", "1", "2"]);
}

#[test]
fn numbers_that_differ_only_by_rounding_are_equal() {
    let prices = flat(&["10"]);
    for (expr, expected) in [
        ("0.1 + 0.2 == 0.3", "2"),
        ("0.1 + 0.2 > 0.3", "1"),
        ("0.3 >= 0.1 + 0.2", "2"),
        ("0.3 != 0.1 + 0.2", "1"),
        ("0.3 < 0.300001", "2"),
    ] {
        let expr = format!("2 if {expr} else 1");
        assert_eq!(values("", &expr, &prices), some(&[expected]), "{expr}");
    }
}

#[test]
fn a_missing_value_answers_no() {
    let prices = flat(&["10", "11"]);
    for (expr, expected) in [
        ("close[1] > 0", ["1", "2"]),
        ("close[1] != 0", ["1", "2"]),
        ("not close[1] > 0", ["2", "1"]),
        ("is_missing(close[1])", ["2", "1"]),
    ] {
        let expr = format!("2 if {expr} else 1");
        assert_eq!(values("", &expr, &prices), some(&expected), "{expr}");
    }
}

#[test]
fn a_calculation_inside_an_if_sees_every_candle() {
    let closes = ["10", "11", "13", "12", "15", "14", "16"];
    let file = strategy(
        "always = ema(close, 3)",
        "    if close == 16:\n        buy(units=ema(close, 3))\n        sell(units=always)",
    );
    let ran = run(&file, &flat(&closes));
    let units: Vec<_> = ran.decisions[6]
        .requests
        .iter()
        .map(|request| match &request.ask {
            Ask::Enter { quantity, .. } => *quantity,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(units[0], units[1]);
}

#[test]
fn rules_remember_repeat_and_leave() {
    let file = strategy(
        "ups = remember(0)",
        "    for i in range(0, 10):\n        if i == 3:\n            break\n        if close[i] > close[i + 1]:\n            ups = ups + 1\n    if ups > 0:\n        buy(units=ups, limit=1)",
    );
    let ran = run(&file, &flat(&["10", "11", "12", "11"]));
    let units: Vec<_> = ran.decisions.iter().map(|d| d.requests.len()).collect();
    // Rises seen in the last three moves: 0, 1, 2 and 2, added up.
    assert_eq!(units, [0, 1, 1, 1]);
    let Ask::Enter { quantity, .. } = &ran.decisions[3].requests[0].ask else {
        panic!()
    };
    assert_eq!(*quantity, Quantity::Units(dec("5")));
}

#[test]
fn a_value_is_remembered_though_no_rule_looks_back() {
    let file = strategy(
        "first = remember(None)",
        "    if candle_number == 0:\n        first = close\n    if close > first:\n        buy(units=1, limit=1)",
    );
    let ran = run(&file, &flat(&["10", "9", "11", "10", "12"]));
    let orders: Vec<_> = ran.decisions.iter().map(|d| d.requests.len()).collect();
    assert_eq!(orders, [0, 0, 1, 0, 1]);
}

#[test]
fn a_stop_and_target_work_from_the_entry_candle() {
    let file = strategy(
        "",
        "    if candle_number == 0:\n        buy(units=2, stop=5, target_percent=10)",
    );
    // Both levels are inside the second candle: the stop is taken first.
    let both = candles(&[["100"; 4], ["100", "111", "94", "105"]]);
    let ran = run(&file, &both);
    assert_eq!(
        fills(&ran),
        [
            filled(FillReason::Entry, Side::Buy, "100"),
            filled(FillReason::Stop, Side::Sell, "95")
        ]
    );
    let gap = candles(&[["100"; 4], ["100"; 4], ["90", "92", "89", "91"]]);
    assert_eq!(
        fills(&run(&file, &gap))[1],
        filled(FillReason::Stop, Side::Sell, "90"),
        "a gap fills at the open"
    );
    let target = candles(&[["100"; 4], ["100", "111", "99", "105"]]);
    assert_eq!(
        fills(&run(&file, &target))[1],
        filled(FillReason::Target, Side::Sell, "110")
    );
}

#[test]
fn a_trailing_stop_follows_the_best_price() {
    let rules = "    if candle_number == 0:\n        sell(units=1, trail=3, trail_after=5)";
    let file = strategy("", rules);
    let prices = candles(&[
        ["100"; 4],
        ["100", "104", "97", "98"],
        ["98", "98", "92", "93"],
        ["93", "96", "93", "96"],
    ]);
    assert_eq!(
        fills(&run(&file, &prices)),
        [
            filled(FillReason::Entry, Side::Sell, "100"),
            filled(FillReason::Trail, Side::Buy, "95")
        ]
    );
}

#[test]
fn limits_triggers_and_replacements() {
    let file = strategy(
        "",
        "    if candle_number == 0:\n        buy(units=1, trigger=105, limit=106)\n    if candle_number == 1:\n        buy(units=1, limit=98)",
    );
    let prices = candles(&[
        ["100"; 4],
        ["100", "104", "100", "104"],
        ["104", "110", "97", "99"],
    ]);
    let ran = run(&file, &prices);
    let states: Vec<_> = ran.updates.iter().map(|u| (u.number, &u.state)).collect();
    assert!(matches!(states[0], (1, OrderState::Waiting)));
    assert!(matches!(states[1], (1, OrderState::Cancelled)));
    assert!(matches!(states[2], (2, OrderState::Waiting)));
    assert_eq!(fills(&ran), [filled(FillReason::Entry, Side::Buy, "98")]);

    let stop_limit = strategy(
        "",
        "    if candle_number == 0:\n        buy(units=1, trigger=105, limit=106)",
    );
    let jump = candles(&[
        ["100"; 4],
        ["108", "109", "107", "108"],
        ["108", "108", "104", "105"],
    ]);
    assert_eq!(
        fills(&run(&stop_limit, &jump)),
        [filled(FillReason::Entry, Side::Buy, "106")],
        "past its limit it waits for the price to come back"
    );
}

#[test]
fn an_opposite_entry_reverses_and_extra_entries_are_refused() {
    let file = strategy(
        "",
        "    if candle_number < 2:\n        buy(units=1, id=\"A\")\n        buy(units=1, id=\"B\")\n    if candle_number == 2:\n        sell(units=3)",
    );
    let ran = run(&file, &flat(&["100", "101", "102", "103"]));
    assert_eq!(
        fills(&ran),
        [
            filled(FillReason::Entry, Side::Buy, "101"),
            filled(FillReason::Reverse, Side::Sell, "103"),
            filled(FillReason::Entry, Side::Sell, "103"),
        ]
    );
    assert!(ran.updates.iter().any(|update| matches!(
        &update.state,
        OrderState::Refused { code } if code == "too_many_entries"
    )));
    assert_eq!(ran.decisions[1].skipped[0].reason, SkipReason::TooManyOpen);
}

#[test]
fn same_close_fills_on_the_candle_that_asked() {
    let file = strategy(
        "test(fill=\"same_close\")",
        "    if close == 101:\n        buy(units=1)\n    if close == 103:\n        close_position()",
    );
    let ran = run(&file, &flat(&["100", "101", "102", "103", "104"]));
    let trades = trades(&ran.updates);
    assert_eq!(trades[0].entry.price, dec("101"));
    assert_eq!(trades[0].exit.price, dec("103"));
}

#[test]
fn square_off_and_entry_limits_hold_whatever_the_rules_ask() {
    // Candles close at 09:30, 09:45, 10:00, 10:15 and 10:30.
    let prices = flat(&["100", "101", "102", "103", "104"]);
    let file = strategy(
        "exits(square_off=\"10:15\", last_entry=\"09:45\", open_entries=5)",
        "    buy(units=1)",
    );
    let ran = run(&file, &prices);
    let reasons: Vec<Vec<SkipReason>> = ran
        .decisions
        .iter()
        .map(|d| d.skipped.iter().map(|s| s.reason).collect())
        .collect();
    let late = vec![SkipReason::TooLate];
    assert_eq!(reasons, [vec![], vec![], late.clone(), late.clone(), late]);
    assert_eq!(
        fills(&ran),
        [
            filled(FillReason::Entry, Side::Buy, "101"),
            filled(FillReason::Entry, Side::Buy, "102"),
            filled(FillReason::Close, Side::Sell, "104"),
            filled(FillReason::Close, Side::Sell, "104"),
        ]
    );

    let file = strategy(
        "exits(entries_per_day=2, open_entries=9)",
        "    buy(units=1)",
    );
    let ran = run(&file, &prices);
    assert_eq!(fills(&ran).len(), 2);
    assert_eq!(ran.decisions[2].skipped[0].reason, SkipReason::TooManyToday);
    let mut two_days = prices.clone();
    two_days.push(candle(OPEN + 86_400_000, ["105"; 4], "1"));
    two_days.push(candle(OPEN + 87_300_000, ["106"; 4], "1"));
    assert_eq!(
        fills(&run(&file, &two_days)).len(),
        3,
        "a new day starts again"
    );
}

/// Runs with Rs 1,000 to start with.
fn run_with_money(file: &StrategyFile, prices: &[Candle]) -> Ran {
    let rules = PlainRules::of(file, dec("1"), Some(dec("1000")));
    run_with(file, rules, prices)
}

/// How many entries each candle turned away, and that it was for `reason`.
fn turned_away(ran: &Ran, reason: SkipReason) -> Vec<usize> {
    let count = |decision: &Decision| {
        assert!(decision.skipped.iter().all(|s| s.reason == reason));
        decision.skipped.len()
    };
    ran.decisions.iter().map(count).collect()
}

#[test]
fn a_days_loss_closes_everything_until_the_next_day() {
    // Bought at 100 on the second candle; Rs 50 are gone from the day's best
    // at the fifth.
    let mut prices = flat(&["100", "100", "104", "101", "99", "98", "97"]);
    prices.push(candle(OPEN + 86_400_000, ["90"; 4], "1"));
    prices.push(candle(OPEN + 87_300_000, ["91"; 4], "1"));
    let rules = "    if position == 0:\n        buy(units=10)";
    for limit in ["day_loss=50", "day_loss_percent=half"] {
        let before = format!("half = setting(4.8)\nexits({limit})");
        let ran = run_with_money(&strategy(&before, rules), &prices);
        assert_eq!(
            fills(&ran),
            [
                filled(FillReason::Entry, Side::Buy, "100"),
                filled(FillReason::Close, Side::Sell, "98"),
                filled(FillReason::Entry, Side::Buy, "91"),
            ],
            "{limit}"
        );
        let away = turned_away(&ran, SkipReason::LostTooMuch);
        assert_eq!(away, [0, 0, 0, 0, 0, 1, 1, 0, 0], "{limit}");
    }
}

#[test]
fn a_loss_overnight_counts_for_the_new_day() {
    let mut prices = flat(&["100", "100", "100"]);
    prices.push(candle(OPEN + 86_400_000, ["94"; 4], "1"));
    prices.push(candle(OPEN + 87_300_000, ["95"; 4], "1"));
    let file = strategy(
        "exits(day_loss=60)",
        "    if position == 0:\n        buy(units=10)",
    );
    let ran = run_with_money(&file, &prices);
    assert_eq!(fills(&ran)[1], filled(FillReason::Close, Side::Sell, "95"));
}

#[test]
fn a_fall_from_the_best_ends_a_strategy_for_good() {
    let mut prices = flat(&["100", "100", "110", "100", "99"]);
    prices.push(candle(OPEN + 86_400_000, ["100"; 4], "1"));
    prices.push(candle(OPEN + 87_300_000, ["100"; 4], "1"));
    let rules =
        "    if position == 0:\n        buy(units=10)\n    sell(units=1, trigger=50, id=\"S\")";
    let ran = run_with_money(&strategy("exits(drawdown_percent=9)", rules), &prices);
    assert_eq!(
        fills(&ran),
        [
            filled(FillReason::Entry, Side::Buy, "100"),
            filled(FillReason::Close, Side::Sell, "99"),
        ]
    );
    let asked = ran.decisions[3].requests.iter().map(|r| &r.ask);
    assert!(
        asked
            .into_iter()
            .any(|ask| *ask == Ask::Cancel { id: None })
    );
    assert_eq!(ran.decisions[6].skipped[0].reason, SkipReason::LostTooMuch);

    // A run set aside keeps the best it saw.
    let file = strategy("exits(drawdown=100)", rules);
    let mut runner = Runner::new(&file, instrument()).unwrap();
    let account = |equity| Account {
        position: None,
        waiting: Vec::new(),
        equity: Some(dec(equity)),
        lot_size: dec("1"),
        legs: Vec::new(),
    };
    runner.on_candle(&prices[0], &account("1000"), &[]).unwrap();
    let saved = serde_json::to_string(&runner.save()).unwrap();
    let saved: SavedRun = serde_json::from_str(&saved).unwrap();
    let mut runner = Runner::restore(&saved, instrument(), &prices[..1]).unwrap();
    let asked = runner.on_candle(&prices[1], &account("900"), &[]).unwrap();
    assert_eq!(asked.skipped.len(), 2);
}

#[test]
fn losing_days_in_a_row_end_the_strategy() {
    const DAY: i64 = 86_400_000;
    // Each day buys at its first price and ends at its last.
    let days = [
        ("100", "99"),
        ("99", "98"),
        ("98", "99"),
        ("99", "98"),
        ("98", "97"),
        ("97", "96"),
        ("96", "95"),
    ];
    let prices: Vec<_> = (0..)
        .zip(days)
        .flat_map(|(day, (first, last))| {
            [first, first, last]
                .into_iter()
                .zip(0..)
                .map(move |(price, turn)| {
                    candle(OPEN + day * DAY + turn * 900_000, [price; 4], "1")
                })
        })
        .collect();
    let file = strategy(
        "most = setting(3)\nexits(losing_days=most)",
        "    if position == 0:\n        buy(units=1)",
    );
    let ran = run_with_money(&file, &prices);
    // Days four, five and six lost; the seventh closes at its first price.
    let last = fills(&ran).pop().unwrap();
    assert_eq!(last, filled(FillReason::Close, Side::Sell, "96"));
    assert_eq!(turned_away(&ran, SkipReason::LostTooMuch)[20], 1);
}

#[test]
fn a_loss_limit_that_cannot_be_checked_lets_nothing_in() {
    let prices = flat(&["100", "101"]);
    for (limit, reason) in [
        ("day_loss=50", SkipReason::NoEquity),
        ("drawdown_percent=5", SkipReason::NoEquity),
        ("losing_days=2", SkipReason::NoEquity),
        ("orders_per_day=None", SkipReason::TooManyToday),
    ] {
        let file = strategy(&format!("exits({limit})"), "    buy(units=1)");
        let ran = run(&file, &prices);
        assert_eq!(turned_away(&ran, reason), [1, 1], "{limit}");
    }
    for limit in ["day_loss=None", "losing_days=None"] {
        let file = strategy(&format!("exits({limit})"), "    buy(units=1)");
        let ran = run_with_money(&file, &prices);
        assert_eq!(turned_away(&ran, SkipReason::LostTooMuch), [1, 1]);
    }
}

#[test]
fn a_days_filled_orders_close_everything_until_the_next_day() {
    // An entry the other way is one order, though it also closes.
    let mut prices = flat(&["100", "101", "102", "103", "104", "105"]);
    prices.push(candle(OPEN + 86_400_000, ["106"; 4], "1"));
    prices.push(candle(OPEN + 87_300_000, ["107"; 4], "1"));
    let file = strategy(
        "most = setting(3)\nexits(orders_per_day=most)",
        "    if position > 0:\n        sell(units=1)\n    else:\n        buy(units=1)",
    );
    let ran = run(&file, &prices);
    assert_eq!(
        fills(&ran),
        [
            filled(FillReason::Entry, Side::Buy, "101"),
            filled(FillReason::Reverse, Side::Sell, "102"),
            filled(FillReason::Entry, Side::Sell, "102"),
            filled(FillReason::Reverse, Side::Buy, "103"),
            filled(FillReason::Entry, Side::Buy, "103"),
            filled(FillReason::Close, Side::Sell, "104"),
            filled(FillReason::Entry, Side::Buy, "107"),
        ]
    );
    assert_eq!(
        turned_away(&ran, SkipReason::TooManyToday),
        [0, 0, 0, 1, 1, 1, 0, 0]
    );
}

#[test]
fn an_entry_without_its_stop_or_size_is_never_asked_for() {
    let prices = flat(&["100", "101"]);
    for (rule, reason) in [
        ("buy(units=1, stop=atr(14))", SkipReason::NoPrice),
        ("buy(units=1, stop=0)", SkipReason::NoPrice),
        ("buy(units=1, limit=close[1])", SkipReason::NoPrice),
        ("buy(units=0)", SkipReason::NoSize),
        ("buy(units=-1)", SkipReason::NoSize),
        ("buy(units=None)", SkipReason::NoSize),
        ("buy(units=1e40)", SkipReason::NoSize),
        ("buy(money=99)", SkipReason::NoSize),
        ("buy(equity_percent=10)", SkipReason::NoEquity),
    ] {
        let ran = run(&strategy("", &format!("    {rule}")), &prices);
        assert!(ran.decisions[0].requests.is_empty(), "{rule}");
        assert_eq!(ran.decisions[0].skipped[0].reason, reason, "{rule}");
    }
}

#[test]
fn money_buys_whole_lots() {
    let rules = |file: &StrategyFile| PlainRules::of(file, dec("75"), Some(dec("100000")));
    let bought = |size: &str| {
        let file = strategy(
            "",
            &format!("    if candle_number == 0:\n        buy({size})"),
        );
        let ran = run_with(&file, rules(&file), &flat(&["100", "101"]));
        let units = ran.updates.iter().find_map(|update| match &update.state {
            OrderState::Filled(fill) => Some(fill.units.normalize().to_string()),
            OrderState::Refused { code } => Some(code.clone()),
            _ => None,
        });
        units.unwrap()
    };
    assert_eq!(bought("lots=2"), "150");
    assert_eq!(bought("money=20000"), "150");
    assert_eq!(bought("equity_percent=50"), "450");
    assert_eq!(bought("units=100"), PART_LOT);
    assert_eq!(bought("lots=1e15"), TOO_LARGE);
}

/// Every fill's reason, price and units.
fn parts(ran: &Ran) -> Vec<(FillReason, String, String)> {
    let show = |number: Decimal| number.normalize().to_string();
    ran.updates
        .iter()
        .filter_map(|update| match &update.state {
            OrderState::Filled(fill) => Some((fill.reason, show(fill.price), show(fill.units))),
            _ => None,
        })
        .collect()
}

fn part(reason: FillReason, price: &str, units: &str) -> (FillReason, String, String) {
    (reason, price.to_owned(), units.to_owned())
}

#[test]
fn an_entry_can_have_several_exits_for_parts_of_it() {
    use FillReason::{Entry, Stop, Target};
    let file = strategy(
        "",
        "    if candle_number == 0:
        buy(units=10, id=\"L\")
    protect(target=10, stop=20, id=\"L\", percent=50, name=\"T1\")
    protect(target=20, stop=20, id=\"L\", units=3, name=\"T2\")
    protect(target=30, stop=5, id=\"L\", name=\"rest\")",
    );
    // The first exit is set again on every candle but works once.
    let ran = run(
        &file,
        &flat(&["100", "100", "112", "114", "121", "94", "94"]),
    );
    assert_eq!(
        parts(&ran),
        [
            part(Entry, "100", "10"),
            part(Target, "112", "5"),
            part(Target, "121", "3"),
            part(Stop, "94", "2"),
        ]
    );
    let pairs = trades(&ran.updates);
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs[1].entry.units, dec("3"));
    assert_eq!(pairs[1].entry.entry, pairs[1].exit.entry);
}

#[test]
fn a_part_is_whole_lots_and_never_more_than_is_open() {
    use FillReason::{Close, Entry};
    let file = strategy(
        "",
        "    if candle_number == 0:
        buy(lots=3, id=\"L\")
    if candle_number == 1:
        close_position(\"L\", percent=50)
    if candle_number == 2:
        close_position(\"L\", lots=5)",
    );
    let rules = PlainRules::of(&file, dec("75"), None);
    let ran = run_with(&file, rules, &flat(&["100", "101", "102", "103"]));
    assert_eq!(
        parts(&ran),
        [
            part(Entry, "101", "225"),
            part(Close, "102", "75"),
            part(Close, "103", "150"),
        ]
    );
}

#[test]
fn a_total_closes_the_oldest_entries_first() {
    use FillReason::{Close, Entry};
    let file = strategy(
        "exits(open_entries=5)\n",
        "    if candle_number < 3:
        buy(units=10, id=\"L\")
    if candle_number == 3:
        close_position(total_units=15)
    if candle_number == 4:
        close_position(total_units=99)",
    );
    let ran = run(&file, &flat(&["100", "101", "102", "103", "104", "105"]));
    assert_eq!(
        parts(&ran),
        [
            part(Entry, "101", "10"),
            part(Entry, "102", "10"),
            part(Entry, "103", "10"),
            part(Close, "104", "10"),
            part(Close, "104", "5"),
            part(Close, "105", "5"),
            part(Close, "105", "10"),
        ]
    );
}

#[test]
fn a_filled_entry_cancels_the_others_of_its_group() {
    let rules = |group: &str| {
        format!(
            "    if candle_number == 0:
        buy(units=1, trigger=105, id=\"up\"{group})
        sell(units=1, trigger=95, id=\"down\"{group})"
        )
    };
    let count = |group: &str| {
        let ran = run(
            &strategy("", &rules(group)),
            &flat(&["100", "106", "94", "94"]),
        );
        fills(&ran).len()
    };
    assert_eq!(count(""), 3);
    assert_eq!(count(", group=\"breakout\""), 1);
}

#[test]
fn equity_counts_what_an_open_position_has_made() {
    let file = strategy(
        "exits(open_entries=2)",
        "    if candle_number == 0:
        buy(units=100, id=\"first\")
    if candle_number == 2:
        buy(equity_percent=100, id=\"second\")",
    );
    let rules = PlainRules::of(&file, Decimal::ONE, Some(dec("10000")));
    let ran = run_with(&file, rules, &flat(&["100", "100", "200", "200"]));
    // 100 units bought at 100 are worth 20,000 at 200: enough for 100 more.
    let units = ran.updates.iter().filter_map(|update| match &update.state {
        OrderState::Filled(fill) => Some(fill.units.normalize().to_string()),
        _ => None,
    });
    assert_eq!(units.collect::<Vec<_>>(), ["100", "100"]);
}

#[test]
fn prices_are_clean_decimals() {
    let file = strategy("", "    buy(units=1, limit=101.1 + 0.2, stop=0.1 + 0.2)");
    let ran = run(&file, &flat(&["100"]));
    let Ask::Enter { limit, exits, .. } = &ran.decisions[0].requests[0].ask else {
        panic!()
    };
    assert_eq!(limit.unwrap().to_string(), "101.3");
    assert_eq!(exits.stop, Some(ExitLevel::Points(dec("0.3"))));
}

#[test]
fn candles_in_trade_starts_at_the_entry_candle() {
    let file = strategy(
        "",
        "    if candle_number == 0:\n        buy(units=1)\n    if candles_in_trade == 2:\n        close_position()",
    );
    let ran = run(&file, &flat(&["100", "101", "102", "103", "104"]));
    // In at 101, two candles later the 103 candle, out at the next open.
    assert_eq!(trades(&ran.updates)[0].exit.price, dec("104"));
}

#[test]
fn a_close_with_nothing_left_is_refused_quietly() {
    let mut filler = PlainFiller::new(PlainRules::of(
        &strategy("", "    pass"),
        Decimal::ONE,
        None,
    ));
    let file = strategy(
        "",
        "    if position > 0:\n        close_position()\n        close_position()\n    else:\n        buy(units=1)",
    );
    let mut runner = Runner::new(&file, instrument()).unwrap();
    let mut codes = Vec::new();
    replay(
        &mut runner,
        &mut filler,
        &flat(&["100", "101", "102"]),
        &mut |_, news, _| {
            codes.extend(news.iter().filter_map(|update| match &update.state {
                OrderState::Refused { code } => Some(code.clone()),
                _ => None,
            }));
        },
    )
    .unwrap();
    assert_eq!(codes, [NOTHING_TO_CLOSE]);
}

#[test]
fn endless_rules_are_stopped() {
    let stopped = |rules: &str| {
        let file = strategy("x = remember(0)", rules);
        let mut runner = Runner::new(&file, instrument()).unwrap();
        let filler = PlainFiller::new(PlainRules::of(&file, Decimal::ONE, None));
        runner
            .on_candle(&flat(&["100"])[0], &filler.account(), &[])
            .unwrap_err()
    };
    let endless = "    for i in range(0, 1e300):\n        x = x + 1";
    assert_eq!(stopped(endless), RunError::TooMuchWork);
    let still = "    for i in range(1e299, 1e300):\n        pass";
    assert_eq!(stopped(still), RunError::TooMuchWork);
    let nested = "    for i in range(0, 1e4):\n        for j in range(0, 1e4):\n            x = 1";
    assert_eq!(stopped(nested), RunError::TooMuchWork);
    let orders = "    for i in range(0, 1000):\n        buy(units=1)";
    assert_eq!(stopped(orders), RunError::TooManyOrders);
}

#[test]
fn bad_candles_stop_the_run() {
    let file = strategy("", "    pass");
    let good = flat(&["100", "101"]);
    let mut runner = Runner::new(&file, instrument()).unwrap();
    runner.warm_up(&good[1]).unwrap();
    assert_eq!(runner.warm_up(&good[1]), Err(RunError::OutOfOrder));
    assert_eq!(runner.warm_up(&good[0]), Err(RunError::OutOfOrder));
    let mut runner = Runner::new(&file, instrument()).unwrap();
    let wrong = candle(OPEN, ["100", "99", "98", "99"], "1");
    assert_eq!(runner.warm_up(&wrong), Err(RunError::BadCandle));
}

#[test]
fn a_saved_run_carries_on_as_if_never_stopped() {
    let file = strategy(
        "slow = ema(close, 5)\nhighs = remember(None)\ncount = remember(0)\nlast = list(\"number\")\nexits(entries_per_day=3)",
        "    last.add(close)\n    if list_size(last) > 4:\n        last.remove(0)\n    highs = max(or_else(highs, high), high)\n    count = or_else(count[2], 0) + 1\n    if close > slow and position == 0:\n        buy(units=count + list_highest(last), stop=2, id=\"L\")\n    if candles_in_trade >= 3 or highs[1] > highs:\n        close_position(\"L\")",
    );
    let prices: Vec<String> = (0..60_i32)
        .map(|n| (100 + (n * 7) % 11 - (n * 3) % 5).to_string())
        .collect();
    let prices = flat(&prices.iter().map(String::as_str).collect::<Vec<_>>());
    let rules = PlainRules::of(&file, Decimal::ONE, None);
    let whole = run(&file, &prices);
    assert!(fills(&whole).len() > 4);
    for split in [0, 1, 2, 7, 30, 59] {
        let mut runner = Runner::new(&file, instrument()).unwrap();
        let mut filler = PlainFiller::new(rules);
        let mut decisions = Vec::new();
        let mut news = Vec::new();
        for (index, candle) in prices.iter().enumerate() {
            if index == split {
                let json = serde_json::to_string(&runner.save()).unwrap();
                let saved: SavedRun = serde_json::from_str(&json).unwrap();
                runner = Runner::restore(&saved, instrument(), &prices[..split]).unwrap();
                if split > 0 {
                    let short = Runner::restore(&saved, instrument(), &prices[1..split]);
                    assert_eq!(
                        short.unwrap_err(),
                        RestoreError::Run(RunError::OtherCandles)
                    );
                }
            }
            news.extend(filler.candle(candle));
            let account: Account = filler.account();
            let decision = runner.on_candle(candle, &account, &news).unwrap();
            news = filler.submit(candle, &decision.requests);
            decisions.push(decision);
        }
        assert_eq!(decisions, whole.decisions, "saved after {split} candles");
    }
}

#[test]
fn the_hour_and_minute_are_numbers() {
    let prices = flat(&["10", "11", "13", "12"]);
    let expected = some(&["555", "570", "585", "600"]);
    assert_eq!(values("", "hour * 60 + minute", &prices), expected);
}

#[test]
fn closing_an_entry_that_was_not_converted_is_not_a_second_problem() {
    let rules =
        |line: &str| format!("    {line}\n    if close > 1:\n        close_position(\"a\")");
    let line = "not_converted(\"strategy.entry('a', way)\", reason=\"no side\")";
    let file = strategy("", &rules(line));
    assert_eq!(file.check(), Ok(()));
    let text = code::write(&file).replace(line, "buy(units=1, id=\"b\")");
    let problems = code::read(&text).unwrap_err();
    assert_eq!(problems[0].message, "no entry is called \"a\"");
}

#[test]
fn a_strategy_with_a_line_not_converted_can_be_saved_but_not_run() {
    let file = strategy(
        "",
        "    if close > 1:\n        buy(units=1)\n        not_converted(\"strategy.exit(qty=1)\", reason=\"part of an entry\")",
    );
    let json = file.to_json().unwrap();
    assert_eq!(StrategyFile::from_json(&json).as_ref(), Ok(&file));
    assert_eq!(code::read(&code::write(&file)), Ok(file.clone()));
    let problems = Runner::new(&file, instrument()).unwrap_err();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].place, "/rules/0/action/if/do/1/action");
    assert_eq!(
        problems[0].message,
        "this line was not converted: strategy.exit(qty=1) (part of an entry)"
    );
}

#[test]
fn a_close_leaves_alone_an_entry_asked_for_with_it() {
    let file = strategy(
        "",
        "    if candle_number == 0:\n        buy(units=1, id=\"Up\")\n    elif candle_number == 1:\n        sell(units=2, id=\"Down\")\n        close_position()",
    );
    let ran = run(&file, &flat(&["100", "101", "102", "103"]));
    let trades = trades(&ran.updates);
    // The turn closed the first entry, so nothing was left to close.
    assert_eq!(trades.len(), 1);
    assert_eq!(trades[0].entry.side, Side::Buy);
    assert!(ran.updates.iter().any(|update| matches!(
        &update.state,
        OrderState::Refused { code } if code == NOTHING_TO_CLOSE
    )));
}

/// A value the rules worked out on the last candle.
fn at_last(before: &str, rules: &str, name: &str, prices: &[Candle]) -> Option<Decimal> {
    let file = strategy(
        &format!("{before}\nexits(open_entries=1000)"),
        &format!("{rules}\n    cancel()\n    buy(units=1000 + {name}, limit=0.01)"),
    );
    let ran = run(&file, prices);
    let asked = ran.decisions.last()?.requests.iter();
    asked.into_iter().find_map(|request| match &request.ask {
        Ask::Enter {
            quantity: Quantity::Units(units),
            ..
        } => Some(units - Decimal::ONE_THOUSAND),
        _ => None,
    })
}

#[test]
fn a_list_keeps_what_the_rules_put_in_it() {
    let rules = "    levels.add(close)
    if list_size(levels) > 3:
        levels.remove(0)
    oldest = list_item(levels, 0)";
    let prices = flat(&["100", "104", "102", "106"]);
    for (value, expected) in [
        ("oldest", Some("104")),
        ("oldest[1]", Some("100")),
        ("list_item(levels, -1)", Some("106")),
        ("list_item(levels, 3)", None),
        ("list_find(levels, 102)", Some("1")),
        ("list_find(levels, 100)", None),
        ("list_lowest(levels)", Some("102")),
        ("list_highest(levels)", Some("106")),
        ("list_total(levels)", Some("312")),
        ("list_average(levels)", Some("104")),
        ("list_percentile(levels, 50)", Some("104")),
        ("list_percentile(levels, 75)", Some("105")),
        ("round(1000 * list_deviation(levels))", Some("1633")),
    ] {
        let found = at_last("levels = list(\"number\")", rules, value, &prices);
        assert_eq!(found, expected.map(dec), "{value}");
    }
}

#[test]
fn each_change_to_a_list_does_what_it_says() {
    for (change, expected) in [
        ("a.insert(0, 9)", "9 3 1 2"),
        ("a.insert(-1, 9)", "3 1 9 2"),
        ("a.insert(3, 9)", "3 1 2 9"),
        ("a.insert(4, 9)", "3 1 2"),
        ("a.replace(1, 9)", "3 9 2"),
        ("a.replace(3, 9)", "3 1 2"),
        ("a.remove(-1)", "3 1"),
        ("a.remove(7)", "3 1 2"),
        ("a.remove(None)", "3 1 2"),
        ("a.clear()", ""),
        ("a.fill(2, 7)", "7 7"),
        ("a.fill(-1, 7)", ""),
        ("a.sort()", "1 2 3"),
        ("a.sort(down=True)", "3 2 1"),
        ("a.reverse()", "2 1 3"),
        ("a.copy(a, 1)", "1 2"),
        ("a.copy(a, 0, 2)", "3 1"),
        ("a.copy(a, -2, 9)", "1 2"),
        ("a.copy(a, 2, 1)", ""),
        ("a.copy(a, 0, None)", ""),
    ] {
        let rules =
            format!("    a.clear()\n    a.add(3)\n    a.add(1)\n    a.add(2)\n    {change}");
        let read = |value: &str| at_last("a = list(\"number\")", &rules, value, &flat(&["100"]));
        let items: Vec<String> = (0..5)
            .filter_map(|at| read(&format!("list_item(a, {at})")))
            .map(|item| item.to_string())
            .collect();
        assert_eq!(items.join(" "), expected, "{change}");
        let size = Decimal::from(items.len());
        assert_eq!(read("list_size(a)"), Some(size), "{change}");
    }
}

#[test]
fn a_list_that_only_grows_stops_the_strategy() {
    let file = strategy(
        "a = list(\"number\")",
        "    for i in range(0, 4000):\n        a.add(i)",
    );
    let mut runner = Runner::new(&file, instrument()).unwrap();
    let mut filler = PlainFiller::new(PlainRules::of(&file, Decimal::ONE, None));
    let prices = flat(&["100", "101", "102"]);
    let ran = replay(&mut runner, &mut filler, &prices, &mut |_, _, _| {});
    assert_eq!(ran.unwrap_err(), RunError::TooManyItems);
}

#[test]
fn slippage_makes_market_orders_and_stops_worse_but_not_limits() {
    let filled = |rules: &str, prices: &[Candle]| {
        let file = strategy("test(tick=0.05, slippage=2)", rules);
        let filler = PlainRules::of(&file, Decimal::ONE, None);
        fills(&run_with(&file, filler, prices))
    };
    let market = "    if position == 0:\n        buy(units=1)\n    else:\n        close_position()";
    assert_eq!(
        filled(market, &flat(&["100", "101", "102", "103"]))[..2],
        [
            self::filled(FillReason::Entry, Side::Buy, "101.1"),
            self::filled(FillReason::Close, Side::Sell, "101.9"),
        ]
    );
    let levels =
        "    if position == 0:\n        sell(units=1, limit=101, stop_price=104, target_price=98)";
    assert_eq!(
        filled(levels, &flat(&["100", "101", "104", "101", "98"]))[..4],
        [
            self::filled(FillReason::Entry, Side::Sell, "101"),
            self::filled(FillReason::Stop, Side::Buy, "104.1"),
            self::filled(FillReason::Entry, Side::Sell, "101"),
            self::filled(FillReason::Target, Side::Buy, "98"),
        ]
    );
}

/// Every fill of `rules` with its units, when a waiting entry's size is
/// settled by `reversal`.
fn sized(reversal: &str, rules: &str, prices: &[Candle]) -> Vec<(FillReason, Side, String)> {
    let before = format!("exits(open_entries=1)\ntest(reversal=\"{reversal}\")");
    run(&strategy(&before, rules), prices)
        .updates
        .iter()
        .filter_map(|update| match &update.state {
            OrderState::Filled(fill) => Some((fill.reason, fill.side, fill.units.to_string())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_waiting_entry_can_keep_the_size_it_was_placed_with() {
    // A short is stopped out before the buy that was to turn it round fills.
    let stopped = "    if candle_number == 0:\n        sell(units=3, stop_price=104)\n    if candle_number == 1:\n        buy(units=2, limit=95, id=\"B\")";
    let prices = flat(&["100", "100", "104", "95", "95"]);
    let short = || filled(FillReason::Entry, Side::Sell, "3");
    let out = || filled(FillReason::Stop, Side::Buy, "3");
    assert_eq!(
        sized("when_filled", stopped, &prices),
        [short(), out(), filled(FillReason::Entry, Side::Buy, "2")]
    );
    assert_eq!(
        sized("when_placed", stopped, &prices),
        [short(), out(), filled(FillReason::Entry, Side::Buy, "5")]
    );

    // A sell placed with nothing held only closes what was bought since.
    let bought = "    if candle_number == 0:\n        buy(units=2, limit=95, id=\"B\")\n        sell(units=2, limit=105, id=\"S\")";
    let prices = flat(&["100", "100", "95", "105", "105"]);
    let long = || filled(FillReason::Entry, Side::Buy, "2");
    let turned = || filled(FillReason::Reverse, Side::Sell, "2");
    assert_eq!(
        sized("when_filled", bought, &prices),
        [long(), turned(), filled(FillReason::Entry, Side::Sell, "2")]
    );
    assert_eq!(sized("when_placed", bought, &prices), [long(), turned()]);
}

#[test]
fn a_waiting_entry_placed_with_room_fills_without_it() {
    let two = "    if candle_number == 0:\n        buy(units=1, trigger=101, id=\"A\")\n        buy(units=2, trigger=102, id=\"B\")";
    let prices = flat(&["100", "101", "102", "103"]);
    let one = || filled(FillReason::Entry, Side::Buy, "1");
    assert_eq!(sized("when_filled", two, &prices), [one()]);
    assert_eq!(
        sized("when_placed", two, &prices),
        [one(), filled(FillReason::Entry, Side::Buy, "2")]
    );
    // Asked for again once there is none, it is gone.
    let again = "    if candle_number < 2:\n        buy(units=1, trigger=101, id=\"A\")\n        buy(units=2, trigger=102, id=\"B\")";
    assert_eq!(sized("when_placed", again, &prices), [one()]);
}

#[test]
fn a_market_order_of_the_same_candle_counts_for_a_waiting_entrys_size() {
    let rules = |last: &str| {
        format!(
            "    if candle_number == 0:\n        buy(units=2, id=\"L\")\n    if candle_number == 1:\n{last}"
        )
    };
    let prices = flat(&["100", "100", "100", "105", "105"]);
    let close = "        close_position()\n";
    let wait = "        sell(units=1, limit=105, id=\"S\")\n";
    let end = |found: Vec<(FillReason, Side, String)>| found.last().unwrap().clone();
    assert_eq!(
        end(sized(
            "when_placed",
            &rules(&format!("{close}{wait}")),
            &prices
        )),
        filled(FillReason::Entry, Side::Sell, "1")
    );
    assert_eq!(
        end(sized(
            "when_placed",
            &rules(&format!("{wait}{close}")),
            &prices
        )),
        filled(FillReason::Entry, Side::Sell, "3")
    );
}

#[test]
fn a_close_asked_for_first_makes_room_for_an_entry() {
    let rules = |last: &str| {
        format!(
            "    if candle_number == 0:\n        buy(units=1, id=\"A\")\n    if candle_number == 1:\n{last}"
        )
    };
    let prices = flat(&["100", "100", "100", "100"]);
    let close = "        close_position()\n";
    let enter = "        buy(units=2, id=\"B\")\n";
    let one = || filled(FillReason::Entry, Side::Buy, "1");
    let out = || filled(FillReason::Close, Side::Sell, "1");
    assert_eq!(
        sized("when_placed", &rules(&format!("{close}{enter}")), &prices),
        [one(), out(), filled(FillReason::Entry, Side::Buy, "2")]
    );
    assert_eq!(
        sized("when_placed", &rules(&format!("{enter}{close}")), &prices),
        [one(), out()]
    );
}
