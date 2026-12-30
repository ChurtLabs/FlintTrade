//! A process of its own for each test, away from the app's memory.

use std::{
    io::{self, Read as _, Write as _},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use flinttrade_strategy::orders::Candle;
use serde::{Deserialize, Serialize};

use crate::{Python, Setup, Tested};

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
pub(crate) struct Job {
    pub(crate) python: PathBuf,
    pub(crate) script: String,
    pub(crate) symbol: String,
    pub(crate) exchange: String,
    pub(crate) minutes: u16,
    pub(crate) candles: Vec<Candle>,
    pub(crate) from: usize,
    pub(crate) candle_ms: u64,
    pub(crate) whole_ms: u64,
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
