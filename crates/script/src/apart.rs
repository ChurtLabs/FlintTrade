//! A process of its own for each test, away from the app's memory.

use std::{
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use flinttrade_sandbox::Limits;
use flinttrade_strategy::orders::Candle;
use serde::{Deserialize, Serialize};

use crate::{Python, Setup, Tested, test};

/// How long a test may take.
#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// For the script to make up its mind on one candle.
    pub candle: Duration,
    /// For everything, with the first start of Python.
    pub whole: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            candle: Duration::from_secs(30),
            whole: Duration::from_secs(30 * 60),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApartError {
    #[error("Python is not installed")]
    NotInstalled,
    #[error("the test was stopped")]
    Stopped,
    #[error("the test took too long")]
    TooSlow,
    #[error("the test's process can't be used: {0}")]
    Process(#[from] io::Error),
    #[error("the test ended without a result: {0}")]
    NoResult(String),
}

/// What the other process is told.
#[derive(Serialize, Deserialize)]
struct Job {
    python: PathBuf,
    script: String,
    symbol: String,
    exchange: String,
    minutes: u16,
    candles: Vec<Candle>,
    from: usize,
    candle_ms: u64,
    whole_ms: u64,
}

/// Runs a test in another process and waits for it. `program` is the command
/// that ends up in [`serve`]. The process gets no environment, so no keys
/// that may be in it, and it is ended when `stop` becomes true.
///
/// # Errors
///
/// There is no result. A script that fails is a result.
pub fn test_apart(
    mut program: Command,
    python: &Python,
    script: &str,
    setup: &Setup<'_>,
    times: Times,
    stop: &AtomicBool,
) -> Result<Tested, ApartError> {
    if !python.is_installed() {
        return Err(ApartError::NotInstalled);
    }
    let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
    let job = Job {
        python: std::path::absolute(python.folder())?,
        script: script.to_owned(),
        symbol: setup.symbol.to_owned(),
        exchange: setup.exchange.to_owned(),
        minutes: setup.minutes,
        candles: setup.candles.to_vec(),
        from: setup.from,
        candle_ms: millis(times.candle),
        whole_ms: millis(times.whole),
    };
    let job = serde_json::to_vec(&job).map_err(io::Error::from)?;
    program
        .env_clear()
        .current_dir(python.folder())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Windows can't load some of its own libraries without it.
    if let Some(root) = std::env::var_os("SYSTEMROOT") {
        program.env("SYSTEMROOT", root);
    }
    let started = Instant::now();
    let mut child = Ending(program.spawn()?);
    let (Some(mut input), Some(mut output)) = (child.0.stdin.take(), child.0.stdout.take()) else {
        return Err(ApartError::NoResult("it has no pipes".to_owned()));
    };
    // A process that ends early closes its input; its answer tells more.
    thread::spawn(move || input.write_all(&job));
    let (send, result) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = output.read_to_end(&mut bytes).map(|_| bytes);
        // Nobody listens any more once the test was stopped.
        let _ = send.send(read);
    });
    loop {
        if let Ok(read) = result.recv_timeout(Duration::from_millis(50)) {
            let answer: Result<Tested, String> = serde_json::from_slice(&read?)
                .map_err(|_| ApartError::NoResult("its process ended by itself".to_owned()))?;
            return answer.map_err(ApartError::NoResult);
        }
        if stop.load(Ordering::Relaxed) {
            return Err(ApartError::Stopped);
        }
        if started.elapsed() > times.whole {
            return Err(ApartError::TooSlow);
        }
    }
}

/// Ends the process whichever way the wait for it ends.
struct Ending(Child);

impl Drop for Ending {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What the other process does: one job from its input, one answer to its
/// output.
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
    let python = Python::open(Path::new(&job.python))?;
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
