//! The desk's PIN lock: FlintTrade's own 6-digit quick-unlock PIN, checked
//! exactly as the Python app checks it, with the same lockout.
//!
//! The desk reads the PIN's hash from the workspace's account database and
//! records each try there, so a wrong PIN on the desk counts towards the
//! Python app's lockout and the other way round. It never creates, changes
//! or stores a PIN, a password or a hash, and never logs a PIN.
//!
//! - [`hash`]: the stored value and the PBKDF2 check.
//! - [`lockout`]: five failures in fifteen minutes.
//! - [`account`]: the database, opened beside the running backend.
//! - [`place`]: where the workspace is.
//!
//! This is a small module of its own rather than a use of `flinttrade-store`:
//! the store builds DuckDB from source, which the desk does not need, and its
//! `Database::open` needs the workspace lease, which the running backend
//! holds. See README.md.

pub mod account;
pub mod hash;
pub mod lockout;
pub mod place;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use account::{AccountDb, AccountError};
pub use hash::{PIN_LENGTH, is_six_digit_pin};
pub use lockout::Lockout;

/// What the desk found when it looked for a PIN.
#[derive(Debug)]
pub enum Found {
    /// No workspace directory, or no account database in it: no lock.
    NoWorkspace(Option<PathBuf>),
    /// An account database without a PIN: no lock.
    NoPin(PathBuf),
    /// A PIN: the desk opens locked.
    Pin(PinLock),
    /// There may be a PIN but it cannot be read: the desk stays locked.
    Unreadable(PathBuf, AccountError),
}

/// Looks for a PIN in the workspace `--workspace` names, or the one the
/// environment and the platform name. Only reads.
#[must_use]
pub fn find(explicit: Option<&Path>) -> Found {
    let Some(dir) = place::resolve(explicit) else {
        return Found::NoWorkspace(None);
    };
    find_in(&dir)
}

/// [`find`] in the workspace at `dir`.
#[must_use]
pub fn find_in(dir: &Path) -> Found {
    if !dir.is_dir() {
        return Found::NoWorkspace(Some(dir.to_path_buf()));
    }
    let Some(db) = AccountDb::find(dir) else {
        return Found::NoWorkspace(Some(dir.to_path_buf()));
    };
    let path = db.path().to_path_buf();
    match db.stored_pin() {
        // The lockout must be readable too, or a PIN could not be checked.
        Ok(Some(_)) => match db.recent_failures(unix_now()) {
            Ok(_) => Found::Pin(PinLock { db }),
            Err(e) => Found::Unreadable(path, e),
        },
        Ok(None) => Found::NoPin(path),
        Err(e) => Found::Unreadable(path, e),
    }
}

/// The result of one try.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// The PIN matched. The try is recorded as a success.
    Unlocked,
    /// The PIN did not match. The try is recorded as a failure, and
    /// `lockout` says whether that locked the account.
    Wrong {
        /// The lockout after this failure.
        lockout: Lockout,
    },
    /// Too many recent failures: nothing was checked or recorded.
    LockedOut {
        /// When a try is allowed again, in Unix seconds.
        until: f64,
    },
    /// Not six ASCII digits: nothing was checked or recorded.
    NotSixDigits,
    /// The PIN was removed since the desk started: nothing was recorded.
    NoPin,
}

/// The PIN of one workspace's account.
#[derive(Clone, Debug)]
pub struct PinLock {
    db: AccountDb,
}

impl PinLock {
    /// The account database.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.db.path()
    }

    /// Whether a try is allowed at `now` (Unix seconds).
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn lockout(&self, now: f64) -> Result<Lockout, AccountError> {
        Ok(lockout::lockout(&self.db.recent_failures(now)?, now))
    }

    /// Checks `pin` in the order `AuthService.verify_pin` does: refuse while
    /// locked, read the stored PIN, check it, record the try. `clock` gives
    /// the time in Unix seconds and is read when the lockout is checked and
    /// again when the try is recorded, as Python reads `time.time()` twice.
    ///
    /// # Errors
    ///
    /// When the database cannot be read or the try cannot be recorded. A
    /// try that could not be recorded never unlocks.
    pub fn try_pin(&self, pin: &[u8], clock: impl Fn() -> f64) -> Result<Outcome, AccountError> {
        if !is_six_digit_pin(pin) {
            return Ok(Outcome::NotSixDigits);
        }
        if let Lockout::Until(until) = self.lockout(clock())? {
            return Ok(Outcome::LockedOut { until });
        }
        let Some(stored) = self.db.stored_pin()? else {
            return Ok(Outcome::NoPin);
        };
        let matched = stored.matches(pin);
        let at = clock();
        self.db.record_attempt(at, matched)?;
        if matched {
            Ok(Outcome::Unlocked)
        } else {
            Ok(Outcome::Wrong {
                lockout: self.lockout(at)?,
            })
        }
    }
}

/// The wall clock in Unix seconds, as Python's `time.time()`.
#[must_use]
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[cfg(test)]
mod tests;
