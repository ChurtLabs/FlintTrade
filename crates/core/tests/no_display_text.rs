//! flinttrade-core holds codes, never display text.
//!
//! The UI crates turn codes, decimals and times into words and en-IN numbers.
//! This test reads the crate's own source and fails if a type gains a
//! `Display` impl, unless it is an error diagnostic listed below. Error
//! messages are for logs, never shown as UI text.

use std::path::Path;

/// Error types whose `Display` is a diagnostic, not UI text.
const DIAGNOSTICS: &[&str] = &[
    "UnknownCode",
    "BrokerMapError",
    "ContractError",
    "InstrumentError",
    "OrderError",
    "CronError",
    "PayloadError",
    "RecordError",
];

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn only_error_diagnostics_implement_display() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(!files.is_empty());

    let mut offenders = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("read file");
        for line in text.lines() {
            let line = line.trim();
            if !line.starts_with("impl") || !line.contains("Display for ") {
                continue;
            }
            let ty = line
                .split("Display for ")
                .nth(1)
                .and_then(|rest| {
                    rest.split(|c: char| !c.is_alphanumeric() && c != '_')
                        .next()
                })
                .unwrap_or_default();
            if !DIAGNOSTICS.contains(&ty) {
                offenders.push(format!("{}: {line}", file.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "flinttrade-core must not format display text; move this to the UI:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn no_locale_formatting_lives_here() {
    // en-IN grouping (lakh, crore) and currency symbols belong to the UI.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    for file in files {
        let text = std::fs::read_to_string(&file).expect("read file");
        // Doc comments may name what the UI does; code may not.
        let code: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in ["\u{20b9}", "lakh", "crore", "en-IN", "en_IN"] {
            assert!(
                !code.contains(needle),
                "{} mentions {needle:?}; locale formatting belongs to the UI",
                file.display()
            );
        }
    }
}
