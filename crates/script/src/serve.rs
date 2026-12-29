//! What the process of a test does.

use std::{
    fs,
    io::{self, Read as _, Write as _},
    path::Path,
    process::ExitCode,
    thread,
    time::Duration,
};

use flinttrade_sandbox::{Limits, Sandbox};

use crate::{Setup, Tested, apart::Job, test};

/// Runs one test, read from the input, and writes its result to the output.
pub fn serve() -> ExitCode {
    let mut text = Vec::new();
    let job = io::stdin()
        .lock()
        .read_to_end(&mut text)
        .map_err(|error| error.to_string())
        .and_then(|_| serde_json::from_slice(&text).map_err(|error| error.to_string()));
    let answer = job.and_then(|job: Job| work(&job));
    let written = serde_json::to_vec(&answer)
        .map_err(io::Error::from)
        .and_then(|bytes| io::stdout().lock().write_all(&bytes));
    if written.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn work(job: &Job) -> Result<Tested, String> {
    // The app ends this process when the time is up. This is for when the
    // app is gone.
    let whole = Duration::from_millis(job.whole_ms).saturating_add(Duration::from_secs(5));
    thread::spawn(move || {
        thread::sleep(whole);
        std::process::exit(1);
    });
    let python = open(&job.python)?;
    let setup = Setup {
        symbol: &job.symbol,
        exchange: &job.exchange,
        minutes: job.minutes,
        candles: &job.candles,
        from: job.from,
    };
    let limits = Limits {
        time: Duration::from_millis(job.candle_ms),
        ..Limits::default()
    };
    Ok(test(&python, &job.script, &setup, limits))
}

/// Loads Python. The first time takes most of a minute, because it is
/// compiled for this computer; the result is kept.
fn open(folder: &Path) -> Result<Sandbox, String> {
    let program = fs::read(folder.join("python.wasm")).map_err(|error| error.to_string())?;
    let python = Sandbox::new(&program, Some(&folder.join("compiled")))
        .map_err(|error| error.to_string())?;
    Ok(python.with_library(&folder.join("library")))
}
