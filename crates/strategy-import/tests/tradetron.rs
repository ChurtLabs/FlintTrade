//! What Tradetron's strategies become: each file in `tests/tradetron` with the
//! report and the code expected of it beside it.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use flinttrade_strategy::code;
use flinttrade_strategy_import::tradetron;

#[test]
fn option_strategies_become_rules() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tradetron");
    let mut wrong = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "json") {
            continue;
        }
        let import = tradetron::convert(&fs::read_to_string(&path).unwrap());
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
        writeln!(told, "can start: {}", import.report.can_start()).unwrap();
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

#[test]
fn endless_questions_are_refused() {
    let many = |text: &str| text.repeat(200_000);
    for question in [
        many("not "),
        many("( "),
        many("-"),
        format!("1 {} > 2", many("+ 1 ")),
        format!("1 {} > 2", many("* 1 ")),
        many("tt_math ( "),
        "'no end".to_owned(),
        "tt_Time ( 'NSE' ) >= tt_Number ( '2575' )".to_owned(),
    ] {
        let leg = serde_json::json!({
            "optionType": "CE", "buySell": "B", "productType": "NRML",
            "underlyingSymbol": "NIFTY 50", "strike": "tt_ATM_SPOT ( 'NIFTY 50', '0' )",
            "expiry": "tt_curr_weekexpiry('NIFTY 50')", "qty": "tt_lots(1)",
        });
        let source = serde_json::json!({
            "_format": "tt-strategy/v2",
            "sets": [{ "conditions": [
                { "type": "Entry", "conditionValue": question, "legs": [leg] },
            ] }],
        });
        let import = tradetron::convert(&source.to_string());
        assert!(import.strategy.is_some());
        assert!(!import.report.can_start());
    }
}
