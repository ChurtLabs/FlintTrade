//! FlintTrade's trading agent: the parts that decide.
//!
//! Three models work together, and none of them can do harm by itself.
//!
//! - [`forecast`]: how much a price will move, never which way.
//! - [`choose`]: take or skip each trade a playbook raises. Once a trade is
//!   open, [`keep`] asks whether to hold it, leave it or bring its stop nearer.
//! - [`read`]: news and planned events as a day brief that can only pause.
//!
//! They pass each other [`forms`], and [`gate`] skips the trade whenever one
//! of them is late, missing or wrong, and leaves an open one as it is. [`night`] tests new versions while the
//! markets are closed and never puts one to use. [`ask`] holds the questions
//! for models that answer in text.
//!
//! The crate has no clock, files, network or keys, and it can't place an
//! order. A decision to take a trade is a wish that still has to pass the
//! user's limits, the order gate and the stop button, none of which it can
//! reach.

pub mod ask;
pub mod choose;
pub mod forecast;
pub mod forms;
pub mod gate;
pub mod keep;
pub mod night;
pub mod read;
pub mod stats;

use std::collections::BTreeSet;

use flinttrade_backtest::proof::{ProofError, RecordError, SplitError};

/// Why a model could not be tested.
#[derive(Debug, thiserror::Error)]
pub enum ProveError {
    /// The dates cannot be split.
    #[error(transparent)]
    Split(#[from] SplitError),
    /// The tries could not be recorded, so nothing was tested.
    #[error(transparent)]
    Record(#[from] RecordError),
    /// The forecaster failed.
    #[error(transparent)]
    Forecast(#[from] forecast::ForecastError),
    /// The chooser failed.
    #[error(transparent)]
    Choose(#[from] choose::ChooseError),
    /// The model that looks after open trades failed.
    #[error(transparent)]
    Keep(#[from] keep::KeepError),
    /// The playbook's backtest failed.
    #[error(transparent)]
    Playbook(#[from] ProofError),
    /// What the test needs is not there, for this reason.
    #[error("{0}")]
    NotReady(String),
    /// There is no version to test.
    #[error("there is no version to test")]
    NoVersions,
    /// Two versions share a name, so the count of tries would be too low.
    #[error("two versions are both called {0:?}")]
    RepeatedVersion(String),
}

pub(crate) fn check_names(names: &[&str]) -> Result<(), ProveError> {
    let mut seen = BTreeSet::new();
    if names.is_empty() {
        return Err(ProveError::NoVersions);
    }
    match names.iter().find(|name| !seen.insert(**name)) {
        Some(name) => Err(ProveError::RepeatedVersion((*name).to_owned())),
        None => Ok(()),
    }
}
