//! What a broker says an account holds: funds, holdings, positions, orders
//! and trades, in one shape for every broker.
//!
//! Amounts and quantities are exact [`Decimal`]s; quantities are units, not
//! lots, except at Delta Exchange, where a position's [`multiplier`] says
//! what one contract is worth. A figure a broker does not give is `None`,
//! never zero. Amounts are in rupees unless a row names another currency.
//!
//! [`multiplier`]: Position::multiplier
//!
//! A list comes as a [`Book`]: the rows that could be read, and an
//! [`Unread`] for each that could not. So one odd row neither hides the
//! others nor goes missing silently. A screen shows the rows and says how
//! many are missing; anything that decides on an order must first ask
//! [`Book::is_whole`].

use rust_decimal::Decimal;
use serde::Serialize;

use crate::brokers::{OrderStatus, Validity};
use crate::codes::{Exchange, OrderType, Product, Side};

/// Something in a broker's answer that could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Unread {
    /// The row, counted from zero in the broker's answer; `None` when a
    /// whole part of the list is missing.
    pub row: Option<usize>,
    /// The field that stopped it, or the part that is missing.
    pub field: &'static str,
}

/// A list from a broker, with what could not be read of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Book<T> {
    /// The rows that could be read, in the broker's order.
    pub rows: Vec<T>,
    /// What could not.
    pub unread: Vec<Unread>,
}

impl<T> Book<T> {
    /// Whether every row was read.
    #[must_use]
    pub const fn is_whole(&self) -> bool {
        self.unread.is_empty()
    }
}

/// An account's money for trading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Funds {
    /// Free to trade with now: cash and pledged margin together.
    pub available: Decimal,
    /// The cash part of it.
    pub cash: Option<Decimal>,
    /// The part of it that comes from pledged holdings.
    pub pledged: Option<Decimal>,
    /// Margin in use.
    pub used: Option<Decimal>,
    /// The part of the margin in use that funds MTF positions.
    pub used_for_mtf: Option<Decimal>,
    /// Cash at the start of the day.
    pub opening: Option<Decimal>,
    /// Added today.
    pub added: Option<Decimal>,
    /// Withdrawn today.
    pub withdrawn: Option<Decimal>,
    /// Margin all pledged holdings give after their haircut, used or not.
    pub margin_from_pledge: Option<Decimal>,
    /// Profit not settled yet, so not free to trade with.
    pub unsettled: Option<Decimal>,
    /// The currency these are in, where it is not the rupee.
    pub currency: Option<String>,
}

/// Shares or units held for delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Holding {
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: Exchange,
    /// The broker's own key for the instrument.
    pub instrument: String,
    /// The ISIN.
    pub isin: Option<String>,
    /// How many are held, pledged ones included as the broker counts them.
    pub quantity: Decimal,
    /// Bought and not delivered yet (T+1).
    pub awaiting_delivery: Decimal,
    /// Sold or blocked today.
    pub used: Decimal,
    /// Pledged for margin.
    pub pledged: Decimal,
    /// What the broker takes off a pledged holding's value, as it gives it.
    pub haircut: Option<Decimal>,
    /// The average buying price.
    pub average_price: Option<Decimal>,
    /// The last traded price.
    pub last_price: Option<Decimal>,
    /// The previous close.
    pub close_price: Option<Decimal>,
    /// Profit or loss, as the broker works it out.
    pub pnl: Option<Decimal>,
}

/// A position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Position {
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: Exchange,
    /// The broker's own key for the instrument.
    pub instrument: String,
    /// The product.
    pub product: Product,
    /// Net units: negative when short, zero when closed today.
    pub quantity: Decimal,
    /// Units carried in from an earlier day.
    pub overnight: Option<Decimal>,
    /// The average price of the open units.
    pub average_price: Option<Decimal>,
    /// The last traded price.
    pub last_price: Option<Decimal>,
    /// What a one-rupee move is worth on one unit, where it is not one.
    pub multiplier: Option<Decimal>,
    /// Profit or loss booked.
    pub realised: Option<Decimal>,
    /// Profit or loss still open.
    pub unrealised: Option<Decimal>,
    /// Profit or loss in all, as the broker works it out.
    pub pnl: Option<Decimal>,
    /// The currency its prices and amounts are in, where it is not the rupee.
    pub currency: Option<String>,
}

/// An order of the day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrderRow {
    /// The broker's order id.
    pub order_id: String,
    /// The exchange's order id, once it has one.
    pub exchange_order_id: Option<String>,
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: Exchange,
    /// The broker's own key for the instrument.
    pub instrument: String,
    /// Buy or sell.
    pub side: Side,
    /// The product.
    pub product: Product,
    /// The order type.
    pub order_type: OrderType,
    /// How long it stays live; `None` for one FlintTrade has no name for.
    pub validity: Option<Validity>,
    /// Units ordered.
    pub quantity: Decimal,
    /// Units filled.
    pub filled: Decimal,
    /// Units still working.
    pub pending: Decimal,
    /// The limit price.
    pub price: Option<Decimal>,
    /// The trigger price.
    pub trigger_price: Option<Decimal>,
    /// The average price of the units filled.
    pub average_price: Option<Decimal>,
    /// The status; `None` when the broker's is not one FlintTrade knows, so
    /// it must be treated as possibly working.
    pub status: Option<OrderStatus>,
    /// The status in the broker's words.
    pub broker_status: String,
    /// The broker's reason, such as why it rejected the order.
    pub message: Option<String>,
    /// The tag the order was sent with.
    pub tag: Option<String>,
    /// When it was placed, as the broker writes it.
    pub placed_at: Option<String>,
}

/// A fill of the day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trade {
    /// The exchange's trade id.
    pub trade_id: String,
    /// The broker's id of the order it filled.
    pub order_id: String,
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: Exchange,
    /// The broker's own key for the instrument.
    pub instrument: String,
    /// Buy or sell.
    pub side: Side,
    /// The product.
    pub product: Product,
    /// Units filled.
    pub quantity: Decimal,
    /// The price.
    pub price: Decimal,
    /// When it filled, as the broker writes it.
    pub traded_at: Option<String>,
    /// What a move of one in the price is worth on one unit, where the broker
    /// tells it apart from one.
    pub multiplier: Option<Decimal>,
}
