//! Two ways of writing one strategy in Pine must trade alike. The second way
//! uses only words that are checked against other programs' trades elsewhere.

mod common;

use common::{candles, options, our_trades};
use flinttrade_strategy_import::{Import, pine};

fn convert(source: &str, rules: &str) -> Import {
    let script = format!(
        "//@version=5\nstrategy('T')\n{source}\n{rules}\nif go\n    strategy.entry('L', strategy.long)\nif out\n    strategy.close('L')\n"
    );
    let import = pine::convert(&script, &options());
    assert!(import.report.can_start(), "{script}\n{:#?}", import.report);
    import
}

fn same_over(held: &str, plain: &str, rules: &str) {
    let candles = candles();
    let held = convert(held, rules);
    let expected = our_trades(&convert(plain, rules), &candles);
    assert!(
        expected.len() > 5,
        "only {} trades: {rules}",
        expected.len()
    );
    let code = flinttrade_strategy::code::write(held.strategy.as_ref().unwrap());
    assert_eq!(our_trades(&held, &candles), expected, "{rules}\n{code}");
}

const HELD: &str = "var x = 0.0\nx := close";

#[test]
fn a_calculation_over_a_kept_value_is_the_same() {
    for rules in [
        "a = ta.sma(x, 9)\ngo = close > a\nout = close < a",
        "a = ta.ema(x, 9)\ngo = close > a\nout = close < a",
        "a = ta.rma(x, 9)\ngo = close > a\nout = close < a",
        "a = ta.wma(x, 9)\ngo = close > a\nout = close < a",
        "a = ta.rsi(x, 9)\ngo = a > 60\nout = a < 40",
        "a = ta.hma(x, 9)\ngo = ta.crossover(close, a)\nout = ta.crossunder(close, a)",
        "[a, b, c] = ta.macd(x, 5, 12, 4)\ngo = c > 0 and a > b\nout = c < 0",
        "[m, u, l] = ta.bb(x, 12, 1.5)\ngo = close > u\nout = close < m",
        "go = x == ta.highest(x, 9)\nout = x == ta.lowest(x, 9)",
        "go = ta.highestbars(x, 9) == -2\nout = ta.lowestbars(x, 9) == -2",
        "go = ta.stdev(x, 9) > ta.stdev(x, 20)\nout = ta.stdev(x, 9) < ta.stdev(x, 20)",
        "go = math.sum(x, 5) > math.sum(x, 10) / 2\nout = math.sum(x, 5) < math.sum(x, 10) / 2",
        "go = ta.cci(x, 9) > 100\nout = ta.cci(x, 9) < -100",
        "go = ta.barssince(x > open) == 2\nout = ta.barssince(x < open) == 2",
        "v = ta.valuewhen(x > open, x, 0)\ngo = close > v\nout = close < v",
        "go = ta.percentrank(x, 9) > 80\nout = ta.percentrank(x, 9) < 20",
        "a = ta.ema(ta.ema(x, 5), 5)\ngo = ta.crossover(x, a)\nout = ta.crossunder(x, a)",
        "go = ta.change(x, 3) > 0\nout = ta.change(x, 3) < 0",
        "f(s, n) => ta.sma(s, n)\ngo = f(x, 4) > f(x, 9)\nout = f(x, 4) < f(x, 9)",
    ] {
        same_over(HELD, "x = close", rules);
    }
}

#[test]
fn values_missing_at_first_are_passed_over() {
    let held = "var x = 0.0\nx := ta.sma(close, 5)";
    for rules in [
        "a = ta.ema(x, 9)\ngo = x > a\nout = x < a",
        "a = ta.sma(x, 9)\ngo = x > a\nout = x < a",
    ] {
        same_over(held, "x = ta.sma(close, 5)", rules);
    }
}

/// Checks that two whole scripts trade alike, and gives back what the first
/// was told.
fn twins(script: &str, twin: &str) -> Vec<String> {
    let candles = candles();
    let read = |rules: &str| {
        let import = pine::convert(
            &format!("//@version=5\nstrategy('T')\n{rules}\n"),
            &options(),
        );
        assert!(import.report.can_start(), "{rules}\n{:#?}", import.report);
        import
    };
    let (first, second) = (read(script), read(twin));
    let expected = our_trades(&second, &candles);
    assert!(expected.len() > 5, "only {} trades: {twin}", expected.len());
    let code = flinttrade_strategy::code::write(first.strategy.as_ref().unwrap());
    assert_eq!(our_trades(&first, &candles), expected, "{script}\n{code}");
    let lines = first.report.lines.into_iter();
    lines.flat_map(|line| line.reasons).collect()
}

