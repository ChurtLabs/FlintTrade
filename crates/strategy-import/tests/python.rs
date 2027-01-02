//! What Python strategies become: each script in `tests/python` with the
//! report and the code expected of it beside it, and its trades as its own
//! library made them on the same candles.

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_strategy::code;
use flinttrade_strategy::file::{FillTime, Side};
use flinttrade_strategy::orders::{OrderState, OrderUpdate};
use flinttrade_strategy_import::{Import, Mark, python};
use serde_json::Value;

fn scripts() -> Vec<(String, PathBuf, Import)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/python");
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|kind| kind == "py") {
            let import = python::convert(&fs::read_to_string(&path).unwrap(), &common::options());
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            found.push((name, path, import));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn told(import: &Import) -> String {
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
        writeln!(told, "\n{}", code::write(file)).unwrap();
    }
    told
}

#[test]
fn scripts_become_strategies() {
    let mut wrong = Vec::new();
    for (_, path, import) in scripts() {
        let told = told(&import);
        let expected = path.with_extension("txt");
        if fs::read_to_string(&expected).unwrap_or_default().trim_end() != told.trim_end() {
            wrong.push(format!("{}:\n{told}", path.display()));
        }
        if let Some(file) = &import.strategy {
            // The code reads back as the same strategy.
            assert_eq!(code::read(&code::write(file)).as_ref(), Ok(file));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The units bought less the units sold, by candle and price.
type Fills = BTreeMap<(usize, String), f64>;

#[test]
fn scripts_trade_as_in_their_library() {
    let vectors: Value = serde_json::from_str(include_str!("vectors/python.json")).unwrap();
    let candles = common::candles();
    let mut wrong = Vec::new();
    let mut count = 0;
    for (name, _, import) in scripts() {
        let Some(theirs) = vectors.get(&name).and_then(Value::as_array) else {
            continue;
        };
        count += 1;
        if !import.report.can_start() {
            wrong.push(format!("{name}: it can't start"));
            continue;
        }
        let mut expected = Fills::new();
        for fill in theirs {
            let at = usize::try_from(fill[0].as_u64().unwrap()).unwrap();
            let price = format!("{:.2}", fill[2].as_f64().unwrap());
            *expected.entry((at, price)).or_default() += fill[1].as_f64().unwrap();
        }
        let file = import.strategy.as_ref().unwrap();
        let mut ours = Fills::new();
        for update in common::our_updates(&import, &candles) {
            let OrderUpdate { state, .. } = update;
            let OrderState::Filled(fill) = state else {
                continue;
            };
            let mut at = candles.partition_point(|c| c.open_time <= fill.time) - 1;
            let units: f64 = fill.units.to_string().parse().unwrap();
            let price: f64 = fill.price.to_string().parse().unwrap();
            // A fill at the close is not one of the candle that opens then.
            let is_at_close = file.test.fill == FillTime::SameClose
                && candles[at].open_time == fill.time
                && (candles[at - 1].close.to_string().parse::<f64>().unwrap() - price).abs() < 1e-6;
            at -= usize::from(is_at_close);
            let sign = if fill.side == Side::Buy { 1.0 } else { -1.0 };
            *ours.entry((at, format!("{price:.2}"))).or_default() += units * sign;
        }
        // A part of the account buys a different number of units; only its
        // direction is the same.
        let is_part = matches!(name.as_str(), "bpy_sma_cross" | "bpy_all_in");
        // backtesting.py closes what is left on the last candle.
        let last = candles.len() - 1;
        let shown = |fills: Fills| -> Vec<String> {
            let rows = fills
                .into_iter()
                .filter(|((at, _), units)| *at < last && units.abs() > 1e-6);
            rows.map(|((at, price), units)| {
                let units = if is_part { units.signum() } else { units };
                format!("{at} {price} {units}")
            })
            .collect()
        };
        let (mut ours, mut expected) = (shown(ours), shown(expected));
        // Where the report says that a fill can differ: ours, then theirs.
        let differs = match name.as_str() {
            // Its target is reached on the entry's own candle, where
            // Backtrader does not look at it yet.
            "bt_bracket" => Some(("3200 34136.23 -2", "3201 34136.50 -2")),
            // Its first stop uses a range from later candles.
            "bpy_signals" => Some(("113 25126.38 -5", "94 24917.49 -5")),
            _ => None,
        };
        if let Some((own, other)) = differs {
            assert!(ours.iter().any(|fill| fill == own), "{name}");
            assert!(expected.iter().any(|fill| fill == other), "{name}");
            ours.retain(|fill| fill != own);
            expected.retain(|fill| fill != other);
        }
        if ours != expected {
            let at = ours.iter().zip(&expected).position(|(a, b)| a != b);
            let at = at.unwrap_or(ours.len().min(expected.len()));
            wrong.push(format!(
                "{name}: {} fills for {}, first different at {at}: {:?} for {:?}",
                ours.len(),
                expected.len(),
                &ours[at..ours.len().min(at + 3)],
                &expected[at..expected.len().min(at + 3)],
            ));
        }
    }
    assert!(count >= 39);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A notebook's code cells are one script; its text and commands are not.
#[test]
fn notebooks_are_read_as_one_script() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/python");
    let script = fs::read_to_string(folder.join("pd_sma_cross.py")).unwrap();
    let plain = python::convert(&script, &common::options());
    let (first, second) = script.split_at(script.find("\n\n").unwrap() + 2);
    let lines =
        |text: &str| -> Vec<String> { text.split_inclusive('\n').map(str::to_owned).collect() };
    let cell =
        |kind: &str, source: Value| serde_json::json!({ "cell_type": kind, "source": source });
    let notebook = serde_json::json!({
        "nbformat": 4,
        "metadata": {},
        "cells": [
            cell("markdown", "# My strategy\nIt is not `python`".into()),
            cell("code", "%matplotlib inline\n!pip install pandas\n?pd.concat".into()),
            cell("code", "%%bash\nls -l | wc".into()),
            cell("code", lines(first).into()),
            cell("code", format!("%%time\n{second}").into()),
        ],
    });
    let read = python::convert(&notebook.to_string(), &common::options());
    assert_eq!(read.strategy, plain.strategy);
    assert!(read.report.can_start());
    let shown: Vec<&str> = read
        .report
        .lines
        .iter()
        .map(|line| line.source.as_str())
        .collect();
    assert!(shown.contains(&"# %matplotlib inline"));
    assert!(shown.contains(&"# ls -l | wc"));
    assert!(!shown.iter().any(|line| line.contains("My strategy")));

    let empty = python::convert(r#"{"cells": []}"#, &common::options());
    assert!(empty.strategy.is_none());
    assert_eq!(empty.report.notes, ["This notebook has no code in it."]);
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
    /// A script with lines left out or swapped still gets a report, and a
    /// strategy only when it can be saved.
    #[test]
    fn a_damaged_script_gets_an_answer(
        script in 0..39_usize,
        gone in proptest::collection::vec(0..80_usize, 0..6),
        swapped in proptest::collection::vec((0..80_usize, 0..80_usize), 0..4),
    ) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/python");
        let mut paths: Vec<PathBuf> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "py"))
            .collect();
        paths.sort();
        let text = fs::read_to_string(&paths[script % paths.len()]).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        for (a, b) in swapped {
            let count = lines.len();
            lines.swap(a % count, b % count);
        }
        for line in gone {
            let at = line % lines.len();
            lines[at] = "";
        }
        let import = python::convert(&lines.join("\n"), &common::options());
        if let Some(file) = import.strategy {
            proptest::prop_assert!(file.check().is_ok());
        }
    }
}

/// A script that trades through OpenAlgo's Python library runs as it is, so
/// its lines are not said to be left out.
#[test]
fn an_openalgo_script_is_known_as_one_that_runs_as_it_is() {
    let script = r#"from openalgo import api
import time

client = api(api_key="a key", host="http://127.0.0.1:5000")
while True:
    df = client.history(symbol="RELIANCE", exchange="NSE", interval="5m")
    fast = df["close"].ewm(span=5, adjust=False).mean()
    slow = df["close"].ewm(span=10, adjust=False).mean()
    if fast.iloc[-2] > slow.iloc[-2]:
        client.placesmartorder(strategy="Cross", symbol="RELIANCE", exchange="NSE",
                               action="BUY", quantity=3, position_size=3)
    time.sleep(15)
"#;
    let read = |script: &str| python::convert(script, &common::options());
    let import = read(script);
    assert!(import.strategy.is_none());
    assert!(import.report.runs_as_is, "{:?}", import.report.notes);
    assert_eq!(import.report.count(Mark::LeftOut), 0);
    assert!(import.report.notes.is_empty(), "{:?}", import.report.notes);
    // One that only reads prices places nothing.
    let looks = script.replace("placesmartorder", "quotes");
    assert!(!read(&looks).report.runs_as_is);
    // One that can't be read can't run either.
    assert!(!read(&format!("{script})")).report.runs_as_is);
    assert!(!read("x = 1").report.runs_as_is);
}
