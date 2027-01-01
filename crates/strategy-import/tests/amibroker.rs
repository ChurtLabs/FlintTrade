//! What AmiBroker formulas become: each formula in `tests/amibroker` with the report
//! and the code expected of it beside it.

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use flinttrade_strategy::code;
use flinttrade_strategy::file::Side;
use flinttrade_strategy_import::{Import, amibroker, compare};

fn read(name: &str) -> Import {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/amibroker");
    amibroker::convert(
        &fs::read_to_string(folder.join(name)).unwrap(),
        &common::options(),
    )
}

#[test]
fn formulas_become_rules() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/amibroker");
    let mut wrong = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "afl") {
            continue;
        }
        let import = read(path.file_name().unwrap().to_str().unwrap());
        let mut told = String::new();
        for line in &import.report.lines {
            writeln!(told, "{:?} | {}", line.mark, line.source).unwrap();
            for reason in &line.reasons {
                writeln!(told, "    -> {reason}").unwrap();
            }
        }
        for note in &import.report.notes {
            writeln!(told, "* {note}").unwrap();
        }
        if let Some(file) = &import.strategy {
            file.check().unwrap();
            writeln!(told, "\n{}", code::write(file)).unwrap();
        }
        let expected = fs::read_to_string(path.with_extension("txt")).unwrap_or_default();
        if expected.trim_end() != told.trim_end() {
            wrong.push(format!("{}:\n{told}", path.display()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Candles as plain numbers, and AmiBroker's averages worked out here again.
struct Prices {
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
}

fn prices() -> Prices {
    let candles = common::candles();
    let each = |own: fn(&flinttrade_strategy::orders::Candle) -> flinttrade_core::Decimal| {
        candles
            .iter()
            .map(|candle| own(candle).to_string().parse().unwrap())
            .collect()
    };
    Prices {
        open: each(|c| c.open),
        high: each(|c| c.high),
        low: each(|c| c.low),
        close: each(|c| c.close),
    }
}

fn average(of: &[f64], period: usize) -> Vec<f64> {
    (0..of.len())
        .map(|at| match (at + 1).checked_sub(period) {
            Some(from) => of[from..=at].iter().sum::<f64>() / period as f64,
            None => f64::NAN,
        })
        .collect()
}

/// From the average of its first values.
fn exponential(of: &[f64], period: usize) -> Vec<f64> {
    let mut found = average(of, period);
    let share = 2.0 / (period as f64 + 1.0);
    for at in period..of.len() {
        found[at] = of[at] * share + found[at - 1] * (1.0 - share);
    }
    found
}

fn cross(a: &[f64], b: &[f64]) -> Vec<bool> {
    (0..a.len())
        .map(|at| at > 0 && a[at] > b[at] && a[at - 1] <= b[at - 1])
        .collect()
}

fn back(of: &[bool]) -> Vec<bool> {
    let mut found = vec![false];
    found.extend_from_slice(&of[..of.len() - 1]);
    found
}

/// AmiBroker's regular test as its guide tells it: signals wait `delay`
/// candles, a repeated one is skipped, and an opposite one turns the trade.
fn regular(
    signals: [&[bool]; 4],
    delay: usize,
    price: &[f64],
) -> Vec<(usize, f64, usize, f64, f64)> {
    let mut trades = Vec::new();
    let mut open: Option<(usize, f64)> = None;
    for at in delay..price.len() {
        let [buy, sell, short, cover] = signals.map(|own| own[at - delay]);
        if let Some((from, side)) = open {
            let (out, turn) = if side > 0.0 {
                (sell, short)
            } else {
                (cover, buy)
            };
            if out || turn {
                trades.push((from, price[from], at, price[at], side));
                open = turn.then_some((at, -side));
            }
        } else if buy {
            open = Some((at, 1.0));
        } else if short {
            open = Some((at, -1.0));
        }
    }
    trades
}

fn same(formula: &str, units: f64, expected: &[(usize, f64, usize, f64, f64)]) {
    let import = amibroker::convert(formula, &common::options());
    assert!(import.report.can_start(), "{:#?}", import.report);
    let sides: Vec<bool> = expected.iter().map(|own| own.4 > 0.0).collect();
    let expected: Vec<common::Row> = expected
        .iter()
        .map(|(from, start, to, end, _)| {
            (
                *from,
                format!("{start:.4}"),
                *to,
                format!("{end:.4}"),
                format!("{units:.4}"),
            )
        })
        .collect();
    assert!(expected.len() > 3, "only {} trades", expected.len());
    let candles = common::candles();
    assert_eq!(common::our_trades(&import, &candles), expected);
    let fill = import.strategy.as_ref().unwrap().test.fill;
    let ours = common::our_updates(&import, &candles);
    let ours = compare::our_trades(&ours, &candles, fill);
    let ours: Vec<bool> = ours.iter().map(|trade| trade.side == Side::Buy).collect();
    assert_eq!(ours, sides);
}

#[test]
fn trades_at_the_next_open() {
    let own = prices();
    let (fast, slow) = (exponential(&own.close, 9), exponential(&own.close, 21));
    let (up, down) = (cross(&fast, &slow), cross(&slow, &fast));
    let none = vec![false; up.len()];
    let expected = regular([&up, &down, &none, &none], 1, &own.open);
    same(&formula("crossover.afl"), 10.0, &expected);
}

#[test]
fn turns_round_at_the_close() {
    let own = prices();
    let mid = average(&own.close, 10);
    let top = average(&own.high, 5);
    let low = average(&own.low, 5);
    let all = |test: &dyn Fn(usize) -> bool| (0..mid.len()).map(test).collect::<Vec<_>>();
    let buy = all(&|at| own.close[at] > mid[at] && own.close[at] > top[at]);
    let short = all(&|at| own.close[at] < mid[at] && own.close[at] < low[at]);
    let expected = regular([&buy, &short, &short, &buy], 0, &own.close);
    same(
        "SetTradeDelays(0,0,0,0); SetPositionSize(5, spsShares);
         BuyPrice = SellPrice = ShortPrice = CoverPrice = C;
         m = MA(C, 10);
         Buy = C > m AND C > MA(H, 5); Short = C < m && C < MA(L, 5);
         Sell = Short; Cover = Buy;
         Buy = ExRem(Buy, Short); Short = ExRem(Short, Buy);
         Sell = ExRem(Sell, Cover); Cover = ExRem(Cover, Sell);",
        5.0,
        &expected,
    );
}

/// Signals that look one candle back and trade at this one's open.
#[test]
fn trades_at_the_open_that_the_signal_waited_for() {
    let own = prices();
    let mid = average(&own.close, 10);
    let (up, down) = (
        back(&cross(&own.close, &mid)),
        back(&cross(&mid, &own.close)),
    );
    let none = vec![false; up.len()];
    let expected = regular([&up, &down, &none, &none], 0, &own.open);
    same(
        "Buy = Ref(Cross(C, MA(C, 10)), -1); Sell = Ref(Cross(MA(C, 10), C), -1);
         BuyPrice = O; SellPrice = O;",
        1.0,
        &expected,
    );
}

/// `ExRem` once a stop can close the trade: no new entry until the exit
/// signal has come.
#[test]
fn keeps_exrem_when_there_is_a_stop() {
    let own = prices();
    let count = own.close.len();
    let mid = average(&own.close, 10);
    let mut trades = Vec::new();
    let (mut waits, mut open): (bool, Option<(usize, f64)>) = (false, None);
    let mut next: Option<bool> = None;
    for at in 0..count {
        // What the candle before asked for, at this open.
        match next.take() {
            Some(true) => open = Some((at, own.open[at])),
            Some(false) => {
                if let Some((from, start)) = open.take() {
                    trades.push((from, start, at, own.open[at], 1.0));
                }
            }
            None => {}
        }
        let (up, down) = (own.close[at] > mid[at], own.close[at] < mid[at]);
        let first = up && !waits;
        waits = (waits || up) && !down;
        match open {
            None if first => next = Some(true),
            Some((from, start)) if down || at > from && own.low[at] <= start * 0.997 => {
                next = Some(false);
            }
            _ => {}
        }
    }
    same(
        "SetTradeDelays(1,1,1,1); BuyPrice = SellPrice = Open;
         Buy = C > MA(C, 10); Sell = C < MA(C, 10); Buy = ExRem(Buy, Sell);
         ApplyStop(stopTypeLoss, stopModePercent, 0.3, 2);",
        1.0,
        &trades,
    );
}

fn formula(name: &str) -> String {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/amibroker");
    fs::read_to_string(folder.join(name)).unwrap()
}

/// A loop over the candles, with one inside it, followed here by hand.
#[test]
fn a_loop_trades_as_it_does_candle_by_candle() {
    let own = prices();
    let count = own.close.len();
    let up = cross(&own.close, &average(&own.close, 10));
    let (mut buy, mut sell) = (vec![false; count], vec![false; count]);
    let (mut steps, mut last) = (0, 0.0);
    for at in 0..count {
        let total: f64 = match at {
            0 | 1 => f64::NAN,
            at => (0..3).map(|back| own.close[at - back]).sum(),
        };
        if up[at] && steps == 0 {
            buy[at] = true;
            last = own.close[at];
            steps += 1;
        } else if steps > 0 {
            steps += 1;
            if own.close[at] < total / 3.0 && (own.close[at] > last || steps > 12) {
                sell[at] = true;
                steps = 0;
            }
        }
    }
    let (mut first, mut out) = (vec![false; count], vec![false; count]);
    let (mut is_on, mut held) = (false, None);
    for at in 0..count {
        held = if buy[at] {
            Some(0)
        } else {
            held.map(|own| own + 1)
        };
        first[at] = buy[at] && !is_on;
        is_on = (is_on || buy[at]) && !sell[at];
        out[at] = sell[at] || held.is_some_and(|own| own > 40);
    }
    let none = vec![false; count];
    let expected = regular([&first, &out, &none, &none], 1, &own.open);
    same(&formula("state.afl"), 1.0, &expected);
}

/// The Supertrend loop, with its bands carried from candle to candle.
#[test]
fn a_supertrend_loop_turns_where_it_should() {
    let own = prices();
    let count = own.close.len();
    let range: Vec<f64> = (0..count).map(|at| own.high[at] - own.low[at]).collect();
    let range = average(&range, 10);
    let middle = |at: usize| f64::midpoint(own.high[at], own.low[at]);
    let (mut low, mut high) = (vec![f64::NAN; count], vec![f64::NAN; count]);
    let mut trend = vec![1.0; count];
    for at in 10..count {
        let (top, bottom) = (middle(at) + 3.0 * range[at], middle(at) - 3.0 * range[at]);
        low[at] = if own.close[at - 1] > low[at - 1] {
            bottom.max(low[at - 1])
        } else {
            bottom
        };
        high[at] = if own.close[at - 1] < high[at - 1] {
            top.min(high[at - 1])
        } else {
            top
        };
        trend[at] = if own.close[at] > high[at - 1] {
            1.0
        } else if own.close[at] < low[at - 1] {
            -1.0
        } else {
            trend[at - 1]
        };
    }
    let zero = vec![0.0; count];
    let none = vec![false; count];
    let (up, down) = (cross(&trend, &zero), cross(&zero, &trend));
    let expected = regular([&up, &down, &none, &none], 1, &own.open);
    same(&formula("supertrend.afl"), 1.0, &expected);
}

fn highest(of: &[f64], at: usize, period: usize) -> f64 {
    of[at - period..at].iter().copied().fold(f64::MIN, f64::max)
}

fn lowest(of: &[f64], at: usize, period: usize) -> f64 {
    of[at - period..at].iter().copied().fold(f64::MAX, f64::min)
}

/// Entries and exits at the very price that is broken.
#[test]
fn a_breakout_trades_at_its_own_price() {
    let own = prices();
    let mid = average(&own.close, 50);
    let mut trades = Vec::new();
    let mut open: Option<(usize, f64)> = None;
    for at in 20..own.close.len() {
        let (top, bottom) = (highest(&own.high, at, 20), lowest(&own.low, at, 10));
        if let Some((from, start)) = open {
            if own.low[at] <= bottom {
                trades.push((from, start, at, own.open[at].min(bottom), 1.0));
                open = None;
            }
        } else if own.high[at] >= top && own.close[at - 1] > mid[at - 1] {
            open = Some((at, own.open[at].max(top)));
        }
    }
    same(&formula("breakout.afl"), 1.0, &trades);
}

/// The same, turning the trade round at each price.
#[test]
fn a_breakout_turns_round_at_its_own_price() {
    let own = prices();
    let count = own.close.len();
    let up: Vec<f64> = (0..count)
        .map(|at| {
            if at < 12 {
                f64::NAN
            } else {
                highest(&own.high, at, 12)
            }
        })
        .collect();
    let down: Vec<f64> = (0..count)
        .map(|at| {
            if at < 12 {
                f64::NAN
            } else {
                lowest(&own.low, at, 12)
            }
        })
        .collect();
    let mut trades = Vec::new();
    let mut open: Option<(usize, f64, f64)> = None;
    for at in 13..count {
        let rises = own.high[at] >= up[at] && own.high[at - 1] <= up[at - 1];
        let falls = own.low[at] <= down[at] && own.low[at - 1] >= down[at - 1];
        let side = open.map_or(0.0, |own| own.2);
        let next = if rises && side <= 0.0 {
            (at, own.open[at].max(up[at]), 1.0)
        } else if falls && side >= 0.0 {
            (at, own.open[at].min(down[at]), -1.0)
        } else {
            continue;
        };
        if let Some((from, start, side)) = open.replace(next) {
            trades.push((from, start, at, next.1, side));
        }
    }
    same(&formula("turning.afl"), 1.0, &trades);
}

/// A loop that looks ahead, or that can't be followed candle by candle,
/// keeps the strategy from starting, and says why.
#[test]
fn a_loop_that_cannot_be_followed_is_refused() {
    for (body, why) in [
        ("x[i] = C[i + 1];", "candles that have not come yet"),
        ("x[i + 1] = C[i];", "candles that have not come yet"),
        (
            "x[i - 1] = C[i];",
            "another candle than the one the loop is at",
        ),
        ("x[i] = MA(C, 5);", "without [i]"),
        (
            "if (C[i] > O[i]) break; x[i] = 1;",
            "before the last candle",
        ),
        (
            "if (C[i] > O[i]) continue; x[i] = 1;",
            "goes on with the next time",
        ),
        ("x[i] = C[10];", "can't be told from the loop's own"),
        ("x[i] = C[BarCount - 1];", "have not come yet"),
        ("while (x[i] < 3) x[i] = x[i] + 1;", "while"),
        ("x[i] = Foreign(\"A\", \"C\");", "without [i]"),
    ] {
        let formula = format!(
            "x = 0; for (i = 1; i < BarCount; i++) {{ {body} }}\nBuy = x > 0; Sell = C < O;"
        );
        let report = amibroker::convert(&formula, &common::options()).report;
        let reasons: Vec<_> = report.lines.iter().flat_map(|l| &l.reasons).collect();
        assert!(!report.can_start(), "{body}");
        assert!(
            reasons.iter().any(|r| r.contains(why)),
            "{body}: {reasons:#?}"
        );
    }
    for (formula, why) in [
        (
            "n = 0; for (i = 0; i < BarCount; i++) n = C[i]; Buy = C > n;",
            "very last candle",
        ),
        (
            "for (i = BarCount - 1; i > 0; i--) x[i] = C[i]; Buy = C > x;",
            "counts up",
        ),
        (
            "x = 0; i = 0; while (i < BarCount) { x[i] = C[i]; i++; } Buy = C > x;",
            "another kind of loop",
        ),
        (
            "x = C; for (i = 0; i < BarCount; i++) x[i] = H[i]; Buy = Cross(C, LinearReg(x, 5));",
            "isn't read",
        ),
        (
            "x = C; for (i = 0; i < BarCount; i++) x[i] = H[i]; Buy = C > StDev(x, 5);",
            "a value that a loop makes",
        ),
        // The stop in the loop closes the trade inside the candle.
        (
            "Buy = C > O; Sell = 0; t = 0; for (i = 1; i < BarCount; i++) { if (t > 0 AND L[i] < t) { Sell[i] = 1; SellPrice[i] = t; t = 0; } if (Buy[i]) t = Max(t, H[i] * 0.97); }",
            "ApplyStop",
        ),
    ] {
        let report = amibroker::convert(formula, &common::options()).report;
        let reasons: Vec<_> = report.lines.iter().flat_map(|l| &l.reasons).collect();
        assert!(!report.can_start(), "{formula}");
        assert!(
            reasons.iter().any(|r| r.contains(why)),
            "{formula}: {reasons:#?}"
        );
    }
}

/// Another instrument's prices, one at a time or all of them for a while.
#[test]
fn another_instruments_prices_can_be_read() {
    let import = amibroker::convert(
        "nifty = Foreign(\"NIFTY\", \"C\");\n\
         SetForeign(\"BANKNIFTY-NSE_INDEX\");\n\
         up = C > MA(C, 20);\n\
         TimeFrameSet(inMonthly);\n\
         month = MA(C, 3);\n\
         TimeFrameRestore();\n\
         slow = TimeFrameExpand(month, inMonthly);\n\
         RestorePriceArrays();\n\
         Buy = up AND C > slow AND nifty > Ref(nifty, -1) AND C > MA(C, 5);\n\
         Sell = C < MA(C, 5);",
        &common::options(),
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let text = code::write(import.strategy.as_ref().unwrap());
    for line in [
        "nifty = other(\"NSE_INDEX:NIFTY\", \"15m\", close)\n",
        "up = other(\"NSE_INDEX:BANKNIFTY\", \"15m\", close > sma(close, 20))\n",
        "slow = other(\"NSE_INDEX:BANKNIFTY\", \"1mo\", sma(close, 3))\n",
        "close > sma(close, 5)",
    ] {
        assert!(text.contains(line), "{line}{text}");
    }
    let refused = |formula: &str, why: &str| {
        let report = amibroker::convert(formula, &common::options()).report;
        let mut reasons = report.lines.iter().flat_map(|l| &l.reasons);
        assert!(!report.can_start(), "{formula}");
        assert!(reasons.any(|r| r.contains(why)), "{formula}: {report:#?}");
    };
    refused(
        "Buy = C > Foreign(\"CL#F\", \"I\"); Sell = 0;",
        "no open interest",
    );
    refused(
        "x = Foreign(\"NASDAQ:AAPL\", \"C\"); Buy = C > x; Sell = 0;",
        "no prices of NASDAQ",
    );
    refused(
        "SetForeign(\"NASDAQ:AAPL\"); x = C; RestorePriceArrays(); Buy = C > x; Sell = 0;",
        "no prices of NASDAQ",
    );
}

/// Averages and extremes of what a loop makes, and the rules for the rest.
#[test]
fn what_a_loop_makes_is_averaged_too() {
    let own = prices();
    let count = own.close.len();
    let typical: Vec<f64> = (0..count)
        .map(|at| (own.high[at] + own.close[at]) / 2.0)
        .collect();
    let mean = average(&typical, 8);
    let up = cross(&own.close, &mean);
    let none = vec![false; count];
    let out: Vec<bool> = (0..count)
        .map(|at| {
            at >= 5 && own.close[at] < (at - 5..at).map(|j| typical[j]).fold(f64::MAX, f64::min)
        })
        .collect();
    let expected = regular([&up, &out, &none, &none], 1, &own.open);
    same(
        "SetTradeDelays(1,1,1,1); BuyPrice = SellPrice = Open; x = Null;
         for (i = 0; i < BarCount; i++) x[i] = (H[i] + C[i]) / 2;
         Buy = Cross(C, MA(x, 8)); Sell = C < Ref(LLV(x, 5), -1);",
        1.0,
        &expected,
    );
}

/// AmiBroker's signs hold as its guide lists them.
#[test]
fn reads_signs_in_amibrokers_order() {
    let read = |formula: &str| {
        let import = amibroker::convert(formula, &common::options());
        code::write(&import.strategy.unwrap())
    };
    let both = |a: &str, b: &str| {
        assert_eq!(
            read(&format!("Buy = {a}; Sell = C < O;")),
            read(&format!("Buy = {b}; Sell = C < O;")),
        );
    };
    both("H + L / 2 > C", "(H + (L / 2)) > C");
    both("NOT C > O AND H > L", "(NOT (C > O)) AND (H > L)");
    both(
        "C > O OR H > L AND C > L",
        "(C > O) OR ((H > L) AND (C > L))",
    );
    both("C > O & H > L", "(C > O) & (H > L)");
    both("-C ^ 2 < O", "(-(C ^ 2)) < O");
    both("C > O == 1", "C > O");
    both("TimeNum() < 151459", "TimeNum() <= 151400");
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]
    /// A formula with words taken out or swapped still gets a report, and a
    /// strategy only when it can be saved.
    #[test]
    fn a_damaged_formula_gets_an_answer(
        formula in 0..7_usize,
        gone in proptest::collection::vec(0..600_usize, 0..5),
        swapped in proptest::collection::vec((0..600_usize, 0..600_usize), 0..4),
    ) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/amibroker");
        let mut paths: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "afl"))
            .collect();
        paths.sort();
        let text = fs::read_to_string(&paths[formula % paths.len()]).unwrap();
        let mut words: Vec<&str> = text
            .split_inclusive(|c: char| !c.is_alphanumeric())
            .collect();
        for (a, b) in swapped {
            let count = words.len();
            words.swap(a % count, b % count);
        }
        for word in gone {
            let at = word % words.len();
            words[at] = "";
        }
        let import = amibroker::convert(&words.concat(), &common::options());
        if let Some(file) = import.strategy {
            proptest::prop_assert!(file.check().is_ok());
        }
    }
}
