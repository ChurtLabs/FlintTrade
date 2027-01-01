//! What the report says about each line, and what stops a strategy.

mod common;

use common::{dec, options};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{SettingKind, SettingValue};
use flinttrade_strategy::orders::{Account, Ask, Candle};
use flinttrade_strategy::runner::RunError;
use flinttrade_strategy::{Runner, code};
use flinttrade_strategy_import::{Import, Mark, pine};
use proptest::prelude::*;

fn convert(rules: &str) -> Import {
    pine::convert(
        &format!("//@version=6\nstrategy(\"Test\")\n{rules}"),
        &options(),
    )
}

fn written(import: &Import) -> String {
    code::write(import.strategy.as_ref().unwrap())
}

/// The marks of the lines after the first two.
fn marks(import: &Import) -> Vec<Mark> {
    import.report.lines[2..]
        .iter()
        .map(|line| line.mark)
        .collect()
}

fn reason(import: &Import, line: usize) -> &str {
    &import.report.lines[line - 1].reasons[0]
}

#[test]
fn a_script_becomes_readable_code() {
    let source = "//@version=5
// Trades the trend.
strategy('EMA cross', overlay=true, pyramiding=2)
fast_length = input.int(9, 'Fast', minval=2, maxval=50, step=1)
slow_length = 21

// The two averages.
fast = ta.ema(close, fast_length)
slow = ta.ema(close, slow_length)
buy = ta.crossover(fast, slow) and hour < 15 // not late
var entries = 0
plot(fast)
if buy and entries < 9
    // Up.
    strategy.entry('Long', strategy.long, qty=2)
    entries := entries + 1
else if ta.crossunder(fast, slow)
    strategy.close('Long')
strategy.exit('Out', 'Long', profit=100, loss=50)
";
    let import = pine::convert(source, &options());
    assert!(import.report.can_start(), "{:#?}", import.report);
    assert_eq!(
        written(&import),
        "# Trades the trend.
strategy(\"EMA cross\", candle=\"15m\", holding=\"overnight\")

fast_length = setting(9, min=2, max=50, step=1, label=\"Fast\")
slow_length = setting(21)

# The two averages.
fast = ema(close, fast_length)
slow = ema(close, slow_length)
# not late
buy_ = crosses_above(fast, slow) and hour < 15

entries = remember(0)

exits(open_entries=2)

test(fill=\"next_open\", path=\"nearest_first\", ema_start=\"average\", tick=0.05)

def on_candle():
    if buy_ and entries < 9:
        # Up.
        buy(units=2, id=\"Long\")
        entries = entries + 1
    elif crosses_below(fast, slow):
        close_position(\"Long\")
    protect(stop=2.5, target=5, id=\"Long\")
"
    );
    assert_eq!(import.report.lines[11].mark, Mark::LeftOut);
    assert_eq!(import.report.lines[1].mark, Mark::Blank);
}

#[test]
fn every_line_has_a_mark_and_drawing_is_left_out() {
    let import = convert(
        "x = ta.sma(close, 5)\ncolour = x > 1 ? color.red : color.blue\nplot(x,\n  color=colour)\nbgcolor(colour)\n\n// done\nif close > x\n    label.new(bar_index, high, 'hi')\n    strategy.entry('L', strategy.long)\nelse\n    alert('no')",
    );
    use Mark::{Blank, Converted, LeftOut};
    assert_eq!(
        marks(&import),
        [
            Converted, LeftOut, LeftOut, LeftOut, LeftOut, Blank, Blank, Converted, LeftOut,
            Converted, Converted, LeftOut
        ]
    );
    assert!(import.report.can_start());
}

#[test]
fn a_line_that_affects_orders_and_was_not_converted_stops_the_start() {
    let import = convert(
        "h = request.security('NASDAQ:AAPL', 'D', high)\nif close > h\n    strategy.entry('L', strategy.long)\nif close < open\n    strategy.close('L')",
    );
    use Mark::{Converted, NotConverted};
    assert_eq!(
        marks(&import),
        [
            NotConverted,
            NotConverted,
            NotConverted,
            Converted,
            Converted
        ]
    );
    assert!(!import.report.can_start());
    assert_eq!(
        reason(&import, 3),
        "it reads NASDAQ:AAPL, and FlintTrade has no prices of NASDAQ"
    );
    assert_eq!(reason(&import, 4), "it uses h, which was not converted");
    let text = written(&import);
    assert!(
        text.contains("not_converted(\"h = request.security('NASDAQ:AAPL', 'D', high)\""),
        "{text}"
    );
    let file = import.strategy.unwrap();
    assert_eq!(file.check(), Ok(()));
    let instrument = flinttrade_strategy::file::InstrumentRef::from_code("NSE:2885").unwrap();
    assert!(flinttrade_strategy::Runner::new(&file, instrument.0).is_err());
}

#[test]
fn what_was_not_converted_but_only_draws_stops_nothing() {
    let import = convert(
        "h = request.security('NASDAQ:AAPL', 'D', high)\nplot(h)\nif close > open\n    strategy.entry('L', strategy.long)",
    );
    assert_eq!(marks(&import)[0], Mark::LeftOut);
    assert!(import.report.can_start());
}

#[test]
fn larger_candles_keep_their_names_and_comments() {
    let import = convert(
        "size = input.timeframe('60', 'Trend candle')\nsource = (high + low) / 2\n// The trend.\ntrend = request.security(syminfo.tickerid, size, ta.ema(source, 8))\n[top, bottom] = request.security(syminfo.tickerid, 'D', [high[1], low[1]], lookahead=barmerge.lookahead_on)\nif close > trend and close > top\n    strategy.entry('L', strategy.long)\nif close < bottom\n    strategy.close('L')",
    );
    let text = written(&import);
    for line in [
        "# The trend.\ntrend = larger(\"60m\", ema((high + low) / 2, 8))\n",
        "top = larger(\"1d\", high, previous=True)\nbottom = larger(\"1d\", low, previous=True)\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
    assert!(!text.contains("size = "), "{text}");
    assert!(import.report.can_start());
    assert_eq!(marks(&import)[3], Mark::Changed);
    assert!(
        reason(&import, 6).contains("stays 60"),
        "{}",
        reason(&import, 6)
    );
}

#[test]
fn another_instrument_and_months_can_be_read() {
    let import = convert(
        "nifty = request.security('NSE:NIFTY', timeframe.period, close)\nslow = request.security('NSE:CNXIT', 'D', ta.sma(close, 20)[1], lookahead=barmerge.lookahead_on)\nmonth = request.security(syminfo.tickerid, 'M', high[1], lookahead=barmerge.lookahead_on)\nif nifty > nifty[1] and close > slow and close > month\n    strategy.entry('L', strategy.long)",
    );
    let text = written(&import);
    let own = options().candle;
    for line in [
        format!("nifty = other(\"NSE_INDEX:NIFTY\", \"{own}\", close)\n"),
        "slow = other(\"NSE_INDEX:NIFTYIT\", \"1d\", sma(close, 20), previous=True)\n".to_owned(),
        "month_ = larger(\"1mo\", high, previous=True)\n".to_owned(),
    ] {
        assert!(text.contains(&line), "{text}");
    }
    assert!(import.report.can_start());
}

#[test]
fn risky_lines_are_never_guessed() {
    for (line, why) in [
        (
            "h = request.security(syminfo.tickerid, 'D', high, lookahead=barmerge.lookahead_on)\nif close > h\n    strategy.close('L')",
            "before they finish",
        ),
        (
            "h = request.security(syminfo.tickerid, 'D', high, gaps=barmerge.gaps_on)\nif close > h\n    strategy.close('L')",
            "gaps",
        ),
        (
            "h = request.security(syminfo.tickerid, '5', high)\nif close > h\n    strategy.close('L')",
            "smaller",
        ),
        (
            "h = request.security(syminfo.tickerid, 'D', strategy.position_size)\nif close > h\n    strategy.close('L')",
            "the rules change",
        ),
        (
            "strategy.entry('S', strategy.short, stop=low, oca_name='a', oca_type=strategy.oca.reduce)",
            "order group",
        ),
        ("strategy.exit('X', 'L', profit=5, limit=high)", "two ways"),
        ("strategy.order('L', strategy.long)", "beside other orders"),
        (
            "strategy.risk.max_cons_loss_days(bar_index)",
            "while the strategy runs",
        ),
        ("strategy.risk.max_position_size(3)", "after others"),
        (
            "strategy.risk.max_intraday_loss(close, strategy.cash)",
            "while the strategy runs",
        ),
        (
            "m = map.new<string, float>()\nm.put('a', close)\nstrategy.entry('L', strategy.long, qty=m.get('a'))",
            "maps",
        ),
        (
            "strategy.entry('L', strategy.long, qty=strategy.grossprofit / close)",
            "strategy.grossprofit",
        ),
        (
            "strategy.entry('L', strategy.long, qty=strategy.closedtrades.profit(0))",
            "the last closed trade",
        ),
        (
            "h = request.security(ticker.heikinashi('NSE:INFY'), 'D', high)\nif close > h\n    strategy.close('L')",
            "another instrument's Heikin Ashi",
        ),
        (
            "h = request.security(ticker.heikinashi(syminfo.tickerid), 'D', ta.atr(14))\nif close > h\n    strategy.close('L')",
            "Heikin Ashi",
        ),
        (
            "strategy.entry('L', strategy.long, qty=undefined)",
            "undefined",
        ),
        (
            "strategy.entry('L', strategy.long, qty=ta.sma(close, bar_index))",
            "length",
        ),
        ("strategy.close('Q')", "no entry is called"),
        (
            "strategy.risk.allow_entry_in(strategy.direction.long)",
            "after others",
        ),
    ] {
        let import = convert(&format!("strategy.entry('L', strategy.long)\n{line}\n"));
        assert_eq!(marks(&import)[0], Mark::Converted, "{line}");
        assert_eq!(marks(&import)[1], Mark::NotConverted, "{line}");
        assert!(
            reason(&import, 4).contains(why),
            "{line}: {}",
            reason(&import, 4)
        );
        assert!(!import.report.can_start(), "{line}");
        assert_eq!(import.strategy.unwrap().check(), Ok(()), "{line}");
    }
}

#[test]
fn a_script_s_own_loss_limits_stay_with_it() {
    let import = convert(
        "most = input.float(2.5, 'Most lost in a day (%)')
strategy.risk.max_intraday_loss(most, strategy.percent_of_equity)
strategy.risk.max_drawdown(value=5000, type=strategy.cash, alert_message='Out')
strategy.risk.max_intraday_filled_orders(8)
strategy.entry('L', strategy.long)
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let code = written(&import);
    assert!(
        code.contains("exits(day_loss_percent=most, drawdown=5000, orders_per_day=8)"),
        "{code}"
    );
    assert_eq!(marks(&import)[1], Mark::Changed);
    let reasons = &import.report.lines[3].reasons;
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("when a candle has finished"))
    );
}

fn candle_like(open: &str, close: &str) -> Candle {
    let (open, close) = (dec(open), dec(close));
    Candle {
        open,
        close,
        high: open.max(close),
        low: open.min(close),
        ..common::candles().remove(0)
    }
}

/// Whether it asks for an entry on `candle`, its first.
fn enters(file: &StrategyFile, candle: &Candle) -> bool {
    let instrument = InstrumentId::new(Exchange::Nse, "2885").unwrap();
    let account = Account {
        position: None,
        waiting: Vec::new(),
        equity: None,
        lot_size: Decimal::ONE,
        legs: Vec::new(),
    };
    let decision = Runner::new(file, instrument)
        .unwrap()
        .on_candle(candle, &account, &[])
        .unwrap();
    let mut asks = decision.requests.iter().map(|request| &request.ask);
    asks.any(|ask| matches!(ask, Ask::Enter { .. }))
}

#[test]
fn a_limit_set_only_sometimes_is_not_guessed() {
    let import = convert("if close > open\n    strategy.risk.max_drawdown(5, strategy.cash)");
    assert!(reason(&import, 4).contains("only sometimes"));
    assert!(!import.report.can_start());
}

#[test]
fn a_setting_can_choose_the_side_entries_take() {
    for chosen in [
        "side = input.string('Long', 'Side', options=['Long', 'Short', 'Both'])
strategy.risk.allow_entry_in(side == 'Long' ? strategy.direction.long : side == 'Short' ? strategy.direction.short : strategy.direction.all)",
        "side = input.string(strategy.direction.long, 'Side', options=[strategy.direction.long, strategy.direction.short, strategy.direction.all])
strategy.risk.allow_entry_in(side)",
    ] {
        let import = convert(&format!(
            "{chosen}
if close > open
    strategy.entry('L', strategy.long)
else
    strategy.entry('S', strategy.short)
"
        ));
        assert!(import.report.can_start(), "{:#?}", import.report);
        let mut file = import.strategy.unwrap();
        let code = code::write(&file);
        assert!(code.contains("side = setting("), "{code}");
        assert_eq!(file.settings.len(), 1, "{code}");
        let up = candle_like("100", "105");
        let down = candle_like("105", "100");
        let SettingKind::Choice { options, .. } = file.settings[0].kind.clone() else {
            panic!("{code}");
        };
        let sides = [(true, false), (false, true), (true, true)];
        for (option, (long, short)) in options.iter().zip(sides) {
            file = file
                .with_setting("side", &SettingValue::Choice(option.clone()))
                .unwrap();
            assert_eq!(enters(&file, &up), long, "{option}\n{code}");
            assert_eq!(enters(&file, &down), short, "{option}\n{code}");
        }
    }
}

#[test]
fn a_waiting_entry_on_a_refused_side_is_not_guessed() {
    let rules = |chosen: &str| {
        format!(
            "side = input.string('{chosen}', 'Side', options=['Long', 'Both'])
strategy.risk.allow_entry_in(side == 'Long' ? strategy.direction.long : strategy.direction.all)
strategy.entry('L', strategy.long, stop=high)
strategy.entry('S', strategy.short, stop=low)
"
        )
    };
    assert!(!convert(&rules("Long")).report.can_start());
    let import = convert(&rules("Both"));
    assert!(import.report.can_start(), "{:#?}", import.report);
    assert!(reason(&import, 6).contains("while side stays"));
}

#[test]
fn a_kind_of_size_may_be_a_plain_word() {
    let source = "//@version=5
strategy('Test', default_qty_type='percent_of_equity', default_qty_value=10)
strategy.entry('L', strategy.long)
";
    let import = pine::convert(source, &options());
    assert!(import.report.can_start(), "{:#?}", import.report);
    assert!(written(&import).contains("equity_percent=10"));
}

#[test]
fn a_list_only_drawings_use_stops_nothing() {
    let import = convert(
        "var levels = array.new_float(0)
array.push(levels, high)
var shown = array.new_label(0)
array.push(shown, label.new(bar_index, high))
if close > open
    strategy.entry('L', strategy.long)
if array.size(shown) > 5
    label.delete(array.shift(shown))
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let import = convert(
        "var levels = array.new_float(0)
array.push(levels, high)
var shown = array.new_label(0)
array.push(shown, label.new(bar_index, high))
if close > array.max(levels)
    strategy.entry('L', strategy.long)
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    assert_eq!(marks(&import)[1], Mark::Converted);
    assert_eq!(marks(&import)[3], Mark::LeftOut);
    assert!(!written(&import).contains("shown"));
}

/// Every order here depends on a list or an object that FlintTrade would
/// change in another way than Pine, so none of it may be converted.
#[test]
fn lists_and_objects_are_refused_where_they_would_differ() {
    const OWN: &str = "type Zone
    float top
    bool used = false
var zones = array.new<Zone>()
if close > open
    zones.push(Zone.new(high))
";
    const PLAIN: &str = "var xs = array.new_float()
xs.push(close)
";
    for (start, lines, why) in [
        // One object under two names, changed through one of them.
        (
            OWN,
            "var Zone kept = na
if zones.size() > 2
    kept := zones.get(0)
    kept.used := true
if zones.size() > 0 and zones.get(0).used
    strategy.entry('L', strategy.long)",
            "one object in two places",
        ),
        (
            OWN,
            "z = Zone.new(low)
zones.push(z)
z.used := true
if zones.get(0).used
    strategy.entry('L', strategy.long)",
            "again after it went into a list",
        ),
        (
            OWN,
            "add(Zone z) =>
    zones.push(z)
    true
z = Zone.new(low)
add(z)
z.used := true
if zones.get(0).used
    strategy.entry('L', strategy.long)",
            "again after it went into a list",
        ),
        // An object whose place in the list is another's by now.
        (
            OWN,
            "if zones.size() > 3
    z = zones.get(0)
    zones.shift()
    z.used := true
if zones.size() > 0 and zones.get(0).used
    strategy.entry('L', strategy.long)",
            "changed its order",
        ),
        (
            OWN,
            "if zones.size() > 3
    z = zones.get(1)
    if close > open
        zones.remove(0)
    if close > z.top
        z.used := true
        strategy.entry('L', strategy.long)",
            "changed its order",
        ),
        (
            OWN,
            "if zones.size() > 3
    z = zones.get(1)
    for i = 0 to 1
        if z.top > close
            z.used := true
            strategy.entry('L', strategy.long)
        zones.shift()",
            "changed its order",
        ),
        // A list changed while it is gone through, or read in the same value.
        (
            PLAIN,
            "for x in xs
    if x < close
        xs.shift()
if xs.size() > 3
    strategy.entry('L', strategy.long)",
            "while going through it",
        ),
        (
            PLAIN,
            "if xs.get(0) + xs.shift() > 3
    strategy.entry('L', strategy.long)",
            "in one value",
        ),
        (
            PLAIN,
            "if close > open and xs.pop() > 3
    strategy.entry('L', strategy.long)",
            "not always work out",
        ),
        (
            PLAIN,
            "x = close > open ? xs.pop() : 0
if xs.size() > 3
    strategy.entry('L', strategy.long)",
            "not always work out",
        ),
        (
            PLAIN,
            "label.new(bar_index, close > open ? xs.pop() : high)
if xs.size() > 3
    strategy.entry('L', strategy.long)",
            "not always work out",
        ),
        // Two names for one list, one of which gets another list later.
        (
            PLAIN,
            "ys = xs
if close > open
    ys := array.new_float()
if ys.size() > 3
    strategy.entry('L', strategy.long)",
            "one list two names",
        ),
        // Words FlintTrade's lists have not.
        (
            PLAIN,
            "if xs.covariance(xs) > 3
    strategy.entry('L', strategy.long)",
            "no covariance",
        ),
        (
            PLAIN,
            "f(float a) => a
f(int a, int b) => a + b
if f(close) > xs.sum()
    strategy.entry('L', strategy.long)",
            "several functions called f",
        ),
    ] {
        let import = convert(&format!("{start}{lines}\n"));
        let why_not: Vec<_> = import
            .report
            .lines
            .iter()
            .flat_map(|l| &l.reasons)
            .collect();
        assert!(!import.report.can_start(), "{lines}\n{}", written(&import));
        assert!(
            why_not.iter().any(|reason| reason.contains(why)),
            "{lines}: {why_not:#?}"
        );
        assert_eq!(import.strategy.unwrap().check(), Ok(()), "{lines}");
    }
}

/// What an effect does to a list is never dropped because what it gives back
/// is not used, or only drawn.
#[test]
fn a_change_to_a_list_is_kept_wherever_it_stands() {
    for line in [
        "old = xs.shift()",
        "label.new(bar_index, xs.shift())",
        "trim(array<float> list) => list.shift()\ntrim(xs)",
        "trim(array<float> list) => list.shift()\nlabel.new(bar_index, trim(xs))",
        "ys = xs\nys.shift()",
        "shown = xs.shift() > close ? color.red : color.green",
        "array.shift(xs)",
        "(xs).shift()",
    ] {
        let import = convert(&format!(
            "var xs = array.new_float()
xs.push(close)
{line}
if xs.size() > 3
    strategy.entry('L', strategy.long)
"
        ));
        let code = written(&import);
        let is_kept = code.contains("xs.remove(0)");
        assert!(is_kept || !import.report.can_start(), "{line}\n{code}");
        assert!(is_kept, "{line}\n{code}\n{:#?}", import.report);
    }
}

#[test]
fn plain_orders_that_would_differ_are_refused() {
    for (order, why) in [
        (
            "strategy.order('L', strategy.long, limit=low)",
            "waits for a price",
        ),
        (
            "strategy.order('L', strategy.long, stop=high)",
            "waits for a price",
        ),
        (
            "strategy.order('A', strategy.long)\nstrategy.order('B', strategy.long)\nstrategy.exit('X', 'B', stop=low)",
            "can't tell its orders apart",
        ),
        (
            "strategy.order('L', strategy.long)\nstrategy.close('L')",
            "beside other orders",
        ),
    ] {
        let import = convert(&format!(
            "if close > open\n    {}\n",
            order.replace('\n', "\n    ")
        ));
        let reasons: Vec<_> = import
            .report
            .lines
            .iter()
            .flat_map(|l| &l.reasons)
            .collect();
        assert!(!import.report.can_start(), "{order}");
        assert!(
            reasons.iter().any(|r| r.contains(why)),
            "{order}: {reasons:#?}"
        );
    }
}

#[test]
fn the_days_last_candle_is_known_by_a_time_the_user_can_change() {
    let import = convert(
        "if close > open and not session.islastbar
    strategy.entry('L', strategy.long)
if session.islastbar
    strategy.close_all()
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let code = written(&import);
    assert!(
        code.contains("market_closes = setting(\"15:30\", label=\"Market closes\")"),
        "{code}"
    );
    assert!(
        code.contains("    if close_time >= market_closes:"),
        "{code}"
    );
    assert_eq!(import.strategy.as_ref().unwrap().settings.len(), 1);
    assert!(reason(&import, 3).contains("15:30"));
}

#[test]
fn heikin_ashi_candles_may_be_larger_ones() {
    let import = convert(
        "[o, c] = request.security(ticker.heikinashi(syminfo.tickerid), '60', [open, close])
if c > o
    strategy.entry('L', strategy.long)
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let code = written(&import);
    assert!(code.contains("larger(\"60m\""), "{code}");
}

#[test]
fn small_habits_of_real_scripts_stop_nothing() {
    let import = convert(
        "import TradingView/ta/7
hours = input.session('0915-0930', 'Range')
inside = not na(time(timeframe.period, hours + ':1234567', 'Asia/Kolkata'))
if inside and ta.rsi(close, 14) > 50
    strategy.entry('L', strategy.long)
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let import = convert(
        "import TradingView/ta/7
if ta.dema(close, 9) > close
    strategy.entry('L', strategy.long)
",
    );
    assert!(!import.report.can_start());
}

#[test]
fn a_while_loop_repeats_until_its_question_is_no() {
    let import = convert(
        "n = 0
while n < 9 and close[n] > open
    n += 1
for i = 6 to 2 by 2
    if i == 4
        continue
    n += i
if n > 3
    strategy.entry('L', strategy.long)
",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let code = written(&import);
    assert!(
        code.contains(
            "    for turn in range(0, 1000000):
        if n < 9 and close[n] > open:
            n = n + 1
        else:
            break
"
        ),
        "{code}"
    );
    assert!(code.contains("i = 6 - turn_2 * 2"), "{code}");
}

#[test]
fn loops_that_cannot_be_followed_are_not_guessed() {
    for (rules, why) in [
        (
            "n = 5\nx = 0\nfor i = 0 to n\n    if i == 2\n        n := 1\n    x += 1\nif x > 1\n    strategy.close('L')",
            "changes how far it goes",
        ),
        (
            "x = 0\nfor i = 0 to 9\n    if close > open\n        if i == 2\n            continue\n        x += 1\n    x += 2\nif x > 1\n    strategy.close('L')",
            "skips to the next turn",
        ),
        (
            "x = 0\nfor i = 0 to 9 by hour\n    x += 1\nif x > 1\n    strategy.close('L')",
            "steps",
        ),
    ] {
        let import = convert(&format!("strategy.entry('L', strategy.long)\n{rules}\n"));
        assert!(!import.report.can_start(), "{rules}");
        let lines = &import.report.lines;
        let found = |line: &flinttrade_strategy_import::Line| {
            line.reasons.iter().any(|reason| reason.contains(why))
        };
        assert!(lines.iter().any(found), "{rules}: {lines:#?}");
    }
}

#[test]
fn a_loop_that_never_ends_stops_the_strategy() {
    let import = convert(
        "n = 0
while close > 0
    n += 1
if n > 3
    strategy.entry('L', strategy.long)
",
    );
    let file = import.strategy.unwrap();
    let mut runner = Runner::new(&file, InstrumentId::new(Exchange::Nse, "2885").unwrap()).unwrap();
    let account = Account {
        position: None,
        waiting: Vec::new(),
        equity: None,
        lot_size: Decimal::ONE,
        legs: Vec::new(),
    };
    let candle = common::candles().remove(0);
    let answer = runner.on_candle(&candle, &account, &[]);
    assert_eq!(answer.unwrap_err(), RunError::TooMuchWork);
}

#[test]
fn functions_that_change_what_they_keep_are_not_guessed() {
    for (body, order, why) in [
        (
            "var n = 0\n    n += 1\n    n",
            "strategy.entry('L', strategy.long, qty=close > open ? f() : 1)",
            "only on some candles",
        ),
        (
            "var n = 0\n    n += 1\n    n",
            "strategy.entry('L', strategy.long, qty=ta.sma(f(), 3))",
            "the rules change",
        ),
        (
            "x = 0.0\n    x := nz(x[1]) + 1\n    x",
            "if close > open\n    strategy.entry('L', strategy.long, qty=f())",
            "only on some candles",
        ),
        (
            "x = 0.0\n    for i = 0 to int(close)\n        x += 1\n    x",
            "strategy.entry('L', strategy.long, qty=f())",
            "how often its loop goes round",
        ),
        (
            "x = array.from(1.0, 2.0)\n    x.push(close)\n    x.sum()",
            "strategy.entry('L', strategy.long, qty=close > open ? f() : 1)",
            "does not always work out",
        ),
    ] {
        let import = convert(&format!("f() =>\n    {body}\n{order}\n"));
        let last = import.report.lines.last().unwrap();
        assert_eq!(last.mark, Mark::NotConverted, "{body}");
        assert!(last.reasons.join(" ").contains(why), "{:?}", last.reasons);
        assert!(!import.report.can_start(), "{body}");
    }
}

#[test]
fn an_entry_whose_price_may_be_missing_says_what_differs() {
    let import = convert(
        "top = ta.highest(high, 12)\nstrategy.entry('L', strategy.long, stop=top)\nstrategy.entry('S', strategy.short, stop=low - 1)",
    );
    use Mark::{Changed, Converted};
    assert_eq!(marks(&import), [Converted, Changed, Converted]);
    assert!(reason(&import, 4).contains("Pine sends a market order"));
}

#[test]
fn leaving_a_loop_early_is_never_lost() {
    let import = convert(
        "n = 0\nfor i = 0 to 5\n    if close[i] < open[i]\n        continue\n    n += 1\nif n > 3\n    strategy.entry('L', strategy.long)",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let code = written(&import);
    let turns = "        if close[i] < open[i]:
            pass
        else:
            n = n + 1
";
    assert!(code.contains(turns), "{code}");
    // One that only draws stops nothing.
    let import = convert(
        "x = 0\nfor i = 0 to 5\n    if close[i] < open[i]\n        continue\n    x += 1\nplot(x)\nif close > open\n    strategy.entry('L', strategy.long)",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
}

/// A loop is written out turn by turn, so what it counts with can't stay a
/// setting an optimiser may change.
#[test]
fn a_loop_in_a_function_fixes_its_length() {
    let import = convert(
        "len = input.int(3, 'Length')\nf(n) =>\n    x = 0.0\n    for i = 0 to n - 1\n        x += close[i] * (n - i)\n    x\nif f(len) > close\n    strategy.entry('L', strategy.long)",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    assert!(reason(&import, 3).contains("stays 3"));
    let text = written(&import);
    assert!(!text.contains("setting("), "{text}");
    assert!(
        text.contains("x = close * 3 + close[1] * 2 + close[2]\n"),
        "{text}"
    );
}

/// A function that keeps a value has one of its own wherever it is called.
#[test]
fn functions_that_keep_values_keep_them_apart() {
    let import = convert(
        "f(up) =>\n    var n = 0\n    n := up ? n + 1 : 0\n    n\na = f(close > open)\nb = f(close > close[1])\nif a > 2 and b > 1\n    strategy.entry('L', strategy.long)",
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let file = import.strategy.unwrap();
    assert_eq!(file.remembered.len(), 2);
    assert_eq!(file.rules.len(), 3);
}

#[test]
fn a_choice_that_cannot_be_converted_is_taken_away() {
    let script = |default: &str| {
        convert(&format!(
            "h = input(false, 'Line breaks')
kind = input.string('{default}', 'Type', options=['EMA', 'SMA', 'RCI'])
src = h ? request.security(ticker.linebreak(syminfo.tickerid, 3), timeframe.period, close) : close
line = switch kind
    'EMA' => ta.ema(src, 9)
    'RCI' => ta.rci(src, 9)
    => ta.sma(src, 9)
if close > line
    strategy.entry('L', strategy.long)"
        ))
    };
    let import = script("EMA");
    assert!(import.report.can_start(), "{:#?}", import.report);
    let text = written(&import);
    assert!(
        text.contains("kind = setting(\"EMA\", options=[\"EMA\", \"SMA\"], label=\"Type\")"),
        "{text}"
    );
    assert!(!text.contains("Line breaks"), "{text}");
    assert_eq!(import.report.lines[4].mark, Mark::Changed);
    assert!(reason(&import, 5).starts_with("only the way it goes while h stays as it is"));
    assert!(
        reason(&import, 6).starts_with("the choice \"RCI\" of kind was left out"),
        "{:#?}",
        import.report.lines[5]
    );
    // The way the script goes as it stands is never swapped for another.
    assert!(!script("RCI").report.can_start());
}

#[test]
fn two_exits_of_one_entry_are_not_merged() {
    let import = convert(
        "strategy.entry('L', strategy.long)\nstrategy.exit('T', 'L', limit=high)\nstrategy.exit('S', 'L', stop=low)",
    );
    assert_eq!(marks(&import)[1..], [Mark::Converted, Mark::NotConverted]);
}

#[test]
fn differences_are_named() {
    let import = pine::convert(
        "//@version=6\nstrategy('T', calc_on_every_tick=true, commission_value=0.1)\nif close > open\n    if ta.crossover(close, ta.sma(close, 3))\n        strategy.entry('L', strategy.long)",
        &options(),
    );
    assert_eq!(import.report.lines[1].mark, Mark::Changed);
    assert_eq!(import.report.lines[1].reasons.len(), 2);
    assert_eq!(import.report.lines[3].mark, Mark::Changed);
    assert!(import.report.can_start());
}

#[test]
fn ticks_need_the_price_step() {
    let source = "//@version=6\nstrategy('T')\nstrategy.entry('L', strategy.long)\nstrategy.exit('X', 'L', profit=10)";
    let mut options = options();
    options.tick = None;
    let import = pine::convert(source, &options);
    assert!(reason(&import, 4).contains("price step"));
    options.tick = Some(dec("0.5"));
    assert!(written(&pine::convert(source, &options)).contains("target=5"));
}

#[test]
fn text_that_is_not_a_strategy_says_so() {
    for (source, why) in [
        ("//@version=6\nindicator('x')\nplot(close)", "indicator"),
        ("//@version=6\nstrategy('x')\nplot(close)", "no orders"),
        ("", "not a Pine strategy"),
        ("//@version=6\nstrategy('x'\nif if", "could not be read"),
    ] {
        let import = pine::convert(source, &options());
        assert!(import.strategy.is_none(), "{source}");
        assert!(!import.report.can_start());
        let notes = import.report.notes.join(" ");
        assert!(notes.contains(why), "{source}: {notes}");
    }
}

const SCRIPTS: &[&str] = &[
    include_str!("pine/averages.pine"),
    include_str!("pine/breakout_stops.pine"),
    include_str!("pine/loops.pine"),
    include_str!("pine/oscillators.pine"),
    include_str!("pine/own_functions.pine"),
    include_str!("pine/sessions.pine"),
    include_str!("pine/statistics.pine"),
    include_str!("pine/trail_ticks.pine"),
    include_str!("pine/version_four.pine"),
];

proptest! {
    #![proptest_config(ProptestConfig { cases: 1500, failure_persistence: None, ..ProptestConfig::default() })]

    /// A changed script may convert or not, but never crashes the importer
    /// or gives a file that can't be saved and read back.
    #[test]
    fn any_change_gives_a_sound_file(
        script in 0..SCRIPTS.len(),
        at in any::<prop::sample::Index>(),
        cut in 0_usize..12,
        with in prop::sample::select(vec![
            "", "\n", "    ", "(", ")", "[1]", " := ", " ? close : ", "na", "close", "true", "'x'",
            "time", "if ", "for i = 0 to 3\n", "ta.ema(close, 3)", "-", "1e300", "strategy.long",
        ]),
    ) {
        let source = SCRIPTS[script];
        let at = at.index(source.len());
        let end = (at + cut).min(source.len());
        let source = format!("{}{with}{}", &source[..at], &source[end..]);
        let import = pine::convert(&source, &options());
        prop_assert_eq!(import.report.lines.len(), source.lines().count());
        if let Some(file) = &import.strategy {
            let text = code::write(file);
            let read = code::read(&text);
            prop_assert_eq!(read.as_ref(), Ok(file), "{}", text);
        }
    }
}
