//! Every English word the app shows for a code, in one place.
//!
//! FlintTrade has one language, Indian English, so these are constants and
//! not message files. Keeping them in one module means a translation layer
//! could still be added later without touching a panel. Each function
//! matches every variant, so a new code cannot reach the screen unnamed.
//!
//! Trading fields use the terms Indian traders use: BUY and SELL, the
//! product codes MIS, CNC, NRML and MTF, and the order types MARKET, LIMIT,
//! SL and SL-M are shown as the exchange writes them. The longer names are
//! for tooltips and settings, never in place of the code on an order.

use flinttrade_core::codes::{Exchange, Mode, OptionKind, OrderType, Product, Side};
use flinttrade_core::orders::status::OrderStatus;

use crate::theme::{LinkColour, TextSize, ThemeId};

/// The Mode chip's word.
#[must_use]
pub const fn mode(value: Mode) -> &'static str {
    match value {
        Mode::Demo => "Demo",
        Mode::Practice => "Practice",
        Mode::Live => "Live",
    }
}

/// One line on what a mode does, for the Mode chip's tooltip.
#[must_use]
pub const fn mode_detail(value: Mode) -> &'static str {
    match value {
        Mode::Demo => "Made-up market data. Orders are simulated and reach no broker.",
        Mode::Practice => {
            "Real market data from your broker. Orders fill at real prices but are not sent."
        }
        Mode::Live => "Real orders through the safety checks to your broker.",
    }
}

/// The side, as written on an order: BUY or SELL.
#[must_use]
pub const fn side(value: Side) -> &'static str {
    match value {
        Side::Buy => "BUY",
        Side::Sell => "SELL",
    }
}

/// The order type, as the exchange writes it.
#[must_use]
pub const fn order_type(value: OrderType) -> &'static str {
    match value {
        OrderType::Market => "MARKET",
        OrderType::Limit => "LIMIT",
        OrderType::StopLimit => "SL",
        OrderType::StopMarket => "SL-M",
    }
}

/// The order type's longer name, for tooltips.
#[must_use]
pub const fn order_type_detail(value: OrderType) -> &'static str {
    match value {
        OrderType::Market => "Market",
        OrderType::Limit => "Limit",
        OrderType::StopLimit => "Stop-loss limit",
        OrderType::StopMarket => "Stop-loss market",
    }
}

/// The product code, as written on an order.
#[must_use]
pub const fn product(value: Product) -> &'static str {
    match value {
        Product::Mis => "MIS",
        Product::Cnc => "CNC",
        Product::Nrml => "NRML",
        Product::Mtf => "MTF",
    }
}

/// The product's longer name, for tooltips.
#[must_use]
pub const fn product_detail(value: Product) -> &'static str {
    match value {
        Product::Mis => "Intraday",
        Product::Cnc => "Delivery",
        Product::Nrml => "Carry forward",
        Product::Mtf => "Margin trading",
    }
}

/// Call or put, as written in a symbol: CE or PE.
#[must_use]
pub const fn option_kind(value: OptionKind) -> &'static str {
    match value {
        OptionKind::Call => "CE",
        OptionKind::Put => "PE",
    }
}

/// Call or put in words, for column headings.
#[must_use]
pub const fn option_kind_detail(value: OptionKind) -> &'static str {
    match value {
        OptionKind::Call => "Call",
        OptionKind::Put => "Put",
    }
}

/// The exchange segment, as written: NSE, NFO and so on.
#[must_use]
pub const fn exchange(value: Exchange) -> &'static str {
    value.code()
}

/// Where an order stands, in words.
#[must_use]
pub const fn order_status(value: OrderStatus) -> &'static str {
    match value {
        OrderStatus::Open => "Open",
        OrderStatus::TriggerPending => "Trigger pending",
        OrderStatus::Triggered => "Triggered",
        OrderStatus::PartiallyFilled => "Part filled",
        OrderStatus::Complete => "Complete",
        OrderStatus::CancelPending => "Cancel pending",
        OrderStatus::Cancelled => "Cancelled",
        OrderStatus::Closed => "Closed",
        OrderStatus::DeliveryAwaited => "Delivery awaited",
        OrderStatus::ModificationPending => "Change pending",
        OrderStatus::Expired => "Expired",
        OrderStatus::Rejected => "Rejected",
        OrderStatus::Unknown => "Unknown",
    }
}

/// A colour theme's name, as the theme picker shows it.
#[must_use]
pub const fn theme(value: ThemeId) -> &'static str {
    match value {
        ThemeId::Matte => "Matte",
        ThemeId::Glass => "Glass",
        ThemeId::Dark => "Dark",
        ThemeId::PnlBased => "P&L based",
        ThemeId::Light => "Light",
    }
}

