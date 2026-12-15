//! `cargo xtask`: the workspace's task runner.
//!
//! `cargo xtask check` runs the same Rust checks as CI: rustfmt, clippy with
//! warnings as errors, the tests, cargo-deny, cargo-audit and the
//! WebAssembly build of flinttrade-core. It replaces
//! scripts/ft.py and the Makefile for Rust work; Phase 11 of the plan moves
//! the rest of ft.py here.

use std::env;
use std::process::{Command, ExitCode};

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  check      fmt, clippy, tests, wasm, cargo-deny and cargo-audit (what CI runs)
  fmt        format the workspace
  lint       rustfmt --check and clippy with warnings as errors
  test       run the tests with cargo-nextest
  supply     cargo-deny and cargo-audit
  wasm       build flinttrade-core and flinttrade-view for wasm32-unknown-unknown
";

fn main() -> ExitCode {
    let task = env::args().nth(1).unwrap_or_default();
    let steps: &[&[&str]] = match task.as_str() {
        "check" => &[FMT_CHECK, CLIPPY, TEST, WASM, DENY, AUDIT],
        "fmt" => &[FMT],
        "lint" => &[FMT_CHECK, CLIPPY],
        "test" => &[TEST],
        "supply" => &[DENY, AUDIT],
        "wasm" => &[WASM],
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    for step in steps {
        if !run(step) {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

const FMT: &[&str] = &["fmt", "--all"];
const FMT_CHECK: &[&str] = &["fmt", "--all", "--check"];
const CLIPPY: &[&str] = &[
    "clippy",
    "--workspace",
    "--all-targets",
    "--all-features",
    "--locked",
    "--",
    "-D",
    "warnings",
];
const TEST: &[&str] = &[
    "nextest",
    "run",
    "--workspace",
    "--all-features",
    "--locked",
    "--no-tests=pass",
];
// flinttrade-core runs in the web client too, so it must build without the clock,
// threads, files or OS randomness.
const WASM: &[&str] = &[
    "build",
    "-p",
    "flinttrade-core",
    "-p",
    "flinttrade-view",
    "--target",
    "wasm32-unknown-unknown",
    "--locked",
];
const DENY: &[&str] = &["deny", "--locked", "check"];
// CI also fails on unreviewed warnings, through scripts/cargo-audit-with-allowlist.py.
const AUDIT: &[&str] = &["audit"];

fn run(args: &[&str]) -> bool {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    eprintln!("xtask: cargo {}", args.join(" "));
    match Command::new(cargo).args(args).status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            eprintln!("xtask: cargo {} failed ({status})", args[0]);
            false
        }
        Err(error) => {
            eprintln!("xtask: could not start cargo: {error}");
            false
        }
    }
}
