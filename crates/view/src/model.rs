//! View models: what a panel draws, already in words and en-IN numbers.
//!
//! A panel takes one of these and lays it out; it never formats a number or
//! names a code itself. The desk and the web client build the same view
//! model from the same engine state, so they show the same text.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Mode, OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use serde::{Deserialize, Serialize};

use crate::{en_in, words};

/// Whether prices are arriving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feed {
    /// No broker feed is connected, so no prices arrive.
    NotConnected,
    /// A broker feed is streaming.
    Live,
    /// A broker feed is connected but quiet past the staleness limit.
    Stale,
    /// The market is closed: the last prices are kept and shown, and the
    /// feed waits for the next session.
    Closed,
}

/// The top bar: the Mode chip, the Live lock, the feed and the clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopBar {
    /// The Mode chip's word: the mode in effect, or that there is none.
    pub mode: String,
    /// The Mode chip's tooltip.
    pub mode_detail: String,
    /// Whether Live orders are locked or open.
    pub live_lock: String,
    /// Whether the market is open.
    pub market: String,
    /// Whether prices are arriving.
    pub feed: String,
    /// The IST clock, to the second.
    pub clock: String,
}

impl TopBar {
    /// The top bar for this state. `mode` is the mode in effect, if any;
    /// `live_open` is whether the Live lock is open; `market_open` comes
    /// from the core's session clock.
    #[must_use]
    pub fn new(
        mode: Option<Mode>,
        live_open: bool,
        market_open: bool,
        feed: Feed,
        now: IstDateTime,
    ) -> Self {
        Self {
            mode: mode.map_or(words::top_bar::NO_MODE, words::mode).to_owned(),
            mode_detail: mode
                .map_or(words::top_bar::NO_MODE_DETAIL, words::mode_detail)
                .to_owned(),
            live_lock: if live_open {
                words::top_bar::LIVE_OPEN
            } else {
                words::top_bar::LIVE_LOCKED
            }
            .to_owned(),
            market: if market_open {
                words::top_bar::MARKET_OPEN
            } else {
                words::top_bar::MARKET_CLOSED
            }
            .to_owned(),
            feed: match feed {
                Feed::NotConnected => words::top_bar::FEED_NONE,
                Feed::Live => words::top_bar::FEED_LIVE,
                Feed::Stale => words::top_bar::FEED_STALE,
                Feed::Closed => words::top_bar::FEED_CLOSED,
            }
            .to_owned(),
            clock: en_in::clock(now),
        }
    }
}

/// A price row in a watchlist or the ticker strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The last traded price.
    pub ltp: String,
    /// The change from the previous close, signed.
    pub change: String,
    /// The change in percent, signed.
    pub change_percent: String,
    /// Whether the change is up, down or flat, for the colour.
    pub direction: Direction,
}

/// Which way a price moved, for its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Up from the previous close.
    Up,
    /// Down from the previous close.
    Down,
    /// Unchanged, or no previous close.
    Flat,
}

impl Quote {
    /// A quote row from the last price and the previous close, both at
    /// `places` decimals. With no previous close the change is blank.
    #[must_use]
    pub fn new(symbol: &str, ltp: Decimal, previous_close: Option<Decimal>, places: u32) -> Self {
        let (change, change_percent, direction) = match previous_close {
            Some(close) if !close.is_zero() => {
                let change = ltp - close;
                let percent = change * Decimal::ONE_HUNDRED / close;
                let shown = en_in::signed(change, places);
                let direction = if shown.starts_with('+') {
                    Direction::Up
                } else if shown.starts_with('-') {
                    Direction::Down
                } else {
                    Direction::Flat
                };
                (shown, format!("{}%", en_in::signed(percent, 2)), direction)
            }
            _ => (String::new(), String::new(), Direction::Flat),
        };
        Self {
            symbol: symbol.to_owned(),
            ltp: en_in::number(ltp, places),
            change,
            change_percent,
            direction,
        }
    }
}

/// An order to confirm, as the trader sees it before placing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderTicket {
    /// The mode the order is placed in.
    pub mode: Mode,
    /// Buy or sell.
    pub side: Side,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// Lots on the order.
    pub lots: u32,
    /// Units in one lot.
    pub lot_size: u32,
    /// How the order is priced.
    pub order_type: OrderType,
    /// The limit price, for LIMIT and SL.
    pub price: Option<Decimal>,
    /// The trigger price, for SL and SL-M.
    pub trigger_price: Option<Decimal>,
    /// The product.
    pub product: Product,
}

