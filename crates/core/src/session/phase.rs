//! NSE cash phases and the closing auction.

use serde::{Deserialize, Serialize};
use time::Date;

use super::decision::OrderEntry;
use super::venue::hm as clock;
use super::{CAS_REVISION, PRE_OPEN_REVISION};
use crate::ist::IstDateTime;

/// Where the NSE cash market is in its day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CashPhase {
    /// Pre-open order entry, 09:00–09:10 with a random close in its last
    /// two minutes.
    PreOpen,
    /// Pre-open order matching and trade confirmation, 09:10–09:12.
    PreOpenMatching,
    /// Pre-open buffer, the move to continuous trading, 09:12–09:15.
    PreOpenBuffer,
    /// Continuous trading.
    Continuous,
    /// From 7 Dec 2026: the closing auction's reference price and the move
    /// from continuous trading, 15:30–15:31.
    CasReference,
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
        Self::PreOpen,
        Self::PreOpenMatching,
        Self::PreOpenBuffer,
        Self::Continuous,
        Self::CasReference,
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
            Self::PreOpen => "pre-open",
            Self::PreOpenMatching => "pre-open-matching",
            Self::PreOpenBuffer => "pre-open-buffer",
            Self::Continuous => "continuous",
            Self::CasReference => "cas-reference",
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
/// From 7 Dec 2026 (NSE/CMTR/77355; NSE's FAQ on CAS 2.0, Q12):
/// continuous until 15:30, the reference price 15:30–15:31, auction order
/// entry 15:31–15:40, matching 15:40–15:45, transition 15:45–15:50,
/// post-close 15:50–16:00.
///
/// From 7 Sep 2026 (NSE's FAQ on the pre-open session, Q2): pre-open order
/// entry 09:00–09:10, matching 09:10–09:12, buffer 09:12–09:15. Before
/// that date 09:00–09:15 reads as closed, as it does in today's Python.
#[must_use]
pub fn nse_cash_phase(minutes: u32, on: Date) -> CashPhase {
    let revised = on >= CAS_REVISION;
    let (continuous_end, cas_start, cas_end, matching_end) = if revised {
        (hm(15, 30), hm(15, 31), hm(15, 40), hm(15, 45))
    } else {
        (hm(15, 15), hm(15, 15), hm(15, 35), hm(15, 50))
    };
    if on >= PRE_OPEN_REVISION && (hm(9, 0)..hm(9, 15)).contains(&minutes) {
        if minutes < hm(9, 10) {
            CashPhase::PreOpen
        } else if minutes < hm(9, 12) {
            CashPhase::PreOpenMatching
        } else {
            CashPhase::PreOpenBuffer
        }
    } else if (hm(9, 15)..continuous_end).contains(&minutes) {
        CashPhase::Continuous
    } else if (continuous_end..cas_start).contains(&minutes) {
        CashPhase::CasReference
    } else if (cas_start..cas_end).contains(&minutes) {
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

/// Whether a cash order of any type may still enter the closing auction at
/// `at`; [`cash_auction_entry`] says which types.
///
/// `None`: still continuous trading (or a date before 7 Dec 2026), so the
/// ordinary cash close applies. `Some(true)`: auction order entry,
/// 15:31–15:38 (limit orders only from 15:36). `Some(false)`: closed, which covers the 15:30 reference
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

/// Order entry in the pre-open at `at`, for every cash security and for a
/// contract the exchange takes in the F&O pre-open.
///
/// `None` outside 09:00–09:15, or before 7 Sep 2026: the ordinary rules
/// apply. From 7 Sep 2026 (NSE's FAQs on the pre-open session for the cash
/// and F&O segments, Q2): [`OrderEntry::PreOpen`] (market and limit orders)
/// 09:00–09:05, [`OrderEntry::LimitOnly`] 09:05–09:08, and
/// [`OrderEntry::Closed`] from 09:08, because order entry can stop at random
/// in the last two minutes before 09:10, and through matching and the
/// buffer until 09:15.
#[must_use]
pub fn pre_open_order_entry(at: IstDateTime) -> Option<OrderEntry> {
    let current = at.time();
    if at.date() < PRE_OPEN_REVISION || current < clock(9, 0) || current >= clock(9, 15) {
        return None;
    }
    Some(if current < clock(9, 5) {
        OrderEntry::PreOpen
    } else if current < clock(9, 8) {
        OrderEntry::LimitOnly
    } else {
        OrderEntry::Closed
    })
}

/// Order entry in the cash closing auction at `at`.
///
/// `None`: still continuous trading, or a date before 7 Dec 2026. From
/// 7 Dec 2026 (NSE/CMTR/77355; NSE's FAQ on CAS 2.0, Q12, Q49 and Q57):
/// [`OrderEntry::Closed`] for the 15:30 reference minute,
/// [`OrderEntry::AuctionEntry`] (market and limit orders) 15:31–15:36,
/// [`OrderEntry::LimitOnly`] 15:36–15:38, because market orders cannot be
/// entered, changed or cancelled from 15:36, and [`OrderEntry::Closed`] from
/// 15:38, because order entry can stop at random in the last two minutes
/// before 15:40. Equity derivatives are not in this auction.
#[must_use]
pub fn cash_auction_entry(at: IstDateTime) -> Option<OrderEntry> {
    let open = cash_auction_order_entry(at)?;
    Some(if !open {
        OrderEntry::Closed
    } else if at.time() < clock(15, 36) {
        OrderEntry::AuctionEntry
    } else {
        OrderEntry::LimitOnly
    })
}
