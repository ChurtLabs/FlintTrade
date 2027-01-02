//! What Chartink scans become: each scan in `tests/chartink` with the report
//! and the code expected of it beside it.

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use flinttrade_strategy::code;
use flinttrade_strategy::file::Action;
use flinttrade_strategy::orders::OrderState;
use flinttrade_strategy_import::{Import, chartink};

fn read(name: &str) -> Import {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/chartink");
    chartink::convert(&fs::read_to_string(folder.join(name)).unwrap())
}

#[test]
fn scans_become_entry_rules() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/chartink");
    let mut wrong = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "scan") {
            continue;
        }
        let import = read(path.file_name().unwrap().to_str().unwrap());
        // Nobody has said yet when to get out.
        assert!(!import.report.can_start());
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

/// Its first buy is on the first candle that passes, worked out here again.
#[test]
fn a_scan_buys_on_the_first_candle_that_passes() {
    let mut import = read("breakout.scan");
    let file = import.strategy.as_mut().unwrap();
    let Action::If { otherwise, .. } = &mut file.rules[0].action else {
        panic!("{:?}", file.rules);
    };
    otherwise.clear();
    let candles = common::candles();
    let number = |value: flinttrade_core::Decimal| value.to_string().parse::<f64>().unwrap();
    let first = (20..candles.len()).find(|&at| {
        let highest = candles[at - 20..at].iter().map(|c| c.close).max().unwrap();
        let volume: f64 = candles[at - 19..=at].iter().map(|c| number(c.volume)).sum();
        candles[at].close > highest && number(candles[at].volume) > volume / 20.0
    });
    let fill = common::our_updates(&import, &candles)
        .into_iter()
        .find_map(|update| match update.state {
            OrderState::Filled(fill) => Some(fill),
            _ => None,
        });
    assert_eq!(fill.unwrap().time, candles[first.unwrap() + 1].open_time);
}

/// The day's first 30 minutes, put together here from candles of 15.
#[test]
fn a_larger_candle_of_the_day_is_put_together_from_smaller_ones() {
    use flinttrade_core::Decimal;

    let scan = "( {33489} ( [0] 15 minute close > [=1] 30 minute high and
        [=1] 30 minute volume > [=-1] 1 hour volume * 2 and
        [0] 15 minute close > [=-2] 1 hour low and
        [=1] 30 minute \"close - 1 candle ago open\" > -1000 ) )";
    let mut import = chartink::convert(scan);
    let lost = import.report.lines.iter().filter(|l| !l.reasons.is_empty());
    assert_eq!(lost.count(), 1, "{:?}", import.report);
    let Action::If { otherwise, .. } = &mut import.strategy.as_mut().unwrap().rules[0].action
    else {
        panic!();
    };
    otherwise.clear();
    let candles = common::candles();
    let day = |at: usize| candles[at].open_time.date();
    let passes = |at: usize| {
        let Some(start) = (1..=at).rev().find(|&i| day(i) != day(i - 1)) else {
            return false;
        };
        if at < start + 1 {
            return false;
        }
        let high = candles[start].high.max(candles[start + 1].high);
        let volume = candles[start].volume + candles[start + 1].volume;
        // 375 minutes are six whole hours and one candle of 15 minutes.
        let last = candles[start - 1].volume;
        let low = candles[start - 5..start - 1].iter().map(|c| c.low).min();
        let close = candles[at].close;
        close > high && volume > last * Decimal::from(2) && close > low.unwrap()
    };
    let first = (0..candles.len()).find(|&at| passes(at)).unwrap();
    assert!(first > 26, "{first}");
    let fill = common::our_updates(&import, &candles)
        .into_iter()
        .find_map(|update| match update.state {
            OrderState::Filled(fill) => Some(fill),
            _ => None,
        });
    assert_eq!(fill.unwrap().time, candles[first + 1].open_time);
}

proptest::proptest! {
    /// Any text gets a report, and a strategy only when it can be saved.
    #[test]
    fn any_text_gets_an_answer(
        words in proptest::collection::vec(
            proptest::sample::select(vec![
                "(", ")", "{", "}", "[", "]", "[0]", "[-1]", "[=1]", "15 minute", "5 minute",
                "latest", "weekly", "1 day ago", "close", "high", "sma", "max", "count",
                "macd line", "abs", "where", "and", "or", "not", ">", "<", "=", "crossed above",
                "greater than", "+", "-", "*", "/", ",", "20", "0.5", "1.2.3", "\n", "é", "%",
                "Passes any of the below filters:",
            ]),
            0..40,
        )
    ) {
        let import = chartink::convert(&words.join(" "));
        proptest::prop_assert!(!import.report.can_start());
        if let Some(file) = import.strategy {
            proptest::prop_assert!(file.check().is_ok());
        }
    }
}
