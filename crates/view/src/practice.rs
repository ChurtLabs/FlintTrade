//! Practice on the desk: whether the engine's session may be used for
//! Practice, and the Practice account in words.
//!
//! The engine decides the mode from the session's signed claim, never from
//! what a client asks for. A client learns that claim from
//! [`OperatorStatus`] ([`crate::engine::route::OPERATOR_STATUS`]), the same
//! claim the order routes read. [`check`] says whether the desk may be in
//! Practice: signed in, the claim read in the last [`FRESH_FOR_SECONDS`],
//! and the claim exactly `practice` with Live not unlocked. Anything else,
//! an unknown claim and a failed read included, is a [`Blocked`] reason.
//!
//! The Practice account is the engine's sandbox, read through
//! [`PracticeFunds`], [`PracticePositions`] and [`PracticeOrders`]. Money
//! arrives as floats; each amount is read exactly into a decimal before it
//! is added or shown, and shown in rupees with Indian grouping. Times are
//! shown in IST.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::money;
use flinttrade_core::orders::status::OrderStatus;

use crate::en_in;
use crate::engine::{
    OperatorStatus, PracticeFunds, PracticeOrder, PracticeOrders, PracticePosition,
    PracticePositions,
};
use crate::system::Tone;
use crate::words::{self, practice as w};

/// How long a reading of the session's mode counts as current.
pub const FRESH_FOR_SECONDS: i64 = 30;

/// A reading of the session's mode is taken as made in the future by no more
/// than this, for a clock that moved a little; more is stale.
const CLOCK_SLACK_SECONDS: i64 = 5;

/// What the engine said about the session, and when the desk read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeReading {
    /// The mode the session's signed claim carries, when the engine knew it
    /// and it was one of the three codes.
    pub claim: Option<Mode>,
    /// Whether Live is unlocked on the session, when the engine knew it.
    pub live_unlocked: Option<bool>,
    /// Whether the engine's own kill switch is on, when it knew it.
    pub engine_kill_switch: Option<bool>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

impl ModeReading {
    /// The reading in `status`, read at `read_at`.
    #[must_use]
    pub fn of(status: &OperatorStatus, read_at: IstDateTime) -> Self {
        let claim = status
            .mode
            .known()
            .and_then(|code| Mode::from_code(code).ok());
        let engine_kill_switch = if status.kill_switch.status == "ok" {
            status.kill_switch.active
        } else {
            None
        };
        Self {
            claim,
            live_unlocked: status.live_unlocked.known().copied(),
            engine_kill_switch,
            read_at,
        }
    }
}

/// Why the desk may not be in Practice now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// The desk is not signed in to the engine.
    SignedOut,
    /// Signed in, and the session's mode has not been read yet, or the last
    /// read failed.
    NotRead,
    /// The last reading is older than [`FRESH_FOR_SECONDS`].
    Stale,
    /// The engine could not say which mode the session is in, or whether
    /// Live is unlocked on it.
    Unknown,
    /// The session is in another mode.
    NotPractice(Mode),
}

impl Blocked {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::SignedOut => w::BLOCKED_SIGNED_OUT,
            Self::NotRead => w::BLOCKED_NOT_READ,
            Self::Stale => w::BLOCKED_STALE,
            Self::Unknown => w::BLOCKED_UNKNOWN,
            Self::NotPractice(Mode::Demo) => w::BLOCKED_EXAMPLE,
            Self::NotPractice(Mode::Live | Mode::Practice) => w::BLOCKED_LIVE,
        }
    }
}

/// Whether the desk may be in Practice at `now`: signed in, the session's
/// mode read in the last [`FRESH_FOR_SECONDS`], and that mode exactly
/// Practice with Live known to be locked on the session.
///
/// # Errors
///
/// The [`Blocked`] reason.
pub fn check(
    signed_in: bool,
    reading: Option<&ModeReading>,
    now: IstDateTime,
) -> Result<(), Blocked> {
    if !signed_in {
        return Err(Blocked::SignedOut);
    }
    let reading = reading.ok_or(Blocked::NotRead)?;
    let age = now.unix_millis() - reading.read_at.unix_millis();
    if !(-CLOCK_SLACK_SECONDS * 1000..=FRESH_FOR_SECONDS * 1000).contains(&age) {
        return Err(Blocked::Stale);
    }
    match (reading.claim, reading.live_unlocked) {
        (Some(Mode::Practice), Some(false)) => Ok(()),
        (Some(Mode::Practice) | None, _) => Err(Blocked::Unknown),
        (Some(other), _) => Err(Blocked::NotPractice(other)),
    }
}

