//! Proof: whether a backtest result is more than luck.
//!
//! A single good backtest shows little, because the best of many tries looks
//! good by chance. This module asks harder questions, in this order:
//!
//! 1. [`Seal::close`] takes the newest dates away.
//! 2. [`walk_forward`] picks a version of a playbook on earlier dates and
//!    trades it on later ones, with a gap between ([`folds`]). Every version
//!    is written to a [`TryRecord`] before it runs, so failed ideas count.
//! 3. [`examine`] puts the later dates' trades through eight checks and
//!    against a simple rule.
//! 4. [`sealed_check`] opens the sealed dates, once for each playbook.
//!
//! The eight checks ([`CheckKind`]):
//!
//! | Check | Passes when |
//! |---|---|
//! | Enough trades | there are enough to spot an edge of the size measured |
//! | Profit after costs | the later dates made money |
//! | Both periods | both halves of the later dates made money |
//! | Double costs | it still made money with every cost doubled |
//! | Late entries | it still made money entering one and two candles late |
//! | Today's rules | it still made money with today's lots and charges |
//! | Random entries | few random entries on the same days did as well |
//! | Many tries | luck is an unlikely reason, after counting every try |
//!
//! Passing is evidence and not a promise. The dates before the seal are only
//! unseen once: a person who looks at them and then changes the playbook has
//! used them, and the record can only count what is run through it.

mod chance;
mod checks;
mod folds;
mod seal;
mod walk;

use std::fmt;
use std::sync::Arc;

use flinttrade_core::instrument::Instrument;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::StrategyFile;
use thiserror::Error;

pub(crate) use chance::luck_of_results;
pub use chance::{luck_of, trades_needed};
pub use checks::{Check, CheckKind, Marks, Report, SealedResult, examine, sealed_check};
pub use flinttrade_core::tries::{RecordError, TryRecord};
pub use folds::{Dates, Fold, FoldPlan, SplitError, folds};
pub use seal::Seal;
pub use walk::{Outcome, Pick, Walk, walk_forward};

use crate::replay::{Candle, PlayError, Replay, Request, Setup, Strategy, StrategyReplay, View};

/// One contract to test on. A playbook that trades a new contract each week
/// has a case for each.
#[derive(Debug, Clone)]
pub struct Case {
    /// What is traded and what it costs. Tests set `trade_from`,
    /// `cost_multiple`, `late_candles` and `rules_on` themselves.
    pub setup: Setup,
    /// Its candles.
    pub candles: Vec<Candle>,
}

type Make = dyn Fn(&Instrument) -> Box<dyn Strategy> + Send + Sync;

#[derive(Clone)]
enum Rules {
    Code(Arc<Make>),
    File(Arc<StrategyFile>),
}

/// One version of a playbook: its rules with every setting fixed. Any change
/// makes a new version, which needs a new name.
#[derive(Clone)]
pub struct Version {
    name: String,
    rules: Rules,
}

impl Version {
    /// A version called `name`. `make` builds it fresh for each run, and is
    /// shown the contract but nothing a strategy could not have known, such
    /// as the settlement price.
    pub fn new<S: Strategy + 'static>(
        name: impl Into<String>,
        make: impl Fn(&Instrument) -> S + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            rules: Rules::Code(Arc::new(move |instrument| Box::new(make(instrument)))),
        }
    }

    /// A version whose rules are a strategy file with these settings.
    pub fn of_file(name: impl Into<String>, file: StrategyFile) -> Self {
        Self {
            name: name.into(),
            rules: Rules::File(Arc::new(file)),
        }
    }

    /// Its name, unique among the playbook's versions.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    fn run(&self, setup: &Setup, candles: &[Candle]) -> Result<Replay, PlayError> {
        match &self.rules {
            Rules::Code(make) => Replay::run(setup, candles, &mut Built(make(&setup.instrument))),
            Rules::File(file) => StrategyReplay::run(setup, candles, file).map(|ran| ran.replay),
        }
    }
}

impl fmt::Debug for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Version").field(&self.name).finish()
    }
}

struct Built(Box<dyn Strategy>);

impl Strategy for Built {
    fn decide(&mut self, view: &View<'_>) -> Vec<Request> {
        self.0.decide(view)
    }
}

/// Why a proof could not be made.
#[derive(Debug, Error)]
pub enum ProofError {
    /// The dates cannot be split.
    #[error(transparent)]
    Split(#[from] SplitError),
    /// A run failed.
    #[error(transparent)]
    Play(#[from] PlayError),
    /// The tries could not be recorded, so nothing was run.
    #[error(transparent)]
    Record(#[from] RecordError),
    /// There is no version to test.
    #[error("there is no version to test")]
    NoVersions,
    /// Two versions share a name, so the count of tries would be too low.
    #[error("two versions are both called {0:?}")]
    RepeatedVersion(String),
    /// A setting is outside its range.
    #[error("invalid setting: {0}")]
    Setting(&'static str),
}

/// The candles whose open lies on `dates`.
fn within(candles: &[Candle], dates: Dates) -> &[Candle] {
    let before = |at: IstDateTime| at.date() < dates.from;
    let start = candles.partition_point(|candle| before(candle.open_at));
    let end = candles.partition_point(|candle| candle.open_at.date() <= dates.to);
    &candles[start..end.max(start)]
}
