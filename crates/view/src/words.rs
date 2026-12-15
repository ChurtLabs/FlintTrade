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
    /// Open interest, where a column is narrow.
    pub const OI: &str = "OI";
    /// An option's delta.
    pub const DELTA: &str = "Delta";
    /// The average price of an open position.
    pub const AVERAGE_PRICE: &str = "Avg";
    /// The net quantity of a position, signed.
    pub const NET_POSITION: &str = "Net";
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

/// Words for the native desk: its window, panels and menus.
pub mod desk {
    /// The app's name, in the window title.
    pub const APP_NAME: &str = "FlintTrade";
    /// The made-up instrument Demo trades.
    pub const DEMO_INSTRUMENT: &str = "NIFTY FUT (made-up)";
    /// The chart panel's tab.
    pub const CHART: &str = "Chart";
    /// The scalper's order panel's tab.
    pub const SCALPER: &str = "Scalper";
    /// The top bar's menu for the look of the desk.
    pub const VIEW_MENU: &str = "View";
    /// The heading over the colour themes in the View menu.
    pub const THEME: &str = "Theme";
    /// The heading over the text sizes in the View menu.
    pub const TEXT_SIZE: &str = "Text size";
    /// The chart tool that drags the chart.
    pub const TOOL_PAN: &str = "Pan";
    /// The chart tool that draws a line between two points.
    pub const TOOL_TREND_LINE: &str = "Trend line";
    /// The chart tool that draws a line across at one price.
    pub const TOOL_HORIZONTAL_LINE: &str = "Horizontal line";
    /// Removes every drawing from the chart.
    pub const CLEAR_DRAWINGS: &str = "Clear drawings";
    /// Scrolls the chart back to the newest candle.
    pub const LATEST: &str = "Latest";
    /// Frames drawn per second, beside the chart's tools.
    pub const FRAMES_PER_SECOND: &str = "fps";
    /// Closes the open position at the market.
    pub const CLOSE_POSITION: &str = "Close position";
    /// A buy that filled, in the fills list.
    pub const BOUGHT: &str = "Bought";
    /// A sell that filled, in the fills list.
    pub const SOLD: &str = "Sold";
    /// Joins a fill's quantity to its price: `Bought 75 at ₹24,010.05`.
    pub const AT: &str = "at";
    /// The order panel's footnote in Demo.
    pub const DEMO_FILLS_NOTE: &str =
        "Fills are simulated in this window only. Nothing is sent anywhere.";
    /// The lock screen's heading.
    pub const LOCKED_TITLE: &str = "Desk locked";
    /// Asks for the PIN on the lock screen.
    pub const PIN_PROMPT: &str = "Enter your 6-digit PIN to unlock the desk.";
    /// The masked PIN boxes' name for screen readers.
    pub const PIN: &str = "PIN";
    /// The button that checks the PIN.
    pub const UNLOCK: &str = "Unlock";
    /// Locks the desk now, in the top bar and the View menu.
    pub const LOCK: &str = "Lock";
    /// The Lock button's tooltip.
    pub const LOCK_DETAIL: &str =
        "Locks the desk until your PIN is entered. It also locks itself when left idle.";
    /// Shown while the PIN is being checked.
    pub const PIN_CHECKING: &str = "Checking the PIN…";
    /// A PIN that did not match.
    pub const PIN_WRONG: &str = "That PIN is not right. Try again.";
    /// Too many wrong tries; the time it lifts follows, as `10:42:07 IST`.
    pub const PIN_LOCKED_OUT: &str = "Too many wrong tries. You can try again at";
    /// Under the PIN boxes: the PIN and the lockout are FlintTrade's own.
    pub const PIN_SHARED_NOTE: &str = "This is the PIN you set in FlintTrade. \
        Wrong PINs and passwords there and here count towards the same lockout.";
    /// The account database could not be read, so the desk cannot be unlocked.
    pub const PIN_UNREADABLE: &str = "The desk could not read your PIN from the workspace, \
        so it stays locked. Close the desk and check the workspace.";
    /// The top bar, when the workspace has no PIN and the desk opens unlocked.
    pub const NOT_PIN_LOCKED: &str = "No PIN lock";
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
    fn desk_words_are_set_and_spelt_the_indian_english_way() {
        let all = [
            desk::APP_NAME,
            desk::DEMO_INSTRUMENT,
            desk::CHART,
            desk::SCALPER,
            desk::VIEW_MENU,
            desk::THEME,
            desk::TEXT_SIZE,
            desk::TOOL_PAN,
            desk::TOOL_TREND_LINE,
            desk::TOOL_HORIZONTAL_LINE,
            desk::CLEAR_DRAWINGS,
            desk::LATEST,
            desk::FRAMES_PER_SECOND,
            desk::CLOSE_POSITION,
            desk::BOUGHT,
            desk::SOLD,
            desk::AT,
            desk::DEMO_FILLS_NOTE,
            desk::LOCKED_TITLE,
            desk::PIN_PROMPT,
            desk::PIN,
            desk::UNLOCK,
            desk::LOCK,
            desk::LOCK_DETAIL,
            desk::PIN_CHECKING,
            desk::PIN_WRONG,
            desk::PIN_LOCKED_OUT,
            desk::PIN_SHARED_NOTE,
            desk::PIN_UNREADABLE,
            desk::NOT_PIN_LOCKED,
            glossary::OI,
            glossary::DELTA,
            glossary::AVERAGE_PRICE,
            glossary::NET_POSITION,
        ];
        for word in all {
            assert!(!word.is_empty());
            assert_eq!(word, word.trim());
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        let tools = [
            desk::TOOL_PAN,
            desk::TOOL_TREND_LINE,
            desk::TOOL_HORIZONTAL_LINE,
        ];
        assert!(
            tools
                .iter()
                .enumerate()
                .all(|(i, a)| !tools[i + 1..].contains(a))
        );
        // The way back to the newest candle must not read as the Live mode.
        assert_ne!(desk::LATEST, mode(Mode::Live));
        assert!(desk::DEMO_FILLS_NOTE.ends_with('.'));
    }

    #[test]
    fn pin_lock_words_read_as_one_set() {
        // Full sentences end with a full stop; the lockout line is followed
        // by a time, so it does not.
        for sentence in [
            desk::PIN_PROMPT,
            desk::LOCK_DETAIL,
            desk::PIN_WRONG,
            desk::PIN_SHARED_NOTE,
            desk::PIN_UNREADABLE,
        ] {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        assert!(!desk::PIN_LOCKED_OUT.ends_with('.'));
        assert!(desk::PIN_PROMPT.contains("6-digit"));
        // Lock and Unlock are different buttons, and neither reads as a mode.
        assert_ne!(desk::LOCK, desk::UNLOCK);
        for word in [desk::LOCK, desk::UNLOCK, desk::NOT_PIN_LOCKED] {
            for &value in Mode::ALL {
                assert_ne!(word, mode(value));
            }
        }
        // The top bar's word is short enough to sit beside the other chips.
        assert!(desk::NOT_PIN_LOCKED.chars().count() <= 16);
        // "towards", not "toward".
        assert!(desk::PIN_SHARED_NOTE.contains("towards"));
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
