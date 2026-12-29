//! The runner and the plain filler, one behaviour at a time.

mod common;

use common::{OPEN, Ran, candle, candles, dec, flat, instrument, run, run_with, strategy};
use flinttrade_core::Decimal;
use flinttrade_strategy::file::{Side, StrategyFile};
use flinttrade_strategy::orders::{
    Account, Ask, ExitLevel, Fill, FillReason, Filler, OrderState, Quantity,
};
use flinttrade_strategy::plain::{
    NOTHING_TO_CLOSE, PART_LOT, PlainFiller, PlainRules, TOO_LARGE, trades,
};
use flinttrade_strategy::runner::{RestoreError, RunError, Runner, SavedRun, SkipReason, replay};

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
        "slow = ema(close, 5)\nhighs = remember(None)\ncount = remember(0)\nexits(entries_per_day=3)",
        "    highs = max(or_else(highs, high), high)\n    count = or_else(count[2], 0) + 1\n    if close > slow and position == 0:\n        buy(units=count + 1, stop=2, id=\"L\")\n    if candles_in_trade >= 3 or highs[1] > highs:\n        close_position(\"L\")",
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
