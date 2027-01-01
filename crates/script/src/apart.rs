//! A process of its own for each test, away from the app's memory.

use std::{
    io::{self, Read as _, Write as _},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use flinttrade_strategy::orders::Candle;
use serde::{Deserialize, Serialize};

use crate::{Other, Python, Setup, Tested};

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
    pub(crate) others: Vec<Other>,
    pub(crate) candle_ms: u64,
    pub(crate) whole_ms: u64,
}

/// Runs a test in another process and waits for it. `program` is the command
/// that ends up in [`serve`]. The process gets no environment, so no keys
/// that may be in it, and it is ended when `stop` becomes true. `done` is set
/// to how much of the candles it has gone through, in percent.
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
    done: &AtomicUsize,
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
        others: setup.others.to_vec(),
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
    let (send, told) = mpsc::channel();
    // Nobody listens any more once the test was stopped.
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut part = [0; 4096];
        loop {
            let news = match output.read(&mut part) {
                Ok(0) => Told::All(Ok(std::mem::take(&mut bytes))),
                Ok(read) => {
                    bytes.extend_from_slice(&part[..read]);
                    Told::Percent(bytes.iter().take_while(|byte| **byte == b' ').count())
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => Told::All(Err(error)),
            };
            let is_all = matches!(news, Told::All(_));
            if send.send(news).is_err() || is_all {
                return;
            }
        }
    });
    loop {
        match told.recv_timeout(Duration::from_millis(50)) {
            Ok(Told::Percent(percent)) => done.store(percent.min(100), Ordering::Relaxed),
            Ok(Told::All(bytes)) => {
                let answer: Result<Tested, String> = serde_json::from_slice(&bytes?)
                    .map_err(|_| ApartError::NoResult("its process ended by itself".to_owned()))?;
                return answer.map_err(ApartError::NoResult);
            }
            Err(_) => {}
        }
        if stop.load(Ordering::Relaxed) {
            return Err(ApartError::Stopped);
        }
        if started.elapsed() > times.whole {
            return Err(ApartError::TooSlow);
        }
    }
}

/// What the other process has said.
enum Told {
    /// How far it is.
    Percent(usize),
    /// All of it: it has ended.
    All(io::Result<Vec<u8>>),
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
