//! Order admission: whether a venue takes orders at an instant, and why.

use serde::{Deserialize, Serialize};
use time::{Date, Time, Weekday};

use super::calendar::Calendar;
use super::hours::{FNO_OPEN, Instrument, commodity_close, derivative_contract_close};
use super::phase::{
    CashPhase, cash_auction_entry, muhurat_equity_phase, nse_cash_phase, pre_open_order_entry,
};
use super::special::{MUHURAT_2026, SpecialSession, special_session};
use super::venue::{Venue, hm};
use super::{at_clock, minutes_of};
use crate::ist::IstDateTime;

/// Whether orders are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderEntry {
    /// Orders are taken.
    Open,
    /// Pre-open order entry: market and limit orders.
    PreOpen,
    /// Cash closing-auction order entry: market and limit orders.
    AuctionEntry,
    /// Pre-open or closing-auction order entry for limit orders only; a
    /// market order cannot be entered, changed or cancelled.
    LimitOnly,
    /// No orders.
    Closed,
}

impl OrderEntry {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::PreOpen => "pre_open",
            Self::AuctionEntry => "auction_entry",
            Self::LimitOnly => "limit_only",
            Self::Closed => "closed",
        }
    }

    /// Some order is taken: open, the pre-open or the closing auction.
    #[must_use]
    pub const fn accepts_orders(self) -> bool {
        !matches!(self, Self::Closed)
    }

    /// A market order may be entered, changed or cancelled.
    #[must_use]
    pub const fn accepts_market_orders(self) -> bool {
        matches!(self, Self::Open | Self::PreOpen | Self::AuctionEntry)
    }
}

/// Why a decision came out the way it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The venue trades around the clock.
    AlwaysOpen,
    /// An index segment: quotes only, never orders.
    QuoteOnly,
    /// The venue is not one the session rules know.
    UnknownExchange,
    /// Inside a special session.
    SpecialSession,
    /// Inside ordinary hours.
    WithinHours,
    /// Pre-open order entry.
    PreOpen,
    /// Pre-open order entry has closed: matching and the buffer before the
    /// open.
    PreOpenClosed,
    /// Outside the hours that apply.
    OutsideHours,
    /// Cash closing-auction order entry.
    AuctionEntry,
    /// Cash auction order entry has closed.
    AuctionClosed,
    /// A derivatives contract whose expiry is unknown or not confirmed.
    UnknownExpiry,
    /// A Saturday or Sunday with no session.
    Weekend,
    /// An exchange holiday.
    Holiday,
    /// Before the day's session opens.
    BeforeOpen,
    /// After the day's session closes.
    AfterClose,
}

impl Reason {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::AlwaysOpen => "always_open",
            Self::QuoteOnly => "quote_only",
            Self::UnknownExchange => "unknown_exchange",
            Self::SpecialSession => "special_session",
            Self::WithinHours => "within_hours",
            Self::PreOpen => "pre_open",
            Self::PreOpenClosed => "pre_open_closed",
            Self::OutsideHours => "outside_hours",
            Self::AuctionEntry => "auction_entry",
            Self::AuctionClosed => "auction_closed",
            Self::UnknownExpiry => "unknown_expiry",
            Self::Weekend => "weekend",
            Self::Holiday => "holiday",
            Self::BeforeOpen => "before_open",
            Self::AfterClose => "after_close",
        }
    }
}

/// The admission answer for one venue at one instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDecision {
    /// The cash phase for NSE and BSE (and, on a special session, any venue
    /// after [`admit_session`]); `None` for any other venue.
    pub phase: Option<CashPhase>,
    /// Whether orders are taken.
    pub order_entry: OrderEntry,
    /// The first instant orders are no longer taken in the ordinary way.
    pub order_close: Option<IstDateTime>,
    /// The intraday square-off instant the strategy runner uses.
    pub square_off: Option<IstDateTime>,
    /// Why.
    pub reason: Reason,
}

