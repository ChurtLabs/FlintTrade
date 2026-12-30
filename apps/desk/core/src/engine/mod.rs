//! The desk's link to the engine on this computer, without the GPUI model
//! that holds it (the desk's `EngineLink`).
//!
//! - [`http`]: the loopback-only HTTP/1.1 transport.
//! - [`client`]: the typed requests and what each answer means.
//! - [`stream`]: the live price stream, read as it arrives.
//! - [`launch`]: starting the engine installed beside the desk.
//! - [`LinkState`], [`SignInNote`] and [`Reader`]: where the link stands,
//!   what the last sign-in said, and what another screen reads with.

pub mod client;
pub mod http;
pub mod launch;
pub mod mode_step;
pub mod stream;

use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::engine::AuthStatus;
use time::OffsetDateTime;

use client::{Client, LinkError, Session};

/// How often the System section reads the engine while it is open.
pub const POLL: Duration = Duration::from_secs(30);

/// Where the link stands, as the System section shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Not looked yet, or looking.
    Checking,
    /// The address in the settings is not on this computer.
    NotLocal,
    /// Nothing answers at the address.
    NotRunning,
    /// The engine runs, with no account yet.
    NotSetUp,
    /// Sign-in is locked after wrong passwords.
    AccountLocked,
    /// Start-up is paused in the engine.
    Paused,
    /// The engine runs and the desk has no session.
    SignedOut,
    /// A sign-in is on its way.
    SigningIn,
    /// The engine stopped taking the session, or it ran out.
    SessionEnded,
    /// The engine answered something the desk cannot read.
    Unreadable,
    /// Signed in; the snapshot holds what was read.
    SignedIn,
}

/// What the last sign-in said, under the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInNote {
    /// The password or code was wrong.
    Wrong,
    /// The engine's per-minute limit.
    TooManyTries,
    /// Anything else.
    Failed,
}

/// What another screen (the Journal) reads the engine with: the client,
/// the link's session and the generation it belongs to. The session stays
/// in memory, shared, and is wiped when the link drops its last copy.
#[derive(Clone)]
pub struct Reader {
    /// The client for the link's address.
    pub client: Client,
    /// The link's session.
    pub session: Arc<Session>,
    /// The link's generation when this was made; see
    /// the desk's `EngineLink::read_failed`.
    pub generation: u64,
}

/// Where the link stands without a session, from the engine's public
/// status. A session that just ended stays shown as ended until the user
/// signs in again.
pub fn state_without_session(result: &Result<AuthStatus, LinkError>, ended: bool) -> LinkState {
    match result {
        Ok(status) if status.migration_blocked.is_some() => LinkState::Paused,
        Ok(status) if !status.is_setup => LinkState::NotSetUp,
        Ok(status) if status.is_locked => LinkState::AccountLocked,
        Ok(_) if ended => LinkState::SessionEnded,
        Ok(_) | Err(LinkError::SessionEnded) => LinkState::SignedOut,
        Err(LinkError::NotRunning) => LinkState::NotRunning,
        Err(LinkError::Unreadable(_)) => LinkState::Unreadable,
    }
}

/// Now, in IST.
#[must_use]
pub fn now_ist() -> IstDateTime {
    IstDateTime::from_offset(OffsetDateTime::now_utc())
}

#[cfg(test)]
mod tests;