/// An amount the engine sent as a float, exactly; zero when it is not a
/// finite number that fits.
fn exact(value: f64) -> Decimal {
    money::exact(value).unwrap_or_default()
}

/// The tone of a P&L: good above zero, bad below, plain at zero (to the
/// paisa).
fn pnl_tone(value: Decimal) -> Tone {
    let value = value.round_dp(2);
    if value.is_zero() {
        Tone::Plain
    } else if value.is_sign_positive() {
        Tone::Good
    } else {
        Tone::Bad
    }
}

/// The Practice MTM the desk's breaker watches: realised P&L since the
/// account was last reset plus the open P&L of every open position, to the
/// paisa.
#[must_use]
pub fn mtm(funds: &PracticeFunds, positions: &PracticePositions) -> Decimal {
    let open: Decimal = positions
        .positions
        .iter()
        .map(|p| exact(p.unrealised_pnl))
        .sum();
    (exact(funds.realized_pnl) + open).round_dp(2)
}

/// One labelled figure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    /// What it is.
    pub label: &'static str,
    /// The figure, in words.
    pub value: String,
    /// How it looks.
    pub tone: Tone,
}

/// The Practice account's figures, as the safety widget lists them.
#[must_use]
pub fn figures(funds: &PracticeFunds, positions: &PracticePositions) -> Vec<Figure> {
    let open: Decimal = positions
        .positions
        .iter()
        .map(|p| exact(p.unrealised_pnl))
        .sum();
    let booked = exact(funds.realized_pnl);
    let total = mtm(funds, positions);
    let plain = |label, value: Decimal| Figure {
        label,
        value: en_in::rupees(value, 2),
        tone: Tone::Plain,
    };
    let pnl = |label, value: Decimal| Figure {
        label,
        value: en_in::signed(value, 2),
        tone: pnl_tone(value),
    };
    vec![
        plain(w::AVAILABLE, exact(funds.available_balance)),
        plain(w::USED_MARGIN, exact(funds.used_margin)),
        pnl(w::BOOKED, booked),
        pnl(w::OPEN, open),
        pnl(w::MTM, total),
    ]
}

/// The engine's own kill switch, in words, from a reading.
#[must_use]
pub fn engine_kill_switch(reading: Option<&ModeReading>) -> Figure {
    let (value, tone) = match reading.and_then(|r| r.engine_kill_switch) {
        Some(true) => (w::ENGINE_KILL_SWITCH_ON, Tone::Bad),
        Some(false) => (w::ENGINE_KILL_SWITCH_OFF, Tone::Good),
        None => (w::ENGINE_KILL_SWITCH_UNKNOWN, Tone::Warn),
    };
    Figure {
        label: w::ENGINE_KILL_SWITCH,
        value: value.to_owned(),
        tone,
    }
}

/// An open Practice position, as the Positions widget lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionRow {
    /// The symbol.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// The product.
    pub product: String,
    /// Net units, grouped the Indian way: `75`, `-1,500`.
    pub net: String,
    /// The average price, in rupees.
    pub average: String,
    /// Booked P&L, signed.
    pub realised: String,
    /// Open P&L, signed.
    pub open: String,
    /// The tone of the open P&L.
    pub tone: Tone,
    /// `Restored` or `Expired`, when either applies.
    pub note: Option<&'static str>,
}

fn position_row(p: &PracticePosition) -> PositionRow {
    let open = exact(p.unrealised_pnl);
    let note = if p.expired == Some(true) {
        Some(w::EXPIRED)
    } else if p.restored {
        Some(w::RESTORED)
    } else {
        None
    };
    PositionRow {
        symbol: p.symbol.trim().to_uppercase(),
        exchange: p.exchange.trim().to_uppercase(),
        product: p.product.trim().to_uppercase(),
        net: en_in::quantity(p.net_qty),
        average: en_in::rupees(exact(p.avg_price), 2),
        realised: en_in::signed(exact(p.realised_pnl), 2),
        open: en_in::signed(open, 2),
        tone: pnl_tone(open),
        note,
    }
}

/// The open Practice positions, in the engine's order.
#[must_use]
pub fn position_rows(positions: &PracticePositions) -> Vec<PositionRow> {
    positions.positions.iter().map(position_row).collect()
}

