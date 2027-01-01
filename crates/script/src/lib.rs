//! Tests a Python strategy that can't be converted.
//!
//! The script runs unchanged in the sealed box of `flinttrade-sandbox`. It
//! believes that it talks to its usual platform; so far that is OpenAlgo's
//! Python client. Its calls for prices and orders come here as questions,
//! and [`Market`] answers them from past candles.
//!
//! The script is never given a price from its future. Candles stay on this
//! side of the box and are handed over one at a time, as the script waits
//! for them. A call that can't be answered truthfully ends the test and says
//! which one it was; it is never skipped.
//!
//! The app holds broker keys, so it doesn't run the box itself: [`test_apart`]
//! starts another process for each test, and [`serve`] is what that runs.

mod apart;
mod install;
mod market;
#[cfg(feature = "box")]
mod serve;

#[cfg(feature = "box")]
use flinttrade_sandbox::{Ended, Limits, Sandbox};
use serde::{Deserialize, Serialize};

pub use apart::{ApartError, Times, test_apart};
pub use install::{Download, InstallError, Python};
pub use market::{Market, Order, OrderKind, OrderStatus, Other, Setup};
#[cfg(feature = "box")]
pub use serve::serve;

use flinttrade_strategy::orders::OrderUpdate;

/// What starts the script in the box and stands in for its platform.
#[cfg(feature = "box")]
const GUEST: &str = include_str!("../guest/start.py");
/// Follows a script with threads or live prices.
#[cfg(feature = "box")]
const TASKS: &str = include_str!("../guest/tasks.py");

/// How a test ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The candles ran out, or the script ended by itself.
    Finished,
    /// The script asked for something a test can't give. Says what.
    NotPossible(String),
    /// The script failed; its own words are in [`Tested::errors`].
    Failed,
    /// It worked too long without waiting for the next candle.
    TooSlow,
    /// It wrote too much, ran out of memory or crashed.
    Stopped(String),
}

/// What a test found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tested {
    pub how: How,
    /// Every order the script gave.
    pub orders: Vec<Order>,
    /// What became of them, for `flinttrade_strategy::plain::trades`.
    pub updates: Vec<OrderUpdate>,
    /// A symbol and its exchange that the script asked for and that the test
    /// had no candles of, which ended it.
    pub needed: Option<(String, String)>,
    /// What the result depends on.
    pub notes: Vec<String>,
    /// What the script printed.
    pub said: String,
    pub errors: String,
}

/// Runs `script` over the candles of `setup`. `python` holds Python for
/// WebAssembly and its library. `told` is called with each new percent of the
/// candles it has gone through.
#[cfg(feature = "box")]
#[must_use]
pub fn test(
    python: &Sandbox,
    script: &str,
    setup: &Setup<'_>,
    limits: Limits,
    told: &mut dyn FnMut(usize),
) -> Tested {
    let mut market = Market::new(script, setup);
    let args = ["/usr/local/bin/python.wasm", "-I", "-c", GUEST, TASKS];
    let mut percent = 0;
    let outcome = python.converse(&args, b"", limits, |question| {
        let answer = market.answer(question);
        if market.percent() > percent {
            percent = market.percent();
            told(percent);
        }
        answer
    });
    let how = match (market.stopped(), outcome.ended) {
        (Some(why), _) => How::NotPossible(why.to_owned()),
        (None, Ended::Finished(0)) => How::Finished,
        (None, Ended::Finished(_)) => How::Failed,
        (None, Ended::OutOfTime) => How::TooSlow,
        (None, Ended::TooMuchOutput) => How::Stopped("it wrote too much".to_owned()),
        (None, Ended::Broke(why)) => How::Stopped(why),
    };
    let needed = market.needed();
    let needed = needed.map(|(symbol, exchange)| (symbol.to_owned(), exchange.to_owned()));
    let notes = market.notes();
    let (orders, updates) = market.finish();
    Tested {
        how,
        orders,
        updates,
        needed,
        notes,
        said: String::from_utf8_lossy(&outcome.output).into_owned(),
        errors: String::from_utf8_lossy(&outcome.errors).into_owned(),
    }
}