const ENTRY: &str = "if ta.crossover(close, ta.sma(close, 20))\n    strategy.entry('L', strategy.long)\nif ta.crossunder(close, ta.sma(close, 20))\n    strategy.close('L')\n";

#[test]
fn a_second_exit_waits_for_nothing() {
    let first = "strategy.exit('T', 'L', limit=strategy.position_avg_price * 1.01)";
    let second = "strategy.exit('S', 'L', stop=strategy.position_avg_price * 0.995)";
    let notes = twins(
        &format!("{ENTRY}{first}\n{second}"),
        &format!("{ENTRY}{first}"),
    );
    assert!(notes.iter().any(|note| note.contains("already closes")));
}

#[test]
fn closing_an_entry_nobody_sends_does_nothing() {
    for line in [
        "if close < open\n    strategy.close('Long')",
        "strategy.cancel('Long')",
        "strategy.exit('X', 'Long', stop=close)",
    ] {
        let notes = twins(&format!("{ENTRY}{line}"), ENTRY);
        assert!(notes.iter().any(|note| note.contains("no entry is called")));
    }
}

/// A strategy that is in the market while `on`.
fn while_on(on: &str) -> String {
    format!(
        "on = {on}\nif on\n    strategy.entry('L', strategy.long)\nif not on\n    strategy.close('L')"
    )
}

#[test]
fn other_cities_clocks_are_followed() {
    let summer = "(month > 3 or month == 3 and dayofmonth >= 8) and (month < 11 or month == 11 and dayofmonth < 1)";
    for (on, twin) in [
        (
            "hour(time, 'UTC') == 6",
            "hour * 60 + minute >= 690 and hour * 60 + minute < 750".to_owned(),
        ),
        (
            "hour(time, 'GMT+8') == 14",
            "hour * 60 + minute >= 690 and hour * 60 + minute < 750".to_owned(),
        ),
        ("minute(time, 'UTC') == 15", "minute == 45".to_owned()),
        (
            "not na(time(timeframe.period, '0700-0800', 'UTC'))",
            "hour * 60 + minute >= 750 and hour * 60 + minute < 810".to_owned(),
        ),
        (
            "hour(time, 'America/New_York') == 2",
            format!(
                "{summer} ? hour * 60 + minute >= 690 and hour * 60 + minute < 750 : hour * 60 + minute >= 750 and hour * 60 + minute < 810"
            ),
        ),
    ] {
        twins(&while_on(on), &while_on(&twin));
    }
}

#[test]
fn small_words_are_known() {
    let usual = while_on("close > ta.sma(close, 20)");
    for on in [
        "close * syminfo.pointvalue > ta.sma(close, 20)",
        "close * timeframe.multiplier / 15 > ta.sma(close, 20)",
        "close * timeframe.in_seconds(timeframe.period) / 900 > ta.sma(close, 20)",
        "close * timeframe.in_seconds('D') / 86400 > ta.sma(close, 20)",
        "close * math.cos(0) > ta.sma(close, 20) + math.sin(0)",
        "close * (math.atan(1) * 4 > 3.14159 ? 1 : 2) > ta.sma(close, 20)",
        "(close > ta.sma(close, 20) ? color.green : color.red) == color.green",
        "(close > ta.sma(close, 20) ? #112233 : color.new(color.red, 20)) != color.new(color.red, 20)",
        "(close > ta.sma(close, 20)) == 1",
        "close > ta.sma(close, 20) and time - time[1] > 0",
        "close > ta.sma(close, 20) and timestamp('2012-01-13 05:00') < time + 0",
        "close > ta.sma(close, 20) + input.price(0.0, 'Above')",
        "close > ta.sma(close, 20) and time > timestamp('11 OCT 2012 00:00 +0000')",
        "close > ta.sma(close, 20) and time > timestamp('2012-01-13:05:00')",
        "close > ta.sma(close, 20) and time > timestamp('01 1 2000 00:00 +0000')",
    ] {
        twins(&while_on(on), &usual);
    }
    twins(
        &format!(
            "n = 5\nn := 2 * 10\n{}",
            while_on("close > ta.sma(close, n)")
        ),
        &usual,
    );
    twins(
        &while_on("hour(time[1], 'UTC') == 6"),
        &while_on("hour(time, 'UTC')[1] == 6"),
    );
    twins(
        "if close > open\n    var n = 0\n    n += 1\n    if n % 5 == 0\n        strategy.entry('L', strategy.long)\nif close < open\n    strategy.close('L')",
        "var n = 0\nif close > open\n    n += 1\n    if n % 5 == 0\n        strategy.entry('L', strategy.long)\nif close < open\n    strategy.close('L')",
    );
    twins(
        "if strategy.opentrades == 0 and close > open\n    strategy.entry('L', strategy.long)\nif strategy.opentrades.size(strategy.opentrades - 1) > 0 and close < open\n    strategy.close('L')",
        "if strategy.position_size == 0 and close > open\n    strategy.entry('L', strategy.long)\nif strategy.position_size > 0 and close < open\n    strategy.close('L')",
    );
}

