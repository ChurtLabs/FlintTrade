//! What a strategy may ask for, and what becomes of it.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::ist::IstDateTime;

/// How much to trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantity {
    /// Units: shares, or units of the underlying. Must be whole lots of the
    /// day.
    Units(u64),
    /// Lots, of the size in force on the day the order reaches the market.
    Lots(u64),
}

/// How long an order waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    /// Until the end of the first day it is in the market.
    Day,
    /// Until it fills or is cancelled.
    UntilCancelled,
}

/// One order. The product is the run's, not the order's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// The strategy's own name for it, used once in a run.
    pub id: String,
    /// Buy or sell.
    pub side: Side,
    /// How much.
    pub quantity: Quantity,
    /// Market, limit, stop or stop-limit.
    pub order_type: OrderType,
    /// The limit price, for a limit or a stop-limit order.
    pub price: Option<Decimal>,
    /// The trigger price, for a stop or a stop-limit order.
    pub trigger: Option<Decimal>,
    /// Whether it may only make the position smaller.
    pub reduce_only: bool,
    /// How long it waits.
    pub validity: Validity,
    /// A stop that starts working the moment this order fills.
    pub stop: Option<Decimal>,
    /// A target that starts working the moment this order fills. It and the
    /// stop cancel each other.
    pub target: Option<Decimal>,
}

impl Order {
    /// An order at the market.
    #[must_use]
    pub fn market(id: &str, side: Side, quantity: Quantity) -> Self {
        Self {
            id: id.to_owned(),
            side,
            quantity,
            order_type: OrderType::Market,
            price: None,
            trigger: None,
            reduce_only: false,
            validity: Validity::Day,
            stop: None,
            target: None,
        }
    }

    /// An order at `price` or better.
    #[must_use]
    pub fn limit(id: &str, side: Side, quantity: Quantity, price: Decimal) -> Self {
        Self {
            order_type: OrderType::Limit,
            price: Some(price),
            ..Self::market(id, side, quantity)
        }
    }

    /// A market order that waits for `trigger`.
    #[must_use]
    pub fn stop(id: &str, side: Side, quantity: Quantity, trigger: Decimal) -> Self {
        Self {
            order_type: OrderType::StopMarket,
            trigger: Some(trigger),
            ..Self::market(id, side, quantity)
        }
    }

    /// A limit order that waits for `trigger`.
    #[must_use]
    pub fn stop_limit(
        id: &str,
        side: Side,
        quantity: Quantity,
        trigger: Decimal,
        price: Decimal,
    ) -> Self {
        Self {
            order_type: OrderType::StopLimit,
            price: Some(price),
            trigger: Some(trigger),
            ..Self::market(id, side, quantity)
        }
    }
}

/// What a strategy asks for after a candle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Place an order.
    Place(Order),
    /// Close the whole position at the market, under this order id.
    Close(String),
    /// Cancel the order with this id. An attached stop or target is
    /// `<id>:stop` or `<id>:target`.
    Cancel(String),
    /// Cancel every waiting order.
    CancelAll,
}

/// Why an order was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The id was used before in this run.
    RepeatedId,
    /// The quantity is zero.
    NoQuantity,
    /// A price the order type needs is missing, or one is not a price this
    /// contract can trade at.
    BadPrice,
    /// A price is not a whole number of ticks.
    OffTick,
    /// The stop or the target is on the wrong side of the entry.
    BadStop,
    /// The quantity is not whole lots of the day's size.
    PartLot,
    /// No lot size is known for the day.
    NoLotSize,
    /// It may only close, and there is nothing to close.
    NothingToClose,
    /// It would sell shares for delivery that are not held.
    ShortDelivery,
    /// The capital does not cover it.
    NotEnoughMoney,
    /// It was made before the first day this run may trade.
    NotYet,
    /// It reached the market after the intraday square-off time.
    AfterSquareOff,
}

impl Refusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::RepeatedId => "repeated_id",
            Self::NoQuantity => "no_quantity",
            Self::BadPrice => "bad_price",
            Self::OffTick => "off_tick",
            Self::BadStop => "bad_stop",
            Self::PartLot => "part_lot",
            Self::NoLotSize => "no_lot_size",
            Self::NothingToClose => "nothing_to_close",
            Self::ShortDelivery => "short_delivery",
            Self::NotEnoughMoney => "not_enough_money",
            Self::NotYet => "not_yet",
            Self::AfterSquareOff => "after_square_off",
        }
    }
}

/// Where an order has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderState {
    /// Accepted, and waiting for a later candle.
    Waiting,
    /// Filled in full: these units at this price.
    Filled {
        /// Units traded.
        units: u64,
        /// The price, slippage included.
        price: Decimal,
    },
    /// Cancelled by the strategy, or because its position closed.
    Cancelled,
    /// Its day ended.
    Lapsed,
    /// Refused.
    Refused(Refusal),
}

/// One change to one order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// The order.
    pub id: String,
    /// When.
    pub at: IstDateTime,
    /// What it became.
    pub state: OrderState,
}
