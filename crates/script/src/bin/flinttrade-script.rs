//! Runs one test of a script, read from its input. The app starts it.

use std::process::ExitCode;

fn main() -> ExitCode {
    flinttrade_script::serve()
}
