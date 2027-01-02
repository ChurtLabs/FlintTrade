//! `cargo xtask`: the tasks a contributor runs by hand.
//!
//! `cargo xtask check` runs the workspace's checks as CI does, and
//! `cargo xtask run` builds FlintTrade and starts it. The desk in `apps/desk`
//! is a workspace of its own, checked from its own folder.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  run        build FlintTrade with its engine and start it
  check      fmt, clippy, tests, wasm and cargo-deny (what CI runs)
  fmt        format the workspace
  lint       rustfmt --check and clippy with warnings as errors
  test       run the tests with cargo-nextest
  supply     cargo-deny
  wasm       build flinttrade-core and flinttrade-view for wasm32-unknown-unknown

What follows `run` goes to the desk, such as `cargo xtask run --help`.
";

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let task = args.next().unwrap_or_default();
    let steps: &[&[&str]] = match task.as_str() {
        "run" => return start(args),
        "check" => &[FMT_CHECK, CLIPPY, TEST, WASM, DENY, DENY_ALL],
        "fmt" => &[FMT],
        "lint" => &[FMT_CHECK, CLIPPY],
        "test" => &[TEST],
        "supply" => &[DENY, DENY_ALL],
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

/// The desk starts the engine it finds beside itself, and the engine the
/// script tester beside that, as they stand once installed.
const ENGINE: [&str; 2] = ["flinttrade-host", "flinttrade-script"];

/// Builds the engine and the desk, puts them together and starts the desk.
fn start(desk_args: impl Iterator<Item = String>) -> ExitCode {
    let root = root();
    let desk = root.join("apps/desk");
    // One at a time, as the installers do: together, the engine would be built
    // with the script tester's features too.
    let built = ENGINE
        .iter()
        .all(|name| run_in(&root, &["build", "--release", "--locked", "-p", name]))
        && run_in(&desk, &["build", "--release", "--locked"]);
    if !built {
        return ExitCode::FAILURE;
    }
    let beside = desk.join("target/release");
    for name in ENGINE {
        let file = format!("{name}{}", env::consts::EXE_SUFFIX);
        let from = root.join("target/release").join(&file);
        if let Err(error) = std::fs::copy(&from, beside.join(&file)) {
            eprintln!("xtask: could not copy {}: {error}", from.display());
            return ExitCode::FAILURE;
        }
    }
    let program = beside.join(format!("flinttrade-desk{}", env::consts::EXE_SUFFIX));
    match Command::new(&program).args(desk_args).status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("xtask: could not start {}: {error}", program.display());
            ExitCode::FAILURE
        }
    }
}

/// The repository's folder.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf()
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
const DENY_ALL: &[&str] = &[
    "deny",
    "--locked",
    "--config",
    "supply-chain/cargo-deny-advisories.toml",
    "check",
    "advisories",
];

fn run(args: &[&str]) -> bool {
    run_in(&root(), args)
}

fn run_in(folder: &Path, args: &[&str]) -> bool {
    eprintln!("xtask: cargo {}", args.join(" "));
    // `RUSTUP_TOOLCHAIN` is this workspace's; the folder's own file decides.
    match Command::new("cargo")
        .args(args)
        .current_dir(folder)
        .env_remove("RUSTUP_TOOLCHAIN")
        .status()
    {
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
