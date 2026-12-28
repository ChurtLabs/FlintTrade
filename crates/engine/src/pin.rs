//! The PIN, asked for again before a setting that guards money changes.
//!
//! [`WorkspacePin`] checks it against the account's own file, the one
//! sign-in uses, on the same budget of ten tries a minute and the same count
//! of wrong tries, so this is no second place to guess at.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use flinttrade_store::{AccountStore, AuthState};
use http::StatusCode;

use crate::http::Response;
use crate::jwt::unix_now;

/// The budget PIN tries are counted under, shared with sign-in.
const BUDGET: &str = "auth_pin_verify";
/// Tries in [`WINDOW`] seconds.
const TRIES: u32 = 10;
const WINDOW: u32 = 60;

/// What a PIN check came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinAnswer {
    /// It is the PIN.
    Right,
    /// It is not.
    Wrong,
    /// Too many wrong tries: the account is locked for a while, and the
    /// right PIN is not taken either.
    Locked,
    /// The account has no PIN.
    NotSet,
    /// Too many tries in the last minute.
    TooMany,
    /// The account's file could not be read.
    Unavailable,
}

impl PinAnswer {
    /// The refusal, unless the PIN is right.
    #[must_use]
    pub fn refusal(self) -> Option<Response> {
        let (status, code, message) = match self {
            Self::Right => return None,
            Self::Wrong => (
                StatusCode::UNAUTHORIZED,
                "pin_wrong",
                "Not changed. Wrong PIN.",
            ),
            Self::Locked => (
                StatusCode::TOO_MANY_REQUESTS,
                "pin_locked",
                "Not changed. Too many wrong tries. Wait 15 minutes, then try again.",
            ),
            Self::NotSet => (
                StatusCode::CONFLICT,
                "pin_not_set",
                "Not changed. Create a PIN in Settings, under Security, then try again.",
            ),
            Self::TooMany => (
                StatusCode::TOO_MANY_REQUESTS,
                "pin_tries",
                "Not changed. Too many PIN tries. Wait a minute, then try again.",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "pin_unavailable",
                "Not changed. The PIN could not be checked. Try again in a moment.",
            ),
        };
        Some(Response::coded(status, code, message))
    }
}

/// Checks the account's PIN.
pub trait PinCheck: Send + Sync {
    /// Whether `pin`, sent by a client at `peer`, is the account's.
    fn check(&self, pin: &str, peer: &str) -> PinAnswer;
}

/// No account bound: nothing behind the PIN can change.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPin;

impl PinCheck for NoPin {
    fn check(&self, _pin: &str, _peer: &str) -> PinAnswer {
        PinAnswer::Unavailable
    }
}

/// The PIN of a workspace's account.
pub struct WorkspacePin {
    root: PathBuf,
    // Opened at the first check: sign-in may not have made the files yet.
    open: Mutex<Option<(AccountStore, AuthState)>>,
}

impl WorkspacePin {
    /// The PIN of the account in the workspace at `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            open: Mutex::new(None),
        }
    }

    fn answer(&self, pin: &str, peer: &str) -> Option<PinAnswer> {
        // Held through the check, so one try is counted before the next.
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.is_none() {
            *open = Some((
                AccountStore::open(&self.root).ok()?,
                AuthState::open(&self.root).ok()?,
            ));
        }
        let (accounts, state) = open.as_ref()?;
        let now = unix_now();
        if !state.admit(BUDGET, peer, TRIES, WINDOW, now).ok()? {
            return Some(PinAnswer::TooMany);
        }
        if accounts.verify_pin(pin, now).ok()? {
            return Some(PinAnswer::Right);
        }
        let standing = accounts.standing(now).ok()?;
        Some(if !standing.has_pin {
            PinAnswer::NotSet
        } else if standing.is_locked {
            PinAnswer::Locked
        } else {
            PinAnswer::Wrong
        })
    }
}

impl PinCheck for WorkspacePin {
    fn check(&self, pin: &str, peer: &str) -> PinAnswer {
        self.answer(pin, peer).unwrap_or(PinAnswer::Unavailable)
    }
}
