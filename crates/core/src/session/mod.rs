//! Market sessions and the trading calendar.
//!
//! Every answer depends on the venue, the contract and the IST date, and
//! every function takes the instant it is asked about: nothing here reads
//! the clock. The rules were ported from the engine's Python market hours
//! and the scheduler's calendar, which now call them through
//! `flinttrade_native`; golden vectors recorded from the Python copy before
//! the cut-over pin the answers.
//!
//! Dated changes:
//!
//! - **3 Aug 2026**: the cash closing auction starts and the NFO and BFO
//!   close moves from 15:30 to 15:40.
//! - **7 Dec 2026**: NSE/CMTR/77355 and NSE/FAOP/77356 (6 Nov 2026), under
//!   SEBI circular HO/47/11/11(3)2025-MRD-POD2/I/23843/2026 (15 Oct 2026).
//!   Cash trades continuously until 15:30 with the auction 15:30–15:40;
//!   stock derivatives close at 15:45 every day, and index derivatives at
//!   15:45 except on their own expiry day, when they close at 15:30.
//! - **7 Sep 2026**: NSE's revised pre-open (FAQs on the pre-open session
//!   for the cash and F&O segments): order entry 09:00–09:10 with a random
//!   close in its last two minutes and market orders only until 09:05,
//!   matching 09:10–09:12, buffer 09:12–09:15. F&O takes only futures.
//! - **2 Nov 2026 to 12 Mar 2027**: NCO non-agri contracts trade until 23:55
//!   (NSE/COM/76446), and MCX to 23:55 (MCX circular 550/2026).
//! - **8 Nov 2026**: the Muhurat session, 14:20–15:40 for F&O and
//!   14:20–15:30 for cash, currency and MCX.
//! - **7 Dec 2026**, closing auction (NSE's FAQ on CAS 2.0): reference price
//!   15:30–15:31, order entry 15:31–15:40 with a random close in its last
//!   two minutes, and no market orders entered, changed or cancelled from
//!   15:36.
//!
//! On a weekday special session the strategy runner's window is the
//! session's own, as order admission's is.
//!
//! Venues, phases, reasons and the rest are stable codes; the UI words them.

mod calendar;
mod decision;
mod hours;
mod muhurat;
pub mod payload;
mod phase;
mod special;
mod venue;

use time::macros::date;
use time::{Date, Duration, Time};

use crate::ist::IstDateTime;

pub use calendar::{Calendar, CalendarDay, CalendarSession};
pub use decision::{
    OrderEntry, Reason, SessionDecision, admit_session, is_market_open, session_decision,
};
pub use hours::{
    Contract, FNO_CLOSE_BEFORE_AUCTION, FNO_CLOSE_BEFORE_REVISION, FNO_CLOSE_REVISED,
    FNO_EXPIRING_INDEX_CLOSE, FNO_OPEN, Instrument, MCX_AGRI_CLOSE, MCX_WINTER_2026,
    MCX_WINTER_CLOSE, NCO_NON_AGRI_WINTER_CLOSE, NCO_WINTER_2026, Underlying, authoritative_expiry,
    commodity_close, derivative_contract_close, fno_segment_close, market_hours, standard_hours,
};
pub use muhurat::{
    AmoNote, AmoStage, FoSessionState, fo_session_state, muhurat_amo_note,
    muhurat_funds_note_applies,
};
pub use phase::{
    CashPhase, cash_auction_entry, cash_auction_order_entry, muhurat_equity_phase, nse_cash_phase,
    pre_open_order_entry,
};
pub use special::{
    MUHURAT_2026, SpecialKind, SpecialSession, announced_sessions, builtin_special_sessions,
    special_session, upcoming_sessions,
};
pub use venue::{DeploySegment, RunnerSchedule, Venue};

/// First session date of the cash closing auction and the 15:40 F&O close.
pub const FNO_AUCTION_START: Date = date!(2026 - 08 - 03);

/// First session date of the revised closing auction and F&O close.
pub const CAS_REVISION: Date = date!(2026 - 12 - 07);

/// First session date of NSE's revised pre-open, the first FlintTrade
/// models.
pub const PRE_OPEN_REVISION: Date = date!(2026 - 09 - 07);

/// The instant at `time` on `on`, IST.
fn at_clock(on: Date, time: Time) -> IstDateTime {
    IstDateTime::new(on, time)
}

/// `at` moved by `by`.
fn shift(at: IstDateTime, by: Duration) -> IstDateTime {
    IstDateTime::from_offset(at.as_offset() + by)
}

/// Whole minutes past midnight; seconds are dropped.
fn minutes_of(time: Time) -> u32 {
    u32::from(time.hour()) * 60 + u32::from(time.minute())
}

/// Whether a deploy is frozen at `at` for any of `segments` (equity when
/// there are none): inside the segment's window, both ends included, or at
/// any time for a segment open around the clock.
#[must_use]
pub fn is_deploy_frozen(segments: &[DeploySegment], at: IstDateTime) -> bool {
    let current = at.time();
    let segments = if segments.is_empty() {
        &[DeploySegment::Equity][..]
    } else {
        segments
    };
    segments.iter().any(|segment| {
        let (start, end) = match segment {
            DeploySegment::Crypto => return true,
            DeploySegment::Equity => (venue::hm(9, 15), venue::hm(15, 30)),
            DeploySegment::Currency => (venue::hm(9, 0), venue::hm(17, 0)),
            DeploySegment::Mcx => (venue::hm(9, 0), venue::hm(23, 55)),
        };
        start <= current && current <= end
    })
}
