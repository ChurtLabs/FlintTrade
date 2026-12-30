//! The permanent count of what a playbook has tried.
//!
//! The best of many backtests looks good by luck alone, so a test must know
//! how many there were. `flinttrade-backtest` writes every version here
//! before it runs, and `flinttrade-store` keeps the record on disk.

use std::error::Error;
use std::fmt;

use time::Date;

/// Why the record could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    /// The playbook has used its one look at the sealed period.
    AlreadyOpened,
    /// The record could not be read or written.
    Failed(String),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyOpened => {
                f.write_str("this playbook has already opened its sealed period")
            }
            Self::Failed(reason) => write!(f, "the record of tries could not be used: {reason}"),
        }
    }
}

impl Error for RecordError {}

/// The permanent record of what was tried. Nothing in it is ever removed.
pub trait TryRecord {
    /// Writes down versions of a playbook about to be tried, and answers how
    /// many different versions it has tried in all, these included.
    ///
    /// # Errors
    ///
    /// [`RecordError::Failed`] when they could not be kept. The caller must
    /// then not run them.
    fn record(&mut self, playbook: &str, versions: &[&str]) -> Result<u64, RecordError>;

    /// Uses the playbook's one look at the sealed period that starts on
    /// `from`, for this version.
    ///
    /// # Errors
    ///
    /// [`RecordError::AlreadyOpened`] when it was used before, for any
    /// version; [`RecordError::Failed`] when it could not be written down.
    fn open_sealed(&mut self, playbook: &str, version: &str, from: Date)
    -> Result<(), RecordError>;
}

impl<R: TryRecord + ?Sized> TryRecord for &mut R {
    fn record(&mut self, playbook: &str, versions: &[&str]) -> Result<u64, RecordError> {
        (**self).record(playbook, versions)
    }

    fn open_sealed(
        &mut self,
        playbook: &str,
        version: &str,
        from: Date,
    ) -> Result<(), RecordError> {
        (**self).open_sealed(playbook, version, from)
    }
}

/// A [`TryRecord`] that also says when each version was first tried, so that
/// a run which tries things by itself can be held to a few a week.
pub trait TryHistory: TryRecord {
    /// When each version of the playbook was first tried, in milliseconds
    /// since the Unix epoch.
    ///
    /// # Errors
    ///
    /// [`RecordError::Failed`] when the record could not be read.
    fn first_tries(&self, playbook: &str) -> Result<Vec<(String, i64)>, RecordError>;
}