impl SessionDecision {
    const fn fixed(order_entry: OrderEntry, reason: Reason) -> Self {
        Self {
            phase: None,
            order_entry,
            order_close: None,
            square_off: None,
            reason,
        }
    }

    /// The answer for a venue the session rules do not know: closed.
    pub const UNKNOWN_EXCHANGE: Self = Self::fixed(OrderEntry::Closed, Reason::UnknownExchange);
}

pub(super) fn is_weekend(day: Date) -> bool {
    matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday)
}

fn cash_phase(day: Date, current: Time, special: Option<&SpecialSession>) -> CashPhase {
    if special.is_some() && day == MUHURAT_2026 {
        muhurat_equity_phase(minutes_of(current))
    } else {
        nse_cash_phase(minutes_of(current), day)
    }
}

/// The answer inside the pre-open: entry with its reason, or closed.
const fn pre_open(entry: OrderEntry) -> (OrderEntry, Reason) {
    match entry {
        OrderEntry::Closed => (OrderEntry::Closed, Reason::PreOpenClosed),
        entry => (entry, Reason::PreOpen),
    }
}

fn window(open: Time, close: Time, current: Time, inclusive: bool) -> bool {
    open <= current
        && if inclusive {
            current <= close
        } else {
            current < close
        }
}

/// The runner's square-off: that day's close less the venue's usual lead.
fn square_off_instant(
    calendar: &Calendar,
    venue: Venue,
    day: Date,
    instrument: &Instrument<'_>,
    apply_special: bool,
    special: Option<&SpecialSession>,
) -> Option<IstDateTime> {
    let schedule = venue.runner_schedule();
    if schedule.always_open {
        return None;
    }
    let close = if venue.is_equity_derivatives() {
        derivative_contract_close(calendar.specials(), venue, day, instrument, apply_special)?
    } else if let Some(special) = special {
        special.close
    } else {
        commodity_close(venue, day, instrument.contract).unwrap_or(schedule.close)
    };
    Some(super::shift(
        at_clock(day, close),
        -schedule.square_off_lead(),
    ))
}

/// The admission answer for `venue` at `at`, before holidays.
///
/// This owns the clock, the cash phase, the order close and the square-off
/// instant; [`admit_session`] adds weekends and holidays from the calendar.
/// Special sessions come from `calendar` unless `apply_special` is false.
#[must_use]
pub fn session_decision(
    calendar: &Calendar,
    venue: Venue,
    at: IstDateTime,
    instrument: &Instrument<'_>,
    apply_special: bool,
) -> SessionDecision {
    let day = at.date();
    let current = at.time();
    let special = if apply_special {
        special_session(calendar.specials(), day, Some(venue))
    } else {
        None
    };

    if venue == Venue::Delta {
        return SessionDecision::fixed(OrderEntry::Open, Reason::AlwaysOpen);
    }
    if venue.is_quote_only() {
        return SessionDecision::fixed(OrderEntry::Closed, Reason::QuoteOnly);
    }

    let phase = venue.is_cash().then(|| cash_phase(day, current, special));
    let open_or = |inside: bool, reason: Reason| {
        if inside {
            (OrderEntry::Open, reason)
        } else {
            (OrderEntry::Closed, Reason::OutsideHours)
        }
    };

    let (order_close, (order_entry, reason)) = match special {
        Some(special) if !venue.is_equity_derivatives() => (
            Some(at_clock(day, special.close)),
            open_or(
                window(special.open, special.close, current, true),
                Reason::SpecialSession,
            ),
        ),
        _ if venue.is_cash() => {
            let entry = if let Some(entry) = pre_open_order_entry(at) {
                pre_open(entry)
            } else {
                match cash_auction_entry(at) {
                    Some(OrderEntry::Closed) => (OrderEntry::Closed, Reason::AuctionClosed),
                    Some(entry) => (entry, Reason::AuctionEntry),
                    None => open_or(
                        window(hm(9, 15), hm(15, 30), current, false),
                        Reason::WithinHours,
                    ),
                }
            };
            (Some(at_clock(day, hm(15, 30))), entry)
        }
        _ if venue.is_equity_derivatives() => {
            match derivative_contract_close(
                calendar.specials(),
                venue,
                day,
                instrument,
                apply_special,
            ) {
                None => (None, (OrderEntry::Closed, Reason::UnknownExpiry)),
                Some(close) => {
                    let entry = match special {
                        Some(special) => open_or(
                            window(special.open, special.close, current, true),
                            Reason::SpecialSession,
                        ),
                        None => match pre_open_order_entry(at) {
                            Some(entry) if instrument.pre_open => pre_open(entry),
                            _ => open_or(
                                window(FNO_OPEN, close, current, false),
                                Reason::WithinHours,
                            ),
                        },
                    };
                    (Some(at_clock(day, close)), entry)
                }
            }
        }
        _ => match venue.gate_hours() {
            Some((open, close)) => {
                let close = commodity_close(venue, day, instrument.contract).unwrap_or(close);
                (
                    Some(at_clock(day, close)),
                    open_or(window(open, close, current, false), Reason::WithinHours),
                )
            }
            None => return SessionDecision::UNKNOWN_EXCHANGE,
        },
    };

    SessionDecision {
        phase,
        order_entry,
        order_close,
        square_off: square_off_instant(calendar, venue, day, instrument, apply_special, special),
        reason,
    }
}

