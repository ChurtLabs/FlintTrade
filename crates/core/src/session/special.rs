//! Special trading sessions, such as Muhurat Trading on Diwali.

use serde::{Deserialize, Serialize};
use time::macros::date;
use time::{Date, Time};

use super::venue::{Venue, hm};

/// What kind of special session this is. The UI names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialKind {
    /// Muhurat Trading on Diwali.
    Muhurat,
}

impl SpecialKind {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Muhurat => "muhurat",
        }
    }
}

/// A session that replaces a venue's ordinary hours on one date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecialSession {
    /// The session's date.
    pub date: Date,
    /// What kind of session it is.
    pub kind: SpecialKind,
    /// Opening time, IST.
    pub open: Time,
    /// Closing time, IST. Order entry is open up to and including it.
    pub close: Time,
    /// The venues it applies to; empty means every venue.
    pub venues: Vec<Venue>,
    /// The published pre-open, when the exchange's circular gives one. A
    /// weekend session without it stays closed until a calendar row opens it.
    pub pre_open: Option<Time>,
}

impl SpecialSession {
    /// Whether the session applies to `venue`.
    #[must_use]
    pub fn applies_to(&self, venue: Venue) -> bool {
        self.venues.is_empty() || self.venues.contains(&venue)
    }
}

/// Venues that take part in an evening Muhurat session.
const EQUITY_VENUES: &[Venue] = &[
    Venue::Nse,
    Venue::Bse,
    Venue::Nfo,
    Venue::Bfo,
    Venue::Cds,
    Venue::Bcd,
    Venue::NseIndex,
    Venue::BseIndex,
];

/// The Muhurat session on Sunday 8 Nov 2026.
pub const MUHURAT_2026: Date = date!(2026 - 11 - 08);

fn muhurat(
    date: Date,
    open: Time,
    close: Time,
    venues: &[Venue],
    pre_open: Option<Time>,
) -> SpecialSession {
    SpecialSession {
        date,
        kind: SpecialKind::Muhurat,
        open,
        close,
        venues: venues.to_vec(),
        pre_open,
    }
}

/// The special sessions FlintTrade ships with, in the order they are
/// consulted: on a date with several, the first that applies wins.
///
/// - 20 Oct 2025: the published evening window, 18:15–19:15.
/// - 8 Nov 2026: the same close split as an ordinary day. F&O runs
///   14:20–15:40; cash and the indices close at 15:30; currency and MCX
///   close at 15:30. Pre-open is 14:05 for F&O and cash.
/// - 29 Oct 2027: a projection, which does not open a weekend by itself.
#[must_use]
pub fn builtin_special_sessions() -> Vec<SpecialSession> {
    vec![
        muhurat(
            date!(2025 - 10 - 20),
            hm(18, 15),
            hm(19, 15),
            EQUITY_VENUES,
            None,
        ),
        muhurat(
            MUHURAT_2026,
            hm(14, 20),
            hm(15, 40),
            &[Venue::Nfo, Venue::Bfo],
            Some(hm(14, 5)),
        ),
        muhurat(
            MUHURAT_2026,
            hm(14, 20),
            hm(15, 30),
            &[Venue::Nse, Venue::Bse, Venue::NseIndex, Venue::BseIndex],
            Some(hm(14, 5)),
        ),
        muhurat(
            MUHURAT_2026,
            hm(14, 20),
            hm(15, 30),
            &[Venue::Cds, Venue::Mcx],
            Some(hm(14, 20)),
        ),
        muhurat(
            date!(2027 - 10 - 29),
            hm(18, 15),
            hm(19, 15),
            EQUITY_VENUES,
            None,
        ),
    ]
}

/// The first session on `on` that applies to `venue`, or the first on that
/// date at all when `venue` is `None`.
#[must_use]
pub fn special_session(
    sessions: &[SpecialSession],
    on: Date,
    venue: Option<Venue>,
) -> Option<&SpecialSession> {
    sessions
        .iter()
        .filter(|session| session.date == on)
        .find(|session| venue.is_none_or(|venue| session.applies_to(venue)))
}

/// Sessions on or after `from`, by date (ties keep table order), at most
/// `limit` of them.
#[must_use]
pub fn upcoming_sessions(
    sessions: &[SpecialSession],
    from: Date,
    limit: usize,
) -> Vec<&SpecialSession> {
    let mut upcoming: Vec<_> = sessions
        .iter()
        .filter(|session| session.date >= from)
        .collect();
    upcoming.sort_by_key(|session| session.date);
    upcoming.truncate(limit);
    upcoming
}
