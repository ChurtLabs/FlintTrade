//! Muhurat notes for a supplied special session: whether it is open, when
//! after-market orders are collected, and whether the funds note applies.
//!
//! These read only the sessions the caller supplies, never the built-in
//! table, so a caller without the session's data stays closed.

use serde::{Deserialize, Serialize};

use super::minutes_of;
use super::special::{MUHURAT_2026, SpecialSession};
use super::venue::Venue;
use crate::ist::IstDateTime;

/// Minutes before the open that pre-open starts when no pre-open is given.
const PRE_OPEN_LEAD: i32 = 15;
/// Equity after-market orders close this long before pre-open.
const EQUITY_AMO_BEFORE_PRE_OPEN: i32 = 2;
/// F&O after-market orders for pre-open close this long before pre-open.
const FO_AMO_BEFORE_PRE_OPEN: i32 = 3;
/// F&O after-market orders for the normal open close this long before it.
const FO_AMO_BEFORE_NORMAL_OPEN: i32 = 4;

/// A supplied special session's state at an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoSessionState {
    /// Inside the session, both ends included.
    Open,
    /// The session is today, but not now.
    Closed,
    /// No session was supplied for today: callers stay closed.
    Absent,
}

impl FoSessionState {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Absent => "absent",
        }
    }
}

/// How far after-market order collection has got before a Muhurat open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmoStage {
    /// F&O orders for pre-open and the normal open, and equity orders, are
    /// all still collected.
    Collecting,
    /// F&O orders for pre-open have closed; the rest are still collected.
    FoPreOpenClosed,
    /// Equity orders have closed too; F&O orders for the normal open are
    /// still collected.
    EquityClosed,
    /// Every after-market order has closed; the session opens next.
    Closed,
}

impl AmoStage {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Collecting => "collecting",
            Self::FoPreOpenClosed => "fo_pre_open_closed",
            Self::EquityClosed => "equity_closed",
            Self::Closed => "closed",
        }
    }
}

/// After-market order cut-offs before a Muhurat session, in minutes past IST
/// midnight. The UI words the note from these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AmoNote {
    /// Where collection has got.
    pub stage: AmoStage,
    /// The session's normal open.
    pub open: i32,
    /// Pre-open: the published one, or 15 minutes before the open.
    pub pre_open: i32,
    /// Equity after-market orders close (2 minutes before pre-open).
    pub equity_cutoff: i32,
    /// F&O after-market orders for pre-open close (3 minutes before it).
    pub fo_pre_open_cutoff: i32,
    /// F&O after-market orders for the normal open close (4 minutes before it).
    pub fo_normal_cutoff: i32,
}

/// The supplied session for `at`'s date that applies to `venue` (`None` for
/// a venue the rules do not know, which only matches sessions for every
/// venue).
fn session_on(
    at: IstDateTime,
    sessions: &[SpecialSession],
    venue: Option<Venue>,
) -> Option<&SpecialSession> {
    sessions.iter().find(|session| {
        session.date == at.date()
            && (session.venues.is_empty() || venue.is_some_and(|v| session.venues.contains(&v)))
    })
}

fn minutes(time: time::Time) -> i32 {
    // At most 1439, so always fits.
    i32::try_from(minutes_of(time)).unwrap_or(i32::MAX)
}

/// Whether a supplied special session is open at `at` (minutes compared,
/// both ends included).
#[must_use]
pub fn fo_session_state(
    at: IstDateTime,
    sessions: &[SpecialSession],
    venue: Option<Venue>,
) -> FoSessionState {
    let Some(session) = session_on(at, sessions, venue) else {
        return FoSessionState::Absent;
    };
    let now = minutes(at.time());
    if minutes(session.open) <= now && now <= minutes(session.close) {
        FoSessionState::Open
    } else {
        FoSessionState::Closed
    }
}

/// The after-market order cut-offs for a supplied Muhurat session, before
/// it opens; `None` once it has opened, or with no session today.
#[must_use]
pub fn muhurat_amo_note(
    at: IstDateTime,
    sessions: &[SpecialSession],
    venue: Option<Venue>,
) -> Option<AmoNote> {
    let session = session_on(at, sessions, venue)?;
    let now = minutes(at.time());
    let open = minutes(session.open);
    let close = minutes(session.close);
    if now > close || (open <= now && now <= close) {
        return None;
    }
    let pre_open = session.pre_open.map_or(open - PRE_OPEN_LEAD, minutes);
    let equity_cutoff = pre_open - EQUITY_AMO_BEFORE_PRE_OPEN;
    let fo_pre_open_cutoff = pre_open - FO_AMO_BEFORE_PRE_OPEN;
    let fo_normal_cutoff = open - FO_AMO_BEFORE_NORMAL_OPEN;
    let stage = if now <= fo_pre_open_cutoff {
        AmoStage::Collecting
    } else if now <= equity_cutoff {
        AmoStage::FoPreOpenClosed
    } else if now <= fo_normal_cutoff {
        AmoStage::EquityClosed
    } else {
        AmoStage::Closed
    };
    Some(AmoNote {
        stage,
        open,
        pre_open,
        equity_cutoff,
        fo_pre_open_cutoff,
        fo_normal_cutoff,
    })
}

/// Whether the funds note applies: the supplied 8 Nov 2026 Muhurat session
/// is open. F&O credits and intraday equity profits from 6 Nov 2026 are not
/// in available funds then, because the settlement holiday holds them.
#[must_use]
pub fn muhurat_funds_note_applies(
    at: IstDateTime,
    sessions: &[SpecialSession],
    venue: Option<Venue>,
) -> bool {
    session_on(at, sessions, venue).is_some_and(|session| session.date == MUHURAT_2026)
        && fo_session_state(at, sessions, venue) == FoSessionState::Open
}