/// The order confirmation. It always repeats the side, the lots, the price
/// and the product, whatever the panel that raised it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderConfirmation {
    /// The question: "Place this order?".
    pub title: String,
    /// Side, lots and symbol: `BUY 2 lots NIFTY26DEC24000CE`.
    pub headline: String,
    /// The quantity in units: `150 qty (2 × 75)`.
    pub quantity: String,
    /// How it is priced: `LIMIT at ₹123.45`, `SL-M, trigger ₹120.00`.
    pub price: String,
    /// The product code: `NRML`.
    pub product: String,
    /// What happens to it in this mode.
    pub mode_notice: String,
}

impl OrderConfirmation {
    /// The confirmation for `ticket`.
    #[must_use]
    pub fn new(ticket: &OrderTicket) -> Self {
        let lots = if ticket.lots == 1 { "lot" } else { "lots" };
        let units = i64::from(ticket.lots) * i64::from(ticket.lot_size);
        let rupees = |value: Decimal| en_in::rupees(value, 2);
        let mut price = words::order_type(ticket.order_type).to_owned();
        if let Some(limit) = ticket
            .price
            .filter(|_| matches!(ticket.order_type, OrderType::Limit | OrderType::StopLimit))
        {
            price.push_str(&format!(" at {}", rupees(limit)));
        }
        if let Some(trigger) = ticket.trigger_price.filter(|_| {
            matches!(
                ticket.order_type,
                OrderType::StopLimit | OrderType::StopMarket
            )
        }) {
            price.push_str(&format!(", trigger {}", rupees(trigger)));
        }
        Self {
            title: words::orders::CONFIRM.to_owned(),
            headline: format!(
                "{} {} {lots} {}",
                words::side(ticket.side),
                en_in::quantity(i64::from(ticket.lots)),
                ticket.symbol
            ),
            quantity: format!(
                "{} qty ({} × {})",
                en_in::quantity(units),
                en_in::quantity(i64::from(ticket.lots)),
                en_in::quantity(i64::from(ticket.lot_size))
            ),
            price,
            product: words::product(ticket.product).to_owned(),
            mode_notice: match ticket.mode {
                Mode::Practice => {
                    "Practice: this order fills at real prices but is not sent to your broker."
                }
                Mode::Live => "Live: this order goes to your broker after the safety checks.",
            }
            .to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use time::{Date, Month, Time};

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[test]
    fn top_bar_with_and_without_a_mode() {
        let now = IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
            Time::from_hms(10, 5, 0).expect("time"),
        );
        let bar = TopBar::new(None, false, true, Feed::NotConnected, now);
        assert_eq!(bar.mode, "No mode");
        assert!(bar.mode_detail.contains("broker"));
        assert_eq!(bar.live_lock, "Live locked");
        assert_eq!(bar.feed, "No prices");
        assert_eq!(bar.clock, "10:05:00 IST");
        let practice = TopBar::new(Some(Mode::Practice), false, true, Feed::Live, now);
        assert_eq!(practice.mode, "Practice");
        assert_eq!(practice.feed, "Prices live");
    }

    #[test]
    fn quote_rows() {
        let up = Quote::new("NIFTY", d("24123.45"), Some(d("24000")), 2);
        assert_eq!(
            (
                up.ltp.as_str(),
                up.change.as_str(),
                up.change_percent.as_str()
            ),
            ("24,123.45", "+123.45", "+0.51%")
        );
        assert_eq!(up.direction, Direction::Up);
        let flat = Quote::new("NIFTY", d("24000.001"), Some(d("24000")), 2);
        assert_eq!(flat.direction, Direction::Flat);
        assert_eq!(flat.change, "0.00");
        let none = Quote::new("NIFTY", d("1"), None, 2);
        assert_eq!(none.change, "");
    }

    #[test]
    fn confirmation_repeats_side_lots_price_and_product() {
        let ticket = OrderTicket {
            mode: Mode::Practice,
            side: Side::Sell,
            symbol: "NIFTY26DEC24000CE".to_owned(),
            lots: 2,
            lot_size: 75,
            order_type: OrderType::StopLimit,
            price: Some(d("123.4")),
            trigger_price: Some(d("120")),
            product: Product::Nrml,
        };
        let confirmation = OrderConfirmation::new(&ticket);
        assert_eq!(confirmation.headline, "SELL 2 lots NIFTY26DEC24000CE");
        assert_eq!(confirmation.quantity, "150 qty (2 × 75)");
        assert_eq!(confirmation.price, "SL at ₹123.40, trigger ₹120.00");
        assert_eq!(confirmation.product, "NRML");
        assert!(confirmation.mode_notice.starts_with("Practice:"));

        let market = OrderConfirmation::new(&OrderTicket {
            lots: 1,
            order_type: OrderType::Market,
            mode: Mode::Live,
            ..ticket
        });
        assert_eq!(market.headline, "SELL 1 lot NIFTY26DEC24000CE");
        assert_eq!(market.price, "MARKET");
    }
}