#[test]
fn a_trailing_stop_with_no_distance_is_a_target() {
    let twin = "strategy.exit('X', 'L', stop=strategy.position_avg_price * 0.99, limit=strategy.position_avg_price * 1.01)";
    twins(
        &format!(
            "{ENTRY}strategy.exit('X', 'L', stop=strategy.position_avg_price * 0.99, trail_price=strategy.position_avg_price * 1.01)"
        ),
        &format!("{ENTRY}{twin}"),
    );
    // With no price to start at it never does.
    twins(
        &format!(
            "{ENTRY}strategy.exit('X', 'L', stop=strategy.position_avg_price * 0.99, limit=strategy.position_avg_price * 1.01, trail_offset=20)"
        ),
        &format!("{ENTRY}{twin}"),
    );
}

/// As TradingView's own manual writes `ta.sar`.
const MANUAL_SAR: &str = "
pine_sar(start, inc, max) =>
    var float result = na
    var float maxMin = na
    var float acceleration = na
    var bool isBelow = false
    bool isFirstTrendBar = false
    if bar_index == 1
        if close > close[1]
            isBelow := true
            maxMin := high
            result := low[1]
        else
            isBelow := false
            maxMin := low
            result := high[1]
        isFirstTrendBar := true
        acceleration := start
    result := result + acceleration * (maxMin - result)
    if isBelow
        if result > low
            isFirstTrendBar := true
            isBelow := false
            result := math.max(high, maxMin)
            maxMin := low
            acceleration := start
    else
        if result < high
            isFirstTrendBar := true
            isBelow := true
            result := math.min(low, maxMin)
            maxMin := high
            acceleration := start
    if not isFirstTrendBar
        if isBelow
            if high > maxMin
                maxMin := high
                acceleration := math.min(acceleration + inc, max)
        else
            if low < maxMin
                maxMin := low
                acceleration := math.min(acceleration + inc, max)
    if isBelow
        result := math.min(result, low[1])
        if bar_index > 1
            result := math.min(result, low[2])
    else
        result := math.max(result, high[1])
        if bar_index > 1
            result := math.max(result, high[2])
    result
";

#[test]
fn parabolic_sar_is_the_manual_s() {
    for inputs in ["0.02, 0.02, 0.2", "0.01, 0.03, 0.15"] {
        twins(
            &while_on(&format!("close * 1.001 > ta.sar({inputs})")),
            &format!(
                "{MANUAL_SAR}\n{}",
                while_on(&format!("close * 1.001 > pine_sar({inputs})"))
            ),
        );
    }
}

#[test]
fn a_name_may_be_chosen() {
    let split = "if close > ta.sma(close, 20)\n    strategy.entry('L', strategy.long)\nelse\n    strategy.entry('S', strategy.short)\nif close > ta.highest(close, 5)[1]\n    if strategy.position_size > 0\n        strategy.close('L')\n    else\n        strategy.close('S')";
    let chosen = "up = close > ta.sma(close, 20)\nstrategy.entry(up ? 'L' : 'S', up ? strategy.long : strategy.short)\nif close > ta.highest(close, 5)[1]\n    strategy.close(strategy.position_size > 0 ? 'L' : 'S')";
    twins(chosen, split);
}
