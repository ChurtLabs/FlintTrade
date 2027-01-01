//! What OpenAlgo Flow workflows become: each `.json` in `tests/flow` with the
//! report and the code expected of it beside it. The `openalgo_` ones are
//! examples from OpenAlgo's documentation.

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use flinttrade_strategy::code;
use flinttrade_strategy_import::{Import, flow};
use serde_json::{Value, json};

fn told(import: &Import) -> String {
    let mut told = String::new();
    for line in &import.report.lines {
        let words: Vec<&str> = line.source.split([' ', ',']).take(2).collect();
        writeln!(told, "{} {}: {:?}", line.number, words.join(" "), line.mark).unwrap();
        for reason in &line.reasons {
            writeln!(told, "  {reason}").unwrap();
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
fn workflows_become_strategies() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/flow");
    let mut wrong = Vec::new();
    let mut count = 0;
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "json") {
            continue;
        }
        count += 1;
        let import = flow::convert(&fs::read_to_string(&path).unwrap(), &common::options());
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
    assert!(count > 15);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn problem(change: impl Fn(&mut Value)) -> String {
    let mut flow = json!({"name": "A", "nodes": [
        {"id": "s", "type": "start", "data": {"scheduleType": "interval", "intervalValue": 5}},
        {"id": "p", "type": "positionCheck", "data": {
            "symbol": "SBIN", "exchange": "NSE", "product": "MIS", "condition": "not_exists"}},
        {"id": "b", "type": "placeOrder", "data": {
            "symbol": "SBIN", "exchange": "NSE", "product": "MIS", "action": "BUY", "quantity": 1}},
    ], "edges": [
        {"source": "s", "target": "p"}, {"source": "p", "target": "b", "sourceHandle": "yes"},
    ]});
    change(&mut flow);
    let import = flow::convert(&flow.to_string(), &common::options());
    match import.strategy {
        Some(_) => "it converts".to_owned(),
        None => import.report.notes.join("\n"),
    }
}

#[test]
fn a_file_that_is_no_workflow_says_why() {
    assert_eq!(problem(|_| {}), "it converts");
    let import = flow::convert("not json", &common::options());
    assert!(import.strategy.is_none());
    assert!(!import.report.is_strategy);
    assert_eq!(
        import.report.notes,
        ["This is not a workflow file: expected ident at line 1 column 2."]
    );
    let trigger = "A workflow has exactly one trigger, and this file has none or several.";
    let kind = |node: usize, kind: &'static str| {
        problem(move |flow| flow["nodes"][node]["type"] = json!(kind))
    };
    assert_eq!(kind(0, "log"), trigger);
    assert_eq!(kind(1, "start"), trigger);
    assert_eq!(kind(2, "log"), "This workflow places no orders.");
    assert_eq!(
        problem(|flow| flow["edges"][1]["target"] = json!("nowhere")),
        "An edge joins p and nowhere, and one of them is not there."
    );
    assert_eq!(
        problem(|flow| flow["edges"][1]["target"] = json!("p")),
        "This workflow goes round in a circle, which OpenAlgo refuses."
    );
}

/// A workflow whose orders are in options, with `more` in its second one.
fn with_options(more: Value) -> String {
    let mut second = json!({"underlying": "NIFTY", "optionType": "PE", "offset": "OTM2",
        "action": "BUY", "quantity": 1});
    let into = second.as_object_mut().unwrap();
    into.extend(more.as_object().unwrap().clone());
    let flow = json!({"name": "A", "nodes": [
        {"id": "s", "type": "start", "data": {"scheduleType": "interval", "intervalValue": 5}},
        {"id": "a", "type": "optionsOrder", "data": {"underlying": "NIFTY", "optionType": "CE",
            "offset": "ATM", "action": "SELL", "quantity": 1}},
        {"id": "b", "type": "optionsOrder", "data": second},
    ], "edges": [{"source": "s", "target": "a"}, {"source": "a", "target": "b"}]});
    let import = flow::convert(&flow.to_string(), &common::options());
    code::write(&import.strategy.expect("a strategy"))
}

#[test]
fn an_option_that_cannot_be_picked_here_says_why() {
    let code = with_options(json!({}));
    assert!(!code.contains("not_converted"), "{code}");
    for (more, why) in [
        (json!({"expiryDate": "28OCT25"}), "one expiry day"),
        (json!({"expiryType": "28OCT25"}), "one expiry day"),
        (json!({"strike": 26000, "offset": null}), "one strike"),
        (json!({"offset": "OTM60"}), "does not know the strike"),
        (json!({"underlying": "GOLD"}), "options on GOLD"),
        (json!({"underlying": "BANKNIFTY"}), "BANKNIFTY"),
        (json!({"underlying": "SBIN"}), "which exchange lists SBIN"),
        (json!({"product": "CNC"}), "CNC"),
        (
            json!({"optionType": "CE", "offset": "ATM"}),
            "the other way",
        ),
    ] {
        let code = with_options(more.clone());
        assert!(code.contains(why), "{more}: {code}");
    }
}