/// A text size's name, as the size setting shows it.
#[must_use]
pub const fn text_size(value: TextSize) -> &'static str {
    match value {
        TextSize::Compact => "Compact",
        TextSize::Dense => "Dense",
        TextSize::Standard => "Standard",
        TextSize::Comfortable => "Comfortable",
        TextSize::Relaxed => "Relaxed",
        TextSize::Spacious => "Spacious",
    }
}

/// A link colour's name, as the link menu shows it.
#[must_use]
pub const fn link_colour(value: LinkColour) -> &'static str {
    match value {
        LinkColour::Blue => "Blue",
        LinkColour::Orange => "Orange",
        LinkColour::Purple => "Purple",
        LinkColour::Green => "Green",
        LinkColour::Yellow => "Yellow",
        LinkColour::Unlinked => "Not linked",
    }
}

/// The trading glossary: one spelling for each term, on every panel.
pub mod glossary {
    /// The price at which an option can be exercised.
    pub const STRIKE: &str = "Strike";
    /// The table of strikes with their calls and puts.
    pub const OPTION_CHAIN: &str = "Option chain";
    /// An order that exits a position at a set price.
    pub const STOP_LOSS: &str = "Stop-loss";
    /// Money set aside to hold a position.
    pub const MARGIN: &str = "Margin";
    /// Profit and loss.
    pub const PNL: &str = "P&L";
    /// Marked-to-market profit and loss.
    pub const MTM: &str = "MTM";
    /// Contracts open in the market.
    pub const OPEN_INTEREST: &str = "Open interest";
    /// Last traded price.
    pub const LTP: &str = "LTP";
    /// Implied volatility.
    pub const IV: &str = "IV";
    /// The number of contracts in one lot.
    pub const LOT_SIZE: &str = "Lot size";
    /// Lots on an order.
    pub const LOTS: &str = "Lots";
    /// Quantity in units.
    pub const QUANTITY: &str = "Qty";
    /// The price an order asks for.
    pub const PRICE: &str = "Price";
    /// The price that sets off a stop-loss.
    pub const TRIGGER_PRICE: &str = "Trigger price";
    /// The expiry date of a contract.
    pub const EXPIRY: &str = "Expiry";
    /// Futures price less spot.
    pub const BASIS: &str = "Basis";
}

/// Words for the top bar.
pub mod top_bar {
    /// Shown beside the Mode chip while Live orders are locked.
    pub const LIVE_LOCKED: &str = "Live locked";
    /// Shown beside the Mode chip once Live orders are open.
    pub const LIVE_OPEN: &str = "Live open";
    /// The market is open for trading.
    pub const MARKET_OPEN: &str = "Market open";
    /// The market is closed.
    pub const MARKET_CLOSED: &str = "Market closed";
    /// Prices are streaming.
    pub const FEED_LIVE: &str = "Prices live";
    /// Prices have stopped arriving.
    pub const FEED_STALE: &str = "Prices stale";
    /// No feed is connected, as in Demo.
    pub const FEED_SIMULATED: &str = "Simulated prices";
}

/// Words for order outcomes.
pub mod orders {
    /// An order in Demo or Practice that filled in the simulator.
    pub const SIMULATED_FILL: &str = "Simulated order filled. No order was sent to a broker.";
    /// An order the safety checks refused.
    pub const REFUSED: &str = "Order refused";
    /// Asks before an order is placed.
    pub const CONFIRM: &str = "Place this order?";
    /// The button that places it.
    pub const PLACE: &str = "Place order";
    /// The button that backs out.
    pub const CANCEL: &str = "Cancel";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_setting_has_a_distinct_name() {
        let names: Vec<&str> = ThemeId::ALL.iter().map(|&v| theme(v)).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        let names: Vec<&str> = TextSize::ALL.iter().map(|&v| text_size(v)).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        let names: Vec<&str> = LinkColour::ALL.iter().map(|&v| link_colour(v)).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
    }

    #[test]
    fn trading_codes_show_as_the_exchange_writes_them() {
        for &value in Side::ALL {
            assert_eq!(side(value), value.code());
        }
        for &value in OrderType::ALL {
            assert_eq!(order_type(value), value.code());
        }
        for &value in Product::ALL {
            assert_eq!(product(value), value.code());
        }
        for &value in OptionKind::ALL {
            assert_eq!(option_kind(value), value.code());
        }
    }

    #[test]
    fn every_status_and_mode_has_a_word() {
        for &value in OrderStatus::ALL {
            assert!(!order_status(value).is_empty());
        }
        for &value in Mode::ALL {
            assert!(!mode(value).is_empty());
            assert!(mode_detail(value).ends_with('.'));
        }
    }
}