/// The admission answer with weekends and holidays applied.
///
/// A weekend or holiday with no session closes the day: order entry and
/// the phase are closed and there is no order close (the square-off is kept
/// as the runner would compute it). Outside the hours of a live session the
/// reason says whether it is before the open or after the close. On a
/// special session a venue with no cash phase reads as continuous while
/// orders are taken, closed otherwise.
#[must_use]
pub fn admit_session(
    calendar: &Calendar,
    venue: Venue,
    at: IstDateTime,
    instrument: &Instrument<'_>,
) -> SessionDecision {
    let decision = session_decision(calendar, venue, at, instrument, true);
    if matches!(
        decision.reason,
        Reason::QuoteOnly | Reason::AlwaysOpen | Reason::UnknownExchange
    ) {
        return decision;
    }
    let day = at.date();
    let exit = Instrument {
        risk_increasing: false,
        ..*instrument
    };
    let Some((open, _close)) = calendar.market_session(venue, day, &exit) else {
        return SessionDecision {
            phase: Some(CashPhase::Closed),
            order_entry: OrderEntry::Closed,
            order_close: None,
            reason: if is_weekend(day) {
                Reason::Weekend
            } else {
                Reason::Holiday
            },
            ..decision
        };
    };
    let mut admitted = decision;
    if decision.order_entry == OrderEntry::Closed
        && matches!(
            decision.reason,
            Reason::OutsideHours | Reason::AuctionClosed
        )
    {
        admitted.reason = if at.time() < open {
            Reason::BeforeOpen
        } else {
            Reason::AfterClose
        };
    }
    if admitted.phase.is_none() && special_session(calendar.specials(), day, Some(venue)).is_some()
    {
        admitted.phase = Some(if decision.order_entry.accepts_orders() {
            CashPhase::Continuous
        } else {
            CashPhase::Closed
        });
    }
    admitted
}

/// Whether `venue` takes a new order at `at`: never for a quote-only
/// segment, always for Delta, otherwise when [`admit_session`] opens order
/// entry (closing-auction entry included).
#[must_use]
pub fn is_market_open(
    calendar: &Calendar,
    venue: Venue,
    at: IstDateTime,
    instrument: &Instrument<'_>,
) -> bool {
    if venue.is_quote_only() {
        return false;
    }
    if venue == Venue::Delta {
        return true;
    }
    admit_session(calendar, venue, at, instrument)
        .order_entry
        .accepts_orders()
}