/// A Practice order, as the Orders widget lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderRow {
    /// When it was placed, IST: `10:41:00`; empty when unreadable.
    pub time: String,
    /// The symbol.
    pub symbol: String,
    /// BUY or SELL.
    pub side: String,
    /// Units ordered.
    pub quantity: String,
    /// MARKET, LIMIT, SL or SL-M.
    pub order_type: String,
    /// The limit price, or MARKET.
    pub price: String,
    /// The status, in words.
    pub status: &'static str,
    /// How the status looks.
    pub tone: Tone,
    /// The average fill price, once filled.
    pub filled_at: Option<String>,
}

fn order_row(o: &PracticeOrder) -> OrderRow {
    let status = OrderStatus::from_broker(&o.status, o.quantity, o.filled_qty);
    let tone = match status {
        OrderStatus::Complete => Tone::Good,
        OrderStatus::Rejected => Tone::Bad,
        OrderStatus::Cancelled | OrderStatus::Expired | OrderStatus::Unknown => Tone::Warn,
        _ => Tone::Plain,
    };
    let order_type = o.order_type.trim().to_uppercase();
    let limit = exact(o.price);
    let price = if order_type == w::MARKET || limit.is_zero() {
        w::MARKET.to_owned()
    } else {
        en_in::rupees(limit, 2)
    };
    let filled_at = o
        .avg_fill_px
        .map(exact)
        .filter(|p| p.is_sign_positive() && !p.is_zero())
        .map(|p| en_in::rupees(p, 2));
    OrderRow {
        time: crate::system::engine_time(&o.created_at)
            .map(|t| en_in::time(t.time()))
            .unwrap_or_default(),
        symbol: o.symbol.trim().to_uppercase(),
        side: o.action.trim().to_uppercase(),
        quantity: en_in::quantity(o.quantity),
        order_type,
        price,
        status: words::order_status(status),
        tone,
        filled_at,
    }
}

/// Today's Practice orders, newest first, as the engine sent them.
#[must_use]
pub fn order_rows(orders: &PracticeOrders) -> Vec<OrderRow> {
    orders.orders.iter().map(order_row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{KillSwitchSection, StatusSection};

    fn at(seconds: i64) -> IstDateTime {
        IstDateTime::from_unix_millis(1_797_310_800_000 + seconds * 1000).expect("time")
    }

    fn status(claim: Option<&str>, unlocked: Option<bool>) -> OperatorStatus {
        let section = |value: Option<String>| StatusSection {
            status: if value.is_some() { "ok" } else { "unknown" }.to_owned(),
            value,
            reason: None,
        };
        OperatorStatus {
            mode: section(claim.map(str::to_owned)),
            live_unlocked: StatusSection {
                status: if unlocked.is_some() { "ok" } else { "unknown" }.to_owned(),
                value: unlocked,
                reason: None,
            },
            kill_switch: KillSwitchSection {
                status: "ok".to_owned(),
                active: Some(false),
                reason: None,
            },
        }
    }

    #[test]
    fn practice_needs_a_fresh_practice_claim() {
        let practice = ModeReading::of(&status(Some("practice"), Some(false)), at(0));
        assert_eq!(check(true, Some(&practice), at(0)), Ok(()));
        assert_eq!(check(true, Some(&practice), at(30)), Ok(()));
        assert_eq!(check(true, Some(&practice), at(31)), Err(Blocked::Stale));
        assert_eq!(check(true, Some(&practice), at(-6)), Err(Blocked::Stale));
        assert_eq!(
            check(false, Some(&practice), at(0)),
            Err(Blocked::SignedOut)
        );
        assert_eq!(check(true, None, at(0)), Err(Blocked::NotRead));

        let live = ModeReading::of(&status(Some("live"), Some(true)), at(0));
        assert_eq!(
            check(true, Some(&live), at(0)),
            Err(Blocked::NotPractice(Mode::Live))
        );
        let example = ModeReading::of(&status(Some("explore"), Some(false)), at(0));
        assert_eq!(
            check(true, Some(&example), at(0)),
            Err(Blocked::NotPractice(Mode::Demo))
        );
        for unknown in [
            status(None, Some(false)),
            status(Some("PRACTICE "), Some(false)),
            status(Some("paper"), Some(false)),
            status(Some("practice"), None),
            status(Some("practice"), Some(true)),
        ] {
            let reading = ModeReading::of(&unknown, at(0));
            assert_eq!(check(true, Some(&reading), at(0)), Err(Blocked::Unknown));
        }
        assert!(Blocked::NotPractice(Mode::Live).words().contains("Live"));
        assert!(Blocked::Stale.words().contains("30 seconds"));
    }
}
