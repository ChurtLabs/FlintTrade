//! NSE cash phases and the closing auction.

use serde::{Deserialize, Serialize};
use time::Date;

use super::CAS_REVISION;
use crate::ist::IstDateTime;

/// Where the NSE cash market is in its day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CashPhase {
    /// Continuous trading.
    Continuous,
    /// The closing auction session.
    Cas,
    /// Muhurat 2026 only: names outside the auction still trade.
    NonCas,
    /// Auction order matching.
    Matching,
    /// From 7 Dec 2026: between matching and the post-close session.
    Transition,
    /// The post-close session.
    PostClose,
    /// Closed.
    Closed,
}

impl CashPhase {
    /// Every phase.
    pub const ALL: &'static [Self] = &[
        Self::Continuous,
        Self::Cas,
        Self::NonCas,
        Self::Matching,
        Self::Transition,
        Self::PostClose,
        Self::Closed,
    ];

    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Continuous => "continuous",
            Self::Cas => "cas",
            Self::NonCas => "non-cas",
            Self::Matching => "matching",
            Self::Transition => "transition",
            Self::PostClose => "post-close",
            Self::Closed => "closed",
        }
    }
}

const fn hm(hour: u32, minute: u32) -> u32 {
    hour * 60 + minute
}

/// The NSE cash phase at `minutes` past IST midnight on session date `on`.
///
/// Before 7 Dec 2026: continuous 09:15–15:15, auction 15:15–15:35,
/// matching 15:35–15:50, post-close 15:50–16:00.
///
/// From 7 Dec 2026 (NSE/CMTR/77355): continuous until 15:30, auction
/// 15:30–15:40, matching 15:40–15:45, transition 15:45–15:50, post-close
/// 15:50–16:00.
///
/// The pre-open call auction (09:00–09:15) reads as closed, as it does in
/// today's Python.
#[must_use]
pub fn nse_cash_phase(minutes: u32, on: Date) -> CashPhase {
    let revised = on >= CAS_REVISION;
    let (continuous_end, cas_end, matching_end) = if revised {
        (hm(15, 30), hm(15, 40), hm(15, 45))
    } else {
        (hm(15, 15), hm(15, 35), hm(15, 50))
    };
    if (hm(9, 15)..continuous_end).contains(&minutes) {
        CashPhase::Continuous
    } else if (continuous_end..cas_end).contains(&minutes) {
        CashPhase::Cas
    } else if (cas_end..matching_end).contains(&minutes) {
        CashPhase::Matching
    } else if revised && (matching_end..hm(15, 50)).contains(&minutes) {
        CashPhase::Transition
    } else if (hm(15, 50)..hm(16, 0)).contains(&minutes) {
        CashPhase::PostClose
    } else {
        CashPhase::Closed
    }
}

/// The cash phase during the 8 Nov 2026 Muhurat session.
///
/// Continuous on auction names 14:20–15:15; the closing auction
/// 15:20–15:35; names outside the auction keep trading until 15:30, the
/// single NSE and BSE close.
#[must_use]
pub fn muhurat_equity_phase(minutes: u32) -> CashPhase {
    if (hm(14, 20)..hm(15, 15)).contains(&minutes) {
        CashPhase::Continuous
    } else if (hm(15, 20)..=hm(15, 35)).contains(&minutes) {
        CashPhase::Cas
    } else if (hm(15, 15)..=hm(15, 30)).contains(&minutes) {
        CashPhase::NonCas
    } else {
        CashPhase::Closed
    }
}

/// Whether a cash order may still enter the closing auction at `at`.
///
/// `None`: still continuous trading (or a date before 7 Dec 2026), so the
/// ordinary cash close applies. `Some(true)`: auction order entry,
/// 15:31–15:38. `Some(false)`: closed, which covers the 15:30 reference
/// minute and everything from 15:38, because order entry can stop at random
/// from then (NSE/CMTR/77355). Equity derivatives are not in this auction.
#[must_use]
pub fn cash_auction_order_entry(at: IstDateTime) -> Option<bool> {
    let current = at.time();
    if at.date() < CAS_REVISION || current < super::venue::hm(15, 30) {
        return None;
    }
    Some(current >= super::venue::hm(15, 31) && current < super::venue::hm(15, 38))
}
