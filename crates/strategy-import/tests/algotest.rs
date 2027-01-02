//! What AlgoTest's strategies become: each file in `tests/algotest` with the
//! report and the code expected of it beside it.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use flinttrade_strategy::code;
use flinttrade_strategy_import::algotest;

#[test]
fn option_strategies_become_rules() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/algotest");
    let mut wrong = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "json") {
            continue;
        }
        let import = algotest::convert(&fs::read_to_string(&path).unwrap());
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
