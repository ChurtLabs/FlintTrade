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
use flinttrade_core::options::chain::analytics::{Direction, OiSignal};
use flinttrade_core::options::chain::positioning::PcrSentiment;
use flinttrade_core::options::forward::ForwardSource;
use flinttrade_core::options::implied::NoIv;
use flinttrade_core::orders::status::OrderStatus;
use flinttrade_core::scan::condition::{Indicator, Operator};

use crate::theme::{InterfaceFace, LinkColour, MoveColours, NumbersFace, TextSize, ThemeId};

pub mod ai_models;
pub mod helper;

/// The Mode chip's word.
#[must_use]
pub const fn mode(value: Mode) -> &'static str {
    match value {
        Mode::Practice => "Practice",
        Mode::Live => "Live",
    }
}

/// One line on what a mode does, for the Mode chip's tooltip.
#[must_use]
pub const fn mode_detail(value: Mode) -> &'static str {
    match value {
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

/// The colours of a rise and a fall, as the Appearance settings name them.
#[must_use]
pub const fn move_colours(value: MoveColours) -> &'static str {
    match value {
        MoveColours::GreenRed => "Green and red",
        MoveColours::BlueOrange => "Blue and orange",
    }
}

/// An interface typeface's name, as the Appearance settings show it.
#[must_use]
pub const fn interface_face(value: InterfaceFace) -> &'static str {
    match value {
        InterfaceFace::Barlow => "Barlow",
        InterfaceFace::System => "System font",
    }
}

/// A numbers typeface's name, as the Appearance settings show it.
#[must_use]
pub const fn numbers_face(value: NumbersFace) -> &'static str {
    match value {
        NumbersFace::Barlow => "Barlow",
        NumbersFace::GeistMono => "Geist Mono",
        NumbersFace::SystemMono => "System monospace",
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
    /// No broker feed is connected.
    pub const FEED_NONE: &str = "No prices";
    /// The market is closed: the last prices stay on the desk.
    pub const FEED_CLOSED: &str = "Last prices";
    /// The Mode chip's word while no mode is in effect.
    pub const NO_MODE: &str = "No mode";
    /// The Mode chip's tooltip while no mode is in effect.
    pub const NO_MODE_DETAIL: &str = "Practice and Live both need a connected broker. \
        Sign in to the engine and connect a broker in Brokers, then choose Practice here.";
}

/// Words for the desk's live prices, which the engine streams from the
/// user's broker.
pub mod prices {
    /// The notice heading when live prices start.
    pub const STARTED: &str = "Live prices";
    /// The notice text when live prices start.
    pub const STARTED_DETAIL: &str =
        "Prices from your broker now reach the chart and the watchlists.";
    /// The notice heading when live prices stop.
    pub const STOPPED: &str = "Live prices stopped";
    /// The broker sign-in ran out, as most do early every morning.
    pub const SIGN_IN_AGAIN: &str =
        "Your broker sign-in has ended. Sign in again in Brokers to get live prices.";
    /// Only a broker no Indian price comes from is connected.
    pub const NO_PRICES_BROKER: &str = "Indian prices don't come from the broker you connected. \
        Connect another one in Brokers.";
    /// No broker is connected at all.
    pub const NO_BROKER: &str = "Connect a broker in Brokers to get live prices.";
    /// The engine does not let this session read the account's prices
    /// (its access rules, or a session without the right).
    pub const ENGINE_REFUSED: &str =
        "The engine does not let this sign-in read live prices for the broker account.";
    /// The prices dropped and are being opened again, by the engine or
    /// the desk.
    pub const RECONNECTING: &str = "Live prices dropped. FlintTrade is connecting again.";
    /// The market closed; the desk keeps the last prices.
    pub const MARKET_CLOSED: &str =
        "The market is closed. The last prices stay on the desk until the next session.";
    /// A watchlist row with no live price: a share the engine does
    /// not know, or an option outside the nearest expiry's strikes.
    pub const NO_LIVE_PRICE: &str = "No live price for this symbol";
}

/// Words for order outcomes.
pub mod orders {
    /// An order in Practice that filled in the simulator.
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
    pub const TOOL_PAN: &str = "Crosshair";
    /// The chart tool that draws a line between two points.
    pub const TOOL_TREND_LINE: &str = "Trend line";
    /// The chart tool that draws a line across at one price.
    pub const TOOL_HORIZONTAL_LINE: &str = "Horizontal line";
    /// The chart tool that draws a line on past its second point.
    pub const TOOL_RAY: &str = "Ray";
    /// The chart tool that draws a box.
    pub const TOOL_RECTANGLE: &str = "Rectangle";
    /// The chart tool that draws the Fibonacci levels between two prices.
    pub const TOOL_FIB: &str = "Fibonacci levels";
    /// The chart tool that measures a move.
    pub const TOOL_MEASURE: &str = "Measure";
    /// Draws at the candles' own prices.
    pub const MAGNET: &str = "Snap drawings to candle prices";
    /// Hides the drawings.
    pub const HIDE_DRAWINGS: &str = "Hide drawings";
    /// Takes the last change to the drawings back.
    pub const UNDO: &str = "Undo";
    /// Makes it again.
    pub const REDO: &str = "Redo";
    /// The candles' length.
    pub const CANDLE_LENGTH: &str = "Candle length";
    /// How the chart draws prices.
    pub const CHART_STYLE: &str = "Chart style";
    /// The indicators over the prices.
    pub const INDICATORS: &str = "Indicators";
    /// Reads the price axis in percentages.
    pub const PERCENT_AXIS: &str = "Show the move in per cent";
    /// The chart styles, in the order they are offered.
    pub const CHART_STYLES: [&str; 4] = ["Candles", "Hollow candles", "Line", "Area"];
    /// The indicators, in the order they are offered.
    pub const STUDIES: [&str; 14] = [
        "VWAP",
        "EMA 9",
        "EMA 21",
        "SMA 50",
        "Bollinger 20, 2",
        "VWAP bands 1, 2",
        "Pivots, classic",
        "Pivots, Fibonacci",
        "Pivots, Woodie",
        "Pivots, Camarilla",
        "Pivots, DeMark",
        "Candle patterns",
        "Opening gaps",
        "Several time frames",
    ];
    /// The menu of instruments a chart is compared with.
    pub const COMPARE: &str = "Compare with";
    /// Compares with none.
    pub const COMPARE_NONE: &str = "Nothing";
    /// A compared instrument whose prices have not come.
    pub const COMPARE_WAITING: &str = "no prices yet";
    /// Said of a chart with no candles far enough back for its pivots.
    pub const NO_PIVOTS: &str = "no candles before this to work them out from";
    /// Said when no pattern is on the candles read.
    pub const NO_PATTERN: &str = "none yet";
    /// Said of a candle that makes no pattern.
    pub const NO_PATTERN_HERE: &str = "none on this candle";
    /// A day that opened within the smallest gap shown.
    pub const NO_GAP: &str = "none on this day";

    /// A day's gap: `up 0.45%, closed at 10:42`.
    #[must_use]
    pub fn gap(up: bool, size: &str, filled: Option<&str>) -> String {
        let way = if up { "up" } else { "down" };
        match filled {
            Some(when) => format!("{way} {size}, closed {when}"),
            None => format!("{way} {size}, still open"),
        }
    }

    /// How many gaps closed on their own day: `7 of the 10 before closed the
    /// same day`.
    #[must_use]
    pub fn gaps_closed(closed: &str, all: &str) -> String {
        format!("{closed} of the {all} before closed the same day")
    }

    /// What traders call a pattern.
    #[must_use]
    pub const fn pattern(kind: flinttrade_core::indicators::PatternKind) -> &'static str {
        use flinttrade_core::indicators::PatternKind as P;
        match kind {
            P::Doji => "Doji",
            P::Hammer => "Hammer",
            P::ShootingStar => "Shooting star",
            P::BullishEngulfing => "Bullish engulfing",
            P::BearishEngulfing => "Bearish engulfing",
            P::MorningStar => "Morning star",
            P::EveningStar => "Evening star",
            P::ThreeWhiteSoldiers => "Three white soldiers",
            P::ThreeBlackCrows => "Three black crows",
        }
    }

    /// A candle length with too few candles to read.
    pub const FRAME_TOO_FEW: &str = "not enough candles";
    /// A candle length whose 20-candle average is over its 50-candle one.
    pub const FRAME_RISING: &str = "rising";
    /// One whose is under it.
    pub const FRAME_FALLING: &str = "falling";
    /// One whose are equal.
    pub const FRAME_FLAT: &str = "flat";
    /// A length with no 50-candle average yet.
    pub const FRAME_NO_TREND: &str = "no trend yet";
    /// The RSI, before its value.
    pub const RSI: &str = "RSI";
    /// The MACD's histogram above nothing.
    pub const MACD_UP: &str = "MACD up";
    /// And below.
    pub const MACD_DOWN: &str = "MACD down";
    /// The close at or over the 20-candle average.
    pub const OVER_AVERAGE: &str = "over EMA 20";
    /// And under it.
    pub const UNDER_AVERAGE: &str = "under EMA 20";

    /// How far the lengths agree: `3 of 4 rising`.
    #[must_use]
    pub fn frames_agree(count: usize, all: usize, way: &str) -> String {
        format!("{count} of {all} {way}")
    }

    /// The lengths point both ways alike.
    pub const FRAMES_SPLIT: &str = "no agreement";
    /// Every candle there is.
    pub const EVERY_CANDLE: &str = "All";
    /// The letters before a candle's open, high, low and close.
    pub const OHLC: [&str; 4] = ["O", "H", "L", "C"];
    /// The best price to sell at.
    pub const BID: &str = "Bid";
    /// The best price to buy at.
    pub const ASK: &str = "Ask";
    /// Selling, on the chart's price button.
    pub const SELL_WORD: &str = "Sell";
    /// Buying, on the chart's price button.
    pub const BUY_WORD: &str = "Buy";
    /// The Scalper's button for the call's chart.
    pub const CALL_CHART: &str = "Call";
    /// The Scalper's button for the put's chart.
    pub const PUT_CHART: &str = "Put";

    /// The stretches of time a chart jumps to.
    pub const SPANS: [&str; 5] = ["30m", "1h", "3h", "1D", "5D"];
    /// The same on daily candles.
    pub const SPANS_DAILY: [&str; 5] = ["1M", "3M", "6M", "1Y", "2Y"];

    /// A candle length or a stretch of time in short: `5m`, `1h`.
    #[must_use]
    pub fn minutes_short(minutes: u32) -> String {
        if minutes >= 24 * 60 {
            format!("{}D", minutes / (24 * 60))
        } else if minutes >= 60 && minutes % 60 == 0 {
            format!("{}h", minutes / 60)
        } else {
            format!("{minutes}m")
        }
    }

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
    /// The order panel's footnote: where the desk's orders go.
    pub const ORDERS_FOOTNOTE: &str = "In Practice, orders go to the engine's Practice \
        account. No Live order is sent from this desk.";
    /// The footnote in Live.
    pub const ORDERS_FOOTNOTE_LIVE: &str = "Each press sends a LIMIT just past the best price to \
        your broker, with real money.";
    /// The footnote in Live while a preset stop is set.
    pub const ORDERS_FOOTNOTE_LIVE_NO_STOP: &str = "Each press sends a LIMIT just past the best \
        price to your broker, with real money. Your preset stop works in Practice only for now, \
        so no stop goes with these orders.";
    /// The label of the stop that goes with every order.
    pub const PRESET_STOP: &str = "Preset stop, in \u{20b9}";
    /// In it while empty.
    pub const PRESET_STOP_HINT: &str = "From the fill";
    /// What was typed there is not an amount.
    pub const PRESET_STOP_NOT_READ: &str = "The preset stop must be a number of rupees above 0, \
        such as 10. Nothing was sent.";
    /// The label over an order's note.
    pub const ORDER_NOTE: &str = "Note for the decision model";
    /// In the empty note field.
    pub const ORDER_NOTE_HINT: &str = "Why you are placing it";
    /// The lock screen's heading.
    pub const LOCKED_TITLE: &str = "Desk locked";
    /// What every other window shows while the desk is locked.
    pub const LOCKED_ELSEWHERE: &str =
        "Unlock the desk in its main window. What you left here is kept.";
    /// Asks for the PIN on the lock screen.
    pub const PIN_PROMPT: &str = "Enter your 6-digit PIN to unlock the desk.";
    /// The masked PIN boxes' name for screen readers.
    pub const PIN: &str = "PIN";
    /// The button that checks the PIN.
    pub const UNLOCK: &str = "Unlock";
    /// Locks the desk now, in the Tools menu.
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

    /// The Settings window's title, and its item in the Tools menu and the tray.
    pub const SETTINGS: &str = "Settings";
    /// Under Settings in the profile menu.
    pub const SETTINGS_DETAIL: &str = "Profile, theme, text size, typefaces, link colour, \
        shortcuts and hotkeys, sounds, the idle lock, logs and what the engine sets.";
    /// The Settings section for the theme, the text size, the typefaces and
    /// the link colour.
    pub const APPEARANCE: &str = "Appearance";
    /// The Settings section that lists the keyboard shortcuts.
    pub const SHORTCUTS: &str = "Shortcuts";
    /// The Settings section for the desk's log file.
    pub const LOGS: &str = "Logs";
    /// The Settings section for the idle lock.
    pub const PIN_LOCK: &str = "PIN lock";
    /// The link colour setting's label.
    pub const LINK_COLOUR: &str = "Link colour";
    /// The heading over the colours of a rise and a fall.
    pub const MOVE_COLOURS: &str = "Profit and loss colours";
    /// Who the other colours are for.
    pub const MOVE_COLOURS_DETAIL: &str = "Blue and orange are easier to tell apart if green \
        and red look alike to you. They colour prices, profit, loss, buy and sell everywhere.";
    /// The heading over the switch that hides amounts, and its menu item.
    pub const HIDE_AMOUNTS: &str = "Hide amounts";
    /// What the switch hides.
    pub const HIDE_AMOUNTS_DETAIL: &str = "Shows dots in place of rupee amounts and quantities \
        in your positions, holdings, orders, profit and loss and journal, so you can share your \
        screen. Percentages stay. The order windows always show the real figures.";
    /// The button that changes a shortcut's keys.
    pub const CHANGE_KEYS: &str = "Change";
    /// What the button says while it waits for the keys.
    pub const PRESS_KEYS: &str = "Press the new keys";
    /// The button that puts every shortcut back.
    pub const USUAL_KEYS: &str = "Use the usual keys";
    /// How a shortcut is changed.
    pub const CHANGE_KEYS_DETAIL: &str = "Press Change, then the keys you want. Hold Ctrl, Alt \
        or Cmd with them, or use F1 to F12 alone. Esc leaves them as they are. Keys without \
        a Change button are fixed.";
    /// Why the keys pressed were not taken: nothing held.
    pub const KEYS_NEED_HELD: &str = "Hold Ctrl, Alt or Cmd with that key, or use F1 to F12.";
    /// Why the keys pressed were not taken: typing uses them.
    pub const KEYS_FOR_TYPING: &str = "Those keys copy, paste or undo while you type.";

    /// Why the keys pressed were not taken: `other` has them.
    #[must_use]
    pub fn keys_taken(other: &str) -> String {
        format!("Those keys are in use: {other}.")
    }

    /// The keys that hide amounts or show them again.
    pub const SHORTCUT_HIDE_AMOUNTS: &str = "Hide or show amounts";
    /// Under the link colour picker.
    pub const LINK_COLOUR_DETAIL: &str = "New widgets start on this colour. \
        Widgets on the same colour follow the same instrument: pick a chart's instrument \
        and every chart on its colour shows it. Change one widget's colour from its tab menu.";
    /// The typeface setting for labels, headings, menus and buttons.
    pub const INTERFACE_TEXT: &str = "Interface text";
    /// The typeface setting for prices, quantities and tables.
    pub const NUMBERS_TEXT: &str = "Numbers and tables";
    /// Under the typeface pickers.
    pub const TYPEFACE_DETAIL: &str = "Barlow and Geist Mono ship with the desk, \
        so they look the same on every computer. Numbers are drawn in the numbers typeface \
        in the option chain, the order ticket, the chart's axes and the clock.";
    /// Under the appearance pickers: changes apply at once and are saved.
    pub const APPEARANCE_DETAIL: &str =
        "Changes apply to the desk at once and are kept for the next start.";
    /// The shortcut list's first column.
    pub const KEYS: &str = "Keys";
    /// The shortcut list's second column.
    pub const ACTION: &str = "Action";
    /// Shortcut: opens Settings.
    pub const SHORTCUT_SETTINGS: &str = "Open Settings";
    /// The shortcut list's line for opening the Journal.
    pub const SHORTCUT_JOURNAL: &str = "Open the Journal";
    /// The shortcut list's line for closing the Journal.
    pub const SHORTCUT_CLOSE_JOURNAL: &str = "Close the Journal (in the Journal)";
    /// The shortcut list's line for opening the Automation window.
    pub const SHORTCUT_AUTOMATION: &str = "Open Automation";
    /// The shortcut list's line for closing the Automation window.
    pub const SHORTCUT_CLOSE_AUTOMATION: &str = "Close Automation (in Automation)";
    /// The shortcut list's line for opening the Evaluation window.
    pub const SHORTCUT_EVALUATION: &str = "Open Evaluation";
    /// The shortcut list's line for closing the Evaluation window.
    pub const SHORTCUT_CLOSE_EVALUATION: &str = "Close Evaluation (in Evaluation)";
    /// The shortcut list's line for opening the Strategies window.
    pub const SHORTCUT_STRATEGIES: &str = "Open Strategies";
    /// The Learn window's shortcut.
    pub const SHORTCUT_LEARN: &str = "Open Learn";
    /// Closing it.
    pub const SHORTCUT_CLOSE_LEARN: &str = "Close Learn (in its window)";
    /// Closes the Live orders window.
    pub const SHORTCUT_CLOSE_LIVE_ORDERS: &str = "Close Live orders to check";
    /// The shortcut list's line for closing the Strategies window.
    pub const SHORTCUT_CLOSE_STRATEGIES: &str = "Close Strategies (in its window)";
    /// The shortcut list's line for opening the Studio window.
    pub const SHORTCUT_STUDIO: &str = "Open Unsloth Studio";
    /// The shortcut list's line for closing the Studio window.
    pub const SHORTCUT_CLOSE_STUDIO: &str = "Close Unsloth Studio (in its window)";
    /// Shortcut: locks the desk.
    pub const SHORTCUT_LOCK: &str = "Lock the desk (with a PIN)";
    /// Shortcut: asks to quit the desk.
    pub const SHORTCUT_QUIT: &str = "Quit the desk (asks first)";
    /// Shortcut: closes the Settings window.
    pub const SHORTCUT_CLOSE_SETTINGS: &str = "Close Settings (in Settings)";
    /// Shortcut on the lock screen: checks the PIN.
    pub const SHORTCUT_UNLOCK: &str = "Check the PIN (on the lock screen)";
    /// Shortcut on the lock screen: removes the last digit.
    pub const SHORTCUT_REMOVE_DIGIT: &str = "Remove the last digit (on the lock screen)";
    /// Shortcut on the lock screen: clears the digits.
    pub const SHORTCUT_CLEAR_DIGITS: &str = "Clear the digits (on the lock screen)";
    /// Shortcut: shows or hides the notice history.
    pub const SHORTCUT_NOTICES: &str = "Show or hide the notices";
    /// Shortcut: the notice above, in the history.
    pub const SHORTCUT_NOTICE_MOVE_UP: &str = "Previous notice (in the notices)";
    /// Shortcut: the notice below, in the history.
    pub const SHORTCUT_NOTICE_MOVE_DOWN: &str = "Next notice (in the notices)";
    /// Shortcut: opens the widget the chosen notice is about.
    pub const SHORTCUT_NOTICE_OPEN: &str = "Open what the notice is about (in the notices)";
    /// Shortcut: marks the chosen notice read.
    pub const SHORTCUT_NOTICE_READ: &str = "Mark the notice read (in the notices)";
    /// Shortcut: dismisses the chosen notice.
    pub const SHORTCUT_NOTICE_DISMISS: &str = "Dismiss the notice (in the notices)";
    /// Shortcut: closes the history.
    pub const SHORTCUT_NOTICE_CLOSE: &str = "Close the notices (in the notices)";
    /// The log file's label.
    pub const LOG_FILE: &str = "Log file";
    /// Under the log file's path.
    pub const LOG_DETAIL: &str = "The desk notes what it loads, saves and finds here. \
        PINs and passwords are never written. The file is kept under 1 MB, with one older file beside it.";
    /// The log file could not be opened, so the desk writes to the terminal only.
    pub const LOG_UNAVAILABLE: &str =
        "The desk could not open its log file, so it writes to the terminal only.";
    /// Copies the log file's path.
    pub const COPY_PATH: &str = "Copy path";
    /// The path was copied.
    pub const PATH_COPIED: &str = "Path copied.";
    /// Opens the log folder in the file manager.
    pub const OPEN_FOLDER: &str = "Open folder";
    /// The idle lock's label.
    pub const IDLE_LOCK: &str = "Lock when idle after";
    /// Under the idle lock setting.
    pub const IDLE_LOCK_DETAIL: &str = "With no key press, click, scroll or pointer move for this long, \
        the desk locks itself. From 1 to 120 minutes.";
    /// The idle lock with no PIN: the desk cannot lock.
    pub const IDLE_LOCK_NO_PIN: &str = "This workspace has no PIN, so the desk does not lock. \
        Set a PIN in FlintTrade to use the idle lock.";
    /// Shortens the idle lock.
    pub const LESS: &str = "Less";
    /// Lengthens the idle lock.
    pub const MORE: &str = "More";
    /// Brings the desk's window back from the tray.
    pub const SHOW_DESK: &str = "Show desk";
    /// Quits the desk, in the tray, the Tools menu and the quit question.
    pub const QUIT: &str = "Quit";
    /// The tray icon's tooltip.
    pub const TRAY_TOOLTIP: &str = "FlintTrade desk";
    /// The quit question.
    pub const QUIT_QUESTION: &str = "Quit the desk?";
    /// Under the quit question.
    pub const QUIT_NOTE: &str = "Your layout and settings are kept.";
    /// Closes the quit question and keeps the desk running.
    pub const KEEP_RUNNING: &str = "Keep running";
    /// The top bar's notice when the window is drawn without a graphics card.
    pub const NO_GPU_NOTICE: &str = "Running without a graphics card: the chart may be slow";
    /// The notice's tooltip.
    pub const NO_GPU_DETAIL: &str = "The desk is drawn by the processor (software rendering). \
        Check the graphics driver, or start the desk with --gpu-info to see what was found.";

    // Layouts and the widgets panel.
    /// The layout bar's heading and the template menu's button.
    /// The menu of the desk's other windows and its settings.
    pub const TOOLS: &str = "Tools";
    /// The strip of the first watchlist's prices under the top bar.
    pub const TICKER: &str = "Price ticker";
    /// Fills the screen with the window, or gives it back its size.
    pub const FULL_SCREEN: &str = "Full screen";
    /// Lets a widget's pane fill the window, or gives it back its place.
    pub const FILL_WINDOW: &str = "Fill the window";
    /// The menu of the layout on show.
    pub const THIS_LAYOUT: &str = "This layout";
    pub const LAYOUTS: &str = "Layouts";
    /// A layout made from nothing, before it is named after a template.
    pub const NEW_LAYOUT: &str = "New layout";
    /// The name given to a layout saved by an earlier version of the desk.
    pub const MY_LAYOUT: &str = "My layout";
    /// Adds a layout.
    pub const ADD_LAYOUT: &str = "Add layout";
    /// Removes the layout being shown.
    pub const REMOVE_LAYOUT: &str = "Remove layout";
    /// Five layouts are kept at most.
    pub const LAYOUT_LIMIT: &str =
        "Five layouts is the most the desk keeps. Remove one to add another.";
    /// Over the template cards of an empty layout.
    pub const PICK_LAYOUT: &str = "Select a layout to get started";
    /// Under the template cards.
    pub const PICK_LAYOUT_DETAIL: &str = "Or add widgets one at a time from Widgets. \
        Every layout can be changed later: drag tabs to move them, and close the ones you do not need.";
    /// The template menu's heading: replaces the layout being shown.
    pub const USE_TEMPLATE: &str = "Use a ready-made layout";
    /// The Scalper Zone template.
    pub const TEMPLATE_SCALPER: &str = "Scalper Zone";
    /// What the Scalper Zone template is for.
    pub const TEMPLATE_SCALPER_DETAIL: &str = "Trade quickly from call, spot and put charts.";
    /// The Volatility Trading template.
    pub const TEMPLATE_VOLATILITY: &str = "Volatility Trading";
    /// What the Volatility Trading template is for.
    pub const TEMPLATE_VOLATILITY_DETAIL: &str =
        "Track volatility with open interest, straddles and the chain.";
    /// The Classic template.
    pub const TEMPLATE_CLASSIC: &str = "Classic";
    /// What the Classic template is for.
    pub const TEMPLATE_CLASSIC_DETAIL: &str =
        "A balanced view of the chart, positions and the option chain.";
    /// The Watchlist Driven template.
    pub const TEMPLATE_WATCHLIST: &str = "Watchlist Driven";
    /// What the Watchlist Driven template is for.
    pub const TEMPLATE_WATCHLIST_DETAIL: &str = "Watchlists beside a larger chart.";
    /// The Market Watch template.
    pub const TEMPLATE_MARKET: &str = "Market Watch";
    /// What the Market Watch template is for.
    pub const TEMPLATE_MARKET_DETAIL: &str =
        "Watch trends with the straddle, open interest and a larger chart.";
    /// The Holdings template.
    pub const TEMPLATE_HOLDINGS: &str = "Holdings";
    /// What the Holdings template is for.
    pub const TEMPLATE_HOLDINGS_DETAIL: &str =
        "Your broker's holdings and margin, with watchlists and a chart.";
    /// The Strategies template.
    pub const TEMPLATE_STRATEGIES: &str = "Strategies";
    /// What the Strategies template is for.
    pub const TEMPLATE_STRATEGIES_DETAIL: &str =
        "Your strategies beside their P&L, positions and a chart.";
    /// The button that opens the widgets panel.
    pub const WIDGETS: &str = "Widgets";
    /// The widgets panel's tooltip.
    pub const WIDGETS_DETAIL: &str = "Add a widget to the layout being shown.";
    /// The tooltip of the **+** on a pane.
    pub const ADD_HERE: &str = "Add a widget here, as a tab.";
    /// The widgets used to trade.
    pub const GROUP_TRADING: &str = "Trading";
    /// The widgets that follow positions, orders and the market.
    pub const GROUP_TRACKING: &str = "Tracking";
    /// The helper widgets.
    pub const GROUP_UTILITIES: &str = "Utilities";
    /// A widget that is listed but not built yet.
    pub const COMING_IN_PHASE_7: &str = "Coming in Phase 7";
    /// The placeholder a layout shows for a widget that is not built yet.
    pub const COMING_DETAIL: &str =
        "This widget is not built yet. It keeps its place in the layout.";
    /// The open-interest widget.
    pub const WIDGET_OPEN_INTEREST: &str = "Open interest";
    /// The straddle chart widget.
    pub const WIDGET_STRADDLE: &str = "Straddle";
    /// The market depth widget.
    pub const WIDGET_DEPTH: &str = "Depth";
    /// The order flow widget.
    pub const WIDGET_FLOW: &str = "Order flow";
    /// The order ladder widget.
    pub const WIDGET_LADDER: &str = "Order ladder";
    /// The widget that sends one order in parts.
    pub const WIDGET_PARTS: &str = "Order in parts";
    /// The order ticket widget.
    pub const WIDGET_ORDER_TICKET: &str = "Order ticket";
    /// The positions widget.
    pub const WIDGET_POSITIONS: &str = "Positions";
    /// The portfolio widget.
    pub const WIDGET_PORTFOLIO: &str = "Portfolio";
    /// The orders widget.
    pub const WIDGET_ORDERS: &str = "Orders";
    /// The watchlists widget.
    pub const WIDGET_WATCHLISTS: &str = "Watchlists";
    /// The news widget.
    pub const WIDGET_NEWS: &str = "News";
    /// The company widget.
    pub const WIDGET_COMPANY: &str = "Company";
    /// The morning brief widget.
    pub const WIDGET_BRIEF: &str = "Morning brief";
    /// The scanner widget.
    pub const WIDGET_SCANNER: &str = "Scanner";
    /// The heatmap widget.
    pub const WIDGET_HEATMAP: &str = "Heatmap";
    /// The commodities widget.
    pub const WIDGET_COMMODITIES: &str = "Commodities";
    /// The currency widget.
    pub const WIDGET_CURRENCY: &str = "Currency";
    /// The arbitrage widget.
    pub const WIDGET_ARBITRAGE: &str = "Arbitrage";
    /// The crypto widget.
    pub const WIDGET_CRYPTO: &str = "Crypto";
    /// Price alerts.
    pub const WIDGET_PRICE_ALERTS: &str = "Price alerts";
    /// The widget on how the whole market stands.
    pub const WIDGET_MARKET: &str = "Market";
    /// The dates widget.
    pub const WIDGET_DATES: &str = "Dates";
    /// The overnight risk widget.
    pub const WIDGET_OVERNIGHT: &str = "Overnight risk";
    /// The seasonality widget.
    pub const WIDGET_SEASONALITY: &str = "Seasonality";
    /// The volatility widget.
    pub const WIDGET_VOLATILITY: &str = "Volatility";
    /// The pairs widget.
    pub const WIDGET_PAIRS: &str = "Pairs";
    /// The sector rotation widget.
    pub const WIDGET_ROTATION: &str = "Sector rotation";
    /// The widget that plays a past day again.
    pub const WIDGET_REPLAY: &str = "Replay";
    /// The widget of coins' and expired contracts' past prices.
    pub const WIDGET_PAST: &str = "Past prices";
    /// The covered calls widget.
    pub const WIDGET_COVERED: &str = "Covered calls";
    /// The rebalancing widget.
    pub const WIDGET_REBALANCE: &str = "Rebalance";
    /// The widget with one stop for a group of positions.
    pub const WIDGET_GROUP_STOP: &str = "Group stop";
    /// The assistant widget.
    pub const WIDGET_ASSISTANT: &str = "Assistant";
    /// The pomodoro timer widget.
    pub const WIDGET_POMODORO: &str = "Pomodoro";
    /// The calculator widget.
    pub const WIDGET_CALCULATOR: &str = "Calculator";
    /// The video widget.
    pub const WIDGET_VIDEO: &str = "Video";
    /// A widget was added to the layout.
    pub const WIDGET_ADDED: &str = "Added to the layout";
    /// The tab menu's heading over the link colours.
    pub const LINK_WIDGET: &str = "Link colour of this widget";
    /// The chart's instrument menu.
    pub const INSTRUMENT: &str = "Instrument";
    /// A chain or open interest widget on an underlying the prices have no
    /// contracts for.
    pub const NO_CONTRACTS: &str = "No options to show.";
    /// Why, under [`NO_CONTRACTS`].
    pub const NO_CONTRACTS_DETAIL: &str = "FlintTrade has no option prices for this one now. It may have no options, or its prices may still be on their way.";
    /// A press on a price of an underlying other than NIFTY, in a chain with
    /// no link colour.
    pub const LINK_TO_CHART: &str = "To see this option on a chart or in the order ticket, give them and the chain the same link colour. B and S add it to the basket.";
    /// The underlying's name in a symbol.
    pub const UNDERLYING: &str = "NIFTY";
    /// The future, as the chart's instrument menu names it.
    pub const FUTURE: &str = "FUT";

    // The scalper.
    /// The scalper's spot chart: the future stands in for spot.
    pub const SPOT: &str = "Spot";
    /// At the money.
    pub const ATM: &str = "ATM";
    /// In the money.
    pub const ITM: &str = "ITM";
    /// Out of the money.
    pub const OTM: &str = "OTM";
    /// Moves a side's strike one step down.
    pub const STRIKE_DOWN: &str = "Strike down";
    /// Moves a side's strike one step up.
    pub const STRIKE_UP: &str = "Strike up";
    /// Moves a side's strike back to the money.
    pub const STRIKE_ATM: &str = "Back to ATM";
    /// Buys the call.
    pub const BUY_CALL: &str = "Buy call";
    /// Sells the call.
    pub const SELL_CALL: &str = "Sell call";
    /// Buys the put.
    pub const BUY_PUT: &str = "Buy put";
    /// Sells the put.
    pub const SELL_PUT: &str = "Sell put";
    /// Closes every open position.
    pub const EXIT_ALL: &str = "Exit all";
    /// One lot fewer.
    pub const LOT_LESS: &str = "One lot fewer";
    /// One lot more.
    pub const LOT_MORE: &str = "One lot more";
    /// The order's value: premium times quantity.
    pub const VALUE: &str = "Value";
    /// Under the order cards while the hotkeys are off.
    pub const HOTKEYS_OFF: &str = "Hotkeys are off. Turn them on in Settings, Shortcuts.";
    /// Under the order cards while the hotkeys are on.
    pub const HOTKEYS_ON: &str =
        "Hotkeys are on while this widget has focus: Shift with an arrow key.";

    // Orders: the desk order gate's refusals and the toasts.
    /// Refused: no mode is in effect.
    pub const REFUSED_NO_MODE: &str = "No mode is in effect, so nothing was sent. Practice \
        needs the engine and a connected broker. Live stays locked.";
    /// Refused: no lots, or more than one order may have.
    pub const REFUSED_LOTS: &str = "Lots must be from 1 up to your limit for one order.";
    /// Refused: no shares, or more than one order may have.
    pub const REFUSED_SHARES: &str = "Shares must be from 1 to 50,000 for one order.";
    /// A toast's heading for an order that was refused.
    pub const ORDER_NOT_PLACED: &str = "Order not placed";

    // Shortcuts: the scalper's hotkeys.
    /// The hotkeys setting's label.
    pub const SCALPER_HOTKEYS: &str = "Scalper hotkeys";
    /// Under the hotkeys setting.
    pub const SCALPER_HOTKEYS_DETAIL: &str = "Shift with an arrow key sends an order to the \
        desk's order gate from the Scalper widget that has focus; in Practice the gate sends it \
        to the engine's Practice account. Off until you turn them on. Holding a key down makes one order, not one for every \
        repeat.";
    /// Shortcut: buys the call in the Scalper.
    pub const SHORTCUT_BUY_CALL: &str = "Buy call (Scalper, hotkeys on)";
    /// Shortcut: sells the call in the Scalper.
    pub const SHORTCUT_SELL_CALL: &str = "Sell call (Scalper, hotkeys on)";
    /// Shortcut: buys the put in the Scalper.
    pub const SHORTCUT_BUY_PUT: &str = "Buy put (Scalper, hotkeys on)";
    /// Shortcut: sells the put in the Scalper.
    pub const SHORTCUT_SELL_PUT: &str = "Sell put (Scalper, hotkeys on)";
    /// A setting that is on.
    pub const ON: &str = "On";
    /// A setting that is off.
    pub const OFF: &str = "Off";

    // Sounds.
    /// The Settings section for sounds.
    pub const SOUNDS: &str = "Sounds";
    /// The sounds setting's label.
    pub const SOUND_EFFECTS: &str = "Sound effects";
    /// Under the sounds setting.
    pub const SOUNDS_DETAIL: &str = "Short sounds made by the desk itself, not recordings: \
        a tab change, the desk opening, an order filled, an order refused, a timer and the \
        safety alert. Toasts still show when sounds are off.";
    /// The heading over the sound previews.
    pub const SOUND_PREVIEW: &str = "Listen";
    /// The tab change sound.
    pub const SOUND_TAB: &str = "Tab change";
    /// The desk opening sound.
    pub const SOUND_START: &str = "Desk opens";
    /// The order filled sound.
    pub const SOUND_FILLED: &str = "Order filled";
    /// The order refused sound.
    pub const SOUND_FAILED: &str = "Order refused";
    /// The timer sound.
    pub const SOUND_TIMER: &str = "Timer";
    /// The safety alert, for a safety notice.
    pub const SOUND_SAFETY: &str = "Safety alert";
    /// Under the sounds setting: the safety alert's rule.
    pub const SAFETY_SOUND_DETAIL: &str = "While Live is on, the safety alert plays even with \
        sound effects off, since a missed kill switch or limit can cost money. Live stays \
        locked on this desk, so the switch silences it here.";
    /// No program to play sounds was found.
    pub const SOUNDS_UNAVAILABLE: &str = "The desk found no way to play sounds on this computer, \
        so it stays quiet. Toasts still show.";

    // The open interest widget.

    /// The open interest widget's view of open interest by strike.
    pub const OI_BY_STRIKE: &str = "OI by strike";
    /// The open interest widget's view of the change since the open.
    pub const OI_CHANGE: &str = "OI change";
    /// The open interest widget's change by strike through the day.
    pub const OI_TRACKER: &str = "OI tracker";
    /// The net Greeks of every position on `name`.
    #[must_use]
    pub fn net_greeks(name: &str, delta: &str, gamma: &str, theta: &str, vega: &str) -> String {
        format!(
            "{name} delta {delta}, gamma {gamma}, theta {theta} a day, vega {vega} for 1% in IV."
        )
    }

    /// The open interest widget's view of what the changes mean.
    pub const OI_SIGNALS: &str = "Signals";
    /// The future's own reading, over the signals.
    pub const OI_SIGNAL_FUTURE: &str = "Future";
    /// The put-call ratio since the day's first figure.
    pub const PCR_TODAY: &str = "PCR today";
    /// A change in open interest far larger than at the other strikes.
    pub const OI_UNUSUAL: &str = "Unusual";
    /// How the signals are read.
    pub const OI_SIGNALS_DETAIL: &str = "Long build-up: price and open interest both up, so \
        buyers are adding. Short build-up: price down, open interest up, so sellers are adding. \
        Short covering: price up, open interest down. Long unwinding: both down. The price \
        change is from yesterday's close. Unusual marks a change far larger than at the other \
        strikes.";

    /// Where the put-call ratio went since the day's first figure:
    /// `0.92 to 1.05, rising`.
    #[must_use]
    pub fn pcr_went(first: &str, now: &str, trend: super::Direction) -> String {
        let way = match trend {
            super::Direction::Up => "rising",
            super::Direction::Down => "falling",
            super::Direction::Flat => "no change",
        };
        format!("{first} to {now}, {way}")
    }

    /// Gamma exposure.
    pub const GEX: &str = "GEX";
    /// Total call open interest.
    pub const CALL_OI: &str = "Call OI";
    /// Total put open interest.
    pub const PUT_OI: &str = "Put OI";
    /// Change in call open interest since the open.
    pub const CALL_OI_CHANGE: &str = "Call OI change";
    /// Change in put open interest since the open.
    pub const PUT_OI_CHANGE: &str = "Put OI change";
    /// The put-call ratio of open interest.
    pub const PCR: &str = "PCR";
    /// The put-call ratio of traded volume.
    pub const PCR_VOLUME: &str = "PCR (volume)";
    /// The strike where option writers pay out least at expiry.
    pub const MAX_PAIN: &str = "Max pain";
    /// Net gamma exposure over the chain.
    pub const NET_GEX: &str = "Net GEX";
    /// The level where net gamma exposure changes sign.
    pub const GAMMA_FLIP: &str = "Gamma flip";
    /// No change of sign in the range tried.
    pub const NO_GAMMA_FLIP: &str = "No flip in range";
    /// Gamma times open interest, by strike.
    pub const GAMMA_DENSITY: &str = "Gamma density";
    /// The strike with the most gamma density.
    pub const PEAK_GAMMA: &str = "Peak gamma";
    /// The one-sigma move over one day.
    pub const EXPECTED_MOVE: &str = "1-day move";
    /// The tag over the strike with the most put open interest.
    pub const SUPPORT_TAG: &str = "SS";
    /// What that tag means.
    pub const SUPPORT_NAME: &str = "Strong support: the most put OI";
    /// The tag over the strike with the most call open interest.
    pub const RESISTANCE_TAG: &str = "SR";
    /// What that tag means.
    pub const RESISTANCE_NAME: &str = "Strong resistance: the most call OI";
    /// The strike with the most call open interest.
    pub const MOST_CALL_OI: &str = "Most call OI";
    /// The strike with the most put open interest.
    pub const MOST_PUT_OI: &str = "Most put OI";
    /// Fewer strikes shown.
    pub const FEWER_STRIKES: &str = "Fewer strikes";
    /// More strikes shown.
    pub const MORE_STRIKES: &str = "More strikes";
    /// Strikes shown each side of the money.
    pub const STRIKES_EACH_SIDE: &str = "strikes each side";
    /// A figure that cannot be worked out.
    pub const NOT_AVAILABLE: &str = "Not available";
    /// Why GEX, the gamma flip and max pain are missing.
    pub const OI_UNIT_UNKNOWN: &str = "The open interest unit is not known, so GEX, the gamma flip \
        and max pain are not worked out.";
    /// What the GEX view shows.
    pub const GEX_DETAIL: &str = "Calls positive, puts negative, in rupees per 1% move. \
        Above the flip dealers are taken to be long gamma, below it short.";
    /// The open interest figures' unit as shown.
    pub const OI_IN_UNITS: &str = "Open interest in units of the underlying.";
    /// The tracker's view of calls.
    pub const CALLS: &str = "Calls";
    /// The tracker's view of puts.
    pub const PUTS: &str = "Puts";
    /// The tracker's row for the figures now.
    pub const NOW: &str = "Now";
    /// What the tracker shows.
    pub const TRACKER_DETAIL: &str = "Change in open interest since the open, by strike, \
        every 15 minutes.";
    /// What the open interest widget shows on the live prices.
    pub const OI_LIVE_DETAIL: &str = "Live from your broker, for the nearest expiry's strikes shown. \
        It sends no open interest at the open, so the change counts from the first figure \
        the desk saw today for each contract. Those figures are kept in memory only: a desk \
        started again counts afresh.";
    /// What the tracker shows on the live prices.
    pub const OI_TRACKER_LIVE_DETAIL: &str = "Change in open interest by strike since the \
        desk's first figure today. On live prices only the row for now is kept.";

    /// Says that the change in open interest counts from `clock` (`11:00`),
    /// when the desk first saw the figures, not from the open; with
    /// `one_time` false some figures were first seen earlier and `clock` is
    /// the latest.
    #[must_use]
    pub fn oi_counted_from(clock: &str, one_time: bool) -> String {
        if one_time {
            format!(
                "OI change counts from {clock}, when the desk first saw these figures, \
                 not from the open."
            )
        } else {
            format!(
                "OI change counts from when the desk first saw each figure today, as late \
                 as {clock}, not from the open."
            )
        }
    }

    // The straddle widget.

    /// The at-the-money straddle, whose strike follows the money.
    pub const ATM_STRADDLE: &str = "ATM straddle";
    /// A straddle or strangle on two chosen strikes.
    pub const CUSTOM_STRADDLE: &str = "Custom";
    /// A call and a put at one strike.
    pub const STRADDLE: &str = "Straddle";
    /// A call and a put at two strikes.
    pub const STRANGLE: &str = "Strangle";
    /// The combined price of the legs.
    pub const PREMIUM: &str = "Premium";
    /// The forward from put-call parity.
    pub const SYNTHETIC_FUTURE: &str = "Synthetic future";
    /// At-the-money implied volatility.
    pub const ATM_IV: &str = "ATM IV";
    /// IV by strike.
    pub const IV_SMILE: &str = "IV smile";
    /// The straddle's premium view.
    pub const PREMIUM_CHART: &str = "Premium";
    /// The at-the-money IV through the session.
    pub const IV_OVER_TIME: &str = "IV over time";
    /// The 25-delta put's IV less the 25-delta call's.
    pub const SKEW: &str = "Skew";
    /// The custom straddle's call strike.
    pub const CALL_STRIKE: &str = "Call strike";
    /// The custom straddle's put strike.
    pub const PUT_STRIKE: &str = "Put strike";
    /// Selling the legs.
    pub const SHORT: &str = "Short";
    /// Buying the legs.
    pub const LONG: &str = "Long";
    /// The chosen straddle's profit or loss since the session's first minute.
    pub const DAY_PNL: &str = "Day P&L";
    /// What the day P&L means.
    pub const DAY_PNL_DETAIL: &str = "Marked from the session's first minute, \
        each leg on the lots shown. Nothing is placed.";
    /// The change since the session's first minute.
    pub const SINCE_OPEN: &str = "since the open";
    /// Before the time a change counts from: `since 13:05`.
    pub const SINCE: &str = "since";
    /// The premium as a share of the future.
    pub const STRADDLE_WIDTH: &str = "Width";
    /// Whole days left to the expiry.
    pub const DAYS_TO_EXPIRY: &str = "Days to expiry";
    /// Rings on the premium where the strike at the money moved.
    pub const STRIKE_MOVES: &str = "Strike moves";
    /// Call implied volatility.
    pub const CALL_IV: &str = "Call IV";
    /// Put implied volatility.
    pub const PUT_IV: &str = "Put IV";
    /// The mean of call and put IV.
    pub const MID_IV: &str = "Mid IV";
    /// No implied volatility.
    pub const NO_IV: &str = "No IV";
    /// How many strikes have no IV: `No IV at 3 strikes`.
    pub const NO_IV_AT: &str = "No IV at";
    /// Counts strikes.
    pub const STRIKES: &str = "strikes";
    /// The forward the IVs are worked out on.
    pub const FORWARD_NOTE: &str =
        "IVs are worked out on the synthetic future from put-call parity.";

    // The depth widget.

    /// Orders at a price level.
    pub const ORDERS: &str = "Orders";
    /// Units traded today, as an option chain column.
    pub const VOLUME: &str = "Volume";
    /// Units bid in the whole book.
    pub const TOTAL_BID: &str = "Total bid qty";
    /// Units offered in the whole book.
    pub const TOTAL_ASK: &str = "Total ask qty";
    /// The gap between the best ask and the best bid.
    pub const SPREAD: &str = "Spread";
    /// The session's first price.
    pub const OPEN: &str = "Open";
    /// The session's highest price.
    pub const HIGH: &str = "High";
    /// The session's lowest price.
    pub const LOW: &str = "Low";
    /// The last price of the session before.
    pub const PREV_CLOSE: &str = "Prev. close";

    // The market widgets' empty state: the desk has no price feed yet.

    /// A market widget's heading while no prices arrive.
    pub const NO_MARKET_DATA: &str = "No market data yet.";
    /// Under [`NO_MARKET_DATA`].
    pub const NO_MARKET_DATA_DETAIL: &str = "Connect a broker, then choose Practice at the top.";
    /// The heading over CE, PE or FUT.
    pub const OPTION_KIND: &str = "CE/PE";
    /// The payoff's figures, beside its Greeks.
    pub const STATS: &str = "Stats";
    /// The most a payoff can make over the most it can lose.
    pub const REWARD_RISK: &str = "Reward / risk";
    /// A widget whose legs have no price yet.
    pub const NO_LEG_PRICES: &str = "Waiting for prices";
    /// Which prices it waits for.
    pub const NO_LEG_PRICES_DETAIL: &str = "A leg has no price yet. The figures show once every \
        leg has one.";
    /// A mode widget's heading while no mode is in effect.
    pub const NO_MODE: &str = "No mode in effect";

    /// The shares a new desk's first watchlist holds, by their NSE codes.
    /// Only the codes: their prices and names come from the engine.
    pub const STARTER_SHARES: [&str; 5] = ["RELIANCE", "HDFCBANK", "ICICIBANK", "INFY", "TCS"];

    // The tracking widgets: positions, orders, watchlists, heatmap and news.

    /// A cell with nothing to show.
    pub const NO_VALUE: &str = "\u{2014}";
    /// Joins the ends of a range: `-2.0% to -1.0%`.
    pub const TO: &str = "to";
    /// Buy or sell, as a column heading.
    pub const SIDE: &str = "Side";
    /// A position with nothing open.
    pub const FLAT: &str = "Flat";
    /// The open positions.
    pub const OPEN_POSITIONS: &str = "Open";
    /// The positions closed today.
    pub const CLOSED_POSITIONS: &str = "Closed";
    /// The P&L of every position since it was opened.
    pub const TOTAL_PNL: &str = "Total P&L";
    /// P&L on what is still open.
    pub const UNREALISED_PNL: &str = "Unrealised P&L";
    /// P&L booked by closing.
    pub const REALISED_PNL: &str = "Realised P&L";
    /// The totals row.
    pub const TOTAL: &str = "Total";
    /// Closes one position.
    pub const EXIT: &str = "Exit";
    /// Where positions come from.
    pub const NO_POSITIONS_DETAIL: &str = "Positions show here in Practice, read from the \
        engine's Practice account. Practice needs the engine and a connected broker.";
    /// The day P&L plot's heading.
    pub const PNL_THROUGH_SESSION: &str = "Day P&L through the session";
    /// When an order was placed, as a column heading.
    pub const TIME: &str = "Time";
    /// Where an order stands, as a column heading.
    pub const STATUS: &str = "Status";
    /// An order the desk order gate refused.
    pub const REFUSED: &str = "Refused";
    /// Every filter's first choice.
    pub const ALL: &str = "All";
    /// What a refused Exit all was for.
    pub const ALL_POSITIONS: &str = "All positions";
    /// No order reached the desk order gate today.
    pub const NO_ORDERS: &str = "No orders today";
    /// Where orders come from.
    pub const NO_ORDERS_DETAIL: &str = "Orders made on this desk today show here: what the \
        engine's Practice account did with each one sent, or the order gate's reason for \
        refusing it.";
    /// What the orders widget shows.
    pub const ORDERS_DETAIL: &str = "Today's orders at the desk order gate, newest first: \
        the engine's answer for each one sent to the Practice account, or why the gate sent \
        nothing.";
    /// What placed an order, as a column heading.
    pub const PLACED_WITH: &str = "From";
    /// An order placed with a button.
    pub const FROM_BUTTON: &str = "Button";
    /// An order placed with a hotkey.
    pub const FROM_HOTKEY: &str = "Hotkey";
    /// Where an order came from: a basket.
    pub const FROM_BASKET: &str = "Basket";
    /// Where an order came from: a share and its future at once.
    pub const FROM_PAIR: &str = "Pair";
    /// Where an order came from: a row of the order ladder.
    pub const FROM_LADDER: &str = "Ladder";
    /// Where an order came from: a chart.
    pub const FROM_CHART: &str = "Chart";
    /// Where an order came from: a part of a larger one.
    pub const FROM_PARTS: &str = "In parts";
    /// An order of less than one whole lot, as a count.
    pub const PART_LOT: &str = "<1";
    /// A symbol's name, as a column heading.
    pub const NAME: &str = "Name";
    /// The change from the previous close.
    pub const CHANGE: &str = "Change";
    /// The change from the previous close, in percent.
    pub const CHANGE_PCT: &str = "Change %";
    /// The first watchlist's name.
    pub const MY_WATCHLIST: &str = "My watchlist";
    /// The seeded watchlist of options.
    pub const OPTIONS_WATCHLIST: &str = "Options";
    /// A new watchlist's name, before its number.
    pub const NEW_WATCHLIST: &str = "Watchlist";
    /// Adds a watchlist.
    pub const ADD_WATCHLIST: &str = "Add watchlist";
    /// Adds a watchlist that shows a scan's matches.
    pub const ADD_SCAN_VIEW: &str = "Add scan view";
    /// Removes the watchlist shown.
    pub const REMOVE_WATCHLIST: &str = "Remove watchlist";
    /// Renames the watchlist shown.
    pub const RENAME_WATCHLIST: &str = "Rename";
    /// The watchlists widget's menu of what it can do.
    pub const WATCHLIST_MENU: &str = "Watchlist";
    /// Adds a symbol to the watchlist shown.
    pub const ADD_SYMBOL: &str = "Add symbol";
    /// The field that finds a share by its code or company.
    pub const FIND_SHARE: &str = "Find a share by code or company";
    /// While the engine looks a share up.
    pub const FINDING_SHARES: &str = "Looking for shares.";
    /// Nothing listed matches what was typed.
    pub const NO_SHARE_FOUND: &str = "No NSE or BSE share matches.";
    /// Looking shares up needs the engine.
    pub const FIND_SHARES_SIGNED_OUT: &str = "Sign in to the engine to look up shares.";
    /// The engine could not look shares up.
    pub const FIND_SHARES_FAILED: &str =
        "The engine could not look up shares. Change the text to try again.";
    /// Takes a symbol off the watchlist shown.
    pub const REMOVE_SYMBOL: &str = "Remove from the watchlist";
    /// Moves a symbol one row up.
    pub const MOVE_UP: &str = "Move up";
    /// Moves a symbol one row down.
    pub const MOVE_DOWN: &str = "Move down";
    /// The heading over the stocks in the add menu.
    pub const STOCKS: &str = "Stocks";
    /// The heading over the options in the add menu.
    pub const OPTIONS: &str = "Options";
    /// The watchlist limit was reached.
    pub const WATCHLIST_LIMIT: &str = "A desk keeps up to ten watchlists.";
    /// A watchlist is full.
    pub const WATCHLIST_FULL: &str = "A watchlist holds up to 50 symbols.";
    /// A symbol already on the watchlist.
    pub const ALREADY_LISTED: &str = "That symbol is already on this watchlist.";
    /// Symbols are not added to a scan view by hand.
    pub const SCAN_VIEW_FIXED: &str = "A scan view lists its scan's matches, so symbols \
        are not added by hand.";
    /// Between the two ends of a range: "between 40 and 60".
    pub const AND: &str = "and";
    /// An empty watchlist.
    pub const EMPTY_WATCHLIST: &str = "This watchlist is empty. Add symbols with Add symbol.";
    /// What clicking a row does.
    pub const WATCHLIST_DETAIL: &str =
        "Click a row to show it on the widget's link colour. Saved with the desk's settings.";
    /// A watchlist that shows a scan's matches.
    pub const SCAN_VIEW: &str = "Scan view";
    /// The scan a scan view shows.
    pub const SCAN: &str = "Scan";
    /// No symbol matches the scan.
    pub const NO_MATCHES: &str = "No symbol matches this scan now.";
    /// How a scan view is worked out.
    pub const SCAN_DETAIL: &str = "Matches of every condition on the one-minute candles, \
        checked as each candle closes.";
    /// The scan that looks for strength.
    pub const SCAN_RSI_STRONG: &str = "RSI above 60";
    /// The scan that looks for weakness.
    pub const SCAN_RSI_WEAK: &str = "RSI below 40";
    /// The scan for a fast EMA over a slow one.
    pub const SCAN_EMA_UP: &str = "Fast EMA above slow";
    /// The scan for MACD over its signal line.
    pub const SCAN_MACD_UP: &str = "MACD above signal";
    /// The scan for heavy volume.
    pub const SCAN_VOLUME: &str = "Volume spike";
    /// The heatmap's source picker.
    pub const HEATMAP_SOURCE: &str = "Symbols";
    /// Every symbol in the market but the options.
    pub const ALL_SYMBOLS: &str = "Every symbol";
    /// What the heatmap shows.
    pub const HEATMAP_DETAIL: &str = "Each tile is one symbol, coloured by its change from \
        the previous close. Click a tile to show it on the widget's link colour.";
    /// The largest companies on NSE, a heatmap's source.
    pub const LARGEST_COMPANIES: &str = "100 largest companies";
    /// Every tile of the heatmap the same size.
    pub const TILES_EQUAL: &str = "Equal";
    /// Each tile as large as its company.
    pub const TILES_BY_SIZE: &str = "By size";
    /// The tiles of a sector together.
    pub const TILES_BY_SECTOR: &str = "By sector";
    /// The tiles whose sector or size NSE's lists do not have.
    pub const TILES_NOT_PLACED: &str = "Not in NSE's lists";
    /// Said with the tiles by size.
    pub const TILES_BY_SIZE_DETAIL: &str = "A tile is as large as all the company's shares \
        are worth. The smallest are drawn a little larger, so that they can be seen.";
    /// Said with the tiles by sector or size, before the day.
    pub const SIZES_OF: &str = "Sizes are NSE's of";
    /// The companies are being read.
    pub const COMPANIES_LATER: &str = "Reading NSE's sizes and sectors.";
    /// They could not be.
    pub const COMPANIES_NONE: &str = "NSE's sizes and sectors could not be read. They are \
        asked for again every minute.";
    /// Nothing to put on the heatmap.
    pub const EMPTY_HEATMAP: &str = "Nothing to show. Pick every symbol or a watchlist \
        with symbols in it.";
    /// Before the heatmap legend's highest step: "above +2.0%".
    pub const ABOVE: &str = "above";
    /// Before the heatmap legend's lowest step: "below -2.0%".
    pub const BELOW: &str = "below";
    /// The heatmap legend's heading.
    pub const LEGEND: &str = "Change from previous close";

    // The utility widgets: pomodoro, calculator, video and the assistant;
    // and the desk's own safety and automation widgets.

    /// The widgets that guard the account and run strategies.
    pub const GROUP_CONTROL: &str = "Control";
    /// The safety widget.
    pub const WIDGET_SAFETY: &str = "Safety";
    /// The automation widget.
    pub const WIDGET_AUTOMATION: &str = "Automation";
    /// The agent widget.
    pub const WIDGET_AGENT: &str = "Agent";

    /// The pomodoro's work period.
    pub const POMODORO_FOCUS: &str = "Focus";
    /// The pomodoro's break between work periods.
    pub const POMODORO_SHORT_BREAK: &str = "Short break";
    /// The pomodoro's break after a round of work periods.
    pub const POMODORO_LONG_BREAK: &str = "Long break";
    /// Starts the timer.
    pub const TIMER_START: &str = "Start";
    /// Pauses the timer.
    pub const TIMER_PAUSE: &str = "Pause";
    /// Puts the period back to its full length.
    pub const TIMER_RESET: &str = "Reset";
    /// Moves on to the next period.
    pub const TIMER_SKIP: &str = "Skip";
    /// The pomodoro's settings menu.
    pub const TIMER_SETTINGS: &str = "Timer settings";
    /// The work period's length.
    pub const FOCUS_MINUTES: &str = "Focus, minutes";
    /// The short break's length.
    pub const SHORT_BREAK_MINUTES: &str = "Short break, minutes";
    /// The long break's length.
    pub const LONG_BREAK_MINUTES: &str = "Long break, minutes";
    /// How many work periods come before a long break.
    pub const ROUNDS_BEFORE_LONG_BREAK: &str = "Sessions before a long break";
    /// Breaks start without a click.
    pub const AUTO_START_BREAKS: &str = "Start breaks by themselves";
    /// Work periods start without a click.
    pub const AUTO_START_FOCUS: &str = "Start focus by itself";
    /// Puts the lengths back to 25, 5 and 15 minutes and four sessions.
    pub const USUAL_TIMES: &str = "Back to the usual times";
    /// Before the session's number: "Session 2 of 4".
    pub const SESSION: &str = "Session";
    /// Between two numbers: "Session 2 of 4".
    pub const OF: &str = "of";
    /// How many work periods were finished.
    pub const SESSIONS_DONE: &str = "Focus sessions done";
    /// What the pomodoro does when a period ends.
    pub const POMODORO_DETAIL: &str =
        "Plays the timer sound when a period ends, unless sounds are off in Settings.";

    /// Clears the calculator.
    pub const CALC_CLEAR: &str = "C";
    /// Takes back the last digit typed.
    pub const CALC_BACK: &str = "Back";
    /// A sum divided by zero.
    pub const CALC_DIVIDE_BY_ZERO: &str = "Cannot divide by zero";
    /// A sum too large to hold exactly.
    pub const CALC_TOO_LARGE: &str = "Too large";
    /// How to use the calculator from the keyboard.
    pub const CALC_DETAIL: &str = "Click the calculator, then type: digits, + - * / %, \
        Enter for =, Backspace and Escape.";

    /// The video link box's hint.
    pub const VIDEO_LINK_HINT: &str = "Paste a YouTube link or video ID";
    /// Saves the pasted video.
    pub const VIDEO_ADD: &str = "Add";
    /// Opens a video in the web browser.
    pub const VIDEO_OPEN: &str = "Open in browser";
    /// Takes a video off the list.
    pub const VIDEO_REMOVE: &str = "Remove";
    /// Before a video's start time: "from 1:20".
    pub const VIDEO_FROM: &str = "from";
    /// Nothing was pasted.
    pub const VIDEO_NOTHING_PASTED: &str = "Paste a video link or ID first.";
    /// The pasted text is not a video this widget reads.
    pub const VIDEO_NOT_A_LINK: &str = "That is not a YouTube link or video ID.";
    /// The video is listed already.
    pub const VIDEO_ALREADY_SAVED: &str = "That video is already on the list.";
    /// The list is full.
    pub const VIDEO_LIST_FULL: &str = "The list holds up to 20 videos.";
    /// No video saved.
    pub const NO_VIDEOS: &str = "No videos saved";
    /// How to save one.
    pub const NO_VIDEOS_DETAIL: &str = "Paste a YouTube link or video ID above to keep it here.";
    /// Why videos do not play in the desk.
    pub const VIDEO_DETAIL: &str = "Videos open in your web browser. The desk plays \
        nothing itself and makes no network calls. The list is saved with the desk's \
        settings.";

    /// The switch that stops new orders.
    pub const KILL_SWITCH: &str = "Kill switch";
    /// What the kill switch does.
    pub const KILL_SWITCH_DETAIL: &str = "While it is on, the desk order gate refuses new orders.";
    /// What the kill switch does when the engine shares it.
    pub const KILL_SWITCH_SHARED: &str = "One switch for Practice and Live, kept by the engine \
        through a restart. While it is on, new orders are refused; you can still close \
        positions.";
    /// What closing everything from the desk reaches.
    pub const KILL_CLOSE_REACH: &str = "In Practice, closing everything closes your Practice \
        account and Live accounts stay open. Pressed in Live, it closes those too.";
    /// The same while the desk is in Live.
    pub const KILL_CLOSE_REACH_LIVE: &str = "You are in Live, so closing everything also cancels \
        the open orders and closes the positions of your Live accounts, with real money.";
    /// The button that stops new orders.
    pub const KILL_STOP: &str = "Stop new orders";
    /// The button that stops new orders and closes everything.
    pub const KILL_CLOSE: &str = "Stop and close everything";
    /// Under that button in the top bar's menu: what it reaches.
    pub const KILL_CLOSE_PRACTICE: &str = "Closes your Practice account. Live stays open.";
    /// The same while the desk is in Live.
    pub const KILL_CLOSE_LIVE: &str = "Closes your Live accounts and Practice.";
    /// The same button once pressed, waiting for the second press.
    pub const KILL_CLOSE_AGAIN: &str = "Press again to close everything";
    /// The kill switch is on, in the top bar.
    pub const KILL_SWITCH_ON: &str = "Kill switch on";
    /// The kill switch is off.
    pub const KILL_SWITCH_OFF: &str = "Off. New orders are taken.";
    /// The kill switch is on and nothing is being closed.
    pub const KILL_STOPPED: &str = "On. New orders are refused.";
    /// The kill switch is on and still closing what is open.
    pub const KILL_CLOSING: &str = "On, and closing. What is still open is closed as soon as it \
        has a live price and its market is open.";
    /// The press has not reached the engine.
    pub const KILL_WAITING: &str = "On in this desk. The engine has not answered yet, so it is \
        told again every few seconds.";
    /// The press can't reach the engine, or the engine doesn't share it.
    pub const KILL_DESK_ONLY: &str = "On in this desk only: it refuses new orders. Anything else \
        that uses the engine may still place them.";
    /// The switch is on, and closing the Live accounts did not finish or is
    /// not known to have.
    pub const KILL_LIVE_OPEN: &str = "On, and Live may still be open. Some Live orders or \
        positions may not be closed: check them at your broker.";
    /// The engine can't read its own record of the switch.
    pub const KILL_UNREADABLE: &str = "Not known. The engine can't read its record of the \
        switch, so new orders may be refused until it can.";
    /// Closing everything was asked for and did not reach the engine, or its
    /// answer was lost.
    pub const KILL_CLOSE_LOST: &str = "The engine did not confirm that anything was closed. This \
        desk refuses new orders. Look at your positions, then press Stop and close everything \
        again if some are open.";
    /// Turning the switch off takes the Live mode.
    pub const KILL_NEEDS_LIVE: &str = "Live accounts were closed with it, or may have been. Switch \
        to Live to turn it off.";
    /// In Live, before turning off a switch that may have left something
    /// open there.
    pub const KILL_LIVE_LEFT: &str = "Some Live orders or positions may still be open. Check \
        them at your broker, or press Stop and close everything again, before you turn it off.";
    /// Turns it off all the same.
    pub const KILL_OFF_ANYWAY: &str = "Turn off, with Live maybe open";
    /// Shortcut: presses the kill switch's first button.
    pub const SHORTCUT_KILL_STOP: &str = "Kill switch: stop new orders";
    /// The card for the day's loss when the engine watches it.
    pub const DAY_LOSS: &str = "Day's loss";
    /// Turns the kill switch off.
    pub const TURN_OFF: &str = "Turn off";
    /// The title over a safety notice.
    pub const SAFETY_NOTICE: &str = "Safety";
    /// The kill switch was turned on.
    pub const KILL_SWITCH_ON_NOTICE: &str = "Kill switch on. The desk order gate refuses \
        new orders until it is turned off.";
    /// The kill switch was turned off.
    pub const KILL_SWITCH_OFF_NOTICE: &str =
        "Kill switch off. The desk order gate takes new orders again.";
    /// The breaker on the day's marked-to-market loss.
    pub const MTM_BREAKER: &str = "MTM breaker";
    /// The breaker is watching.
    pub const ARMED: &str = "Armed";
    /// The breaker has tripped.
    pub const TRIPPED: &str = "Tripped";
    /// The day's marked-to-market P&L.
    pub const DAY_MTM: &str = "Day MTM";
    /// The loss at which the breaker trips.
    pub const DAY_LOSS_LIMIT: &str = "Day loss limit";
    /// How much of the limit the day's loss has used.
    pub const LIMIT_USED: &str = "Limit used";
    /// The breaker tripped.
    pub const BREAKER_TRIPPED_NOTICE: &str = "MTM breaker tripped: the day's loss reached \
        the limit. The desk order gate refuses new orders.";
    /// The limits the desk order gate enforces.
    pub const RISK_LIMITS: &str = "Risk limits";
    /// Lots one order may carry.
    pub const LOTS_PER_ORDER: &str = "Lots per order";
    /// The mode this desk cannot open.
    pub const OTHER_MODES: &str = "Live orders";
    /// Live cannot be opened here.
    pub const LOCKED: &str = "Locked";
    /// What the safety widget shows.
    pub const SAFETY_DETAIL: &str = "The kill switch and the MTM breaker act on the desk \
        order gate. The breaker watches the Practice account's MTM, so it watches nothing \
        until Practice is in effect.";
    /// What the safety widget shows when the engine keeps the switch and
    /// watches the day's loss.
    pub const SAFETY_SHARED_DETAIL: &str = "The engine keeps the kill switch and watches the \
        Practice account's day. Turn the switch off, and change the limits, in Settings, Risk \
        and safety.";
    /// An order refused while the kill switch is on.
    pub const REFUSED_KILL_SWITCH: &str = "The kill switch is on, so new orders are \
        refused. You can still close positions. To turn it off, open Settings, Risk and safety.";
    /// An order refused after the breaker tripped.
    pub const REFUSED_BREAKER: &str = "The MTM breaker has tripped: the day's loss \
        reached the limit, so new orders are refused.";

    /// The saved scans' matches now.
    pub const SCAN_ALERTS: &str = "Scan alerts";
    /// No saved scan matches now.
    pub const NO_SCAN_ALERTS: &str = "No saved scan matches now.";
    /// What the automation widget shows.
    pub const AUTOMATION_DETAIL: &str = "Scan alerts are the saved scans' matches on the \
        market's candles now. Nothing here places an order.";
    // The options tools: the chain's views, the basket, the payoff, the
    // strategy builder and the P&L dashboard.

    /// The widgets that build, price and place multi-leg trades.
    pub const GROUP_TOOLS: &str = "Tools";
    /// The widgets that study past prices.
    pub const GROUP_STUDIES: &str = "Studies";
    /// The basket widget.
    pub const WIDGET_BASKET: &str = "Basket";
    /// The payoff widget.
    pub const WIDGET_PAYOFF: &str = "Payoff";
    /// The strategy builder widget.
    pub const WIDGET_STRATEGY_BUILDER: &str = "Strategy builder";
    /// The P&L dashboard widget.
    pub const WIDGET_PNL_DASHBOARD: &str = "P&L dashboard";

    /// The chain as a table of strikes.
    pub const CHAIN_TABLE: &str = "Table";
    /// The chain's prices by strike, with the open interest drawn small.
    pub const CHAIN_PRICES: &str = "Prices";
    /// The column of the calls' last prices.
    pub const CALL_LTP: &str = "Call LTP";
    /// The column of the puts' last prices.
    pub const PUT_LTP: &str = "Put LTP";
    /// The short name of adding a bought leg to the basket, on a price.
    pub const BUY_SHORT: &str = "B";
    /// The short name of adding a sold leg to the basket, on a price.
    pub const SELL_SHORT: &str = "S";
    /// What the short buy button does.
    pub const ADD_BUY_LEG: &str = "Add a buy leg to the basket";
    /// What the short sell button does.
    pub const ADD_SELL_LEG: &str = "Add a sell leg to the basket";
    /// Under the chain's prices.
    pub const CHAIN_PRICES_DETAIL: &str = "The line under a strike shows open interest: red for \
        calls, green for puts, against the largest shown. In-the-money prices stand on gold.";
    /// The button that says what a widget's figures mean.
    pub const ABOUT_FIGURES: &str = "About these figures";
    /// The chain's Greeks, shaded by size.
    pub const GREEKS_HEATMAP: &str = "Greeks heatmap";
    /// Delta, gamma, theta and vega together.
    pub const GREEKS: &str = "Greeks";
    /// Gamma.
    pub const GAMMA: &str = "Gamma";
    /// Theta.
    pub const THETA: &str = "Theta";
    /// Vega.
    pub const VEGA: &str = "Vega";
    /// An option's value if it expired now.
    pub const INTRINSIC: &str = "Intrinsic";
    /// An option's price above its intrinsic value.
    pub const TIME_VALUE: &str = "Time value";
    /// Open interest counted in lots.
    pub const OI_IN_LOTS: &str = "OI in lots";
    /// Open interest counted in units.
    pub const OI_IN_QUANTITY: &str = "OI in quantity";
    /// A click on a price adds a bought leg.
    pub const CLICK_ADDS_BUY: &str = "Click buys";
    /// A click on a price adds a sold leg.
    pub const CLICK_ADDS_SELL: &str = "Click sells";
    /// The Greeks are for one unit of the underlying.
    pub const PER_UNIT: &str = "per unit";
    /// The Greeks are for every leg together, lots and lot size included.
    pub const PER_POSITION: &str = "per position";
    /// Theta's unit.
    pub const PER_DAY: &str = "per day";
    /// Vega's unit.
    pub const PER_IV_POINT: &str = "per IV point";
    /// What the option chain shows.
    pub const CHAIN_DETAIL: &str = "Priced with the core's Black-76 on the synthetic \
        future from put-call parity. Greeks are per unit: theta per day, vega per IV point.";
    /// What a press on a NIFTY price does.
    pub const PRESS_ADDS_LEG: &str = "Click a price to add a leg to the basket.";
    /// What a press on any other index's or share's price does.
    pub const PRESS_SHOWS_OPTION: &str = "Click a price to show that option on the chart, \
        depth and order ticket of the same link colour. B and S add it to the basket.";
    /// Under the option chain on the live prices.
    pub const CHAIN_LIVE_DETAIL: &str = "The nearest expiry, live from your broker: IV and \
        Greeks as it sends them, or worked out from the last prices where it sends none, per \
        unit (theta per day, vega per IV point); the synthetic future \
        from put-call parity on the last prices. Open interest is in lots; OI change needs the \
        open's figure, which the feed does not send.";
    /// Why a later expiry shows no open interest and cannot be placed.
    pub const LATER_EXPIRY_NOTE: &str = "Later expiries are priced for looking at and for \
        payoffs. Only the nearest trades, and the open interest covers only that one.";
    /// How the heatmap is shaded.
    pub const HEATMAP_SHADING: &str = "Each column is shaded from its own lowest to its \
        highest value.";
    /// A leg went into the basket.
    pub const LEG_ADDED: &str = "Added to the basket.";
    /// The basket is full.
    pub const BASKET_FULL: &str = "The basket holds up to 20 legs.";
    /// A leg of another index or share than the basket's.
    pub const BASKET_OTHER_UNDERLYING: &str = "A basket holds one index's or share's legs. Place \
        or clear this one before you add another's.";
    /// A leg the order gate would refuse, checked before any leg is sent.
    pub const BASKET_NOT_PLACED: &str = "No leg was sent.";

    /// A bought leg.
    pub const BUY: &str = "Buy";
    /// A sold leg.
    pub const SELL: &str = "Sell";
    /// The future, as a leg.
    pub const FUT: &str = "FUT";
    /// Every leg's lots are taken this many times.
    pub const MULTIPLIER: &str = "Multiplier";
    /// Places every leg of the basket.
    pub const PLACE_BASKET: &str = "Place basket";
    /// Empties the basket.
    pub const CLEAR_BASKET: &str = "Clear basket";
    /// Takes a leg out of the basket.
    pub const REMOVE_LEG: &str = "Remove leg";
    /// The basket's legs.
    pub const LEGS: &str = "Legs";
    /// Premium paid less premium received, at market.
    pub const NET_PREMIUM: &str = "Net premium";
    /// Premium is paid.
    pub const DEBIT: &str = "Debit";
    /// Premium is received.
    pub const CREDIT: &str = "Credit";
    /// Every leg is placed at the market price.
    pub const AT_MARKET: &str = "At market";
    /// The basket's empty state.
    pub const EMPTY_BASKET: &str = "The basket is empty";
    /// How to fill it.
    pub const EMPTY_BASKET_DETAIL: &str = "Click a price in the option chain, or add a \
        strategy from the strategy builder.";
    /// What the basket does.
    pub const BASKET_DETAIL: &str = "Each leg goes as its own order through the desk order \
        gate, which sends it to the engine's Practice account in Practice and to your broker \
        in Live. Legs you buy are sent first, and legs you sell wait until those have filled, so nothing is sold \
        without its hedge. A leg that was not sent stays in the basket. Only the nearest \
        expiry trades. The basket \
        is kept for this run of the desk and is not saved.";
    /// A basket with nothing in it was not placed.
    pub const BASKET_EMPTY_REFUSED: &str = "The basket is empty, so nothing was placed.";
    /// A basket with a leg on an expiry that does not trade was not placed.
    pub const BASKET_LATER_EXPIRY: &str = "A leg is on an expiry that does not trade \
        here, so nothing was placed.";
    /// A basket with a leg over the lots limit was not placed.
    pub const BASKET_TOO_MANY_LOTS: &str = "A leg's lots times the multiplier are more than \
        one order may carry, so nothing was placed.";
    /// The gate refused a leg part way through.
    pub const BASKET_STOPPED: &str = "The desk order gate refused a leg, so the legs after \
        it were not sent. They stay in the basket.";
    /// A leg bought first rests at its limit, so the legs to sell wait.
    pub const HEDGE_OPEN: &str = "This leg has not filled yet, so the legs to sell were not \
        sent. They stay in the basket: place them once it has filled.";
    /// A leg bought first was refused, so the legs to sell wait.
    pub const HEDGE_REFUSED: &str = "This leg was refused, so the legs to sell were not \
        sent. They stay in the basket.";
    /// Nobody knows whether a leg bought first was placed.
    pub const HEDGE_UNKNOWN: &str = "Nobody knows whether this leg was placed, so the legs to \
        sell were not sent. Check your orders and positions before you place them.";
    /// Live began or ended, or another account was picked, half way.
    pub const BASKET_MOVED: &str = "The mode or the account for orders changed meanwhile, so the \
        legs left were not sent. They stay in the basket.";
    /// The engine refused a leg after the others went.
    pub const LEG_REFUSED_STAYS: &str = "A leg that was refused stays in the basket.";
    /// The basket's legs are on their way.
    pub const PLACING_BASKET: &str = "Placing the basket. Legs to sell go once the legs you \
        buy have filled.";
    /// Before the count of legs sent: "Legs sent: 3 of 3".
    pub const LEGS_SENT: &str = "Legs sent";

    /// The payoff when the first leg expires.
    pub const AT_EXPIRY: &str = "At expiry";
    /// The day the second payoff line is priced on.
    pub const TARGET_DAY: &str = "Target day";
    /// A change to every leg's IV, in points.
    pub const IV_CHANGE: &str = "IV change";
    /// The unit of an IV change.
    pub const POINTS: &str = "points";
    /// Where the payoff crosses zero.
    pub const BREAKEVENS: &str = "Breakevens";
    /// The payoff never crosses zero.
    pub const NO_BREAKEVEN: &str = "None";
    /// The most the legs can make at expiry.
    pub const MAX_PROFIT: &str = "Max profit";
    /// The most the legs can lose at expiry.
    pub const MAX_LOSS: &str = "Max loss";
    /// A profit or loss with no bound.
    pub const UNLIMITED: &str = "Unlimited";
    /// The chance the legs end in profit at expiry.
    pub const POP: &str = "Probability of profit";
    /// The Greeks of every leg together.
    pub const NET_GREEKS: &str = "Net Greeks";
    /// The payoff's x axis.
    pub const FUTURE_AT_EXPIRY: &str = "Future at expiry";
    /// The payoff's empty state.
    pub const EMPTY_PAYOFF: &str = "No legs to price";
    /// How to fill it.
    pub const EMPTY_PAYOFF_DETAIL: &str = "Add legs to the basket from the option chain or \
        the strategy builder.";
    /// What the payoff shows.
    pub const PAYOFF_DETAIL: &str = "At expiry of the first leg to expire, and on the target \
        day priced with the core's Black-76. Probability of profit is on \
        the nearest expiry's forward and at-the-money IV. Net Greeks are for every leg \
        together: theta per day, vega per IV point.";
    /// A leg had no IV, so the nearest strike's was used.
    pub const NEAREST_IV_NOTE: &str = "A leg's strike has no IV, so its price before expiry \
        uses the nearest strike's IV on the same side.";

    /// Strategies for a rising market.
    pub const BULLISH: &str = "Bullish";
    /// Strategies for a falling market.
    pub const BEARISH: &str = "Bearish";
    /// Strategies for a market that stays put.
    pub const NEUTRAL: &str = "Neutral";
    /// Strategies for a large move either way.
    pub const OTHERS: &str = "Others";
    /// Buy a call, sell a higher call.
    pub const BULL_CALL_SPREAD: &str = "Bull call spread";
    /// Sell a put, buy a lower put.
    pub const BULL_PUT_SPREAD: &str = "Bull put spread";
    /// Buy a put, sell a lower put.
    pub const BEAR_PUT_SPREAD: &str = "Bear put spread";
    /// Sell a call, buy a higher call.
    pub const BEAR_CALL_SPREAD: &str = "Bear call spread";
    /// Sell the at-the-money call and put.
    pub const SHORT_STRADDLE: &str = "Short straddle";
    /// Sell an out-of-the-money call and put.
    pub const SHORT_STRANGLE: &str = "Short strangle";
    /// A short strangle with bought wings.
    pub const IRON_CONDOR: &str = "Iron condor";
    /// Buy the at-the-money call and put.
    pub const LONG_STRADDLE: &str = "Long straddle";
    /// Buy an out-of-the-money call and put.
    pub const LONG_STRANGLE: &str = "Long strangle";
    /// Buy a lower and a higher call, sell two at the money.
    pub const LONG_CALL_BUTTERFLY: &str = "Long call butterfly";
    /// Puts a strategy's legs in the basket.
    pub const ADD_TO_BASKET: &str = "Add to basket";
    /// The strikes between a strategy's legs.
    pub const STRIKE_GAP: &str = "Strikes apart";
    /// What the strategy builder does.
    pub const STRATEGY_DETAIL: &str = "Legs are built around the at-the-money strike of the \
        chosen expiry. Nothing is placed here: Add to basket puts the legs in the basket.";

    /// The strategy builder cannot build the strategy on the strikes listed.
    pub const NO_STRATEGY_STRIKES: &str = "Not enough strikes";
    /// Under it.
    pub const NO_STRATEGY_STRIKES_DETAIL: &str = "This strategy needs strikes on both sides of \
        the money that are not listed. Pick another strategy, expiry or underlying.";

    /// Profit and loss for the day, by position.
    pub const BY_POSITION: &str = "By position";
    /// Positions in profit.
    pub const WINNERS: &str = "Winners";
    /// Positions in loss.
    pub const LOSERS: &str = "Losers";
    /// The position that made the most.
    pub const BEST_POSITION: &str = "Best position";
    /// The position that lost the most.
    pub const WORST_POSITION: &str = "Worst position";
    /// The day's highest P&L.
    pub const NO_BOOK: &str = "No bids or offers yet.";
    /// The day's lowest price, at the left of its range.
    pub const DAYS_LOW: &str = "Today's low";
    /// The day's highest price, at the right of its range.
    pub const DAYS_HIGH: &str = "Today's high";
    /// The day's highest P&L.
    pub const DAY_HIGH_PNL: &str = "Day's high";
    /// The day's lowest P&L.
    pub const DAY_LOW_PNL: &str = "Day's low";
    /// Orders that filled.
    pub const ORDERS_FILLED: &str = "Orders filled";
    /// Orders that were refused.
    pub const ORDERS_REFUSED: &str = "Orders refused";
    /// The value of every fill.
    pub const TURNOVER: &str = "Turnover";
    /// What the P&L dashboard shows.
    pub const PNL_DASHBOARD_DETAIL: &str = "In Practice, this shows the Practice \
        account's P&L, open and booked, how it moved today and what each position made.";

    // Notices: the toasts and the history behind the bell.

    /// The bell's name, and the history's heading.
    pub const NOTICES: &str = "Notices";
    /// After the count of unread notices: "3 unread".
    pub const UNREAD: &str = "unread";
    /// Every category.
    pub const ALL_NOTICES: &str = "All";
    /// Fills and refusals.
    pub const NOTICES_ORDERS: &str = "Orders";
    /// Safety blocks.
    pub const NOTICES_SAFETY: &str = "Safety";
    /// The app and its connections.
    pub const NOTICES_SYSTEM: &str = "System";
    /// The decision model and the Studio.
    pub const NOTICES_AI: &str = "AI";
    /// Marks one notice read.
    pub const MARK_READ: &str = "Mark read";
    /// Marks every notice shown read.
    pub const MARK_ALL_READ: &str = "Mark all read";
    /// Deletes one notice from the history.
    pub const DISMISS: &str = "Dismiss";
    /// Deletes every notice shown.
    pub const CLEAR_NOTICES: &str = "Clear";
    /// Closes a safety toast, marking it read.
    pub const ACKNOWLEDGE: &str = "Acknowledge";
    /// Closes the history.
    pub const CLOSE: &str = "Close";
    /// A notice not yet read.
    pub const NOTICE_UNREAD: &str = "Unread";
    /// The history's empty state.
    pub const NO_NOTICES: &str = "No notices";
    /// What goes into the history.
    pub const NO_NOTICES_DETAIL: &str = "Fills and refusals, safety blocks and alerts are \
        kept here, and stay after the desk restarts.";
    /// Where the history is kept and its keys.
    pub const NOTICES_DETAIL: &str = "The newest 5,000 are kept, in the FlintTrade \
        workspace when there is one. Up and Down move, Enter opens, R marks read, Delete \
        dismisses and Esc closes.";
    /// The history could not be opened.
    pub const NOTICES_NOT_SAVED: &str = "The notice history could not be opened, so notices \
        are kept for this run only.";
    /// The history's search box.
    pub const SEARCH_NOTICES: &str = "Search notices";
    /// Before the count of notices listed: "Showing the newest 200 of 1,234".
    pub const SHOWING_NEWEST: &str = "Showing the newest";
    /// A saved scan started matching.
    pub const SCAN_ALERT: &str = "Scan alert";
    /// Before a scan's new matches: "RSI strong now matches: NIFTY FUT".
    pub const NOW_MATCHES: &str = "now matches";

    // The futures basis.

    /// The straddle widget's basis view, and the future less spot.
    pub const BASIS: &str = "Basis";
    /// The synthetic future less spot.
    pub const SYNTHETIC_BASIS: &str = "Synthetic basis";
    /// The basis as a share of spot.
    pub const BASIS_PERCENT: &str = "Basis %";
    /// The synthetic future less the future.
    pub const PARITY_GAP: &str = "Parity less future";
    /// What the basis view shows.
    pub const BASIS_DETAIL: &str = "Spot is the future less its carry at the market's rate \
        to expiry, so the future trades at fair value and its basis is that carry, shrinking \
        to nothing at expiry. The synthetic future comes from put-call parity on the chain.";
}

/// Words for the Settings panel: its groups and sections, the profile, the
/// window and tray, the sections the engine owns, and the profile menu.
///
/// The engine's sections are shown read-only until the desk reads them from
/// the engine, and say so; none of them changes how or whether an order is
/// sent.
pub mod settings {
    // Groups, in the order the section list shows them.
    /// The group for who is using the desk and how it locks.
    pub const GROUP_ACCOUNT: &str = "Account";
    /// The group for how the desk looks, sounds and behaves.
    pub const GROUP_PREFERENCES: &str = "Preferences";
    /// The group for the trading settings the engine owns.
    pub const GROUP_TRADING: &str = "Trading";
    /// The group for data, the system and the app itself.
    pub const GROUP_SYSTEM: &str = "Data and system";

    // Sections beside the ones the desk had (Appearance, Shortcuts,
    // Sounds, Logs and PIN lock, in `desk`).
    /// The display name, the mode and the Live lock.
    pub const PROFILE: &str = "Profile";
    /// The password, the PIN and the authenticator.
    pub const SECURITY: &str = "Security";
    /// What closing the window does.
    pub const WINDOW: &str = "Window";
    /// The risk limits and the desk order gate's limits.
    pub const RISK: &str = "Risk and safety";
    /// Practice capital and its data.
    pub const PRACTICE: &str = "Practice";
    /// Broker accounts.
    pub const BROKERS: &str = "Brokers";
    /// The desk's files and the engine's stores.
    pub const DATA: &str = "Data";
    /// The graphics check and the engine's health.
    pub const SYSTEM: &str = "System";
    /// The version, the licence and the credits.
    pub const ABOUT: &str = "About";

    // Profile.
    /// The display name's label.
    pub const DISPLAY_NAME: &str = "Display name";
    /// The name shown when none is set.
    pub const DEFAULT_NAME: &str = "Trader";
    /// Under the display name.
    pub const DISPLAY_NAME_DETAIL: &str = "Shown in the profile menu. \
        Kept on this computer only, up to 40 characters.";
    /// Saves the display name.
    pub const SAVE_NAME: &str = "Save name";
    /// A name that is too long.
    pub const NAME_TOO_LONG: &str = "That name is longer than 40 characters.";
    /// The name was saved.
    pub const NAME_SAVED: &str = "Name saved.";
    /// The mode's label.
    pub const MODE: &str = "Mode";
    /// Under the mode: the two modes and what each needs.
    pub const MODE_DETAIL: &str = "Practice and Live both need a connected broker. \
        Practice opens once the engine confirms the session and a broker is connected; \
        Live comes after the order path has moved and passed its checks.";
    /// The Live lock's label.
    pub const LIVE_ORDERS: &str = "Live orders";
    /// Under the Live lock: it is locked and cannot be unlocked here.
    pub const LIVE_LOCKED_DETAIL: &str = "Live stays locked until the order path passes \
        its checks and you sign it off. Nothing in Settings unlocks it.";
    /// The session's label, over Lock.
    pub const SESSION: &str = "Session";
    /// Under Lock, with no PIN.
    pub const SESSION_NO_PIN: &str = "This workspace has no PIN, so the desk cannot be locked. \
        Set a PIN in FlintTrade to lock it.";

    // Window.
    /// The tray setting's label.
    pub const ON_CLOSE: &str = "When the window is closed";
    /// Closing the window hides the desk to the tray.
    pub const HIDE_TO_TRAY: &str = "Keep running in the tray";
    /// Closing the window asks to quit.
    pub const ASK_TO_QUIT: &str = "Ask to quit";
    /// Under the tray setting.
    pub const ON_CLOSE_DETAIL: &str = "In the tray the desk keeps running, with its idle \
        lock and sounds. Show desk, Lock, Settings and Quit are in the tray's menu.";
    /// Whether the computer is kept awake.
    pub const AWAKE: &str = "While a position is open";
    /// It is.
    pub const AWAKE_ON: &str = "Keep this computer awake";
    /// It is not.
    pub const AWAKE_OFF: &str = "Let it sleep";
    /// Under the setting.
    pub const AWAKE_DETAIL: &str = "A sleeping computer gets no prices, so it watches no stop. \
        This holds only while the position's market is open. Closing a laptop's lid can still \
        put it to sleep.";
    /// What the system is told, which some systems show.
    pub const AWAKE_REASON: &str = "FlintTrade is watching an open position";
    /// No tray host was found, so closing asks to quit whatever is chosen.
    pub const NO_TRAY: &str = "This desktop shows no tray icon, so closing the window \
        asks to quit whatever is chosen here.";

    // The engine's sections.
    /// The badge on a setting the engine owns.
    pub const IN_THE_ENGINE: &str = "Kept by the engine";
    /// At the top of a section the engine owns.
    pub const ENGINE_NOTE: &str = "FlintTrade's engine keeps these. They show here once you \
        are signed in to it, under System.";
    /// Risk: the heading over the desk order gate's fixed limits.
    pub const DESK_LIMITS: &str = "Desk order gate";
    /// Risk: the lots one order may carry.
    pub const LOTS_PER_ORDER: &str = "Lots in one order";
    /// Risk: the day loss at which the breaker trips.
    pub const BREAKER_LOSS: &str = "MTM breaker trips at a day loss of";
    /// Risk: under the desk limits.
    pub const DESK_LIMITS_DETAIL: &str = "Checked on this desk before an order goes to the \
        engine.";
    /// Risk: the heading over the order limits.
    pub const ORDER_LIMITS: &str = "Order limits";
    /// Risk: under the order limits.
    pub const ORDER_LIMITS_DETAIL: &str = "Checked on every new order, in Practice and Live. \
        They never stop you closing a position. An order from this desk still carries at \
        most your lots, so a larger position closes in several orders. You can change any of \
        them, or turn it off with 0. AI keeps the starting value of one you turn off.";
    /// Risk: the PIN's box beside Turn off.
    pub const KILL_PIN: &str = "PIN to turn it off";
    /// The switch is being turned off.
    pub const KILL_TURNING_OFF: &str = "Turning off...";
    /// The engine refused, with no reason given.
    pub const KILL_REFUSED: &str = "Not turned off. The engine gave no reason.";
    /// The engine did not answer.
    pub const KILL_NOT_KNOWN: &str = "The engine did not answer. Look at the switch again in a \
        few seconds.";
    /// Risk: the heading over [`LIMITS_LOST_DETAIL`].
    pub const LIMITS_LOST: &str = "Your order limits can't be read";
    /// Risk: what follows while the engine can't read the limits.
    pub const LIMITS_LOST_DETAIL: &str = "Until they can be, no new order is placed, and a \
        losing day does not close your positions. You can still close them yourself. If this \
        stays, restart FlintTrade.";
    /// Risk: a limit's range, under its box: `From 1 to 500`.
    #[must_use]
    pub fn limit_range(least: &str, most: &str) -> String {
        format!("From {least} to {most}")
    }
    /// Risk: after a count of seconds.
    pub const SECONDS: &str = "seconds";
    /// Risk: a limit that is switched off.
    pub const LIMIT_OFF: &str = "Off";
    /// Risk: a limit that 0 switches off.
    pub const ZERO_IS_OFF: &str = "0 turns it off.";
    /// Risk: beside [`ZERO_IS_OFF`]'s place, for a limit that has a percent
    /// and an amount in rupees.
    pub const BOTH_ZERO_IS_OFF: &str = "It is off when both the percent and the rupees are 0.";
    /// Risk: the PIN box.
    pub const LIMITS_PIN: &str = "Your PIN";
    /// Risk: saves the limits that were changed.
    pub const SAVE_LIMITS: &str = "Save limits";
    /// Risk: the limits are being saved.
    pub const SAVING_LIMITS: &str = "Saving";
    /// Risk: the limits were saved.
    pub const LIMITS_SAVED: &str = "Saved. New orders are checked against these limits now.";
    /// Risk: whether the limits were saved is not known.
    pub const LIMITS_NOT_KNOWN: &str = "The engine did not answer, so check the limits before \
        you place an order.";
    /// Risk: the engine refused the change without saying why.
    pub const LIMITS_REFUSED: &str = "The limits were not changed.";
    /// Risk: the heading over the Live accounts that can be paused.
    pub const PAUSE_ACCOUNTS: &str = "Pause a Live account";
    /// Risk: under it.
    pub const PAUSE_ACCOUNTS_DETAIL: &str = "A paused account takes no new Live orders, yours or \
        AI's. You can still close positions and cancel orders there. Letting orders in again \
        takes your PIN.";
    /// Risk: the box for the PIN that ends a pause.
    pub const RESUME_PIN: &str = "Your PIN, to let orders in again";
    /// Risk: pauses an account.
    pub const PAUSE_ACCOUNT: &str = "Pause new orders";
    /// Risk: ends the pause.
    pub const RESUME_ACCOUNT: &str = "Let orders in again";
    /// Risk: after the name of a paused account.
    pub const ACCOUNT_IS_PAUSED: &str = "Paused";
    /// Risk: after the name of one that is not.
    pub const ACCOUNT_TAKES_ORDERS: &str = "Takes new orders";
    /// Risk: an account was paused.
    pub const ACCOUNT_PAUSED: &str = "Paused. No new Live order goes to this account.";
    /// Risk: a pause was ended.
    pub const ACCOUNT_RESUMED: &str = "New Live orders can go to this account again.";
    /// Risk: whether the pause changed is not known.
    pub const PAUSE_NOT_KNOWN: &str = "The engine did not answer, so check here whether the \
        account is paused.";
    /// Risk: the heading over AI's Live permission.
    pub const AI_LIVE: &str = "AI trading in Live";
    /// Risk: under it.
    pub const AI_LIVE_DETAIL: &str = "Lets one AI trade one Live account until a day you choose, \
        even on a morning you have not signed in. Your order limits still apply, and the kill \
        switch ends it. Live orders are locked in this version, so no AI trades Live yet.";
    /// Risk: no AI has the permission.
    pub const AI_LIVE_NONE: &str = "No AI may trade Live.";
    /// Risk: the engine can't read the permission.
    pub const AI_LIVE_LOST: &str = "Not known. The engine can't read it now, so no AI can trade \
        Live.";
    /// Risk: the cloud model.
    pub const AI_CODEX: &str = "ChatGPT (Codex)";
    /// Risk: the local model.
    pub const AI_STUDIO: &str = "Unsloth Studio";
    /// Risk: the permission in force.
    #[must_use]
    pub fn ai_live_until(ai: &str, account: &str, until: &str) -> String {
        format!("{ai} may trade Live on {account} until the end of {until}.")
    }
    /// Risk: the permission after its last day.
    #[must_use]
    pub fn ai_live_over(ai: &str, account: &str, until: &str) -> String {
        format!(
            "{ai}'s permission on {account} ended on {until}. It can still close or cancel what \
             is open there. Stop it to end that too."
        )
    }
    /// Risk: over the permission's changes.
    pub const AI_LIVE_HISTORY: &str = "Changes to it, newest first";
    /// Risk: a change whose time was not kept.
    pub const AI_LIVE_NO_TIME: &str = "Time not known";
    /// Risk: it was given.
    #[must_use]
    pub fn ai_live_given(ai: &str, account: &str, until: &str) -> String {
        format!("{ai} allowed on {account} until {until}")
    }
    /// Risk: it was taken away.
    #[must_use]
    pub fn ai_live_stopped(ai: &str, account: &str) -> String {
        format!("{ai} stopped on {account}")
    }
    /// Risk: the kill switch ended it.
    #[must_use]
    pub fn ai_live_killed(ai: &str, account: &str) -> String {
        format!("{ai} stopped on {account} by the kill switch")
    }
    /// Risk: over the choice of AI.
    pub const AI_LIVE_WHICH: &str = "Which AI";
    /// Risk: over the choice of account.
    pub const AI_LIVE_ACCOUNT: &str = "Which account";
    /// Risk: over the choice of last day.
    pub const AI_LIVE_LAST_DAY: &str = "Last day";
    /// Risk: there is no account to choose.
    pub const AI_LIVE_NO_ACCOUNT: &str = "No broker account is connected, so there is nothing to \
        allow. Connect one first.";
    /// Risk: the accounts can't be read.
    pub const AI_LIVE_ACCOUNTS_LOST: &str = "Your broker accounts can't be read now, so none can \
        be chosen.";
    /// Risk: gives the permission.
    pub const AI_LIVE_GIVE: &str = "Allow";
    /// Risk: gives the permission in place of the one there.
    pub const AI_LIVE_REPLACE: &str = "Allow this instead";
    /// Risk: ends the permission.
    pub const AI_LIVE_STOP: &str = "Stop AI trading in Live";
    /// Risk: the change is on its way.
    pub const AI_LIVE_ASKING: &str = "Asking the engine...";
    /// Risk: the engine refused without saying why.
    pub const AI_LIVE_REFUSED: &str = "Nothing was changed. The engine gave no reason.";
    /// Risk: the engine did not answer.
    pub const AI_LIVE_NOT_KNOWN: &str = "The engine did not answer. Look at this again in a few \
        seconds. The kill switch stops every AI.";
    /// Risk: the heading over the Practice account's day.
    pub const PRACTICE_DAY: &str = "Practice today";
    /// Risk: the money the day began with.
    pub const DAY_OPENING: &str = "Money at the start of the day";
    /// Risk: the day's P&L.
    pub const DAY_PNL: &str = "P&L today";
    /// Risk: the loss at which new entries stop.
    pub const DAY_PAUSES_AT: &str = "New orders pause at a loss of";
    /// Risk: the loss at which everything is closed.
    pub const DAY_CLOSES_AT: &str = "Everything is closed at a loss of";
    /// Risk: new entries are stopped today.
    pub const DAY_PAUSED: &str = "New orders are paused until tomorrow. You can still close \
        positions.";
    /// Risk: everything was closed today.
    pub const DAY_CLOSED: &str = "Today's loss reached your limit, so everything was closed. \
        New orders start again tomorrow.";
    /// Risk: the heading over the engine's limits.
    pub const ENGINE_LIMITS: &str = "Engine limits";
    /// Risk: new orders pause after this day loss, in percent.
    pub const DAILY_LOSS_PAUSE: &str = "Daily-loss pause";
    /// Risk: new orders stop after this day loss, in percent.
    pub const DAILY_LOSS_STOP: &str = "Daily-loss hard stop";
    /// Risk: the day's MTM loss limit, in rupees.
    pub const MTM_STOP: &str = "MTM stop-loss";
    /// Risk: the day's MTM profit target, in rupees.
    pub const MTM_TARGET: &str = "MTM target";
    /// Risk: the capital the daily-loss percentages are taken from.
    pub const RISK_CAPITAL: &str = "Opening risk capital";
    /// Risk: the most positions open at once.
    pub const MAX_POSITIONS: &str = "Most open positions";
    /// Risk: the most margin in use, in percent.
    pub const MAX_MARGIN: &str = "Most margin in use";
    /// Risk: the largest net delta.
    pub const MAX_NET_DELTA: &str = "Largest net delta";
    /// Risk: the largest net vega.
    pub const MAX_NET_VEGA: &str = "Largest net vega";
    /// Brokers: the accounts and their sign-in.
    pub const BROKER_ACCOUNTS: &str = "Broker accounts and sign-in";
    /// Brokers: the rate limits and credential rotation.
    pub const BROKER_LIMITS: &str = "Rate limits and credential rotation";
    /// Data: the heading over the desk's own files.
    pub const DESK_FILES: &str = "This desk's files";
    /// Data: under the desk's files.
    pub const DESK_FILES_DETAIL: &str = "Kept in the FlintTrade folder of this computer's \
        settings folder. Each is written whole through a temporary file, so a crash never \
        leaves half a file.";
    /// Data: the layouts file.
    pub const FILE_LAYOUTS: &str = "Layouts";
    /// Data: the look file.
    pub const FILE_LOOK: &str = "Look";
    /// Data: the settings file.
    pub const FILE_SETTINGS: &str = "Settings";
    /// Data: the watchlists and saved scans file.
    pub const FILE_WATCHLISTS: &str = "Watchlists and scans";
    /// Data: the videos file.
    pub const FILE_VIDEOS: &str = "Videos";
    /// Data: the sounds folder.
    pub const FILE_SOUNDS: &str = "Sounds";
    /// Data: the heading over the engine's stores.
    pub const ENGINE_DATA: &str = "Engine data";
    /// Data: where the engine keeps its fast and archive stores.
    pub const STORAGE_FOLDERS: &str = "Storage folders";
    /// Data: downloading price history from the broker.
    pub const HISTORY_DOWNLOADS: &str = "History downloads";
    /// Data: the symbols history is downloaded for.
    pub const DOWNLOAD_LIST: &str = "Download list";
    /// Data: recording ticks and how long they are kept.
    pub const TICK_RETENTION: &str = "Tick capture and retention";
    /// System: the graphics check's label.
    pub const GRAPHICS: &str = "Graphics";
    /// System: a graphics card draws the desk.
    pub const GRAPHICS_CARD: &str = "Graphics card";
    /// System: the processor draws the desk.
    pub const GRAPHICS_SOFTWARE: &str = "Drawn by the processor (software rendering)";
    /// System: a Mac's graphics processor draws the desk.
    pub const GRAPHICS_METAL: &str = "Graphics processor (Metal)";
    /// System: no adapter was reported.
    pub const GRAPHICS_UNKNOWN: &str = "No graphics adapter reported";
    /// System: the check has not run yet.
    pub const GRAPHICS_NOT_CHECKED: &str = "Not checked yet";
    /// System: the heading over the engine's health.
    pub const ENGINE_HEALTH: &str = "Engine health";
    /// System: the broker, storage, disk, memory and processor.
    pub const HEALTH_FIGURES: &str = "Broker, storage, disk, memory and processor";
    /// System: how long orders take at each broker.
    pub const ORDER_LATENCY: &str = "Order latency by broker";
    /// About: the version's label.
    pub const VERSION: &str = "Version";
    /// About: the licence's label.
    pub const LICENCE: &str = "Licence";
    /// About: the licence.
    pub const LICENCE_NAME: &str = "GNU AGPL, version 3 only";
    /// About: the typefaces' label.
    pub const TYPEFACES: &str = "Typefaces";
    /// About: the typefaces the desk ships and their licence.
    pub const TYPEFACES_CREDIT: &str = "Barlow and Geist Mono, under the SIL Open Font License";
    /// About: under the credits.
    pub const ABOUT_DETAIL: &str = "FlintTrade is free software. You can share and change it \
        under the GNU Affero General Public License, version 3 only.";
    /// About: the button to the site of who makes it.
    pub const MAKER: &str = "by churtlabs";
    /// That site.
    pub const MAKER_SITE: &str = "https://www.churtlabs.workers.dev";

    // The profile menu in the top bar.
    /// The profile button's name for screen readers.
    pub const PROFILE_MENU: &str = "Profile menu";
    /// The size tile's label.
    pub const SIZE: &str = "Size";
    /// Beside the default text size.
    pub const DEFAULT: &str = "Default";
}

/// The System panel's words: the desk's link to the engine, the engine's
/// health, order latency by broker and the audit log. Shown in Settings,
/// System, while the desk reads the engine over this computer's loopback
/// address.
pub mod system {
    // The link.
    /// The heading over the link to the engine.
    pub const ENGINE: &str = "Engine";
    /// The engine address's label.
    pub const ENGINE_ADDRESS: &str = "Engine address";
    /// Under the address.
    pub const ENGINE_ADDRESS_DETAIL: &str = "Set in desk-settings.json beside the layout. \
        Only an address on this computer is used.";
    /// The link's first look.
    pub const CHECKING: &str = "Checking the engine";
    /// The engine did not answer.
    pub const NOT_RUNNING: &str = "The engine is not running";
    /// Under [`NOT_RUNNING`].
    pub const NOT_RUNNING_DETAIL: &str = "Start FlintTrade on this computer to see its \
        health here. Practice needs it.";
    /// The address is not on this computer, or not one the desk reads.
    pub const NOT_LOCAL: &str = "The engine address is not on this computer";
    /// Under [`NOT_LOCAL`].
    pub const NOT_LOCAL_DETAIL: &str = "The desk sends its session only to an http address \
        on this computer, such as http://127.0.0.1:5100.";
    /// No account yet.
    pub const NOT_SET_UP: &str = "FlintTrade is not set up yet";
    /// Under [`NOT_SET_UP`].
    pub const NOT_SET_UP_DETAIL: &str = "Finish setting up FlintTrade, then sign in here.";
    /// Sign-in is locked after wrong passwords.
    pub const ACCOUNT_LOCKED: &str = "Sign-in is locked after too many wrong tries";
    /// Under [`ACCOUNT_LOCKED`].
    pub const ACCOUNT_LOCKED_DETAIL: &str = "Unlock the account in FlintTrade, then sign in here.";
    /// Start-up is paused in the engine.
    pub const ENGINE_PAUSED: &str = "The engine has paused its start-up";
    /// Under [`ENGINE_PAUSED`].
    pub const ENGINE_PAUSED_DETAIL: &str = "Open FlintTrade to see why and settle it.";
    /// The engine runs and the desk has no session.
    pub const SIGNED_OUT: &str = "Not signed in to the engine";
    /// Under [`SIGNED_OUT`].
    pub const SIGNED_OUT_DETAIL: &str = "Sign in with your FlintTrade password to see the \
        engine's health, order latency and audit log. The session is kept in memory only, \
        ends at 08:00 IST or when the desk locks or quits, and your password is never saved.";
    /// The engine stopped taking the session.
    pub const SESSION_ENDED: &str = "The engine session ended";
    /// Under [`SESSION_ENDED`].
    pub const SESSION_ENDED_DETAIL: &str = "Sign in again to go on reading the engine.";
    /// The engine answered something the desk cannot read.
    pub const UNREADABLE: &str = "The engine answered in a way the desk cannot read";
    /// Under [`UNREADABLE`].
    pub const UNREADABLE_DETAIL: &str = "The desk and the engine may be from different \
        releases. The desk's log has the details.";
    /// Signed in, before the name.
    pub const SIGNED_IN_AS: &str = "Signed in as";
    /// Under the signed-in line.
    pub const SIGNED_IN_DETAIL: &str = "Read only. The desk reads the engine every 30 \
        seconds while this section is open, and changes nothing there.";
    /// When the session ends, before the time.
    pub const SESSION_UNTIL: &str = "Session ends";
    /// Read last, before the time.
    pub const READ_AT: &str = "Read at";

    // Signing in.
    /// The password's label.
    pub const PASSWORD: &str = "Password";
    /// The authenticator code's label.
    pub const AUTHENTICATOR_CODE: &str = "Authenticator code";
    /// Under the authenticator code.
    pub const AUTHENTICATOR_DETAIL: &str = "The six digits your authenticator app shows now, \
        or a backup code.";
    /// The sign-in window's title.
    pub const SIGN_IN_TITLE: &str = "Sign in to FlintTrade";
    /// What the password is for.
    pub const SIGN_IN_WHY: &str = "Your PIN opens this desk. Your password opens your broker \
        accounts, live prices and Practice. It is asked for each time FlintTrade starts or is \
        unlocked, and never saved.";
    /// Closes the sign-in window without signing in.
    pub const NOT_NOW: &str = "Not now";
    /// Signs in.
    pub const SIGN_IN: &str = "Sign in";
    /// Signs out.
    pub const SIGN_OUT: &str = "Sign out";
    /// While signing in.
    pub const SIGNING_IN: &str = "Signing in";
    /// Reads the engine again now.
    pub const REFRESH: &str = "Read now";
    /// The password or the code was wrong.
    pub const WRONG_SIGN_IN: &str = "The password or the authenticator code is wrong.";
    /// The engine's sign-in limit.
    pub const TOO_MANY_TRIES: &str = "Too many sign-in tries. Wait a minute and try again.";
    /// The sign-in failed for another reason.
    pub const SIGN_IN_FAILED: &str = "The engine did not sign you in. Try again.";

    // Health.
    /// The engine's overall state's label.
    pub const OVERALL: &str = "Overall";
    /// The broker sessions' label.
    pub const BROKER_SESSIONS: &str = "Broker sessions";
    /// The stores' label.
    pub const STORAGE: &str = "Storage";
    /// The disk's label.
    pub const DISK: &str = "Disk";
    /// The host's memory's label.
    pub const MEMORY: &str = "Memory";
    /// The engine's own memory's label.
    pub const ENGINE_MEMORY: &str = "Engine's own memory";
    /// The processor's label.
    pub const PROCESSOR: &str = "Processor";
    /// The graphics card's label, on the engine's computer.
    pub const GRAPHICS_MEMORY: &str = "Graphics memory";
    /// The network's label.
    pub const NETWORK: &str = "Network";
    /// Between used and total.
    pub const OF: &str = "of";
    /// Before the bytes sent.
    pub const SENT: &str = "Sent";
    /// Before the bytes received.
    pub const RECEIVED: &str = "Received";
    /// After a core count.
    pub const CORES: &str = "cores";
    /// After "1 of 2", for broker sessions.
    pub const BROKERS_SIGNED_IN: &str = "signed in";
    /// Before the broker accounts that are not signed in.
    pub const NOT_SIGNED_IN: &str = "Not signed in";
    /// Gigabytes.
    pub const GB: &str = "GB";
    /// Megabytes.
    pub const MB: &str = "MB";
    /// Between an order and its price.
    pub const AT: &str = "at";
    /// No broker account yet.
    pub const NO_BROKERS: &str = "No broker accounts";
    /// Not measured or not reported.
    pub const NOT_MEASURED: &str = "Not measured";
    /// Storage the engine did not check.
    pub const NOT_CHECKED: &str = "Not checked";
    /// Stores that opened.
    pub const STORES_OPEN: &str = "files open";
    /// The engine did not send its health.
    pub const NO_HEALTH: &str = "The engine did not send its health.";

    // Conditions.
    /// Working.
    pub const HEALTHY: &str = "Healthy";
    /// Working with a fault.
    pub const DEGRADED: &str = "Degraded";
    /// Not working.
    pub const FAULT: &str = "Fault";
    /// A state the desk does not know.
    pub const UNKNOWN: &str = "Unknown";

    // Order latency.
    /// The broker column.
    pub const BROKER: &str = "Broker";
    /// The order count column.
    pub const ORDERS: &str = "Orders";
    /// The mean column.
    pub const AVERAGE: &str = "Average";
    /// The median column.
    pub const P50: &str = "p50";
    /// The 95th percentile column.
    pub const P95: &str = "p95";
    /// The 99th percentile column.
    pub const P99: &str = "p99";
    /// After a time in milliseconds.
    pub const MS: &str = "ms";
    /// No order timed yet.
    pub const NO_LATENCY: &str = "No order has been timed since the engine started.";

    // The audit log.
    /// The heading over the action log.
    pub const ACTIONS: &str = "Recent actions";
    /// Under the action log's heading.
    pub const ACTIONS_DETAIL: &str = "Sign-ins, mode changes, the kill switch and other \
        actions, newest first. Remote sign-ins and Live unlocks will show here too.";
    /// The heading over the order and safety audit.
    pub const ORDER_AUDIT: &str = "Today's order and safety audit";
    /// Under the order audit's heading.
    pub const ORDER_AUDIT_DETAIL: &str = "Orders and safety checks from the engine's \
        hash-chained audit log, newest first.";
    /// The time column.
    pub const TIME: &str = "Time";
    /// The action column.
    pub const ACTION: &str = "Action";
    /// The who column.
    pub const WHO: &str = "By";
    /// The event column.
    pub const EVENT: &str = "Event";
    /// The details column.
    pub const DETAILS: &str = "Details";
    /// Nothing logged.
    pub const NO_ACTIONS: &str = "Nothing logged yet.";
    /// Nothing in today's audit.
    pub const NO_EVENTS: &str = "Nothing in today's audit yet.";
    /// The session may not read the audit log.
    pub const AUDIT_NOT_ALLOWED: &str = "This session may not read the audit log.";
    /// The audit log is not open in the engine.
    pub const AUDIT_NOT_OPEN: &str = "The engine's audit log is not open.";
    /// A time the desk could not read.
    pub const NO_TIME: &str = "Time not known";
    /// The engine's own account in the action log.
    pub const BY_ENGINE: &str = "Engine";

    // Audit verdicts.
    /// A check that let the order through.
    pub const PASSED: &str = "passed";
    /// A check that stopped the order.
    pub const REFUSED: &str = "refused";

    /// A dotted action code from the engine's action log, in words. A code the
    /// desk does not know is shown as it is.
    #[must_use]
    pub fn action(code: &str) -> &str {
        match code {
            "auth.login" => "Signed in",
            "auth.logout" => "Signed out",
            "auth.failed_login" => "Sign-in refused",
            "auth.pin_failed" => "Wrong PIN",
            "auth.totp_failed" => "Wrong authenticator code",
            "auth.rate_limit_hit" => "Too many sign-in tries",
            "auth.password_changed" => "Password changed",
            "auth.totp_regenerated" => "Authenticator replaced",
            "auth.backup_codes_regenerated" => "Backup codes replaced",
            "auth.dek_rotated" => "Vault key replaced",
            "mode.transitioned" => "Mode changed",
            "settings.changed" => "Setting changed",
            "killswitch.engaged" => "Kill switch on",
            "killswitch.released" => "Kill switch off",
            "order.placed" => "Order placed",
            "order.modified" => "Order changed",
            "order.cancelled" => "Order cancelled",
            "order.rejected" => "Order refused",
            "position.opened" => "Position opened",
            "position.closed" => "Position closed",
            "position.adjusted" => "Position adjusted",
            "strategy.started" => "Strategy started",
            "strategy.stopped" => "Strategy stopped",
            "strategy.errored" => "Strategy failed",
            "bracket.created" => "Bracket order set",
            "bracket.exited" => "Bracket order closed",
            "sandbox.session_started" => "Practice started",
            "sandbox.session_reset" => "Practice reset",
            "gateway.credential.connect" => "Broker account added",
            "gateway.credential.disconnect" => "Broker account removed",
            "gateway.credential.rotate" | "gateway.credential.rotated" => "Broker key replaced",
            "gateway.session.refresh" => "Broker session renewed",
            "gateway.session.expire" => "Broker session ended",
            "audit.chain_break" => "Audit chain broken",
            "audit.chain_restored" => "Audit chain restored",
            "audit.frozen" => "Audit log frozen",
            "audit.unfrozen" => "Audit log unfrozen",
            "mcp.tool.call" => "Assistant tool asked",
            "mcp.tool.result" => "Assistant tool answered",
            "mcp.tool.error" => "Assistant tool failed",
            other => other,
        }
    }

    /// An event type from the engine's order and safety audit, in words. A type
    /// the desk does not know is shown as it is.
    #[must_use]
    pub fn audit_event(code: &str) -> &str {
        match code {
            "ORDER_PLACED" => "Order placed",
            "ORDER_MODIFIED" => "Order changed",
            "ORDER_CANCELLED" => "Order cancelled",
            "ORDER_REJECTED" => "Order refused",
            "ORDER_OUTCOME_UNKNOWN" => "Order with no clear answer",
            "BROKER_ACCOUNT_MUTATION_SETTLED" => "Broker account changed",
            "SAFETY_CHECK" => "Safety check",
            "KILL_SWITCH_ACTIVATED" => "Kill switch on",
            "KILL_SWITCH_RESET" => "Kill switch off",
            "KILL_SWITCH_LATCHED" => "Kill switch on (host)",
            "KILL_SWITCH_UNLATCHED" => "Kill switch off (host)",
            "LOGIN" => "Signed in",
            other => other,
        }
    }
}

/// The Journal screen's words.
pub mod journal {
    use crate::en_in;
    use crate::engine::Traded;

    /// The screen's title, in the menus and the window bar.
    pub const TITLE: &str = "Journal";

    // Tabs.
    /// The scores tab.
    pub const PERFORMANCE: &str = "Performance";
    /// The days tab.
    pub const CALENDAR: &str = "Calendar";
    /// The per-trade figures tab.
    pub const BREAKDOWN: &str = "Breakdown";
    /// The list of fills.
    pub const FILLS: &str = "Fills";
    /// The day's note.
    pub const NOTES: &str = "Notes";

    // The range.
    /// The first day's box.
    pub const FROM: &str = "From";
    /// The last day's box.
    pub const TO: &str = "To";
    /// The strategy box.
    pub const STRATEGY: &str = "Strategy";
    /// The strategy box when empty.
    pub const ALL_STRATEGIES: &str = "All strategies";
    /// Reads the range typed.
    pub const SHOW: &str = "Show";
    /// A quick range.
    pub const TODAY: &str = "Today";
    /// A quick range.
    pub const WEEK: &str = "7 days";
    /// A quick range.
    pub const MONTH: &str = "This month";
    /// A quick range.
    pub const QUARTER: &str = "90 days";
    /// A quick range.
    pub const YEAR: &str = "This year";
    /// The From box is not a day.
    pub const BAD_START: &str = "Write the first day as YYYY-MM-DD, such as 2026-12-14.";
    /// The To box is not a day.
    pub const BAD_END: &str = "Write the last day as YYYY-MM-DD, such as 2026-12-16.";
    /// From is after To.
    pub const REVERSED: &str = "The first day is after the last day.";

    // Why there is nothing to show.
    /// The heading when the engine is not signed in.
    pub const NEEDS_ENGINE: &str = "The journal needs the engine";
    /// Under [`NEEDS_ENGINE`].
    pub const NEEDS_ENGINE_DETAIL: &str = "The journal shows the fills FlintTrade records \
        and your daily notes. Press Sign in at the top of the desk to read \
        them. Nothing is shown until then.";
    /// Opens Settings at System.
    pub const OPEN_SYSTEM: &str = "Open System settings";
    /// The engine stopped answering.
    pub const NOT_RUNNING: &str = "The engine is not running";
    /// Under [`NOT_RUNNING`].
    pub const NOT_RUNNING_DETAIL: &str = "Start FlintTrade on this computer, then press \
        Sign in at the top of the desk.";
    /// The session ran out.
    pub const SESSION_ENDED: &str = "The engine session ended";
    /// Under [`SESSION_ENDED`].
    pub const SESSION_ENDED_DETAIL: &str = "Press Sign in at the top of the desk to \
        read the journal.";
    /// The engine answered something the desk cannot read.
    pub const UNREADABLE: &str = "The journal could not be read";
    /// Under [`UNREADABLE`].
    pub const UNREADABLE_DETAIL: &str = "The engine answered in a way the desk does not \
        understand. The desk log has the detail.";
    /// The session may not read the journal.
    pub const NOT_ALLOWED: &str = "This engine session may not read the journal.";
    /// The engine has not opened its trade journal.
    pub const NOT_OPEN: &str = "The engine's trade journal is not open yet. Try again \
        in a moment.";
    /// While reading.
    pub const READING: &str = "Reading the journal";
    /// Reads again.
    pub const REFRESH: &str = "Refresh";
    /// No fill in the range.
    pub const NO_FILLS: &str = "No fills were recorded on these days.";
    /// Fills, but none closed.
    pub const NO_CLOSED: &str = "None of these fills closed a position, so there is \
        nothing to score yet.";

    // Scores.
    /// A tile.
    pub const NET_PNL: &str = "Net P&L";
    /// A tile.
    pub const TRADES: &str = "Closed fills";
    /// A tile.
    pub const WIN_RATE: &str = "Win rate";
    /// A tile.
    pub const PROFIT_FACTOR: &str = "Profit factor";
    /// The profit factor with no loss to divide by.
    pub const NO_LOSSES: &str = "No losses";
    /// A tile.
    pub const EXPECTANCY: &str = "Expectancy";
    /// Under [`EXPECTANCY`].
    pub const PER_TRADE: &str = "Per closed fill";
    /// A tile.
    pub const AVERAGE_WIN: &str = "Average win";
    /// A tile.
    pub const AVERAGE_LOSS: &str = "Average loss";
    /// A tile.
    pub const REWARD_TO_RISK: &str = "Reward to risk";
    /// A tile.
    pub const BEST_TRADE: &str = "Best fill";
    /// A tile.
    pub const WORST_TRADE: &str = "Worst fill";
    /// A tile.
    pub const MAX_DRAWDOWN: &str = "Largest drawdown";
    /// A heading.
    pub const EQUITY: &str = "Equity curve";
    /// Under [`EQUITY`].
    pub const EQUITY_DETAIL: &str = "Running net P&L after each closed fill.";
    /// A heading.
    pub const STREAKS: &str = "Streaks";
    /// A tile.
    pub const STREAK: &str = "Current streak";
    /// A tile.
    pub const LONGEST_WINS: &str = "Longest winning run";
    /// A tile.
    pub const LONGEST_LOSSES: &str = "Longest losing run";
    /// No streak.
    pub const NONE: &str = "None";
    /// A heading.
    pub const BY_MONTH: &str = "By month";
    /// A heading.
    pub const BY_WEEKDAY: &str = "By weekday";
    /// A heading.
    pub const BY_SYMBOL: &str = "By symbol";
    /// Monday to Sunday, short.
    pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

    // Calendar.
    /// Moves the calendar back a month.
    pub const PREVIOUS: &str = "Previous month";
    /// Moves the calendar on a month.
    pub const NEXT: &str = "Next month";
    /// Back to this month.
    pub const THIS_MONTH: &str = "This month";
    /// A tile.
    pub const TRADING_DAYS: &str = "Trading days";
    /// A tile.
    pub const GREEN_DAYS: &str = "Green days";
    /// A tile.
    pub const RED_DAYS: &str = "Red days";
    /// The legend's ends.
    pub const LOSS: &str = "Loss";
    /// The legend's ends.
    pub const GAIN: &str = "Gain";
    /// Under the calendar.
    pub const CALENDAR_DETAIL: &str = "Net P&L of the closed fills on each IST day. The \
        darker the day, the larger it was against the largest day shown.";

    // Breakdown.
    /// A tile.
    pub const AVERAGE_PER_TRADE: &str = "Average per closed fill";
    /// A heading.
    pub const HOLDING: &str = "Holding time";
    /// Under [`HOLDING`].
    pub const HOLDING_DETAIL: &str = "Estimated from the first to the last closed fill \
        of a symbol in one day.";
    /// Holding time was not measured.
    pub const NO_HOLDING: &str = "Not measured: no symbol closed more than once in a day.";
    /// A tile.
    pub const AVERAGE: &str = "Average";
    /// A tile.
    pub const MEDIAN: &str = "Median";
    /// A tile.
    pub const SHORTEST: &str = "Shortest";
    /// A tile.
    pub const LONGEST: &str = "Longest";
    /// A heading.
    pub const WEEKLY_WIN_RATE: &str = "Win rate by week";
    /// A heading.
    pub const MONTHLY_WIN_RATE: &str = "Win rate by month";
    /// A heading.
    pub const BEST_DAYS: &str = "Best days";
    /// A heading.
    pub const WORST_DAYS: &str = "Worst days";
    /// A heading.
    pub const INSTRUMENTS: &str = "Instruments";
    /// A heading.
    pub const REWARD_SPREAD: &str = "Wins by multiple of the average loss";
    /// No loss to measure by.
    pub const NO_REWARD_SPREAD: &str = "No losses to measure the wins by.";

    // Fills.
    /// A column.
    pub const TIME: &str = "Time";
    /// A column.
    pub const SYMBOL: &str = "Symbol";
    /// A column.
    pub const EXCHANGE: &str = "Exchange";
    /// A column.
    pub const SIDE: &str = "Side";
    /// A column.
    pub const QUANTITY: &str = "Quantity";
    /// A column.
    pub const PRICE: &str = "Price";
    /// A column.
    pub const VALUE: &str = "Value";
    /// A column.
    pub const PNL: &str = "P&L";
    /// A column.
    pub const CHARGES: &str = "Charges";
    /// A filter.
    pub const ALL: &str = "All";
    /// A side.
    pub const BUY: &str = "Buy";
    /// A side.
    pub const SELL: &str = "Sell";
    /// The symbol search box when empty.
    pub const SEARCH_SYMBOL: &str = "Search symbol";
    /// Copies the rows shown.
    pub const COPY_CSV: &str = "Copy as CSV";
    /// After copying.
    pub const COPIED: &str = "Copied";
    /// No row matches the search.
    pub const NO_MATCH: &str = "No fills match the search.";
    /// A fill with no readable time.
    pub const NO_TIME: &str = "No time";
    /// The CSV's first line.
    #[must_use]
    pub fn csv_header(kind: Traded) -> String {
        format!(
            "Time (IST),Symbol,Exchange,Side,Quantity,Price,Value,P&L,Charges,{}",
            group(kind)
        )
    }

    // Whose fills.
    /// The two views of the journal.
    #[must_use]
    pub const fn traded(kind: Traded) -> &'static str {
        match kind {
            Traded::Practice => "Practice",
            Traded::AtBrokers => "At your brokers",
        }
    }
    /// What a fill is filed under: its strategy, or its account.
    #[must_use]
    pub const fn group(kind: Traded) -> &'static str {
        match kind {
            Traded::Practice => STRATEGY,
            Traded::AtBrokers => "Account",
        }
    }
    /// The heading over the results of each.
    #[must_use]
    pub const fn by_group(kind: Traded) -> &'static str {
        match kind {
            Traded::Practice => "By strategy",
            Traded::AtBrokers => "By account",
        }
    }
    /// Over the brokers' trades: what may be missing, and why.
    pub const AT_BROKERS_DETAIL: &str = "Real trades at the brokers you are signed in to, \
        also those made in another app. A broker lists only the day's trades, so a day \
        FlintTrade did not run is not here. A closing trade shows no result when the cost \
        of what it closed is not known, and is then left out of the totals. Charges are \
        estimates.";
    /// No broker trade in the range.
    pub const NO_BROKER_FILLS: &str = "No trades at your brokers were seen on these days.";

    // Notes.
    /// The note box when empty.
    pub const NOTE_PLACEHOLDER: &str = "What went well today, and what to change tomorrow";
    /// Under the box.
    pub const NOTE_DETAIL: &str = "Saved to the engine a moment after you stop typing. \
        Only today's note, in IST, is shown here.";
    /// While reading the note.
    pub const READING_NOTE: &str = "Reading the note";
    /// No note saved yet.
    pub const NO_NOTE_YET: &str = "No note yet";
    /// Changed, not sent.
    pub const UNSAVED: &str = "Not saved yet";
    /// On its way.
    pub const SAVING: &str = "Saving";
    /// The engine did not take it.
    pub const SAVE_FAILED: &str = "Not saved. Your text stays here and is sent again \
        when you type.";
    /// Over the engine's size limit.
    pub const NOTE_TOO_LONG: &str = "The note is too long to save. Shorten it to save it.";
    /// The note could not be read.
    pub const NOTE_LOCKED: &str = "The note could not be read, so it cannot be changed \
        here. Try again to read it.";
    /// Reads the note again.
    pub const TRY_AGAIN: &str = "Try again";
    /// Empties the note.
    pub const CLEAR: &str = "Clear";

    /// `14 Dec 2026 to 16 Dec 2026`.
    #[must_use]
    pub fn range(start: &str, end: &str) -> String {
        if start == end {
            start.to_owned()
        } else {
            format!("{start} to {end}")
        }
    }

    /// The note when the engine cut the range.
    #[must_use]
    pub fn slice_note(shown: u64, total: u64) -> String {
        format!(
            "Showing the first {} of {} fills. Narrow the days to score them all.",
            count(shown),
            count(total)
        )
    }

    fn count(value: u64) -> String {
        en_in::quantity(i64::try_from(value).unwrap_or(i64::MAX))
    }

    fn plural(n: usize, one: &str, many: &str) -> String {
        let n = u64::try_from(n).unwrap_or(u64::MAX);
        format!("{} {}", count(n), if n == 1 { one } else { many })
    }

    /// `3 fills`.
    #[must_use]
    pub fn fills(n: usize) -> String {
        plural(n, "fill", "fills")
    }

    /// `3 wins`.
    #[must_use]
    pub fn wins(n: usize) -> String {
        plural(n, "win", "wins")
    }

    /// `1 loss`.
    #[must_use]
    pub fn losses(n: usize) -> String {
        plural(n, "loss", "losses")
    }

    /// `4 positions measured`.
    #[must_use]
    pub fn positions(n: usize) -> String {
        format!("{} measured", plural(n, "position", "positions"))
    }

    /// `12 words`.
    #[must_use]
    pub fn word_count(n: usize) -> String {
        plural(n, "word", "words")
    }

    /// `3 won, 2 lost`.
    #[must_use]
    pub fn won_and_lost(wins: usize, losses: usize) -> String {
        format!(
            "{} won, {} lost",
            count(u64::try_from(wins).unwrap_or(u64::MAX)),
            count(u64::try_from(losses).unwrap_or(u64::MAX))
        )
    }

    /// Under the Net P&L tile.
    #[must_use]
    pub fn gross_and_charges(gross: &str, charges: &str, unknown: usize) -> String {
        format!("Gross {gross}, charges {charges}{}", left_out(unknown))
    }

    /// After charges that leave some fills out.
    fn left_out(unknown: usize) -> String {
        if unknown == 0 {
            return String::new();
        }
        format!(", not known for {}", plural(unknown, "fill", "fills"))
    }

    /// `1.85 : 1`.
    #[must_use]
    pub fn ratio(value: &str) -> String {
        format!("{value} : 1")
    }

    /// Fills restored from a backup, left out of the scores.
    #[must_use]
    pub fn restored(n: usize) -> String {
        format!(
            "{} restored from a backup {} left out of the scores.",
            plural(n, "fill", "fills"),
            if n == 1 { "is" } else { "are" }
        )
    }

    /// `Week 51, 2026`.
    #[must_use]
    pub fn week(year: i32, week: u8) -> String {
        format!("Week {week}, {year}")
    }

    /// A holding time in minutes: `45 min`, `2 h 05 min`.
    #[must_use]
    pub fn held(minutes: flinttrade_core::Decimal) -> String {
        let whole = rust_decimal::prelude::ToPrimitive::to_i64(&minutes.round()).unwrap_or(0);
        if whole < 1 {
            return "Under 1 min".to_owned();
        }
        if whole < 60 {
            return format!("{whole} min");
        }
        format!("{} h {:02} min", en_in::quantity(whole / 60), whole % 60)
    }

    /// A reward bucket's label, edges in tenths: `0 to 0.5 ×`, `3 × and over`.
    #[must_use]
    pub fn reward_bucket(low: u32, high: Option<u32>) -> String {
        let tenths = |v: u32| {
            if v.is_multiple_of(10) {
                format!("{}", v / 10)
            } else {
                format!("{}.{}", v / 10, v % 10)
            }
        };
        match high {
            Some(high) => format!("{} to {} ×", tenths(low), tenths(high)),
            None => format!("{} × and over", tenths(low)),
        }
    }

    /// A calendar day with closed fills, for the pointer.
    #[must_use]
    pub fn day_detail(date: &str, pnl: &str, fills_closed: usize) -> String {
        format!("{date}: {pnl} over {}", fills(fills_closed))
    }

    /// A calendar day with none.
    #[must_use]
    pub fn no_trades_on(date: &str) -> String {
        format!("{date}: no closed fills")
    }

    /// A filter chip: `Buy (4)`.
    #[must_use]
    pub fn filter_label(word: &str, n: usize) -> String {
        format!("{word} ({})", count(u64::try_from(n).unwrap_or(u64::MAX)))
    }

    /// The Fills tab's footer.
    #[must_use]
    pub fn footer(n: usize, realised: &str, charges: Option<&str>, unknown: usize) -> String {
        match charges {
            Some(charges) => format!(
                "{}, realised {realised}, charges {charges}{}",
                fills(n),
                left_out(unknown)
            ),
            None => format!("{}, realised {realised}", fills(n)),
        }
    }

    /// `Notes for 16 Dec 2026`.
    #[must_use]
    pub fn notes_for(date: &str) -> String {
        format!("Notes for {date}")
    }

    /// `Saved at 10:31:00 IST`.
    #[must_use]
    pub fn saved_at(clock: &str) -> String {
        format!("Saved at {clock}")
    }
}

/// The first ten minutes: the window that makes the account and lays the
/// desk out.
pub mod first_run {
    /// The window's title.
    pub const TITLE: &str = "Set up FlintTrade";
    /// The step bar, left to right.
    pub const STEPS: [&str; 6] = ["Welcome", "Account", "Trading", "Broker", "Limits", "Ready"];
    /// Goes to the next step.
    pub const NEXT: &str = "Continue";
    /// Goes back a step.
    pub const BACK: &str = "Back";
    /// Leaves a step for later.
    pub const LATER: &str = "Do this later";
    /// While the desk is locked.
    pub const LOCKED: &str = "The desk is locked. Unlock it to carry on here.";

    /// Step 1's heading.
    pub const WELCOME: &str = "Welcome to FlintTrade";
    /// What it is.
    pub const WELCOME_DETAIL: &str = "Charts, options, orders and your own strategies in one \
        app that runs on this computer. You start in Practice, where orders use pretend money.";
    /// The heading over the risk.
    pub const RISK: &str = "Before you start";
    /// What the regulator found: the share of individual traders in equity
    /// futures and options who lost money in 2025-26 (SEBI, August 2026).
    pub const RISK_FIGURE: &str = "87.7%";
    /// What the figure is.
    pub const RISK_MEANING: &str = "of individual traders in equity futures and options lost \
        money in the year to March 2026, by SEBI's own study.";
    /// What that means here.
    pub const RISK_DETAIL: &str = "Trade only with money you can afford to lose. FlintTrade \
        gives you tools, not advice, and nothing in it promises a profit.";
    /// The tick that lets setup go on.
    pub const RISK_TICK: &str = "I understand that I can lose money";

    /// Step 2's heading.
    pub const ACCOUNT: &str = "Make your account";
    /// Under it.
    pub const ACCOUNT_DETAIL: &str = "It stays on this computer. Nobody at FlintTrade can see it \
        or open it for you, so keep the password somewhere safe.";
    /// A box.
    pub const USERNAME: &str = "Username";
    /// Its rule.
    pub const USERNAME_RULE: &str = "3 to 32 letters, digits, _ or -.";
    /// A box.
    pub const EMAIL: &str = "Email";
    /// Its rule.
    pub const EMAIL_RULE: &str = "Kept on this computer. Nothing is sent to it.";
    /// What is wrong with it.
    pub const EMAIL_WRONG: &str = "Type a whole email address.";
    /// A box.
    pub const PASSWORD: &str = "Password";
    /// Its rule.
    pub const PASSWORD_RULE: &str = "8 characters or more.";
    /// A box.
    pub const PASSWORD_AGAIN: &str = "Password again";
    /// The two differ.
    pub const PASSWORDS_DIFFER: &str = "The two passwords are not the same.";
    /// A box.
    pub const PIN: &str = "PIN";
    /// Its rule.
    pub const PIN_RULE: &str = "6 digits. It unlocks the desk and confirms changes to limits.";
    /// Not six digits.
    pub const PIN_WRONG: &str = "Type 6 digits.";
    /// Too easy to guess.
    pub const PIN_EASY: &str = "Too easy to guess. Mix the digits.";
    /// A box.
    pub const PIN_AGAIN: &str = "PIN again";
    /// The two differ.
    pub const PINS_DIFFER: &str = "The two PINs are not the same.";
    /// Makes the account.
    pub const MAKE: &str = "Make account";
    /// While the engine makes it.
    pub const MAKING: &str = "Making your account";
    /// Step 2's heading when an earlier setup stopped half way.
    pub const FINISH: &str = "Finish setting up";
    /// Under it.
    pub const FINISH_DETAIL: &str = "Your account is made, but setup stopped before the end. \
        Type its password to carry on.";
    /// A box, for an account that has an authenticator.
    pub const CODE: &str = "Authenticator code";
    /// Carries on.
    pub const CARRY_ON: &str = "Carry on";
    /// Tries the last part again.
    pub const TRY_AGAIN: &str = "Try again";

    /// The engine does not answer.
    pub const NOT_RUNNING: &str = "FlintTrade's engine is not answering. Start FlintTrade, then \
        try again.";
    /// The password is wrong.
    pub const WRONG: &str = "That password or code is wrong.";
    /// The engine's limit.
    pub const TOO_MANY: &str = "Too many tries. Wait a minute, then try again.";
    /// An account was made in the meantime.
    pub const EXISTS: &str = "There is already an account on this computer. Type its password \
        to carry on.";
    /// Anything else.
    pub const FAILED: &str = "That did not work. Try again.";
    /// The account is made, but the rest did not finish.
    pub const UNFINISHED: &str = "Your account is made, but setup could not finish. Try again.";

    /// Step 3's heading.
    pub const TRADE: &str = "How do you trade?";
    /// Under it.
    pub const TRADE_DETAIL: &str = "Choose all that fit. Each one puts a layout at the top of \
        your desk, and you can change them at any time.";
    /// Kinds of trader: the name, then what the layout holds.
    pub const LEARNING: (&str, &str) = ("I am learning", "Chart, positions and options");
    /// Buys options.
    pub const BUY_OPTIONS: (&str, &str) = ("I buy options", "One-click trading beside the chain");
    /// Sells options.
    pub const SELL_OPTIONS: (&str, &str) = ("I sell options", "Straddle, open interest and payoff");
    /// Scalps.
    pub const SCALP: (&str, &str) = ("I scalp", "One-click trading with calls and puts");
    /// Trades futures.
    pub const FUTURES: (&str, &str) = ("I trade futures", "A large chart beside your positions");
    /// Trades shares within the day.
    pub const SHARES_TODAY: (&str, &str) = ("I trade shares in a day", "Watchlists and a chart");
    /// Holds for days or weeks.
    pub const HOLD: (&str, &str) = (
        "I hold for days or weeks",
        "Holdings, watchlists and a chart",
    );
    /// Buys today, sells tomorrow.
    pub const TOMORROW: (&str, &str) = (
        "I buy today, sell tomorrow",
        "Holdings, watchlists and a chart",
    );
    /// Pledges holdings for margin.
    pub const PLEDGE: (&str, &str) = (
        "I pledge shares for margin",
        "Holdings, pledged shares and margin",
    );
    /// Runs strategies.
    pub const STRATEGIES: (&str, &str) = ("I run my own strategies", "Strategies, P&L and a chart");

    /// Step 4's heading.
    pub const BROKER: &str = "Connect your broker";
    /// Under it.
    pub const BROKER_DETAIL: &str = "FlintTrade shows your holdings and margin from your broker, \
        and takes live prices from it.";
    /// Opens the broker page.
    pub const BROKER_OPEN: &str = "Connect a broker";
    /// Opens it for another one.
    pub const BROKER_ANOTHER: &str = "Connect another";
    /// None yet.
    pub const BROKER_NONE: &str = "No broker connected yet";
    /// While that is read.
    pub const BROKER_READING: &str = "Checking your brokers";
    /// The engine does not give them.
    pub const BROKER_NOT_OPEN: &str = "FlintTrade can't list broker accounts right now, or this \
        version doesn't do it yet. You can go on, and look again in Settings, Brokers.";
    /// Without one.
    pub const BROKER_WITHOUT: &str = "Without a broker the desk opens, but charts and options \
        stay empty and Practice orders wait.";

    /// How many broker accounts are connected.
    #[must_use]
    pub fn brokers_connected(count: usize) -> String {
        if count == 1 {
            "1 broker account connected".to_owned()
        } else {
            format!("{count} broker accounts connected")
        }
    }

    /// Step 5's heading.
    pub const LIMITS: &str = "Limits that protect you";
    /// Under it.
    pub const LIMITS_DETAIL: &str = "These are on from the start, and the engine checks them on \
        every new order.";
    /// A limit that is not on.
    pub const OFF: &str = "Off";
    /// While they are read.
    pub const LIMITS_READING: &str = "Reading your limits";
    /// The engine does not give them.
    pub const LIMITS_NOT_OPEN: &str = "The limits can't be shown right now, or this version \
        doesn't show them yet. FlintTrade sends no new order while it can't read them.";
    /// Opens them in Settings.
    pub const LIMITS_CHANGE: &str = "Change limits";

    /// Step 6's heading.
    pub const READY: &str = "Your desk is ready";
    /// Under it.
    pub const READY_DETAIL: &str = "Orders use pretend money in Practice, and your broker is never \
        sent one.";
    /// The same, before a broker is connected.
    pub const READY_NO_BROKER: &str = "Look around freely. Prices, and Practice orders with \
        pretend money, start once a broker is connected in Settings.";
    /// A row: the account.
    pub const ROW_ACCOUNT: &str = "Account";
    /// A row: the layouts.
    pub const ROW_LAYOUTS: &str = "Layouts";
    /// A row: the brokers.
    pub const ROW_BROKER: &str = "Broker";
    /// A row: the mode.
    pub const ROW_MODE: &str = "Mode";
    /// The mode.
    pub const MODE_PRACTICE: &str = "Practice";
    /// The mode, before a broker is connected.
    pub const MODE_WAITS: &str = "None yet: Practice starts once a broker is connected";
    /// The mode, while the desk reads it from the engine.
    pub const MODE_READING: &str = "Practice, once you open the desk";
    /// Closes the window on the desk.
    pub const OPEN_DESK: &str = "Open the desk";
}

/// Signing in to a broker, signing in again and removing an account.
pub mod broker_sign_in {
    /// Goes back to the list of brokers.
    pub const BACK: &str = "Back to brokers";
    /// Starts signing in to a broker.
    pub const CONNECT: &str = "Connect";
    /// Signs an account in again.
    pub const SIGN_IN_AGAIN: &str = "Sign in again";
    /// Starts removing an account.
    pub const REMOVE: &str = "Remove";

    /// The address to give the broker.
    pub const REDIRECT_URL: &str = "Redirect URL";
    /// Copies [`REDIRECT_URL`].
    pub const COPY_URL: &str = "Copy URL";
    /// After copying.
    pub const COPIED: &str = "Copied";
    /// Step 1's words.
    pub const APP_DETAIL: &str = "Brokers call it an app, but nothing is installed. It gives \
        you the key and secret that let FlintTrade in. When its page asks for a redirect \
        URL, give it this one:";
    /// Step 2's heading.
    pub const KEYS_HEADING: &str = "2. Copy the key and secret here";
    /// The heading over the boxes when there is no page of the broker's.
    pub const DETAILS_HEADING: &str = "Your details";
    /// Over the boxes of an account FlintTrade has keys for.
    pub const KEEP_KEYS: &str = "Leave these empty to use the ones FlintTrade keeps.";
    /// The account's name in FlintTrade.
    pub const LABEL: &str = "Name to show (optional)";
    /// In the name's box while empty.
    pub const LABEL_HINT: &str = "For example, My F&O account";
    /// Under the boxes: where they go.
    pub const KEPT_NOTE: &str = "FlintTrade keeps these encrypted on this computer.";
    /// The client id has something in it that is not taken.
    pub const BAD_ID: &str = "Use letters, digits and . _ : @ + - only.";
    /// While the engine asks the broker.
    pub const SIGNING_IN: &str = "Signing in";
    /// Signs in with what was typed.
    pub const SIGN_IN: &str = "Sign in";

    /// While the broker's page is open.
    pub const WAITING_DETAIL: &str = "Your browser has opened the broker's own page. Type your \
        number, code and PIN there: FlintTrade never sees them. This screen moves on by \
        itself when you are signed in.";
    /// The page did not open.
    pub const OPEN_AGAIN: &str = "Open the page again";
    /// Stops waiting.
    pub const STOP_WAITING: &str = "Stop waiting";

    /// The heading over what works.
    pub const WORKS_HEADING: &str = "What works";
    /// While reading it.
    pub const CHECKING: &str = "Checking what works";
    /// It could not be read.
    pub const NOT_CHECKED: &str = "You are signed in, but FlintTrade could not check what works. \
        Open the Portfolio widget to look again.";
    /// A column: what was tried.
    pub const PART: &str = "Part";
    /// A column: how it went.
    pub const RESULT: &str = "Result";
    /// A row: the sign-in.
    pub const ROW_SIGN_IN: &str = "Sign-in";
    /// A row: funds.
    pub const ROW_FUNDS: &str = "Funds";
    /// A row: holdings.
    pub const ROW_HOLDINGS: &str = "Holdings";
    /// A row: positions.
    pub const ROW_POSITIONS: &str = "Positions";
    /// A row: live orders.
    pub const ROW_LIVE: &str = "Live orders";
    /// It worked.
    pub const WORKS: &str = "Works";
    /// The broker does not give it to FlintTrade.
    pub const NOT_OFFERED: &str = "Not offered";
    /// It did not work now.
    pub const NO_ANSWER: &str = "No answer";
    /// The broker closes it for a while.
    pub const CLOSED: &str = "Closed now";
    /// Beside [`CLOSED`].
    pub const CLOSED_DETAIL: &str = "The broker closes this at night. Try in the morning.";
    /// Live orders.
    pub const LOCKED: &str = "Locked";
    /// Beside [`LOCKED`].
    pub const LOCKED_DETAIL: &str = "Signing in never turns these on.";
    /// Beside a read the broker answered.
    pub const READ_DETAIL: &str = "Read just now";
    /// Leaves the last step.
    pub const DONE: &str = "Done";

    /// Removes the account.
    pub const REMOVE_YES: &str = "Remove account";
    /// Keeps it.
    pub const REMOVE_NO: &str = "Keep it";
    /// Under the question.
    pub const REMOVE_DETAIL: &str = "FlintTrade forgets its keys and its sign-in on this \
        computer. Nothing changes at your broker: orders, positions and holdings stay as \
        they are.";

    // Why it was not done.
    /// The vault has no password yet, or did not open.
    pub const VAULT_CLOSED: &str = "FlintTrade's store for keys is not open yet. Finish \
        setting FlintTrade up, then try again.";
    /// Something is missing or malformed.
    pub const INVALID: &str = "Something is missing or not in the right form. Check each box, \
        then try again.";
    /// Another change is on its way.
    pub const BUSY: &str = "Another change to your accounts is still going on. Try again in a \
        moment.";
    /// No such account.
    pub const NOT_FOUND: &str = "FlintTrade has no keys for this account. Fill in the boxes.";
    /// What is kept cannot sign in.
    pub const FRESH_NEEDED: &str = "The keys FlintTrade keeps cannot sign in by themselves. \
        Fill in the boxes.";
    /// The page was open too long.
    pub const PAGE_EXPIRED: &str = "No sign-in came back within 10 minutes, so that page no \
        longer counts. Start again.";
    /// The person came back without agreeing.
    pub const CANCELLED: &str = "The sign-in was not finished. Start again when you are ready.";
    /// Another account here is the same user.
    pub const ALREADY_CONNECTED: &str = "This broker user is connected already, under another \
        account. Nothing was changed.";
    /// The name is another broker's account's.
    pub const NAME_TAKEN: &str = "An account at another broker has this client ID. Give this \
        one another.";
    /// It could not be kept.
    pub const NOT_SAVED: &str = "FlintTrade could not save this. Nothing was changed. Try again.";
    /// The desk's session may not change accounts.
    pub const NOT_ALLOWED: &str = "This engine session may not change broker accounts.";
    /// Asked too soon.
    pub const TOO_SOON: &str = "Too soon after the last try. Wait a minute, then try again.";
    /// No answer reached the desk.
    pub const NO_REPLY: &str = "No answer came, so FlintTrade does not know if this went \
        through. Try again: it will not be done twice.";
    /// A code the desk does not know.
    pub const UNKNOWN: &str = "The engine did not do this and gave no reason the desk knows.";
    /// The engine sent an address the desk does not open.
    pub const BAD_PAGE: &str = "The engine gave a page address the desk will not open.";

    /// `User ID (optional)`.
    #[must_use]
    pub fn optional(label: &str) -> String {
        format!("{label} (optional)")
    }

    /// `Connect Upstox`.
    #[must_use]
    pub fn connect(broker: &str) -> String {
        format!("{CONNECT} {broker}")
    }

    /// `Sign in to Upstox again`.
    #[must_use]
    pub fn again(broker: &str) -> String {
        format!("Sign in to {broker} again")
    }

    /// `1. Create an app on Upstox's site`.
    #[must_use]
    pub fn app_heading(broker: &str) -> String {
        format!("1. Create an app on {broker}'s site")
    }

    /// `Open Upstox's site`.
    #[must_use]
    pub fn open_site(broker: &str) -> String {
        format!("Open {broker}'s site")
    }

    /// `3. Sign in on Upstox's page`.
    #[must_use]
    pub fn page_heading(broker: &str) -> String {
        format!("3. Sign in on {broker}'s page")
    }

    /// `Continue to Upstox`.
    #[must_use]
    pub fn go_on(broker: &str) -> String {
        format!("Continue to {broker}")
    }

    /// `Your browser opens Upstox's own page.`
    #[must_use]
    pub fn page_detail(broker: &str) -> String {
        format!(
            "Your browser opens {broker}'s own page. You type your number, code and PIN there. \
             FlintTrade never sees them."
        )
    }

    /// `Your client ID at Upstox`.
    #[must_use]
    pub fn client_id(broker: &str) -> String {
        format!("Your client ID at {broker}")
    }

    /// `Finish signing in on Upstox's page`.
    #[must_use]
    pub fn waiting(broker: &str) -> String {
        format!("Finish signing in on {broker}'s page")
    }

    /// `The page is at api.upstox.com.`
    #[must_use]
    pub fn page_at(host: &str) -> String {
        format!("The page is at {host}. Check that your browser shows the broker's address.")
    }

    /// `Upstox is connected`.
    #[must_use]
    pub fn connected(broker: &str) -> String {
        format!("{broker} is connected")
    }

    /// `6 holdings`.
    #[must_use]
    pub fn holdings(n: usize) -> String {
        super::brokers::counted(n, "holding", "holdings")
    }

    /// `2 positions`.
    #[must_use]
    pub fn positions(n: usize) -> String {
        super::brokers::counted(n, "position", "positions")
    }

    /// `Remove Upstox ••••4821?`
    #[must_use]
    pub fn remove(account: &str) -> String {
        format!("{REMOVE} {account}?")
    }

    /// The broker said no.
    #[must_use]
    pub fn refused(broker: &str) -> String {
        format!(
            "{broker} did not accept these. Check that you copied all of each one, with no \
             space at the start or end."
        )
    }

    /// The broker gave no answer.
    #[must_use]
    pub fn unconfirmed(broker: &str) -> String {
        format!(
            "{broker} gave no clear answer, so FlintTrade does not know if you are signed in. \
             Try again."
        )
    }

    /// Another user signed in.
    #[must_use]
    pub fn wrong_user(broker: &str) -> String {
        format!(
            "You signed in to {broker} as a different user from the one this account belongs \
             to. Nothing was changed."
        )
    }
}

/// The Brokers section of Settings: the broker accounts in the engine's
/// vault, the brokers FlintTrade has adapters for and their API rate
/// limits.
pub mod brokers {
    use crate::en_in;

    // Why there is nothing to show.
    /// The heading when the engine is not signed in.
    pub const NEEDS_ENGINE: &str = "Brokers need the engine";
    /// Under [`NEEDS_ENGINE`].
    pub const NEEDS_ENGINE_DETAIL: &str = "This section shows the broker accounts kept in \
        FlintTrade's vault, whether each is signed in, the brokers FlintTrade can sign in \
        to and their rate limits. Press Sign in at the top of the desk to read \
        them. None is shown until then.";
    /// Opens Settings at System.
    pub const OPEN_SYSTEM: &str = "Open System settings";
    /// The engine stopped answering.
    pub const NOT_RUNNING: &str = "The engine is not running";
    /// Under [`NOT_RUNNING`].
    pub const NOT_RUNNING_DETAIL: &str = "Start FlintTrade on this computer, then press \
        Sign in at the top of the desk.";
    /// The session ran out.
    pub const SESSION_ENDED: &str = "The engine session ended";
    /// Under [`SESSION_ENDED`].
    pub const SESSION_ENDED_DETAIL: &str = "Press Sign in at the top of the desk to \
        read the broker accounts.";
    /// While reading.
    pub const READING: &str = "Reading the broker accounts";
    /// Reads again.
    pub const REFRESH: &str = "Refresh";
    /// The engine answered something the desk cannot read.
    pub const UNREADABLE: &str = "This part could not be read. The desk log has the detail.";
    /// The session may not read a part.
    pub const NOT_ALLOWED: &str = "This engine session may not read this part.";
    /// The engine has not opened a part.
    pub const NOT_OPEN: &str = "The engine has not opened this part yet. Try again in a \
        moment.";
    /// The vault is not open.
    pub const VAULT_CLOSED: &str = "The engine can't list your broker accounts right now, or \
        this version doesn't do it yet.";

    // The summary.
    /// Above everything: what signing in to a broker means.
    pub const LIVE_NOTE: &str = "Signing in to a broker does not turn on live orders. \
        Trading permissions and safety checks still apply, and Live stays locked here.";
    /// A tile: every account in the vault.
    pub const ACCOUNTS: &str = "Accounts";
    /// A tile: accounts signed in now.
    pub const SIGNED_IN: &str = "Signed in";
    /// A tile: accounts needing a fresh sign-in.
    pub const NEED_SIGN_IN: &str = "Need a fresh sign-in";
    /// A tile: brokers sign-in is open for.
    pub const OPEN_BROKERS: &str = "Brokers open for sign-in";

    // The accounts.
    /// The heading over the accounts.
    pub const ACCOUNTS_HEADING: &str = "Broker accounts";
    /// Under the heading.
    pub const ACCOUNTS_DETAIL: &str = "Every account in FlintTrade's vault. Account ids \
        are shown by their last characters only. No credential is read or shown.";
    /// No account in the vault.
    pub const NO_ACCOUNTS: &str = "No broker account yet. Connect one below: you need an \
        account at the broker already.";
    /// A tag: the account orders would go to.
    pub const PRIMARY: &str = "Primary";
    /// A tag: the session reads only.
    pub const READ_ONLY: &str = "Read only";
    /// Account state: signed in, and a read through it worked.
    pub const CONNECTED_READ: &str = "Connected (read)";
    /// Account state: signed in.
    pub const CONNECTED: &str = "Connected";
    /// Account state: the broker refused the last sign-in.
    pub const SIGN_IN_REJECTED: &str = "Sign-in rejected";
    /// Account state: no answer to the last sign-in.
    pub const SIGN_IN_UNCONFIRMED: &str = "Sign-in unconfirmed";
    /// Account state: sign-in to the broker is not open yet.
    pub const COMING_SOON: &str = "Coming soon";
    /// Account state: it needs a fresh sign-in.
    pub const NEEDS_FRESH_SIGN_IN: &str = "Needs a fresh sign-in";
    /// Account state: the broker could not take a sign-in just now.
    pub const RETRY_LATER: &str = "Retry later";
    /// Account state: not signed in.
    pub const NO_SESSION: &str = "No live session";
    /// Kotak Neo's sessions read only.
    pub const NEO_READ_ONLY: &str = "Read only. Live orders cannot be sent to the broker.";
    /// What to do about an account that is not signed in.
    pub const SIGN_IN_AGAIN_LINE: &str = "Sign in again to read it.";
    /// A broker the catalogue does not list.
    pub const UNKNOWN_BROKER: &str = "Broker";

    // The brokers.
    /// The heading over the catalogue.
    pub const BROKERS_HEADING: &str = "Brokers";
    /// Under the heading.
    pub const BROKERS_DETAIL: &str = "The brokers FlintTrade has its own adapters for, \
        and whether an account can be signed in to each today.";
    /// No broker in the catalogue.
    pub const NO_BROKERS: &str = "The engine lists no broker.";
    /// Broker state: accounts can be signed in.
    pub const SIGN_IN_OPEN: &str = "Sign-in open";
    /// A tag: live API orders need a fixed outbound address.
    pub const STATIC_IP: &str = "Static IP for live API orders";
    /// A tag: nobody has confirmed the broker's orders with real money.
    pub const NOT_TRIED: &str = "Not yet tried with real money";
    /// The same under the accounts, of their brokers.
    #[must_use]
    pub fn not_tried_here(brokers: &[&str]) -> String {
        format!("{NOT_TRIED}: {}.", brokers.join(", "))
    }
    /// The same of a broker just chosen or connected.
    #[must_use]
    pub fn not_tried(broker: &str) -> String {
        format!(
            "{NOT_TRIED}: nobody has told FlintTrade yet that its Live orders work at {broker}. \
             When you go Live, start with a small one."
        )
    }
    /// Of a broker whose accounts hold dollars.
    #[must_use]
    pub fn in_dollars(broker: &str) -> String {
        format!(
            "{broker} holds your money in dollars, so your limits in rupees are not used there. \
             The ones in percent, lots and orders are."
        )
    }
    /// The label before what keeps sign-in closed.
    pub const WAITING_ON: &str = "Waiting on";
    /// The label before the login methods.
    pub const SIGN_IN_WITH: &str = "Sign in with";
    /// The label before the exchanges.
    pub const EXCHANGES: &str = "Exchanges";
    /// The label before the SDK's state.
    pub const SDK: &str = "SDK";
    /// A login method the broker approves on its own page.
    pub const IN_BROWSER: &str = "in the browser";
    /// SDK: none needed.
    pub const SDK_NOT_NEEDED: &str = "None needed: FlintTrade talks to the broker's API \
        directly";
    /// SDK: not checked.
    pub const SDK_UNKNOWN: &str = "Not checked";

    // The rate limits.
    /// The heading over the rate limits.
    pub const LIMITS_HEADING: &str = "API rate limits";
    /// Under the heading.
    pub const LIMITS_DETAIL: &str = "How fast FlintTrade lets itself call each broker, \
        as the engine runs now. They only slow a call down; they never change an order's \
        checks.";
    /// No broker throttled.
    pub const NO_LIMITS: &str = "No broker is rate limited right now. Limits show here \
        once an account is signed in.";
    /// The orders column.
    pub const ORDERS: &str = "Orders";
    /// The data column.
    pub const DATA: &str = "Data";
    /// The quotes column.
    pub const QUOTES: &str = "Quotes";
    /// A data or quote limit of 0.
    pub const NO_LIMIT: &str = "No FlintTrade limit";
    /// No figure.
    pub const NOT_SET: &str = "Not set";
    /// Under the rate limits: the order cap.
    pub const ORDER_CAP_NOTE: &str = "Orders are held to at most 10 a second per exchange, \
        and that cannot be switched off. Higher rates need exchange registration.";
    /// Under the rate limits: data at 0.
    pub const DATA_OFF_NOTE: &str = "A data limit of 0 turns off FlintTrade's own limit. \
        The broker's limits still apply.";

    // What stays in the terminal.
    /// The heading over what is not here yet.
    pub const LATER_HEADING: &str = "Not in FlintTrade yet";
    /// Under the heading.
    pub const LATER_DETAIL: &str = "FlintTrade picks these itself for now.";
    /// Later: the primary account.
    pub const LATER_PRIMARY: &str = "Set the primary account";
    /// Later: changing limits.
    pub const LATER_LIMITS: &str = "Change rate limits";

    /// `2 of 5`.
    #[must_use]
    pub fn of(part: u32, whole: u32) -> String {
        format!(
            "{} of {}",
            en_in::quantity(i64::from(part)),
            en_in::quantity(i64::from(whole))
        )
    }

    /// `Dhan rejected the token. Connect again.`
    #[must_use]
    pub fn rejected_line(broker: &str) -> String {
        format!("{broker} rejected the token. Connect again.")
    }

    /// `No reply from Dhan. Reconnect to retry.`
    #[must_use]
    pub fn unconfirmed_line(broker: &str) -> String {
        format!("No reply from {broker}. Reconnect to retry.")
    }

    /// `Upstox could not take a sign-in just now.`
    #[must_use]
    pub fn retry_line(broker: &str) -> String {
        format!("{broker} could not take a sign-in just now.")
    }

    /// `Sign-in to Groww is not open yet.`
    #[must_use]
    pub fn coming_soon_line(broker: &str) -> String {
        format!("Sign-in to {broker} is not open yet.")
    }

    /// `Session until 17 Dec 2026, 08:00 IST`.
    #[must_use]
    pub fn session_until(moment: &str) -> String {
        format!("Session until {moment}")
    }

    /// `2 accounts`.
    #[must_use]
    pub fn accounts(n: usize) -> String {
        counted(n, "account", "accounts")
    }

    /// `1 holding`, `6 holdings`.
    pub(super) fn counted(n: usize, one: &str, many: &str) -> String {
        let unit = if n == 1 { one } else { many };
        format!(
            "{} {unit}",
            en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
        )
    }

    /// `10 a second`.
    #[must_use]
    pub fn per_second(figure: &str) -> String {
        format!("{figure} a second")
    }

    /// `dhanhq 2.0.2, ready`.
    #[must_use]
    pub fn sdk_ready(package: &str) -> String {
        format!("{package}, ready")
    }

    /// `growwapi 1.5.0, not installed`.
    #[must_use]
    pub fn sdk_missing(package: &str) -> String {
        format!("{package}, not installed")
    }

    /// `kotakneoapi 2.0.0 wanted, 1.2.0 installed`.
    #[must_use]
    pub fn sdk_mismatch(package: &str, installed: Option<&str>) -> String {
        match installed {
            Some(version) => format!("{package} wanted, {version} installed"),
            None => format!("{package} wanted, another version installed"),
        }
    }

    /// `growwapi, not pinned yet`.
    #[must_use]
    pub fn sdk_not_pinned(package: &str) -> String {
        format!("{package}, not pinned yet")
    }

    /// `growwapi, not checked`.
    #[must_use]
    pub fn sdk_not_checked(package: &str) -> String {
        format!("{package}, not checked")
    }

    /// `Read at 10:30:00 IST`.
    #[must_use]
    pub fn read_at(clock: &str) -> String {
        format!("Read at {clock}")
    }
}

/// Settings, Data: what the engine keeps, read from it once signed in.
pub mod data {
    use crate::en_in;

    // Why there is nothing to show.
    /// The heading when the engine is not signed in.
    pub const NEEDS_ENGINE: &str = "The engine's data needs a sign-in";
    /// Under [`NEEDS_ENGINE`].
    pub const NEEDS_ENGINE_DETAIL: &str = "This part shows what the engine keeps on this \
        computer: its stores and disk, tick capture, the local price store and the recorded \
        datasets. Press Sign in at the top of the desk to read them. Nothing \
        is shown until then.";
    /// Opens Settings at System.
    pub const OPEN_SYSTEM: &str = "Open System settings";
    /// The engine stopped answering.
    pub const NOT_RUNNING: &str = "The engine is not running";
    /// Under [`NOT_RUNNING`].
    pub const NOT_RUNNING_DETAIL: &str = "Start FlintTrade on this computer, then press \
        Sign in at the top of the desk.";
    /// The session ran out.
    pub const SESSION_ENDED: &str = "The engine session ended";
    /// Under [`SESSION_ENDED`].
    pub const SESSION_ENDED_DETAIL: &str = "Press Sign in at the top of the desk to \
        read the engine's data.";
    /// While reading.
    pub const READING: &str = "Reading the engine's data";
    /// Reads again.
    pub const REFRESH: &str = "Refresh";
    /// The engine answered something the desk cannot read.
    pub const UNREADABLE: &str = "This part could not be read. The desk log has the detail.";
    /// The session may not read a part.
    pub const NOT_ALLOWED: &str = "This engine session may not read this part.";
    /// The engine has not opened a part, or could not read it.
    pub const NOT_OPEN: &str = "The engine could not read this part just now. Try again in \
        a moment.";
    /// Above everything.
    pub const READ_ONLY_NOTE: &str = "Only the price recorder can be changed here, and \
        nothing here sends an order.";

    // The figures.
    /// A tile: bars in the local price store.
    pub const BARS_KEPT: &str = "Bars in the price store";
    /// A tile: ticks written to the store.
    pub const TICKS_KEPT: &str = "Ticks kept";
    /// A tile: recorded histories.
    pub const HISTORIES: &str = "Recorded histories";

    // Storage.
    /// The heading over the stores and disk.
    pub const STORAGE_HEADING: &str = "Storage";
    /// Under the heading.
    pub const STORAGE_DETAIL: &str = "The engine's database files and the disk its data \
        folder is on, as System shows them.";

    // Tick capture.
    /// The heading over tick capture.
    pub const TICKS_HEADING: &str = "Tick capture";
    /// Under the heading.
    pub const TICKS_DETAIL: &str = "The recorder that keeps every tick it receives in the \
        engine's store.";
    /// Tick capture: turned off.
    pub const TICKS_UNAVAILABLE: &str = "Not available";
    /// Tick capture: recording, with a fault.
    pub const TICKS_DEGRADED: &str = "Recording with a fault";
    /// Tick capture: recording.
    pub const TICKS_RECORDING: &str = "Recording";
    /// Tick capture: connecting again after a fault.
    pub const TICKS_RECONNECTING: &str = "Reconnecting";
    /// Tick capture: connecting.
    pub const TICKS_CONNECTING: &str = "Connecting";
    /// Tick capture: stopped by a fault.
    pub const TICKS_FAULT: &str = "Stopped by a fault";
    /// Tick capture: stopped.
    pub const TICKS_STOPPED: &str = "Stopped";
    /// Why capture is off.
    pub const TICKS_OFF_DETAIL: &str = "FlintTrade's own tick capture waits for a native \
        price source. Ticks already kept stay readable.";
    /// A count: written to the store.
    pub const TICKS_WRITTEN: &str = "Written";
    /// A count: received.
    pub const TICKS_RECEIVED: &str = "Received";
    /// A count: waiting to be written.
    pub const TICKS_WAITING: &str = "Waiting to be written";
    /// A count: dropped.
    pub const TICKS_DROPPED: &str = "Dropped";
    /// A count: refused for their timestamps.
    pub const TICKS_REFUSED: &str = "Refused for their time";
    /// The symbols captured.
    pub const CAPTURED: &str = "Symbols captured";
    /// No symbol captured.
    pub const NO_SYMBOLS: &str = "None";
    /// A fault: the feed connection.
    pub const FAULT_FEED: &str = "The feed connection reported a fault.";
    /// A fault: writing ticks.
    pub const FAULT_WRITE: &str = "Writing ticks to the store failed.";
    /// A fault: unusable timestamps.
    pub const FAULT_TIME: &str = "Ticks arrived with timestamps that could not be used.";
    /// A fault: capture could not be set up.
    pub const FAULT_SETUP: &str = "The engine could not set tick capture up.";
    /// A fault the engine did not name.
    pub const FAULT_OTHER: &str = "The recorder reported a fault.";
    /// After the faults.
    pub const FAULT_LOG: &str = "The engine's log has the detail.";

    // The price recorder.
    /// The heading over the recorder.
    pub const RECORDER: &str = "Price recorder";
    /// Under the heading.
    pub const RECORDER_DETAIL: &str = "Keeps the live prices FlintTrade receives on this \
        computer, so that strategies and models can be tested on them later. Backups leave them \
        out.";
    /// It keeps every price that arrives.
    pub const RECORDER_ON: &str = "Recording";
    /// On, with no live prices to keep.
    pub const RECORDER_WAITING: &str = "Waiting for live prices";
    /// Stopped by a fault below.
    pub const RECORDER_PAUSED: &str = "Paused";
    /// Turned off.
    pub const RECORDER_OFF: &str = "Off";
    /// The disk is nearly full.
    pub const RECORDER_DISK_LOW: &str = "The disk is nearly full. Recording goes on by itself \
        once there is room, so that orders and the journal always have some.";
    /// One day fills the whole limit.
    pub const RECORDER_FULL: &str = "Today's prices alone fill the space you allow. Allow more \
        to go on recording.";
    /// It could not write.
    pub const RECORDER_NOT_WRITTEN: &str = "The prices could not be written to the disk.";
    /// A finished day could not be made smaller.
    pub const RECORDER_NOT_PACKED: &str = "A finished recording could not be packed, so it takes \
        more room than it should.";
    /// Its settings file does not read.
    pub const RECORDER_SETTINGS: &str = "The recorder's settings could not be read, so it uses \
        the usual ones.";
    /// A line: the room it takes.
    pub const RECORDER_ROOM: &str = "Space used";
    /// A line: the days kept.
    pub const RECORDER_DAYS: &str = "Days kept";
    /// No day kept yet.
    pub const RECORDER_NO_DAYS: &str = "None yet";
    /// A line: what it records.
    pub const RECORDER_KEEPS: &str = "Records";
    /// A line: prices kept since the app started.
    pub const RECORDER_KEPT: &str = "Prices since start-up";
    /// A line: prices lost since then.
    pub const RECORDER_LOST: &str = "Prices missed";
    /// Over the choice of its limit.
    pub const RECORDER_LIMIT: &str = "Space it may use";
    /// Under the choice.
    pub const RECORDER_LIMIT_DETAIL: &str = "When it is full, the oldest days are deleted to make \
        room for new ones.";
    /// Agrees to a limit that deletes days.
    pub const RECORDER_DELETE: &str = "Delete the oldest days";
    /// Keeps the limit as it is.
    pub const RECORDER_KEEP: &str = "Keep them";
    /// A change that was not taken.
    pub const RECORDER_NOT_CHANGED: &str = "The recorder could not be changed. Try again.";

    /// Bytes as a size in GB: `1.2 GB`, and `20 GB` when whole.
    #[must_use]
    pub fn gigabytes(bytes: u64) -> String {
        let tenths = bytes.saturating_add(50_000_000) / 100_000_000;
        if bytes > 0 && tenths == 0 {
            return "Under 0.1 GB".to_owned();
        }
        match (tenths / 10, tenths % 10) {
            (whole, 0) => format!("{} GB", count(whole)),
            (whole, tenth) => format!("{}.{tenth} GB", count(whole)),
        }
    }

    /// `1.2 GB of 20 GB`.
    #[must_use]
    pub fn room(used: u64, limit: u64) -> String {
        format!("{} of {}", gigabytes(used), gigabytes(limit))
    }

    /// `12 days, 1 Dec 2026 to 29 Dec 2026`.
    #[must_use]
    pub fn days_kept(n: usize, span: &str) -> String {
        format!("{}, {span}", super::brokers::counted(n, "day", "days"))
    }

    /// Before a limit that is smaller than what is kept.
    #[must_use]
    pub fn sure(used: u64, limit: u64) -> String {
        format!(
            "Your recordings take {}. Allowing only {} deletes the oldest days, and they can't be \
             brought back.",
            gigabytes(used),
            gigabytes(limit)
        )
    }

    // The local price store.
    /// The heading over the store.
    pub const STORE_HEADING: &str = "Local price store";
    /// Under the heading.
    pub const STORE_DETAIL: &str = "The bars kept on this computer, by bar length. They \
        carry no record of their source, so they are not counted as recorded history.";
    /// The store holds nothing.
    pub const STORE_EMPTY: &str = "Nothing is kept in the local price store yet.";
    /// A column: bar length.
    pub const BAR_LENGTH: &str = "Bars";
    /// A column: bars kept.
    pub const ROWS: &str = "Kept";
    /// A column: symbols.
    pub const SYMBOLS: &str = "Symbols";
    /// A column: first to last bar.
    pub const SPAN: &str = "From and to";
    /// One-minute bars.
    pub const ONE_MINUTE: &str = "1 minute";
    /// Five-minute bars.
    pub const FIVE_MINUTES: &str = "5 minutes";
    /// Fifteen-minute bars.
    pub const FIFTEEN_MINUTES: &str = "15 minutes";
    /// Hourly bars.
    pub const ONE_HOUR: &str = "1 hour";
    /// Daily bars.
    pub const DAILY: &str = "Daily";
    /// A bar time the store wrote in a way the desk cannot read.
    pub const NO_DATE: &str = "Not dated";

    // Recorded datasets.
    /// The heading over the datasets.
    pub const DATASETS_HEADING: &str = "Recorded datasets";
    /// Under the heading.
    pub const DATASETS_DETAIL: &str = "Histories recorded with a manifest of where each bar \
        came from, and FlintTrade's own feeds. Recorded history is not a live feed, and \
        reading it never changes the account, the mode or the broker.";
    /// No recorded history.
    pub const NO_HISTORIES: &str = "No history has been recorded for this session yet.";
    /// A history with every bar.
    pub const COMPLETE: &str = "Complete";
    /// A history with bars missing.
    pub const PARTIAL: &str = "Bars missing";
    /// Nothing to read.
    pub const UNAVAILABLE: &str = "Not available";
    /// A status the desk does not know.
    pub const UNKNOWN: &str = "Not known";
    /// A native feed: live quotes.
    pub const NATIVE_QUOTES: &str = "Live quotes";
    /// A native feed: broker history.
    pub const NATIVE_HISTORY: &str = "Broker history";
    /// A native feed: ticks.
    pub const NATIVE_TICKS: &str = "Ticks";
    /// A native feed this desk does not know.
    pub const NATIVE_OTHER: &str = "Native feed";
    /// Why a native feed is closed.
    pub const NATIVE_DETAIL: &str = "FlintTrade's own feed, not open yet.";
    /// A dataset kind this desk does not know.
    pub const OTHER_DATASET: &str = "Dataset";

    // What stays in the terminal.
    /// The heading.
    pub const LATER_HEADING: &str = "Not in FlintTrade yet";
    /// Under the heading.
    pub const LATER_DETAIL: &str = "FlintTrade picks the folders itself, and gets past prices \
        when you open something that needs them.";
    /// Later: the storage folders.
    pub const LATER_FOLDERS: &str = "Choose where prices are kept";
    /// Later: downloads ahead of time.
    pub const LATER_DOWNLOADS: &str = "Download a list of symbols ahead of time";

    /// `1,47,900`.
    #[must_use]
    pub fn count(n: u64) -> String {
        en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
    }

    /// `3 of 4 bars`.
    #[must_use]
    pub fn bars_of(observed: u64, expected: u64) -> String {
        format!("{} of {} bars", count(observed), count(expected))
    }

    /// `1 bar missing`.
    #[must_use]
    pub fn missing(n: u64) -> String {
        let unit = if n == 1 { "bar" } else { "bars" };
        format!("{} {unit} missing", count(n))
    }

    /// `1-minute bars`, `daily bars`.
    #[must_use]
    pub fn bar_length(seconds: u64) -> String {
        match seconds {
            86_400 => "Daily bars".to_owned(),
            s if s >= 3_600 && s % 3_600 == 0 => format!("{}-hour bars", count(s / 3_600)),
            s if s >= 60 && s % 60 == 0 => format!("{}-minute bars", count(s / 60)),
            s => format!("{}-second bars", count(s)),
        }
    }

    /// `14 Dec 2026 to 16 Dec 2026`, or one date when both are the same.
    #[must_use]
    pub fn span(first: &str, last: &str) -> String {
        if first == last {
            first.to_owned()
        } else {
            format!("{first} to {last}")
        }
    }

    /// `Read at 10:30:00 IST`.
    #[must_use]
    pub fn read_at(clock: &str) -> String {
        format!("Read at {clock}")
    }
}

/// The Automation window: the strategies, scheduled jobs and scan alerts the
/// engine keeps, and the day's order audit.
pub mod automation {
    use crate::en_in;

    /// The window's title, menu item and widget button.
    pub const TITLE: &str = "Automation";
    /// Opens the window.
    pub const OPEN: &str = "Open Automation";

    // Why there is nothing to show.
    /// The heading when the engine is not signed in.
    pub const NEEDS_ENGINE: &str = "Automation needs a sign-in to the engine";
    /// Under [`NEEDS_ENGINE`].
    pub const NEEDS_ENGINE_DETAIL: &str = "This window keeps your strategy schedules \
        and scan alerts, and shows how the day went. Press Sign in at the top of the \
        desk to read them. Nothing is shown until then.";
    /// Opens Settings at System.
    pub const OPEN_SYSTEM: &str = "Open System settings";
    /// The engine stopped answering.
    pub const NOT_RUNNING: &str = "The engine is not running";
    /// Under [`NOT_RUNNING`].
    pub const NOT_RUNNING_DETAIL: &str = "Start FlintTrade on this computer, then press \
        Sign in at the top of the desk.";
    /// The session ran out.
    pub const SESSION_ENDED: &str = "The engine session ended";
    /// Under [`SESSION_ENDED`].
    pub const SESSION_ENDED_DETAIL: &str = "Press Sign in at the top of the desk to read \
        the engine's automation.";
    /// While reading.
    pub const READING: &str = "Reading the engine's automation";
    /// Reads again.
    pub const REFRESH: &str = "Refresh";
    /// The engine answered something the desk cannot read.
    pub const UNREADABLE: &str = "This part could not be read. The desk log has the detail.";
    /// The session may not read a part.
    pub const NOT_ALLOWED: &str = "This engine session may not read this part.";
    /// The engine has not opened a part, or could not read it.
    pub const NOT_OPEN: &str = "The engine could not read this part just now. Try again in \
        a moment.";
    /// Above everything, where strategies start on a schedule.
    pub const SAFE_NOTE: &str = "A schedule trades only your Practice account, and a scan alert \
        only tells you. Nothing here places a real order.";
    /// Above everything, where they don't.
    pub const ALERTS_NOTE: &str = "A scan alert only tells you. Nothing here starts a strategy \
        or sends an order.";

    // The tabs.
    /// The strategies tab.
    pub const STRATEGIES: &str = "Strategies";
    /// The scheduled jobs tab.
    pub const SCHEDULES: &str = "Schedules";
    /// The scan alerts tab.
    pub const SCAN_ALERTS: &str = "Scan alerts";
    /// The day's report tab.
    pub const REPORT: &str = "Day report";
    /// The tab of what automation told.
    pub const NOTICES: &str = "Notices";
    /// The order audit tab.
    pub const EXECUTION_LOG: &str = "Execution log";

    // The figures.
    /// A tile: uploaded strategies running.
    pub const TILE_RUNNING: &str = "Strategies running";
    /// A tile: uploaded strategies stopped by a fault.
    pub const TILE_CRASHED: &str = "Stopped by a fault";
    /// A tile: strategy schedules switched on.
    pub const TILE_SCHEDULES: &str = "Strategy schedules on";
    /// A tile: jobs on their schedule.
    pub const TILE_JOBS: &str = "Jobs on schedule";
    /// A tile: scan alerts switched on.
    pub const TILE_ALERTS: &str = "Scan alerts on";

    // Uploaded strategies.
    /// The heading over the uploaded strategies.
    pub const UPLOADED_HEADING: &str = "Uploaded strategies";
    /// Under the heading.
    pub const UPLOADED_DETAIL: &str = "Python strategies uploaded to the engine, each run in \
        its own process. Uploading, starting and stopping stay in the FlintTrade terminal.";
    /// No strategy uploaded.
    pub const NO_UPLOADED: &str = "No strategy has been uploaded yet.";
    /// A process: not running.
    pub const STOPPED: &str = "Stopped";
    /// A process: running.
    pub const RUNNING: &str = "Running";
    /// A process: ended with a fault.
    pub const CRASHED: &str = "Crashed";
    /// A process the runner could not read.
    pub const UNREADABLE_PROCESS: &str = "Not readable";
    /// A state the desk does not know.
    pub const NOT_KNOWN: &str = "Not known";
    /// Why: never started, or stopped by the operator.
    pub const REASON_IDLE: &str = "Not running.";
    /// Why: its first process ended, others still run.
    pub const REASON_LEADER_EXITED: &str = "Its first process ended while others it started \
        still run.";
    /// Why: its process tree could not be read.
    pub const REASON_TREE_UNREADABLE: &str = "The engine could not read its processes. Check \
        this computer before starting it again.";
    /// Why: it ended on its own without a fault.
    pub const REASON_EXIT_CLEAN: &str = "It ended on its own.";
    /// Why: it ended and how is not known.
    pub const REASON_EXIT_MISSING: &str = "It ended; how is not known.";
    /// Why: its clean-up could not be proven.
    pub const REASON_CLEANUP_UNPROVEN: &str = "The engine could not prove its processes were \
        cleaned up.";
    /// Shows a strategy's log.
    pub const SHOW_LOG: &str = "Show log";
    /// Hides it.
    pub const HIDE_LOG: &str = "Hide log";
    /// While a log is read.
    pub const READING_LOG: &str = "Reading the log";
    /// An empty log.
    pub const LOG_EMPTY: &str = "Nothing in its log yet.";
    /// A log the engine no longer holds.
    pub const LOG_GONE: &str = "The engine no longer holds this strategy.";
    /// A log line's level: information.
    pub const LEVEL_INFO: &str = "Info";
    /// A log line's level: a warning.
    pub const LEVEL_WARNING: &str = "Warning";
    /// A log line's level: an error.
    pub const LEVEL_ERROR: &str = "Error";
    /// A log line's level: detail for debugging.
    pub const LEVEL_DEBUG: &str = "Debug";

    // In-process runners.
    /// The heading over the runners.
    pub const RUNNERS_HEADING: &str = "Strategy monitor";
    /// Under the heading.
    pub const RUNNERS_DETAIL: &str = "Strategies running inside the engine on live ticks, \
        with the ticks each has processed.";
    /// No runner.
    pub const NO_RUNNERS: &str = "No strategy is running inside the engine.";
    /// A lifecycle: taking ticks.
    pub const ACTIVE: &str = "Active";
    /// A lifecycle: held.
    pub const PAUSED: &str = "Paused";
    /// A lifecycle: stopped by a fault.
    pub const FAULT: &str = "Stopped by a fault";
    /// A runner set aside after a fault.
    pub const QUARANTINED: &str = "Set aside after a fault the engine could not clean up.";

    // Scheduled jobs.
    /// The heading over the jobs.
    pub const JOBS_HEADING: &str = "Scheduled jobs";
    /// Under the heading.
    pub const JOBS_DETAIL: &str = "Jobs the engine runs on a schedule, in IST. Each waits \
        while it is paused.";
    /// Holds a job.
    pub const PAUSE: &str = "Pause";
    /// Lets it go on.
    pub const RESUME: &str = "Resume";
    /// No job.
    pub const NO_JOBS: &str = "The engine has no scheduled job.";
    /// Shows the engine's own housekeeping jobs.
    pub const SHOW_SYSTEM: &str = "Show system jobs";
    /// Hides them.
    pub const HIDE_SYSTEM: &str = "Hide system jobs";
    /// A job: on its schedule.
    pub const JOB_ON: &str = "On schedule";
    /// A job: switched off.
    pub const JOB_OFF: &str = "Off";
    /// A job that never ran.
    pub const NEVER_RUN: &str = "Never run";
    /// A job: at set times.
    pub const AT_SET_TIMES: &str = "At set times";
    /// A job: at an interval.
    pub const AT_INTERVAL: &str = "At an interval";
    /// A job: once.
    pub const ONCE: &str = "Once";
    /// A column: the job.
    pub const JOB: &str = "Job";
    /// A column: when it last ran.
    pub const LAST_RUN: &str = "Last run";

    // Scan alerts.
    /// The heading over the scan alerts.
    pub const ALERTS_HEADING: &str = "Scan alerts";
    /// Under the heading.
    pub const ALERTS_DETAIL: &str = "Saved scans the engine runs during market hours. Each \
        notifies on new matches and never places an order.";
    /// No alert.
    pub const NO_ALERTS: &str = "No scan alert is saved yet.";
    /// An alert switched on.
    pub const ON: &str = "On";
    /// An alert switched off.
    pub const OFF: &str = "Off";
    /// An alert that never ran.
    pub const NOT_RUN_YET: &str = "Not run yet";
    /// The Nifty 50.
    pub const NIFTY_50: &str = "Nifty 50";
    /// Nifty Bank.
    pub const NIFTY_BANK: &str = "Nifty Bank";
    /// The Nifty 200.
    pub const NIFTY_200: &str = "Nifty 200";
    /// Every F&O stock.
    pub const ALL_FNO: &str = "All F&O stocks";
    /// A condition the desk cannot word.
    pub const OTHER_CONDITION: &str = "A condition this desk does not know";

    // The execution log.
    /// The heading over the order audit.
    pub const AUDIT_HEADING: &str = "Execution log";
    /// Under the heading.
    pub const AUDIT_DETAIL: &str = "Every order and safety check the engine audited on one \
        IST day, newest first.";
    /// No event that day.
    pub const NO_EVENTS: &str = "Nothing was audited on this day.";
    /// The day before.
    pub const PREVIOUS_DAY: &str = "Previous day";
    /// The day after.
    pub const NEXT_DAY: &str = "Next day";
    /// Back to today.
    pub const TODAY: &str = "Today";
    /// Reads the next page.
    pub const LOAD_MORE: &str = "Load more";
    /// A column: when.
    pub const TIME: &str = "Time";
    /// A column: what.
    pub const EVENT: &str = "Event";
    /// A column: the order and check.
    pub const DETAILS: &str = "Details";

    // Strategies on a schedule.
    /// The heading, and the widget's line.
    pub const ON_A_SCHEDULE: &str = "Strategies on a schedule";
    /// Under it.
    pub const ON_A_SCHEDULE_DETAIL: &str = "Each starts and stops a saved strategy on your \
        Practice account at the times you choose, on the days its exchange trades. FlintTrade \
        must be open. A start that is more than 10 minutes late is left out.";
    /// None is kept.
    pub const NO_SCHEDULES: &str = "No strategy is on a schedule yet.";
    /// Makes one.
    pub const ADD_SCHEDULE: &str = "Add a schedule";
    /// Waits for prices.
    pub const WAITING: &str = "Waiting to start";
    /// It never started.
    pub const NOT_STARTED_YET: &str = "Not started yet";
    /// It was made after that day's start.
    pub const FROM_NEXT_DAY: &str = "Starts on its next day";
    /// It runs.
    pub const STARTED: &str = "started";
    /// It ran its time.
    pub const STARTED_AND_STOPPED: &str = "started, and stopped on time";
    /// The user stopped it.
    pub const STOPPED_BY_YOU: &str = "started, and you stopped it";
    /// FlintTrade closed while it ran.
    pub const ENDED_WITH_APP: &str = "started, and ended when FlintTrade closed";
    /// It ended by itself.
    pub const ENDED_EARLY: &str = "started, and ended early";
    /// Its strategy is gone.
    pub const DELETED_STRATEGY: &str = "Deleted strategy";
    /// A column.
    pub const COL_STRATEGY: &str = "Strategy";
    /// A column.
    pub const COL_WHEN: &str = "When";
    /// A column.
    pub const COL_LAST_START: &str = "Last start";
    /// Opens one to change it.
    pub const CHANGE: &str = "Change";
    /// Switches one on.
    pub const TURN_ON: &str = "Turn on";
    /// Switches one off.
    pub const TURN_OFF: &str = "Turn off";
    /// Opens the Strategies window, where they are made and watched.
    pub const OPEN_STRATEGIES: &str = "Open Strategies";

    /// Why a start was not made, or is waited with, by the engine's code.
    #[must_use]
    pub fn not_started(code: &str) -> &'static str {
        match code {
            "missed" => "not started, FlintTrade was closed at the time",
            "no_calendar" => "not started, the exchange's trading days could not be read",
            "kill_switch_active" => "not started, the kill switch was pressed that day",
            "ended_today" => "not started, it had ended by itself that day",
            "prices_unavailable" => "no live prices, sign in to your broker",
            "contract_unknown" => "not started, the contract is not listed any more",
            "already_running" => "not started, a strategy already traded it",
            "too_many_running" => "not started, too many strategies were running",
            "strategy_not_found" => "not started, the strategy was deleted",
            "position_held" => "not started, you already held it",
            "decision_model_down" => "not started, no decision model was connected",
            "no_short_in_delivery" => "not started, it sells first and delivery can't",
            _ => "not started",
        }
    }

    /// `09:20 to 15:15`.
    #[must_use]
    pub fn times(start: &str, stop: &str) -> String {
        format!("{start} to {stop}")
    }

    /// The days of the week, by the engine's code, Monday first.
    pub const DAYS: [(&str, &str); 7] = [
        ("mon", "Mon"),
        ("tue", "Tue"),
        ("wed", "Wed"),
        ("thu", "Thu"),
        ("fri", "Fri"),
        ("sat", "Sat"),
        ("sun", "Sun"),
    ];

    /// `Monday to Friday`, `Tue, Thu`.
    #[must_use]
    pub fn days(codes: &[String]) -> String {
        let on: Vec<bool> = DAYS
            .iter()
            .map(|(code, _)| codes.iter().any(|c| c == code))
            .collect();
        match on[..] {
            [true, true, true, true, true, true, true] => "Every trading day".to_owned(),
            [true, true, true, true, true, false, false] => "Monday to Friday".to_owned(),
            _ => {
                let chosen = DAYS.iter().zip(on).filter(|(_, on)| *on);
                chosen
                    .map(|((_, day), _)| *day)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
    }

    // The form of one.
    /// Its title, for a new one.
    pub const NEW_SCHEDULE: &str = "Put a strategy on a schedule";
    /// Its title, for one that is there.
    pub const CHANGE_SCHEDULE: &str = "Change a schedule";
    /// Over the saved strategies.
    pub const WHICH_STRATEGY: &str = "Saved strategy";
    /// None is saved.
    pub const NONE_SAVED: &str = "You have no saved strategy. Make one in the Strategies window \
        first.";
    /// While they are read.
    pub const READING_SAVED: &str = "Reading your saved strategies";
    /// They could not be read.
    pub const SAVED_UNREAD: &str = "Your saved strategies could not be read. Close this form and \
        try again.";
    /// A box: when it starts.
    pub const STARTS_AT: &str = "Starts at";
    /// A box: when it stops.
    pub const STOPS_AT: &str = "Stops at";
    /// Under them.
    pub const TIME_NOTE: &str = "IST, such as 09:20";
    /// Over the days.
    pub const ON_DAYS: &str = "On these days";
    /// Under them.
    pub const DAYS_NOTE: &str = "Holidays are left out. Keep Saturday and Sunday on for the \
        special sessions exchanges hold at times.";
    /// The switch for what it holds.
    pub const CLOSE_TOO: &str = "Close what it holds when it stops";
    /// Under it, off.
    pub const CLOSE_NOTE: &str = "Otherwise the position stays in Practice, without a stop.";
    /// Over the warnings.
    pub const START_ANYWAY: &str = "Start it even when";
    /// Under them.
    pub const START_ANYWAY_NOTE: &str = "With a switch off, the schedule does not start the \
        strategy when that is so, and tells you.";
    /// The warnings that can be accepted beforehand, by the engine's code.
    pub const ACCEPTED: [(&str, &str); 3] = [
        ("position_held", "I already hold a position in it"),
        ("decision_model_down", "No decision model is connected"),
        (
            "no_short_in_delivery",
            "It sells first at times, and delivery can't",
        ),
    ];
    /// Keeps it.
    pub const SAVE: &str = "Save";
    /// While it is kept.
    pub const SAVING: &str = "Saving";
    /// Leaves the form.
    pub const CANCEL: &str = "Cancel";
    /// Removes it.
    pub const DELETE: &str = "Delete";
    /// Asks once more.
    pub const DELETE_SURE: &str = "Delete it for good";
    /// Does not.
    pub const KEEP: &str = "Keep it";
    /// Nothing is chosen to start.
    pub const NEEDS_STRATEGY: &str = "Choose the strategy to start.";
    /// A time does not read.
    pub const NEEDS_TIME: &str = "Write both times as HH:MM, such as 09:20.";
    /// They are the wrong way round.
    pub const TIMES_TURNED: &str = "It must start before it stops, on the same day.";
    /// No day is chosen.
    pub const NEEDS_DAY: &str = "Choose at least one day.";
    /// The answer was lost.
    pub const CHANGE_UNKNOWN: &str = "The engine did not answer, so this may not be saved. Look \
        at the list before you try again.";
    /// The engine has no such thing.
    pub const CHANGE_NEVER: &str = "This engine can't do that. It is an older one.";
    /// It was not done, and the engine did not say why.
    pub const NOT_CHANGED: &str = "It was not changed. Try again.";

    // The form of a scan alert.
    /// Makes one.
    pub const ADD_ALERT: &str = "Add a scan alert";
    /// Its title, for a new one.
    pub const NEW_ALERT: &str = "New scan alert";
    /// Its title, for one that is there.
    pub const CHANGE_ALERT: &str = "Change a scan alert";
    /// A box.
    pub const NAME: &str = "Name";
    /// Over the lists of shares.
    pub const WHICH_SHARES: &str = "Shares to scan";
    /// The user's own list.
    pub const OWN_LIST: &str = "My own list";
    /// The box of that list.
    pub const SYMBOLS: &str = "Share codes, with commas between them";
    /// Over the candles.
    pub const CANDLES: &str = "Candles";
    /// Under them.
    pub const CANDLES_NOTE: &str = "Candles shorter than a day work on 50 shares at the most: \
        Nifty 50, Nifty Bank or your own list.";
    /// A box: how often.
    pub const EVERY: &str = "Look every, in minutes";
    /// Under it.
    pub const EVERY_NOTE: &str = "From 5 to 60";
    /// A box: how long quiet.
    pub const QUIET: &str = "Quiet after a match, in minutes";
    /// Under it.
    pub const QUIET_NOTE: &str = "A share that keeps matching is not told again before this";
    /// Over the conditions.
    pub const ALL_OF: &str = "Tell me when a share meets all of these";
    /// None yet.
    pub const NO_CONDITION: &str = "No condition yet. Add one below.";
    /// Over the one being made.
    pub const ADD_CONDITION: &str = "Add a condition";
    /// Adds it.
    pub const ADD_IT: &str = "Add this condition";
    /// Takes one off.
    pub const TAKE_OFF: &str = "Remove";
    /// A box: one level.
    pub const LEVEL: &str = "Level";
    /// A box: the low one.
    pub const LOW: &str = "From";
    /// A box: the high one.
    pub const HIGH: &str = "To";
    /// Under the level of a share's own price.
    pub const PRICE_NOTE: &str = "A price, so scan one share with it";
    /// It has no name.
    pub const NEEDS_NAME: &str = "Give the alert a name.";
    /// It has no condition.
    pub const NEEDS_CONDITION: &str = "Add at least one condition.";
    /// The own list is empty.
    pub const NEEDS_SYMBOLS: &str = "Write at least one share code.";
    /// A number does not read.
    #[must_use]
    pub fn needs_number(label: &str) -> String {
        format!("Write a number for \u{201c}{label}\u{201d}.")
    }

    /// `MACD crosses above its signal line`.
    #[must_use]
    pub fn macd(operator: &str) -> String {
        format!("MACD {operator} its signal line")
    }

    /// `EMA 20 crosses above EMA 50`.
    #[must_use]
    pub fn ema(fast: &str, operator: &str, slow: &str) -> String {
        format!("EMA {fast} {operator} EMA {slow}")
    }

    /// `Close above the highest close of the 52 candles before it`.
    #[must_use]
    pub fn breakout(above: bool, candles: &str) -> String {
        let (side, most) = if above {
            ("above", "highest")
        } else {
            ("below", "lowest")
        };
        format!("Close {side} the {most} close of the {candles} candles before it")
    }

    /// `Bollinger Bands near their narrowest in 120 candles`.
    #[must_use]
    pub fn squeeze(candles: &str) -> String {
        format!("Bollinger Bands near their narrowest in {candles} candles")
    }

    /// `Within 1% of support at 1,500`.
    #[must_use]
    pub fn near(support: bool, percent: &str, level: &str) -> String {
        let what = if support { "support" } else { "resistance" };
        format!("Within {percent}% of {what} at {level}")
    }

    /// `3 of 50 shares matched`.
    #[must_use]
    pub fn found(matched: u64, checked: u64) -> String {
        let unit = if checked == 1 { "share" } else { "shares" };
        format!("{} of {} {unit} matched", count(matched), count(checked))
    }

    // The day's report.
    /// The heading.
    pub const REPORT_HEADING: &str = "How the day went";
    /// Under it.
    pub const REPORT_DETAIL: &str = "Worked out from your journal. Practice and your brokers are \
        never added together. Charges are estimates, so your contract note is what counts.";
    /// Nothing filled that day.
    pub const NO_TRADES: &str = "No order filled on this day.";
    /// The Practice side.
    pub const PRACTICE: &str = "Practice account";
    /// The brokers' side.
    pub const BROKERS: &str = "Your brokers";
    /// A figure.
    pub const NET: &str = "After charges";
    /// A figure.
    pub const GROSS: &str = "Before charges";
    /// A figure.
    pub const CHARGES: &str = "Charges";
    /// A figure.
    pub const TRADES: &str = "Trades closed";
    /// A figure.
    pub const FILLS: &str = "Orders filled";
    /// A figure.
    pub const BEST: &str = "Best trade";
    /// A figure.
    pub const WORST: &str = "Worst trade";
    /// A column.
    pub const BY_STRATEGY: &str = "By strategy";
    /// A column.
    pub const BY_ACCOUNT: &str = "By account";

    /// `3 won, 1 lost`.
    #[must_use]
    pub fn won_lost(won: u64, lost: u64) -> String {
        format!("{} won, {} lost", count(won), count(lost))
    }

    /// `1 order can't be worked out`.
    #[must_use]
    pub fn unclear(orders: u64) -> String {
        let unit = if orders == 1 { "order" } else { "orders" };
        format!("{} {unit} can't be worked out", count(orders))
    }

    /// `2 trades, 1 won`.
    #[must_use]
    pub fn trades_won(trades: u64, won: u64) -> String {
        let unit = if trades == 1 { "trade" } else { "trades" };
        format!("{} {unit}, {} won", count(trades), count(won))
    }

    /// Where a day's trades came from, by the journal's name.
    #[must_use]
    pub fn source(name: &str) -> String {
        if name == "manual" {
            "Your own orders".to_owned()
        } else {
            name.to_owned()
        }
    }

    // The notices.
    /// The heading.
    pub const NOTICES_HEADING: &str = "What FlintTrade told you";
    /// Under it.
    pub const NOTICES_DETAIL: &str = "Scan matches, schedules, the day's report and warnings, \
        the newest first. The last 100 are kept.";
    /// None yet.
    pub const NO_NOTICES: &str = "Nothing yet.";

    // What stays in the terminal.
    /// The heading.
    pub const LATER_HEADING: &str = "Not in the desk yet";
    /// Under the heading.
    pub const LATER_DETAIL: &str = "These start, stop or change something that can lead to \
        an order, or wait on a decision, so they stay in the FlintTrade terminal for now.";
    /// Later: strategy uploads and their process.
    pub const LATER_STRATEGIES: &str = "Upload, start, stop and delete a strategy";
    /// Later: stopping an in-process runner.
    pub const LATER_RUNNERS: &str = "Stop a strategy running inside the engine";
    /// Later: conditional triggers.
    pub const LATER_TRIGGERS: &str = "Conditional triggers on a live broker";

    // The widget.
    /// The widget's part read from the engine.
    pub const IN_ENGINE: &str = "In the engine";

    /// `1,47,900`.
    #[must_use]
    pub fn count(n: u64) -> String {
        en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
    }

    /// `3 runs`.
    #[must_use]
    pub fn runs(n: u64) -> String {
        let unit = if n == 1 { "run" } else { "runs" };
        format!("{} {unit}", count(n))
    }

    /// `1 failure`.
    #[must_use]
    pub fn failures(n: u64) -> String {
        let unit = if n == 1 { "failure" } else { "failures" };
        format!("{} {unit}", count(n))
    }

    /// `18,430 ticks`.
    #[must_use]
    pub fn ticks(n: u64) -> String {
        let unit = if n == 1 { "tick" } else { "ticks" };
        format!("{} {unit}", count(n))
    }

    /// `It ended with code 1.`
    #[must_use]
    pub fn exit_code(code: i64) -> String {
        format!("It ended with code {code}.")
    }

    /// `212.4 MB`.
    #[must_use]
    pub fn memory(text: &str) -> String {
        format!("{text} MB")
    }

    /// `Up 1 h 2 min`, `Up 45 s`.
    #[must_use]
    pub fn uptime(seconds: u64) -> String {
        let (hours, minutes) = (seconds / 3_600, seconds % 3_600 / 60);
        if hours > 0 {
            format!("Up {} h {minutes} min", count(hours))
        } else if minutes > 0 {
            format!("Up {minutes} min")
        } else {
            format!("Up {seconds} s")
        }
    }

    /// `Every 15 minutes`.
    #[must_use]
    pub fn every(minutes: u32) -> String {
        if minutes == 1 {
            "Every minute".to_owned()
        } else {
            format!("Every {} minutes", count(u64::from(minutes)))
        }
    }

    /// `Quiet for 60 minutes after a match`.
    #[must_use]
    pub fn cooldown(minutes: u32) -> String {
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        format!(
            "Quiet for {} {unit} after a match",
            count(u64::from(minutes))
        )
    }

    /// A bar length as a scan alert writes it: `1D` as `Daily bars`, `15m`
    /// as `15-minute bars`; one the desk does not know as written.
    #[must_use]
    pub fn timeframe(code: &str) -> String {
        let (number, unit) = code.split_at(
            code.find(|c: char| !c.is_ascii_digit())
                .unwrap_or(code.len()),
        );
        let Ok(n) = number.parse::<u32>() else {
            return format!("{code} bars");
        };
        let plural = |one: &str, many: &str| {
            if n == 1 {
                one.to_owned()
            } else {
                format!("{n}-{many} bars")
            }
        };
        match unit {
            "m" => plural("1-minute bars", "minute"),
            "h" | "H" => plural("Hourly bars", "hour"),
            "D" | "d" => plural("Daily bars", "day"),
            "W" | "w" => plural("Weekly bars", "week"),
            _ => format!("{code} bars"),
        }
    }

    /// `RSI (period 14) above 70`.
    #[must_use]
    pub fn condition(indicator: &str, settings: &str, operator: &str, level: &str) -> String {
        if settings.is_empty() {
            format!("{indicator} {operator} {level}")
        } else {
            format!("{indicator} ({settings}) {operator} {level}")
        }
    }

    /// `40 and 60`.
    #[must_use]
    pub fn range(low: &str, high: &str) -> String {
        format!("{low} and {high}")
    }

    /// `Showing 2 of 4`.
    #[must_use]
    pub fn showing(shown: u64, total: u64) -> String {
        format!("Showing {} of {}", count(shown), count(total))
    }

    /// `2 of 4 running`.
    #[must_use]
    pub fn of_running(running: u64, total: u64) -> String {
        format!("{} of {} running", count(running), count(total))
    }

    /// `2 of 3 on`.
    #[must_use]
    pub fn of_on(on: u64, total: u64) -> String {
        format!("{} of {} on", count(on), count(total))
    }

    /// `Last run 16 Dec 2026, 10:30:55 IST`.
    #[must_use]
    pub fn last_run(moment: &str) -> String {
        format!("Last run {moment}")
    }

    /// `Read at 10:30:00 IST`.
    #[must_use]
    pub fn read_at(clock: &str) -> String {
        format!("Read at {clock}")
    }

    /// A scheduled job's name, as the terminal named it; a name it did not
    /// know with its underscores and dashes as spaces and its first letter
    /// a capital.
    #[must_use]
    pub fn job_name(name: &str) -> String {
        let known = match name {
            "health_check_job" => Some("Broker session check"),
            "health_check" => Some("Connection health check"),
            "square_off_warning_job" => Some("Square-off warning"),
            "eod_logout_job" => Some("End-of-day logout"),
            "backup" => Some("Workspace backup"),
            "post_market_analysis" => Some("Post-market analysis"),
            "mcx_close_check" => Some("MCX closing position check"),
            "db_optimise_job" => Some("Database optimisation"),
            "tick_retention_job" => Some("Tick data clean-up"),
            "overnight_optimise_job" => Some("Overnight strategy optimisation"),
            "eod_sync_job" => Some("End-of-day data sync"),
            "webhook_nonce_gc_job" => Some("Webhook replay protection clean-up"),
            "scan_alert_job" => Some("Scan alerts"),
            "practice_square_off_job" => Some("Practice intraday square-off"),
            "pre-market-screener" => Some("Pre-market screener"),
            "eod-position-snapshot" => Some("End-of-day position snapshot"),
            _ => None,
        };
        if let Some(known) = known {
            return known.to_owned();
        }
        let spaced: String = name
            .trim_end_matches("_job")
            .chars()
            .map(|c| if c == '_' || c == '-' { ' ' } else { c })
            .collect();
        let mut chars = spaced.trim().chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }
}

/// What a scan condition measures, as the desk names it.
#[must_use]
pub const fn scan_indicator(value: Indicator) -> &'static str {
    match value {
        Indicator::Rsi => "RSI",
        Indicator::MacdCrossover => "MACD crossover",
        Indicator::VolumeSpike => "Volume spike",
        Indicator::EmaCross => "EMA cross",
        Indicator::PriceBreakout => "Price breakout",
        Indicator::BbSqueeze => "Bollinger squeeze",
        Indicator::GapUp => "Gap up",
        Indicator::GapDown => "Gap down",
        Indicator::AtrExpansion => "ATR expansion",
        Indicator::NearSupport => "Near support",
        Indicator::NearResistance => "Near resistance",
    }
}

/// How a scan condition compares, as the desk writes it.
#[must_use]
pub const fn scan_operator(value: Operator) -> &'static str {
    match value {
        Operator::Above => "above",
        Operator::Below => "below",
        Operator::CrossesAbove => "crosses above",
        Operator::CrossesBelow => "crosses below",
        Operator::Between => "between",
    }
}

/// Why there is no implied volatility, as the straddle widget says it.
#[must_use]
pub const fn no_iv(value: NoIv) -> &'static str {
    match value {
        NoIv::BelowIntrinsic => "price below intrinsic value",
        NoIv::NoTimeValue => "no time value left",
        NoIv::AboveUpperBound => "price above what the option can be worth",
        NoIv::InvalidPrice => "not a valid price",
        NoIv::Expired => "expired",
        NoIv::NoConvergence => "the solver did not settle",
    }
}

/// What a contract's price and open interest changing together mean.
#[must_use]
pub const fn oi_signal(value: OiSignal) -> &'static str {
    match value {
        OiSignal::LongBuildup => "Long build-up",
        OiSignal::ShortCovering => "Short covering",
        OiSignal::ShortBuildup => "Short build-up",
        OiSignal::LongUnwinding => "Long unwinding",
        OiSignal::OiAddition => "Positions added",
        OiSignal::OiReduction => "Positions closed",
        OiSignal::PriceUpFlatOi => "Price up",
        OiSignal::PriceDownFlatOi => "Price down",
        OiSignal::Neutral => "No change",
    }
}

/// What a put-call ratio of open interest suggests.
#[must_use]
pub const fn pcr_sentiment(value: PcrSentiment) -> &'static str {
    match value {
        PcrSentiment::Bullish => "Bullish",
        PcrSentiment::Bearish => "Bearish",
        PcrSentiment::Neutral => "Neutral",
        PcrSentiment::Unavailable => "Not available",
    }
}

/// Where a forward price came from.
#[must_use]
pub const fn forward_source(value: ForwardSource) -> &'static str {
    match value {
        ForwardSource::Future => "Future",
        ForwardSource::PutCallParity => "Put-call parity",
        ForwardSource::Carry => "Spot and carry",
    }
}

/// The idle lock's length: `1 minute`, `15 minutes`.
#[must_use]
pub fn minutes(count: u16) -> String {
    let unit = if count == 1 { "minute" } else { "minutes" };
    format!("{} {unit}", crate::en_in::quantity(i64::from(count)))
}

/// The Portfolio widget: what a real broker account holds and can trade
/// with, read only.
pub mod portfolio {
    /// The shares held.
    pub const HOLDINGS: &str = "Holdings";
    /// The broker's positions.
    pub const POSITIONS: &str = "Positions";
    /// The money for trading.
    pub const MARGIN: &str = "Margin";
    /// The holdings pledged for margin.
    pub const PLEDGED: &str = "Pledged";
    /// `Holdings (12)`.
    #[must_use]
    pub fn counted(name: &str, count: usize) -> String {
        format!("{name} ({count})")
    }

    /// In place of a figure the broker leaves out.
    pub const NOT_GIVEN: &str = "Not given";

    /// What the holdings are worth now.
    pub const CURRENT_VALUE: &str = "Current value";
    /// What they cost.
    pub const INVESTED: &str = "Invested";
    /// Profit or loss since they were bought.
    pub const OVERALL_PNL: &str = "Overall P&L";
    /// The change since the last close.
    pub const TODAY: &str = "Today";
    /// A share's column.
    pub const SHARE: &str = "Share";
    /// Its quantity.
    pub const QUANTITY: &str = "Qty";
    /// Its average price.
    pub const AVERAGE: &str = "Avg";
    /// Its last price.
    pub const LAST: &str = "LTP";
    /// What it is worth now.
    pub const VALUE: &str = "Value";
    /// A profit or a loss.
    pub const PNL: &str = "P&L";
    /// How much of a holding is pledged.
    #[must_use]
    pub fn pledged(count: &str) -> String {
        format!("{count} pledged")
    }
    /// How much of a holding is bought and not delivered yet.
    #[must_use]
    pub fn on_the_way(count: &str) -> String {
        format!("{count} on the way")
    }
    /// The share of the whole a holding is.
    #[must_use]
    pub fn of_total(percent: &str) -> String {
        format!("{percent} of total")
    }

    /// The positions' profit or loss.
    #[must_use]
    pub fn positions_pnl(open: usize) -> String {
        format!("P&L ({open} open)")
    }
    /// The part booked.
    pub const BOOKED: &str = "Booked";
    /// The part still open.
    pub const OPEN: &str = "Open";
    /// A position's instrument.
    pub const INSTRUMENT: &str = "Instrument";

    /// What can be traded with now.
    pub const FREE: &str = "Free to trade";
    /// The cash part.
    pub const FREE_CASH: &str = "Cash";
    /// The part from pledged holdings.
    pub const FREE_PLEDGE: &str = "From pledged holdings";
    /// Margin in use.
    pub const USED: &str = "In use";
    /// The part of it that funds MTF.
    pub const USED_MTF: &str = "In use for MTF";
    /// Profit not settled yet.
    pub const UNSETTLED: &str = "Not settled yet";
    /// Added today.
    pub const ADDED: &str = "Added today";
    /// Withdrawn today.
    pub const WITHDRAWN: &str = "Withdrawn today";
    /// The column of falls.
    pub const IF_PLEDGED_FALL: &str = "If pledged holdings fall";
    /// The margin such a fall takes away.
    pub const MARGIN_LOST: &str = "Margin lost";
    /// What is left free after it.
    pub const FREE_AFTER: &str = "Free after";
    /// Under the table of falls: how it is worked out.
    pub const FALL_NOTE: &str = "An estimate: every pledged holding falls by the same part \
        and the haircuts stay as they are. Open positions are not moved.";
    /// In place of the table of falls when nothing is pledged.
    pub const NOTHING_PLEDGED_MARGIN: &str = "None of this margin comes from pledged holdings.";
    /// In place of the table of falls when the broker does not say.
    pub const PLEDGE_MARGIN_NOT_GIVEN: &str = "This broker does not say how much margin your \
        pledged holdings give.";

    /// What the pledged holdings are worth now.
    pub const PLEDGED_VALUE: &str = "Pledged value";
    /// Margin all pledged holdings give.
    pub const PLEDGE_MARGIN: &str = "Margin it gives";
    /// The haircut.
    pub const HAIRCUT: &str = "Haircut";
    /// The value left after it.
    pub const AFTER_HAIRCUT: &str = "After haircut";
    /// Under the pledged holdings.
    pub const PLEDGED_NOTE: &str = "Pledge and unpledge with your broker. The broker's \
        haircuts can change any day.";

    /// The shares bought with the broker's money.
    pub const FUNDED: &str = "MTF";
    /// What the broker has lent on them, estimated.
    pub const LOAN_ABOUT: &str = "Broker's loan, about";
    /// What was paid for them.
    pub const PAID: &str = "Paid for them";
    /// The person's own part of it, estimated.
    pub const OWN_ABOUT: &str = "Your money, about";
    /// What a day of the loan costs, estimated.
    pub const INTEREST_ABOUT: &str = "Interest a day, about";
    /// The column of what was paid.
    pub const PAID_SHORT: &str = "Paid";
    /// The column of the person's own part.
    pub const OWN_SHORT: &str = "Your money";
    /// The column of the broker's part.
    pub const LOAN_SHORT: &str = "Loan";
    /// Under the loans: how they are worked out.
    pub const LOANS_NOTE: &str = "Estimates: your broker does not say what it has lent. Your \
        money is what it asks today for the same shares at the price you paid, which may have \
        been different on the day. Interest charged so far is not known.";
    /// Added when the broker's interest depends on the plan.
    pub const NO_RATE: &str = "This broker's interest depends on your plan, so look in its app.";
    /// Added to say where the interest is from; `day` as `28 Dec 2026`.
    #[must_use]
    pub fn rate_read(day: &str) -> String {
        format!("The interest is from your broker's page as it was on {day}.")
    }
    /// Why the loan on a share isn't known, from the engine's code.
    #[must_use]
    pub fn loan_unknown(code: &str) -> &'static str {
        match code {
            "price_not_given" => "No price paid given",
            "unsupported" => "No margin figure here",
            _ => "Broker didn't answer",
        }
    }
    /// The shares that can be bought with the broker's money.
    pub const FUNDABLE: &str = "MTF list";
    /// How many there are.
    pub const FUNDABLE_COUNT: &str = "Shares your broker lends on";
    /// The column of exchanges.
    pub const EXCHANGE: &str = "Exchange";
    /// The column of shares held.
    pub const YOU_HOLD: &str = "You hold";
    /// The field that looks one up.
    pub const FUNDABLE_FIND: &str = "Find a share";
    /// The note under the list.
    pub const FUNDABLE_NOTE: &str = "Your broker lends part of the price of these (MTF) and takes \
        interest on it by the day. It changes the list, so an order can still be refused.";
    /// The list is not in yet.
    pub const FUNDABLE_LATER: &str = "The list is not in yet";
    /// Under [`FUNDABLE_LATER`].
    pub const FUNDABLE_LATER_DETAIL: &str = "FlintTrade reads it once the account is signed in, \
        and asks again by itself.";
    /// None is found.
    pub const FUNDABLE_NONE: &str = "Not on the list";
    /// Under [`FUNDABLE_NONE`].
    pub const FUNDABLE_NONE_DETAIL: &str = "Your broker doesn't lend on a share whose code holds \
        these letters.";
    /// The day the list is from.
    #[must_use]
    pub fn list_of(day: &str) -> String {
        format!("List of {day}")
    }
    /// No margin-funded shares.
    pub const NO_FUNDED: &str = "No margin-funded shares";
    /// Under [`NO_FUNDED`].
    pub const NO_FUNDED_DETAIL: &str = "Shares you buy with your broker's money (MTF) show here, \
        with about what it has lent you and what a day of that costs.";
    /// Under [`NO_FUNDED`], at a broker whose API leaves them out.
    pub const FUNDED_NOT_SHOWN: &str = "Groww does not tell other apps about margin-funded \
        shares, so look for them in its own app.";

    /// No holdings.
    pub const NO_HOLDINGS: &str = "No holdings";
    /// Under [`NO_HOLDINGS`].
    pub const NO_HOLDINGS_DETAIL: &str = "Shares show here once your broker has them.";
    /// No positions.
    pub const NO_POSITIONS: &str = "No positions today";
    /// Under [`NO_POSITIONS`].
    pub const NO_POSITIONS_DETAIL: &str = "This lists the positions at your broker. Practice \
        positions are in the Positions widget.";
    /// Nothing pledged.
    pub const NO_PLEDGED: &str = "Nothing pledged";
    /// Under [`NO_PLEDGED`].
    pub const NO_PLEDGED_DETAIL: &str = "Holdings you pledge with your broker for margin show \
        here.";

    /// The desk has no session with the engine.
    pub const NEEDS_ENGINE: &str = "Sign in to see your portfolio";
    /// Under [`NEEDS_ENGINE`].
    pub const NEEDS_ENGINE_DETAIL: &str = "Open Settings, then System, and sign in to FlintTrade.";
    /// No broker account.
    pub const NO_ACCOUNT: &str = "No broker account yet";
    /// Under [`NO_ACCOUNT`].
    pub const NO_ACCOUNT_DETAIL: &str = "Connect one, and its holdings, margin and positions \
        show here.";
    /// The vault is closed.
    pub const VAULT_CLOSED: &str = "Your broker accounts are locked";
    /// Under [`VAULT_CLOSED`].
    pub const VAULT_CLOSED_DETAIL: &str = "FlintTrade could not open the store that keeps your \
        broker sign-ins. Restart FlintTrade and look again.";
    /// This session may not read accounts.
    pub const NOT_ALLOWED: &str = "This sign-in can't read accounts";
    /// Under [`NOT_ALLOWED`].
    pub const NOT_ALLOWED_DETAIL: &str = "Sign in to FlintTrade as its owner to see them.";
    /// The broker session ended.
    #[must_use]
    pub fn sign_in(broker: &str) -> String {
        format!("Sign in to {broker} again")
    }
    /// Under [`sign_in`].
    pub const SIGN_IN_DETAIL: &str = "The broker's sign-in has ended. Your holdings show once \
        you are signed in.";
    /// No answer came that could be shown.
    #[must_use]
    pub fn no_answer(broker: &str) -> String {
        format!("{broker} didn't answer")
    }
    /// Under [`no_answer`].
    pub const NO_ANSWER_DETAIL: &str = "The desk asks again every 30 seconds.";
    /// The broker has switched the read off for a while.
    #[must_use]
    pub fn closed(broker: &str) -> String {
        format!("{broker} has this switched off right now")
    }
    /// Under [`closed`].
    pub const CLOSED_DETAIL: &str = "Brokers often do so at night. The desk asks again every \
        30 seconds.";
    /// FlintTrade cannot read this from the broker.
    #[must_use]
    pub fn unsupported(broker: &str) -> String {
        format!("FlintTrade can't read this from {broker} yet")
    }
    /// Under [`unsupported`].
    pub const UNSUPPORTED_DETAIL: &str = "See it in the broker's own app.";
    /// While the first read is on its way.
    pub const READING: &str = "Reading your account";

    /// Rows the engine could not read.
    #[must_use]
    pub fn unread(count: usize) -> String {
        if count == 1 {
            "1 row from the broker could not be read and is missing here.".to_owned()
        } else {
            format!("{count} rows from the broker could not be read and are missing here.")
        }
    }
    /// Holdings left out of the totals.
    #[must_use]
    pub fn not_in_totals(count: usize) -> String {
        if count == 1 {
            "1 holding has no price, so it is not in the totals.".to_owned()
        } else {
            format!("{count} holdings have no price, so they are not in the totals.")
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn counts_read_right() {
            assert_eq!(super::counted(super::HOLDINGS, 12), "Holdings (12)");
            assert!(super::unread(1).starts_with("1 row "));
            assert!(super::unread(2).starts_with("2 rows "));
            assert!(super::not_in_totals(1).starts_with("1 holding "));
            assert!(super::not_in_totals(3).starts_with("3 holdings "));
        }
    }
}

/// The Agent widget.
pub mod agent {
    use crate::en_in;
    use flinttrade_core::Decimal;

    // Where the agent is.
    /// Not at work.
    pub const OFF: &str = "The agent is not trading";
    /// Getting ready.
    pub const STARTING: &str = "The agent is starting";
    /// Before the market opens.
    pub const WAITING: &str = "The agent waits for the market to open";
    /// At work.
    pub const TRADING: &str = "The agent is trading in Practice";
    /// Closing what it holds.
    pub const STOPPING: &str = "The agent is stopping";
    /// Its last run ended in a fault.
    pub const FAILED: &str = "The agent stopped after a fault";
    /// The engine is not sure of its positions.
    pub const UNSURE: &str = "The agent stopped, and its positions are not confirmed";
    /// Under it.
    pub const UNSURE_WHY: &str = "Check Positions and Orders before you start it again.";
    /// A state from a newer engine.
    pub const UNKNOWN: &str = "The engine gave a state this desk does not know";

    // Why there is nothing to show.
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "The agent needs the engine";
    /// Under it.
    pub const NEEDS_ENGINE_DETAIL: &str =
        "It runs in the engine, on this computer. Press Sign in at the top of the desk.";
    /// This version has no agent.
    pub const ABSENT: &str = "The agent is not in this version yet";
    /// What to do instead.
    pub const ABSENT_DETAIL: &str = "It comes with a later update.";
    /// The session is not Practice.
    pub const NEEDS_PRACTICE: &str = "The agent trades in Practice only";
    /// Under it.
    pub const NEEDS_PRACTICE_DETAIL: &str = "Choose Practice from the mode button in \
        the top bar. It needs a connected broker.";
    /// Switched off in the engine.
    pub const SWITCHED_OFF: &str = "The agent is switched off in the engine";
    /// Under it.
    pub const SWITCHED_OFF_DETAIL: &str = "It is off until you turn it on. In the workspace's \
        workspace.json, set enabled to true under ai, autonomous_agent.";
    /// While it is read.
    pub const READING: &str = "Reading the agent";
    /// The engine did not say.
    pub const UNREAD: &str = "The engine could not say how the agent is. Trying again.";

    // Its tabs.
    /// What it does now.
    pub const TAB_NOW: &str = "Now";
    /// What it may do.
    pub const TAB_MAY: &str = "What it may do";
    /// Its runs before.
    pub const TAB_RUNS: &str = "Earlier runs";

    // What stands at the top.
    /// The day's result.
    pub const DAY: &str = "Closed today, before charges";
    /// Its entries.
    pub const ENTRIES: &str = "Entries today";
    /// Its looks at the market.
    pub const LOOKS: &str = "Market checks";
    /// Its AI calls.
    pub const CALLS: &str = "AI calls";
    /// What it holds.
    pub const HOLDS: &str = "What it holds";
    /// Nothing held.
    pub const HOLDS_NOTHING: &str = "Nothing is open.";
    /// Heading of the record.
    pub const STORY: &str = "What it did, and why";
    /// No record yet.
    pub const STORY_EMPTY: &str = "Nothing yet. Each order, each skipped trade and each stop \
        shows here with its reason.";

    // A held position's columns.
    /// The symbol.
    pub const SYMBOL: &str = "Symbol";
    /// Units, below zero when sold.
    pub const UNITS: &str = "Units";
    /// The entry price.
    pub const ENTRY: &str = "Entry";
    /// The stop-loss.
    pub const STOP_AT: &str = "Stop-loss";
    /// The target.
    pub const TARGET_AT: &str = "Target";

    // What it may do.
    /// The symbols.
    pub const MAY_TRADE: &str = "May trade";
    /// The largest position.
    pub const LARGEST: &str = "Largest position";
    /// The stop-loss of an entry.
    pub const STOP: &str = "Stop-loss on each entry";
    /// The target of an entry.
    pub const TARGET: &str = "Target on each entry";
    /// Entries in one symbol.
    pub const ENTRIES_EACH: &str = "Entries a day in one symbol";
    /// The day's loss.
    pub const DAY_LOSS: &str = "Stops for the day at a loss of";
    /// The AI model.
    pub const MODEL: &str = "Asks the AI model";
    /// The person's plan.
    pub const PLAN: &str = "Your plan";
    /// Under them.
    pub const MAY_DETAIL: &str = "You set these when you start it. It cannot change them, turn \
        off the kill switch or read your broker keys.";
    /// Heading of the Live permission.
    pub const LIVE: &str = "Live";
    /// This agent and Live.
    pub const LIVE_DETAIL: &str = "From here the agent sends Practice orders only. An AI's \
        permission to trade Live is in Settings, under Risk and safety.";
    /// Opens it.
    pub const OPEN_SAFETY: &str = "Open Risk and safety";

    // Starting it.
    /// Opens the form, and starts it from there.
    pub const START: &str = "Start in Practice";
    /// While it starts.
    pub const START_BUSY: &str = "Starting";
    /// The form's heading.
    pub const START_TITLE: &str = "Start the agent in Practice";
    /// Under it.
    pub const START_DETAIL: &str = "Every minute it reads prices and asks the AI you chose in \
        Settings, under AI models, what to do. It uses pretend money, closes all before the \
        market does, and goes on the next day until you stop it.";
    /// Opens AI models in Settings.
    pub const CHOOSE_AI: &str = "Choose its AI";
    /// The choice of what it trades.
    pub const TRADE: &str = "What it trades";
    /// Shares.
    pub const TRADE_SHARES: &str = "Shares";
    /// Options on the two indices.
    pub const TRADE_OPTIONS: &str = "Index options";
    /// The choice of indices.
    pub const TRADE_INDICES: &str = "Indices";
    /// Under it.
    pub const NOTE_OPTIONS: &str = "It buys one lot of a call when its AI expects a rise, or of \
        a put when it expects a fall. It never sells an option it does not hold. The stop-loss and \
        target are in % of the option's own price.";
    /// Neither is picked.
    pub const FAULT_INDICES: &str = "Pick NIFTY, SENSEX or both.";
    /// The largest position in options.
    pub const ONE_LOT: &str = "1 lot";
    /// The symbols' box.
    pub const BOX_SYMBOLS: &str = "NSE shares it may trade";
    /// Under it.
    pub const NOTE_SYMBOLS: &str = "Up to 20 symbols, with commas between them.";
    /// The units' box.
    pub const BOX_UNITS: &str = "Most shares in one position";
    /// The stop's box.
    pub const BOX_STOP: &str = "Stop-loss, in %";
    /// The target's box.
    pub const BOX_TARGET: &str = "Target, in %";
    /// The day's loss box.
    pub const BOX_DAY_LOSS: &str = "Stop for the day at a loss of, in ₹";
    /// The entries' box.
    pub const BOX_ENTRIES: &str = "Entries a day in each";
    /// The plan's box.
    pub const BOX_PLAN: &str = "Your plan, if you have one";
    /// Under it.
    pub const NOTE_PLAN: &str = "The AI model reads it each time. Leave out passwords and \
        keys.";
    /// A whole number is needed.
    pub const FAULT_WHOLE: &str = "Type a whole number above 0.";
    /// A percentage is needed.
    pub const FAULT_PERCENT: &str = "Type a number above 0, up to 100.";
    /// An amount is needed.
    pub const FAULT_AMOUNT: &str = "Type an amount above ₹0.";
    /// No symbol, too many, or an odd one.
    pub const FAULT_SYMBOLS: &str = "Type 1 to 20 symbols, such as RELIANCE, TCS.";
    /// The plan is too long.
    pub const FAULT_PLAN: &str = "Keep it under 2,000 characters.";
    /// Leaves the form.
    pub const CANCEL: &str = "Cancel";

    // Stopping it.
    /// Stops it.
    pub const STOP_NOW: &str = "Stop and close its positions";
    /// While it is asked.
    pub const STOP_BUSY: &str = "Asking it to stop";
    /// It runs already, or its last run is not settled.
    pub const REFUSED_OWNED: &str = "The agent is already at work, or its last run is not \
        settled yet.";
    /// Something is open in Practice.
    pub const REFUSED_NOT_FLAT: &str = "Close your Practice positions and cancel your open \
        Practice orders first. The agent starts with none.";
    /// The engine lacks something it needs.
    pub const REFUSED_NEEDS: &str = "The engine could not start it. Check that an AI model is \
        set up and running.";
    /// It was not running.
    pub const REFUSED_NOT_RUNNING: &str = "The agent is not running.";
    /// The engine did not take a press.
    pub const REFUSED: &str = "The engine did not do that.";
    /// Not known whether it did.
    pub const NOT_SURE: &str = "The engine did not answer. Look at the state above before you \
        try again.";

    // Earlier runs.
    /// None.
    pub const RUNS_EMPTY: &str = "No runs yet.";
    /// When a run began.
    pub const RUN_BEGAN: &str = "Began";
    /// Its symbols.
    pub const RUN_SYMBOLS: &str = "Symbols";
    /// How it ended.
    pub const RUN_ENDED: &str = "Ended";
    /// Its result.
    pub const RUN_RESULT: &str = "P&L before charges";
    /// Ended as asked or at the close.
    pub const RUN_DONE: &str = "Stopped";
    /// Still going.
    pub const RUN_ON: &str = "At work";
    /// In a fault.
    pub const RUN_FAILED: &str = "Fault";
    /// Not confirmed.
    pub const RUN_UNSURE: &str = "Not confirmed";

    // What it did.
    /// A run began.
    pub const DID_START: &str = "Started";
    /// A run ends.
    pub const DID_END: &str = "Began to stop";
    /// The person stopped it.
    pub const ENDING_ASKED: &str = "It was told to stop.";
    /// The day ended.
    pub const ENDING_DAY: &str = "The market session is ending.";
    /// All closed.
    pub const DID_FLAT: &str = "Closed all its positions";
    /// A fault.
    pub const DID_FAIL: &str = "Stopped after a fault";
    /// Under it.
    pub const DID_FAIL_WHY: &str = "The engine's log has the detail.";
    /// It ended for want of a price.
    pub const FAULT_PRICE: &str = "It had no live price for one of its symbols. Check the \
        symbols and your broker's connection, then start it again.";
    /// It ended for want of the AI model.
    pub const FAULT_MODEL: &str = "The AI model did not answer. Check that the model you set up \
        for FlintTrade is running, then start it again.";
    /// An exit by rule.
    pub const BY_RULE: &str = "To close a position: its stop-loss, its target, or the end of \
        the run.";
    /// By its stop-loss.
    pub const RULE_STOP: &str = "The price reached its stop-loss.";
    /// By its target.
    pub const RULE_TARGET: &str = "The price reached its target.";
    /// By the kill switch.
    pub const RULE_KILL: &str = "The kill switch is on.";
    /// By a fault of its own.
    pub const RULE_FAULT: &str = "The agent could not go on.";
    /// Someone else closed it.
    pub const CLOSED_ELSEWHERE_WHY: &str = "You or the Practice account's own square-off closed \
        it. The agent counts it at the last price.";
    /// No trade chosen.
    pub const MODEL_HELD: &str = "No trade was chosen.";
    /// No prices at all.
    pub const NO_PRICES: &str = "Had no prices";
    /// Why that matters.
    pub const NO_PRICE_WHY: &str = "It needs live prices from your broker, and does not trade \
        without them.";
    /// No candles of the day.
    pub const NO_CANDLES_WHY: &str = "It needs the day's one-minute candles from your broker. \
        The first comes a minute after the market opens.";
    /// No list of the day's options.
    pub const NO_OPTIONS_WHY: &str = "It needs the day's list of options, which comes over the \
        internet each morning.";
    /// The AI model did not answer.
    pub const NO_MODEL: &str = "The AI model did not answer";
    /// Under it.
    pub const NO_MODEL_WHY: &str = "Check that the AI model you set up for FlintTrade is \
        running.";
    /// All calls used.
    pub const NO_CALLS: &str = "Used all its AI calls";
    /// Under it.
    pub const NO_CALLS_WHY: &str =
        "It chooses nothing more today. Its stop-loss and target still work.";
    /// A safety check stopped it.
    pub const BRAKE: &str = "Stopped by a safety check";
    /// Under it.
    pub const BRAKE_WHY: &str = "The kill switch, a limit or its session no longer let it trade.";
    /// The day's loss reached.
    pub const DAY_DONE: &str = "Opened nothing";
    /// Under it.
    pub const DAY_DONE_WHY: &str = "It reached its loss for the day.";
    /// Asked to stop.
    pub const BLOCKED_STOPPING: &str = "It was told to stop.";
    /// The market is shut.
    pub const BLOCKED_CLOSED: &str = "The market is closed.";
    /// Too late in the day.
    pub const BLOCKED_LATE: &str = "It is too late in the day for a new entry.";
    /// No entries left.
    pub const BLOCKED_ENTRIES: &str = "It has used its entries for that symbol today.";
    /// It holds one.
    pub const BLOCKED_HOLDS: &str = "It holds that symbol already.";

    /// The most units.
    #[must_use]
    pub fn units(count: u64) -> String {
        if count == 1 {
            "1 unit".to_owned()
        } else {
            format!("{} units", en_in::group(&count.to_string()))
        }
    }

    /// An order that filled.
    #[must_use]
    pub fn filled(buy: bool, quantity: u64, symbol: &str, price: Option<&str>) -> String {
        let did = if buy { "Bought" } else { "Sold" };
        match price {
            Some(price) => format!("{did} {quantity} {symbol} at {price}"),
            None => format!("{did} {quantity} {symbol}"),
        }
    }

    /// An order that was refused.
    #[must_use]
    pub fn not_placed(buy: bool, quantity: u64, symbol: &str) -> String {
        let act = if buy { "buy" } else { "sell" };
        format!("Did not {act} {quantity} {symbol}: the order was refused")
    }

    /// An order whose end is not clear.
    #[must_use]
    pub fn unclear(buy: bool, quantity: u64, symbol: &str) -> String {
        let act = if buy { "buy" } else { "sell" };
        format!("Sent an order to {act} {quantity} {symbol}, with no clear answer")
    }

    /// Its AI model chose the trade.
    #[must_use]
    pub const fn model_chose(buy: bool) -> &'static str {
        if buy {
            "The AI model chose to buy."
        } else {
            "The AI model chose to sell."
        }
    }

    /// The same, with the reason the model gave.
    #[must_use]
    pub fn model_said(buy: bool, reason: &str) -> String {
        if reason.is_empty() {
            return model_chose(buy).to_owned();
        }
        let act = if buy { "buy" } else { "sell" };
        format!("The AI model chose to {act}. It said: {reason}")
    }

    /// It expected an index to move, with the reason it gave.
    #[must_use]
    pub fn model_expected(rises: bool, index: &str, reason: &str) -> String {
        let way = if rises { "rise" } else { "fall" };
        let said = if reason.is_empty() {
            String::new()
        } else {
            format!(" It said: {reason}")
        };
        format!("The AI model expected {index} to {way}.{said}")
    }

    /// Options on these indices.
    #[must_use]
    pub fn options_on(indices: &str) -> String {
        format!("Options on {indices}")
    }

    /// No list of one index's options.
    #[must_use]
    pub fn no_options(index: &str) -> String {
        format!("Had no list of {index} options")
    }

    /// Its own rules held back a trade on an index.
    #[must_use]
    pub fn skipped_index(rises: bool, index: &str) -> String {
        format!(
            "Did not trade {index}, though the AI model expected it to {}",
            if rises { "rise" } else { "fall" }
        )
    }

    /// A position that was closed by someone else.
    #[must_use]
    pub fn closed_elsewhere(quantity: u64, symbol: &str) -> String {
        format!("{quantity} {symbol} was closed outside the agent")
    }

    /// Its own rules held a chosen trade back.
    #[must_use]
    pub fn skipped(buy: bool, symbol: &str) -> String {
        format!(
            "Did not {} {symbol}, though the AI model chose to",
            if buy { "buy" } else { "sell" }
        )
    }

    /// No price for one symbol.
    #[must_use]
    pub fn no_price(symbol: &str) -> String {
        format!("Had no price for {symbol}")
    }

    /// No candles for one symbol.
    #[must_use]
    pub fn no_candles(symbol: &str) -> String {
        format!("Had no candles for {symbol}")
    }

    /// The symbols it left alone.
    #[must_use]
    pub fn left_alone(symbols: &[&str]) -> String {
        match symbols {
            [one] => format!("Left {one} alone"),
            [one, two] => format!("Left {one} and {two} alone"),
            many => format!("Left {} symbols alone", many.len()),
        }
    }

    /// The result of the day's closed positions.
    #[must_use]
    pub fn day_result(pnl: Decimal) -> String {
        if pnl.is_zero() {
            "The day's result is ₹0.".to_owned()
        } else if pnl.is_sign_positive() {
            format!("The day's profit is {}.", en_in::rupees(pnl, 2))
        } else {
            format!("The day's loss is {}.", en_in::rupees(pnl.abs(), 2))
        }
    }

    /// The same thing, more than once in a row.
    #[must_use]
    pub fn times(count: u32) -> String {
        format!("{count} times")
    }

    /// Entries used of those allowed.
    #[must_use]
    pub fn of(used: u64, most: u64) -> String {
        format!("{used} of {}", en_in::group(&most.to_string()))
    }
}

/// The Strategies window: bringing one in from another platform, and the
/// ones saved.
pub mod strategies {
    use crate::en_in;
    use flinttrade_core::Decimal;

    fn count(n: usize) -> String {
        en_in::number(Decimal::from(n), 0)
    }

    /// The window.
    pub const TITLE: &str = "Strategies";
    /// The menu's one heading.
    pub const MENU: &str = "Strategies";
    /// The saved ones.
    pub const SAVED: &str = "Saved";
    /// Bringing one in.
    pub const IMPORT: &str = "Import";

    // The platforms.
    /// TradingView's language.
    pub const PINE: &str = "TradingView (Pine Script)";
    /// Scripts and notebooks.
    pub const PYTHON: &str = "Python";
    /// AmiBroker's formulas.
    pub const AMIBROKER: &str = "AmiBroker";
    /// Chartink's scans.
    pub const CHARTINK: &str = "Chartink";
    /// Tradetron's exported strategies.
    pub const TRADETRON: &str = "Tradetron";
    /// AlgoTest's strategies.
    pub const ALGOTEST: &str = "AlgoTest";
    /// OpenAlgo's workflows.
    pub const OPENALGO_FLOW: &str = "OpenAlgo Flow";
    /// MetaTrader 4 and 5.
    pub const META_TRADER: &str = "MetaTrader";
    /// NinjaTrader.
    pub const NINJA_TRADER: &str = "NinjaTrader";
    /// TradeStation's language.
    pub const EASY_LANGUAGE: &str = "TradeStation (EasyLanguage)";
    /// A workbook's formulas.
    pub const EXCEL: &str = "Excel formulas";
    /// Code for any other platform.
    pub const OTHER: &str = "Another platform";
    /// No script: the person says what it does.
    pub const OWN_WORDS: &str = "My own words";
    /// The desk tells the platform from the text.
    pub const WORK_IT_OUT: &str = "Work it out";

    /// Before the platforms an AI drafts from.
    pub const WITH_AI: &str = "With a draft by an AI:";

    // What is asked.
    /// The page's title.
    pub const IMPORT_TITLE: &str = "Import a strategy";
    /// Under it.
    pub const IMPORT_DETAIL: &str = "Paste a script or open its file. FlintTrade reads it on \
        this computer, never runs it, and shows what became of every line. What it can't read \
        itself, an AI can draft. Nothing is sent to one before you press the button for it.";
    /// Over the platforms.
    pub const FROM: &str = "Written for";
    /// Over the candles.
    pub const CANDLE: &str = "Candle it trades on";
    /// Under the candles.
    pub const CANDLE_DETAIL: &str = "Used only when the script does not say.";
    /// The box for the script.
    pub const SCRIPT: &str = "Script";
    /// In it while empty.
    pub const SCRIPT_HINT: &str = "Paste the script here";
    /// The price step's box.
    pub const STEP: &str = "Price step";
    /// What it is for.
    pub const STEP_DETAIL: &str = "Fill this in if the script gives stops or targets in ticks.";
    /// Picks a file.
    pub const OPEN_FILE: &str = "Open a file";
    /// Reads the script.
    pub const CONVERT: &str = "Convert";
    /// While it does.
    pub const CONVERTING: &str = "Converting";
    /// A file on this computer that was opened.
    #[must_use]
    pub fn opened(name: &str, lines: usize) -> String {
        format!("{name}, {}", self::lines(lines))
    }
    /// A file too long for the box.
    pub const NOT_SHOWN: &str = "It is too long to show here. It is converted whole.";
    /// Puts the box back in place of a file.
    pub const PASTE_INSTEAD: &str = "Paste a script instead";

    /// A candle's length: minutes, or a day.
    #[must_use]
    pub fn candle(minutes: Option<u16>) -> String {
        match minutes {
            None => "1 day".to_owned(),
            Some(60) => "1 hour".to_owned(),
            Some(n) => format!("{n} min"),
        }
    }

    // What is wrong with it.
    /// Nothing to read.
    pub const NO_SCRIPT: &str = "Paste a script or open a file first.";
    /// Over the engine's limit.
    pub const TOO_LONG: &str = "This script is larger than 4 MB, the most FlintTrade can keep.";
    /// The text does not tell.
    pub const PICK_PLATFORM: &str = "FlintTrade can't tell where this script is from. Pick the \
        platform it was written for, or Another platform.";
    /// More than a model is asked.
    pub const TOO_LONG_FOR_AI: &str = "This is larger than 200 KB, the most FlintTrade sends to \
        an AI. Leave out what the strategy does not need.";
    /// Not a price step.
    pub const BAD_STEP: &str = "Give a number above 0, such as 0.05.";
    /// The file could not be read.
    pub const NOT_TEXT: &str = "That file could not be read. Save the script as a text file, or \
        paste it here.";
    /// A program, not a script.
    pub const COMPILED: &str = "That file is a compiled program, which FlintTrade does not open. \
        Open the script it was made from, or describe the strategy in your own words.";
    /// A zip or a workbook without any.
    pub const NO_CODE: &str = "That file has no script or formula in it.";
    /// The computer shows no file window.
    pub const NO_PICKER: &str = "This computer did not open a window to pick a file. Paste the \
        script here.";

    // How it came out.
    /// No strategy in it.
    pub const NONE: &str = "There is no strategy in this script";
    /// Under it.
    pub const NONE_DETAIL: &str = "Check that it is the whole script, and that the platform is \
        right.";
    /// A script that places its own orders.
    pub const AS_IT_IS: &str = "FlintTrade can test this script as it is";
    /// Under it.
    pub const AS_IT_IS_DETAIL: &str = "It places its own OpenAlgo orders, so it was not turned \
        into rules. Test it on past prices without changing a line. To edit it as blocks or run it \
        in Practice, press Change the script and choose Another platform: an AI can then draft it.";
    /// Lines that affect orders are missing.
    #[must_use]
    pub fn blocked(n: usize) -> String {
        if n == 1 {
            "1 line that affects orders was not converted".to_owned()
        } else {
            format!("{} lines that affect orders were not converted", count(n))
        }
    }
    /// Under it.
    pub const BLOCKED_DETAIL: &str = "You can save this strategy, but it can't start while they \
        are missing.";
    /// Everything converted, some of it with a difference.
    #[must_use]
    pub fn changed(n: usize) -> String {
        if n == 1 {
            "Converted, and 1 line works differently here".to_owned()
        } else {
            format!("Converted, and {} lines work differently here", count(n))
        }
    }
    /// Under it.
    pub const CHANGED_DETAIL: &str = "Read them before you rely on it. They can change when it \
        trades.";
    /// Everything converted.
    pub const SAME: &str = "Every line that affects orders was converted";
    /// Under it.
    pub const SAME_DETAIL: &str = "Test it before you rely on it.";
    /// What it was read as, when the text told.
    #[must_use]
    pub fn read_as(platform: &str) -> String {
        format!("Read as {platform}")
    }
    /// Back to the script and what was asked.
    pub const CHANGE_SCRIPT: &str = "Change the script";

    // A draft by an AI.
    /// The page's title, before anything is sent.
    pub const DRAFT_TITLE: &str = "Let an AI draft this strategy";
    /// Under it.
    #[must_use]
    pub fn draft_detail(platform: &str) -> String {
        format!(
            "FlintTrade has no reader of its own for this ({platform}). A model in your Unsloth \
             Studio can rewrite it, and FlintTrade checks its answer. It can still be wrong."
        )
    }
    /// The candle it will trade on, as [`candle`] names it.
    #[must_use]
    pub fn draft_candle(candle: &str) -> String {
        format!(
            "The draft will trade on {candle} candles. To pick another, go back with Change the script."
        )
    }
    /// Over the text.
    pub const DRAFT_SENT: &str = "What will be sent";
    /// Under it: what goes with it, and where.
    #[must_use]
    pub fn draft_where(address: &str) -> String {
        format!(
            "FlintTrade sends it to Unsloth Studio at {address}, with a guide to FlintTrade's own \
             code. It may ask the model to correct its answer, at most twice. The model gets no tools \
             and can't place orders."
        )
    }
    /// The lines something was taken out of.
    pub const DRAFT_HIDDEN: &str = "Taken out before sending";
    /// Under each.
    pub const DRAFT_HIDDEN_WHY: &str = "It looked like a key, a password or an account number.";
    /// Nothing was found to take out.
    pub const DRAFT_NOTHING_HIDDEN: &str = "FlintTrade found no key or password in it. Check the \
        text yourself before you send it.";
    /// Over the loaded models.
    pub const DRAFT_MODEL: &str = "Model";
    /// The one button that sends it.
    #[must_use]
    pub fn draft_send(model: &str) -> String {
        format!("Send to {model}")
    }
    /// The way to Studio's window.
    pub const DRAFT_OPEN_STUDIO: &str = "Open Unsloth Studio";
    /// While the model answers.
    #[must_use]
    pub fn draft_writing(model: &str, ask: usize) -> String {
        match ask {
            1 => format!("{model} is writing the draft"),
            2 => format!("{model} is correcting its draft"),
            _ => format!("{model} is correcting its draft for the last time"),
        }
    }
    /// Under it.
    pub const DRAFT_WAIT: &str = "This can take several minutes on your own computer.";
    /// Ends it.
    pub const DRAFT_STOP: &str = "Stop";
    /// It was stopped.
    pub const DRAFT_STOPPED: &str = "Stopped. Nothing was kept.";
    /// The model ran out of room.
    pub const DRAFT_CUT: &str = "The model ran out of room before it finished. Load it with a \
        longer context in Unsloth Studio, or send a shorter script.";
    /// Over every draft's outcome, and beside a saved one's platform.
    pub const DRAFT: &str = "Draft by an AI";
    /// A saved draft's platform.
    #[must_use]
    pub fn drafted_from(platform: &str) -> String {
        format!("{platform}, draft by an AI")
    }
    /// No draft that can be used.
    pub const DRAFT_NONE: &str = "The AI did not write a strategy that can be used";
    /// Under it.
    pub const DRAFT_NONE_DETAIL: &str = "Try a larger model, or describe the strategy in your own \
        words.";
    /// It says everything was converted.
    pub const DRAFT_SAME: &str = "The AI says it converted every line that affects orders";
    /// Under it: never a clean pass.
    pub const DRAFT_UNPROVEN: &str = "Nothing shows yet that it trades like the original. Compare \
        their trades before you rely on it.";
    /// It says some lines differ.
    #[must_use]
    pub fn draft_changed(n: usize) -> String {
        if n == 1 {
            "The AI says 1 line works differently here".to_owned()
        } else {
            format!("The AI says {} lines work differently here", count(n))
        }
    }

    // The lines, by what became of them.
    /// They block starting.
    pub const MARK_BLOCKED: &str = "Not converted";
    /// They differ.
    pub const MARK_CHANGED: &str = "Works differently";
    /// They have no effect on orders.
    pub const MARK_LEFT_OUT: &str = "Left out, no effect on orders";
    /// They do the same.
    pub const MARK_SAME: &str = "Converted";
    /// So many lines.
    #[must_use]
    pub fn lines(n: usize) -> String {
        if n == 1 {
            "1 line".to_owned()
        } else {
            format!("{} lines", count(n))
        }
    }
    /// One line, or some next to each other.
    #[must_use]
    pub fn at_lines(first: usize, last: usize) -> String {
        if first == last {
            format!("Line {first}")
        } else {
            format!("Lines {first} to {last}")
        }
    }
    /// More of them than are listed.
    #[must_use]
    pub fn more(n: usize) -> String {
        format!("{} more, marked in the script", count(n))
    }

    // Saving it.
    /// Its name's box.
    pub const NAME: &str = "Name";
    /// Saves it.
    pub const SAVE: &str = "Save strategy";
    /// While it is saved.
    pub const SAVING: &str = "Saving";
    /// Beside the button.
    pub const SAVE_DETAIL: &str = "Saving does not start it.";
    /// Not saved, with why under it.
    pub const NOT_SAVED: &str = "Not saved";
    /// The answer never came.
    pub const SAVE_UNKNOWN: &str = "The engine did not answer, so it may or may not be saved. \
        Look under Saved before you save it again.";
    /// It was saved.
    #[must_use]
    pub fn saved(name: &str) -> String {
        format!("{name} is saved. It is not running.")
    }

    // The saved ones.
    /// None yet.
    pub const NO_SAVED: &str = "No saved strategies yet";
    /// Under it.
    pub const NO_SAVED_DETAIL: &str = "Make one here from blocks or code, or import one from \
        another platform.";
    /// Starts one.
    pub const NEW: &str = "New strategy";
    /// Opens one in the editor.
    pub const EDIT: &str = "Edit";
    /// While it is opened.
    pub const OPENING: &str = "Opening the strategy";
    /// It could not be opened.
    pub const NOT_OPENED: &str = "The strategy could not be opened. Try again.";
    /// Under the list.
    pub const SAVED_DETAIL: &str = "Start runs one on your Practice account. A saved strategy \
        can't trade real money.";
    /// While they are read.
    pub const READING: &str = "Reading your strategies";
    /// They could not be read.
    pub const UNREAD: &str = "Your strategies could not be read";
    /// Reads again.
    pub const TRY_AGAIN: &str = "Try again";
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Sign in to the engine to save and see your strategies";
    /// Under it.
    pub const NEEDS_ENGINE_DETAIL: &str = "You can import and read a script without it.";
    /// The way to it.
    pub const OPEN_SYSTEM: &str = "Open System";
    /// An engine without the routes.
    pub const NOT_KEPT: &str = "This engine does not keep strategies";
    /// Under it.
    pub const NOT_KEPT_DETAIL: &str = "It is an older one, or it runs on Windows, where this is \
        still to come. You can import and read a script.";
    /// A column: its name.
    pub const COL_NAME: &str = "Strategy";
    /// A column: where it came from.
    pub const COL_FROM: &str = "Imported from";
    /// A column: how many times it was saved.
    pub const COL_VERSION: &str = "Version";
    /// A column: when it was last saved.
    pub const COL_SAVED: &str = "Last saved";
    /// Made in FlintTrade.
    pub const MADE_HERE: &str = "Made here";
    /// Takes one off the list.
    pub const REMOVE: &str = "Remove";
    /// It was taken off.
    #[must_use]
    pub fn removed(name: &str) -> String {
        format!("{name} was removed")
    }
    /// Brings it back.
    pub const UNDO: &str = "Undo";
    /// It could not be changed.
    pub const NOT_CHANGED: &str = "The engine did not confirm that. Your list is read again.";

    /// A reason with a capital first, unless it starts with a name from the
    /// script.
    #[must_use]
    pub fn sentence(reason: &str) -> String {
        let first = reason.split_whitespace().next().unwrap_or_default();
        let mut letters = reason.chars();
        match letters.next() {
            Some(letter) if !first.contains(['.', '_', '(', '`']) => {
                letter.to_uppercase().chain(letters).collect()
            }
            _ => reason.to_owned(),
        }
    }
}

/// The Live orders window: orders with no clear answer, and stops and
/// targets that are not at the exchange.
pub mod live_orders {
    use crate::live_orders::{BracketState, ExitKind};

    /// The window's title, and its name in the menus.
    pub const TITLE: &str = "Live orders to check";
    /// Nothing needs the person.
    pub const NONE: &str = "Nothing to check";
    /// What would show here.
    pub const NONE_DETAIL: &str = "Every Live order got a clear answer, and every filled order has \
        the stop or target you attached.";
    /// The desk is not in Live.
    pub const NOT_LIVE: &str = "This is for Live orders";
    /// Why it is empty.
    pub const NOT_LIVE_DETAIL: &str =
        "Practice orders always get a clear answer. There is nothing to check here.";
    /// No account is signed in.
    pub const NO_ACCOUNT: &str = "No broker account is signed in";
    /// What to do.
    pub const NO_ACCOUNT_DETAIL: &str = "Sign in to your broker in Settings, Brokers.";
    /// The first read is on its way.
    pub const READING: &str = "Reading your Live orders.";
    /// One account could not be read.
    pub const NOT_READ: &str = "FlintTrade could not read this account's orders. Look at your \
        broker's own app until it can.";
    /// Reads everything again.
    pub const LOOK_AGAIN: &str = "Look again";

    /// The orders with no clear answer.
    pub const UNCLEAR: &str = "Orders with no clear answer";
    /// What that means.
    pub const UNCLEAR_DETAIL: &str = "The broker did not say what became of these. New orders on \
        the account wait until you do. Waiting orders can still be cancelled.";
    /// Asks which order it was.
    pub const WHICH: &str = "Which of these orders at the broker is it?";
    /// The broker lists none like it.
    pub const NO_LIKE_IT: &str = "The broker lists no order like it.";
    /// The change was to an order the broker still lists.
    pub const STANDS: &str = "This is how that order stands at the broker now.";
    /// Picks one order.
    pub const THIS_ONE: &str = "This one";
    /// It was none of them.
    pub const NONE_OF_THESE: &str = "None of these";
    /// There was nothing to pick from.
    pub const NOT_PLACED: &str = "It did not reach the broker";
    /// Agrees with how the order stands.
    pub const SEEN: &str = "I have seen it";
    /// It is too soon.
    pub const TOO_SOON: &str = "It may still be on its way. You can say what became of it half a \
        minute after it was sent.";
    /// The broker no longer lists that day's orders.
    pub const EARLIER_DAY: &str = "It was sent on an earlier day. The broker lists only today's \
        orders, so check your positions too.";
    /// What a wrong answer does.
    pub const ASK_SURE: &str = "FlintTrade takes your word for it and lets new orders go on this \
        account again. If you are not sure, check your broker's own app first.";
    /// Says so.
    pub const SETTLE: &str = "Yes, that is right";
    /// Goes back.
    pub const BACK: &str = "Back";
    /// The answer was lost.
    pub const SETTLE_LOST: &str = "FlintTrade did not hear back. The list below shows how it \
        stands now.";
    /// The broker's number column.
    pub const NUMBER: &str = "Order number";
    /// The order column.
    pub const ORDER: &str = "Order";
    /// The filled column.
    pub const FILLED: &str = "Filled";
    /// The status column.
    pub const STATUS: &str = "At the broker";

    /// The stops and targets.
    pub const EXITS: &str = "Stops and targets";
    /// What they are.
    pub const EXITS_DETAIL: &str = "FlintTrade sends a stop or target as its order fills. It can \
        do so only while FlintTrade is running.";
    /// The stop or target column.
    pub const EXIT: &str = "Stop or target";
    /// The state column.
    pub const STATE: &str = "Now";
    /// What to do about one.
    pub const UNPROTECTED_DETAIL: &str = "An order filled, but its stop or target did not reach the \
        exchange. FlintTrade keeps trying. Until it goes, nothing closes these units for you: \
        watch the price, or close them at your broker.";

    /// An order that is to be settled, in words: `Buy 75 NIFTY…CE at 100.00`.
    #[must_use]
    pub fn order(buy: bool, quantity: &str, symbol: &str, price: Option<&str>) -> String {
        let side = if buy { "Buy" } else { "Sell" };
        let price = price.map(|p| format!(" at {p}")).unwrap_or_default();
        format!("{side} {quantity} {symbol}{price}")
    }

    /// A cancel or a change of an order already at the broker.
    #[must_use]
    pub fn change(cancel: bool, number: &str) -> String {
        let act = if cancel { "Cancel" } else { "Change" };
        format!("{act} order {number}")
    }

    /// When it was sent, and on which account.
    #[must_use]
    pub fn sent(at: &str, account: &str) -> String {
        format!("Sent {at} from {account}")
    }

    /// What the person is about to say.
    #[must_use]
    pub fn sure(order: &str, found: Option<&str>) -> String {
        found.map_or_else(
            || format!("{order}: it is not at the broker."),
            |number| format!("{order}: it is order {number} at the broker."),
        )
    }

    /// A stop or target, in words.
    #[must_use]
    pub fn exit(kind: ExitKind, price: &str) -> String {
        match kind {
            ExitKind::StopLoss => format!("Stop at {price}"),
            ExitKind::Target => format!("Target at {price}"),
        }
    }

    /// How a stop or target stands; `open` is the units without one.
    #[must_use]
    pub fn state(state: BracketState, open: &str) -> String {
        match state {
            BracketState::Waiting => "Waiting for the order to fill".to_owned(),
            BracketState::Protected => "At the exchange".to_owned(),
            BracketState::Unprotected => format!("{open} units with no stop or target"),
            BracketState::Unclear => "No clear answer from the broker".to_owned(),
        }
    }

    /// Why the exit did not go, for a code the desk knows.
    #[must_use]
    pub fn trouble(code: &str) -> &'static str {
        match code {
            "exit_rejected" => "The exchange refused it.",
            "broker_not_connected" => "The account is not signed in. Sign in again in Brokers.",
            _ => "The broker did not take it.",
        }
    }

    /// The top bar's warning about units with no stop.
    #[must_use]
    pub fn alert_open(units: &str) -> String {
        format!("No stop: {units} units")
    }

    /// The top bar's warning about an account the daily loss limit closed.
    pub const ALERT_LOSS: &str = "Loss limit reached";
    /// And while it is still closing it.
    pub const ALERT_LOSS_CLOSING: &str = "Loss limit: still closing";

    /// What the daily loss limit did to `account`.
    #[must_use]
    pub fn loss_close(account: &str, done: bool) -> String {
        if done {
            format!(
                "{account} reached the day's loss limit and FlintTrade closed it. New orders on \
                 it start again tomorrow."
            )
        } else {
            format!(
                "{account} reached the day's loss limit. FlintTrade is closing it and keeps \
                 trying until it is done. Look at Positions, or at your broker's own app."
            )
        }
    }

    /// The top bar's warning about orders with no clear answer.
    #[must_use]
    pub fn alert_unclear(count: usize) -> String {
        if count == 1 {
            "1 order unclear".to_owned()
        } else {
            format!("{count} orders unclear")
        }
    }
}

/// The broker's own daily loss exit, in the Stops at your broker window.
pub mod loss_exit {
    /// The heading over it.
    pub const TITLE: &str = "Your broker's own daily loss exit";
    /// What it is for.
    pub const DETAIL: &str = "It closes your positions at a loss today even when this computer has \
        stopped. FlintTrade sets it a quarter beyond your daily loss limit, so that the two never \
        close the same position twice.";
    /// Off, and none at the broker.
    pub const OFF: &str =
        "Off. FlintTrade's own daily loss limit works only while FlintTrade runs.";
    /// Asked for, with nothing set yet and no reason known.
    pub const SOON: &str = "Asked for. FlintTrade sets it while a market is open, within 30 seconds \
        of a Live order sent from here.";
    /// The broker did not say.
    pub const NOT_READ: &str = "Your broker did not say whether it has one. Look in its own app.";
    /// Turns it on.
    pub const TURN_ON: &str = "Turn it on";
    /// Ends it.
    pub const TURN_OFF: &str = "Turn it off";
    /// The second press that turns it on.
    pub const YES_ON: &str = "Yes, turn it on";
    /// The second press that ends it.
    pub const YES_OFF: &str = "Yes, turn it off";
    /// Told once it was turned on.
    pub const TURNED_ON: &str = "FlintTrade sets your broker's daily loss exit each trading day from \
        now on. Look below for whether it is on.";
    /// Told once it was turned off.
    pub const TURNED_OFF: &str =
        "Your broker's daily loss exit is off, and FlintTrade no longer sets it.";
    /// The answer was lost.
    pub const LOST: &str = "FlintTrade did not hear back, so your broker's daily loss exit may have \
        changed or not. Look below for how it stands.";
    /// Not read, and no reason given.
    pub const FAILED: &str = "Whether your broker has a daily loss exit could not be read.";

    /// Asked before it is turned on at `account`.
    #[must_use]
    pub fn sure_on(account: &str) -> String {
        format!(
            "Let {account} close every position by itself when today's loss is a quarter beyond \
                your daily loss limit? FlintTrade asks it again each trading day until you turn \
                this off."
        )
    }

    /// Asked before it is turned off at `account`.
    #[must_use]
    pub fn sure_off(account: &str) -> String {
        format!(
            "Turn off the daily loss exit at {account}? Then no daily loss limit works while this \
                computer is stopped. Stops you left at the broker stay."
        )
    }

    /// Set by FlintTrade at a loss of `loss`, as rupees.
    #[must_use]
    pub fn on(loss: &str) -> String {
        format!("On today, at a loss of {loss}.")
    }

    /// One the person set in the broker's app.
    #[must_use]
    pub fn elsewhere(loss: Option<&str>, profit: Option<&str>) -> String {
        let at = match (loss, profit) {
            (Some(loss), Some(profit)) => {
                format!(", at a loss of {loss} or a profit of {profit}")
            }
            (Some(loss), None) => format!(", at a loss of {loss}"),
            (None, Some(profit)) => format!(", at a profit of {profit}"),
            (None, None) => String::new(),
        };
        format!("Set in your broker's own app{at}. FlintTrade leaves it as it is.")
    }

    /// Why the one asked for is not on, from the engine's code.
    #[must_use]
    pub fn waiting(code: &str) -> &'static str {
        match code {
            "limit_off" => "Not on: your daily loss limit is off. Set one in Settings, Risk.",
            "limit_unknown" => {
                "Not on: your daily loss limit is a share of money the broker has not given yet."
            }
            "loss_beyond" => "Not on: today's loss is past it already, so it could close at once.",
            "set_elsewhere" => {
                "Not on: your broker's app has one already, and FlintTrade leaves that as it is."
            }
            "not_read" => "Not known to be on: your broker did not say what it has.",
            "not_confirmed" => "Not known to be on: your broker did not confirm it.",
            "not_saved" => "Not on: FlintTrade could not save it. It tries again.",
            _ => "Not known to be on.",
        }
    }
}

/// Prices the user waits for.
pub mod price_alerts {
    /// The title of the notice when one is reached.
    pub const REACHED: &str = "Price alert";
    /// The box for the price, and the heading on a contract's own page.
    pub const NEW: &str = "Alert me at";
    /// The box on a contract's own page, under that heading.
    pub const PRICE: &str = "Price";
    /// The button that sets it.
    pub const SET: &str = "Set alert";
    /// The button while it is on its way.
    pub const SETTING: &str = "Setting";
    /// What was typed is no price.
    pub const NOT_A_PRICE: &str = "Type a price above 0";
    /// The price typed is the price now.
    pub const THERE: &str = "That is the price now. Type a higher or a lower one.";
    /// The price now is not known.
    pub const NO_PRICE: &str = "No price has come yet, so FlintTrade can't tell whether it must \
        rise or fall. Try again when one shows.";
    /// Those that wait.
    pub const WAITING: &str = "Waiting";
    /// Those that were reached.
    pub const REACHED_LIST: &str = "Reached";
    /// The column with what is waited for.
    pub const WHAT: &str = "Instrument";
    /// The column with the price.
    pub const AT: &str = "Price";
    /// Takes one off the list.
    pub const REMOVE: &str = "Remove";
    /// While it goes.
    pub const REMOVING: &str = "Removing";
    /// Its price can't be had.
    pub const NOT_WATCHED: &str = "no price now";
    /// Nothing was set yet.
    pub const NONE: &str = "No alerts yet";
    /// What to do about it.
    pub const NONE_DETAIL: &str = "Type a price above, and FlintTrade tells you when it comes.";
    /// How they work.
    pub const HOW: &str = "Each alert tells you once and places no order. Alerts work \
        while FlintTrade runs, in the tray too, and stop when you quit it. Set crypto alerts on a contract in the \
        Crypto widget.";
    /// How they work, on a crypto contract's page.
    pub const HOW_CRYPTO: &str = "It tells you once, day or night, and places no order. It follows \
        the exchange's mark price while FlintTrade runs, in the tray too, and stops when you quit it.";
    /// The desk is not signed in to the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in";
    /// What to do about it.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to FlintTrade to see and set price alerts.";
    /// They could not be read.
    pub const LATER: &str = "The alerts could not be read";
    /// What to do about it.
    pub const LATER_DETAIL: &str = "FlintTrade tries again every few seconds.";
    /// An engine from before them.
    pub const NEVER: &str = "This version has no price alerts";
    /// What to do about it.
    pub const NEVER_DETAIL: &str = "Update FlintTrade on the computer it runs on.";
    /// A change was not answered.
    pub const NOT_SAVED: &str = "FlintTrade did not answer. Look at the list before you try again.";

    /// Which way the price must go.
    #[must_use]
    pub const fn way(rises: bool) -> &'static str {
        if rises { "Rises to" } else { "Falls to" }
    }

    /// What the button would set.
    #[must_use]
    pub fn will(symbol: &str, rises: bool, price: &str) -> String {
        let way = if rises { "rises" } else { "falls" };
        format!("Tells you when {symbol} {way} to {price}.")
    }

    /// What happened, for a list: `Rose, 31 Dec, 03:10`.
    #[must_use]
    pub fn went(rises: bool, at: &str) -> String {
        format!("{}, {at}", if rises { "Rose" } else { "Fell" })
    }

    /// The notice when one is reached.
    #[must_use]
    pub fn said(symbol: &str, rises: bool, price: &str, at: &str, asked: &str) -> String {
        let went = if rises { "rose" } else { "fell" };
        format!("{symbol} {went} to {price} on {at}. Your alert was for {asked}.")
    }
}

/// The stops and targets a broker keeps for days.
pub mod kept_stops {
    /// The window's title, and its name in the menus.
    pub const TITLE: &str = "Stops at your broker";
    /// What the window is for.
    pub const DETAIL: &str = "A stop or target left with your broker waits there for days and works \
        while FlintTrade is closed.";
    /// What FlintTrade does not do while it is closed.
    pub const ALONE: &str = "While FlintTrade is closed, nobody makes these stops smaller or \
        cancels them. If you close a position in your broker's own app then, cancel its stop there too, or it can \
        open a new position when its price comes.";
    /// The desk is not in Live.
    pub const NOT_LIVE: &str = "This is for Live positions";
    /// Why it is empty.
    pub const NOT_LIVE_DETAIL: &str = "Practice has no broker to keep a stop. A stop on a Practice \
        order lasts for the day.";
    /// The first read is on its way.
    pub const READING: &str = "Reading your positions and their stops.";
    /// They could not be read.
    pub const NOT_READ: &str = "FlintTrade could not read which positions have a stop. Look at your \
        broker's own app until it can.";
    /// Nothing is open on an account.
    pub const NONE_OPEN: &str = "No positions are open.";
    /// The broker keeps nothing through its API.
    #[must_use]
    pub fn cannot(account: &str) -> String {
        format!(
            "FlintTrade can't leave a stop or target at {account} for days yet. A stop on an order \
             lasts for the day."
        )
    }

    /// The position column.
    pub const POSITION: &str = "Position";
    /// The units column.
    pub const UNITS: &str = "Units";
    /// The stop column.
    pub const STOP: &str = "Stop";
    /// Covered by the broker.
    pub const AT_BROKER: &str = "At your broker";
    /// Covered until the market closes.
    pub const TODAY: &str = "Until today's close";
    /// Not covered.
    pub const WITHOUT: &str = "None";
    /// Not covered, after the units it is so for.
    pub const NO_STOP: &str = "with no stop";
    /// Opens the form for a position.
    pub const ADD: &str = "Add a stop";
    /// Something else waits at the broker for it.
    pub const ELSEWHERE: &str = "Something placed outside FlintTrade waits too";

    /// Units under one kind of stop, of several.
    #[must_use]
    pub fn some(units: &str, kind: &str) -> String {
        let mut letters = kind.chars();
        let first = letters.next().map(|c| c.to_ascii_lowercase());
        let kind: String = first.into_iter().chain(letters).collect();
        format!("{units} {kind}")
    }

    /// What the broker keeps.
    pub const KEPT: &str = "Waiting at your broker";
    /// The order column.
    pub const ORDER: &str = "Order";
    /// The price column.
    pub const PRICES: &str = "When the price reaches";
    /// The last day column.
    pub const UNTIL: &str = "Until";
    /// One FlintTrade placed.
    pub const OURS: &str = "Placed in FlintTrade";
    /// One it did not.
    pub const THEIRS: &str = "Placed outside FlintTrade, which leaves it as it is";
    /// A stop at a price.
    #[must_use]
    pub fn stop(price: &str) -> String {
        format!("Stop {price}")
    }
    /// A target at a price.
    #[must_use]
    pub fn target(price: &str) -> String {
        format!("Target {price}")
    }
    /// It could not be placed again yet.
    pub const NOT_PLACED: &str = "Not at your broker now. FlintTrade is placing it again.";
    /// Nobody knows.
    pub const UNCLEAR: &str = "Your broker gave no clear answer. FlintTrade is looking for it.";
    /// Cancels one.
    pub const CANCEL: &str = "Cancel";
    /// Asks again before one is cancelled.
    #[must_use]
    pub fn cancel_sure(order: &str) -> String {
        format!("Cancel this one: {order}? The position then has no stop or target from it.")
    }
    /// Cancels it.
    pub const CANCEL_YES: &str = "Yes, cancel it";
    /// Goes back.
    pub const BACK: &str = "Back";

    /// The form's heading.
    #[must_use]
    pub fn for_position(symbol: &str, account: &str) -> String {
        format!("Leave a stop for {symbol} at {account}")
    }
    /// The stop's box.
    pub const STOP_PRICE: &str = "Stop price";
    /// The target's box.
    pub const TARGET_PRICE: &str = "Target price";
    /// The units' box.
    pub const QUANTITY: &str = "Units to close";
    /// Under the units' box.
    #[must_use]
    pub fn of_open(units: &str) -> String {
        format!("{units} open")
    }
    /// A broker that keeps one at a time.
    pub const ONE_ONLY: &str = "This broker keeps a stop or a target for a position, not both.";
    /// A stop whose limit is its trigger.
    pub const NO_ROOM: &str = "At this broker the order goes at the stop price itself, so in a fast \
        market it may not fill.";
    /// Goes to the question.
    pub const REVIEW: &str = "Check it";
    /// Sends it.
    pub const LEAVE: &str = "Leave it with the broker";
    /// It is on its way.
    pub const SENDING: &str = "Sending it to your broker.";
    /// What the order would do, asked before it goes.
    #[must_use]
    pub fn leave_sure(
        sell: bool,
        units: &str,
        symbol: &str,
        stop: Option<&str>,
        target: Option<&str>,
    ) -> String {
        let act = if sell { "Sell" } else { "Buy" };
        let (stops, takes) = if sell {
            ("falls", "rises")
        } else {
            ("rises", "falls")
        };
        let when: Vec<String> = stop
            .map(|price| format!("{stops} to {price}"))
            .into_iter()
            .chain(target.map(|price| format!("{takes} to {price}")))
            .collect();
        format!(
            "{act} {units} {symbol} when the price {}.",
            when.join(" or ")
        )
    }

    /// No price was given.
    pub const NEED_PRICE: &str = "Give a stop price, a target price or both.";
    /// It is not a price.
    pub const NOT_A_PRICE: &str = "Give a price above zero.";
    /// The stop and the target are the wrong way round.
    #[must_use]
    pub const fn wrong_way(sell: bool) -> &'static str {
        if sell {
            "The stop has to be below the target."
        } else {
            "The stop has to be above the target."
        }
    }
    /// The units are not some of what is open.
    #[must_use]
    pub fn bad_units(open: &str) -> String {
        format!("Give a whole number from 1 to {open}.")
    }

    /// The broker took it.
    #[must_use]
    pub fn left(units: &str, symbol: &str) -> String {
        format!("Your broker keeps it for {units} {symbol}.")
    }
    /// The stop's worst price.
    #[must_use]
    pub fn limit(sell: bool, trigger: &str, limit: &str) -> String {
        let worst = if sell { "less" } else { "more" };
        format!("Once the price reaches {trigger}, it trades at no {worst} than {limit}.")
    }
    /// The answer was lost.
    pub const LOST: &str = "FlintTrade did not hear back, so it may be at your broker or not. Don't \
        send it again before you have looked at the list below.";
    /// Nothing was sent.
    pub const NOT_SENT: &str = "Not sent. The engine did not answer.";
    /// It is cancelled.
    pub const CANCELLED: &str = "Cancelled at your broker.";
    /// The answer to a cancel was lost.
    pub const CANCEL_LOST: &str = "FlintTrade did not hear back, so it may be cancelled or not. The \
        list below shows how it stands.";
    /// It was asked for.
    pub const CANCEL_ASKED: &str = "Your broker was asked to cancel it. The list below shows when it \
        has.";

    /// Over the open positions in the quit question.
    pub const QUIT: &str =
        "These positions have no stop at your broker while FlintTrade is closed:";
    /// The stops could not be read before the desk quits.
    pub const QUIT_NOT_READ: &str = "FlintTrade could not read which of your Live positions have a \
        stop at your broker. Look at your broker's own app before you quit.";
    /// More positions than the quit question names.
    #[must_use]
    pub fn quit_more(count: usize) -> String {
        format!("And {count} more.")
    }
    /// One of them.
    #[must_use]
    pub fn quit_open(symbol: &str, account: &str, units: &str) -> String {
        format!("{symbol} at {account}: {units} units with no stop")
    }
    /// One whose stop ends today.
    #[must_use]
    pub fn quit_today(symbol: &str, account: &str, units: &str) -> String {
        format!("{symbol} at {account}: the stop on {units} units ends with today's market")
    }
}

/// Settings, Backup, Updates and Problem reports.
pub mod upkeep {
    use crate::en_in;
    use crate::upkeep::{
        AddressState, BackupReason, Erased, ReportChoice, RestoredAccounts, UpdateOutcome,
    };
    use flinttrade_core::Decimal;

    fn count(n: u64) -> String {
        en_in::number(Decimal::from(n), 0)
    }

    /// A file's size.
    #[must_use]
    pub fn size(bytes: u64) -> String {
        const MB: u64 = 1_000_000;
        if bytes < MB {
            return "Under 1 MB".to_owned();
        }
        let mb = Decimal::from(bytes) / Decimal::from(MB);
        format!("{} MB", en_in::number(mb, 1))
    }

    // The internet address registered with each broker.
    /// Its heading, under Brokers.
    pub const ADDRESS: &str = "Registered internet address";
    /// Why it matters, and that it stops nothing.
    pub const ADDRESS_DETAIL: &str = "Brokers take orders only from the address you registered on \
        their API page. Type it here to see a difference before you trade. This only tells you; it \
        never holds an order back.";
    /// Asks for the address now.
    pub const ADDRESS_LOOK: &str = "Check this computer";
    /// Who is asked.
    pub const ADDRESS_ASKS: &str = "Asks api.ipify.org, only when you press this.";
    /// Asking.
    pub const ADDRESS_LOOKING: &str = "Looking up this computer's address.";
    /// The broker column.
    pub const BROKER: &str = "Broker";
    /// The address column.
    pub const ADDRESS_REGISTERED: &str = "Registered";
    /// The result column.
    pub const ADDRESS_RESULT: &str = "This computer";
    /// Opens the boxes of one broker.
    pub const ADDRESS_CHANGE: &str = "Change";
    /// The first box.
    pub const ADDRESS_FIRST: &str = "Address";
    /// The second box.
    pub const ADDRESS_SPARE: &str = "Spare address, if you registered one";
    /// How to take them away.
    pub const ADDRESS_EMPTY: &str = "Leave both empty to remove them.";
    /// Saves them.
    pub const ADDRESS_SAVE: &str = "Save";
    /// A different one was found.
    pub const ADDRESS_WARNING: &str = "At least one broker expects another address, and would \
        refuse orders from this computer. A VPN or a new connection changes it.";

    /// This computer's address now.
    #[must_use]
    pub fn address_now(address: &str) -> String {
        format!("This computer's address is {address}")
    }

    /// The addresses registered with one broker, or none.
    #[must_use]
    pub fn addresses(registered: &[String]) -> String {
        if registered.is_empty() {
            "Not typed in".to_owned()
        } else {
            registered.join(", ")
        }
    }

    /// How a broker's addresses compare with this computer's.
    #[must_use]
    pub const fn address_state(state: AddressState) -> &'static str {
        match state {
            AddressState::Same => "Same",
            AddressState::Different => "Different",
            AddressState::NotChecked => "Not checked",
            AddressState::NotTold => "\u{2013}",
        }
    }

    /// The section for backups.
    pub const BACKUP: &str = "Backup";
    /// The section for new versions.
    pub const UPDATES: &str = "Updates";
    /// The section for problem reports.
    pub const REPORTS: &str = "Problem reports";
    /// The section that deletes it all, and its button.
    pub const ERASE: &str = "Delete everything";

    // Shared.
    /// The heading when the engine is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to the engine first";
    /// Under it.
    pub const NEEDS_ENGINE_DETAIL: &str = "The engine on this computer keeps this. Press Sign in \
        at the top of the desk.";
    /// While reading.
    pub const READING: &str = "Reading";
    /// Reads again.
    pub const REFRESH: &str = "Refresh";
    /// The engine has no such part.
    pub const NOT_THERE: &str = "This engine does not have this yet. It comes with a newer \
        FlintTrade.";
    /// The answer was lost or could not be read.
    pub const UNKNOWN: &str = "The engine's answer could not be read, so this may or may not \
        have worked. Refresh to see.";
    /// Leaves a question unanswered.
    pub const CANCEL: &str = "Cancel";
    /// No file or folder chooser could be opened.
    pub const NO_PICKER: &str = "No window for choosing a file could be opened here.";
    /// Closes FlintTrade, after its usual question.
    pub const QUIT: &str = "Quit FlintTrade";

    // Backup: setting it up.
    /// What a backup is.
    pub const BACKUP_DETAIL: &str = "One encrypted file with your journal, layouts, \
        strategies, Practice account, settings and orders. It also moves FlintTrade to a new \
        computer. Broker keys, your password and your PIN are never in it.";
    /// The heading before a passphrase was chosen.
    pub const CHOOSE: &str = "Choose a passphrase";
    /// The heading when changing the choices.
    pub const CHANGE: &str = "Change backup settings";
    /// Opens that.
    pub const CHANGE_THEM: &str = "Change";
    /// What happens to a lost passphrase.
    pub const LOST: &str = "Keep the passphrase safe. Nobody can open a backup without it, and \
        a lost passphrase can't be recovered.";
    /// What changing it does not do.
    pub const OLD_KEEP_THEIRS: &str = "Backups made before still open with the passphrase they \
        were made with.";
    /// The box.
    pub const PASSPHRASE: &str = "Passphrase, at least 12 characters";
    /// The box that repeats it.
    pub const PASSPHRASE_AGAIN: &str = "The same passphrase again";
    /// The two differ.
    pub const DIFFERENT: &str = "The two passphrases are different.";
    /// It is too short.
    pub const TOO_SHORT: &str = "Use at least 12 characters.";
    /// Where they go.
    pub const FOLDER: &str = "Folder";
    /// The folder nobody chose.
    pub const OWN_FOLDER: &str = "In FlintTrade's own folder";
    /// What that folder does not help with.
    pub const OWN_FOLDER_DETAIL: &str = "These don't help if this disk fails. A folder on \
        another drive, or one your cloud drive copies, does.";
    /// Chooses another.
    pub const PICK_FOLDER: &str = "Choose a folder";
    /// Goes back to the own folder.
    pub const USE_OWN_FOLDER: &str = "Use FlintTrade's own folder";
    /// How many daily backups are kept.
    pub const KEEP: &str = "Daily backups to keep";
    /// Under it.
    pub const KEEP_DETAIL: &str = "Backups you make yourself are never deleted.";
    /// It is no such number.
    pub const KEEP_BAD: &str = "Type a whole number from 1 to 999.";
    /// Whether prices go in.
    pub const PRICES: &str = "Downloaded prices";
    /// They do.
    pub const PRICES_IN: &str = "Put them in";
    /// They do not.
    pub const PRICES_OUT: &str = "Leave them out";
    /// Under it.
    pub const PRICES_DETAIL: &str = "They make backups much larger, and can be downloaded \
        again.";
    /// Turns backups on.
    pub const TURN_ON: &str = "Turn on daily backups";
    /// Saves changed choices.
    pub const SAVE: &str = "Save";
    /// Said after either.
    pub const SAVED: &str = "Saved. FlintTrade makes a backup each day.";

    // Backup: once it is on.
    /// Makes one.
    pub const MAKE: &str = "Back up now";
    /// While it does.
    pub const MAKING: &str = "Making the backup. This can take a few minutes.";
    /// Said after it.
    pub const MADE: &str = "The backup is made.";
    /// Where, how many and what.
    #[must_use]
    pub fn choices(folder: Option<&str>, keep: u16, prices: bool) -> String {
        format!(
            "{}. Keeps {} daily. {}",
            folder.unwrap_or(OWN_FOLDER),
            count(keep.into()),
            if prices {
                "Downloaded prices go in."
            } else {
                "Downloaded prices are left out."
            }
        )
    }
    /// The last one failed.
    #[must_use]
    pub fn last_failed(at: &str, why: &str) -> String {
        format!("The backup of {at} was not made: {why}")
    }
    /// Files the last one lacks.
    #[must_use]
    pub fn missing(n: usize) -> String {
        if n == 1 {
            "The last backup is without one file it should hold.".to_owned()
        } else {
            format!("The last backup is without {n} files it should hold.")
        }
    }
    /// Over the list.
    pub const BACKUPS: &str = "Backups";
    /// The list is empty.
    pub const NONE_YET: &str = "None yet.";
    /// A column: when it was made.
    pub const WHEN: &str = "Made";
    /// A column: why.
    pub const WHY: &str = "Why";
    /// A column: its size.
    pub const SIZE: &str = "Size";
    /// Why a backup was made.
    #[must_use]
    pub const fn reason(reason: BackupReason) -> &'static str {
        match reason {
            BackupReason::Daily => "Daily",
            BackupReason::BeforeUpdate => "Before an update",
            BackupReason::Asked => "You asked",
            BackupReason::Other => "Another reason",
        }
    }
    /// Opens one from the list.
    pub const USE: &str = "Check or restore";
    /// Opens a file.
    pub const OPEN_FILE: &str = "Open a backup file";

    // Restoring.
    /// The heading.
    pub const RESTORE: &str = "Check or restore a backup";
    /// The box.
    pub const ITS_PASSPHRASE: &str = "The passphrase it was made with";
    /// Reads it through.
    pub const CHECK: &str = "Check it";
    /// Said after that.
    pub const CHECKED: &str = "This backup opens, and every file in it is whole.";
    /// Restores it.
    pub const RESTORE_IT: &str = "Restore at the next start";
    /// What restoring does.
    pub const RESTORE_DETAIL: &str = "Your files go back to how they were in the backup. The \
        ones it replaces are kept aside, never deleted. On this computer your broker accounts, \
        password, PIN, stop button and record of orders stay as they are now. On a new \
        computer you connect each broker again.";
    /// While either is done.
    pub const OPENING: &str = "Opening the backup. This can take a few minutes.";
    /// One waits.
    #[must_use]
    pub fn restore_waits(made: &str) -> String {
        format!("The backup of {made} goes in when FlintTrade next starts.")
    }
    /// Takes that back.
    pub const DONT_RESTORE: &str = "Don't restore it";
    /// Said after that.
    pub const NOT_RESTORED: &str = "Nothing will be restored.";
    /// The last one went well.
    #[must_use]
    pub fn restored(at: &str, files: u64, accounts: Option<RestoredAccounts>) -> String {
        let files = if files == 1 {
            "1 file".to_owned()
        } else {
            format!("{} files", count(files))
        };
        let accounts = match accounts {
            Some(RestoredAccounts::ToConnect) => " Connect each broker again under Brokers.",
            Some(RestoredAccounts::Kept) | None => "",
        };
        format!("A backup was restored on {at}: {files}.{accounts}")
    }
    /// Where the replaced files are.
    #[must_use]
    pub fn replaced(dir: &str) -> String {
        format!("The files it replaced are in {dir}")
    }
    /// It failed.
    #[must_use]
    pub fn restore_failed(at: &str, why: &str) -> String {
        format!("The restore of {at} changed nothing: {why}")
    }

    // Updates.
    /// The version that runs.
    #[must_use]
    pub fn version(version: &str) -> String {
        format!("FlintTrade {version}")
    }
    /// It cannot update itself.
    pub const FROM_SOURCE: &str = "This FlintTrade was built from source, so it can't update \
        itself. Pull the newer code and build it again.";
    /// Nothing newer is known.
    pub const NEWEST: &str = "No newer version was seen.";
    /// Looks.
    pub const LOOK: &str = "Look for a new version";
    /// While it does.
    pub const LOOKING: &str = "Asking GitHub";
    /// It looked. What it found, or that it found nothing, is said above.
    pub const LOOKED: &str = "Asked GitHub just now.";
    /// Something newer.
    #[must_use]
    pub fn found(version: &str) -> String {
        format!("Version {version} is out")
    }
    /// Opens its page.
    pub const WHAT_CHANGED: &str = "See what changed";
    /// Downloads it.
    #[must_use]
    pub fn download(bytes: u64) -> String {
        format!("Download ({})", size(bytes))
    }
    /// While it does.
    pub const DOWNLOADING: &str = "Downloading it and checking GitHub's proof of who built it. \
        This can take a few minutes.";
    /// It is there.
    #[must_use]
    pub fn ready(version: &str) -> String {
        format!("Version {version} is downloaded and checked")
    }
    /// What installing does.
    pub const INSTALL_DETAIL: &str = "FlintTrade backs your files up, closes, installs the new \
        version and opens it. If that does not start, this version comes back with your files.";
    /// Installs it.
    #[must_use]
    pub fn install(version: &str) -> String {
        format!("Install {version}")
    }
    /// Installs although now is not a good time.
    pub const INSTALL_ANYWAY: &str = "Install anyway";
    /// Goes back although now is not a good time.
    pub const GO_BACK_ANYWAY: &str = "Go back anyway";
    /// Over going back.
    pub const GO_BACK: &str = "Go back a version";
    /// Goes back.
    #[must_use]
    pub fn back_to(version: &str) -> String {
        format!("Go back to {version}")
    }
    /// Over returning to the newer version, after going back.
    pub const RETURN: &str = "Return to the newer version";
    /// Returns to it.
    #[must_use]
    pub fn return_to(version: &str) -> String {
        format!("Return to {version}")
    }
    /// Returns although now is not a good time.
    pub const RETURN_ANYWAY: &str = "Return anyway";
    /// What it does.
    pub const BACK_DETAIL: &str = "FlintTrade closes, puts that version in place and opens it.";
    /// It needs the older files.
    pub const BACK_OLDER_FILES: &str = "That version can't read today's files, so yours go back \
        to how they were at the update. What you added since is kept aside.";
    /// Whether it looks by itself.
    pub const BY_ITSELF: &str = "Look once a day";
    /// Under it.
    pub const BY_ITSELF_DETAIL: &str = "Looking only asks GitHub for the list of versions and, \
        every half hour, for warnings about the version you have. Nothing is ever downloaded or \
        installed until you say so.";
    /// The title over a warning about the version that runs.
    pub const SAFETY_NOTICE: &str = "A warning about this version";
    /// It waits for the desk to close.
    pub const WAITS_FOR_CLOSE: &str = "An update waits for FlintTrade to close.";
    /// How the last one ended.
    #[must_use]
    pub fn ended(outcome: UpdateOutcome, wanted: &str, from: &str) -> String {
        match outcome {
            UpdateOutcome::Done => format!("FlintTrade went from {from} to {wanted}."),
            UpdateOutcome::PutBack => {
                format!("Version {wanted} did not start, so {from} is back with your files.")
            }
            UpdateOutcome::Unchanged => {
                format!("Version {wanted} was not installed. Nothing was changed.")
            }
            UpdateOutcome::NeedsHelp => {
                format!("Neither {wanted} nor {from} could be started. Install one by hand.")
            }
        }
    }
    /// Over the tables.
    pub const RULES: &str = "Exchange rules and charges";
    /// Which set is in use.
    #[must_use]
    pub fn rules(in_use: u32, next: Option<u32>) -> String {
        next.map_or_else(
            || format!("Set {in_use} is in use."),
            |next| format!("Set {in_use} is in use. Set {next} is used from the next start."),
        )
    }
    /// A newer set needs a newer version.
    pub const RULES_NEED_UPDATE: &str = "A newer set is out, and needs a newer FlintTrade.";

    // Delete everything.
    /// What it does.
    pub const ERASE_DETAIL: &str = "Deletes all that FlintTrade keeps on this computer, then \
        closes: broker keys, your account, journal, Practice account, strategies, prices, \
        layouts and logs. It can't be undone.";
    /// What it does not touch at a broker.
    pub const ERASE_BROKERS: &str = "Nothing changes at your brokers. Open positions and orders \
        stay there, and FlintTrade no longer watches them or places their exits. Close them \
        first if you don't want that.";
    /// Backups in the workspace go too.
    pub const ERASE_BACKUPS: &str = "Your backups are in FlintTrade's own folder, so they are \
        deleted too. To keep them, copy them to another folder first.";
    /// Over the folders that go.
    pub const ERASE_GOES: &str = "What is deleted";
    /// Over the folders that stay.
    pub const ERASE_STAYS: &str = "What stays";
    /// Under it.
    pub const ERASE_STAYS_DETAIL: &str = "You chose these folders for backups, prices or \
        records. Delete them yourself if you want them gone.";
    /// The program itself.
    pub const ERASE_APP: &str = "FlintTrade itself stays installed. Remove it as you would any \
        other app.";
    /// The folder column.
    pub const ERASE_FOLDER: &str = "Folder";
    /// The column of what is in it.
    pub const ERASE_HOLDS: &str = "Holds";
    /// The PIN's box.
    pub const ERASE_PIN: &str = "Your account's PIN";
    /// Asked before it begins.
    pub const ERASE_SURE: &str = "All of the above is deleted for good as soon as FlintTrade \
        closes. Nobody can bring it back.";
    /// The last press.
    pub const ERASE_NOW: &str = "Delete it all and close";
    /// It waits for the desk to close.
    pub const ERASE_WAITS: &str = "Everything is deleted once FlintTrade closes.";
    /// What a folder holds.
    #[must_use]
    pub const fn erased(what: Erased) -> &'static str {
        match what {
            Erased::Workspace => "Keys, account and records",
            Erased::Desk => "Layouts and look",
            Erased::Logs => "Logs",
            Erased::Other => "Other files",
        }
    }

    // Problem reports.
    /// What a report is.
    pub const REPORT_DETAIL: &str = "A short report says what failed and nothing about you: no \
        names, accounts, keys, orders, amounts or symbols. You see all of it before it goes.";
    /// None can be sent yet.
    pub const CANT_SEND: &str = "Nothing is sent today. The page that will receive reports does \
        not exist yet, so they stay on this computer. You can open one as a GitHub issue \
        yourself.";
    /// Over the choice.
    pub const WHEN_SENT: &str = "When FlintTrade crashes";
    /// A choice.
    #[must_use]
    pub const fn choice(choice: ReportChoice) -> &'static str {
        match choice {
            ReportChoice::Ask => "Ask me each time",
            ReportChoice::Send => "Send without asking",
            ReportChoice::Never => "Never",
        }
    }
    /// What it means.
    #[must_use]
    pub const fn choice_detail(choice: ReportChoice) -> &'static str {
        match choice {
            ReportChoice::Ask => "A report waits here until you send or delete it.",
            ReportChoice::Send => {
                "Crash reports go by themselves. Anything you write still waits for you."
            }
            ReportChoice::Never => "No crash reports are written, and none waits.",
        }
    }
    /// What choosing Never does.
    pub const NEVER_DELETES: &str = "Never also deletes the reports that wait.";
    /// Starts one.
    pub const WRITE: &str = "Report a problem";
    /// Where it happened.
    pub const WHERE: &str = "Where it happened";
    /// The broker it concerns.
    pub const WHICH_BROKER: &str = "Broker, if it concerns one";
    /// The error code's box.
    pub const CODE: &str = "Error code, if one was shown";
    /// The note's box.
    pub const NOTE: &str = "What happened";
    /// Under it.
    pub const NOTE_DETAIL: &str = "Numbers, emails, links, file paths and keys are taken out. \
        A person's name can't be recognised, so don't write one.";
    /// Writes it.
    pub const SHOW_REPORT: &str = "Write the report";
    /// Said after that.
    pub const WRITTEN: &str = "The report is below. Read it before you share it.";
    /// Over those that wait.
    pub const WAITING: &str = "Waiting for you";
    /// None does.
    pub const NONE_WAITING: &str = "No reports are waiting.";
    /// Sends one.
    pub const SEND: &str = "Send";
    /// Said after that.
    pub const SENT_NOW: &str = "The report was sent.";
    /// Opens GitHub's form.
    pub const GITHUB: &str = "Open as a GitHub issue";
    /// What that means.
    pub const GITHUB_DETAIL: &str = "A GitHub issue is public and shows your GitHub name. Read \
        the report first: a person's name in your note can't be recognised.";
    /// Adds words to one.
    pub const ADD_NOTE: &str = "Add a note";
    /// Keeps them.
    pub const SAVE_NOTE: &str = "Save the note";
    /// Deletes one.
    pub const DELETE: &str = "Delete";
    /// Over those that went.
    pub const SENT: &str = "Sent";

    /// The parts of the app a report can name: its name in the request, and
    /// the word shown.
    pub const SCREENS: [(&str, &str); 20] = [
        ("agent", "AI agent"),
        ("automation", "Automation"),
        ("backtest", "Backtest"),
        ("backup", "Backup"),
        ("brokers", "Brokers"),
        ("chart", "Chart"),
        ("sign_in", "Sign-in"),
        ("journal", "Journal"),
        ("learn", "Learn"),
        ("news", "News"),
        ("options", "Options"),
        ("order", "Order"),
        ("orders", "Orders"),
        ("portfolio", "Portfolio"),
        ("remote", "Remote access"),
        ("safety", "Safety"),
        ("settings", "Settings"),
        ("updates", "Updates"),
        ("watchlist", "Watchlist"),
        ("other", "Somewhere else"),
    ];

    /// The brokers a report can name, in the same way.
    pub const BROKERS: [(&str, &str); 8] = [
        ("delta", "Delta Exchange"),
        ("dhan", "Dhan"),
        ("groww", "Groww"),
        ("indmoney", "INDmoney"),
        ("kotakneo", "Kotak Neo"),
        ("tradesmart", "TradeSmart"),
        ("upstox", "Upstox"),
        ("zerodha", "Zerodha"),
    ];
}

/// Words for a saved strategy at work on the Practice account.
pub mod strategy_run {
    use crate::engine::{AtWork, RunOrder, StrategyRun, TestSide};
    use crate::words::strategy_test;

    /// The menu's part.
    pub const RUNNING: &str = "Running";
    /// Its title.
    pub const TITLE: &str = "Strategies running in Practice";
    /// Starts one: in the list of saved ones, and at the end of the form.
    pub const START: &str = "Start";
    /// While it is started.
    pub const STARTING: &str = "Starting";

    // The form.
    /// Its title.
    #[must_use]
    pub fn start(name: &str) -> String {
        format!("Start {name} in Practice")
    }
    /// What it can reach.
    pub const PRACTICE_ONLY: &str = "It trades your Practice account by itself, with pretend \
        money. It can't place a real order.";
    /// What ends with the app.
    pub const WHILE_OPEN: &str = "FlintTrade watches its stops and targets, so they only work \
        while FlintTrade is open. If you close it or it restarts, the strategy stops and does \
        not start again. What it held stays in Practice, without a stop.";
    /// What each entry passes first.
    pub const CHECKED: &str = "Each entry goes through the checks for automatic orders: the \
        decision model in Unsloth Studio, the wait between entries and the day's number of \
        entries. When one refuses, you see why here.";
    /// The share's box.
    pub const FIND: &str = "Find a share by its code or company";
    /// Under the box.
    pub const CONTRACT_DETAIL: &str = "For a future or an option, open it in a chart or the \
        order ticket first.";
    /// Under the indices.
    pub const INDEX_DETAIL: &str = "An index can't be bought or sold itself. Pick one for a \
        strategy that picks its own options.";
    /// The money's box.
    pub const MONEY: &str = "Money it works with, in rupees";
    /// Under it.
    pub const MONEY_DETAIL: &str = "Leave it empty to use all of the Practice money.";
    /// Back from the form.
    pub const CANCEL: &str = "Don't start";

    /// Over the products.
    pub const PRODUCT: &str = "How it holds";
    /// By the strategy's own holding.
    pub const PRODUCT_OWN: &str = "As the strategy says";
    /// Closed the same day.
    pub const INTRADAY: &str = "Intraday";
    /// A share kept for days.
    pub const DELIVERY: &str = "Delivery";
    /// A future or an option kept for days.
    pub const CARRY: &str = "Carry forward";
    /// Under them, for a share.
    pub const PRODUCT_SHARE: &str = "Intraday can sell first and is closed at the end of the day. \
        Delivery is kept for as long as the strategy holds it, and can't sell first.";
    /// Under them, for a future or an option.
    pub const PRODUCT_CONTRACT: &str = "Intraday is closed at the end of the day. Carry forward \
        is kept until the strategy closes it or the contract expires.";
    /// Over what the engine warns of.
    pub const BEFORE: &str = "Before you start it";
    /// Starts it all the same.
    pub const START_ANYWAY: &str = "Start anyway";
    /// What to know first, by the engine's code. `held` is what is held
    /// already, as [`holds`] says it.
    #[must_use]
    pub fn warning(code: &str, held: &str) -> String {
        match code {
            "decision_model_down" => "No AI decision model is connected. FlintTrade asks one \
                about every position a strategy wants to open, so each will be refused until you \
                connect one in the Unsloth Studio window."
                .to_owned(),
            "no_short_in_delivery" => "This strategy sells first at times, and shares held as \
                delivery can't be sold first. Those orders will be refused. Choose Intraday to \
                let it."
                .to_owned(),
            "position_held" => format!(
                "Your Practice account already holds this: {held}. The strategy does not take \
                 it over. It won't close it, and can't trade the other way while it is there."
            ),
            _ => "The engine asks you to look at this start again.".to_owned(),
        }
    }

    // The list.
    /// None was started.
    pub const NONE: &str = "No strategy is running";
    /// Under it.
    pub const NONE_DETAIL: &str = "Open Saved and press Start beside one. It trades in Practice.";
    /// Goes to the saved ones.
    pub const OPEN_SAVED: &str = "Open Saved";
    /// Under the list.
    pub const LIST_DETAIL: &str = "This list is kept until FlintTrade closes.";
    /// A column.
    pub const COL_NAME: &str = "Strategy";
    /// A column.
    pub const COL_TRADES: &str = "Trades";
    /// A column.
    pub const COL_STATE: &str = "Now";
    /// A column.
    pub const COL_HOLDS: &str = "Holds";
    /// A column.
    pub const COL_PROFIT: &str = "Profit, before charges";
    /// Opens one.
    pub const SHOW: &str = "Show";
    /// It holds nothing.
    pub const NOTHING: &str = "Nothing";
    /// The engine did not say.
    pub const NOT_KNOWN: &str = "Not known";
    /// The engine did not answer.
    pub const LOST: &str = "The engine did not answer, so this may be out of date.";

    /// Whether the last thing it wanted was not done.
    #[must_use]
    pub fn last_refused(run: &StrategyRun) -> bool {
        let last = run.last_order.as_ref().map(|order| order.state.as_str());
        matches!(last, Some("refused" | "not_done"))
    }

    /// Where one is.
    #[must_use]
    pub fn state(run: &StrategyRun) -> &'static str {
        match (run.state, run.reason.as_deref()) {
            (AtWork::Preparing, _) => "Getting ready",
            (AtWork::Running, _) if run.problem.as_deref() == Some("decision_model_down") => {
                "Can't open positions"
            }
            (AtWork::Running, _) if run.problem.is_some() => "Has a problem",
            (AtWork::Running, _) if last_refused(run) => "Running, last order refused",
            (AtWork::Running, _) => "Running",
            (AtWork::Stopped, Some("kill_switch")) => "Stopped by the kill switch",
            (AtWork::Stopped, _) => "Stopped",
            (AtWork::Failed, _) => "Ended by a fault",
        }
    }

    // One of them.
    /// Back to the list.
    pub const BACK: &str = "All running strategies";
    /// A figure.
    pub const PRICE: &str = "Live price";
    /// There is none.
    pub const NO_PRICE: &str = "None now";
    /// A figure.
    pub const LAST_CANDLE: &str = "Last candle it saw";
    /// Entries that wait for their price, when there are any.
    #[must_use]
    pub fn waiting(entries: u64) -> Option<String> {
        match entries {
            0 => None,
            1 => Some("1 entry waits for its price".to_owned()),
            n => Some(format!("{n} entries wait for their price")),
        }
    }
    /// Before its first candle.
    pub const NO_CANDLE: &str = "None yet";
    /// A side, its units and their price.
    #[must_use]
    pub fn holds(side: TestSide, units: &str) -> String {
        match side {
            TestSide::Buy => format!("{units} bought"),
            TestSide::Sell => format!("{units} sold"),
        }
    }
    /// So many options it picked.
    #[must_use]
    pub fn options(n: usize) -> String {
        if n == 1 {
            "1 option".to_owned()
        } else {
            format!("{n} options")
        }
    }
    /// Over them.
    pub const LEGS: &str = "Options it holds";
    /// A column.
    pub const COL_OPTION: &str = "Option";
    /// A column.
    pub const COL_ENTERED: &str = "Entered";
    /// At what price it was entered.
    #[must_use]
    pub fn at(price: &str) -> String {
        format!("at {price}")
    }
    /// Ends it.
    pub const STOP: &str = "Stop";
    /// Ends it and closes what it holds.
    pub const STOP_CLOSE: &str = "Stop and close position";
    /// Beside them, when it holds something.
    pub const STOP_DETAIL: &str = "Stop alone leaves the position open in Practice, without \
        a stop.";
    /// While it is stopped.
    pub const STOPPING: &str = "Stopping";
    /// It ended with something in hand.
    pub const LEFT_OPEN: &str = "It ended with this position open in Practice. No stop watches \
        it now, so close it yourself when you want to.";
    /// Over what it did.
    pub const ORDERS: &str = "What it did";
    /// Nothing yet.
    pub const NO_ORDERS: &str = "Nothing yet. It acts when a candle finishes.";
    /// A column.
    pub const COL_TIME: &str = "Time";
    /// A column.
    pub const COL_WHAT: &str = "What";
    /// A column.
    pub const COL_WHY: &str = "Why";

    /// Why its candles or prices can't be had now, by the engine's code.
    #[must_use]
    pub fn problem(code: &str) -> &'static str {
        match code {
            "contract_unknown" => {
                "This contract is no longer listed. It may have expired. Stop the strategy."
            }
            "prices_unavailable" => {
                "There are no live prices now, so its stops and targets can't work. Sign in to \
                 Upstox."
            }
            "decision_model_down" => {
                "No AI decision model is connected, so each position it wants to open is refused. \
                 Connect one in the Unsloth Studio window. What it holds can still be closed."
            }
            "history_sign_in_needed" => {
                "Its candles come from Upstox. Sign in to Upstox, or it can't act."
            }
            _ => "Its last candles could not be read. It tries again by itself.",
        }
    }

    /// Why one is over, when it ended by itself.
    #[must_use]
    pub fn ended(code: &str) -> &'static str {
        match code {
            "kill_switch" => "You pressed the kill switch, so it was stopped.",
            "order_unclear" => {
                "It stopped because it is not clear what became of its last order. Look at your \
                 Practice orders."
            }
            "strategy_stopped" => "One of its own rules can't go on.",
            "history_sign_in_needed" => {
                "The candles before its start come from Upstox. Sign in to Upstox and start it \
                 again."
            }
            "history_busy" => "Upstox asked us to slow down. Wait a minute and start it again.",
            "history_unavailable" => "Upstox did not answer. Try again in a while.",
            _ => "Something went wrong, so it was ended.",
        }
    }

    /// Why one was not started or stopped, by the engine's code.
    #[must_use]
    pub fn refused(code: &str) -> &'static str {
        match code {
            "strategy_not_found" => "The strategy is no longer there.",
            "strategy_mistakes" => "The strategy has mistakes. Correct them in the editor first.",
            "contract_unknown" => "This can't be traded today.",
            "already_running" => "A strategy already trades this. Stop that one first.",
            "no_options" => {
                "No options are listed on this. Pick an index or a share that has them."
            }
            "too_many_running" => "Ten strategies are running, which is the most. Stop one first.",
            "prices_unavailable" => {
                "There are no live prices for this. Sign in to your broker first."
            }
            "no_other_prices" => "There are no prices of another instrument the strategy reads.",
            "kill_switch_active" => "The kill switch is on. Turn it off first.",
            "run_not_found" => "It is no longer there. The engine was restarted.",
            _ => "It was not done.",
        }
    }
    /// The engine can't.
    pub const NOT_THERE: &str = "This engine can't run a saved strategy. It is an older one.";
    /// No answer to a start.
    pub const START_UNKNOWN: &str = "The engine did not answer, so it may have started. Look in \
        the list before you try again.";
    /// No answer to a stop.
    pub const STOP_UNKNOWN: &str = "The engine did not answer, so it may still be running. Look \
        at it here again in a moment.";

    /// What was done, or was not.
    #[must_use]
    pub fn did(order: &RunOrder, units: &str, price: &str) -> String {
        match (order.state.as_str(), order.side) {
            ("filled", Some(TestSide::Buy)) => format!("Bought {units} at {price}"),
            ("filled", Some(TestSide::Sell)) => format!("Sold {units} at {price}"),
            ("refused", _) => "Order refused".to_owned(),
            ("skipped", _) => "Entry left out".to_owned(),
            ("not_done", _) => "Not closed yet".to_owned(),
            ("closed_elsewhere", _) => format!("{units} closed outside the strategy"),
            _ => "Order".to_owned(),
        }
    }
    /// Why.
    #[must_use]
    pub fn because(order: &RunOrder) -> String {
        if order.state == "filled" {
            let reason = order.reason.as_deref().unwrap_or_default();
            return match reason {
                "entry" => "Entry",
                other => strategy_test::closed_by(other),
            }
            .to_owned();
        }
        if order.state == "closed_elsewhere" {
            return "By you, the kill switch, the day's end or an expiry.".to_owned();
        }
        // The engine's own words say most, where there are any.
        if let Some(words) = order.message.as_deref().filter(|m| !m.trim().is_empty()) {
            return words.to_owned();
        }
        match order.code.as_deref().unwrap_or_default() {
            "too_late" if order.state == "skipped" => "It was past the time for new entries.",
            code => not_done(code),
        }
        .to_owned()
    }

    /// Why an order was not made, by the engine's code.
    #[must_use]
    pub fn not_done(code: &str) -> &'static str {
        match code {
            "no_size" | "part_lot" | "part_too_small" => "Its size came to less than one lot.",
            "too_large" => "Its size was too large.",
            "no_price" => "A price it needs was missing.",
            "no_strike" | "no_such_option" => "No option like the one it wants is listed.",
            "no_equity" => "Its size needs the money it works with.",
            "too_many_open" | "too_many_entries" => "As many were open as the strategy allows.",
            "too_many_today" => "The day's entries or orders were used up.",
            "lost_too_much" => "It has lost as much as its own limit allows.",
            "too_late" => "The signal was too old by the time it came.",
            "nothing_to_close" => "Nothing was open.",
            "stopped" => "The strategy was being stopped.",
            _ => "The checks refused it.",
        }
    }
}

/// Words for the Strategies window's Ready page.
pub mod ready {
    use crate::en_in;
    use flinttrade_core::Decimal;

    /// The menu's part.
    pub const READY: &str = "Ready strategies";
    /// The page's title.
    pub const TITLE: &str = "Ready strategies";
    /// Under it: what they are and how they were tested.
    #[must_use]
    pub fn detail(strategies: usize, shares: usize, from: &str, to: &str, each: &str) -> String {
        format!(
            "{strategies} well-known trading rules to read, copy and change. Each was tested on \
             {shares} large NSE shares from {from} to {to}, with {each} in each share and every \
             cost taken off."
        )
    }
    /// What the tests came to, over the list.
    #[must_use]
    pub fn verdict(passed: usize, of: usize) -> String {
        if passed == 0 {
            format!(
                "None of the {of} passed its checks. Learn from them and change them, but don't \
                 expect one to make money as it is."
            )
        } else {
            format!(
                "{passed} of the {of} passed their checks. A past test is no promise of profit."
            )
        }
    }
    /// They can't be read yet.
    pub const READING: &str = "Reading the ready strategies.";
    /// The engine has none.
    pub const NOT_THERE: &str = "This engine has no ready strategies. It is an older one.";
    /// The engine did not answer.
    pub const LOST: &str = "The ready strategies could not be read.";

    // Which are shown.
    /// Every one.
    pub const ALL: &str = "All";
    /// Those kept overnight.
    pub const FOR_DAYS: &str = "Held for days";
    /// Those that end each day with nothing.
    pub const SAME_DAY: &str = "Closed the same day";
    /// The switch that hides the ones that failed.
    pub const HIDE_FAILED: &str = "Hide the ones that failed";
    /// Nothing is left.
    pub const NONE_LEFT: &str = "None passed its checks";
    /// Under it.
    pub const NONE_LEFT_DETAIL: &str = "Turn the switch off to see the ones that failed.";

    // The list.
    /// A column.
    pub const COL_NAME: &str = "Strategy";
    /// A column.
    pub const COL_CHECKS: &str = "Checks";
    /// A column.
    pub const COL_NET: &str = "Made or lost";
    /// A column.
    pub const COL_SIMPLE: &str = "Simple rule made";
    /// A column.
    pub const COL_TRADES: &str = "Trades";
    /// Opens one.
    pub const OPEN: &str = "Read";
    /// Under the list.
    pub const LIST_DETAIL: &str = "The simple rule is to just hold the shares or, for a strategy \
        closed the same day, to buy every morning and sell every afternoon.";
    /// It passed.
    pub const PASSED: &str = "Passed";
    /// It did not: how many of the eight checks it failed.
    #[must_use]
    pub fn failed(checks: usize) -> String {
        if checks == 1 {
            "Failed 1 check".to_owned()
        } else {
            format!("Failed {checks} checks")
        }
    }

    // One of them.
    /// Back to the list.
    pub const BACK: &str = "All ready strategies";
    /// It failed, and at what: over its page, and beside Save.
    #[must_use]
    pub fn why_failed(checks: &[String]) -> String {
        let told: Vec<&str> = checks.iter().map(|check| missed(check)).collect();
        format!("This strategy failed its test: {}.", told.join("; "))
    }
    /// What failing a check means, by its code.
    #[must_use]
    pub fn missed(check: &str) -> &'static str {
        match check {
            "enough_trades" => "too few trades to be sure of the result",
            "profit_after_costs" => "no profit after costs",
            "both_periods" => "no profit in one half of the days",
            "double_costs" => "no profit with every cost doubled",
            "late_entries" => "no profit when it enters late",
            "todays_rules" => "no profit with today's lots and charges",
            "random_entries" => "no better than random entries",
            "many_tries" => "it may be luck, after counting every try",
            _ => "a check this version does not know",
        }
    }
    /// It passed: over its page.
    pub const PASSED_DETAIL: &str = "This strategy passed its checks on past prices. That is no \
        promise of profit.";
    /// A heading.
    pub const WORKS: &str = "How it works";
    /// A heading.
    pub const LOSES: &str = "When it loses";
    /// A heading.
    pub const TESTED: &str = "What the test found";
    /// A figure.
    pub const NET: &str = "Made or lost, after costs";
    /// The simple rule for one that holds for days.
    pub const HOLDING: &str = "Just holding the shares";
    /// The simple rule for one that closes each day.
    pub const EACH_DAY: &str = "Buying each morning";
    /// A figure.
    pub const TRADES: &str = "Trades";
    /// A figure.
    pub const RANDOM: &str = "Random entries that did better";
    /// A part of a whole, as a percentage.
    #[must_use]
    pub fn part(of_one: f64) -> String {
        let percent = Decimal::from_f64_retain(of_one * 100.0).unwrap_or_default();
        format!("{}%", en_in::number(percent, 1))
    }
    /// A heading.
    pub const RULES: &str = "Its rules";
    /// Keeps a copy among the saved ones.
    pub const SAVE: &str = "Save a copy";
    /// While it is sent.
    pub const SAVING: &str = "Saving";
    /// Beside it.
    pub const SAVE_DETAIL: &str = "A copy is yours to change. Saving starts nothing.";
    /// It is among the saved ones.
    #[must_use]
    pub fn saved(name: &str) -> String {
        format!("{name} is now among your saved strategies.")
    }
    /// Tests it on other shares or days.
    pub const TEST: &str = "Test it yourself";
    /// Its rules can't be read by this desk.
    pub const TOO_NEW: &str = "This desk can't read its rules. Update FlintTrade to copy it.";

    // Where one is started.
    /// The saved strategy is a ready one, unchanged, that failed.
    #[must_use]
    pub fn starting_failed(net: &str, simple: &str) -> String {
        format!(
            "This ready strategy failed its test. It made {net}, where the simple rule made \
             {simple}."
        )
    }
    /// It has the name of a ready one that failed, and other rules.
    #[must_use]
    pub fn starting_changed(name: &str) -> String {
        format!(
            "This began as the ready strategy {name}, which failed its test. What was changed \
             since has not been through that test."
        )
    }
}

/// Words for a saved strategy's record on the Practice account.
pub mod strategy_record {
    use crate::en_in;
    use flinttrade_core::Decimal;

    /// Opens it, beside a saved strategy.
    pub const RECORD: &str = "Record";
    /// The page's title.
    #[must_use]
    pub fn title(name: &str) -> String {
        format!("{name} on Practice")
    }
    /// Under it.
    pub const DETAIL: &str = "Every trade it closed, after estimated charges. This record stays \
        when you start the Practice account afresh, and nobody can change it.";
    /// Back to the saved ones.
    pub const BACK: &str = "All saved strategies";
    /// It is being read.
    pub const READING: &str = "Reading the record.";
    /// The engine did not answer.
    pub const LOST: &str = "The record could not be read.";
    /// The engine keeps none.
    pub const NOT_THERE: &str = "This engine keeps no record of a strategy. It is an older one.";
    /// It did nothing yet.
    pub const NONE: &str = "It has not traded yet";
    /// Under it.
    pub const NONE_DETAIL: &str = "Start it in Practice. Each trade it closes is kept here.";
    /// One version on one contract.
    #[must_use]
    pub fn version(number: i64, symbol: &str) -> String {
        format!("Version {number}, {symbol}")
    }
    /// Its settings, when some were changed for the run.
    #[must_use]
    pub fn settings(told: &str) -> String {
        format!("With {told}.")
    }
    /// From when to when.
    #[must_use]
    pub fn between(from: &str, to: &str) -> String {
        format!("{from} to {to}")
    }

    /// A figure.
    pub const NET: &str = "Made or lost";
    /// A figure.
    pub const TRADES: &str = "Trades";
    /// A figure.
    pub const WINS: &str = "Made money";
    /// So many of so many.
    #[must_use]
    pub fn of(part: u64, whole: u64) -> String {
        format!(
            "{} of {}",
            en_in::number(Decimal::from(part), 0),
            en_in::number(Decimal::from(whole), 0)
        )
    }
    /// A figure.
    pub const BEST: &str = "Best trade";
    /// A figure.
    pub const WORST: &str = "Worst trade";
    /// A figure.
    pub const WORST_FALL: &str = "Deepest fall";
    /// A figure.
    pub const CHARGES: &str = "Charges";
    /// The fewest trades a result says something by.
    pub const FEWEST: u64 = 30;
    /// There are fewer.
    pub const TOO_FEW: &str = "With fewer than 30 trades, this may be luck either way.";
    /// Entries not closed in their run.
    #[must_use]
    pub fn open(n: u64) -> String {
        if n == 1 {
            "1 entry was not closed while it ran, so it is not counted here.".to_owned()
        } else {
            format!("{n} entries were not closed while it ran, so they are not counted here.")
        }
    }
    /// Trades closed from outside at a price nobody knows.
    #[must_use]
    pub fn unknown(n: u64) -> String {
        if n == 1 {
            "1 trade was closed outside the strategy at a price that is not known, so it is not \
             counted here."
                .to_owned()
        } else {
            format!(
                "{n} trades were closed outside the strategy at prices that are not known, so \
                 they are not counted here."
            )
        }
    }
    /// Entries that were refused, for a reason that is already a sentence.
    #[must_use]
    pub fn refused(n: u64, why: &str) -> String {
        if n == 1 {
            format!("1 entry was refused. {why}")
        } else {
            format!("{n} entries were refused. {why}")
        }
    }
    /// A heading.
    pub const LAST_TRADES: &str = "Its trades";
    /// Every one was left open.
    pub const NO_TRADES: &str = "It has closed no trade yet.";
    /// A column.
    pub const COL_RESULT: &str = "Result";
    /// A price or a result nobody knows.
    pub const NOT_KNOWN: &str = "Not known";
    /// What closed a trade, by code.
    #[must_use]
    pub fn closed_by(code: &str) -> &'static str {
        match code {
            "closed_elsewhere" => "Outside the strategy",
            other => super::strategy_test::closed_by(other),
        }
    }
}

/// Words for testing option strategies of several legs, and the wheel.
pub mod option_test {
    /// The menu's part.
    pub const MENU: &str = "Option strategies";
    /// The page's title.
    pub const TITLE: &str = "Test an option strategy";
    /// Under it.
    pub const DETAIL: &str = "It runs on the past prices of options that have expired, minute by \
        minute. No order is sent.";
    /// What it needs.
    pub const NEEDS: &str = "Upstox keeps these prices for about six months and gives them to \
        accounts with its Plus plan. Sign in to Upstox first.";

    // What is tested.
    /// A heading.
    pub const KIND: &str = "What to test";
    /// Several options at once.
    pub const LEGS: &str = "Several options at once";
    /// The wheel.
    pub const WHEEL: &str = "The wheel";
    /// A preset.
    pub const HALF_YEAR: &str = "6 months";
    /// What the wheel is.
    pub const WHEEL_DETAIL: &str = "It sells a put on a share. When it has to take the shares, \
        it sells calls on them until they are bought from it, then starts again. A large fall \
        in the share is the loss to fear.";
    /// A heading.
    pub const ON: &str = "On what";
    /// The share's box.
    pub const FIND: &str = "Find a share that has options";
    /// A heading.
    pub const SHAPE: &str = "Which strategy";
    /// A row of strategies.
    pub const STAYS: &str = "Price stays";
    /// A row of strategies.
    pub const MOVES: &str = "Price moves far";
    /// A row of strategies.
    pub const RISES: &str = "Price rises";
    /// A row of strategies.
    pub const FALLS: &str = "Price falls";

    /// A strategy's name, by its code.
    #[must_use]
    pub fn shape(code: &str) -> &'static str {
        match code {
            "short_straddle" => "Short straddle",
            "long_straddle" => "Long straddle",
            "short_strangle" => "Short strangle",
            "long_strangle" => "Long strangle",
            "iron_condor" => "Iron condor",
            "iron_fly" => "Iron fly",
            "bull_put_spread" => "Bull put spread",
            "bear_call_spread" => "Bear call spread",
            "bull_call_spread" => "Bull call spread",
            "bear_put_spread" => "Bear put spread",
            "jade_lizard" => "Jade lizard",
            "call_ratio_spread" => "Call ratio spread",
            "put_ratio_spread" => "Put ratio spread",
            "butterfly" => "Butterfly",
            _ => "Option strategy",
        }
    }
    /// What it trades and what it can lose, by its code.
    #[must_use]
    pub fn shape_detail(code: &str) -> &'static str {
        match code {
            "short_straddle" => {
                "Sells a call and a put at the current price. The loss has no limit."
            }
            "long_straddle" => {
                "Buys a call and a put at the current price. It can lose all it paid."
            }
            "short_strangle" => {
                "Sells a call above the price and a put below it. The loss has no limit."
            }
            "long_strangle" => {
                "Buys a call above the price and a put below it. It can lose all it paid."
            }
            "iron_condor" => {
                "Sells a call above and a put below, and buys one further out on each side to \
                 limit the loss."
            }
            "iron_fly" => {
                "Sells a call and a put at the current price, and buys one further out on each \
                 side to limit the loss."
            }
            "bull_put_spread" => {
                "Sells a put below the price and buys one further below. The loss is limited."
            }
            "bear_call_spread" => {
                "Sells a call above the price and buys one further above. The loss is limited."
            }
            "bull_call_spread" => {
                "Buys a call above the price and sells one further above. It can lose all it paid."
            }
            "bear_put_spread" => {
                "Buys a put below the price and sells one further below. It can lose all it paid."
            }
            "jade_lizard" => {
                "Sells a put below and a call above, and buys a call further above. The loss is \
                 limited only when the price rises."
            }
            "call_ratio_spread" => {
                "Buys one call above the price and sells two further above. The loss has no \
                 limit when the price rises far."
            }
            "put_ratio_spread" => {
                "Buys one put below the price and sells two further below. It loses a lot when \
                 the price falls far."
            }
            "butterfly" => {
                "Sells two calls at the current price and buys one on each side. It can lose all \
                 it paid."
            }
            _ => "This version does not know it.",
        }
    }

    // How.
    /// The first distance's box.
    pub const NEAR: &str = "Nearer strike, strikes from the price";
    /// The only distance's box.
    pub const ONLY: &str = "Strikes from the price";
    /// The second distance's box.
    pub const FAR: &str = "Further strike, strikes from the price";
    /// The lots' box.
    pub const LOTS: &str = "Lots";
    /// A heading.
    pub const EXPIRY: &str = "Which expiry";
    /// The nearest of any week.
    pub const WEEKLY: &str = "This week's";
    /// The last of the month.
    pub const MONTHLY: &str = "This month's";
    /// The box for how far ahead it is.
    pub const DAYS_LEFT: &str = "Days to the expiry, at least";
    /// A heading.
    pub const TIMES: &str = "When it trades";
    /// The entry's box.
    pub const ENTER: &str = "Enter at";
    /// The exit's box.
    pub const LEAVE: &str = "Leave at";
    /// How a time is written.
    pub const TIME_HINT: &str = "09:20";
    /// It leaves the same day.
    pub const SAME_DAY: &str = "Leave the same day";
    /// It stays to the end.
    pub const TO_EXPIRY: &str = "Hold to the expiry";
    /// A heading.
    pub const ENDS: &str = "What ends it early";
    /// Under it.
    pub const ENDS_DETAIL: &str = "In percent of the premium of all its options together. Leave \
        a box empty for none.";
    /// A box.
    pub const STOP: &str = "Stop, % lost";
    /// A box.
    pub const TARGET: &str = "Target, % made";
    /// A box.
    pub const TRAIL: &str = "Trailing stop, %";
    /// A heading.
    pub const COSTS: &str = "Costs";
    /// No brokerage.
    pub const NO_BROKERAGE: &str = "Without brokerage";
    /// A box.
    pub const SLIPPAGE: &str = "Worse price on each trade, %";

    // The wheel's own.
    /// A box.
    pub const MONEY: &str = "Starting money, in rupees";
    /// A box.
    pub const PUT_AWAY: &str = "Put this far below, %";
    /// A box.
    pub const CALL_AWAY: &str = "Call this far above, %";
    /// A box.
    pub const LEAST_PREMIUM: &str = "Least premium, % of the strike";
    /// A box.
    pub const STOP_TIMES: &str = "Buy back at this many times its price";
    /// Under it.
    pub const STOP_TIMES_DETAIL: &str = "Leave it empty to never buy back early.";

    // What is wrong with what was asked.
    /// Nothing is chosen.
    pub const NEEDS_ON: &str = "Choose what the options are on.";
    /// The wheel needs a share.
    pub const NEEDS_SHARE: &str = "Choose a share for the wheel.";
    /// A distance or a count does not read.
    pub const NEEDS_WHOLE: &str = "Write strikes, lots and days as whole numbers.";
    /// The strikes are the wrong way round.
    pub const NEEDS_FURTHER: &str = "The further strike must be more strikes away than the \
        nearer one.";
    /// A time does not read.
    pub const NEEDS_TIME: &str = "Write a time as 09:20.";
    /// The two are the wrong way round.
    pub const NEEDS_LATER: &str = "It must leave later than it enters.";
    /// A percentage does not read.
    pub const NEEDS_PERCENT: &str = "Write each percentage as a number, zero or above.";
    /// The money does not read.
    pub const NEEDS_MONEY: &str = "Write the starting money as a number above zero.";
    /// The days are too many.
    pub const TOO_LONG: &str = "Choose at most 200 days, all before today.";

    // While it runs, and how it failed.
    /// The bar's words.
    pub const RUNNING: &str = "Trading past days";
    /// Under the bar.
    pub const RUNNING_DETAIL: &str = "The prices of each option are downloaded as they are \
        needed, so a first test can take several minutes. They are then kept.";
    /// Why there is no result, by the engine's code.
    #[must_use]
    pub fn failed(code: &str) -> &'static str {
        match code {
            "history_plan_needed" => {
                "Your Upstox account does not have the Plus plan, which these prices need."
            }
            "no_history" => "There are no option prices for those days, or it has no options.",
            other => super::strategy_test::failed(other),
        }
    }

    // What it found.
    /// The result's heading.
    #[must_use]
    pub fn result(what: &str, on: &str) -> String {
        format!("{what} on {on}")
    }
    /// A figure.
    pub const NET: &str = "Made or lost, after charges";
    /// A figure.
    pub const WON: &str = "Rounds that made money";
    /// A figure.
    pub const WORST: &str = "Worst round";
    /// A figure.
    pub const CHARGES: &str = "Charges";
    /// A figure.
    pub const SLIPPAGE_COST: &str = "Lost to worse prices";
    /// A figure.
    pub const HOLDING: &str = "Just buying the shares";
    /// A figure.
    pub const SHARES: &str = "Shares still held";
    /// How much of it may be luck.
    #[must_use]
    pub fn luck(times: u64) -> String {
        match times {
            0 => "Trading with no edge at all would do this well less than once in 100 tries."
                .to_owned(),
            1 => "Trading with no edge at all would do this well once in 100 tries.".to_owned(),
            n => format!("Trading with no edge at all would do this well {n} times in 100 tries."),
        }
    }
    /// Always under the figures.
    pub const SHORT_PAST: &str = "Six months may hold none of the days on which sold options \
        lose most, so the real worst round can be far worse. The money your broker would block \
        is not worked out.";
    /// Always under the wheel's figures.
    pub const WHEEL_PAST: &str = "Six months may hold no large fall in the share. Dividends, \
        splits and bonuses are not counted.";
    /// Brokerage is not in it.
    pub const LEFT_OUT: &str = "Brokerage is not taken off. Choose a broker to count it.";
    /// Options that no longer traded.
    #[must_use]
    pub fn untraded(legs: u64) -> String {
        if legs == 1 {
            "1 option no longer traded when it was closed, so its last price was used. It might \
             not have closed."
                .to_owned()
        } else {
            format!(
                "{legs} options no longer traded when they were closed, so their last prices were \
                 used. They might not have closed."
            )
        }
    }
    /// Days nothing was traded, and why.
    #[must_use]
    pub fn skipped(days: u64, why: &str) -> String {
        let days = if days == 1 {
            "1 day".to_owned()
        } else {
            format!("{days} days")
        };
        format!("Nothing was traded on {days}: {}.", why_skipped(why))
    }
    fn why_skipped(code: &str) -> &'static str {
        match code {
            "no_entry" => "there was no price at the entry time",
            "no_expiry" => "no expiry that far ahead is kept",
            "no_contract" => "Upstox keeps no prices for one of the options",
            "same_strike" => "two of its options came to the same strike",
            "no_price" => "one of the options did not trade at the entry",
            "no_settlement" => "what the options settled at is not known",
            "unfinished" => "the options expire after the last day tested",
            "no_money" => "the money does not cover the shares",
            "small_premium" => "the premium was too small",
            _ => "the test's rules left it out",
        }
    }
    /// It never traded.
    pub const NO_ROUNDS: &str = "It never traded on those days.";
    /// A heading.
    pub const ROUNDS: &str = "Every round";
    /// A heading.
    pub const STEPS: &str = "What it did";
    /// A column.
    pub const COL_OPENED: &str = "Opened";
    /// A column.
    pub const COL_CLOSED: &str = "Closed";
    /// A column.
    pub const COL_OPTIONS: &str = "Options";
    /// A column.
    pub const COL_PREMIUM: &str = "Premium";
    /// A column.
    pub const COL_RESULT: &str = "Result";
    /// A column.
    pub const COL_WHEN: &str = "Time";
    /// A column.
    pub const COL_STEP: &str = "Step";
    /// A column.
    pub const COL_PRICE: &str = "Price";
    /// A column.
    pub const COL_UNITS: &str = "Units";
    /// What ended a round, by code.
    #[must_use]
    pub fn ended(code: &str) -> &'static str {
        match code {
            "stop" => "Stop",
            "target" => "Target",
            "trail" => "Trailing stop",
            "time" => "Time to leave",
            "expiry" => "Expiry",
            _ => "Ended",
        }
    }
    /// The premium of a round.
    #[must_use]
    pub fn premium(rupees: &str, is_taken_in: bool) -> String {
        if is_taken_in {
            format!("{rupees} taken in")
        } else {
            format!("{rupees} paid")
        }
    }
    /// One option of a round.
    #[must_use]
    pub fn leg(is_bought: bool, symbol: &str, entry: &str, exit: &str) -> String {
        let side = if is_bought { "Bought" } else { "Sold" };
        format!("{side} {symbol}, {entry} to {exit}")
    }
    /// A step of the wheel, by code.
    #[must_use]
    pub fn step(code: &str) -> &'static str {
        match code {
            "sold_put" => "Sold a put",
            "bought_put" => "Bought the put back",
            "took_shares" => "Took the shares",
            "sold_call" => "Sold a call",
            "bought_call" => "Bought the call back",
            "gave_shares" => "Gave the shares",
            "expired" => "It expired worthless",
            _ => "Step",
        }
    }
}

/// Words for the Strategies window's Overnight page.
pub mod overnight {
    /// The menu's part.
    pub const OVERNIGHT: &str = "Overnight";
    /// The page's title.
    pub const TITLE: &str = "Overnight testing";
    /// Under it.
    pub const DETAIL: &str = "While the markets are closed, FlintTrade tests your saved \
        strategies on past prices and keeps a report for the morning. It never changes a \
        strategy and never places an order.";
    /// What it needs.
    pub const LEAVE_OPEN: &str = "Leave the computer on and FlintTrade open overnight.";

    // What it is doing.
    /// Turned off.
    pub const OFF: &str = "Overnight testing is off";
    /// It waits.
    #[must_use]
    pub fn starts(at: &str) -> String {
        format!("On, starts at {at}")
    }
    /// What is tested, on how many shares.
    #[must_use]
    pub fn tests(strategies: usize, forecast: bool, shares: usize) -> String {
        let of = |n: usize, one: &str, many: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        let what = match (strategies, forecast) {
            (0, _) => "The price range forecast".to_owned(),
            (n, false) => of(n, "strategy", "strategies"),
            (n, true) => format!(
                "{} and the price range forecast",
                of(n, "strategy", "strategies")
            ),
        };
        format!("{what} on {}.", of(shares, "share", "shares"))
    }
    /// It reads prices.
    pub const PRICES: &str = "Getting past prices";
    /// It tests.
    pub const TESTING: &str = "Testing now";
    /// It was told to stop.
    pub const STOPPING: &str = "Stopping when this test ends";
    /// Ends tonight's.
    pub const STOP: &str = "Stop for tonight";
    /// Turns it off.
    pub const TURN_OFF: &str = "Turn off";
    /// Turns it on, from the form.
    pub const TURN_ON: &str = "Turn on";
    /// The same with it on already.
    pub const SAVE: &str = "Save";
    /// While the settings are sent.
    pub const SAVING: &str = "Saving";
    /// Opens the form while it is off.
    pub const SET_UP: &str = "Set it up";
    /// Opens the form.
    pub const CHANGE: &str = "Change";
    /// Leaves the form.
    pub const CANCEL: &str = "Cancel";

    // The report.
    /// Over the newest.
    #[must_use]
    pub fn report(day: &str) -> String {
        format!("Report of {day}")
    }
    /// There is none.
    pub const NO_REPORT: &str = "There is no report yet. The first is ready the morning after \
        its first night.";
    /// It was cut short.
    pub const CUT_SHORT: &str = "This night was cut short. It starts again if the night isn't \
        over.";
    /// It goes on.
    pub const GROWING: &str = "Still testing. More may come.";
    /// Neither a strategy nor anything else was there to test.
    pub const NOTHING: &str = "Nothing was there to test.";
    /// The days kept back.
    #[must_use]
    pub fn sealed(day: &str) -> String {
        format!("Prices from {day} on were not used, so you can still try a strategy on them.")
    }
    /// The forecast, among the strategies.
    pub const FORECAST: &str = "Price range forecast";
    /// It passed.
    #[must_use]
    pub fn passed(checks: usize) -> String {
        format!("Passed all {checks} checks")
    }
    /// It did not.
    #[must_use]
    pub fn failed(passed: usize, checks: usize) -> String {
        format!("Passed {passed} of {checks} checks")
    }
    /// Why it did not, from the checks it missed.
    #[must_use]
    pub fn missed(checks: &[&str]) -> String {
        let told: Vec<String> = checks.iter().map(|check| short_of(check)).collect();
        format!("Why not: {}.", told.join("; "))
    }
    /// A missed check, from the engine's words for passing it.
    fn short_of(check: &str) -> String {
        match check {
            "had enough trades" => "too few trades to be sure of the result",
            "made money after costs" => "no profit after costs",
            "made money in both halves of the days" => "no profit in one half of the days",
            "made money with every cost doubled" => "no profit with every cost doubled",
            "made money entering late" => "no profit when it enters late",
            "made money with today's lots and charges" => "no profit with today's lots and charges",
            "did better than random entries" => "no better than random entries",
            "is unlikely to be luck, after counting every try" => {
                "it may be luck, after counting every try"
            }
            "did better than the simple rule" => "no better than the simple rule",
            "missed by less than the weighted average, by more than luck" => {
                "no closer than the weighted average"
            }
            "missed by less than the day, week and month average, by more than luck" => {
                "no closer than the day, week and month average"
            }
            "did so in both halves of the days" => "not in both halves of the days",
            "gave better odds than the usual share of big moves" => {
                "no better odds than the usual share of big moves"
            }
            "took enough trades" => "it took too few trades",
            "made money after costs, by more than luck" => {
                "no profit after costs that luck can't explain"
            }
            "did better than taking every trade, by more than luck" => {
                "no better than taking every trade"
            }
            "did better than taking as many at random" => "no better than taking as many at random",
            "gave better odds than the usual share of winners" => {
                "no better odds than the usual share of winners"
            }
            other => return format!("not shown that it {other}"),
        }
        .to_owned()
    }
    /// The strategy made no trade, so nothing could be checked.
    pub const NEVER_TRADED: &str = "Never traded";
    /// Under it.
    pub const NEVER_TRADED_DETAIL: &str = "The strategy made no trade on the days it was tested \
        on, so there is nothing to judge. Its rules may never come true on these shares.";
    /// It was not tested.
    pub const BROKEN: &str = "Could not be tested";
    /// Under it: no fault of the strategy.
    #[must_use]
    pub fn broken(why: &str) -> String {
        format!("{why} This says nothing about the strategy.")
    }
    /// The version that passed.
    #[must_use]
    pub fn waits(version: &str) -> String {
        format!(
            "Best version: {version}. It is not in use. Look at it, and use it only if you want to."
        )
    }
    /// The version tried last.
    #[must_use]
    pub fn best(version: &str) -> String {
        format!("Best version: {version}.")
    }
    /// The strategy with its settings unchanged.
    pub const AS_SAVED: &str = "as you saved it";
    /// A forecaster that learns from what the simple averages see.
    pub const LEARNS_PAST: &str = "learns from the days before";
    /// One that also sees how today has gone.
    pub const LEARNS_TODAY: &str = "learns from the days before and from today so far";
    /// A chooser that goes by how far the day is expected to move.
    pub const WIDE_OR_CALM: &str = "takes only the trades of wide days, or only those of calm days";
    /// A chooser that learns.
    pub const LEARNS_TRADES: &str = "learns from the strategy's past trades";
    /// One setting changed.
    #[must_use]
    pub fn changed(setting: &str, value: &str) -> String {
        format!("{setting} set to {value}")
    }
    /// Opens the strategy.
    pub const OPEN: &str = "Open the strategy";
    /// Why its prices are missing.
    #[must_use]
    pub fn no_prices(share: &str, code: Option<&str>) -> String {
        match code {
            None => format!("There are no past prices of {share} for these days."),
            Some("not_read") => {
                format!("The run ended before the prices of {share} were read.")
            }
            Some(code) => format!(
                "The past prices of {share} could not be read. {}",
                prices(code)
            ),
        }
    }
    /// Over what was not tested.
    pub const LEFT: &str = "Not tested this night";
    /// Why an idea was left, by the engine's code.
    #[must_use]
    pub fn left(code: &str) -> &'static str {
        match code {
            "no_time" => "There was no time left before 07:00.",
            "stopped" => "You stopped the run.",
            "week_full" => "It tried five new versions in the last seven days, the most allowed.",
            "nothing_new" => "Nothing about it is new since its last test.",
            _ => "It was left for another night.",
        }
    }
    /// Reads the older ones.
    pub const EARLIER: &str = "All reports";
    /// Back to the newest.
    pub const NEWEST: &str = "Newest report";
    /// Over them.
    pub const EARLIER_TITLE: &str = "All reports";
    /// A column.
    pub const COL_NIGHT: &str = "Night";
    /// A column.
    pub const COL_PASSED: &str = "Passed";
    /// A column.
    pub const COL_FAILED: &str = "Did not pass";
    /// A column.
    pub const COL_REST: &str = "Not tested";
    /// Opens one.
    pub const SHOW: &str = "Show";

    // The form.
    /// Over the strategies.
    pub const STRATEGIES: &str = "Strategies to test";
    /// Under it.
    pub const STRATEGIES_DETAIL: &str = "Up to 10. Each is tested as you saved it and with each \
        of its settings one step up and down.";
    /// None is saved.
    pub const NO_STRATEGIES: &str = "You have no saved strategy yet. Import or make one first.";
    /// Beside the strategies.
    pub const FORECAST_TOO: &str =
        "Also test AI: the price range forecast, and which trades to take";
    /// Over the shares.
    pub const SHARES: &str = "Shares to test on";
    /// Under it.
    pub const SHARES_DETAIL: &str = "Up to 20 shares or funds. Press one to take it off.";
    /// The share's box.
    pub const FIND: &str = "Find a share by its code or company";
    /// Over the brokers.
    pub const BROKER: &str = "Broker's charges to count";
    /// The money's box.
    pub const MONEY: &str = "Money for each share, in rupees";
    /// The own part's box.
    pub const OWN: &str = "Your own part of a share's price, in percent";
    /// Under it.
    pub const OWN_DETAIL: &str = "For strategies that hold overnight. At 100 you pay in full. \
        Below it the broker lends the rest (MTF) and its interest is counted. A broker selling \
        your shares after a large fall is not.";
    /// The start's box.
    pub const START: &str = "Start time";
    /// Under it.
    pub const START_DETAIL: &str = "India time, 16:00 or later. No test starts after 07:00.";
    /// Under the button.
    pub const LOAD: &str = "It uses half of the processor while it runs.";
    /// No share.
    pub const NEEDS_SHARE: &str = "Choose a share to test on.";
    /// Nothing to test.
    pub const NEEDS_STRATEGY: &str = "Choose a strategy or the forecast.";
    /// No broker.
    pub const NEEDS_BROKER: &str = "Choose a broker, so its charges are counted.";
    /// The money does not read.
    pub const NEEDS_MONEY: &str = "Write the money as a number above zero.";
    /// The own part does not read, or is out of range.
    pub const NEEDS_OWN: &str = "Write your own part as a whole number from 20 to 100.";
    /// The time does not read, or is too early.
    pub const NEEDS_START: &str = "Write a time from 16:00 to 23:59, such as 18:00.";
    /// Too many shares.
    pub const MOST_SHARES: &str = "20 shares is the most.";
    /// Too many strategies.
    pub const MOST_STRATEGIES: &str = "10 strategies is the most.";

    // What went wrong.
    /// The engine has none.
    pub const NOT_THERE: &str = "This engine can't test overnight. It is an older one.";
    /// No answer to a read.
    pub const LOST: &str = "The engine did not answer, so this may be out of date.";
    /// No answer to a change.
    pub const UNKNOWN: &str = "The engine did not answer. Look here again in a moment.";
    /// Why a change was not made, by the engine's code, where its own words
    /// do not say it.
    #[must_use]
    pub fn refused(code: &str) -> &'static str {
        match code {
            "not_running" => "The run is already over.",
            "overnight_invalid" => "These settings can't be used.",
            _ => "It was not done. Is the disk full?",
        }
    }
    fn prices(code: &str) -> &'static str {
        match code {
            "history_sign_in_needed" => {
                "They come from Upstox. Sign in to Upstox before the night."
            }
            "history_busy" => "Upstox asked us to slow down.",
            "history_not_kept" => "They could not be saved. Is the disk full?",
            _ => "Upstox did not answer.",
        }
    }
}

/// The Commodities widget: MCX's futures, what a lot holds and is worth, and
/// how long one can be held.
pub mod commodities {
    /// What the Commodities and the Currency widget say each its own way.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Of {
        /// The market: `MCX`.
        pub market: &'static str,
        /// The desk is not signed in.
        pub needs_engine: &'static str,
        /// The list is being read.
        pub reading: &'static str,
        /// Not now.
        pub later: &'static str,
        /// Today's file has none it knows.
        pub none_detail: &'static str,
        /// The column of names.
        pub column: &'static str,
        /// Back to the list.
        pub back: &'static str,
        /// The day's hours are not known.
        pub hours_unknown: &'static str,
        /// What an end in money means.
        pub cash_note: &'static str,
        /// What the desk does with one.
        pub linked_note: &'static str,
        /// The widget has no link colour to show it on.
        pub unlinked_note: &'static str,
        /// Where the margin comes from.
        pub margin_note: &'static str,
        /// Who may trade them, where a rule says so.
        pub rule_note: Option<&'static str>,
    }

    /// The Commodities widget's.
    pub const COMMODITIES: Of = Of {
        market: "MCX",
        needs_engine: "Sign in to see commodities",
        reading: "Reading MCX's contracts",
        later: "MCX's contracts can't be read just now",
        none_detail: "Today's file has none of the commodities FlintTrade knows.",
        column: "Commodity",
        back: "All commodities",
        hours_unknown: "MCX's hours today are not known yet.",
        cash_note: "It ends in money at the final price. Practice closes a position on its last \
            evening.",
        linked_note: "The chart, the option chain and the order ticket on this widget's link \
            colour now show it. Practice trades commodities. FlintTrade sends no commodity orders \
            to a broker yet.",
        unlinked_note: "To trade it in Practice, give this widget and the order ticket the same \
            link colour in their menus. FlintTrade sends no commodity orders to a broker yet.",
        margin_note: "The margin is FlintTrade's estimate, and what Practice blocks. MCX changes \
            the real one daily.",
        rule_note: None,
    };

    /// The Currency widget's.
    pub const CURRENCIES: Of = Of {
        market: "NSE's currency market",
        needs_engine: "Sign in to see currencies",
        reading: "Reading the currency contracts",
        later: "The currency contracts can't be read just now",
        none_detail: "Today's file has none of the currencies FlintTrade knows.",
        column: "Currency",
        back: "All currencies",
        hours_unknown: "The currency market's hours today are not known yet.",
        cash_note: "It ends in money, at the rate the Reserve Bank of India publishes that day. \
            Trading stops at 12:30 on the last day, and Practice closes a position at 12:15.",
        linked_note: "The chart, the option chain and the order ticket on this widget's link \
            colour now show it. Practice trades currencies. FlintTrade sends no currency orders to \
            a broker yet.",
        unlinked_note: "To trade it in Practice, give this widget and the order ticket the same \
            link colour in their menus. FlintTrade sends no currency orders to a broker yet.",
        margin_note: "The margin is FlintTrade's estimate, and what Practice blocks. The exchange \
            changes the real one daily.",
        rule_note: Some(
            "With real money, the Reserve Bank of India allows these contracts only to cover a \
             currency risk you really have, such as a payment due in dollars. Up to 100 million US \
             dollars, you need not show proof of it.",
        ),
    };

    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// What to do.
    pub const LATER_DETAIL: &str = "They come from Upstox's daily file, which needs no sign-in. \
        Check the internet connection, then try again.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine can't tell";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";
    /// None listed.
    pub const NONE: &str = "No contracts listed";
    /// The price's column.
    pub const PRICE: &str = "Price";
    /// The change since the last close.
    pub const CHANGE: &str = "Change";
    /// What one lot holds.
    pub const LOT: &str = "One lot";
    /// What one lot is worth now.
    pub const LOT_VALUE: &str = "Worth now";
    /// What a broker blocks for one lot, about.
    pub const MARGIN: &str = "Margin, about";
    /// One rupee's move of the price, on a lot.
    pub const RUPEE: &str = "₹1 move";
    /// The day it expires.
    pub const EXPIRES: &str = "Expires";
    /// The last day Practice holds it.
    pub const LAST_DAY: &str = "Last day to hold";
    /// The day options expire.
    pub const OPTIONS: &str = "Options until";
    /// It has no options.
    pub const NO_OPTIONS: &str = "None listed";
    /// How it ends.
    pub const ENDS: &str = "Ends in";
    /// The goods change hands.
    pub const IN_GOODS: &str = "Goods";
    /// In money.
    pub const IN_CASH: &str = "Money";
    /// The last day is over.
    pub const OVER: &str = "Over";
    /// The futures after this one.
    pub const LATER_ONES: &str = "All its futures";
    /// What delivery means.
    pub const GOODS_NOTE: &str = "Held into its delivery days, you can be made to give or take \
        the goods. Practice closes a position the evening before they start, and takes no new one \
        after that.";
    /// The list's foot.
    pub const LIST_NOTE: &str = "Each row is the nearest future you can still hold. Press one to \
        see what a lot holds and to show it on the link colour.";

    /// A holiday or a weekend.
    #[must_use]
    pub fn shut(market: &str) -> String {
        format!("{market} does not trade today.")
    }
    /// It opens later.
    #[must_use]
    pub fn opens(market: &str, at: &str) -> String {
        format!("{market} opens at {at}.")
    }
    /// It trades.
    #[must_use]
    pub fn until(market: &str, at: &str) -> String {
        format!("{market} is open until {at}.")
    }
    /// It has closed.
    #[must_use]
    pub fn closed(market: &str, at: &str) -> String {
        format!("{market} closed at {at}.")
    }
    /// What the price is for: `per 10 grams`.
    #[must_use]
    pub fn per(amount: &str) -> String {
        format!("per {amount}")
    }
}

/// The options of the Crypto widget: `panels/crypto/options.rs` in the desk.
pub mod crypto_options {
    /// The futures' tab.
    pub const FUTURES: &str = "Futures";
    /// The options' tab.
    pub const OPTIONS: &str = "Options";
    /// Back to the options of the day.
    pub const BACK: &str = "All options";
    /// No option trades.
    pub const NONE: &str = "No options just now";
    /// Why.
    pub const NONE_DETAIL: &str = "Delta Exchange lists none that can be traded at the moment.";
    /// One was looked at that is no longer listed.
    pub const GONE: &str = "This option has no price now";
    /// Why.
    pub const GONE_DETAIL: &str = "It may have expired. One you hold is settled as soon as Delta \
        Exchange says what it paid.";
    /// The page of one day's prices.
    pub const ONE_DAY: &str = "One day";
    /// Where a coin's surface comes from.
    pub const SURFACE_NOTE: &str = "Worked out from Delta Exchange's mark prices. Each expiry \
        lists its own strikes, so a round one is read between the two beside it. One that is \
        beyond them, or whose option costs next to nothing, is left empty.";
    /// No day has two prices.
    pub const NO_SURFACE: &str = "Too few prices for a surface";
    /// Why.
    pub const NO_SURFACE_DETAIL: &str = "It needs an expiry with prices at two strikes or more \
        near the coin's price.";
    /// The column of calls.
    pub const CALL: &str = "Call";
    /// The column of strikes.
    pub const STRIKE: &str = "Strike";
    /// The strike next to the coin's price.
    pub const NEAREST: &str = "nearest";
    /// The column of puts.
    pub const PUT: &str = "Put";
    /// What the big price is.
    pub const MARK: &str = "mark price";
    /// All of the strikes.
    pub const ALL: &str = "Show every strike";
    /// What the list shows, at its foot.
    pub const LIST_NOTE: &str = "Prices are the exchange's mark prices, in dollars for one whole \
        coin; under each is its volatility a year. An option settles in cash at the coin's \
        average price over the last half hour, and can't be used before that.";
    /// The coin's price now.
    pub const COIN_NOW: &str = "Coin now";
    /// The best price to sell at.
    pub const BID: &str = "Buyers pay";
    /// The best price to buy at.
    pub const ASK: &str = "Sellers ask";
    /// Nobody is there.
    pub const NOBODY: &str = "Nobody now";
    /// Its volatility.
    pub const VOLATILITY: &str = "Volatility a year";
    /// Its delta.
    pub const DELTA: &str = "Delta";
    /// What the delta means.
    pub const DELTA_DETAIL: &str = "for a $1 move of the coin";
    /// What is traded.
    pub const TRADED: &str = "Traded, 24h";
    /// The heading of the order.
    pub const ORDER: &str = "Order";
    /// The leverage's meaning.
    pub const LEVERAGE_NOTE: &str = "Leverage counts only for selling. A buyer pays the whole \
        price. The margin for a sale is an estimate.";
    /// The box for the price.
    pub const AT: &str = "Price for one coin, in dollars";
    /// The heading of a purchase.
    pub const IF_BOUGHT: &str = "If you buy";
    /// The heading of a sale.
    pub const IF_SOLD: &str = "If you sell first";
    /// What is paid.
    pub const PAID: &str = "You pay";
    /// The most it can lose.
    pub const PAID_DETAIL: &str = "the most you can lose, before fees";
    /// What is taken in.
    pub const TAKEN: &str = "You take in";
    /// Its most.
    pub const TAKEN_DETAIL: &str = "the most you can make, before fees";
    /// From which price it pays.
    pub const EVEN: &str = "Even at expiry";
    /// The coin's price, that is.
    pub const EVEN_DETAIL: &str = "the coin's price";
    /// The fee.
    pub const FEE: &str = "Fee to open";
    /// The option's price at which closing it gives the fees back.
    pub const EVEN_CLOSED: &str = "Even if closed at";
    /// What that counts.
    pub const EVEN_CLOSED_DETAIL: &str = "the option's price, once both fees are paid";
    /// What ends a sale.
    pub const ENDS_AT: &str = "Liquidated at";
    /// The option's price, that is.
    pub const ENDS_DETAIL: &str = "the option's price, with the coin where it is";
    /// What a market order fills at.
    pub const MARKET_NOTE: &str = "Practice fills it now: a buy at what sellers ask, a sale at \
        what buyers pay.";
    /// What a waiting order does.
    pub const LIMIT_NOTE: &str = "It waits until the mark price is yours or better, at any hour. \
        At a price the other side already gives, it fills now.";
    /// What a sale risks.
    pub const RISK_NOTE: &str = "Selling an option you don't hold can lose far more than it takes \
        in. At the liquidation price the exchange closes it and the whole margin is gone.";
    /// What settles it, and what Practice can't do while it is not running.
    pub const AWAY_NOTE: &str = "At expiry Practice settles it at what Delta Exchange says it \
        paid. Waiting orders and liquidation count only while FlintTrade is running.";
    /// Why Live has no button.
    pub const LIVE_NOTE: &str = "Crypto options are in Practice only for now. This widget sends \
        nothing to Delta Exchange.";

    /// `BTC 90,000 call, 31 Jan`.
    #[must_use]
    pub fn named(coin: &str, strike: &str, call: bool, day: &str) -> String {
        format!(
            "{coin} {strike} {}, {day}",
            if call { "call" } else { "put" }
        )
    }
    /// The coin's price now.
    #[must_use]
    pub fn now(coin: &str) -> String {
        format!("{coin} now")
    }
    /// When a day's options settle, `at` with its time zone.
    #[must_use]
    pub fn settles(at: &str) -> String {
        format!("Settles {at}.")
    }
    /// A volatility in the list: `45.2%`.
    #[must_use]
    pub fn percent(value: &str) -> String {
        format!("{value}%")
    }
}

/// The Crypto widget: perpetual futures at Delta Exchange.
pub mod crypto {
    /// The desk is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to see crypto prices";
    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// The prices are being read.
    pub const READING: &str = "Reading Delta Exchange's prices";
    /// Not now.
    pub const LATER: &str = "Delta Exchange can't be reached just now";
    /// What to do.
    pub const LATER_DETAIL: &str = "Check the internet connection, then try again.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine can't tell";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";
    /// Nothing trades.
    pub const NONE: &str = "No contract trades just now";
    /// Why.
    pub const NONE_DETAIL: &str = "Delta Exchange may be down for maintenance.";
    /// Back to the list.
    pub const BACK: &str = "All contracts";
    /// The rest of a long list.
    pub const ALL: &str = "Show all";
    /// The column of contracts.
    pub const CONTRACT: &str = "Contract";
    /// The column of prices.
    pub const PRICE: &str = "Price";
    /// The column of what was traded.
    pub const TRADED: &str = "Traded, 24h";
    /// The column of a held contract's profit or loss.
    pub const PNL: &str = "P&L";
    /// What the widget is for, at the list's foot.
    pub const LIST_NOTE: &str = "Perpetual futures: they never expire and trade every day, all \
        night. Prices are in dollars. Your account is in rupees, and Delta Exchange counts a \
        dollar as ₹85, whatever the bank's rate.";
    /// The held contracts.
    pub const HELD: &str = "You hold in Practice";
    /// What they were opened at.
    pub const OPENED_AT: &str = "Opened at";
    /// What is blocked for them.
    pub const AT_STAKE: &str = "Margin at stake";
    /// The price that ends them.
    pub const ENDS_AT: &str = "Liquidated at";
    /// None does.
    pub const NEVER_ENDS: &str = "At no price";
    /// Ends them.
    pub const CLOSE: &str = "Close all of it";
    /// The heading of the order.
    pub const ORDER: &str = "Leverage and size";
    /// The box for the count.
    pub const CONTRACTS: &str = "Contracts";
    /// The count is not one.
    pub const NOT_A_COUNT: &str = "Type a whole number, 1 or more.";
    /// Buys.
    pub const BUY: &str = "Buy";
    /// Sells.
    pub const SELL: &str = "Sell";
    /// An order is on its way.
    pub const SENDING: &str = "Placing";
    /// The heading of what the order comes to.
    pub const FIGURES: &str = "What it comes to";
    /// What the contracts are worth.
    pub const WORTH: &str = "Worth";
    /// The margin.
    pub const MARGIN: &str = "Margin blocked";
    /// The price that ends it when bought.
    pub const ENDS_LONG: &str = "Bought: liquidated at";
    /// The same when sold.
    pub const ENDS_SHORT: &str = "Sold: liquidated at";
    /// The fees.
    pub const FEES: &str = "Fees, in and out";
    /// What the fees hold.
    pub const FEES_DETAIL: &str = "with GST";
    /// From which price a purchase makes money.
    pub const EVEN_LONG: &str = "Bought: even at";
    /// From which a sale does.
    pub const EVEN_SHORT: &str = "Sold: even at";
    /// What that counts.
    pub const EVEN_DETAIL: &str = "once both fees are paid";
    /// The next funding.
    pub const FUNDING: &str = "Next funding";
    /// The funding of a day.
    pub const FUNDING_DAY: &str = "Funding in a day";
    /// At what rate.
    pub const FUNDING_DAY_DETAIL: &str = "at this rate";
    /// Not known.
    pub const NOT_GIVEN: &str = "Not given";
    /// The last day's heading.
    pub const DAY: &str = "Last 24 hours";
    /// The highest price.
    pub const HIGH: &str = "Highest";
    /// The lowest.
    pub const LOW: &str = "Lowest";
    /// An order at the price now.
    pub const MARKET: &str = "Market";
    /// One at a price or better.
    pub const LIMIT: &str = "Limit";
    /// One that goes at market once a price is reached.
    pub const STOP: &str = "Stop";
    /// The box for the price.
    pub const AT: &str = "Price of one coin, in dollars";
    /// The price is not one.
    pub const NOT_A_PRICE: &str = "Type a price above 0.";
    /// What a limit order does.
    pub const LIMIT_NOTE: &str = "It waits until the price is yours or better, at any hour, and \
        fills at your price. At a price the market already gives, it fills now.";
    /// What a stop does.
    pub const STOP_NOTE: &str = "It waits, then goes at the market price once yours is reached, \
        which can be a little worse. A buy stop goes above the price now, a sell stop below it.";
    /// It would close what is held.
    pub const CLOSES_NOTE: &str = "On the other side of what you hold, up to that many contracts, \
        it only closes and never opens anything new.";
    /// The orders that wait.
    pub const WAITING: &str = "Waiting orders";
    /// The column of orders.
    pub const WAITS: &str = "Order";
    /// The column of their prices.
    pub const WAITS_AT: &str = "Price";
    /// The notice's word on an order that waits.
    pub const RESTING: &str = "It waits in the Practice account until the price reaches it, for \
        as long as FlintTrade is running.";
    /// The gate's word on a price of none.
    pub const REFUSED_PRICE: &str = "The price must be above 0.";
    /// What Practice does with the press.
    pub const PRACTICE_NOTE: &str = "An opposite order first closes what you hold. Leverage \
        counts only for what an order opens.";
    /// What a market order does.
    pub const MARKET_NOTE: &str = "Practice fills it now, at the price shown.";
    /// Why Live has no button.
    pub const LIVE_NOTE: &str = "Crypto futures are in Practice only for now. This widget sends \
        nothing to Delta Exchange.";
    /// No mode yet.
    pub const NO_MODE_NOTE: &str = "Choose Practice at the top to try it.";
    /// Above the size the exchange takes at its least margin.
    pub const BIG_NOTE: &str = "Delta Exchange asks for more margin on a position this large. \
        Practice doesn't count that.";
    /// What liquidation is.
    pub const RISK_NOTE: &str = "At the liquidation price the exchange closes the position and \
        the whole margin is gone. Funding goes between buyers and sellers, not to the exchange, \
        and its rate changes each time.";
    /// What Practice can't do while it is not running.
    pub const AWAY_NOTE: &str = "Practice fills waiting orders and counts funding and \
        liquidation only while FlintTrade is running.";
    /// The gate's word on an order in Live.
    pub const REFUSED_LIVE: &str = "Crypto is in Practice only for now.";
    /// The gate's word on a count of none.
    pub const REFUSED_COUNT: &str = "The number of contracts must be 1 or more.";

    /// The state of the order that ended a position whose margin was gone.
    pub const LIQUIDATED: &str = "Liquidated";
    /// The notice of it.
    pub const LIQUIDATED_NOTICE: &str = "Practice position liquidated";

    /// When the prices were read.
    #[must_use]
    pub fn read_at(at: &str) -> String {
        format!("Delta Exchange, at {at}.")
    }
    /// What the notice says of the position that is gone.
    #[must_use]
    pub fn was_liquidated(count: &str, symbol: &str, bought: bool) -> String {
        format!(
            "{} of {symbol}: the price reached the liquidation price, so Practice closed them. \
             The margin on them is gone.",
            holding(count, bought)
        )
    }
    /// Under the big price.
    #[must_use]
    pub fn one_is(coins: &str, coin: &str, rupees: &str) -> String {
        format!("One contract is {coins} {coin}, worth {rupees}.")
    }
    /// `+1.2% in 24 hours`.
    #[must_use]
    pub fn in_a_day(change: &str) -> String {
        format!("{change}% in 24 hours")
    }
    /// The held contracts and their direction.
    #[must_use]
    pub fn holding(count: &str, bought: bool) -> String {
        format!("{count} {}", if bought { "bought" } else { "sold" })
    }
    /// `10x`.
    #[must_use]
    pub fn times(leverage: u32) -> String {
        format!("{leverage}x")
    }
    /// How far a price is.
    #[must_use]
    pub fn away(percent: &str) -> String {
        format!("{percent}% away")
    }
    /// The coins under the box.
    #[must_use]
    pub fn is_coins(coins: &str, coin: &str) -> String {
        format!("{coins} {coin}")
    }
    /// The little a high leverage forgives.
    #[must_use]
    pub fn thin(leverage: u32, percent: &str) -> String {
        format!("At {leverage}x, a move of {percent}% against you takes the whole margin.")
    }
    /// Who pays at a funding, and what.
    #[must_use]
    pub fn funding(rupees: &str, buyers_pay: bool) -> String {
        let who = if buyers_pay { "Buyer" } else { "Seller" };
        format!("{who} pays {rupees}")
    }
    /// When it is, and its rate.
    #[must_use]
    pub fn funding_at(at: &str, percent: &str) -> String {
        format!("{at}, {percent}%")
    }
    /// The order in a notice: `Buy 5 BTCUSD at $91,750.00, 10x.`
    #[must_use]
    pub fn order(
        side: &str,
        count: &str,
        symbol: &str,
        price: &str,
        leverage: Option<u32>,
    ) -> String {
        let times = leverage.map_or_else(String::new, |leverage| format!(", {leverage}x"));
        format!("{side} {count} {symbol} at {price}{times}.")
    }
    /// A stop's price in a notice, after `at`.
    #[must_use]
    pub fn stop_at(price: &str) -> String {
        format!("market once {price} is reached")
    }
    /// A waiting order: `Buy 5`.
    #[must_use]
    pub fn waits(side: &str, count: &str) -> String {
        format!("{side} {count}")
    }
    /// Its kind, under it: `Limit, BTCUSD`.
    #[must_use]
    pub fn waits_as(kind: &str, symbol: Option<&str>) -> String {
        symbol.map_or_else(|| kind.to_owned(), |symbol| format!("{kind}, {symbol}"))
    }
    /// What the typed price makes a contract worth.
    #[must_use]
    pub fn at_rupees(rupees: &str) -> String {
        format!("{rupees} a contract")
    }
    /// What the price moves to for each side, when the typed one is between
    /// two steps.
    #[must_use]
    pub fn moved(step: &str, buy: &str, sell: &str) -> String {
        format!("Prices move in steps of {step}: a buy goes at {buy}, a sale at {sell}.")
    }
}

/// Words for the order ladder.
pub mod ladder {
    /// The switch that lets one press place an order.
    pub const ONE_PRESS: &str = "One-press orders";
    /// While it is off.
    pub const OFF: &str = "Turn on one-press orders to buy or sell with a press on a price.";
    /// While it is on.
    pub const ON: &str = "A press left of a price buys at it, right of it sells. It goes at once.";
    /// In no mode, or signed out.
    pub const NO_MODE: &str = "Choose Practice in the top bar to place orders.";
    /// The user's own orders: a column's heading.
    pub const YOURS: &str = "Yours";
    /// Units bid: a column's heading.
    pub const BUYERS: &str = "Buyers";
    /// Units offered: a column's heading.
    pub const SELLERS: &str = "Sellers";
    /// How much one row spans.
    pub const ROW: &str = "Row";
    /// Brings the price back to the middle.
    pub const CENTRE: &str = "Centre";
    /// The price is not known yet.
    pub const NO_PRICE: &str = "Waiting for a live price.";
    /// The price step is not known.
    pub const NO_STEP: &str =
        "The step this contract's prices move in is not known, so its prices can't be listed.";

    /// What a press buys at: `Buy 2 lots at ₹24,000.05`.
    #[must_use]
    pub fn buy_at(count: &str, price: &str) -> String {
        format!("Buy {count} at {price}")
    }

    /// What a press sells at.
    #[must_use]
    pub fn sell_at(count: &str, price: &str) -> String {
        format!("Sell {count} at {price}")
    }

    /// What a press on the user's own buys does.
    #[must_use]
    pub fn cancel_buys(price: &str) -> String {
        format!("Cancel your buys at {price}")
    }

    /// What a press on the user's own sells does.
    #[must_use]
    pub fn cancel_sells(price: &str) -> String {
        format!("Cancel your sells at {price}")
    }

    /// Cancels every resting order in this instrument: `Cancel all 3`.
    #[must_use]
    pub fn cancel_all(count: usize) -> String {
        if count == 1 {
            "Cancel 1 order".to_owned()
        } else {
            format!("Cancel all {count} orders")
        }
    }

    /// The user's orders above and below the rows.
    #[must_use]
    pub fn outside(count: usize) -> String {
        if count == 1 {
            "1 of your orders is outside these prices.".to_owned()
        } else {
            format!("{count} of your orders are outside these prices.")
        }
    }

    /// Nothing is held of the instrument shown.
    pub const NONE_HELD: &str = "No open position.";

    /// Units that are no whole number of lots: `40 units`.
    #[must_use]
    pub fn units(count: &str) -> String {
        format!("{count} units")
    }

    /// What is held: `You hold 2 lots at ₹24,010.50`.
    #[must_use]
    pub fn hold(count: &str, price: &str) -> String {
        format!("You hold {count} at {price}")
    }

    /// What is sold first.
    #[must_use]
    pub fn sold(count: &str, price: &str) -> String {
        format!("You sold {count} at {price}")
    }
}

/// Words for orders placed from a chart.
pub mod chart_orders {
    /// Live has none.
    pub const PRACTICE_ONLY: &str = "Orders from the chart are for Practice only.";
    /// The chart shows something with no contract the engine named.
    pub const NO_CONTRACT: &str = "This can't be traded from the chart.";
    /// The price step is not known.
    pub const NO_STEP: &str =
        "The step this contract's prices move in is not known, so no order can be placed here.";
    /// One lot or share fewer: a button's name.
    pub const FEWER: &str = "Fewer";
    /// One more.
    pub const MORE: &str = "More";

    const fn side(buy: bool) -> &'static str {
        if buy { "Buy" } else { "Sell" }
    }

    /// The menu's heading.
    #[must_use]
    pub fn title(price: &str) -> String {
        format!("Practice order at {price}, intraday")
    }

    /// Places a limit: `Buy 2 lots at ₹24,000.05, limit`.
    #[must_use]
    pub fn limit(buy: bool, count: &str, price: &str) -> String {
        format!("{} {count} at {price}, limit", side(buy))
    }

    /// Places a stop: `Sell 2 lots if it falls to ₹23,900.00, stop`.
    #[must_use]
    pub fn stop(buy: bool, count: &str, price: &str) -> String {
        let moves = if buy { "rises" } else { "falls" };
        format!("{} {count} if it {moves} to {price}, stop", side(buy))
    }

    /// Cancels a waiting order: `Cancel buy of 1 lot at ₹24,000.05`.
    #[must_use]
    pub fn cancel(buy: bool, count: &str, price: &str) -> String {
        let side = if buy { "buy" } else { "sell" };
        format!("Cancel {side} of {count} at {price}")
    }

    /// A waiting order's line: `Buy 1 lot, limit`.
    #[must_use]
    pub fn waits(buy: bool, count: &str, stop: bool) -> String {
        let kind = if stop { "stop" } else { "limit" };
        format!("{} {count}, {kind}", side(buy))
    }

    /// A position's line, at its average price: `Holding 2 lots`.
    #[must_use]
    pub fn held(long: bool, count: &str) -> String {
        if long {
            format!("Holding {count}")
        } else {
            format!("Sold {count}")
        }
    }
}

/// Words for the Order in parts widget.
pub mod parts {
    /// The whole order: a box's label, for shares.
    pub const TOTAL_SHARES: &str = "Shares in all";
    /// The whole order: a box's label, for lots.
    pub const TOTAL_LOTS: &str = "Lots in all";
    /// The size of one part: a box's label.
    pub const EACH: &str = "In each part";
    /// The wait between two parts: a box's label.
    pub const WAIT: &str = "Seconds between parts";
    /// The user's own limit: a box's label.
    pub const LIMIT: &str = "Limit price";
    /// Each part at the market's price of its moment.
    pub const AT_MARKET: &str = "Market price";
    /// Every part at the user's own limit.
    pub const AT_LIMIT: &str = "My limit";
    /// Under a box: not a whole number above 0.
    pub const NOT_A_COUNT: &str = "Type a whole number.";
    /// The part is no smaller than the order.
    pub const ONE_PART: &str = "Make each part smaller than the whole order.";

    /// There are more parts than an order may have.
    #[must_use]
    pub fn too_many(most: u32) -> String {
        format!("That is more than {most} parts. Make each part larger.")
    }

    /// A part is larger than one order may be.
    #[must_use]
    pub fn too_large(most: u32) -> String {
        format!("One order takes {most} at most.")
    }

    /// The wait is none, or too long.
    #[must_use]
    pub fn not_a_wait(most: u32) -> String {
        format!("Type 1 to {most} seconds.")
    }

    /// What will happen: `5 parts: 4 of 100 shares and a last one of 50 shares.`
    #[must_use]
    pub fn plan(count: u32, each: &str, rest: Option<&str>) -> String {
        match rest {
            Some(rest) => format!(
                "{count} parts: {} of {each} and a last one of {rest}.",
                count - 1
            ),
            None => format!("{count} parts of {each}."),
        }
    }

    /// How long the parts take: `The last goes 2 minutes after the first.`
    #[must_use]
    pub fn takes(long: &str) -> String {
        format!("The last goes {long} after the first.")
    }

    /// A length of time: `45 seconds`, `2 minutes`, `2 min 30 sec`, `1 hr 5 min`.
    #[must_use]
    pub fn long(seconds: u64) -> String {
        let (hours, minutes, left) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
        match (hours, minutes, left) {
            (0, 0, 1) => "1 second".to_owned(),
            (0, 0, _) => format!("{left} seconds"),
            (0, 1, 0) => "1 minute".to_owned(),
            (0, _, 0) => format!("{minutes} minutes"),
            (0, _, _) => format!("{minutes} min {left} sec"),
            _ => format!("{hours} hr {minutes} min"),
        }
    }

    /// The button: `BUY 450 shares in 5 parts`.
    #[must_use]
    pub fn send(side: &str, count: &str, parts: u32) -> String {
        format!("{side} {count} in {parts} parts")
    }

    /// Asked once more before the first part goes.
    #[must_use]
    pub fn sure(side: &str, count: &str, symbol: &str, account: &str) -> String {
        format!("{side} {count} of {symbol} in {account}? The first part goes at once.")
    }

    /// The Practice account, in that question.
    pub const PRACTICE: &str = "Practice";
    /// Sends the first part.
    pub const START: &str = "Start";
    /// Puts the question away.
    pub const NOT_NOW: &str = "Not now";
    /// Sends no more parts.
    pub const STOP: &str = "Stop";
    /// How it works.
    pub const HOW: &str = "Each part goes on its own, through every check an order passes. A part \
        that is refused stops the rest. The parts go only while this widget is open.";
    /// How they count in Practice.
    pub const COUNTS_ONCE: &str = "In Practice they count as one order for your trading limits.";
    /// How they count in Live.
    pub const COUNTS_EACH: &str = "In Live each part counts as an order of its own, so the wait \
        between orders and the day's count hold for every one.";
    /// In no mode, or signed out.
    pub const NO_MODE: &str = "Choose Practice in the top bar to place orders.";

    /// How far it has come: `2 of 5 parts placed`.
    #[must_use]
    pub fn placed(placed: usize, count: u32) -> String {
        format!("{placed} of {count} parts placed")
    }

    /// What is on its way: `BUY 450 shares of RELIANCE`.
    #[must_use]
    pub fn order(side: &str, count: &str, symbol: &str) -> String {
        format!("{side} {count} of {symbol}")
    }

    /// When the next part goes.
    #[must_use]
    pub fn next_in(long: &str) -> String {
        format!("The next part goes in {long}.")
    }

    /// A part is on its way.
    pub const SENDING: &str = "Sending a part.";
    /// All parts went.
    pub const DONE: &str = "All the parts were placed.";
    /// The user stopped it.
    pub const STOPPED: &str = "You stopped it. No more parts go.";
    /// A part was refused.
    pub const REFUSED: &str = "A part was refused, so the rest were not sent.";
    /// The answer to a part never came.
    pub const UNKNOWN: &str = "It is not known whether the last part was placed, so the rest were \
        not sent. Check your orders.";
    /// The mode or the account changed.
    pub const CHANGED: &str = "The mode or the account changed, so the rest were not sent.";
    /// The widget was closed.
    pub const CLOSED: &str = "The widget was closed, so the rest were not sent.";
    /// A table column: when a part went.
    pub const TIME: &str = "Time";
    /// A table column: how much it was for.
    pub const SIZE: &str = "Size";
    /// A table column: what became of it.
    pub const RESULT: &str = "Result";
    /// What was sent last, over its table.
    pub const LAST: &str = "Last order in parts";
}

/// Words the voice reads in place of short forms, and Settings' for it.
pub mod voice {
    /// `BUY`.
    pub const BUY: &str = "Buy";
    /// `SELL`.
    pub const SELL: &str = "Sell";
    /// `CE`.
    pub const CALL: &str = "call";
    /// `PE`.
    pub const PUT: &str = "put";
    /// `FUT`.
    pub const FUTURE: &str = "future";
    /// `MIS`.
    pub const INTRADAY: &str = "intraday";
    /// `NRML`.
    pub const CARRY_FORWARD: &str = "carry forward";
    /// `CNC`.
    pub const DELIVERY: &str = "delivery";
    /// `P&L`.
    pub const PROFIT_AND_LOSS: &str = "profit and loss";
    /// `%`, after the figure.
    pub const PERCENT: &str = " percent";
    /// A minus sign.
    pub const MINUS: &str = "minus";
    /// `₹`, after the figure.
    pub const RUPEES: &str = "rupees";

    /// The settings' heading.
    pub const HEADING: &str = "Read aloud";
    /// Nothing is read.
    pub const OFF: &str = "Off";
    /// What shows a notice is read.
    pub const NOTICES: &str = "Notices";
    /// Those and saved scans' matches.
    pub const EVERYTHING: &str = "Notices and scan matches";
    /// What it does.
    pub const DETAIL: &str = "This computer's own voice reads your orders, refusals and safety \
        notices. Nothing is sent anywhere. While the desk is locked it says only that there is \
        a notice.";
    /// The button that tries it.
    pub const TRY: &str = "Hear the voice";
    /// What it says then.
    pub const SAMPLE: &str = "BUY 65 NIFTY FUT at ₹24,305.40. Order filled.";
    /// No voice was found.
    pub const UNAVAILABLE: &str = "The desk found no voice on this computer. On Linux it uses \
        spd-say or espeak-ng.";
    /// Said for any notice while the desk is locked.
    pub const LOCKED: &str = "There is a notice on the desk.";
}

/// Words for the Order flow widget: what was bought and sold at each price.
pub mod flow {
    /// The desk is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to see the order flow";
    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// The desk has no price for it.
    pub const NO_PRICES: &str = "No live prices for this one";
    /// Why.
    pub const NO_PRICES_DETAIL: &str = "Order flow is counted from live prices. Sign in to your \
        broker in Settings, Brokers.";
    /// Nothing was counted yet.
    pub const WAITING: &str = "The count starts with the next price";
    /// Why.
    pub const WAITING_DETAIL: &str = "It runs while the market is open and this widget, Depth or \
        the Order ladder shows the instrument.";
    /// Not now.
    pub const LATER: &str = "The engine doesn't answer just now";
    /// What to do.
    pub const LATER_DETAIL: &str = "It is asked again every few seconds.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine doesn't count order flow";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// What traded at each price.
    pub const BY_PRICE: &str = "By price";
    /// Trade by trade.
    pub const TRADES: &str = "Trades";
    /// The five levels over time.
    pub const WAITING_ORDERS: &str = "Waiting orders";
    /// Bought at the offer.
    pub const BOUGHT: &str = "Bought";
    /// Sold at the bid.
    pub const SOLD: &str = "Sold";
    /// How many more were bought than sold.
    pub const DIFFERENCE: &str = "Diff";
    /// The same since the count began.
    pub const SO_FAR: &str = "So far";
    /// The trades' columns.
    pub const TIME: &str = "Time";
    /// The price.
    pub const PRICE: &str = "Price";
    /// The size, in shares.
    pub const SHARES: &str = "Shares";
    /// The size, in lots.
    pub const LOTS: &str = "Lots";
    /// Who was in the hurry.
    pub const SIDE: &str = "Side";
    /// Nothing tells who.
    pub const UNSURE: &str = "Not sure";
    /// How the figures by price are read.
    pub const HOW_BY_PRICE: &str = "Left: sold at the bid. Right: bought at the offer. The ringed \
        cell traded the most in its column.";
    /// How the levels are read.
    pub const HOW_LEVELS: &str = "Green: units bid. Red: units offered. The stronger the shade, \
        the more. The five best prices of each side, as they last stood in every 10 seconds.";
    /// How a trade is read.
    pub const HOW_TRADES: &str = "One row is all that traded between two prices, at the later one.";
    /// Nobody tells who bought.
    pub const ESTIMATE: &str = "An estimate: the broker sends prices and the day's volume, not \
        each trade. A price at the offer counts as bought, one at the bid as sold.";

    /// The stretch of time in a column.
    #[must_use]
    pub fn minutes(count: u8) -> String {
        format!("{count} min")
    }

    /// Since when.
    #[must_use]
    pub fn since(time: &str) -> String {
        format!("Counted since {time} today.")
    }

    /// What traded unseen.
    #[must_use]
    pub fn missed(size: &str) -> String {
        format!("{size} more traded while no price came in, and are not in these figures.")
    }

    /// What stands beside the difference: which side it is on, and both.
    #[must_use]
    pub fn split(difference: i64, bought: &str, sold: &str) -> String {
        let what = match difference {
            1.. => "More bought than sold",
            0 => "As much bought as sold",
            _ => "More sold than bought",
        };
        format!("{what}: {bought} bought, {sold} sold.")
    }
}

/// Words for the Arbitrage widget: a share bought and its future sold.
pub mod arbitrage {
    /// The desk is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to see the gaps";
    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// The table is being read.
    pub const READING: &str = "Reading shares and their futures";
    /// The prices need a broker account.
    pub const SIGN_IN: &str = "Sign in to Upstox to see the gaps";
    /// Where.
    pub const SIGN_IN_DETAIL: &str = "The prices come from your Upstox account. Sign in to it in \
        Settings, Brokers.";
    /// Not now.
    pub const LATER: &str = "The prices can't be read just now";
    /// What to do.
    pub const LATER_DETAIL: &str = "Check the internet connection, then try again.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine can't tell";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";
    /// No futures of that expiry trade.
    pub const NONE: &str = "No gaps to show";
    /// Why.
    pub const NONE_DETAIL: &str = "No share and its future of this expiry traded on that day.";
    /// Back to the table.
    pub const BACK: &str = "All shares";
    /// The rest of a long table.
    pub const ALL: &str = "Show all";
    /// The column of shares.
    pub const SHARE: &str = "Share";
    /// The column of gaps, for one lot.
    pub const GAP: &str = "Gap a lot";
    /// The column of what is left, for one lot.
    pub const LEFT: &str = "Left";
    /// What the widget is for, at the table's foot.
    pub const LIST_NOTE: &str = "Buy the share, sell its future, and hold both until it expires: \
        the two prices meet that day, wherever they go before. Left is the gap less charges and \
        the interest your money would have earned. The % a year is before that interest.";
    /// The held pairs.
    pub const HELD: &str = "You hold in Practice";
    /// How many of them.
    pub const UNITS: &str = "Shares";
    /// The share's price.
    pub const BUY_AT: &str = "Buy the share at";
    /// The future's.
    pub const SELL_AT: &str = "Sell the future at";
    /// The units of both.
    pub const LOT: &str = "One lot";
    /// What the shares cost.
    pub const MONEY: &str = "The shares cost";
    /// The gap.
    pub const GAP_LINE: &str = "Gap between them";
    /// The charges.
    pub const CHARGES: &str = "Charges, all four trades";
    /// The interest given up.
    pub const INTEREST: &str = "Interest given up";
    /// The day both end.
    pub const UNTIL: &str = "Hold until";
    /// The figures' heading.
    pub const FIGURES: &str = "For one lot";
    /// The prices are the last ones traded at.
    pub const LAST_PRICES: &str = "Nobody stands to buy the future or sell the share right now, \
        so these are the last prices. They can be from different times.";
    /// The broker's part is not known.
    pub const NO_BROKERAGE: &str = "Your broker's own charges are not all published, so some are \
        not counted here.";
    /// The heading of what happens to the share before the end.
    pub const EX_DAYS: &str = "Before then";
    /// What an ex-day does to the gap.
    pub const EX_NOTE: &str = "You get what is paid if you hold the shares before that day. A \
        future is usually priced lower for it, so the gap can look smaller than it is.";
    /// Places both.
    pub const OPEN: &str = "Buy the shares, sell the future";
    /// Closes both.
    pub const CLOSE: &str = "Close both";
    /// Both orders are on their way.
    pub const SENDING: &str = "Placing both";
    /// The engine has not named the contracts yet.
    pub const PREPARING: &str = "Getting both prices ready.";
    /// The desk trades the nearest future only.
    pub const OTHER_MONTH: &str = "The desk trades the nearest future only. This one is for \
        looking.";
    /// The held future is not the nearest one.
    pub const CLOSE_ELSEWHERE: &str = "This future is not the nearest one. Close it in Positions.";
    /// What Practice does with the press.
    pub const PRACTICE_NOTE: &str = "Practice places both or neither. It needs the shares' cost and \
        the future's margin.";
    /// Why Live has no button.
    pub const LIVE_NOTE: &str = "FlintTrade places both at once in Practice only. A broker can \
        fill one and not the other, and then you hold one side alone.";
    /// No mode yet.
    pub const NO_MODE_NOTE: &str = "Choose Practice at the top to try it.";
    /// What it takes, and what can go wrong.
    pub const RISK_NOTE: &str = "Selling the future blocks margin on top of the shares' cost. If \
        the price rises, the future's loss is taken from your cash every day, though the shares \
        gain as much. At the end the future is settled in shares: you hand over the ones you hold.";
    /// Both filled.
    pub const OPENED: &str = "Both placed in Practice";
    /// Both closed.
    pub const CLOSED: &str = "Both closed in Practice";
    /// Neither placed.
    pub const NOT_PLACED: &str = "Neither order placed";
    /// No answer.
    pub const UNKNOWN: &str = "Both orders not confirmed";
    /// Under [`UNKNOWN`].
    pub const UNKNOWN_DETAIL: &str = "No clear answer came. Check Practice positions before you \
        try again.";
    /// The journal's word for the leg that was not refused itself.
    pub const OTHER_REFUSED: &str = "Not placed, because the other of the two was refused.";

    /// When the prices were read, and the interest counted.
    #[must_use]
    pub fn read_at(at: &str, percent: &str, from: &str) -> String {
        format!("Prices at {at}. Interest at {percent}% a year, a government bill's on {from}.")
    }
    /// The prices are of an earlier day.
    #[must_use]
    pub fn read_on(day: &str, percent: &str, from: &str) -> String {
        format!("Prices of {day}. Interest at {percent}% a year, a government bill's on {from}.")
    }
    /// `12.4% a year`.
    #[must_use]
    pub fn a_year(percent: &str) -> String {
        format!("{percent}% a year")
    }
    /// Under the big figure.
    #[must_use]
    pub fn left_words(percent: &str) -> String {
        format!("left for one lot. Before the interest, {percent}% a year.")
    }
    /// `500 shares`.
    #[must_use]
    pub fn shares(count: &str) -> String {
        format!("{count} shares")
    }
    /// The day, and how far off it is.
    #[must_use]
    pub fn until(day: &str, days: u32) -> String {
        if days == 1 {
            format!("{day}, tomorrow")
        } else {
            format!("{day}, {days} days")
        }
    }
    /// The shares not shown.
    #[must_use]
    pub fn left_out(count: u64) -> String {
        match count {
            1 => "1 share is not shown: it or its future did not trade that day.".to_owned(),
            count => format!(
                "{count} shares are not shown: they or their futures did not trade that day."
            ),
        }
    }
    /// What became of both orders for `symbol`.
    #[must_use]
    pub fn placed(symbol: &str, shares: &str, open: bool) -> String {
        if open {
            format!("{symbol}: {shares} shares bought and its future sold.")
        } else {
            format!("{symbol}: {shares} shares sold and its future bought back.")
        }
    }
}

/// The Market widget: how the whole market stands, and what funds do.
pub mod market {
    use time::Date;

    use crate::en_in;
    use crate::market::{Breadth, IndexOf, Who};

    /// The desk is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to see the market";
    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// How the shares and the sectors stand.
    pub const TAB_TODAY: &str = "Market";
    /// What the funds bought and sold.
    pub const TAB_FUNDS: &str = "Funds";
    /// Who holds the open futures and options.
    pub const TAB_OPEN: &str = "Futures and options held";
    /// It is being read.
    pub const READING: &str = "Reading the market";
    /// How long that takes.
    pub const READING_DETAIL: &str = "The first time in a day can take some seconds.";
    /// Not now.
    pub const LATER: &str = "Can't be read just now";
    /// What to do.
    pub const LATER_DETAIL: &str = "Upstox and NSE gave no answer. Try again in a minute.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine can't tell";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";

    /// `Live at 10:32`.
    #[must_use]
    pub fn live_at(time: &str) -> String {
        format!("Live at {time}")
    }
    /// Live, and the time is not given.
    pub const LIVE: &str = "Live";
    /// `At the close of 29 Dec 2026. Sign in to Upstox for live figures.`
    #[must_use]
    pub fn at_close(day: Date, why: Option<&str>) -> String {
        let why = match why {
            Some("sign_in") => "Sign in to an Upstox account for live figures.",
            Some("busy") => "Upstox is busy, so this is not live.",
            _ => "Upstox gives no live figures now.",
        };
        format!("At the close of {}. {why}", en_in::date(day))
    }

    /// Shares above the close before.
    pub const UP: &str = "Rising";
    /// Shares below it.
    pub const DOWN: &str = "Falling";
    /// Shares at it.
    pub const SAME: &str = "Unchanged";
    /// Shares at the highest of a year.
    pub const YEAR_HIGHS: &str = "At a year's high";
    /// Shares at the lowest.
    pub const YEAR_LOWS: &str = "At a year's low";
    /// India VIX.
    pub const VIX: &str = "India VIX";
    /// Of every share counted.
    #[must_use]
    pub fn of_all(breadth: &Breadth) -> String {
        let all = breadth.up + breadth.down + breadth.same;
        format!("of {} shares", en_in::quantity(all.into()))
    }
    /// What India VIX is.
    pub const VIX_NOTE: &str = "India VIX is how much NIFTY's options expect it to swing over the \
        next 30 days, as a yearly percentage.";
    /// `12 shares are left out: ...`
    #[must_use]
    pub fn left_out(count: u32) -> String {
        let are = if count == 1 {
            "1 share is"
        } else {
            return format!(
                "{} shares are left out: they did not trade, or were split or the like that day.",
                en_in::quantity(count.into())
            );
        };
        format!("{are} left out: it did not trade, or was split or the like that day.")
    }
    /// The engine's words for what could not be had.
    #[must_use]
    pub fn lacks(code: &str) -> Option<&'static str> {
        match code {
            "indices" => Some("The indices could not be read just now."),
            "year_range" => Some("The year's highs and lows could not be read in full."),
            "corporate_actions" => Some(
                "NSE's list of splits and bonuses could not be read, so a split share may count \
                 as falling.",
            ),
            _ => None,
        }
    }
    /// The heading over indices of one kind.
    #[must_use]
    pub const fn heading(of: IndexOf) -> &'static str {
        match of {
            IndexOf::Market => "Indices",
            IndexOf::Vix => VIX,
            IndexOf::Sector => "Sectors, the strongest first",
        }
    }
    /// Columns: the index, its level and its change.
    pub const INDEX: &str = "Index";
    /// Its level.
    pub const LEVEL: &str = "Level";
    /// Its change.
    pub const CHANGE: &str = "Change";

    /// An index by NSE's `name`, in full words.
    #[must_use]
    pub fn index(name: &str) -> &str {
        match name {
            "Nifty 50" => "NIFTY 50",
            "Nifty Next 50" => "NIFTY Next 50",
            "NIFTY MIDCAP 100" => "Midcap 100",
            "NIFTY SMLCAP 100" => "Smallcap 100",
            "Nifty 500" => "NIFTY 500",
            "Nifty Bank" => "Banks",
            "Nifty Fin Service" => "Financial services",
            "Nifty PSU Bank" => "Government banks",
            "Nifty Pvt Bank" => "Private banks",
            "Nifty IT" => "IT",
            "Nifty Auto" => "Cars and vehicles",
            "Nifty Pharma" => "Medicines",
            "NIFTY HEALTHCARE" => "Healthcare",
            "Nifty FMCG" => "Everyday goods",
            "NIFTY CONSR DURBL" => "Home goods",
            "Nifty Metal" => "Metals",
            "NIFTY OIL AND GAS" => "Oil and gas",
            "Nifty Energy" => "Energy",
            "Nifty Infra" => "Infrastructure",
            "Nifty Realty" => "Property",
            "Nifty Chemicals" => "Chemicals",
            "Nifty Media" => "Media",
            other => other,
        }
    }

    // The funds.
    /// Foreign funds.
    pub const FOREIGN: &str = "Foreign funds";
    /// Indian funds.
    pub const INDIAN: &str = "Indian funds";
    /// A day.
    pub const DAY: &str = "Day";
    /// The tile's line: `net on 29 Dec, in ₹ crore`.
    #[must_use]
    pub fn net_on(day: Date) -> String {
        format!("₹ crore net, {}", en_in::day_month(day))
    }
    /// `bought 10,000, sold 12,000`.
    #[must_use]
    pub fn both_sides(bought: &str, sold: &str) -> String {
        format!("bought {bought}, sold {sold}")
    }
    /// Over the days.
    pub const FUND_DAYS: &str = "Shares bought less sold, in ₹ crore";
    /// A month.
    pub const MONTH: &str = "Month";
    /// Over the months.
    pub const FUND_MONTHS: &str = "The same by month, in ₹ crore";
    /// How many days a month's sum is of.
    #[must_use]
    pub fn over_days(days: usize) -> String {
        format!("over {days} {}", if days == 1 { "day" } else { "days" })
    }
    /// The days shown are saved ones, up to `newest`.
    #[must_use]
    pub fn saved_until(newest: &str, sign_in: bool) -> String {
        let why = if sign_in {
            "Sign in to an Upstox account for newer ones."
        } else {
            "Newer ones could not be read from Upstox."
        };
        format!("The newest saved day is {newest}. {why}")
    }
    /// What they are.
    pub const FUNDS_NOTE: &str = "Foreign funds are FII and FPI, and Indian funds are DII: mutual \
        funds, insurers and banks. The figures are each day's first ones, from Upstox. Upstox \
        gives about the last 45 days, and FlintTrade saves each day it reads on this computer, \
        so the list grows.";
    /// The days need Upstox.
    pub const FUNDS_SIGN_IN: &str = "What funds bought and sold needs Upstox";
    /// How to.
    pub const FUNDS_SIGN_IN_DETAIL: &str = "Sign in to an Upstox account under Settings, Brokers. \
        Who holds futures and options works without one.";
    /// Nothing was told.
    pub const NO_FUND_DAYS: &str = "No days given yet";
    /// Why.
    pub const NO_FUND_DAYS_DETAIL: &str = "The figures come in the evening of a trading day.";

    // Who holds what.
    /// A kind of trader.
    #[must_use]
    pub const fn who(who: Who) -> &'static str {
        match who {
            Who::Client => "Clients",
            Who::Indian => INDIAN,
            Who::Foreign => FOREIGN,
            Who::Pro => "Brokers themselves",
        }
    }
    /// The kind's column.
    pub const WHO: &str = "Who";
    /// On indices.
    pub const ON_INDICES: &str = "On indices, contracts bought less sold";
    /// On shares.
    pub const ON_SHARES: &str = "On shares, contracts bought less sold";
    /// Futures.
    pub const FUTURES: &str = "Futures";
    /// Calls.
    pub const CALLS: &str = "Calls";
    /// Puts.
    pub const PUTS: &str = "Puts";
    /// The tile: how much of the foreign funds' index futures is bought.
    pub const FOREIGN_LONG: &str = "Foreign funds' index futures";
    /// What that figure is.
    pub const PART_BOUGHT: &str = "of them are bought";
    /// `+1,200 on the day`.
    #[must_use]
    pub fn on_the_day(change: &str) -> String {
        format!("{change} on the day")
    }
    /// `At the end of 29 Dec 2026`.
    #[must_use]
    pub fn at_end(day: Date) -> String {
        format!("At the end of {}", en_in::date(day))
    }
    /// How to read it.
    pub const OPEN_NOTE: &str = "A minus means more contracts are sold than bought. Clients are \
        people and companies trading through a broker. A fund may hold these against its shares, so \
        they are not always a view on the market. From NSE's daily file.";
    /// NSE's file is not in.
    pub const NO_OPEN: &str = "NSE's file is not in";
    /// When it comes.
    pub const NO_OPEN_DETAIL: &str =
        "NSE makes it in the evening of a trading day. Try again later.";
}

/// The News widget.
pub mod news {
    /// The desk is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to see news";
    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// Shares held and watched.
    pub const MINE: &str = "My shares";
    /// The share on the link colour.
    pub const THIS: &str = "This share";
    /// It is being read.
    pub const READING: &str = "Reading the news";
    /// News needs Upstox.
    pub const SIGN_IN: &str = "News needs Upstox";
    /// How to.
    pub const SIGN_IN_DETAIL: &str = "The news comes from Upstox. Sign in to an Upstox account \
        under Settings, Brokers.";
    /// Not now.
    pub const LATER: &str = "Can't be read just now";
    /// What to do.
    pub const LATER_DETAIL: &str = "Try again in a minute.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine can't tell";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";
    /// No share is held or watched.
    pub const NO_SHARES: &str = "No shares to read news of";
    /// Where they come from.
    pub const NO_SHARES_DETAIL: &str = "Shares you hold and NSE shares on your watchlists show \
        here.";
    /// The link colour has no share.
    pub const NO_SHARE: &str = "No NSE share on this colour";
    /// What to do.
    pub const NO_SHARE_DETAIL: &str = "Pick a share in a watchlist or a chart of the same colour. \
        An index has no news here.";
    /// Upstox has no story.
    pub const NONE: &str = "No news of these shares";
    /// Why.
    pub const NONE_DETAIL: &str = "Upstox gives the stories of the last days only.";
    /// Whose words they are.
    #[must_use]
    pub fn from(source: &str) -> String {
        format!(
            "From {source}. FlintTrade does not check the stories. A press opens one in your \
             browser."
        )
    }
    /// `News of 120 of your 140 shares.`
    #[must_use]
    pub fn some_of(read: usize, all: usize) -> String {
        format!("News of {read} of your {all} shares.")
    }
}

/// Words for the Dates widget: ex-days, results days and IPOs.
pub mod dates {
    use flinttrade_core::Decimal;
    use time::Date;

    use crate::en_in;

    /// The desk is not signed in.
    pub const NEEDS_ENGINE: &str = "Sign in to see what is coming";
    /// Where.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine in Settings, System.";
    /// Dividends, splits and the like.
    pub const TAB_ACTIONS: &str = "Ex-days";
    /// Results days.
    pub const TAB_RESULTS: &str = "Results";
    /// IPOs.
    pub const TAB_IPOS: &str = "IPOs";
    /// Shares held and watched.
    pub const MINE: &str = "My shares";
    /// Every company.
    pub const ALL: &str = "All of NSE";
    /// The files are being read.
    pub const READING: &str = "Reading NSE's daily files";
    /// How long that takes.
    pub const READING_DETAIL: &str = "The first time takes some seconds. After that they are kept \
        on this computer.";
    /// The IPOs are being read.
    pub const READING_IPOS: &str = "Reading the IPOs";
    /// Not now.
    pub const LATER: &str = "Can't be read just now";
    /// What to do.
    pub const LATER_DETAIL: &str = "Try again in a minute.";
    /// Not by this engine.
    pub const NEVER: &str = "This engine can't tell";
    /// What to do.
    pub const NEVER_DETAIL: &str = "It may be older than this desk. Update FlintTrade, then try \
        again.";
    /// IPOs need Upstox.
    pub const SIGN_IN: &str = "Sign in to Upstox to see IPOs";
    /// Why.
    pub const SIGN_IN_DETAIL: &str = "The list comes from Upstox, with an account that is signed \
        in.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";
    /// Nothing for the shares held and watched.
    pub const NONE_MINE: &str = "Nothing coming for your shares";
    /// Where they come from.
    pub const NONE_MINE_DETAIL: &str = "Shares you hold and shares on your watchlists show here.";
    /// Nothing at all.
    pub const NONE_ALL: &str = "Nothing told yet";
    /// Where it would come from.
    pub const NONE_ALL_DETAIL: &str = "NSE's files of the last month name no day coming.";
    /// The share's column.
    pub const SHARE: &str = "Share";
    /// The last day to buy.
    pub const BUY_BY: &str = "Buy by";
    /// What the shares held get.
    pub const YOU_GET: &str = "You get";
    /// The results day.
    pub const DAY: &str = "Day";
    /// The last day is today.
    pub const TODAY: &str = "Today";
    /// It is over.
    pub const TOO_LATE: &str = "Too late";
    /// Under a dividend's amount.
    pub const BEFORE_TAX: &str = "before tax";
    /// Under a count of shares.
    pub const IN_ALL: &str = "in all";
    /// How to read the ex-days.
    pub const ACTIONS_NOTE: &str = "Buy by that day's close, and keep the share overnight, to get \
        it. The share usually opens lower on the ex-day by about what it gives.";
    /// How to read the results days.
    pub const RESULTS_NOTE: &str = "The day of the board meeting for results. NSE lists it some \
        days before.";
    /// IPOs with bids now.
    pub const OPEN: &str = "Open now";
    /// Those to come.
    pub const UPCOMING: &str = "Coming";
    /// Bids are over.
    pub const CLOSED: &str = "Closed, not listed yet";
    /// They trade.
    pub const LISTED: &str = "Listed";
    /// None at a stage.
    pub const NO_IPOS: &str = "None.";
    /// The company's column.
    pub const COMPANY: &str = "Company";
    /// The price band's column.
    pub const PRICE: &str = "Price";
    /// The bids' days.
    pub const BIDS: &str = "Bids";
    /// The exchanges' main list.
    pub const MAIN: &str = "Main board";
    /// The one for small companies.
    pub const SME: &str = "SME board";
    /// Not told yet.
    pub const NOT_TOLD: &str = "Not told yet";
    /// Back to the list.
    pub const BACK: &str = "All IPOs";
    /// One IPO's lines.
    pub const SIZE: &str = "Issue size";
    /// Shares in a lot.
    pub const LOT: &str = "Lot";
    /// The least bid.
    pub const LEAST: &str = "Smallest bid";
    /// How many times over.
    pub const ASKED: &str = "Asked for";
    /// Shares are given out.
    pub const ALLOTTED: &str = "Allotment";
    /// Money goes back.
    pub const REFUNDS: &str = "Refunds start";
    /// Trading starts.
    pub const LISTS: &str = "Listing";
    /// What it listed at.
    pub const LISTING_PRICE: &str = "Listed at";
    /// Where.
    pub const EXCHANGES: &str = "Exchanges";
    /// What is not here.
    pub const IPO_NOTE: &str = "From Upstox. FlintTrade shows no unofficial price before a share \
        lists, and can't apply for you: do that with your broker or bank.";

    /// `ex-day 31 Dec`.
    #[must_use]
    pub fn ex_day(day: Date) -> String {
        format!("ex-day {}", en_in::day_month(day))
    }

    /// `Before 4 Jan`.
    #[must_use]
    pub fn before(day: Date) -> String {
        format!("Before {}", en_in::day_month(day))
    }

    /// `What you get is for the shares held in Upstox ••••01.`
    #[must_use]
    pub fn held_at(account: &str) -> String {
        format!("What you get is for the shares held in {account}.")
    }

    /// `140 more after these.`
    #[must_use]
    pub fn more(count: usize) -> String {
        format!("{count} more after these.")
    }

    /// `₹1,200.50 crore`.
    #[must_use]
    pub fn crore(amount: Decimal) -> String {
        format!("{} crore", en_in::rupees(amount, 2))
    }

    /// `₹95 to ₹100`, or the one price.
    #[must_use]
    pub fn band(lowest: Option<Decimal>, highest: Option<Decimal>) -> Option<String> {
        let rupees = |amount: Decimal| {
            let places = if amount.normalize().scale() == 0 {
                0
            } else {
                2
            };
            en_in::rupees(amount, places)
        };
        match (lowest, highest) {
            (Some(low), Some(high)) if low != high => {
                Some(format!("{} to {}", rupees(low), rupees(high)))
            }
            (one, other) => other.or(one).map(rupees),
        }
    }

    /// The price and the bids' days, one over the other.
    pub const PRICE_AND_BIDS: &str = "Price and bids";
    /// Which list it goes on.
    pub const BOARD: &str = "Board";

    /// `Bonus shares, 1 becomes 2`; short, for a narrow column.
    #[must_use]
    pub fn turns(title: &str, before: Decimal, after: Decimal) -> String {
        let (before, after) = (before.normalize(), after.normalize());
        let word = if before == Decimal::ONE {
            "becomes"
        } else {
            "become"
        };
        format!("{title}, {before} {word} {after}")
    }

    /// `Registrar: R Limited.`
    #[must_use]
    pub fn registrar(name: &str) -> String {
        format!("Registrar: {}.", name.trim_end_matches('.'))
    }

    /// `NSE and BSE`, from `NSE,BSE`.
    #[must_use]
    pub fn exchanges(given: &str) -> String {
        given
            .split(',')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// `28 Dec to 30 Dec`.
    #[must_use]
    pub fn bid_days(from: &str, to: &str) -> String {
        format!("{from} to {to}")
    }

    /// `150 shares`.
    #[must_use]
    pub fn shares(count: &str) -> String {
        format!("{count} shares")
    }

    /// `1.27 times`.
    #[must_use]
    pub fn times(over: Decimal) -> String {
        format!("{} times", en_in::number(over, 2))
    }

    /// `150 shares, ₹15,000`.
    #[must_use]
    pub fn least(shares: &str, cost: Option<Decimal>) -> String {
        cost.map_or_else(
            || format!("{shares} shares"),
            |cost| format!("{shares} shares, {}", en_in::rupees(cost, 0)),
        )
    }
}

/// Words for the Company widget: a share's results, events and delivery.
pub mod company {
    use crate::en_in;
    use flinttrade_core::Decimal;
    use time::Date;

    // Its tabs.
    /// Its results.
    pub const TAB_RESULTS: &str = "Results";
    /// What is coming and what happened.
    pub const TAB_EVENTS: &str = "Events";
    /// How much was delivered.
    pub const TAB_DELIVERY: &str = "Delivery";
    /// How far it moves when results come.
    pub const TAB_MOVES: &str = "Moves";
    /// Who owns it.
    pub const TAB_OWNERS: &str = "Owners";

    // Who owns it.
    /// The kinds of owner, as [`crate::company::OwnersQuarter::shares`] is.
    pub const OWNERS: [&str; 5] = [
        "Promoters",
        "Foreign funds",
        "Mutual funds",
        "Other Indian funds",
        "Public",
    ];
    /// The newest quarter.
    #[must_use]
    pub fn owned_at(period: &str) -> String {
        format!("At the end of {period}")
    }
    /// `+0.4 on the quarter before`, in percentage points.
    #[must_use]
    pub fn on_quarter_before(points: Decimal) -> String {
        format!("{} on the quarter before", en_in::signed(points, 2))
    }
    /// Over the quarters.
    pub const OWNERS_BEFORE: &str = "By quarter, in % of the shares";
    /// How to read them.
    pub const OWNERS_NOTE: &str = "Companies report this after each quarter. Promoters are the \
        people or companies who started or control it. From Upstox.";
    /// No Upstox account is signed in.
    pub const OWNERS_SIGN_IN: &str = "Owners need Upstox";
    /// How to.
    pub const OWNERS_SIGN_IN_DETAIL: &str = "Who owns a company comes from Upstox. Sign in to an \
        Upstox account under Settings, Brokers.";
    /// The source has none.
    pub const NO_OWNERS: &str = "No owners given for this share";
    /// Why.
    pub const NO_OWNERS_DETAIL: &str = "Funds and trusts have none, and Upstox may not have a small \
        company's.";

    // How far it moves when results come.
    /// The day the next results are planned for.
    #[must_use]
    pub fn next_results(day: Date) -> String {
        format!("Results on {}", en_in::date(day))
    }
    /// No such day is known.
    pub const NO_NEXT: &str = "No results day told yet";
    /// Under it.
    pub const NO_NEXT_DETAIL: &str = "NSE lists the board meeting for results some days before it. \
        This looks through the last month's lists.";
    /// Under the day.
    pub const NEXT_DETAIL: &str = "The day of the board meeting. Results often come after the \
        market closes, so the price can move the next day.";
    /// How far its options are priced to move it.
    pub const PRICED: &str = "Options price in";
    /// The day they end.
    #[must_use]
    pub fn priced_by(day: Date) -> String {
        format!("either way by {}", en_in::day_month(day))
    }
    /// The middle of its past moves.
    pub const USUAL_MOVE: &str = "Usual on results";
    /// How many it is the middle of.
    #[must_use]
    pub fn middle_of(count: usize) -> String {
        if count == 1 {
            "only one known".to_owned()
        } else {
            format!("the middle of the last {count}")
        }
    }
    /// The largest of them.
    pub const LARGEST_MOVE: &str = "Largest";
    /// It has no options.
    pub const NO_OPTIONS: &str = "This share has no options on NSE, so there is no expected move to \
        show beside its past ones.";
    /// Its options have no price yet.
    pub const NOT_PRICED: &str = "The move its options price in shows once the call and the put at \
        the money have a price.";
    /// No expiry listed ends after the results.
    pub const NO_EXPIRY: &str = "No listed expiry ends after the results day.";
    /// Over the past days.
    pub const PAST_MOVES: &str = "On past results days";
    /// The day results came.
    pub const RESULTS_DAY: &str = "Results came";
    /// Its move on that day.
    pub const THAT_DAY: &str = "That day";
    /// Its move on the next.
    pub const NEXT_DAY: &str = "Next day";
    /// Over both.
    pub const BOTH_DAYS: &str = "Both";
    /// While they are looked for.
    #[must_use]
    pub fn looking(done: usize, of: usize) -> String {
        format!("Looking for past results days in NSE's files: {done} of {of} months read.")
    }
    /// The first time takes long.
    pub const LOOKING_DETAIL: &str = "The first time can take some minutes. After that the files \
        are kept on this computer, for every share.";
    /// None was found.
    pub const NONE_FOUND: &str = "NSE's files of the last year name no day this company sent its \
        results in.";
    /// Some files could not be read.
    pub const SOME_UNREAD: &str = "Some of NSE's files could not be read, so a results day may be \
        missing.";
    /// The prices could not be read.
    pub const NO_CLOSES: &str = "The share's past prices could not be read now.";
    /// How they are worked out.
    pub const MOVES_NOTE: &str = "From close to close. What options price in is the cost of the \
        call and the put at the money, as a part of the share's price. It covers every day until \
        they end, not the results alone, and it says nothing of which way.";

    // Why there is nothing to show.
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in to the engine";
    /// How to.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to see a company's \
        results, dividends and delivery.";
    /// An index is chosen.
    pub const PICK: &str = "Pick a share";
    /// How to.
    pub const PICK_DETAIL: &str = "Type its code above, or choose one in a watchlist or a chart on \
        this widget's link colour. An index has no company to show.";
    /// While the first answer is on its way.
    pub const READING: &str = "Reading…";
    /// While NSE's files are on their way.
    pub const READING_FILES: &str = "Reading NSE's daily files…";
    /// Why it takes long.
    pub const READING_FILES_DETAIL: &str = "The first time can take up to a minute. After that \
        they are kept on this computer.";
    /// No Upstox account is signed in.
    pub const RESULTS_SIGN_IN: &str = "Results need Upstox";
    /// How to.
    pub const RESULTS_SIGN_IN_DETAIL: &str = "The figures come from Upstox. Sign in to an Upstox \
        account under Settings, Brokers. Events and delivery work without one.";
    /// The source has none.
    pub const NO_RESULTS: &str = "No results for this share";
    /// Why.
    pub const NO_RESULTS_DETAIL: &str = "Upstox gives no figures for it. Funds and newly listed \
        companies often have none.";
    /// It could not be read now.
    pub const LATER: &str = "Couldn't read this now";
    /// What to do.
    pub const LATER_DETAIL: &str = "The source is busy or not answering.";
    /// Asks again.
    pub const AGAIN: &str = "Try again";
    /// This session or engine can't.
    pub const NEVER: &str = "This can't be read here";
    /// Why.
    pub const NEVER_DETAIL: &str = "Your sign-in or this version of FlintTrade doesn't allow it.";
    /// A share on BSE.
    pub const NSE_ONLY: &str = "For NSE shares only";
    /// Why.
    pub const NSE_ONLY_DETAIL: &str = "These figures come from NSE's files. Pick the same company \
        on NSE to see them.";

    // What the exchange says of it.
    /// Before its price band.
    pub const BAND: &str = "Price band";
    /// It has no fixed one.
    pub const NO_BAND: &str = "No fixed price band";
    /// Before the step its price moves in.
    pub const STEP: &str = "Price step";
    /// It is under no measure.
    pub const NOT_WATCHED: &str = "Not under surveillance";
    /// Over the measures.
    pub const WATCHED: &str = "Under NSE surveillance";
    /// What that means.
    pub const WATCHED_DETAIL: &str = "Orders in it can need more margin, up to the full price, \
        and its price band can be narrower. Your broker may refuse some orders.";
    /// It settles by delivery only.
    pub const DELIVERY_ONLY: &str = "Delivery only: it can't be bought and sold on the same day.";
    /// Graded surveillance.
    pub const GSM: &str = "Graded surveillance (GSM)";
    /// Long-term additional surveillance.
    pub const LONG_TERM_ASM: &str = "Long-term additional surveillance (ASM)";
    /// Short-term additional surveillance.
    pub const SHORT_TERM_ASM: &str = "Short-term additional surveillance (ASM)";
    /// Enhanced surveillance.
    pub const ESM: &str = "Enhanced surveillance (ESM)";
    /// Insolvency.
    pub const INSOLVENCY: &str = "Insolvency case";
    /// Its first step.
    pub const INSOLVENCY_ANNOUNCED: &str = "Insolvency case announced";

    /// `RELIANCE on NSE`.
    #[must_use]
    pub fn code_on(symbol: &str, exchange: &str) -> String {
        format!("{symbol} on {exchange}")
    }

    /// `Graded surveillance (GSM), stage 2`.
    #[must_use]
    pub fn at_stage(name: &str, stage: u8) -> String {
        format!("{name}, stage {stage}")
    }

    /// `Price band 20%`.
    #[must_use]
    pub fn band(percent: u32) -> String {
        format!("{BAND} {percent}%")
    }

    /// `Price step ₹0.05`.
    #[must_use]
    pub fn step(step: Decimal) -> String {
        format!("{STEP} {}", en_in::rupees(step, 2))
    }

    // Results.
    /// By three months.
    pub const QUARTERS: &str = "Quarters";
    /// By financial year.
    pub const YEARS: &str = "Years";
    /// The period's column.
    pub const PERIOD: &str = "Period to";
    /// Sales.
    pub const REVENUE: &str = "Revenue";
    /// Profit from the business.
    pub const OPERATING: &str = "Operating profit";
    /// What was left.
    pub const NET: &str = "Net profit";
    /// Net profit against a year earlier.
    pub const GROWN: &str = "On a year ago";
    /// What the figures are in and cover.
    pub const RESULTS_NOTE: &str = "₹ crore, from Upstox. Consolidated: the company with its \
        subsidiaries.";
    /// A figure that was not given.
    pub const NOT_GIVEN: &str = "not given";

    /// `+12.5% on a year ago`.
    #[must_use]
    pub fn on_a_year_ago(percent: Decimal) -> String {
        format!("{}% on a year ago", en_in::signed(percent, 1))
    }

    /// Over the latest period: `Latest, to Sep 2026`.
    #[must_use]
    pub fn latest(period: &str) -> String {
        format!("Latest, to {period}")
    }

    // Events.
    /// Still to come.
    pub const COMING: &str = "Coming up";
    /// Nothing is.
    pub const NOTHING_COMING: &str = "Nothing announced in the last month.";
    /// Already happened.
    pub const PAST: &str = "Past month";
    /// With no day.
    pub const UNDATED: &str = "No date given";
    /// What NSE changed.
    pub const REPLACED: &str = "Changed or taken back by NSE";
    /// How to read it.
    pub const REPLACED_DETAIL: &str = "Don't count these with the ones above.";
    /// An event's column.
    pub const WHAT: &str = "What";
    /// An event's day.
    pub const DAY: &str = "Day";
    /// Where they come from.
    pub const EVENTS_NOTE: &str = "From NSE's daily files of the last month. For a dividend, split \
        or bonus the day is the ex-day: buy before it to get it.";
    /// A company's action of another kind.
    pub const ACTION: &str = "Company action";
    /// A board meeting.
    pub const MEETING: &str = "Board meeting";
    /// One for results.
    pub const MEETING_FOR_RESULTS: &str = "Board meeting for results";
    /// Results were sent in.
    pub const RESULTS_SENT: &str = "Results sent in";
    /// Between two things an action does.
    pub const AND: &str = " and ";
    /// Between the parts of an event's line.
    pub const JOIN: &str = ", ";

    /// What an action does, by the engine's code.
    #[must_use]
    pub fn does(code: &str) -> Option<&'static str> {
        Some(match code {
            "dividend" => "Dividend",
            "distribution" => "Payout",
            "split" => "Split",
            "consolidation" => "Shares merged into fewer",
            "bonus" => "Bonus shares",
            "rights" => "Rights issue",
            "buy_back" => "Buy-back",
            "capital_reduction" => "Capital reduction",
            "restructure" => "Merger or demerger",
            "shareholders_meeting" => "Shareholders' meeting",
            _ => return None,
        })
    }

    /// `₹5.00 a share`.
    #[must_use]
    pub fn pays(amount: Decimal) -> String {
        let places = amount.normalize().scale().max(2);
        format!("{} a share", en_in::rupees(amount, places))
    }

    /// `2 shares become 10`.
    #[must_use]
    pub fn become_shares(before: Decimal, after: Decimal) -> String {
        let (before, after) = (before.normalize(), after.normalize());
        if before == Decimal::ONE {
            format!("1 share becomes {after}")
        } else {
            format!("{before} shares become {after}")
        }
    }

    /// `record day 10 Dec 2026`.
    #[must_use]
    pub fn record_day(day: Date) -> String {
        format!("record day {}", en_in::date(day))
    }

    /// `moved from 18 Jan 2027`.
    #[must_use]
    pub fn moved_from(day: Date) -> String {
        format!("moved from {}", en_in::date(day))
    }

    // Delivery.
    /// The latest day's.
    pub const DELIVERED: &str = "Delivered";
    /// Shares traded.
    pub const TRADED: &str = "Traded";
    /// Of the whole month.
    pub const MONTH: &str = "Past month";
    /// What it means.
    pub const DELIVERY_NOTE: &str = "The part of a day's trading that was delivered to buyers, not \
        closed the same day. From NSE's daily files.";
    /// It did not trade.
    pub const NO_TRADES: &str = "No trading in the last month";
    /// Of which series.
    pub const NO_TRADES_DETAIL: &str = "NSE's files of the last month don't have this share.";

    /// `Files not in yet: 29 Dec.`
    #[must_use]
    pub fn missing_days(days: &str) -> String {
        format!("Files not in yet: {days}.")
    }

    /// `Files not in yet: 9 days.`
    #[must_use]
    pub fn missing_count(days: usize) -> String {
        format!("Files not in yet: {days} days.")
    }
}

/// Words for the morning brief: what a local AI model made of the day's
/// events and news. Nothing acts on it, and no words here say that it does.
pub mod brief {
    // The brief.
    /// Nothing that usually moves prices.
    pub const USUAL: &str = "Usual day";
    /// Something that may.
    pub const RAISED: &str = "Raised risk";
    /// Something that often does.
    pub const HIGH: &str = "High risk";
    /// Beside the risk.
    pub const RISK_DETAIL: &str = "How much today's events and news may move prices.";
    /// Over the stretches.
    pub const PAUSES: &str = "When it would wait before a new trade";
    /// There are none.
    pub const NO_PAUSES: &str = "It sees no reason to wait today.";
    /// The whole market.
    pub const MARKET: &str = "All shares";
    /// Over the strategies it would leave on.
    pub const PLAYBOOKS: &str = "Saved strategies it would leave on";
    /// Over what it was written from.
    pub const SOURCES: &str = "Written from";
    /// There was nothing.
    pub const NO_SOURCES: &str = "No planned events or news were found for these shares.";
    /// Under every brief.
    pub const NOTE: &str = "An AI wrote this from the news, and it can be wrong. It is for you to \
        read: FlintTrade does not act on it, and your strategies and orders run as before.";
    /// Between two names.
    pub const JOIN: &str = ", ";

    /// `09:30 to 15:30`.
    #[must_use]
    pub fn from_until(from: &str, until: &str) -> String {
        format!("{from} to {until}")
    }

    /// `Written by qwen, 30 Dec 2026, 08:50 IST`.
    #[must_use]
    pub fn written(model: &str, at: &str) -> String {
        format!("Written by {model}, {at}")
    }

    // What FlintTrade could not find out.
    /// The list of rate decisions and the like ends before the day.
    pub const NO_CALENDAR: &str = "FlintTrade's list of rate decisions, the budget and other \
        economic news doesn't reach this day. Check those yourself.";
    /// Some of NSE's files could not be read.
    pub const NO_EVENTS: &str = "Not all of NSE's files could be read, so a board meeting or an \
        ex-date may be missing.";
    /// No Upstox account is signed in.
    pub const NEWS_SIGN_IN: &str = "There is no news in it: the news comes from Upstox. Sign in to \
        an Upstox account under Settings, Brokers.";
    /// Upstox did not give the news.
    pub const NO_NEWS: &str = "There is no news in it: Upstox is busy or not answering.";

    /// What the lack of `code` means, by the engine's code.
    #[must_use]
    pub fn missing(code: &str) -> Option<&'static str> {
        Some(match code {
            "economic_calendar" => NO_CALENDAR,
            "company_events" => NO_EVENTS,
            "news_sign_in" => NEWS_SIGN_IN,
            "news_busy" | "news" => NO_NEWS,
            _ => return None,
        })
    }

    // Writing one.
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in to the engine";
    /// How to.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to have a brief written.";
    /// Before the first one of a day.
    pub const NONE_YET: &str = "No brief for today yet";
    /// What it does.
    pub const NONE_YET_DETAIL: &str = "An AI model on your own computer can read today's planned \
        events and the news on your shares, and sum them up before you trade.";
    /// Over the choice of shares.
    pub const NEW: &str = "Write a new one";
    /// Over the choice for the first one.
    pub const SHARES_OF: &str = "Shares to read about";
    /// The list has no shares.
    pub const NO_SHARES: &str = "This watchlist has no NSE shares, so the brief covers only the \
        day's index expiries.";
    /// Gathers the events and news; nothing leaves the computer for a model.
    pub const GATHER: &str = "Gather today's news";
    /// While it does.
    pub const GATHERING: &str = "Gathering today's events and news…";
    /// Why it takes long.
    pub const GATHERING_DETAIL: &str = "The first time can take up to a minute.";
    /// Over what would be sent.
    pub const SENT: &str = "What will be sent";
    /// Shows the text itself.
    pub const FULL_TEXT: &str = "Show the full text";
    /// Goes back to the choice of shares.
    pub const BACK: &str = "Change the shares";
    /// While the model writes.
    pub const CHECKING: &str = "Checking the answer…";
    /// The model ran out of room.
    pub const CUT: &str = "The model ran out of room before it finished. Load it with a longer \
        context in Unsloth Studio, or pick a shorter watchlist.";
    /// It is too late for today.
    pub const CLOSED: &str = "A brief can be written on a weekday, until the market closes at \
        15:30.";
    /// Another question was written since.
    pub const OLD: &str = "This news is out of date now. Gather it again.";
    /// A share is not listed.
    pub const NOT_LISTED: &str = "NSE doesn't list one of these shares any more. Take it off the \
        watchlist, or pick another one.";
    /// The answer can't be used.
    pub const NOT_USABLE: &str = "The model's answer can't be used, so nothing was kept. Try a \
        larger model.";
    /// It could not be done now.
    pub const LATER: &str = "This couldn't be done now. Try again in a minute.";
    /// This session or engine can't.
    pub const NEVER: &str = "Your sign-in or this version of FlintTrade can't write a brief.";

    /// `12 shares of Morning.`
    #[must_use]
    pub fn shares_of(count: usize, list: &str) -> String {
        if count == 1 {
            format!("1 share of {list}.")
        } else {
            format!("{count} shares of {list}.")
        }
    }

    /// `The first 30 of 42 shares of Morning.`
    #[must_use]
    pub fn first_of(most: usize, count: usize, list: &str) -> String {
        format!("The first {most} of {count} shares of {list}.")
    }

    /// The model's answer can't be used, with the engine's reason.
    #[must_use]
    pub fn not_usable(why: &str) -> String {
        format!(
            "The model's answer can't be used ({why}), so nothing was kept. Try a larger model."
        )
    }

    /// Where it goes and what goes with it.
    #[must_use]
    pub fn sent_to(address: &str) -> String {
        format!(
            "FlintTrade sends this to Unsloth Studio at {address}, with the names of your saved \
             strategies. The model gets no tools and can't place orders."
        )
    }

    /// Where it goes when the person chose an AI for the news.
    #[must_use]
    pub fn sent_to_reader(model: &str, provider: &str) -> String {
        format!(
            "FlintTrade sends this to {model} at {provider}, the AI you chose for the news, with \
             the names of your saved strategies. The model gets no tools and can't place orders."
        )
    }

    /// Opens AI models in Settings.
    pub const OPEN_MODELS: &str = "Open AI models";

    /// While the model answers.
    #[must_use]
    pub fn writing(model: &str) -> String {
        format!("{model} is reading and writing the brief")
    }
}

/// Words for the Scanner widget: NSE's shares ranked by their live prices.
pub mod scanner {
    // Its lists.
    /// The day's change.
    pub const MOVERS: &str = "Movers";
    /// Up most.
    pub const GAINERS: &str = "Gainers";
    /// Down most.
    pub const LOSERS: &str = "Losers";
    /// The open against the previous close.
    pub const GAPS: &str = "Gaps";
    /// Opened above it.
    pub const GAP_UP: &str = "Opened up";
    /// Opened below it.
    pub const GAP_DOWN: &str = "Opened down";
    /// More traded than usual.
    pub const VOLUME: &str = "Unusual volume";
    /// Rupees traded.
    pub const TURNOVER: &str = "Turnover";
    /// Near the day's high or low.
    pub const DAY_RANGE: &str = "Day's range";
    /// Its high.
    pub const NEAR_DAY_HIGH: &str = "Near day's high";
    /// Its low.
    pub const NEAR_DAY_LOW: &str = "Near day's low";
    /// Near the year's high or low.
    pub const YEAR_RANGE: &str = "Year's range";
    /// Its high.
    pub const NEAR_YEAR_HIGH: &str = "Near year's high";
    /// Its low.
    pub const NEAR_YEAR_LOW: &str = "Near year's low";

    // Its columns.
    /// The share.
    pub const SHARE: &str = "Share";
    /// The last price.
    pub const PRICE: &str = "Price";
    /// The day's change.
    pub const CHANGE: &str = "Change";
    /// Shares traded.
    pub const TRADED: &str = "Volume";
    /// The open against the previous close.
    pub const GAP: &str = "Gap";
    /// Today's volume against a usual whole day's.
    pub const USUAL_DAYS: &str = "Usual day";
    /// How far below the high.
    pub const BELOW_HIGH: &str = "Below high";
    /// How far above the low.
    pub const ABOVE_LOW: &str = "Above low";
    /// The price is the high or the low itself.
    pub const AT_IT: &str = "at it now";
    /// A figure that was not given.
    pub const NOT_GIVEN: &str = "not given";
    /// The price is the highest allowed today.
    pub const AT_UPPER: &str = "at upper limit";
    /// The price is the lowest allowed today.
    pub const AT_LOWER: &str = "at lower limit";

    // What narrows it.
    /// Only shares with futures and options.
    pub const DERIVATIVES: &str = "F&O shares only";
    /// Opens the filters.
    pub const FILTER: &str = "Filter";
    /// The lowest price's box.
    pub const LOWEST: &str = "Price from, ₹";
    /// The highest price's box.
    pub const HIGHEST: &str = "Price up to, ₹";
    /// The turnover's box.
    pub const LEAST: &str = "Traded from, ₹ crore";
    /// Uses what was typed.
    pub const APPLY: &str = "Apply";
    /// Drops the filters.
    pub const CLEAR: &str = "Clear";
    /// A box that holds no number.
    pub const BAD_NUMBER: &str = "Type a number, or leave it empty.";
    /// The highest price is below the lowest.
    pub const BAD_RANGE: &str = "This is below the lowest price.";
    /// Between two filters or counts.
    pub const JOIN: &str = ", ";
    /// Asks for more rows.
    pub const MORE: &str = "Show more";

    /// `from ₹100 to ₹500`.
    #[must_use]
    pub fn between(low: &str, high: &str) -> String {
        format!("from {low} to {high}")
    }

    /// `from ₹100`.
    #[must_use]
    pub fn from_price(low: &str) -> String {
        format!("from {low}")
    }

    /// `up to ₹500`.
    #[must_use]
    pub fn up_to(high: &str) -> String {
        format!("up to {high}")
    }

    /// `with at least 10.0 Cr traded`.
    #[must_use]
    pub fn traded_least(amount: &str) -> String {
        format!("with at least {amount} traded")
    }

    /// `Showing only shares from ₹100.`
    #[must_use]
    pub fn only(filters: &str) -> String {
        format!("Showing only shares {filters}.")
    }

    // What the list is.
    /// `Prices of 10:30:00 IST`.
    #[must_use]
    pub fn at_time(time: &str) -> String {
        format!("Prices of {time}")
    }

    /// `Prices of 29 Dec 2026, the last trading day`.
    #[must_use]
    pub fn of_day(day: &str) -> String {
        format!("Prices of {day}, the last trading day")
    }

    /// `1,200 did not trade`.
    #[must_use]
    pub fn untraded(count: &str) -> String {
        format!("{count} did not trade")
    }

    /// `3 without the figures for it, or with a split or bonus that day`.
    #[must_use]
    pub fn unknown(count: &str) -> String {
        format!("{count} without the figures for it, or with a split or bonus that day")
    }

    /// `40 by your filter`.
    #[must_use]
    pub fn filtered(count: &str) -> String {
        format!("{count} by your filter")
    }

    /// `Not ranked: 1,200 did not trade.`
    #[must_use]
    pub fn left_out(counts: &str) -> String {
        format!("Not ranked: {counts}.")
    }

    /// NSE's corporate actions could not be read.
    pub const NO_ACTIONS: &str = "NSE's list of splits and bonuses couldn't be read, so a share \
        that split today can look like a big fall.";
    /// NSE's year ranges could not be read.
    pub const NO_YEAR: &str = "NSE's highs and lows of the year couldn't be read, so this list \
        can't be made now.";
    /// NSE's daily volumes could not be read.
    pub const NO_USUAL: &str = "NSE's volumes of the past month couldn't be read, so this list \
        can't be made now.";

    /// What the lack of `code` means, by the engine's code.
    #[must_use]
    pub fn missing(code: &str) -> Option<&'static str> {
        Some(match code {
            "corporate_actions" => NO_ACTIONS,
            "year_range" => NO_YEAR,
            "usual_volume" => NO_USUAL,
            _ => return None,
        })
    }

    /// Under every list.
    pub const NOTE: &str = "NSE shares, from Upstox, read again every 15 seconds while the market \
        is open. Click a share to show it in the widgets of this one's colour. A list is not \
        advice.";
    /// Under the volume list.
    pub const VOLUME_NOTE: &str = "2.0× means twice as many shares traded today as on a usual \
        whole day of the past month.";

    // Why there is no list.
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in to the engine";
    /// How to.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to rank NSE's shares.";
    /// While the first list is on its way.
    pub const READING: &str = "Reading NSE's shares…";
    /// Why it takes long.
    pub const READING_DETAIL: &str = "The first list of a day can take some seconds.";
    /// While the usual volumes are worked out.
    pub const PREPARING: &str = "Working out a usual day…";
    /// Why it takes long.
    pub const PREPARING_DETAIL: &str = "NSE's volumes of the past month are being downloaded. \
        This can take a minute, once a day.";
    /// No Upstox account is signed in.
    pub const SIGN_IN: &str = "The scanner needs Upstox";
    /// How to.
    pub const SIGN_IN_DETAIL: &str = "The live prices of every NSE share come from Upstox. Sign in \
        to an Upstox account under Settings, Brokers.";
    /// It could not be read now.
    pub const LATER: &str = "Couldn't read the prices now";
    /// What happens.
    pub const LATER_DETAIL: &str = "Upstox or NSE is busy or not answering. This tries again by \
        itself.";
    /// A newer list could not be read.
    pub const STALE: &str = "Newer prices couldn't be read. This tries again by itself.";
    /// This session or engine can't.
    pub const NEVER: &str = "This can't be read here";
    /// Why.
    pub const NEVER_DETAIL: &str = "Your sign-in or this version of FlintTrade doesn't allow it.";
    /// The list is empty.
    pub const NOTHING: &str = "No shares in this list";
    /// Why.
    pub const NOTHING_DETAIL: &str = "None fits it at the moment.";
    /// Why, with a filter on.
    pub const NOTHING_FILTERED_DETAIL: &str = "None fits it and your filter at the moment.";
}

/// Words for the overnight risk widget.
pub mod overnight_gap {
    /// Bought, and held overnight.
    pub const BOUGHT: &str = "Holding";
    /// Sold, and held overnight.
    pub const SOLD: &str = "Short";
    /// The box for what the person can lose.
    pub const BEAR: &str = "Most you can lose, ₹";
    /// It holds no amount.
    pub const BAD_AMOUNT: &str = "Type an amount above zero.";
    /// Sized by the night one in twenty passed.
    pub const BY_BAD: &str = "One night in 20";
    /// Sized by the worst night read.
    pub const BY_WORST: &str = "The worst night";

    /// Beside the number of shares.
    #[must_use]
    pub fn at_most(loss: &str, percent: &str, falls: bool) -> String {
        let way = if falls { "lower" } else { "higher" };
        format!("shares lose about {loss} if it opens {percent} {way}")
    }
    /// The amount covers no share.
    pub const NOT_ONE: &str = "Not one share fits that amount.";
    /// No night went against the position that often.
    #[must_use]
    pub fn never_that_bad(nights: &str) -> String {
        format!(
            "In {nights} nights it seldom opened against you, so the usual bad night gives no \
             size. Choose the worst night."
        )
    }
    /// How many lots of its future that is.
    #[must_use]
    pub fn lots(lots: &str, lot: &str) -> String {
        format!("That covers {lots} lots of its future, at {lot} shares a lot.")
    }
    /// One lot is more than that.
    #[must_use]
    pub fn under_a_lot(lot: &str) -> String {
        format!("That is less than one lot of its future, which is {lot} shares.")
    }

    /// The price the figures are worked out at.
    pub const PRICE: &str = "Price";
    /// It is live.
    pub const PRICE_NOW: &str = "now";
    /// It is the last close read.
    #[must_use]
    pub fn price_of(day: &str) -> String {
        format!("close of {day}")
    }
    /// The middle night.
    pub const USUAL: &str = "Usual night";
    /// Which way.
    pub const EITHER_WAY: &str = "up or down";
    /// The bad one.
    pub const BAD: &str = "One night in 20";
    /// What it means.
    pub const OR_WORSE: &str = "or worse";
    /// The worst one.
    pub const WORST: &str = "Worst night";
    /// What its options are priced for.
    pub const EXPECTED: &str = "Options expect";
    /// By when, and how sure.
    pub const EXPECTED_MEANS: &str = "in a day, two days in three";

    /// How many nights were read.
    #[must_use]
    pub fn counted(nights: &str) -> String {
        format!("From the opening prices of the last {nights} trading days.")
    }
    /// Nights left out.
    #[must_use]
    pub fn odd(days: &str) -> String {
        format!(
            "Left out as they look like a split, a bonus or a demerger, not a loss: {days}. If \
             one was a real fall, the worst night is worse than shown."
        )
    }
    /// A stop does not help.
    pub const STOP_NOTE: &str = "A stop doesn't protect you here: after a jump it sells at the \
        opening price, not at its own. A worse night than any of these can come.";
    /// Shares can't be sold short overnight.
    pub const SOLD_NOTE: &str = "Shares can't be sold short overnight. This is for its future, \
        which trades in whole lots.";

    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in to the engine";
    /// How to.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to read past prices.";
    /// No share is chosen.
    pub const PICK: &str = "Choose a share";
    /// How to.
    pub const PICK_DETAIL: &str = "Type its code above to see how far it can jump overnight. On a \
        link colour, a click in a watchlist or the scanner of that colour works too.";
    /// While they are read.
    pub const READING: &str = "Reading its past prices…";
    /// Too few.
    pub const TOO_NEW: &str = "Too few days to say";
    /// Why.
    pub const TOO_NEW_DETAIL: &str = "It has traded for less than about three months, which is too \
        short to know a bad night.";
    /// They could not be read now.
    pub const LATER: &str = "Couldn't read its past prices now";
    /// What happens.
    pub const LATER_DETAIL: &str = "Their source is busy or not answering. This tries again by \
        itself.";
    /// They can't be read.
    pub const NEVER: &str = "No past prices for this share";
    /// Why.
    pub const NEVER_DETAIL: &str =
        "Their source doesn't know it, or your sign-in doesn't allow it.";
}

/// Words for the box a widget about one share asks for its code in.
pub mod share_box {
    /// In the empty box.
    pub const HINT: &str = "Type a share's code, such as TCS, and press Enter";
    /// It can't be one.
    pub const NOT_A_CODE: &str = "That is not a share's code.";
}

/// Words for Replay: a past day played again and traded in an account of
/// its own.
pub mod replay {
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in to the engine";
    /// How to.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to read past days.";
    /// The instrument has no contract yet.
    pub const NO_CONTRACT: &str = "Waiting for the contracts";
    /// Why.
    pub const NO_CONTRACT_DETAIL: &str = "The engine has not named this one yet. Connect Upstox in \
        Settings if it stays like this, or choose another.";
    /// While the days are read.
    pub const READING: &str = "Reading the past month\u{2026}";
    /// What takes long.
    pub const READING_DETAIL: &str = "The first time takes longer, as every minute is fetched.";
    /// They could not be read now.
    pub const LATER: &str = "Couldn't read the past days now";
    /// What happens.
    pub const LATER_DETAIL: &str = "Their source is busy or not answering. This tries again by \
        itself.";
    /// There are none.
    pub const NONE: &str = "No past days for this one";
    /// Why.
    pub const NONE_DETAIL: &str = "It did not trade in the month asked for, or its source doesn't \
        know it. Expired contracts can't be replayed.";

    /// The heading over the days.
    pub const PICK_DAY: &str = "Choose a day to replay";
    /// What a replay is.
    pub const WHAT: &str = "The day plays minute by minute, as if it were happening now. You \
        trade it with \u{20b9}10,00,000 that exists only here.";
    /// How it stays apart.
    pub const APART: &str = "Separate from your Practice account. Nothing goes to a broker, and \
        nothing is kept when you close it.";
    /// A day on which contracts on it expired.
    pub const EXPIRY_DAY: &str = "Expiry day";
    /// The box for an older day.
    pub const OLDER: &str = "An older day";
    /// How one is written.
    pub const DAY_HINT: &str = "2026-12-28";
    /// The button beside it.
    pub const SHOW_DAY: &str = "Show that month";
    /// It is no day.
    pub const NOT_A_DAY: &str = "Type a past day as year-month-day, such as 2026-12-28.";

    /// Starts the clock.
    pub const PLAY: &str = "Play";
    /// Stops it.
    pub const PAUSE: &str = "Pause";
    /// Shows one more minute.
    pub const NEXT: &str = "Next minute";
    /// The heading over the speeds.
    pub const SPEED: &str = "Minutes a second";
    /// One minute takes one.
    pub const REAL: &str = "Real time";
    /// The box for a time to play on to.
    pub const PLAY_TO: &str = "Play on to";
    /// How one is written.
    pub const TIME_HINT: &str = "10:30";
    /// The button beside it.
    pub const GO: &str = "Go";
    /// It is no time.
    pub const NOT_A_TIME: &str = "Type a later time of the day, such as 10:30.";
    /// How far the day is.
    #[must_use]
    pub fn through(shown: &str, all: &str) -> String {
        format!("minute {shown} of {all}")
    }

    /// What the day came to, after charges.
    pub const RESULT: &str = "after charges";
    /// Nothing is held.
    pub const FLAT: &str = "Nothing held";
    /// The tile of what is held.
    pub const HELD: &str = "Held";
    /// What is held: `Bought 65 at 24,010.00`.
    #[must_use]
    pub fn held(bought: bool, units: &str) -> String {
        format!("{} {units}", if bought { "Bought" } else { "Sold" })
    }
    /// At which price.
    #[must_use]
    pub fn at(price: &str) -> String {
        format!("at {price}")
    }
    /// The tile of the open part.
    pub const OPEN: &str = "Open P&L";
    /// The tile of the charges.
    pub const CHARGES: &str = "Charges";
    /// They are worked out, not billed.
    pub const ESTIMATED: &str = "estimated";
    /// The tile of the money left.
    pub const FREE: &str = "Money free";
    /// Some of it is blocked.
    #[must_use]
    pub fn blocked(amount: &str) -> String {
        format!("{amount} blocked, {BEFORE_CHARGES}")
    }
    /// The money left counts no charges; they have their own tile.
    pub const BEFORE_CHARGES: &str = "before charges";

    /// The box for the lots.
    pub const LOTS: &str = "Lots";
    /// The box for a share's quantity.
    pub const SHARES: &str = "Shares";
    /// What a lot holds.
    #[must_use]
    pub fn a_lot(units: &str) -> String {
        format!("{units} in a lot")
    }
    /// An order at the price now.
    pub const MARKET: &str = "Market";
    /// One at a price or better.
    pub const LIMIT: &str = "Limit";
    /// One that goes once a price is reached.
    pub const STOP: &str = "Stop";
    /// The box for the price.
    pub const PRICE: &str = "Price";
    /// Buys.
    pub const BUY: &str = "Buy";
    /// Sells.
    pub const SELL: &str = "Sell";
    /// Closes what is held.
    pub const CLOSE: &str = "Close and cancel orders";
    /// The lots are none.
    pub const NOT_LOTS: &str = "Type a whole number above 0.";
    /// The price is not one.
    pub const NOT_A_PRICE: &str = "Type a price above 0.";
    /// A stop that would go off at once.
    pub const BUY_STOP: &str = "A stop to buy goes above the price now.";
    /// The same when selling.
    pub const SELL_STOP: &str = "A stop to sell goes below the price now.";
    /// Too little money.
    #[must_use]
    pub fn short_of(need: &str, free: &str) -> String {
        format!("It needs {need}, and {free} is free.")
    }
    /// Another refusal.
    pub const REFUSED: &str = "The account doesn't take this order.";
    /// What a future or an option sold blocks.
    pub const MARGIN: &str = "A future, or an option you sell, blocks an estimate: about 15% of \
        the contract's worth, and a set share for commodities. Your broker's margin differs.";

    /// The orders that wait.
    pub const WAITING: &str = "Waiting orders";
    /// Cancels one.
    pub const CANCEL: &str = "Cancel";
    /// An order: `Buy 65`.
    #[must_use]
    pub fn order(buy: bool, units: &str) -> String {
        format!("{} {units}", if buy { BUY } else { SELL })
    }
    /// The fills.
    pub const FILLS: &str = "Fills";
    /// How they are made.
    pub const HOW_FILLS: &str = "Orders at the market fill 0.1% worse than the last price. When \
        one minute meets both your stop and your target, the stop fills first.";

    /// Ends the day early.
    pub const END: &str = "End the day";
    /// Plays the same day again.
    pub const AGAIN: &str = "Start this day again";
    /// Back to the days.
    pub const ANOTHER: &str = "Another day";
    /// It ended.
    pub const OVER: &str = "The day is over";
    /// What happened to what was open.
    pub const OVER_DETAIL: &str = "Anything still open was closed at the last price.";
    /// How many trades, and how they went.
    #[must_use]
    pub fn trades(all: usize, won: usize) -> String {
        match all {
            0 => "no trade closed yet".to_owned(),
            1 => format!("1 trade, {won} made money"),
            _ => format!("{all} trades, {won} made money"),
        }
    }
}

/// Words for the widgets that study past prices: Seasonality, Volatility,
/// Pairs and Sector rotation.
pub mod study {
    /// Without the engine.
    pub const NEEDS_ENGINE: &str = "Not signed in to the engine";
    /// How to.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to read past prices.";
    /// While they are read.
    pub const READING: &str = "Reading past prices…";
    /// What takes long.
    pub const READING_DETAIL: &str = "The first time takes longer, as years of days are fetched.";
    /// They could not be read now.
    pub const LATER: &str = "Couldn't read the past prices now";
    /// What happens.
    pub const LATER_DETAIL: &str = "Their source is busy or not answering. This tries again by \
        itself.";
    /// They can't be read.
    #[must_use]
    pub fn never(name: &str) -> String {
        format!("No past prices for {name}")
    }
    /// Why.
    pub const NEVER_DETAIL: &str =
        "Their source doesn't know it, or your sign-in doesn't allow it.";
    /// Too few.
    pub const TOO_NEW: &str = "Too few days to say";
    /// Why.
    pub const TOO_NEW_DETAIL: &str = "It has not traded long enough for these figures to mean \
        anything.";
    /// The past does not bind what comes.
    pub const PAST_ONLY: &str = "This is what happened, not what will.";

    /// In an empty box.
    pub const HINT: &str = "A share or an index, such as TCS or NIFTY";
    /// In one of two boxes side by side.
    pub const SHORT_HINT: &str = "Code, such as TCS";
    /// It can't be one.
    pub const NOT_A_CODE: &str = "That is not a share or an index.";
    /// Over the first box of a pair.
    pub const FIRST: &str = "First";
    /// Over the second.
    pub const SECOND: &str = "Second";
    /// Nothing is chosen.
    pub const PICK: &str = "Choose a share or an index";
    /// How to.
    pub const PICK_DETAIL: &str = "Type its code above. On a link colour, a click in a watchlist \
        or the scanner of that colour works too.";
    /// A pair needs a second.
    pub const PICK_OTHER: &str = "Choose the second one";
    /// How to.
    pub const PICK_OTHER_DETAIL: &str = "Type the code of a share or an index that should move \
        with the first, such as two banks or two oil companies.";
    /// Both are the same.
    pub const SAME: &str = "Both are the same";

    // Seasonality.
    /// The months tab.
    pub const BY_MONTH: &str = "Months";
    /// The weekdays tab.
    pub const BY_WEEKDAY: &str = "Weekdays";
    /// January to December.
    pub const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    /// Monday to Friday.
    pub const WEEKDAYS: [&str; 5] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"];
    /// To the month or day before.
    pub const BEFORE: &str = "Earlier";
    /// To the one after.
    pub const AFTER: &str = "Later";
    /// How often it rose.
    #[must_use]
    pub fn rose(share: &str) -> String {
        format!("rose {share}")
    }
    /// Out of how many.
    #[must_use]
    pub fn times(rose: usize, of: usize) -> String {
        format!("{rose} of {of}")
    }
    /// The middle change.
    pub const USUAL: &str = "Middle";
    /// What it is.
    pub const HALF_BETTER: &str = "half did better";
    /// The largest rise.
    pub const BEST: &str = "Best";
    /// The largest fall.
    pub const WORST: &str = "Worst";
    /// No such month was read whole.
    pub const NONE_WHOLE: &str = "None read yet.";
    /// Over the bars of all months.
    pub const ALL_MONTHS: &str = "Middle change of each month";
    /// Over the bars of all weekdays.
    pub const ALL_WEEKDAYS: &str = "Middle change of each weekday";
    /// How many years stand behind it.
    #[must_use]
    pub fn since(first: &str) -> String {
        format!("From daily closes since {first}, adjusted for splits and bonuses.")
    }
    /// Months are few.
    pub const FEW_TIMES: &str = "Ten years hold only ten of each month, so luck alone makes \
        some months look good. Don't trade on this by itself.";

    // Volatility.
    /// Each span's name, from five trading days to 126.
    pub const SPANS: [&str; 6] = [
        "1 week", "2 weeks", "1 month", "2 months", "3 months", "6 months",
    ];
    /// The column of spans.
    pub const SPAN: &str = "Over";
    /// The span ending today.
    pub const NOW: &str = "Now";
    /// The middle one.
    pub const MIDDLE: &str = "Usual";
    /// The smallest and the largest.
    pub const RANGE: &str = "Lowest to highest";
    /// Over the plot.
    pub const CONE: &str = "How much it swings, percent a year";
    /// What the lines are.
    pub const CONE_LINES: &str = "The bright line is now. The dim ones are the lowest, the usual \
        and the highest of every such span in the last five years.";
    /// The level that options are priced at.
    #[must_use]
    pub fn options_at(iv: &str) -> String {
        format!("Options {iv}")
    }
    /// What the options say beside the past.
    #[must_use]
    pub fn options_beside(expiry: &str, iv: &str, under: &str, span: &str) -> String {
        format!(
            "Options for {expiry} are priced for {iv} a year. Over {span}, it swung less than \
             that {under} of the time."
        )
    }
    /// They cost much beside the past.
    pub const OPTIONS_DEAR: &str = "Options are dear beside its past";
    /// They cost little.
    pub const OPTIONS_CHEAP: &str = "Options are cheap beside its past";
    /// They cost what is usual.
    pub const OPTIONS_USUAL: &str = "Options are priced much as usual";
    /// Dear options can be right.
    pub const DEAR_FOR_A_REASON: &str = "Options are often dear for a reason, such as results or \
        a budget to come.";
    /// It has no options with a price.
    pub const NO_OPTIONS: &str = "No option prices to hold beside it now.";

    // What the options are priced for, by strike and by expiry.
    /// The tab with the past.
    pub const BESIDE_PAST: &str = "Beside its past";
    /// The tab with every strike and expiry.
    pub const SURFACE: &str = "By strike and expiry";
    /// Over the grid.
    pub const SURFACE_GRID: &str = "Implied volatility, percent a year";
    /// How to read the grid.
    pub const SURFACE_READ: &str = "The stronger the colour, the dearer the options. Below the \
        money it is the put's, above it the call's.";
    /// Over the plot of the money by expiry.
    pub const SURFACE_TERM: &str = "At the money, by expiry";
    /// Over the plot by strike.
    pub const SURFACE_STRIKES: &str = "By strike";
    /// The nearest expiry costs more a year than the last one.
    pub const NEAR_DEARER: &str = "Near expiries are dearer than later ones";
    /// It costs less.
    pub const LATER_DEARER: &str = "Later expiries are dearer than near ones";
    /// They cost the same.
    pub const EVEN: &str = "Near and later expiries cost about the same";
    /// The two of them.
    #[must_use]
    pub fn near_and_far(near: &str, near_iv: &str, far: &str, far_iv: &str) -> String {
        format!("At the money, {near} is priced for {near_iv} a year and {far} for {far_iv}.")
    }
    /// What a dear near expiry often means.
    pub const NEAR_FOR_A_REASON: &str = "That often means news is expected soon.";
    /// Puts cost more than calls: `gap` is in points, `away` a percentage.
    #[must_use]
    pub fn puts_dearer(expiry: &str, gap: &str, away: &str) -> String {
        format!(
            "For {expiry}, a put {away} below the money is priced {gap} points higher than a \
             call {away} above it."
        )
    }
    /// Calls cost more than puts.
    #[must_use]
    pub fn calls_dearer(expiry: &str, gap: &str, away: &str) -> String {
        format!(
            "For {expiry}, a call {away} above the money is priced {gap} points higher than a \
             put {away} below it."
        )
    }
    /// The two lines by strike.
    #[must_use]
    pub fn two_lines(near: &str, far: &str) -> String {
        format!("The bright line is {near}, the dim one {far}.")
    }
    /// Prices are on their way.
    pub const NO_SURFACE: &str = "Waiting for option prices";
    /// Why.
    pub const NO_SURFACE_DETAIL: &str = "Each strike shows once its options have a price. They \
        come while the market is open and a broker with live prices is connected.";
    /// It has no options.
    pub const WITHOUT_OPTIONS: &str = "It has no options";
    /// What to do.
    pub const WITHOUT_OPTIONS_DETAIL: &str = "Choose an index or a share with options to see \
        what each strike and expiry is priced for.";

    // Several together.
    /// Shows one pair.
    pub const TWO: &str = "Two shares";
    /// The list has fewer than two.
    pub const LIST_SHORT: &str = "This list needs two shares or indices";
    /// How to.
    pub const LIST_SHORT_DETAIL: &str = "Add them in the Watchlists widget.";
    /// Over the table.
    pub const TOGETHER: &str = "How closely they move together";
    /// The two that agree most.
    #[must_use]
    pub fn most_alike(one: &str, other: &str) -> String {
        format!("{one} and {other} move most alike")
    }
    /// What the figures are.
    pub const TOGETHER_READ: &str = "1 is always together, 0 is no link and below 0 is opposite \
        ways. Shares that move together fall together too, so holding both spreads little risk.";
    /// How many of a longer list are shown.
    #[must_use]
    pub fn first_of(shown: &str, of: &str) -> String {
        format!("The first {shown} of the {of} in this list.")
    }
    /// Those with no figures.
    #[must_use]
    pub fn without_prices(codes: &str) -> String {
        format!("Left out, with no past prices or too few: {codes}.")
    }

    // Pairs.
    /// How closely they move.
    pub const AGREE: &str = "Move together";
    /// What the figure means.
    pub const AGREE_MEANS: &str = "1 is always, 0 not at all";
    /// The gap now.
    pub const GAP: &str = "Gap now";
    /// Its measure.
    pub const GAP_MEANS: &str = "times its usual size";
    /// How soon a gap halves.
    pub const HALVES: &str = "Half a gap closes in";
    /// Trading days.
    #[must_use]
    pub fn trading_days(days: &str) -> String {
        if days == "1" {
            "1 day".to_owned()
        } else {
            format!("{days} days")
        }
    }
    /// It did not.
    pub const NOT_CLOSING: &str = "Not closing";
    /// Trading days are meant.
    pub const TRADING_DAYS: &str = "trading days";
    /// Over the plot.
    pub const GAP_LINE: &str = "The gap between them";
    /// The first is dear.
    #[must_use]
    pub fn dear(one: &str, other: &str) -> String {
        format!("{one} is dear beside {other}")
    }
    /// The first is cheap.
    #[must_use]
    pub fn cheap(one: &str, other: &str) -> String {
        format!("{one} is cheap beside {other}")
    }
    /// Neither.
    pub const NEAR_USUAL: &str = "The gap is about usual";
    /// The rupees of each that balance.
    #[must_use]
    pub fn balance(one: &str, other: &str, amount: &str) -> String {
        format!("₹1,00,000 of {one} is balanced by {amount} of {other}.")
    }
    /// They hardly agree.
    pub const LOOSE: &str = "They don't move together closely, so the gap says little.";
    /// A gap can widen.
    pub const CAN_WIDEN: &str = "A gap can go on widening when something changed at one of them. \
        Shares can't be sold short overnight; that takes a future.";
    /// The days both traded.
    #[must_use]
    pub fn both_traded(days: &str) -> String {
        format!("From the {days} days on which both traded.")
    }

    // Sector rotation.
    /// NSE's sector indices, by FlintTrade's code.
    pub const SECTORS: [(&str, &str); 13] = [
        ("NIFTYAUTO", "Autos"),
        ("BANKNIFTY", "Banks"),
        ("NIFTYFMCG", "Consumer goods"),
        ("NIFTYENERGY", "Energy"),
        ("FINNIFTY", "Financial services"),
        ("NIFTYINFRA", "Infrastructure"),
        ("NIFTYIT", "IT"),
        ("NIFTYMEDIA", "Media"),
        ("NIFTYMETAL", "Metals"),
        ("NIFTYPHARMA", "Pharma"),
        ("NIFTYPVTBANK", "Private banks"),
        ("NIFTYPSUBANK", "Public sector banks"),
        ("NIFTYREALTY", "Real estate"),
    ];
    /// Strong and getting stronger.
    pub const LEADING: &str = "Leading";
    /// What it means.
    pub const LEADING_MEANS: &str = "ahead, gaining";
    /// Strong and losing it.
    pub const WEAKENING: &str = "Weakening";
    /// What it means.
    pub const WEAKENING_MEANS: &str = "ahead, slowing";
    /// Weak and gaining.
    pub const IMPROVING: &str = "Improving";
    /// What it means.
    pub const IMPROVING_MEANS: &str = "behind, gaining";
    /// Weak and getting weaker.
    pub const LAGGING: &str = "Lagging";
    /// What it means.
    pub const LAGGING_MEANS: &str = "behind, slowing";
    /// The column of sectors.
    pub const SECTOR: &str = "Sector";
    /// Against the market.
    pub const STRENGTH: &str = "Strength";
    /// How that changes.
    pub const PACE: &str = "Pace";
    /// Where it was four weeks before.
    #[must_use]
    pub fn was(place: &str) -> String {
        format!("4 weeks ago: {place}")
    }
    /// It stands where it stood.
    pub const SINCE_BEFORE: &str = "4 weeks ago: the same";
    /// What the figures mean.
    pub const ROTATION_MEANS: &str = "Against the Nifty 50, measured by each sector's own past \
        year: 100 is its usual. Press a sector for its weeks.";
    /// The plot's lines.
    pub const ROTATION_LINES: &str = "The bright line is strength, the dim one its pace. Above \
        100 it is ahead of its usual.";
    /// Back to the list.
    pub const ALL_SECTORS: &str = "All sectors";
    /// Sectors that could not be read.
    #[must_use]
    pub fn left_out(names: &str) -> String {
        format!("Not read yet: {names}.")
    }
}

/// Words for the window of one open position.
pub mod position {
    /// The window's title.
    pub const TITLE: &str = "Position";
    /// The button on the position's row.
    pub const MANAGE: &str = "Manage";
    /// The position the window was opened for is no longer open.
    pub const GONE: &str = "This position is closed";
    /// What to do then.
    pub const GONE_DETAIL: &str = "Choose Manage beside an open one in Positions.";
    /// The desk is not in Practice.
    pub const PRACTICE_ONLY: &str = "Only in Practice for now";
    /// What to use in Live.
    pub const PRACTICE_ONLY_DETAIL: &str = "In Live, leave a position its stop at the broker, \
        from Positions.";
    /// The heading over closing some or all of it.
    pub const CLOSE_NOW: &str = "Close some or all now";
    /// The box for how many lots to close.
    pub const LOTS: &str = "Lots to close";
    /// The same for a share, or where the lot is not known.
    pub const UNITS: &str = "Quantity to close";
    /// Closes what the box says.
    pub const CLOSE: &str = "Close at the market";
    /// An order to close is on its way.
    pub const ON_ITS_WAY: &str = "An order to close it is on its way.";
    /// The desk can't make the order.
    pub const NO_ORDER: &str = "To close part of it, place an order on the other side.";
    /// The heading over moving it to a later expiry.
    pub const ROLL: &str = "Roll to a later expiry";
    /// What that does.
    pub const ROLL_HOW: &str = "Closes this contract and opens the same one at the later expiry, \
        both or neither, at the market. It counts as a new entry. A stop, target or time set here \
        does not move along, so set it again on the new one.";
    /// The box for how many lots to roll.
    pub const ROLL_LOTS: &str = "Lots to roll";
    /// The same where the lot is not known or is one unit.
    pub const ROLL_UNITS: &str = "Quantity to roll";
    /// Rolls it.
    pub const ROLL_NOW: &str = "Roll at the market";
    /// It is on its way.
    pub const ROLLING: &str = "Rolling\u{2026}";
    /// No expiry is chosen.
    pub const CHOOSE_EXPIRY: &str = "Choose the expiry to roll to.";
    /// None is listed.
    pub const NO_LATER: &str = "No later expiry of this contract is in today's list.";
    /// The expiries are being read.
    pub const LATER_READING: &str = "Reading the later expiries\u{2026}";
    /// They can't be read.
    pub const LATER_NOT_READ: &str = "The later expiries can't be read now.";
    /// Reads them again.
    pub const TRY_AGAIN: &str = "Try again";
    /// Both orders filled.
    pub const ROLLED: &str = "Position rolled";
    /// Neither was placed.
    pub const NOT_ROLLED: &str = "Position not rolled";
    /// No answer says which.
    pub const ROLL_UNKNOWN: &str = "No answer to the roll";
    /// What to do then.
    pub const ROLL_UNKNOWN_DETAIL: &str = "Look at Positions before trying again.";
    /// What was rolled.
    #[must_use]
    pub fn rolled(from: &str, to: &str) -> String {
        format!("{from} closed and {to} opened.")
    }
    /// The heading over the exits.
    pub const BY_ITSELF: &str = "Close by itself";
    /// How that works.
    pub const HOW: &str = "FlintTrade watches the price and the time while it runs, also with \
        every window closed. At the first one reached it closes at the market. Prices can jump, \
        so it can close at a worse price than the stop.";
    /// The stop's box.
    pub const STOP: &str = "Stop-loss price";
    /// The target's box.
    pub const TARGET: &str = "Target price";
    /// The time's box.
    pub const TIME: &str = "Time, such as 15:10";
    /// A box that may stay empty.
    pub const NONE: &str = "None";
    /// The quantity's box while empty.
    pub const ALL: &str = "All";
    /// Sets it.
    pub const SET: &str = "Set";
    /// Changes its prices and time.
    pub const CHANGE: &str = "Change";
    /// Saves them.
    pub const SAVE: &str = "Save";
    /// Puts the boxes away.
    pub const NOT_NOW: &str = "Not now";
    /// Takes it off.
    pub const REMOVE: &str = "Take off";
    /// Puts away one that is over.
    pub const CLEAR: &str = "Clear";
    /// It is on its way to the engine.
    pub const ASKING: &str = "Saving\u{2026}";
    /// None of the boxes has anything.
    pub const EMPTY: &str = "Type a stop-loss, a target or a time.";
    /// A price does not read.
    pub const NOT_A_PRICE: &str = "Type a price above 0, such as 175.50.";
    /// A time does not read.
    pub const NOT_A_TIME: &str = "Type the time as hours and minutes, such as 15:10.";
    /// Exits can't be read.
    pub const NOT_READ: &str = "Where it closes by itself can't be read now.";
    /// Nothing says whether a change was made.
    pub const LOST: &str = "No answer came, so check the list before trying again.";
    /// Refused with no reason given.
    pub const REFUSED: &str = "FlintTrade did not take that, and nothing was changed.";
    /// The order it came with has not filled.
    pub const WAITING_FOR_ENTRY: &str = "Starts once its order has filled.";
    /// No price young enough.
    pub const WAITING: &str = "Waiting for a price.";
    /// It was closed another way.
    pub const ENDED: &str = "Over: the position was closed another way.";
    /// A state this version doesn't know.
    pub const UNKNOWN: &str = "Its state is not known. Look at Positions.";
    /// It could not close.
    pub const NOT_CLOSED: &str = "Could not close yet. FlintTrade goes on trying; look at \
        Positions.";

    /// The quantity has to be from 1 to what is open.
    #[must_use]
    pub fn not_a_quantity(most: &str) -> String {
        format!("Type a whole number from 1 to {most}.")
    }

    /// What is held: `Bought 130 (2 lots), NRML, at ₹112.35`.
    #[must_use]
    pub fn held(bought: bool, units: &str, lots: Option<&str>, product: &str, at: &str) -> String {
        let side = if bought { "Bought" } else { "Sold" };
        let lots = lots.map_or_else(String::new, |lots| format!(" ({lots})"));
        format!("{side} {units}{lots}, {product}, at {at}")
    }

    /// The last price: `Last price ₹118.20`.
    #[must_use]
    pub fn last(price: &str) -> String {
        format!("Last price {price}")
    }

    /// When it closes: `All of it: at ₹98.00 or below, or at 15:10.`
    #[must_use]
    pub fn closes(units: Option<&str>, when: &[String]) -> String {
        let what = units.unwrap_or("All of it");
        format!("{what}: {}.", when.join(", or "))
    }

    /// A stop's price.
    #[must_use]
    pub fn stop_at(price: &str) -> String {
        format!("stop-loss at {price}")
    }

    /// A target's price.
    #[must_use]
    pub fn target_at(price: &str) -> String {
        format!("target at {price}")
    }

    /// A stop that far from the fill.
    #[must_use]
    pub fn stop_gap(points: &str) -> String {
        format!("stop-loss {points} from the fill")
    }

    /// A target that far from the fill.
    #[must_use]
    pub fn target_gap(points: &str) -> String {
        format!("target {points} from the fill")
    }

    /// A time of day, or a day and a time.
    #[must_use]
    pub fn time_at(at: &str) -> String {
        format!("at {at}")
    }

    /// What was reached, as a sentence's start.
    const fn reached(reason: crate::position_exits::ExitReason) -> &'static str {
        match reason {
            crate::position_exits::ExitReason::Stop => "Its stop-loss was reached",
            crate::position_exits::ExitReason::Target => "Its target was reached",
            crate::position_exits::ExitReason::Time => "Its time came",
        }
    }

    /// It is being closed.
    #[must_use]
    pub fn closing(reason: crate::position_exits::ExitReason) -> String {
        format!("{}. Closing now.", reached(reason))
    }

    /// It has closed.
    #[must_use]
    pub fn closed(reason: crate::position_exits::ExitReason) -> String {
        format!("{}, and it closed.", reached(reason))
    }
}

/// Words for the group stop widget.
pub mod group_stop {
    /// The heading over the boxes for another one.
    pub const NEW: &str = "Set a new one";
    /// What to do there.
    pub const CHOOSE: &str = "Choose the positions that belong together.";
    /// The box for a name.
    pub const NAME: &str = "Name";
    /// The box for the loss.
    pub const LOSS: &str = "Close at a loss of, in \u{20b9}";
    /// The box for the profit.
    pub const PROFIT: &str = "Close at a profit of, in \u{20b9}";
    /// Either box while empty.
    pub const NONE: &str = "None";
    /// What was typed is not an amount.
    pub const NOT_AN_AMOUNT: &str = "Type an amount above 0, such as 2500.";
    /// Sets it.
    pub const SET: &str = "Set the stop";
    /// Changes the amounts.
    pub const CHANGE: &str = "Change";
    /// Saves the changed amounts.
    pub const SAVE: &str = "Save";
    /// Puts the boxes away.
    pub const NOT_NOW: &str = "Not now";
    /// Takes the stop off.
    pub const REMOVE: &str = "Take off";
    /// Keeps it.
    pub const KEEP: &str = "Keep it";
    /// Before it is taken off.
    pub const REMOVE_ASK: &str = "Take this stop off? Its positions stay open, and nothing closes \
        them together any more.";
    /// Before one that is closing is taken off.
    pub const REMOVE_CLOSING_ASK: &str = "Stop closing this group? Positions already closed stay \
        closed, and the rest stay open.";
    /// Puts away one that is over.
    pub const CLEAR: &str = "Clear";
    /// It is on its way to the engine.
    pub const ASKING: &str = "Saving\u{2026}";
    /// No open position is left to choose.
    pub const NONE_LEFT: &str = "Every open position is in a group already.";
    /// No open position at all.
    pub const NO_POSITIONS: &str = "No open positions";
    /// What to do then.
    pub const NO_POSITIONS_DETAIL: &str = "Open some in Practice first. Then set one loss or \
        profit at which they all close together.";
    /// The desk is in Live.
    pub const PRACTICE_ONLY: &str = "Only in Practice for now";
    /// What to use in Live.
    pub const PRACTICE_ONLY_DETAIL: &str = "In Live, leave each position its own stop at the \
        broker, from Positions.";
    /// The engine can't tell.
    pub const NOT_READ: &str = "Group stops can't be read now";
    /// What to do about it.
    pub const NOT_READ_DETAIL: &str = "Sign in to the engine in Settings, System, and choose \
        Practice.";
    /// How it works.
    pub const HOW: &str = "FlintTrade watches the group while it runs. At the loss or the profit \
        it closes every position in it in full: sold ones first, bought options last. Prices can \
        jump, so the end result can differ. Charges are not counted.";
    /// Nothing says whether a change was made.
    pub const LOST: &str = "No answer came, so check the list above before trying again.";
    /// Refused with no reason given.
    pub const REFUSED: &str = "FlintTrade did not take that, and nothing was changed.";
    /// Neither box has an amount.
    pub const NO_AMOUNT: &str = "Type a loss, a profit, or both.";
    /// No position was chosen.
    pub const NO_LEGS: &str = "Choose at least one position.";
    /// Too many were.
    pub const TOO_MANY: &str = "Choose 20 positions at the most.";
    /// The position.
    pub const POSITION: &str = "Position";
    /// Its units.
    pub const QTY: &str = "Qty";
    /// Its average price.
    pub const AVERAGE: &str = "Average";
    /// Its last price.
    pub const PRICE: &str = "Price";
    /// Its price is too old to close at.
    pub const OLD_PRICE: &str = "old price";
    /// It has been closed.
    pub const LEG_CLOSED: &str = "Closed";
    /// It is watched, before its amounts.
    pub const WAITING: &str = "Waiting for prices. Nothing closes until each position has one.";
    /// Its positions were closed another way.
    pub const ENDED: &str = "Over: its positions were closed another way.";
    /// A state this version doesn't know.
    pub const UNKNOWN: &str = "Its state is not known. Look at Positions.";

    /// What a group with no name is called.
    #[must_use]
    pub fn unnamed(number: i64) -> String {
        format!("Group {number}")
    }

    /// When it closes; both amounts as rupees.
    #[must_use]
    pub fn closes_at(loss: Option<&str>, profit: Option<&str>) -> String {
        match (loss, profit) {
            (Some(loss), Some(profit)) => {
                format!("Closes at a loss of {loss} or a profit of {profit}.")
            }
            (Some(loss), None) => format!("Closes at a loss of {loss}."),
            (None, Some(profit)) => format!("Closes at a profit of {profit}."),
            (None, None) => String::new(),
        }
    }

    const fn reached(profit: bool) -> &'static str {
        if profit { "profit" } else { "loss" }
    }

    /// Its loss or its profit was reached and its positions are closing.
    #[must_use]
    pub fn closing(profit: bool) -> String {
        format!(
            "Its {} was reached. Closing every position in it.",
            reached(profit)
        )
    }

    /// Everything is closed.
    #[must_use]
    pub fn closed(profit: bool) -> String {
        format!(
            "Its {} was reached, and every position in it is closed.",
            reached(profit)
        )
    }

    /// Positions are still open after a minute.
    #[must_use]
    pub fn not_closed(names: &str) -> String {
        if names.is_empty() {
            return "Could not close it all yet. FlintTrade goes on trying; look at Positions."
                .to_owned();
        }
        format!("Could not close {names} yet. FlintTrade goes on trying; look at Positions.")
    }
}

/// Words for the rebalancing widget.
pub mod rebalance {
    /// The list's box.
    pub const LIST: &str = "Shares and their percent, one on each line";
    /// The box while empty.
    pub const LIST_HINT: &str = "TCS 40\nINFY 35\nITC 25";
    /// What the box takes, under it.
    pub const LIST_MEANS: &str =
        "Paste a list if you have one. Codes with no percent get equal parts.";
    /// The box for what all should be worth.
    pub const TOTAL: &str = "Worth together, in \u{20b9}";
    /// That box while empty.
    pub const TOTAL_HINT: &str = "As now";
    /// The box for the smallest order.
    pub const LEAST: &str = "Leave out orders under, in \u{20b9}";
    /// That box while empty.
    pub const LEAST_HINT: &str = "None";
    /// What was typed is not an amount.
    pub const NOT_AN_AMOUNT: &str = "Type an amount, such as 50000.";
    /// The switch that sells the rest.
    pub const SELL_OTHERS: &str = "Sell shares that are not on the list";
    /// The Practice account.
    pub const PRACTICE: &str = "your Practice account";
    /// The share.
    pub const SHARE: &str = "Share";
    /// How many are held.
    pub const NOW: &str = "Now";
    /// How many the list asks for.
    pub const LISTED: &str = "Target";
    /// The order.
    pub const ORDER: &str = "Order";
    /// To buy.
    pub const BUY: &str = "Buy";
    /// To sell.
    pub const SELL: &str = "Sell";
    /// A share that has what the list asks.
    pub const NONE: &str = "None";
    /// A share held that is not on the list.
    pub const NOT_LISTED: &str = "not listed";
    /// A share with no live price.
    pub const NO_PRICE: &str = "no price";
    /// A share whose order is open.
    pub const OPEN: &str = "order open";
    /// A share traded today.
    pub const TODAY: &str = "traded today";
    /// An order under the least.
    pub const SMALL: &str = "too small";
    /// A share that can't be sold in full.
    pub const PLEDGED: &str = "rest not free";
    /// An order cut to the most one may carry.
    pub const MOST: &str = "first part";
    /// The button that puts the list away.
    pub const NOT_NOW: &str = "Not now";
    /// The orders are on their way.
    pub const PLACING: &str = "Placing the orders\u{2026}";
    /// They have gone; the account is read again.
    pub const READING: &str = "Reading the account again\u{2026}";
    /// The list matches what is held.
    pub const MATCHES: &str = "Nothing to order: what you hold matches the list.";
    /// Every share waits or has no price.
    pub const NOTHING_NOW: &str = "Nothing to order now. The Order column says why.";
    /// A price that is needed is missing.
    pub const NO_TOTAL: &str = "What your shares are worth is not known until each has a live \
        price. Type an amount to go on without.";
    /// Nothing held and no amount typed.
    pub const NO_AMOUNT: &str = "You hold none of these shares. Type what they should be worth \
        together.";
    /// How the orders go.
    pub const HOW: &str = "Whole shares for delivery, rounded down, at the best price at that \
        moment. Sells go first, and buys only once every sell has filled. Charges and tax are \
        not counted.";
    /// No account to read.
    pub const NO_ACCOUNT: &str = "What you hold can't be read now";
    /// What to do about it.
    pub const NO_ACCOUNT_DETAIL: &str = "Sign in to the engine in Settings, System, and choose \
        Practice. In Live, also sign in to your broker.";
    /// A share sold first has not filled.
    pub const SELL_OPEN: &str = "This sale has not filled in full yet, so nothing was bought. \
        Place the rest once it has.";
    /// A share sold first was refused.
    pub const SELL_REFUSED: &str = "This sale was refused, so nothing was bought.";
    /// After the reason a share sold first was refused.
    pub const NONE_BOUGHT: &str = "Nothing was bought.";
    /// Nobody knows whether a share sold first was.
    pub const SELL_UNKNOWN: &str = "Nobody knows whether this sale was placed, so nothing was \
        bought. Check your orders first.";
    /// The desk refused an order part way.
    pub const STOPPED: &str = "The desk refused an order, so those after it were not sent.";
    /// The desk would refuse one, so none went.
    pub const NONE_SENT: &str = "No order was sent.";

    /// A line of the list that can't be read.
    #[must_use]
    pub fn wrong_line(at: usize) -> String {
        format!("Line {at} is not a share's code and a percent, such as TCS 40.")
    }

    /// A share on the list twice.
    #[must_use]
    pub fn twice(code: &str) -> String {
        format!("{code} is on the list twice.")
    }

    /// Some lines have a percent and some have none.
    pub const MIXED: &str = "Give every share a percent, or none of them.";

    /// The percents come to more than 100.
    #[must_use]
    pub fn over(sum: &str) -> String {
        format!("The percents come to {sum}, which is over 100.")
    }

    /// Too many shares.
    #[must_use]
    pub fn too_many(most: usize) -> String {
        format!("A list takes at most {most} shares.")
    }

    /// What the orders come to.
    #[must_use]
    pub fn sums(sells: &str, buys: &str) -> String {
        format!("Sells {sells}, buys {buys}.")
    }

    /// What the orders come to when nothing is sold.
    #[must_use]
    pub fn only_buys(buys: &str) -> String {
        format!("Buys {buys}, which must be free in your account.")
    }

    /// What the buys need beyond what the sells bring.
    #[must_use]
    pub fn needs(money: &str) -> String {
        format!("The buys need {money} more than the sells bring: it must be free in your account.")
    }

    /// The part of the total the list leaves.
    #[must_use]
    pub fn cash(percent: &str) -> String {
        format!("The list leaves {percent} as cash.")
    }

    /// The button that asks to place them, and the one that does.
    #[must_use]
    pub fn place(orders: usize) -> String {
        if orders == 1 {
            "Place 1 order".to_owned()
        } else {
            format!("Place {orders} orders")
        }
    }

    /// The question before they go.
    #[must_use]
    pub fn sure(orders: usize, account: &str) -> String {
        if orders == 1 {
            format!("Send this order to {account}?")
        } else {
            format!("Send these {orders} orders to {account}?")
        }
    }

    /// How many went.
    #[must_use]
    pub fn sent(went: usize, total: usize) -> String {
        format!("Orders placed: {went} of {total}.")
    }
}

/// Words for the covered calls widget.
pub mod covered {
    /// The held shares' heading.
    pub const HOLDINGS: &str = "Your shares";
    /// The share.
    pub const SHARE: &str = "Share";
    /// How many are held.
    pub const HELD: &str = "Held";
    /// How many are free.
    pub const FREE: &str = "Free";
    /// The option's strike.
    pub const STRIKE: &str = "Strike";
    /// Its price.
    pub const PRICE: &str = "Bid";
    /// Nobody bids now.
    pub const LAST_TRADE: &str = "last trade";
    /// What it pays.
    pub const YOU_GET: &str = "You get";
    /// The gain when the shares go.
    pub const IF_SOLD: &str = "Gain if sold";
    /// How likely that is, under the gain.
    #[must_use]
    pub fn likely(percent: &str) -> String {
        format!("{percent} likely")
    }
    /// A figure is not known.
    pub const NOT_KNOWN: &str = "chance not known";
    /// Puts the call in the basket.
    pub const ADD: &str = "Add";
    /// Its column.
    pub const BASKET: &str = "Basket";

    /// The calls' heading.
    #[must_use]
    pub fn against(lots: &str, lot: &str) -> String {
        let word = if lots == "1" { "lot" } else { "lots" };
        format!("Covers {lots} {word} of {lot}")
    }
    /// Too few free shares.
    #[must_use]
    pub fn too_few(lot: &str, short: &str) -> String {
        format!(
            "One lot is {lot} shares: you need {short} more free ones to cover a call. The figures \
             below are for one lot."
        )
    }
    /// Every free share already covers a call.
    pub const ALL_COVERED: &str = "Calls already sold or in the basket take all the lots your free \
        shares cover, so another would not be covered. The figures below are for one lot.";
    /// Some of them do.
    #[must_use]
    pub fn already(shares: &str) -> String {
        format!("Another {shares} shares cover calls already sold or in the basket.")
    }
    /// The account's positions can't be read.
    pub const NO_POSITIONS: &str = "Your positions can't be read now, so calls you already sold are \
        not counted.";
    /// The share isn't held.
    #[must_use]
    pub fn not_held(share: &str, lot: &str) -> String {
        format!(
            "This account holds no {share}, so a sold call would not be covered. The figures below \
             are for one lot of {lot}."
        )
    }
    /// What the columns mean.
    pub const MEANS: &str = "You get: what the call pays, also as a part of the shares' value. Gain \
        if sold: with that, if the shares go at the strike, and about how likely the price ends \
        above it. Before charges.";
    /// What it costs.
    pub const RISK: &str = "Above the strike the gain is no longer yours, and stock options settle \
        in shares: they must be free in your account at expiry. Below it you keep the shares and \
        their loss.";
    /// The broker's margin.
    pub const MARGIN: &str = "The broker still blocks margin for a sold call. Holding the shares \
        doesn't lower it unless they are pledged, and pledged shares can't be delivered.";

    /// Without the engine.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in under Settings, System to read your shares.";
    /// The account holds none.
    pub const NO_SHARES: &str = "No shares to write calls against";
    /// Why.
    pub const NO_SHARES_DETAIL: &str = "This account holds no NSE or BSE shares.";
    /// None is chosen.
    pub const PICK: &str = "Click a share to see the calls you could sell against it.";
    /// Its options are on their way, or there are none.
    pub const NO_OPTIONS: &str = "No option prices for this share yet";
    /// Why.
    pub const NO_OPTIONS_DETAIL: &str = "They are being read, or it has no options. Prices come \
        from Upstox, so an account must be signed in.";
    /// Nothing has come for any strike.
    pub const NO_PRICES: &str = "Waiting for the calls' prices…";
    /// No strike above the price has one.
    pub const NO_CALLS: &str = "No call above the price has a buyer or a trade today.";
}

/// Words for testing a strategy on past prices.
pub mod strategy_test {
    use crate::en_in;
    use flinttrade_core::Decimal;

    fn count(n: u64) -> String {
        en_in::number(Decimal::from(n), 0)
    }

    /// The menu's part, and what opens it.
    pub const TEST: &str = "Test";
    /// Opens it for a script nothing was made of.
    pub const TEST_SCRIPT: &str = "Test the script as it is";
    /// The page's title.
    #[must_use]
    pub fn title(name: &str) -> String {
        format!("Test {name}")
    }
    /// Under it.
    pub const DETAIL: &str = "It runs on past prices on this computer. No order is sent.";
    /// Some of its lines were not converted.
    #[must_use]
    pub fn missing(n: usize) -> String {
        if n == 1 {
            "One line that affects orders was not converted, so the test runs without it."
                .to_owned()
        } else {
            format!(
                "{n} lines that affect orders were not converted, so the test runs without them."
            )
        }
    }
    /// A script with no name of its own.
    pub const YOUR_SCRIPT: &str = "your script";

    // What is asked.
    /// Over what it trades.
    pub const TRADES: &str = "What it trades";
    /// The share's box.
    pub const FIND_SHARE: &str = "Find a share by its code or company";
    /// Over the days.
    pub const DAYS: &str = "Days to test";
    /// A preset.
    pub const MONTH: &str = "1 month";
    /// A preset.
    pub const QUARTER: &str = "3 months";
    /// A preset.
    pub const YEAR: &str = "1 year";
    /// A preset.
    pub const THREE_YEARS: &str = "3 years";
    /// The first day's box.
    pub const FROM: &str = "From";
    /// The last day's.
    pub const TO: &str = "To";
    /// How a day is written.
    pub const DAY_HINT: &str = "2026-01-31";
    /// The money's box.
    pub const MONEY: &str = "Starting money, in rupees";
    /// Under it.
    pub const MONEY_DETAIL: &str = "Only needed if the size depends on it.";
    /// Over the other platform's trades.
    pub const COMPARE: &str = "Compare with TradingView";
    /// Under it.
    pub const COMPARE_DETAIL: &str = "Optional. In TradingView open List of trades, export it, \
        and open the file here. Each trade is then laid beside ours.";
    /// Picks the file.
    pub const OPEN_LIST: &str = "Open the list";
    /// Takes it away.
    pub const NO_LIST: &str = "Remove the list";
    /// Over the time zones.
    pub const ZONE: &str = "Time zone of that chart";
    /// UTC+5:30.
    pub const INDIA: &str = "India";
    /// UTC.
    pub const UTC: &str = "UTC";
    /// Starts it.
    pub const RUN: &str = "Run the test";
    /// While it is started.
    pub const STARTING: &str = "Starting";
    /// No share or index is chosen.
    pub const NEEDS_SHARE: &str = "Choose what it trades.";
    /// A day does not read, or they are the wrong way round.
    pub const NEEDS_DAYS: &str = "Write both days as 2026-01-31, the first one first.";
    /// The money does not read.
    pub const NEEDS_MONEY: &str = "Write the money as a number above zero, or leave it empty.";

    // The download a script needs.
    /// It is not there.
    #[must_use]
    pub fn needs_python(megabytes: u64) -> String {
        format!("Testing a script needs a {megabytes} MB download, once.")
    }
    /// Under it.
    pub const NEEDS_PYTHON_DETAIL: &str = "It is Python, sealed off from your files, your \
        brokers and the internet.";
    /// Gets it.
    pub const DOWNLOAD: &str = "Download";
    /// While it comes.
    pub const DOWNLOADING: &str = "Downloading";
    /// So much of so much.
    #[must_use]
    pub fn arrived(done: u64, of: u64) -> String {
        format!("{done} of {of} MB")
    }
    /// It did not come.
    #[must_use]
    pub fn download_failed(code: &str) -> &'static str {
        match code {
            "python_different" => "The download was not the expected file, so it was thrown away.",
            "python_not_saved" => "The download could not be saved. Is the disk full?",
            _ => "The download did not finish. Check the internet and try again.",
        }
    }

    // While it runs.
    /// Its prices are read.
    pub const PRICES: &str = "Getting past prices";
    /// It runs.
    pub const RUNNING: &str = "Running the strategy";
    /// Ends it.
    pub const STOP: &str = "Stop";
    /// Under the bar, before the first candle.
    pub const STARTING_DETAIL: &str = "It is getting ready. A script's first test can take a \
        minute or two to begin.";
    /// Under the bar, the first time.
    pub const PRICES_DETAIL: &str = "The first test of a share takes longest. Its prices are \
        then kept.";

    // How it ended without a result.
    /// The heading.
    pub const NO_RESULT: &str = "The test did not finish";
    /// The person ended it.
    pub const STOPPED: &str = "You stopped the test.";
    /// The engine can't.
    pub const NOT_THERE: &str = "This engine can't test strategies. It is an older one, or it \
        runs on Windows, where this is still to come.";
    /// The answer was lost.
    pub const LOST: &str = "The engine did not answer. Try again.";
    /// Goes back to what was asked.
    pub const CHANGE: &str = "Change the test";

    /// Why a test was not started or has no result, by the engine's code.
    #[must_use]
    pub fn failed(code: &str) -> &'static str {
        match code {
            "history_sign_in_needed" => {
                "Past prices come from Upstox. Sign in to Upstox and run it again."
            }
            "history_busy" => "Upstox asked us to slow down. Wait a minute and run it again.",
            "history_unavailable" => "Upstox did not answer. Try again in a while.",
            "history_not_kept" => "The prices could not be saved. Is the disk full?",
            "no_history" => "There are no prices for those days.",
            "no_other_prices" => "There are no prices of another instrument the strategy reads.",
            "strategy_not_found" => "The strategy is no longer there.",
            "strategy_mistakes" => "The strategy has mistakes. Correct them in the editor first.",
            "strategy_stopped" => "The strategy was stopped by one of its own rules.",
            "test_running" => "Another test is running. Wait for it to end.",
            "test_too_slow" => "It took too long, so it was ended.",
            "bad_days" => "Those days can't be tested.",
            "bad_list" => "The list of trades could not be read.",
            "lot_size_needed" => "Only shares and indices can be tested here for now.",
            "no_options" => {
                "No options are listed on this. Pick an index or a share that has them."
            }
            "options_too_old" => "Upstox keeps past options for about six months.",
            "history_plan_needed" => {
                "Prices of expired options come only with Upstox's Plus plan. Your account there \
                 does not have it."
            }
            "python_not_installed" => "The download for scripts is not there yet.",
            "script_program_missing" => "This copy of FlintTrade can't test scripts.",
            _ => "Something went wrong in the test.",
        }
    }

    // What it found.
    /// So many trades.
    #[must_use]
    pub fn trades(n: u64) -> String {
        match n {
            0 => "It made no trades".to_owned(),
            1 => "It made 1 trade".to_owned(),
            n => format!("It made {} trades", count(n)),
        }
    }
    /// On which candles.
    #[must_use]
    pub fn on(candles: u64, from: &str, to: &str) -> String {
        format!("{} candles, {from} to {to}", count(candles))
    }
    /// A price move that was nobody's profit or loss.
    #[must_use]
    pub fn price_break(day: &str, causes: &[String]) -> String {
        format!(
            "On {day} the share's price moved for a reason NSE gives as \u{201c}{}\u{201d}. The \
                test counts that move as a profit or loss, though no holder made or lost it.",
            causes.join(", ")
        )
    }
    /// Moves that may be the same and could not be looked up.
    #[must_use]
    pub fn breaks_not_checked(days: usize) -> String {
        if days == 1 {
            "One large overnight move could not be checked for a demerger or a rights issue."
                .to_owned()
        } else {
            format!(
                "{days} large overnight moves could not be checked for a demerger or a rights \
                    issue."
            )
        }
    }
    /// Trades that filled when nothing was traded.
    #[must_use]
    pub fn without_trading(trades: u64) -> String {
        let (who, one) = if trades == 1 {
            ("1 trade was".to_owned(), "it")
        } else {
            (format!("{} trades were", count(trades)), "them")
        };
        format!(
            "{who} opened or closed at a time when nobody traded, such as just before a closing \
             auction. The test took the last price for {one}, but a real order may not have been \
             filled. The list marks {one}."
        )
    }
    /// Beside such a trade.
    pub const NOBODY_TRADED: &str = "nobody traded then";
    /// Always with the result.
    pub const NO_CHARGES: &str = "These trades have no charges and no slippage. They are for \
        comparing the rules, not a forecast of profit.";
    /// Under the trades, when more were made.
    #[must_use]
    pub fn last_shown(shown: u64, of: u64) -> String {
        format!("The last {} of {} trades", count(shown), count(of))
    }
    /// Still held.
    #[must_use]
    pub fn still_open(units: &str) -> String {
        if units == "1" {
            return "1 unit was still open at the end.".to_owned();
        }
        format!("{units} units were still open at the end.")
    }
    /// Orders that were not made, by why.
    #[must_use]
    pub fn not_made(n: u64, why: &str) -> String {
        if n == 1 {
            format!("1 entry was left out: {why}.")
        } else {
            format!("{} entries were left out: {why}.", count(n))
        }
    }
    /// Why an entry was not made, by the engine's code.
    #[must_use]
    pub fn why_not(code: &str) -> &'static str {
        match code {
            "no_size" => "its size came to less than one lot",
            "no_price" => "a price it needs was missing",
            "no_equity" => "its size needs the starting money",
            "too_many_open" => "as many were open as the strategy allows",
            "too_many_today" => "the day's entries or orders were used up",
            "lost_too_much" => "it had lost as much as its own limit allows",
            "too_late" => "it was past the time for new entries",
            _ => "the test's rules refused it",
        }
    }

    // The comparison.
    /// Its heading.
    #[must_use]
    pub fn verdict(label: crate::engine::TestLabel, same: u64, theirs: u64) -> String {
        use crate::engine::TestLabel;
        match label {
            TestLabel::Matches => format!("All {} trades match TradingView", count(same)),
            TestLabel::MatchesExcept => format!(
                "{} of {} trades match TradingView",
                count(same),
                count(theirs)
            ),
            TestLabel::DoesNotMatch => format!(
                "It does not match TradingView: {} of {} trades are the same",
                count(same),
                count(theirs)
            ),
            TestLabel::NotCompared => "There was nothing to compare".to_owned(),
        }
    }
    /// The likely reason, already a sentence.
    #[must_use]
    pub fn likely(reason: &str) -> String {
        format!("Likely reason: {reason}")
    }
    /// A figure: the same.
    pub const SAME: &str = "The same";
    /// A figure: only there.
    pub const THEIRS: &str = "TradingView";
    /// A figure: only here.
    pub const OURS: &str = "FlintTrade";
    /// Trades not compared.
    #[must_use]
    pub fn outside(outside: u64, open: u64) -> Option<String> {
        match (outside, open) {
            (0, 0) => None,
            (n, 0) => Some(format!(
                "{} of TradingView's trades are on other days.",
                count(n)
            )),
            (0, n) => Some(format!(
                "{} of TradingView's trades were still open.",
                count(n)
            )),
            (days, open) => Some(format!(
                "{} of TradingView's trades are on other days and {} were still open.",
                count(days),
                count(open)
            )),
        }
    }
    /// Over the trades that differ.
    pub const DIFFERENCES: &str = "Trades that differ";
    /// Over all trades.
    pub const ALL_TRADES: &str = "Trades";
    /// What differs about a trade, by the engine's code.
    #[must_use]
    pub fn differs(kind: &str) -> &'static str {
        match kind {
            "only_theirs" => "Only in TradingView",
            "only_ours" => "Only in FlintTrade",
            "entry_time" => "Entry time",
            "entry_price" => "Entry price",
            "exit_time" => "Exit time",
            "exit_price" => "Exit price",
            "units" => "Size",
            _ => "Something else",
        }
    }
    /// The column of what differs.
    pub const COL_DIFFERS: &str = "What differs";
    /// A column.
    pub const COL_SIDE: &str = "Side";
    /// A column.
    pub const COL_UNITS: &str = "Units";
    /// A column.
    pub const COL_ENTRY: &str = "Entry";
    /// A column.
    pub const COL_EXIT: &str = "Exit";
    /// A column.
    pub const COL_CLOSED: &str = "Closed by";
    /// A column.
    pub const COL_POINTS: &str = "Points";
    /// Bought first.
    pub const LONG: &str = "Buy";
    /// Sold first.
    pub const SHORT: &str = "Sell";
    /// A trade's entry or exit: when and at what price.
    #[must_use]
    pub fn at(time: &str, price: &str) -> String {
        format!("{price} on {time}")
    }
    /// What closed a trade, by the engine's code.
    #[must_use]
    pub fn closed_by(code: &str) -> &'static str {
        match code {
            "reverse" => "An entry the other way",
            "stop" => "Stop",
            "target" => "Target",
            "trail" => "Trailing stop",
            "expired" => "The option expired",
            _ => "Strategy",
        }
    }

    // A script.
    /// It asked for what a test can't give.
    #[must_use]
    pub fn not_possible(what: &str) -> String {
        format!("The script asked for something a test can't give: {what}")
    }
    /// It failed.
    pub const SCRIPT_FAILED: &str = "The script failed. Its own words are below.";
    /// It worked too long.
    pub const SCRIPT_SLOW: &str = "The script worked too long on one candle, so it was ended.";
    /// It was stopped.
    #[must_use]
    pub fn script_stopped(why: &str) -> String {
        format!("The script was ended: {why}")
    }
    /// Over what the result depends on.
    pub const NOTES: &str = "What this depends on";
    /// Over what the script printed.
    pub const PRINTED: &str = "What the script printed";
}

/// Words for the Learn window.
pub mod learn {
    /// The window.
    pub const TITLE: &str = "Learn";
    /// The menu's first group.
    pub const EVERYTHING: &str = "Everything";
    /// Every lesson.
    pub const ALL_LESSONS: &str = "All lessons";
    /// The trading words.
    pub const WORDS: &str = "Trading words";
    /// The menu's second group: lessons by what a person trades.
    pub const BY_KIND: &str = "What you trade";

    /// Someone new.
    pub const LEARNER: &str = "New to trading";
    /// Scalpers.
    pub const SCALPER: &str = "Scalping";
    /// Shares bought and sold the same day.
    pub const INTRADAY_SHARES: &str = "Shares in a day";
    /// Option buyers.
    pub const OPTION_BUYER: &str = "Buying options";
    /// Option sellers.
    pub const OPTION_SELLER: &str = "Selling options";
    /// People who hold shares.
    pub const HOLDER: &str = "Holding shares";
    /// Buy today, sell tomorrow.
    pub const OVERNIGHT: &str = "Overnight";
    /// Swing traders.
    pub const SWING: &str = "Swing trading";
    /// People who bring a portfolio back to its shares on dates.
    pub const REBALANCER: &str = "Rebalancing";
    /// Margin trading facility.
    pub const MTF: &str = "MTF";
    /// Futures traders.
    pub const FUTURES: &str = "Futures";
    /// Arbitrage.
    pub const ARBITRAGE: &str = "Arbitrage";
    /// Results and news.
    pub const RESULTS_NEWS: &str = "Results and news";
    /// IPOs, dividends, splits.
    pub const IPO_EVENTS: &str = "IPOs and events";
    /// Commodities and currency.
    pub const COMMODITY_CURRENCY: &str = "MCX and currency";
    /// People who run strategies.
    pub const ALGO: &str = "Strategies";
    /// Crypto futures and options.
    pub const CRYPTO: &str = "Crypto";

    /// Over the exercise.
    pub const TRY_IT: &str = "Try it";
    /// Over what a lesson's facts come from.
    pub const SOURCES: &str = "Sources";
    /// Back to the list.
    pub const BACK: &str = "Back to the lessons";
    /// The lesson before.
    pub const PREVIOUS: &str = "Previous";
    /// Marks the lesson read and shows the next.
    pub const READ_NEXT: &str = "Mark as read, next lesson";
    /// Marks the last lesson read.
    pub const READ: &str = "Mark as read";
    /// Marks a read lesson as not read.
    pub const NOT_READ: &str = "Mark as not read";
    /// On a lesson read.
    pub const DONE: &str = "Read";
    /// The words' search box, empty.
    pub const FIND_WORD: &str = "Find a word, such as margin or strike";
    /// No word matches.
    pub const NO_WORD: &str = "No word matches";
    /// Under it.
    pub const NO_WORD_DETAIL: &str = "Try a shorter word, or clear the box to see them all.";

    /// The lessons' column.
    pub const LESSON: &str = "Lesson";
    /// The column of who a lesson is for.
    pub const FOR: &str = "For";
    /// The column of how long it takes.
    pub const TIME: &str = "Time";
    /// A lesson for every kind of trader.
    pub const EVERYONE: &str = "Everyone";

    /// Who a lesson is for: two kinds by name, the rest counted.
    #[must_use]
    pub fn who(kinds: &[&str]) -> String {
        match kinds {
            [] => EVERYONE.to_owned(),
            [one] => (*one).to_owned(),
            [one, two] => format!("{one}, {two}"),
            [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
        }
    }

    /// How far a person is through a list of lessons.
    #[must_use]
    pub fn progress(read: usize, of: usize) -> String {
        format!("{read} of {of} read")
    }

    /// How long a lesson, or what is left of a list, takes.
    #[must_use]
    pub fn minutes(minutes: u32) -> String {
        format!("{minutes} min")
    }

    /// What is left of a list.
    #[must_use]
    pub fn left(minutes: u32) -> String {
        format!("about {minutes} min left")
    }

    /// The day a lesson's facts were last checked, already written out.
    #[must_use]
    pub fn checked(day: &str) -> String {
        format!("Facts checked {day}")
    }
}

/// Words for the strategy editor: a saved strategy as blocks and as code.
pub mod strategy_editor {
    // The parts.
    /// The strategy itself: its name, candle and holding.
    pub const ABOUT: &str = "Strategy";
    /// Numbers and choices to change without touching the rules.
    pub const SETTINGS: &str = "Settings";
    /// Values worked out on every candle.
    pub const VALUES: &str = "Values from prices";
    /// Values the rules keep.
    pub const KEPT: &str = "Values the rules keep";
    /// Lists the rules keep.
    pub const LISTS: &str = "Lists the rules keep";
    /// Exits for every entry.
    pub const EXITS: &str = "Exits for every entry";
    /// How a test fills.
    pub const TEST: &str = "How a test fills orders";
    /// The rules.
    pub const RULES: &str = "Rules, when a candle finishes";
    /// Nothing in the rules.
    pub const NO_RULES: &str = "No rules yet. Add one below.";

    // Blocks.
    /// A question.
    pub const IF: &str = "If";
    /// A further question.
    pub const ELSE_IF: &str = "Otherwise, if";
    /// None of them.
    pub const ELSE: &str = "Otherwise";
    /// Gives a value.
    pub const SET: &str = "Set";
    /// Changes a list.
    pub const CHANGE_LIST: &str = "Change a list";
    /// Repeats.
    pub const REPEAT: &str = "Repeat";
    /// Leaves a repeat.
    pub const LEAVE: &str = "Stop repeating";
    /// Opens long.
    pub const BUY: &str = "Buy";
    /// Opens short.
    pub const SELL: &str = "Sell";
    /// New exits.
    pub const PROTECT: &str = "Set exits";
    /// Closes.
    pub const CLOSE: &str = "Close";
    /// The whole position.
    pub const WHOLE_POSITION: &str = "the whole position";
    /// Cancels.
    pub const CANCEL: &str = "Cancel";
    /// Every waiting order.
    pub const ALL_WAITING: &str = "every waiting order";
    /// A line that could not be converted.
    pub const NOT_CONVERTED: &str = "Not converted";
    /// A comment.
    pub const NOTE: &str = "Note";
    /// No exits.
    pub const NO_EXITS: &str = "none";

    // Joining and comparing.
    /// Every condition.
    pub const ALL_TRUE: &str = "All of these are true";
    /// One of them.
    pub const ANY_TRUE: &str = "Any of these is true";
    /// Between conditions that must all hold.
    pub const AND: &str = "and";
    /// Between conditions of which one must hold.
    pub const OR: &str = "or";
    /// Turns a condition round.
    pub const NOT: &str = "not";
    /// `>`.
    pub const ABOVE: &str = "is above";
    /// `>=`.
    pub const AT_LEAST: &str = "is at least";
    /// `<`.
    pub const BELOW: &str = "is below";
    /// `<=`.
    pub const AT_MOST: &str = "is at most";
    /// `==`.
    pub const EQUAL: &str = "is";
    /// `!=`.
    pub const NOT_EQUAL: &str = "is not";
    /// Goes over.
    pub const CROSSES_ABOVE: &str = "crosses above";
    /// Goes under.
    pub const CROSSES_BELOW: &str = "crosses below";
    /// A yes or no by itself.
    pub const IS_TRUE: &str = "is true";
    /// The opposite.
    pub const IS_FALSE: &str = "is not true";

    // The boxes.
    /// Its name.
    pub const NAME: &str = "Name";
    /// Its value.
    pub const VALUE: &str = "Value";
    /// The candle.
    pub const CANDLE: &str = "Candle";
    /// What a candle's length looks like.
    pub const CANDLE_NOTE: &str = "Minutes such as 5m, or 1d or 1w";
    /// Overnight or not.
    pub const HOLDING: &str = "Holding";
    /// Closed the same day.
    pub const INTRADAY: &str = "Closed the same day";
    /// May stay open.
    pub const OVERNIGHT: &str = "May stay overnight";
    /// The person's words.
    pub const COMMENT: &str = "Comment";
    /// Beside a setting.
    pub const LABEL: &str = "Shown as";
    /// The lowest.
    pub const LOWEST: &str = "Lowest";
    /// The highest.
    pub const HIGHEST: &str = "Highest";
    /// The step.
    pub const STEP: &str = "Step";
    /// Yes.
    pub const YES: &str = "Yes";
    /// No.
    pub const NO: &str = "No";
    /// Larger candles.
    pub const ON_CANDLE: &str = "On a larger candle";
    /// What to write there.
    pub const ON_CANDLE_NOTE: &str = "Such as 60m, 1d or 1mo. Empty for the strategy's own";
    /// Another instrument's prices.
    pub const OF_OTHER: &str = "Of another instrument";
    /// What to write there.
    pub const OF_OTHER_NOTE: &str = "Such as NSE_INDEX:NIFTY. Empty for the strategy's own";
    /// It is not an instrument.
    pub const BAD_OTHER: &str = "Give an exchange and a name such as NSE:RELIANCE";
    /// What it starts as.
    pub const START: &str = "Starts as";
    /// How much.
    pub const SIZE_IN: &str = "Size in";
    /// The number.
    pub const HOW_MUCH: &str = "How much";
    /// Lots.
    pub const LOTS: &str = "Lots";
    /// Units.
    pub const UNITS: &str = "Units";
    /// One of the first.
    pub const ONE_LOT: &str = "1 lot";
    /// One of the second.
    pub const ONE_UNIT: &str = "1 unit";
    /// Rupees.
    pub const MONEY: &str = "Rupees";
    /// A share of the account.
    pub const EQUITY: &str = "Percent of the account";
    /// The worst price.
    pub const LIMIT: &str = "Limit price";
    /// The price that sets it off.
    pub const TRIGGER: &str = "Trigger price";
    /// Which option an entry trades.
    pub const OPTION: &str = "Option";
    /// Under it.
    pub const OPTION_NOTE: &str = "In a strategy, every entry picks an option or none does";
    /// It trades what the strategy is on.
    pub const NO_OPTION: &str = "None";
    /// A call.
    pub const CALL: &str = "Call";
    /// A put.
    pub const PUT: &str = "Put";
    /// How far its strike is from the price.
    pub const STRIKES: &str = "Strikes away";
    /// Under it.
    pub const STRIKES_NOTE: &str = "0 is at the price, 2 is two out of the money, -2 two in";
    /// When it expires.
    pub const EXPIRY: &str = "Expires";
    /// The nearest expiry.
    pub const THIS_WEEK: &str = "This week";
    /// The one after.
    pub const NEXT_WEEK: &str = "Next week";
    /// The nearest monthly one.
    pub const THIS_MONTH: &str = "This month";
    /// The monthly one after.
    pub const NEXT_MONTH: &str = "Next month";
    /// The option an entry picks: `call 2 strikes out, this week`.
    #[must_use]
    pub fn option(is_call: bool, strikes: &str, expiry: &str) -> String {
        let right = if is_call { "call" } else { "put" };
        let (within, count) = strikes
            .strip_prefix('-')
            .map_or((false, strikes), |count| (true, count));
        let strike = match (count, within) {
            ("0", _) => "at the price".to_owned(),
            ("1", false) => "1 strike out".to_owned(),
            ("1", true) => "1 strike in".to_owned(),
            (count, false) => format!("{count} strikes out"),
            (count, true) => format!("{count} strikes in"),
        };
        format!("{right} {strike}, {expiry}")
    }
    /// Both may be empty.
    pub const LIMIT_NOTE: &str = "Empty for a market order";
    /// Empty is nothing.
    pub const TRIGGER_NOTE: &str = "Empty to send it at once";
    /// The stop.
    pub const STOP: &str = "Stop";
    /// The target.
    pub const TARGET: &str = "Target";
    /// The trailing stop.
    pub const TRAIL: &str = "Trailing stop";
    /// When it starts.
    pub const TRAIL_AFTER: &str = "Trail starts after";
    /// Not used.
    pub const NONE: &str = "None";
    /// Rupees from the entry.
    pub const POINTS: &str = "Points from entry";
    /// Percent from the entry.
    pub const PERCENT: &str = "Percent from entry";
    /// At a price.
    pub const AT_PRICE: &str = "At a price";
    /// An entry's name.
    pub const ID: &str = "Entry name";
    /// What it is for.
    pub const ID_NOTE: &str = "To close or change this entry alone later";
    /// Which entry.
    pub const WHICH: &str = "Only the entry named";
    /// Empty is all.
    pub const WHICH_NOTE: &str = "Empty for every entry";
    /// A group.
    pub const GROUP: &str = "Group";
    /// What it does.
    pub const GROUP_NOTE: &str = "When one fills, the others waiting are cancelled";
    /// An exit's name.
    pub const EXIT_NAME: &str = "Exit name";
    /// How much to close.
    pub const PART: &str = "How much of it";
    /// All of it.
    pub const ALL_OF_IT: &str = "All of it";
    /// A percentage.
    pub const PART_PERCENT: &str = "Percent";
    /// Units over every entry.
    pub const TOTAL_UNITS: &str = "Units in all";
    /// The counter.
    pub const COUNTER: &str = "Number called";
    /// The first.
    pub const FROM: &str = "From";
    /// The one to stop before.
    pub const TO: &str = "Up to, not including";
    /// Closes everything.
    pub const SQUARE_OFF: &str = "Close everything at";
    /// The last entry.
    pub const LAST_ENTRY: &str = "No entry after";
    /// A time.
    pub const TIME_NOTE: &str = "A time in IST such as 15:15";
    /// The most in a day.
    pub const PER_DAY: &str = "Most entries in a day";
    /// The most at once.
    pub const OPEN_ENTRIES: &str = "Most entries open at once";
    /// Stops the strategy after losing days.
    pub const LOSING_DAYS: &str = "Stop after this many losing days in a row";
    /// The same, said of one.
    #[must_use]
    pub fn after_losing_days(days: &str) -> String {
        format!("stop after {days} losing days in a row")
    }

    // Lists.
    /// What a list holds.
    pub const LIST_OF: &str = "It holds";
    /// Numbers.
    pub const NUMBERS: &str = "Numbers";
    /// True or false.
    pub const YES_OR_NO: &str = "Yes or no";
    /// Words.
    pub const TEXTS: &str = "Words";
    /// Times.
    pub const TIMES: &str = "Times";
    /// Which list.
    pub const LIST: &str = "List";
    /// What is done to it.
    pub const LIST_HOW: &str = "What to do";
    /// A place in it.
    pub const LIST_PLACE: &str = "Place";
    /// How places count.
    pub const LIST_PLACE_NOTE: &str = "0 is the first, -1 the last";
    /// How often.
    pub const LIST_TIMES: &str = "Times";
    /// The list copied.
    pub const LIST_COPY_OF: &str = "List to copy";
    /// Empty copies to the end.
    pub const LIST_END_NOTE: &str = "Empty for its end";
    /// Adds.
    pub const LIST_ADD: &str = "Add a value at the end";
    /// Puts one in.
    pub const LIST_INSERT: &str = "Put a value in at a place";
    /// Replaces one.
    pub const LIST_REPLACE: &str = "Replace the value at a place";
    /// Takes one out.
    pub const LIST_REMOVE: &str = "Take out the value at a place";
    /// Empties it.
    pub const LIST_CLEAR: &str = "Empty it";
    /// Fills it.
    pub const LIST_FILL: &str = "Fill it with one value";
    /// Copies.
    pub const LIST_COPY: &str = "Copy from a list";
    /// Smallest first.
    pub const LIST_SORT_UP: &str = "Order it, smallest first";
    /// Largest first.
    pub const LIST_SORT_DOWN: &str = "Order it, largest first";
    /// The other way round.
    pub const LIST_REVERSE: &str = "Turn it round";
    /// Adds `value`.
    #[must_use]
    pub fn list_add(value: &str) -> String {
        format!("add {value} at the end")
    }
    /// Puts `value` in.
    #[must_use]
    pub fn list_insert(value: &str, at: &str) -> String {
        format!("put {value} in at place {at}")
    }
    /// Replaces what is at `at`.
    #[must_use]
    pub fn list_replace(at: &str, value: &str) -> String {
        format!("make place {at} hold {value}")
    }
    /// Takes out what is at `at`.
    #[must_use]
    pub fn list_remove(at: &str) -> String {
        format!("take out place {at}")
    }
    /// Fills it.
    #[must_use]
    pub fn list_fill(value: &str, times: &str) -> String {
        format!("hold {value}, {times} times")
    }
    /// Copies.
    #[must_use]
    pub fn list_copy(of: &str, from: &str, to: Option<&str>) -> String {
        match to {
            Some(to) => format!("hold what {of} has from place {from} to {to}"),
            None => format!("hold what {of} has from place {from}"),
        }
    }
    /// When a market order fills.
    pub const FILL: &str = "A market order fills";
    /// The next open.
    pub const NEXT_OPEN: &str = "At the next candle's open";
    /// The same close.
    pub const SAME_CLOSE: &str = "At the same candle's close";
    /// The path inside a candle.
    pub const PATH: &str = "Inside a candle, price moves";
    /// The worst.
    pub const WORST_FIRST: &str = "Against the position first";
    /// The nearest.
    pub const NEAREST_FIRST: &str = "To the nearer end first";
    /// How an EMA starts.
    pub const EMA_START: &str = "An EMA starts from";
    /// The average.
    pub const EMA_AVERAGE: &str = "The average of its first values";
    /// The first value.
    pub const EMA_FIRST: &str = "The first value";
    /// The platform's step.
    pub const TICK: &str = "Price step";
    /// How much worse a market order and a stop fill.
    pub const SLIPPAGE: &str = "Market orders and stops fill worse by, in price steps";
    /// When a waiting entry counts what it turns round.
    pub const REVERSAL: &str = "An entry waiting for its price turns round";
    /// As it fills.
    pub const WHEN_FILLED: &str = "What is held when it fills";
    /// As it is placed.
    pub const WHEN_PLACED: &str = "What was held when it was placed";
    /// The line as it was.
    pub const SOURCE: &str = "The line";
    /// Why.
    pub const REASON: &str = "Why";
    /// What to do about it.
    pub const NOT_CONVERTED_DETAIL: &str = "Write the same in FlintTrade's own blocks, then \
        remove this one. The strategy can't start while it is here.";

    // Acting on blocks.
    /// Heads the ways to add.
    pub const ADD: &str = "Add";
    /// A further question.
    pub const ADD_ELSE_IF: &str = "Add an \u{201c}otherwise, if\u{201d}";
    /// What to do otherwise.
    pub const ADD_ELSE: &str = "Add an \u{201c}otherwise\u{201d}";
    /// A condition.
    pub const ADD_CONDITION: &str = "Add a condition";
    /// Takes it away.
    pub const REMOVE: &str = "Remove";
    /// Up one.
    pub const MOVE_UP: &str = "Move up";
    /// Down one.
    pub const MOVE_DOWN: &str = "Move down";
    /// Takes the last change back.
    pub const UNDO: &str = "Undo";
    /// Does it again.
    pub const REDO: &str = "Redo";
    /// A setting.
    pub const ADD_SETTING: &str = "Setting";
    /// A value.
    pub const ADD_VALUE: &str = "Value";
    /// A kept value.
    pub const ADD_KEPT: &str = "Kept value";
    /// A list.
    pub const ADD_LIST: &str = "List";
    /// An if.
    pub const ADD_IF: &str = "If";
    /// A set.
    pub const ADD_SET: &str = "Set a value";
    /// Exits.
    pub const ADD_PROTECT: &str = "Exits";

    // What is wrong.
    /// The name is used.
    #[must_use]
    pub fn name_taken(name: &str) -> String {
        format!("{name} is already used")
    }
    /// It is not a name.
    pub const BAD_NAME: &str = "Use letters, digits and _, starting with a letter";
    /// It is not a number.
    pub const BAD_NUMBER: &str = "Give a number";
    /// It is not a whole number.
    pub const BAD_WHOLE: &str = "Give a whole number";
    /// It is not a time.
    pub const BAD_TIME: &str = "Give a time such as 15:15";
    /// It is not a candle.
    pub const BAD_CANDLE: &str = "Give a candle such as 5m, 1d, 1w or 1mo";
    /// It can't be empty.
    pub const EMPTY: &str = "This can't be empty";
    /// The code has a mistake, so the blocks wait.
    pub const FIX_CODE: &str = "The code has a mistake. The blocks show the strategy as it was \
        before it, and can be changed again once it is fixed.";

    // The screen.
    /// The tab with the boxes of one block.
    pub const BLOCK_TAB: &str = "Block";
    /// The tab with the code.
    pub const CODE_TAB: &str = "Code";
    /// Names the choice between conditions for screen readers.
    pub const JOIN: &str = "How many must be true";
    /// Names a comparison.
    pub const COMPARE: &str = "How they compare";
    /// Names the side.
    pub const SIDE: &str = "Buy or sell";
    /// Takes a condition away.
    pub const DROP_CONDITION: &str = "Remove this condition";
    /// Over the words a value can use.
    pub const WORDS: &str = "Values and calculations you can use";
    /// A new strategy's name.
    pub const NEW_NAME: &str = "New strategy";
    /// The versions.
    pub const VERSIONS: &str = "Versions";
    /// Back from them.
    pub const BACK: &str = "Back to the editor";
    /// While they are read.
    pub const READING_VERSIONS: &str = "Reading the versions";
    /// They could not be read.
    pub const VERSIONS_UNREAD: &str = "The versions could not be read. Try again.";
    /// Under them.
    pub const VERSIONS_DETAIL: &str = "Every version is kept. Opening one puts it in the \
        editor; nothing changes until you save.";
    /// Opens one.
    pub const OPEN: &str = "Open";
    /// It has not been saved.
    pub const NEVER_SAVED: &str = "Not saved yet";
    /// It has changes.
    pub const CHANGED: &str = "Changes not saved";
    /// The version in the editor.
    #[must_use]
    pub fn version(number: i64) -> String {
        format!("Version {number}")
    }
    /// An older version is in the editor.
    #[must_use]
    pub fn opened_version(number: i64) -> String {
        format!("Version {number} is in the editor. Save to make it the newest.")
    }
    /// A save as this version.
    #[must_use]
    pub fn saved_version(number: i64) -> String {
        format!("Saved as version {number}. It is not running.")
    }
    /// Someone saved a newer one.
    #[must_use]
    pub fn newer(number: i64) -> String {
        format!(
            "Not saved. Version {number} was saved in the meantime, from another window or \
             device. Both can be kept as versions."
        )
    }
    /// Opens the newer one in place of the changes.
    #[must_use]
    pub fn open_newer(number: i64) -> String {
        format!("Discard mine and open version {number}")
    }
    /// Saves over it.
    pub const SAVE_MINE: &str = "Save mine as the newest";
    /// Nothing answered.
    pub const SAVE_LOST: &str = "The engine did not answer, so it may or may not be saved. Look \
        at Versions before you save again.";
    /// A new one whose save got no answer.
    pub const NEW_LOST: &str = "The engine did not answer, so it may or may not be saved. Look \
        under Saved before you save again.";
    /// Leaving with changes.
    #[must_use]
    pub fn unsaved(name: &str) -> String {
        format!("{name} has changes that are not saved.")
    }
    /// Stays.
    pub const KEEP_EDITING: &str = "Go on editing";
    /// Leaves them.
    pub const DISCARD: &str = "Discard the changes";
    /// Closes the window without them.
    pub const CLOSE_ANYWAY: &str = "Close without saving";
    /// Signed out.
    pub const SIGNED_OUT: &str = "Sign in to the engine to save it.";
    /// A line in the code.
    #[must_use]
    pub fn at_line(line: usize) -> String {
        format!("Line {line}")
    }

    /// The words that start a line of code, and what each does.
    pub const STATEMENTS: [(&str, &str); 12] = [
        (
            "strategy",
            "the name, the candle and whether it may stay overnight",
        ),
        (
            "setting",
            "a number or choice to change without touching the rules",
        ),
        ("remember", "a value the rules keep from candle to candle"),
        ("list", "a list of values the rules fill and keep"),
        ("exits", "the stop, target and times for every entry"),
        ("test", "how a test fills orders"),
        (
            "on_candle",
            "the rules, followed each time a candle finishes",
        ),
        ("buy", "opens or adds to a bought position"),
        ("sell", "opens or adds to a sold position"),
        ("protect", "sets the exits of an open position"),
        ("close_position", "closes all of the position or part of it"),
        ("cancel", "cancels orders still waiting"),
    ];
}

/// Going to Live: its window, and the notices on the way in and out.
pub mod go_live {
    /// The window's title.
    pub const TITLE: &str = "Go Live";
    /// The Mode menu's item that opens the window.
    pub const MENU_ITEM: &str = "Live…";
    /// What Live means, before anything else.
    pub const REAL_MONEY: &str = "In Live, orders from this desk go to your broker and use real \
        money.";
    /// Above the accounts.
    pub const ACCOUNT: &str = "Account for Live orders";
    /// No account can take an order.
    pub const NO_ACCOUNT: &str = "No broker account is signed in to trade";
    /// What to do about it.
    pub const NO_ACCOUNT_DETAIL: &str = "Sign in to a broker in Brokers, then open this again. \
        A read-only token can't place orders.";
    /// Opens the page the line above names.
    pub const OPEN_BROKERS: &str = "Open Brokers";
    /// More than one account, none picked.
    pub const PICK_ACCOUNT: &str = "Pick the account your Live orders go to.";
    /// The PIN's box.
    pub const PIN: &str = "PIN";
    /// Under the PIN.
    pub const PIN_DETAIL: &str = "Live lasts until you go back to Practice, lock the desk or \
        close FlintTrade.";
    /// The button.
    pub const GO_LIVE: &str = "Go Live";
    /// While the engine is asked.
    pub const GOING_LIVE: &str = "Going Live…";
    /// Leaves the window.
    pub const STAY: &str = "Stay in Practice";
    /// While Live is locked in this version.
    pub const LOCKED: &str = "Live is locked in this version of FlintTrade.";

    // The risk notice, before the first Live.
    /// Its heading, with its date.
    #[must_use]
    pub fn risk_notice(date: &str) -> String {
        format!("Before you trade with real money ({date})")
    }
    /// Above the exchange's own words.
    pub const UNDERTAKING: &str = "The exchange has brokers take this undertaking from everyone \
        who trades through an API:";
    /// The question about it.
    pub const UNDERTAKING_ASKS: &str = "Have you signed it with your broker?";
    /// Yes.
    pub const SIGNED: &str = "Yes, I have signed it";
    /// Not yet.
    pub const NOT_SIGNED: &str = "Not yet, or I am not sure";
    /// What the last answer means.
    pub const NOT_SIGNED_DETAIL: &str = "Ask your broker before you trade. It can refuse orders \
        sent through its API without this.";
    /// Goes on to the PIN.
    pub const NOTICE_READ: &str = "I have read this";
    /// Above the PIN, after the notice.
    pub const PIN_ACCEPTS: &str = "Your PIN also accepts the risk notice you just read.";
    /// A broker FlintTrade has traded through with real money.
    pub const TRIED: &str = "FlintTrade's orders at this broker were tried with real money.";
    /// One it has not.
    pub const NOT_TRIED: &str = "FlintTrade's orders at this broker were not yet tried with real \
        money. Start with the smallest order, and check it in your broker's own app.";

    // What is checked before Live.
    /// The notice's heading on a wrong clock.
    pub const CLOCK: &str = "This computer's clock is wrong";
    /// How far off the clock is, and what follows from it.
    #[must_use]
    pub fn clock_wrong(gap: &str, holds: bool) -> String {
        let then = if holds {
            "New Live orders are on hold until it is right. You can still close positions."
        } else {
            "If it gets worse, new Live orders are put on hold."
        };
        format!("It is {gap}. {then} Turn on automatic time in the computer's settings.")
    }
    /// The broker expects this computer's address.
    pub const ADDRESS_SAME: &str = "This computer's internet address is the one you registered \
        with this broker.";
    /// It expects another.
    pub const ADDRESS_DIFFERENT: &str = "This computer's internet address is not the one you \
        registered with this broker, so it may refuse every order, one that closes a position \
        too. A VPN or a new connection changes it.";
    /// None was typed in.
    pub const ADDRESS_NOT_TOLD: &str = "Most brokers take orders only from an internet address \
        you registered with them. Type yours in Settings, and FlintTrade compares it here.";
    /// It could not be compared.
    pub const ADDRESS_NOT_CHECKED: &str = "This computer's internet address could not be compared \
        with the one you registered.";

    // Why a step was not made.
    /// The PIN is wrong.
    pub const WRONG_PIN: &str = "That PIN is not right. Nothing changed.";
    /// The password is wrong.
    pub const WRONG_PASSWORD: &str = "That password is not right.";
    /// The code is wrong.
    pub const WRONG_CODE: &str = "That code is not right. Type the one the app shows now.";
    /// The account has no PIN.
    pub const NO_PIN: &str = "This account has no PIN yet. Set one in Settings, Security.";
    /// The new authenticator is no longer held.
    pub const START_AGAIN: &str = "FlintTrade was started again, so make the authenticator \
        again and remove the one you just added from your app.";
    /// Too many wrong tries.
    pub const ACCOUNT_LOCKED: &str = "Too many wrong tries, so the account is locked for a while.";
    /// Too many tries in a minute.
    pub const TOO_MANY_TRIES: &str = "Too many tries. Wait a minute, then try again.";
    /// The engine did not answer.
    pub const NOT_RUNNING: &str = "The engine did not answer. Nothing changed.";
    /// The session is over.
    pub const SIGN_IN_AGAIN: &str = "The session ended. Sign in again; the desk opens in Practice.";
    /// Refused without a reason.
    pub const REFUSED: &str = "The engine refused it. Nothing changed.";

    // The authenticator, once per account.
    /// The heading.
    pub const AUTHENTICATOR: &str = "Live needs an authenticator app";
    /// Why, and what happens.
    pub const AUTHENTICATOR_WHY: &str = "It shows a new code every 30 seconds, which FlintTrade \
        asks for when you sign in. You set it up once.";
    /// The password's box.
    pub const PASSWORD: &str = "FlintTrade password";
    /// Makes the authenticator.
    pub const MAKE: &str = "Set up authenticator";
    /// While it is made.
    pub const MAKING: &str = "Setting up…";
    /// Above the key.
    pub const KEY: &str = "Setup key";
    /// What to do with it.
    pub const KEY_DETAIL: &str = "In your authenticator app, add an account with a setup key and \
        type this one. Choose time-based if it asks.";
    /// Above the backup codes.
    pub const BACKUP_CODES: &str = "Backup codes";
    /// What they are for.
    pub const BACKUP_CODES_DETAIL: &str = "Write these down now; they are not shown again. Each \
        works once in place of a code if you lose the app.";
    /// The code's box.
    pub const CODE: &str = "Code from the app";
    /// Confirms it.
    pub const CONFIRM: &str = "Confirm";
    /// While it is confirmed.
    pub const CONFIRMING: &str = "Confirming…";
    /// After it.
    pub const CONFIRMED: &str = "The authenticator is set up. Type your PIN to go Live.";

    // Notices.
    /// The notice's heading on entering Live.
    pub const ENTERED: &str = "Live";
    /// Its text, with the account orders go to.
    #[must_use]
    pub fn entered(account: &str) -> String {
        format!("Orders from this desk now go to {account} and use real money.")
    }
    /// The notice's heading when the desk leaves Live by itself.
    pub const LEFT: &str = "Left Live";
    /// The notice's heading when going back to Practice failed.
    pub const STILL_LIVE: &str = "Still in Live";
    /// Its text.
    pub const STILL_LIVE_DETAIL: &str = "The engine did not go back to Practice. Try again from \
        the Mode menu, or lock the desk.";
    /// The notice's heading when the engine did not confirm the new mode.
    pub const NOT_CONFIRMED: &str = "No mode in effect";
}

/// Words for cancelling an order that has not filled.
pub mod cancel {
    /// The button on the order's row.
    pub const CANCEL: &str = "Cancel";
    /// The same once pressed, until the engine answers.
    pub const CANCELLING: &str = "Cancelling…";
    /// A notice's heading: it is cancelled.
    pub const CANCELLED: &str = "Order cancelled";
    /// A notice's heading: the broker was asked, and has not confirmed it.
    pub const ASKED: &str = "Cancel sent to your broker";
    /// Its text.
    #[must_use]
    pub fn asked(symbol: &str) -> String {
        format!("{symbol}: it can still fill until your broker confirms. Orders shows when it has.")
    }
    /// A notice's heading: the order stands as it was.
    pub const NOT_CANCELLED: &str = "Order not cancelled";
    /// The engine refused without saying why.
    pub const REFUSED: &str = "The engine refused it. The order stands as it was.";
    /// The engine is not running, or the session has ended.
    pub const NOT_ASKED: &str = "The engine did not answer. The order stands as it was.";
    /// A notice's heading: it may or may not be cancelled.
    pub const UNKNOWN: &str = "Cancel not confirmed";
    /// Its text.
    pub const UNKNOWN_DETAIL: &str = "No clear answer came. Check the order in Orders before you \
        try again.";
}

/// Closing one open position from its row in Positions.
pub mod close {
    /// The button on the position's row.
    pub const CLOSE: &str = "Close";
    /// The same once pressed, until the account is read again.
    pub const CLOSING: &str = "Closing…";
}

/// An order sent to the broker account from the desk.
pub mod live_order {
    /// An order's heading once it goes to the broker account.
    pub const SENT: &str = "Live order sent";
    /// Under [`SENT`].
    pub const SENT_DETAIL: &str = "On its way to your broker.";
    /// The heading once the broker has it.
    pub const ACCEPTED: &str = "Your broker has the order";
    /// Under [`ACCEPTED`].
    pub const ACCEPTED_DETAIL: &str = "Orders shows when it fills.";
    /// The heading of an order that was not placed.
    pub const NOT_PLACED: &str = "Live order not placed";
    /// The heading when nobody can say whether it was placed.
    pub const UNKNOWN: &str = "Live order not confirmed";
    /// Under [`UNKNOWN`].
    pub const UNKNOWN_DETAIL: &str = "No clear answer came. Check it in Live orders to check \
        before you send another.";
    /// The journal's word for an order the broker has.
    pub const OUTCOME_ACCEPTED: &str = "At the broker";
    /// The journal's line for an order on its way.
    pub const STATUS_SENT: &str = "Sent, waiting for your broker.";
    /// Refused: no account to send it to.
    pub const NO_ACCOUNT: &str = "No signed-in account is picked for Live orders. Sign in to it \
        in Brokers, or go Live again and pick one. Nothing was sent.";
    /// Refused: a share and its future at once in Live.
    pub const NO_PAIR: &str = "Both orders at once work in Practice only. A broker can fill one \
        and not the other. Nothing was sent.";
    /// Where the ticket's orders go: `account`.
    #[must_use]
    pub fn real_money(account: &str) -> String {
        format!("Orders go to {account} and use real money.")
    }
    /// The ticket's button.
    #[must_use]
    pub fn send(side: &str) -> String {
        format!("{side} in Live")
    }
    /// How a typed limit, or the live price, goes.
    pub const LIMIT_NOTE: &str = "Every Live order is a LIMIT. Leave it empty for the live price.";
}

/// Words for the broker account in Live: its positions and its orders.
pub mod live_account {
    /// More than one account, none picked.
    pub const NO_ACCOUNT: &str = "No account for Live";
    /// Under [`NO_ACCOUNT`].
    pub const NO_ACCOUNT_DETAIL: &str = "Sign in to a broker in Brokers, or pick the account \
        when you go Live.";
    /// Under a broker's sign-in that has ended.
    pub const SIGN_IN_DETAIL: &str = "The broker's sign-in has ended. What you hold there has \
        not changed.";
    /// Under a read that got no answer, or that the broker switched off.
    pub const ASKS_AGAIN: &str = "The desk keeps asking. Your broker's own app shows what you \
        hold now.";
    /// Under [`NO_POSITIONS`](super::portfolio::NO_POSITIONS).
    pub const NO_POSITIONS_DETAIL: &str = "Positions at your broker show here, whichever app \
        you opened them in.";
    /// Under [`NO_ORDERS`](super::desk::NO_ORDERS).
    pub const NO_ORDERS_DETAIL: &str = "Orders at your broker show here, whichever app you \
        placed them in.";
    /// Nothing is waiting.
    pub const NO_OPEN_ORDERS: &str = "No open orders";
    /// Under [`NO_OPEN_ORDERS`].
    pub const NO_OPEN_ORDERS_DETAIL: &str = "Today's orders lists the finished ones.";
    /// The price column of an order at the market.
    pub const MARKET: &str = "Market";
    /// `Trigger 101.50`.
    #[must_use]
    pub fn trigger(price: &str) -> String {
        format!("Trigger {price}")
    }
    /// Part of an order filled: `25 of 75`.
    #[must_use]
    pub fn part_filled(filled: &str, ordered: &str) -> String {
        format!("{filled} of {ordered}")
    }
}

/// Words for Practice on the desk: the Mode chip's menu, why Practice
/// cannot be chosen, and the Practice book.
pub mod practice {
    /// The quit question's line when Practice positions are open.
    #[must_use]
    pub fn quit_with_open(count: usize) -> String {
        let (what, whose) = if count == 1 {
            ("1 Practice position is".to_owned(), "its stop and target")
        } else {
            (
                format!("{count} Practice positions are"),
                "their stops and targets",
            )
        };
        format!("{what} open. While FlintTrade is closed, nothing watches {whose}.")
    }
    /// The Mode chip's menu heading.
    pub const MODE_MENU: &str = "Mode";
    /// The Mode chip's tooltip in Practice.
    pub const CHIP_DETAIL: &str = "Practice: orders from this desk go to the engine's \
        Practice account and are simulated at live prices. Nothing reaches a broker. Live \
        stays locked.";
    /// A notice's heading when Practice could not be chosen.
    pub const NOT_CHOSEN: &str = "Practice not chosen";
    /// The Live item, which stays locked.
    pub const LIVE_LOCKED_ITEM: &str = "Live (locked)";
    /// Under the Mode menu: what the Live lock means here.
    pub const LIVE_LOCKED_DETAIL: &str = "Live stays locked on this desk.";

    // Why Practice cannot be chosen, or why the desk left it.
    /// Not signed in to the engine.
    pub const BLOCKED_SIGNED_OUT: &str = "Press Sign in at the top of the desk to use Practice.";
    /// Signed in, but the session's mode has not been read yet.
    pub const BLOCKED_NOT_READ: &str = "Checking the engine's mode. Try again in a moment.";
    /// The last reading of the session's mode is too old.
    pub const BLOCKED_STALE: &str =
        "The engine's mode has not been confirmed in the last 30 seconds.";
    /// The engine could not say which mode the session is in.
    pub const BLOCKED_UNKNOWN: &str = "The engine could not confirm the session's mode.";
    /// The session is in Live.
    pub const BLOCKED_LIVE: &str = "The engine reports this session as Live, not Practice.";
    /// The session is in Practice.
    pub const BLOCKED_PRACTICE: &str = "The engine reports this session as Practice, not Live.";
    /// No broker session is connected.
    pub const BLOCKED_NO_BROKER: &str = "Connect a broker in Brokers to open Practice.";

    /// The notice heading when the desk leaves Practice by itself.
    pub const LEFT_PRACTICE: &str = "Left Practice";
    /// The notice heading when the desk enters Practice.
    pub const ENTERED_PRACTICE: &str = "Practice";
    /// The notice text on entering Practice.
    pub const ENTERED_PRACTICE_DETAIL: &str = "Orders from this desk now go to the engine's \
        Practice account, simulated at live prices. Nothing reaches a broker. The whole window \
        is framed in the Practice colour while it lasts.";

    // Orders in Practice.
    /// A toast's heading for a Practice order that was refused.
    pub const ORDER_NOT_PLACED: &str = "Practice order not placed";
    /// Refused: no lots, or more than one order may have.
    pub const REFUSED_LOTS: &str =
        "Lots must be from 1 up to your limit for one order. Nothing was sent.";
    /// Refused: the engine has not named this instrument's contract or lot.
    pub const REFUSED_NO_CONTRACT: &str = "The engine has not named a listed contract and lot \
        for this instrument. Nothing was sent.";
    /// Refused: no live price for it is streaming.
    pub const REFUSED_NO_PRICE: &str =
        "No live price for this instrument is streaming. Nothing was sent.";
    /// Refused: its live price is too old.
    pub const REFUSED_STALE_PRICE: &str =
        "The live price is more than 30 seconds old. Nothing was sent.";
    /// Refused at the market: the contract's price step is not known.
    pub const REFUSED_NO_STEP: &str = "The step this contract's prices move in is not known yet, \
        so a price just past the best one can't be worked out. Use LIMIT. Nothing was sent.";
    /// Refused at the send: the engine is not running.
    pub const REFUSED_NOT_RUNNING: &str = "The engine is not running. Nothing was sent.";
    /// The engine refused it and gave no reason.
    pub const ENGINE_REFUSED: &str = "The engine refused it. Nothing was placed.";

    /// A toast's heading for a Practice order on its way.
    pub const ORDER_SENT: &str = "Practice order sent";
    /// The toast's text while the engine's answer is awaited.
    pub const SENT_DETAIL: &str = "Sent to the engine's Practice account. Waiting for its answer.";
    /// A toast's heading for a Practice order the engine placed.
    pub const ORDER_PLACED: &str = "Practice order placed";
    /// Placed and filled.
    pub const FILLED: &str = "Filled in the Practice account at the live price.";
    /// Placed, resting at its limit.
    pub const RESTING: &str = "It waits in the Practice account until the price reaches it.";
    /// A toast's heading when the answer is not known.
    pub const ORDER_UNKNOWN: &str = "Practice order status unknown";
    /// The answer is not known.
    pub const UNKNOWN: &str =
        "No clear answer from the engine. Check Practice orders before trying again.";

    /// The Orders widget's heading for an order sent and not yet answered.
    pub const OUTCOME_SENT: &str = "Sent";
    /// The Orders widget's heading for an order the engine filled.
    pub const OUTCOME_FILLED: &str = "Filled";
    /// The Orders widget's heading for an order resting at its limit.
    pub const OUTCOME_RESTING: &str = "Resting";
    /// The Orders widget's heading when the engine's answer is not known.
    pub const OUTCOME_UNKNOWN: &str = "Not known";

    /// The Orders widget's status for an order sent and not yet answered.
    pub const STATUS_SENT: &str = "Sent, waiting for the engine";
    /// The Orders widget's status for an order the engine filled.
    pub const STATUS_FILLED: &str = "Filled in Practice";
    /// The Orders widget's status for an order resting at its limit.
    pub const STATUS_RESTING: &str = "Resting in Practice";

    /// The band across the top of every window in Practice.
    pub const FRAME_BAND: &str = "Practice. Orders are simulated in the engine's Practice \
        account at live prices. Nothing reaches a broker.";

    /// What the scalper, the option chain and the basket say in Practice.
    pub const BANNER: &str = "Practice: orders are simulated in the engine's Practice account.";

    // The Practice book.
    /// The Positions widget's heading in Practice.
    pub const POSITIONS: &str = "Practice positions";
    /// The Orders widget's heading in Practice.
    pub const ORDERS: &str = "Practice orders today";
    /// No open Practice position.
    pub const NO_POSITIONS: &str = "No open Practice positions.";
    /// No Practice order today.
    pub const NO_ORDERS: &str = "No Practice orders today.";
    /// No order that may still fill.
    pub const NO_OPEN_ORDERS: &str = "No open Practice orders.";
    /// The orders that may still fill, as a tab.
    pub const OPEN_ORDERS: &str = "Open orders";
    /// Every order of the day, as a tab.
    pub const TODAYS_ORDERS: &str = "Today's orders";

    /// Over the Practice account's P&L, with the open positions counted:
    /// `Practice P&L (2)`.
    #[must_use]
    pub fn pnl_of(positions: usize) -> String {
        format!("Practice P&L ({positions})")
    }

    // The P&L dashboard.
    /// The account's whole P&L.
    pub const TOTAL: &str = "Practice P&L";
    /// Under it: since when it counts.
    pub const SINCE_RESET: &str = "Since the account was last reset";
    /// Charges estimated on the fills.
    pub const EST_CHARGES: &str = "Estimated charges";
    /// The P&L with those charges taken off.
    pub const AFTER_CHARGES: &str = "After charges";
    /// The line of the P&L through the day.
    pub const TODAY_LINE: &str = "Today";
    /// Before the line has two points to join.
    pub const LINE_STARTS: &str = "The line starts in a few seconds. It is drawn while FlintTrade \
        is open, so it has no part from before.";
    /// The positions by what they made.
    pub const BY_POSITION: &str = "By position";
    /// The positions with their quantities and prices.
    pub const DETAILS: &str = "Positions";
    /// The button that opens the Journal, for the days before.
    pub const OPEN_JOURNAL: &str = "Open Journal";
    /// Beside today's line: `High +₹900 · Low -₹120`.
    #[must_use]
    pub fn high_low(high: &str, low: &str) -> String {
        format!("High {high} · Low {low}")
    }
    /// Under the open P&L: `2 up, 1 down`.
    #[must_use]
    pub fn up_down(up: usize, down: usize) -> String {
        format!("{up} up, {down} down")
    }
    /// The Practice book has not been read yet.
    pub const NOT_READ: &str = "Reading the Practice account…";
    /// The engine runs no Practice sandbox.
    pub const NOT_OPEN: &str = "The engine's Practice account is not open.";
    /// The session may not read the Practice account.
    pub const NOT_ALLOWED: &str = "This session may not read the Practice account.";
    /// A position that came back from a Practice backup.
    pub const RESTORED: &str = "Restored";
    /// A position whose expiry has passed.
    pub const EXPIRED: &str = "Expired";
    /// When the book was read: `Read at 10:30:08 IST`.
    #[must_use]
    pub fn read_at(clock: &str) -> String {
        format!("Read at {clock}")
    }

    // Column and line labels.
    /// Column: the symbol.
    pub const SYMBOL: &str = "Symbol";
    /// Column: the product.
    pub const PRODUCT: &str = "Product";
    /// Column: net units.
    pub const NET: &str = "Net qty";
    /// Column: the average price.
    pub const AVERAGE: &str = "Avg";
    /// Column: booked P&L.
    pub const REALISED: &str = "Realised";
    /// Column: open P&L.
    pub const OPEN_PNL: &str = "Open P&L";
    /// Column: when an order was placed.
    pub const TIME: &str = "Time";
    /// Column: buy or sell.
    pub const SIDE: &str = "Side";
    /// Column: units ordered.
    pub const QTY: &str = "Qty";
    /// Column: the order type.
    pub const TYPE: &str = "Type";
    /// Column: the limit price.
    pub const PRICE: &str = "Price";
    /// Column: the order's status.
    pub const STATUS: &str = "Status";
    /// Column: the average fill price.
    pub const FILLED_AT: &str = "Filled at";
    /// A market order's price.
    pub const MARKET: &str = "MARKET";
    /// Line: capital free for new orders.
    pub const AVAILABLE: &str = "Available";
    /// Line: margin blocked.
    pub const USED_MARGIN: &str = "Used margin";
    /// Line: realised P&L since the last Practice reset.
    pub const BOOKED: &str = "Realised P&L";
    /// Line: open P&L at the last marks.
    pub const OPEN: &str = "Open P&L";
    /// Line: the Practice MTM the breaker watches.
    pub const MTM: &str = "Practice MTM";
    /// Line: the engine's own kill switch.
    pub const ENGINE_KILL_SWITCH: &str = "Engine kill switch";
    /// The engine's kill switch is on.
    pub const ENGINE_KILL_SWITCH_ON: &str = "On";
    /// The engine's kill switch is off.
    pub const ENGINE_KILL_SWITCH_OFF: &str = "Off";
    /// The engine could not read its kill switch.
    pub const ENGINE_KILL_SWITCH_UNKNOWN: &str = "Unknown";
    /// What the safety widget says in Practice.
    pub const SAFETY_DETAIL: &str = "Practice: the desk's kill switch and MTM breaker \
        refuse new orders before anything is looked at; the breaker watches the Practice \
        account's realised and open P&L. The engine's own kill switch is shown as it reports it.";
    /// What the safety widget says in Practice when the engine keeps the
    /// switch.
    pub const SAFETY_SHARED_DETAIL: &str = "Practice: the engine's own account. No real money.";
}

/// The order ticket: one order at a time, in the mode the desk is in. The
/// ticket shows the mode and never changes it; Live stays locked.
pub mod ticket {
    /// The mode line's label.
    pub const MODE: &str = "Mode";
    /// Under the mode: where it changes.
    pub const MODE_NOTE: &str =
        "The ticket follows the desk's mode. Change it from the Mode chip in the top bar.";
    /// The Live lock's label.
    pub const LIVE_LOCKED: &str = "Live locked";
    /// Why Live is locked, beside the lock.
    pub const LIVE_LOCKED_REASON: &str = "Live unlocks after the Rust order path passes its \
        checks. Nothing on the desk unlocks it.";
    /// The instrument's label.
    pub const INSTRUMENT: &str = "Instrument";
    /// The contract has not been named by the engine.
    pub const CONTRACT_NOT_NAMED: &str = "The engine has not named this contract yet.";
    /// The contract and its lot: `NIFTY22DEC2626000CE · lot of 65`.
    #[must_use]
    pub fn contract(symbol: &str, lot: &str) -> String {
        format!("{symbol} · lot of {lot}")
    }
    /// The side's label.
    pub const SIDE: &str = "Side";
    /// The product's label.
    pub const PRODUCT: &str = "Product";
    /// The order type's label.
    pub const ORDER_TYPE: &str = "Order type";
    /// The live price's label.
    pub const LIVE_PRICE: &str = "Live price";
    /// The live price and when it arrived: `₹181.10 at 10:20:29 IST`.
    #[must_use]
    pub fn live_price(price: &str, clock: &str) -> String {
        format!("{price} at {clock}")
    }
    /// No contract for it yet.
    pub const PRICE_NO_CONTRACT: &str =
        "No live price: the engine has not named this contract yet.";
    /// Nothing streaming for it.
    pub const PRICE_NONE: &str = "No live price is streaming for it.";
    /// Its live price is too old.
    pub const PRICE_STALE: &str = "Its live price is more than 30 seconds old.";
    /// At the market, its price step not known.
    pub const PRICE_NO_STEP: &str = "The step this contract's prices move in is not known yet, so \
        MARKET can't be priced. Use LIMIT.";
    /// A Practice future: at market.
    pub const MARKET_AT_LIVE: &str = "MARKET, filled at the live price.";
    /// A Practice option: a limit at the live price.
    pub const LIMIT_AT_LIVE: &str =
        "LIMIT at the live price, prefilled. It follows the live price until sent.";
    /// A Practice order at the user's own limit.
    pub const LIMIT_YOURS: &str = "LIMIT at your price. It waits until the price gets there.";
    /// A Practice option at the market: a limit past the best price.
    pub const LIMIT_PAST_BEST: &str = "Goes as a LIMIT just past the best price, so it fills at \
        once unless the price runs away.";
    /// The Live layout: a limit within the band.
    pub const LIVE_LIMIT: &str = "Every Live order is a LIMIT within the price band.";
    /// The estimated value's label.
    pub const ESTIMATED_VALUE: &str = "Estimated value";
    /// The price band's label.
    pub const PRICE_BAND: &str = "Price band";
    /// The band: `₹108.66 to ₹253.54`.
    #[must_use]
    pub fn band(low: &str, high: &str) -> String {
        format!("{low} to {high}")
    }
    /// No band is known.
    pub const BAND_UNKNOWN: &str = "No price range is known for this contract. The exchange can refuse a limit far from the \
        last price.";
    /// The limit is outside the band.
    pub const OUTSIDE_BAND: &str = "NSE refuses a buy above this range or a sell below it.";
    /// The limit does not read as rupees.
    pub const PRICE_NOT_READ: &str = "Enter the limit in rupees, such as 181.05.";
    /// The limit is zero or less.
    pub const PRICE_NOT_POSITIVE: &str = "The limit must be above zero.";
    /// The lots do not read as a whole number.
    pub const LOTS_NOT_READ: &str = "Lots must be a whole number, 1 or more.";
    /// A count of lots: `1 lot`, `2 lots`.
    #[must_use]
    pub fn lots(count: &str, one: bool) -> String {
        if one {
            format!("{count} lot")
        } else {
            format!("{count} lots")
        }
    }
    /// Lots and what each holds: `2 lots of 100 barrels`.
    #[must_use]
    pub fn lots_of(lots: &str, lot: &str) -> String {
        format!("{lots} of {lot}")
    }
    /// What happens to a commodity that ends in goods.
    pub const DELIVERY: &str = "Delivery";
    /// Practice never holds one into it.
    pub const BEFORE_DELIVERY: &str = "Closed before it starts";
    /// No broker's documents say whether a commodity's quantity is lots.
    pub const NO_LIVE_COMMODITY: &str = "FlintTrade sends no commodity orders to a broker yet. \
        Try it in Practice.";
    /// Nor a currency's.
    pub const NO_LIVE_CURRENCY: &str = "FlintTrade sends no currency orders to a broker yet. \
        Try it in Practice.";
    /// Lots and units: `2 lots · 130 units`.
    #[must_use]
    pub fn units(lots: &str, units: &str) -> String {
        format!("{lots} · {units} units")
    }
    /// A typed limit between two price steps: `Goes as ₹181.10. Prices here
    /// move in steps of ₹0.05.`
    #[must_use]
    pub fn snapped(price: &str, step: &str) -> String {
        format!("Goes as {price}. Prices here move in steps of {step}.")
    }
    /// The stop-loss field's label.
    pub const STOP_LOSS: &str = "Stop-loss";
    /// The target field's label.
    pub const TARGET: &str = "Target";
    /// The label of the step in which the stop follows the price.
    pub const TRAIL_STEP: &str = "Trail step";
    /// The exits' note where the broker takes one with an order.
    pub const EXITS_EITHER: &str = "Optional. A stop-loss or a target to go with this order. This \
        broker takes one of them.";
    /// The exits' note where the broker takes both with an order.
    pub const EXITS_WHOLE: &str = "Optional. A stop-loss, a target or both to go with this order. \
        With both, a trail step makes the stop follow the price.";
    /// The exits' note with one of them typed.
    pub const EXITS_ONE: &str = "FlintTrade sends it to the exchange as this order fills, so keep \
        FlintTrade running until then. It ends with the day.";
    /// The exits' note with both of them typed.
    pub const EXITS_BOTH: &str = "The broker holds both from the start, also while FlintTrade is \
        closed, and cancels one when the other fills.";
    /// The exits' note with a trail step typed.
    pub const EXITS_TRAIL: &str = "The broker holds both, and moves the stop by this step as the \
        price moves your way. If part of the position is closed or part of this order is \
        cancelled, FlintTrade places the stop again and it then stays where it is.";
    /// One of them does not read.
    pub const EXIT_NOT_READ: &str = "Enter the stop-loss, target and trail step in rupees above \
        zero, such as 175.50.";
    /// The exits' note in Practice, with nothing typed.
    pub const EXITS_PRACTICE: &str = "Optional. A stop-loss, a target or both to go with this \
        order.";
    /// The same with one typed.
    pub const EXITS_WATCHED: &str = "FlintTrade watches the price once this order has filled, \
        and closes at the market when it is reached. Keep FlintTrade running. See Manage in \
        Positions.";
    /// A stop measured from the fill goes with no Live order.
    pub const EXIT_GAP_IN_LIVE: &str = "The preset stop works in Practice only for now. Nothing \
        was sent.";
    /// A stop that follows the price goes with no Practice order.
    pub const EXIT_TRAIL_IN_PRACTICE: &str = "A stop that follows the price isn't available in \
        Practice. Nothing was sent.";
    /// The broker takes one.
    pub const EXIT_ONE_ONLY: &str = "This broker takes a stop-loss or a target with an order, not \
        both. Clear one of them.";
    /// The broker's stop does not follow the price.
    pub const EXIT_NO_TRAIL: &str = "This broker's stop doesn't follow the price. Clear the trail \
        step.";
    /// A trail step alone.
    pub const EXIT_TRAIL_NEEDS_BOTH: &str = "A trail step needs both a stop-loss and a target.";
    /// The trail step is too wide.
    pub const EXIT_TRAIL_TOO_WIDE: &str = "The trail step can't be wider than the stop-loss lies \
        from the order's price.";
    /// A buy's stop.
    pub const STOP_BELOW: &str = "The stop-loss of a buy must be below the order's price.";
    /// A sell's stop.
    pub const STOP_ABOVE: &str = "The stop-loss of a sell must be above the order's price.";
    /// A buy's target.
    pub const TARGET_ABOVE: &str = "The target of a buy must be above the order's price.";
    /// A sell's target.
    pub const TARGET_BELOW: &str = "The target of a sell must be below the order's price.";
    /// What went with an order: `Stop-loss ₹170.00, target ₹200.00.`
    #[must_use]
    pub fn sent_with(stop: Option<&str>, target: Option<&str>) -> String {
        match (stop, target) {
            (Some(stop), Some(target)) => format!("Stop-loss {stop}, target {target}."),
            (Some(stop), None) => format!("Stop-loss {stop}."),
            (None, Some(target)) => format!("Target {target}."),
            (None, None) => String::new(),
        }
    }
    /// The quantity's label for a share.
    pub const SHARES: &str = "Shares";
    /// A count of shares: `1 share`, `40 shares`.
    #[must_use]
    pub fn shares(count: &str, one: bool) -> String {
        if one {
            format!("{count} share")
        } else {
            format!("{count} shares")
        }
    }
    /// A share and where it trades: `ITC on NSE`.
    #[must_use]
    pub fn share(symbol: &str, exchange: &str) -> String {
        format!("{symbol} on {exchange}")
    }
    /// Shares that do not read as a whole number.
    pub const SHARES_NOT_READ: &str = "Shares must be a whole number, 1 or more.";
    /// Shares held to the most one order may carry.
    pub const SHARES_HELD_HIGH: &str = "Held to 50,000 shares, the most one order may have.";
    /// Shares held to the fewest one order may carry.
    pub const SHARES_HELD_LOW: &str = "Held to 1 share, the fewest one order may carry.";
    /// One less share.
    pub const FEWER_SHARES: &str = "One share fewer";
    /// One more share.
    pub const MORE_SHARES: &str = "One share more";
    /// Lots held to the most one order may carry.
    pub const LOTS_HELD_HIGH: &str = "Held to the most lots one order may have.";
    /// Lots held to the fewest one order may carry.
    pub const LOTS_HELD_LOW: &str = "Held to 1 lot, the fewest one order may carry.";
    /// The gate's line's label.
    pub const ORDER_GATE: &str = "Order gate";
    /// The gate would send it now.
    pub const READY: &str = "Ready: the order gate would send this to the engine's Practice \
        account now.";
    /// The gate would send it now, in Live.
    pub const READY_LIVE: &str = "Ready: the order gate would send this to your broker now.";
    /// The gate would refuse it: no mode.
    pub const NOT_READY_NO_MODE: &str =
        "No mode is in effect. Choose Practice from the Mode chip in the top bar.";
    /// The button in Practice: `Buy in Practice`.
    #[must_use]
    pub fn send(side: &str, practice: bool) -> String {
        if practice {
            format!("{side} in Practice")
        } else {
            side.to_owned()
        }
    }
    /// One less lot.
    pub const FEWER_LOTS: &str = "One lot fewer";
    /// One more lot.
    pub const MORE_LOTS: &str = "One lot more";
    /// The last order's label.
    pub const LAST_ORDER: &str = "Last order";
    /// What the last order was: `BUY 2 lots NIFTY 26,000 CE at 10:20:30 IST`.
    #[must_use]
    pub fn last_order(side: &str, lots: &str, symbol: &str, clock: &str) -> String {
        format!("{side} {lots} {symbol} at {clock}")
    }
}

/// The Studio window: the desk's connection to Unsloth Studio, which the
/// user installs and runs with Studio's own installer.
pub mod studio {
    /// The window's title and menu item.
    pub const TITLE: &str = "Unsloth Studio";

    // The tabs.
    /// The connection tab: the address, the key, Connect and Disconnect.
    pub const CONNECTION_TAB: &str = "Connection";

    /// Under the title.
    pub const ABOUT: &str = "Unsloth Studio runs chat, model loading and training. Install \
        and start it with its own installer, on this computer or on another machine on your own \
        network. Make an API key in Unsloth Studio, then connect the desk to it here.";
    /// Above the boxes.
    pub const SAFETY_NOTE: &str = "Nothing here places an order. The key is kept in memory \
        only, never written down, and is forgotten when you disconnect or close the desk.";
    /// How to reach a Studio on another machine.
    pub const ANOTHER_MACHINE: &str = "Unsloth Studio on another machine: start it there with its own \
        --host option on a private network such as Tailscale, then type that machine's address \
        here. Plain http is taken only for this computer and private networks; use https for \
        anything else.";

    // The boxes and buttons.
    /// The address box's label.
    pub const ADDRESS_BOX: &str = "Unsloth Studio's address";
    /// The key box's label.
    pub const KEY_BOX: &str = "API key";
    /// The key box's hint.
    pub const KEY_HINT: &str = "sk-unsloth-…";
    /// Under the key box.
    pub const KEY_BOX_DETAIL: &str = "Make a key in Unsloth Studio's own settings and paste it here. \
        The desk keeps it in memory only.";
    /// Checks the address and the key.
    pub const CONNECT: &str = "Connect";
    /// Drops the key from memory.
    pub const DISCONNECT: &str = "Disconnect";
    /// Opens Studio's own screens in the browser.
    pub const OPEN: &str = "Open Unsloth Studio in browser";

    // The lines.
    /// Where the connection stands.
    pub const STATUS: &str = "Status";
    /// Its address.
    pub const ADDRESS: &str = "Address";
    /// The key.
    pub const KEY: &str = "Key";
    /// The release the desk was written for.
    pub const VERSION: &str = "Written for";
    /// Under [`VERSION`].
    pub const VERSION_DETAIL: &str = "The Unsloth Studio release the desk's screens were checked \
        against. Another release may answer differently.";

    // Where the connection stands.
    /// Not connected.
    pub const NOT_CONNECTED: &str = "Not connected";
    /// Under [`NOT_CONNECTED`].
    pub const NOT_CONNECTED_DETAIL: &str = "Type Unsloth Studio's address and an API key, then press \
        Connect.";
    /// Checking.
    pub const CONNECTING: &str = "Connecting";
    /// Connected.
    pub const CONNECTED: &str = "Connected";
    /// The key was refused.
    pub const KEY_REFUSED: &str = "Key refused";
    /// Studio could not be reached.
    pub const UNREACHABLE: &str = "Unsloth Studio not reachable";

    // Why an address was refused.
    /// Nothing typed.
    pub const ADDRESS_EMPTY: &str = "type Unsloth Studio's address";
    /// Not an address.
    pub const ADDRESS_NOT_AN_ADDRESS: &str = "write it as http://host:port or https://host:port";
    /// Another scheme.
    pub const ADDRESS_SCHEME: &str = "only http and https are taken";
    /// A user name or password in it.
    pub const ADDRESS_USER_INFO: &str = "leave out the name and anything else before an @";
    /// A path.
    pub const ADDRESS_PATH: &str = "leave out any path after the port";
    /// A query.
    pub const ADDRESS_QUERY: &str = "leave out anything after a ?";
    /// A fragment.
    pub const ADDRESS_FRAGMENT: &str = "leave out anything after a #";
    /// A bad host.
    pub const ADDRESS_HOST: &str = "the host is not an IP address or a machine name";
    /// A bad port.
    pub const ADDRESS_PORT: &str = "the port must be a number from 1 to 65535";
    /// An address nothing listens on.
    pub const ADDRESS_UNUSABLE: &str = "no server can be reached at that address";
    /// Plain http with a name.
    pub const ADDRESS_HTTP_NAME: &str = "for plain http, type the machine's IP address, not \
        its name, or use https";
    /// Plain http off the private ranges.
    pub const ADDRESS_HTTP_PUBLIC: &str = "plain http is taken only for this computer and \
        private networks; use https";

    // Why the key was refused.
    /// No key typed.
    pub const KEY_MISSING: &str = "Paste an API key made in Unsloth Studio.";
    /// Not a Studio key.
    pub const KEY_NOT_A_KEY: &str =
        "That is not an Unsloth Studio key. Unsloth Studio's keys start sk-unsloth-.";
    /// Studio refused it.
    pub const KEY_REFUSED_DETAIL: &str = "Unsloth Studio did not accept the key. It may have been \
        revoked or have run out. Make a new one in Unsloth Studio and connect again.";

    // Why Studio could not be reached.
    /// Nothing answered.
    pub const UNREACHABLE_NO_ANSWER: &str = "Nothing answered at that address. Check that \
        Unsloth Studio is running there and that this computer can reach it.";
    /// Another program answered.
    pub const UNREACHABLE_NOT_STUDIO: &str = "Something answered at that address, but it is \
        not Unsloth Studio.";
    /// The encrypted connection failed.
    pub const UNREACHABLE_SECURE: &str = "The encrypted connection could not be made. The \
        server's certificate may not be trusted by this computer, or it may not speak https.";
    /// Studio answered with an error.
    pub const UNREACHABLE_FAILED: &str = "Unsloth Studio answered with an error. Its own log may say \
        why.";

    // The address and the key.
    /// Over https.
    pub const ENCRYPTED: &str = "Encrypted (https)";
    /// Over plain http.
    pub const NOT_ENCRYPTED: &str = "Not encrypted (plain http): this computer or a private \
        network only";
    /// A key is held.
    pub const KEY_HELD: &str = "Held in memory";
    /// No key held.
    pub const KEY_NONE: &str = "None";
    /// Under the key line.
    pub const KEY_DETAIL: &str = "Never written to disk or to a log. It moves to FlintTrade's \
        vault once the desk opens the vault.";

    /// An inference-only key.
    pub const KEY_INFERENCE_ONLY: &str = "That key is inference only: it can chat, but it cannot \
        read the computer, load models or train. Make a key with full access in Unsloth \
        Studio's Settings > API and connect with that one.";
    /// The example's placeholder.
    pub const KEY_PLACEHOLDER: &str = "That is the example's placeholder key. Make a real key in \
        Unsloth Studio's Settings > API and paste it here.";

    // What was read from Studio.
    /// Refreshes the reading.
    pub const REFRESH: &str = "Read again";
    /// Studio's own release.
    pub const STUDIO_RELEASE: &str = "Unsloth Studio";
    /// Under [`STUDIO_RELEASE`] when it is the pinned one.
    pub const RELEASE_SAME: &str = "The release the desk was written for.";
    /// Under [`STUDIO_RELEASE`] for another release.
    pub const RELEASE_OTHER: &str = "Not the release the desk was written for. Most screens \
        should still work; update Unsloth Studio with its own installer if something does not.";
    /// Under [`STUDIO_RELEASE`] for a build from source.
    pub const RELEASE_SOURCE: &str = "Built from Unsloth's source, not a release: it may answer \
        differently from the release the desk was written for.";
    /// Its health.
    pub const HEALTH: &str = "Health";
    /// Ready.
    pub const HEALTH_READY: &str = "Ready";
    /// Not ready.
    pub const HEALTH_NOT_READY: &str = "Not ready";
    /// Chat only.
    pub const HEALTH_CHAT_ONLY: &str = "Ready for chat; cannot train here";
    /// Still detecting.
    pub const HEALTH_DETECTING: &str = "Still detecting the graphics card: whether it can train \
        is not known yet.";
    /// Tools paused.
    pub const TOOLS_PAUSED: &str =
        "Unsloth Studio's own tools are paused. The desk never uses them.";
    /// The computer.
    pub const COMPUTER: &str = "Computer";
    /// A graphics card.
    pub const GPU: &str = "Graphics card";
    /// No card.
    pub const NO_GPU: &str = "None Unsloth Studio can use";
    /// An unknown figure.
    pub const UNKNOWN: &str = "unknown";

    // Studio's own settings that bear on the decision model.
    /// How models are kept.
    pub const MODELS_KEPT: &str = "Models kept";
    /// Idle unloading.
    pub const UNLOADING: &str = "Unloading";
    /// The date in chat prompts.
    pub const DATE_IN_CHATS: &str = "Date in chats";
    /// On.
    pub const ON: &str = "On";
    /// Off.
    pub const OFF: &str = "Off";
    /// Under a setting the desk only reads.
    pub const SETTINGS_IN_STUDIO: &str =
        "Change it in Unsloth Studio's own Settings; the desk only reads it.";
    /// Under [`UNLOADING`] when Studio may unload or swap models by itself.
    pub const UNLOADING_WARN: &str = "Unsloth Studio may unload or swap a model by itself, the \
        decision model included, and new orders then wait until it is loaded again. Turn this \
        off in Unsloth Studio's Settings outside market hours.";
    /// Under [`DATE_IN_CHATS`] when on.
    pub const DATE_IN_CHATS_ON: &str = "Unsloth Studio puts today's date into chat prompts, so a \
        back-test through chat sees the real date. The decision model is not affected.";

    /// `One at a time · 97% of graphics memory`.
    #[must_use]
    pub fn models_kept(mode: Option<&str>, share: Option<f64>) -> String {
        let mut parts = Vec::new();
        if let Some(mode) = mode {
            parts.push(
                match mode {
                    "off" => "One at a time",
                    "fit" => "Several when they fit",
                    "always" => "Several always",
                    _ => UNKNOWN,
                }
                .to_owned(),
            );
        }
        if let Some(share) = share {
            parts.push(format!("{:.0}% of graphics memory", share * 100.0));
        }
        parts.join(" · ")
    }

    /// `Never`, `After 10 min idle`, `… · loads the model a request names`.
    #[must_use]
    pub fn unloading(idle_seconds: u64, by_request: bool) -> String {
        let idle = if idle_seconds == 0 {
            "Never".to_owned()
        } else if idle_seconds.is_multiple_of(60) {
            format!("After {} min idle", idle_seconds / 60)
        } else {
            format!("After {idle_seconds} s idle")
        };
        if by_request {
            format!("{idle} · loads the model a request names")
        } else {
            idle
        }
    }

    /// `Unsloth Studio says it can chat but not train on this computer (no_gpu).`
    #[must_use]
    pub fn chat_only(reason: &str) -> String {
        format!("Unsloth Studio says it can chat but not train on this computer ({reason}).")
    }

    /// `Windows-11, 16 cores, 8% busy`.
    #[must_use]
    pub fn computer(platform: Option<&str>, cores: Option<u32>, busy: Option<f64>) -> String {
        let mut parts = vec![platform.unwrap_or(UNKNOWN).to_owned()];
        if let Some(cores) = cores {
            parts.push(format!("{cores} cores"));
        }
        if let Some(busy) = busy {
            parts.push(format!("{busy:.0}% busy"));
        }
        parts.join(", ")
    }

    /// `Memory 19.4 GB free of 31.9 GB · Disk 412.8 GB free of 1000.2 GB`.
    #[must_use]
    pub fn memory_and_disk(memory: Option<(f64, f64)>, disk: Option<(f64, f64)>) -> String {
        let part = |what: &str, figures: Option<(f64, f64)>| {
            figures.map_or_else(
                || format!("{what} {UNKNOWN}"),
                |(free, total)| format!("{what} {free:.1} GB free of {total:.1} GB"),
            )
        };
        format!("{} · {}", part("Memory", memory), part("Disk", disk))
    }

    /// `Unsloth Studio computes on cpu.`
    #[must_use]
    pub fn computes_on(backend: &str) -> String {
        format!("Unsloth Studio computes on {backend}.")
    }

    /// `Memory 2.4 GB of 8.0 GB in use · 12% busy · 48 °C`.
    #[must_use]
    pub fn gpu(
        used: Option<f64>,
        total: Option<f64>,
        busy: Option<f64>,
        temperature: Option<f64>,
    ) -> String {
        let total = total.map_or_else(|| UNKNOWN.to_owned(), |t| format!("{t:.1} GB"));
        let mut parts = vec![used.map_or_else(
            || format!("Memory in use {UNKNOWN} of {total}"),
            |u| format!("Memory {u:.1} GB of {total} in use"),
        )];
        if let Some(busy) = busy {
            parts.push(format!("{busy:.0}% busy"));
        }
        if let Some(t) = temperature {
            parts.push(format!("{t:.0} °C"));
        }
        parts.join(" · ")
    }

    /// `Address refused: leave out any path after the port`.
    #[must_use]
    pub fn address_refused(reason: &str) -> String {
        format!("Address refused: {reason}")
    }

    /// `2026.12.14 (01bb3ee)`.
    #[must_use]
    pub fn version(release: &str, commit: &str) -> String {
        let short: String = commit.chars().take(7).collect();
        format!("{release} ({short})")
    }
}

/// The Assistant: a chat with a model in the Studio the desk is connected
/// to, in the Studio window's Assistant tab and the Assistant widget.
pub mod assistant {
    /// The Studio window's tab.
    pub const TAB: &str = "Assistant";
    /// Under the tab's title, and the widget's empty chat.
    pub const ABOUT: &str = "Chat with a model in the Unsloth Studio the desk is connected to, on this \
        computer or on your own network. The conversation is kept only until the desk closes.";
    /// What the Assistant cannot do.
    pub const NO_ORDERS: &str = "The Assistant reads and writes text only. It cannot see your \
        account, and it never places, changes or cancels an order.";

    // The models.
    /// The picker's heading.
    pub const MODELS: &str = "Models";
    /// Asks Studio for its models again.
    pub const REFRESH: &str = "Refresh list";
    /// Loads a model into memory.
    pub const LOAD: &str = "Load";
    /// Takes a model out of memory.
    pub const UNLOAD: &str = "Unload";
    /// Sends the chat to a loaded model.
    pub const CHOOSE: &str = "Use for chat";
    /// The model the chat goes to.
    pub const CHOSEN: &str = "In use";
    /// In memory.
    pub const LOADED: &str = "Loaded";
    /// Not in memory.
    pub const NOT_LOADED: &str = "Not loaded";
    /// Being loaded.
    pub const LOADING: &str = "Loading";
    /// Being taken out of memory.
    pub const UNLOADING: &str = "Unloading";
    /// No models in Studio.
    pub const NO_MODELS: &str = "No models yet. Download one in Unsloth Studio's own screens, then \
        press Refresh list.";
    /// Under the picker.
    pub const MODELS_DETAIL: &str = "Loading and unloading go through the desk's engine \
        side. Chat goes through the Assistant's side, which the desk lets only chat and list \
        models.";

    // The chat.
    /// You.
    pub const YOU: &str = "You";
    /// The model.
    pub const ASSISTANT: &str = "Assistant";
    /// The message box.
    pub const HINT: &str = "Ask the Assistant";
    /// Sends the message.
    pub const SEND: &str = "Send";
    /// Stops the answer being written.
    pub const STOP: &str = "Stop";
    /// Clears the conversation.
    pub const NEW_CHAT: &str = "New chat";
    /// An empty conversation.
    pub const EMPTY: &str = "No messages yet";
    /// Under an answer being written.
    pub const WRITING: &str = "Writing";
    /// Under an answer that was stopped.
    pub const STOPPED: &str = "You stopped this answer.";
    /// Asking Studio for its models.
    pub const LISTING: &str = "Asking Unsloth Studio for its models";

    // Where the Assistant stands, and what went wrong.
    /// Not connected to Studio.
    pub const NOT_CONNECTED: &str = "The desk is not connected to Unsloth Studio. Connect in the Unsloth Studio \
        window's Connection tab.";
    /// Checking the connection.
    pub const CONNECTING: &str = "Connecting to Unsloth Studio";
    /// No model loaded.
    pub const NO_MODEL: &str =
        "Load a model in the Unsloth Studio window's Assistant tab to start.";
    /// Studio refused the key.
    pub const KEY_REFUSED: &str = "Unsloth Studio did not accept the key. The desk has dropped it; \
        connect again in the Unsloth Studio window with a key made in Unsloth Studio.";
    /// The key cannot do that.
    pub const FORBIDDEN: &str = "Unsloth Studio refused: the desk's key cannot do that.";
    /// Studio went quiet.
    pub const TIMED_OUT: &str = "Unsloth Studio stopped answering.";
    /// Nothing answered at Studio's address.
    pub const NO_ANSWER: &str = "Unsloth Studio did not answer at its address. Check that it is \
        running, then connect again.";
    /// The answer stopped part way.
    pub const BROKE_OFF: &str = "The answer stopped part way.";
    /// The answer was too long.
    pub const TOO_LARGE: &str = "The answer was too long for the desk to read.";
    /// An answer the desk cannot read.
    pub const UNREADABLE: &str = "Unsloth Studio answered in a way the desk cannot read.";

    /// `Studio said: No model loaded.`
    #[must_use]
    pub fn studio_said(detail: &str) -> String {
        let detail = detail.trim();
        if detail.is_empty() {
            return "Unsloth Studio could not answer.".to_owned();
        }
        let detail: String = detail.chars().take(300).collect();
        if detail.ends_with(['.', '!', '?']) {
            format!("Unsloth Studio said: {detail}")
        } else {
            format!("Unsloth Studio said: {detail}.")
        }
    }

    /// Another model answered.
    #[must_use]
    pub fn wrong_model(answered: &str) -> String {
        let answered: String = answered.chars().take(120).collect();
        format!(
            "Another model ({answered}) answered, so the answer is not shown. Refresh the list \
             and choose a loaded model."
        )
    }

    /// `Ready: unsloth/gemma-3-1b-it`.
    #[must_use]
    pub fn ready(model: &str) -> String {
        format!("Ready: {model}")
    }

    /// While a model loads.
    #[must_use]
    pub fn loading(model: &str) -> String {
        format!("Loading {model}. A large model can take a few minutes.")
    }

    /// While a model is taken out of memory.
    #[must_use]
    pub fn unloading(model: &str) -> String {
        format!("Unloading {model}")
    }
}

/// The Studio window's Decision model tab: which model admits new orders
/// through Unsloth Studio's Decision API.
pub mod decision_model {
    /// The Studio window's tab.
    pub const TAB: &str = "Decision model";
    /// Under the tab's title.
    pub const ABOUT: &str = "The decision model reads each new order's note and answers \
        a few questions about it before the order goes on. Any model Unsloth Studio's \
        Decision API serves can be the decision model, your own fine-tuned ones included. \
        Laya is the starting choice. FlintTrade has Unsloth Studio make a second key for it, \
        which can ask models and nothing more, and gives that key to the engine.";
    /// What it never touches.
    pub const CLOSING_NOTE: &str = "Closing a position, reduce-only orders, the square-off \
        and the kill switch never wait for the decision model.";

    // The list.
    /// The list's heading.
    pub const MODELS: &str = "Models";
    /// Asks Studio for its list again.
    pub const REFRESH: &str = "Refresh list";
    /// Makes a model the decision model.
    pub const USE: &str = "Use this model";
    /// The model in use.
    pub const IN_USE: &str = "In use";
    /// Loaded and in use.
    pub const LOADED: &str = "Loaded";
    /// Configured but not in memory.
    pub const NOT_LOADED: &str = "Loads on the first decision";
    /// Being loaded.
    pub const LOADING: &str = "Loading";
    /// Studio cannot run it here.
    pub const UNAVAILABLE: &str = "Cannot run here";
    /// Can be chosen.
    pub const AVAILABLE: &str = "Available";
    /// No models listed.
    pub const NO_MODELS: &str = "Unsloth Studio listed no decision models. Press Refresh list, \
        or check its Decision API settings.";
    /// Studio is not connected.
    pub const NOT_READ: &str = "Connect Unsloth Studio to see the models it can serve.";
    /// Asking Studio.
    pub const READING: &str = "Asking Unsloth Studio for its decision models";
    /// Changing the model.
    pub const SWITCHING: &str = "Changing the decision model in Unsloth Studio";
    /// One of the user's own fine-tunes.
    pub const OWN_MODEL: &str = "Your fine-tuned model";

    // Size and fit.
    /// The size is not known.
    pub const SIZE_UNKNOWN: &str = "Size not given";
    /// The columns' headings.
    pub const HEADINGS: [&str; 6] = [
        "Model",
        "Size",
        "Graphics card",
        "Runs on",
        "Licence",
        "Now",
    ];
    /// Fits an 8 GB graphics card.
    pub const FITS: &str = "Fits in 8 GB";
    /// Fits with a smaller context.
    pub const TIGHT: &str = "Tight in 8 GB";
    /// Does not fit.
    pub const TOO_BIG: &str = "Too big for 8 GB";
    /// Needs a Mac.
    pub const APPLE_ONLY: &str = "Needs Apple Silicon";
    /// No size known.
    pub const FIT_UNKNOWN: &str = "Not known";

    // Where it runs.
    /// On the processor.
    pub const ON_CPU: &str = "The processor";
    /// On the GPU, free.
    pub const ON_GPU: &str = "The graphics card";
    /// On the GPU, blocked by training.
    pub const GPU_TRAINING: &str = "Blocked by training";
    /// On the GPU, beside chat.
    pub const GPU_CHAT: &str = "Shared with chat";

    /// The line that says where the model in use runs.
    pub const RUNS_ON: &str = "Runs on";
    /// What each means for the model in use.
    pub const ON_CPU_MEANS: &str = "Training and chat never push it out.";
    /// Blocked by training.
    pub const GPU_TRAINING_MEANS: &str = "Decisions wait, and AI's new orders are refused, until \
        the training run ends.";
    /// Beside chat.
    pub const GPU_CHAT_MEANS: &str = "Chat can push it out of the graphics card.";

    // Licence.
    /// The line about the model in use's licence.
    pub const LICENCE: &str = "Licence";
    /// A licence the catalog does not mark.
    pub const LICENCE_NOT_MARKED: &str = "See the model's card";
    /// Never a default.
    pub const NOT_DEFAULT: &str = "Never chosen for you";

    // The lines about the model in use.
    /// The model in use.
    pub const CHOSEN: &str = "Decision model";
    /// No model chosen.
    pub const NONE_CHOSEN: &str = "None chosen";
    /// The starting choice, when none is chosen.
    pub const STARTING: &str = "Starting choice";
    /// The Decision API is off.
    pub const API_OFF: &str = "The Decision API is off in Unsloth Studio";

    // The connection AI's orders use, which the engine holds.
    /// The line's label.
    pub const AI_ORDERS: &str = "For AI's orders";
    /// The model answers.
    pub const AI_READY: &str = "Ready";
    /// The desk is handing the connection to the engine.
    pub const AI_CONNECTING: &str = "Connecting it to the engine";
    /// Not connected.
    pub const AI_NOT_CONNECTED: &str = "Not connected";
    /// The model does not answer.
    pub const AI_DOWN: &str = "Down";
    /// What any of those means for orders.
    pub const AI_MEANS: &str = "AI's new orders are refused until it is ready.";
    /// The desk is not signed in to the engine.
    pub const AI_NO_ENGINE: &str = "Sign in to the engine to connect it.";
    /// No Studio is connected.
    pub const AI_NO_STUDIO: &str = "Connect Unsloth Studio and choose a model.";
    /// The hand-over did not go through.
    pub const AI_REFUSED: &str = "The engine did not take it. FlintTrade tries again in a minute.";
    /// Studio did not make the key.
    pub const AI_NO_KEY: &str = "Unsloth Studio did not make the key. FlintTrade tries again in a \
        minute.";
    /// The engine no longer holds the connection.
    pub const AI_LOST: &str = "The engine lost its connection.";
    /// The notice when a model that was ready no longer is.
    pub const DOWN: &str = "Decision model is down";
    /// What that means, after why.
    pub const DOWN_MEANS: &str = "AI's new orders are refused until it answers again. Your own \
        orders go on with a warning, and closing never waits for it.";

    /// Why the model does not answer, from the engine's code.
    #[must_use]
    pub fn down_because(code: &str) -> &'static str {
        match code {
            "studio_down" => "Unsloth Studio does not answer.",
            "api_off" => "The Decision API is off in Unsloth Studio.",
            "key_refused" => {
                "Unsloth Studio refused FlintTrade's key for orders. Connect Unsloth Studio \
                    again."
            }
            "not_ready" => "The model has not answered yet.",
            "still_loading" => "The model is still loading.",
            "wrong_model" => "Another model is chosen in Unsloth Studio.",
            "gpu_busy" => "The graphics card is busy.",
            "failed" => "The model could not answer.",
            "wrong_files" => "The model's files are not the ones FlintTrade expects.",
            _ => "The model does not answer.",
        }
    }

    // The model's files on this computer.
    /// The heading and the line.
    pub const FILES: &str = "The model's files";
    /// They are the expected ones.
    pub const FILES_PINNED: &str = "Checked";
    /// What that means.
    pub const FILES_PINNED_MEANS: &str = "They are the files FlintTrade expects. It looks at them \
        again before every order of AI's.";
    /// They are being read.
    pub const FILES_CHECKING: &str = "Checking";
    /// No folder was given.
    pub const FILES_UNCHECKED: &str = "Not checked";
    /// What that means.
    pub const FILES_UNCHECKED_MEANS: &str = "Practice works. Live refuses AI's orders until \
        FlintTrade has checked them.";
    /// They are not the expected ones.
    pub const FILES_BAD: &str = "Not as expected";
    /// What to do about it, after why.
    pub const FILES_BAD_MEANS: &str = "AI's orders are refused. Put the model's files back, then \
        check them again.";
    /// Studio runs on another computer.
    pub const FILES_ELSEWHERE_MEANS: &str = "Unsloth Studio runs on another computer, so its files \
        can't be checked from here. Practice works; Live refuses AI's orders.";
    /// The box for the folder.
    pub const FOLDER: &str = "The model's folder on this computer";
    /// Opens the window for choosing it.
    pub const PICK_FOLDER: &str = "Choose the folder";
    /// Has the files read.
    pub const CHECK: &str = "Check the files";
    /// Reading them again.
    pub const CHECK_AGAIN: &str = "Check them again";
    /// The desk can open no window for choosing.
    pub const NO_PICKER: &str = "No window for choosing a folder could be opened here. Type its \
        path instead.";

    /// What the box takes.
    #[must_use]
    pub fn folder_means(name: &str) -> String {
        format!("The folder Unsloth Studio loads this model from. It is called {name}.")
    }

    /// Something else was typed.
    #[must_use]
    pub fn not_the_folder(name: &str) -> String {
        format!("Give the full path of the folder called {name}.")
    }

    /// Why the files are not the expected ones, from the engine's code.
    #[must_use]
    pub fn files_because(code: &str) -> &'static str {
        match code {
            "missing" => "One of them is missing or can't be read.",
            "extra" => "Another file that the model would load is in the folder.",
            "wrong" => "One of them is not the file FlintTrade expects.",
            "changed" => "One of them changed after it was checked.",
            _ => "They could not be checked.",
        }
    }
    /// What the Decision API being off means.
    pub const API_OFF_MEANS: &str = "AI's new orders are refused until a model is chosen here.";
    /// The note limit.
    pub const NOTE_LIMIT: &str = "Note limit";
    /// The note limit is not given.
    pub const NOTE_LIMIT_UNKNOWN: &str = "Not given for this model";
    /// What that means.
    pub const NOTE_LIMIT_UNKNOWN_MEANS: &str = "Unsloth Studio refuses a note that is too long, \
        and Live stays closed on this model.";
    /// Live.
    pub const LIVE: &str = "Live";
    /// Live is closed on a model whose files cannot be checked.
    pub const LIVE_UNVERIFIED: &str = "Closed on this model";
    /// Why.
    pub const LIVE_UNVERIFIED_MEANS: &str = "Unsloth Studio does not say which files it loaded, \
        so FlintTrade cannot check them. Practice works.";
    /// After a change.
    pub const REQUALIFY: &str = "Closed until this model passes the Live qualification";

    // Why a change was refused.
    /// Market hours.
    pub const SWITCH_MARKET_HOURS: &str = "The decision model cannot be changed during market \
        hours, or in the half hour before they start. Change it after the close.";
    /// Studio cannot run it.
    pub const SWITCH_UNAVAILABLE: &str = "Unsloth Studio cannot run that model on this computer.";
    /// Changed meanwhile in Studio.
    pub const SWITCH_CHANGED: &str = "The Decision API's settings were changed in Unsloth Studio \
        meanwhile. The list has been read again; choose again.";
    /// The key cannot change settings.
    pub const SWITCH_NOT_OWNER: &str = "Unsloth Studio refused the change: the key must belong \
        to the installation's owner.";

    /// `0.85 GB`.
    #[must_use]
    pub fn size_gb(gb: &str) -> String {
        format!("{gb} GB")
    }

    /// `Non-commercial (CC BY-NC 4.0)`.
    #[must_use]
    pub fn non_commercial(licence: &str) -> String {
        format!("Non-commercial ({licence})")
    }

    /// `About 1,056 characters (a 512-token window)`.
    #[must_use]
    pub fn note_limit(chars: &str, window: &str) -> String {
        format!("About {chars} characters (a {window}-token window)")
    }

    /// `Laya English loaded on the processor`.
    #[must_use]
    pub fn chosen(model: &str, state: &str) -> String {
        format!("{model}: {state}")
    }
}

/// The Studio window's Models tab: a model's quants, their fit on the
/// graphics card, downloads with their progress, loading one, and
/// llama.cpp's updates.
pub mod models {
    /// The Studio window's tab.
    pub const TAB: &str = "Models";
    /// Under the tab's title.
    pub const ABOUT: &str = "Download a GGUF model into Unsloth Studio, see whether each \
        quantisation fits your graphics card, and load one for the Assistant. Studio does the \
        downloading and loading on the computer it runs on.";
    /// The repo box.
    pub const REPO_BOX: &str = "Hugging Face model";
    /// The repo box's hint.
    pub const REPO_HINT: &str = "unsloth/Qwen3-4B-Instruct-2507-GGUF";
    /// Under the repo box.
    pub const REPO_DETAIL: &str = "Type a GGUF repo's name as Hugging Face shows it. Studio \
        lists its quantisations; a gated or private repo needs Studio's own screens.";
    /// Shows the repo's quantisations.
    pub const SHOW: &str = "Show quantisations";
    /// Reads them again.
    pub const REFRESH: &str = "Refresh";
    /// The list's heading.
    pub const QUANTS: &str = "Quantisations";
    /// Asking Studio.
    pub const READING: &str = "Asking Unsloth Studio for this model";
    /// No quantisations.
    pub const NO_QUANTS: &str = "Unsloth Studio listed no GGUF files for this model. Check the \
        name, or choose a repo whose name ends in GGUF.";
    /// Starts a download.
    pub const DOWNLOAD: &str = "Download";
    /// Stops it.
    pub const CANCEL: &str = "Cancel";
    /// Loads it for the Assistant.
    pub const LOAD: &str = "Load";

    // States.
    /// On disk.
    pub const DOWNLOADED: &str = "Downloaded";
    /// In memory.
    pub const LOADED: &str = "Loaded";
    /// Not on disk.
    pub const NOT_DOWNLOADED: &str = "Not downloaded";
    /// Part on disk.
    pub const PARTLY: &str = "Partly downloaded";
    /// Downloading now.
    pub const DOWNLOADING: &str = "Downloading";
    /// Stopping.
    pub const CANCELLING: &str = "Cancelling";
    /// Loading now.
    pub const LOADING: &str = "Loading";

    // Fit.
    /// Fits on the card.
    pub const FITS: &str = "Fits the graphics card";
    /// Fits with some layers on the processor.
    pub const PARTLY_ON_PROCESSOR: &str = "Partly on the processor, slower";
    /// Does not fit.
    pub const TOO_BIG: &str = "Too big for this card";
    /// Not known.
    pub const FIT_UNKNOWN: &str = "Fit not known";
    /// How the fit is worked out.
    pub const FIT_DETAIL: &str = "A downloaded quantisation is sized by Studio at an 8,192-token \
        context; one not yet downloaded by Studio's own estimate. Either is compared with the \
        graphics card's free memory now, keeping a tenth of it spare.";

    // Lines.
    /// The card's free memory.
    pub const FREE_MEMORY: &str = "Free graphics memory";
    /// No card reading.
    pub const NO_CARD: &str = "Not known: no graphics card reading";
    /// The download in progress.
    pub const DOWNLOAD_LINE: &str = "Download";
    /// Progress Studio could not measure yet.
    pub const PROGRESS_UNKNOWN: &str = "Starting";
    /// llama.cpp's line.
    pub const LLAMA: &str = "llama.cpp";
    /// Up to date.
    pub const LLAMA_CURRENT: &str = "Up to date";
    /// An update is running.
    pub const LLAMA_UPDATING: &str = "Updating";
    /// Updates llama.cpp.
    pub const UPDATE_LLAMA: &str = "Update llama.cpp";
    /// Why it waits.
    pub const UPDATE_MARKET_HOURS: &str = "llama.cpp can be updated only outside market hours: \
        the update unloads the chat model and loads it again.";
    /// Why it waits.
    pub const UPDATE_TRAINING: &str = "llama.cpp can be updated once the training run ends.";
    /// What the update does.
    pub const UPDATE_DETAIL: &str = "The update downloads the new llama.cpp into Studio, unloads \
        the chat model and loads it again.";
    /// Studio did not start it.
    pub const UPDATE_NOT_STARTED: &str = "Unsloth Studio did not start the update";
    /// Loading waits for training.
    pub const LOAD_TRAINING: &str = "A model can be loaded once the training run ends: the run \
        holds the graphics card.";
    /// A download Studio did not start.
    pub const NOT_ACCEPTED: &str = "Unsloth Studio did not start the download. Another download \
        or a load of this model may be running: press Refresh.";
    /// What the tab never does.
    pub const NO_DELETE: &str = "Deleting a model, other engines and gated repos stay in Unsloth \
        Studio's own screens.";

    /// `2.50 GB`.
    #[must_use]
    pub fn size_gb(gb: &str) -> String {
        format!("{gb} GB")
    }

    /// `54% of 4.28 GB`.
    #[must_use]
    pub fn progress(percent: &str, total: &str) -> String {
        format!("{percent} of {total} GB")
    }

    /// `b7400, b7466 available`.
    #[must_use]
    pub fn llama_update(installed: &str, latest: &str) -> String {
        format!("{installed}, {latest} available")
    }

    /// `Unsloth Studio did not start the update: already_running`.
    #[must_use]
    pub fn not_started(reason: &str) -> String {
        format!("{UPDATE_NOT_STARTED}: {reason}")
    }
}

/// The Studio window's Documents tab: knowledge bases in Unsloth Studio,
/// searching one, and the latest data recipe run.
pub mod documents {
    /// The Studio window's tab.
    pub const TAB: &str = "Documents";
    /// Under the tab's title.
    pub const ABOUT: &str = "Search your own notes and the exchanges' circulars that Unsloth \
        Studio has indexed, and see Studio's latest data recipe run. Add documents and build \
        recipes in Studio's own screens; Studio indexes on the processor, so the graphics card \
        stays with the loaded model.";
    /// Reads the list again.
    pub const REFRESH: &str = "Refresh";
    /// The list's heading.
    pub const BASES: &str = "Knowledge bases";
    /// Reading.
    pub const READING: &str = "Asking Unsloth Studio for its knowledge bases";
    /// No knowledge bases.
    pub const NO_BASES: &str = "Unsloth Studio has no knowledge bases yet. Make one in Studio \
        and add documents to it; they show here.";
    /// Chooses a knowledge base to search.
    pub const CHOOSE: &str = "Search this";
    /// The one chosen.
    pub const CHOSEN: &str = "Searching this";
    /// Searchable.
    pub const READY: &str = "Ready";
    /// Some still being indexed.
    pub const INDEXING: &str = "Indexing";
    /// Nothing indexed.
    pub const EMPTY: &str = "No documents";
    /// The search box.
    pub const SEARCH_BOX: &str = "Search";
    /// Its hint.
    pub const SEARCH_HINT: &str = "lot size from the next expiry";
    /// Searches.
    pub const SEARCH: &str = "Search";
    /// Searching.
    pub const SEARCHING: &str = "Searching";
    /// Choose one first.
    pub const CHOOSE_FIRST: &str = "Choose a knowledge base to search.";
    /// The results' heading.
    pub const RESULTS: &str = "Results";
    /// No results.
    pub const NO_RESULTS: &str = "Nothing in this knowledge base matched. Try other words.";
    /// How results are found.
    pub const SEARCH_DETAIL: &str = "Studio searches by words and by meaning together and \
        shows the best ten passages, best first.";
    /// The recipe line's label.
    pub const RECIPE: &str = "Latest data recipe run";
    /// No run since Studio started.
    pub const RECIPE_NONE: &str = "None since Unsloth Studio started";
    /// Another account's run.
    pub const RECIPE_OTHER: &str = "Another Studio account's run is going";
    /// Cancelled.
    pub const RECIPE_CANCELLED: &str = "Cancelled";
    /// Where RAG cannot run.
    pub const UNAVAILABLE: &str = "Document search cannot run on Studio's computer";

    /// `4 documents, 3 indexed`.
    #[must_use]
    pub fn counts(documents: &str, indexed: &str) -> String {
        format!("{documents} documents, {indexed} indexed")
    }

    /// `page 2`.
    #[must_use]
    pub fn place(file: &str, page: Option<&str>) -> String {
        page.map_or_else(|| file.to_owned(), |page| format!("{file}, page {page}"))
    }

    /// `Running: 250 of 1,000 rows`.
    #[must_use]
    pub fn recipe_running(done: &str, total: &str) -> String {
        format!("Running: {done} of {total} rows")
    }

    /// `Running`.
    pub const RECIPE_STARTING: &str = "Running";

    /// `Done: 1,000 rows`.
    #[must_use]
    pub fn recipe_done(rows: &str) -> String {
        format!("Done: {rows} rows")
    }

    /// `Failed: why`.
    #[must_use]
    pub fn recipe_failed(why: &str) -> String {
        format!("Failed: {why}")
    }
}

/// The Studio window's Media tab: speech to text for journal notes, and
/// which image, video and speech models Unsloth Studio holds.
pub mod media {
    /// The Studio window's tab.
    pub const TAB: &str = "Media";
    /// Under the tab's title.
    pub const ABOUT: &str = "Turn a recorded journal note into text with a speech model in \
        Unsloth Studio, and see which image, video and speech models Studio holds. The speech \
        model runs on the processor, so the graphics card stays with the decision model. Make \
        pictures, video and other audio in Studio's own screens.";
    /// Reads Studio again.
    pub const REFRESH: &str = "Refresh";
    /// Reading.
    pub const READING: &str = "Asking Unsloth Studio what it holds";
    /// The holders' heading.
    pub const HELD: &str = "What Studio holds";
    /// The speech line's label.
    pub const SPEECH: &str = "Speech to text";
    /// The image line's label.
    pub const IMAGE: &str = "Image model";
    /// The video line's label.
    pub const VIDEO: &str = "Video model";
    /// Nothing loaded.
    pub const NONE_LOADED: &str = "None loaded";
    /// Not read.
    pub const NOT_READ: &str = "Not read";
    /// The speech models' heading.
    pub const MODELS: &str = "Speech models on Studio's computer";
    /// None downloaded.
    pub const NO_MODELS: &str = "Unsloth Studio has no speech model downloaded. Download one in \
        Studio's own voice settings; it shows here.";
    /// Loads one on the processor.
    pub const LOAD: &str = "Load on processor";
    /// The one loaded.
    pub const LOADED: &str = "Loaded";
    /// Downloaded, not loaded.
    pub const ON_DISK: &str = "Downloaded";
    /// Loading.
    pub const LOADING: &str = "Loading the speech model";
    /// The recording box.
    pub const FILE_BOX: &str = "Recording";
    /// Its hint.
    pub const FILE_HINT: &str = "a .wav, .mp3 or .m4a file on this computer";
    /// Transcribes.
    pub const TRANSCRIBE: &str = "Transcribe";
    /// Transcribing.
    pub const TRANSCRIBING: &str = "Transcribing";
    /// Load a model first.
    pub const NEED_MODEL: &str = "Load a speech model to transcribe a recording.";
    /// How a recording goes.
    pub const TRANSCRIBE_DETAIL: &str = "The recording goes to Studio as it is, up to 25 MB, \
        and only the text comes back; Studio keeps nothing. Copy the text into your journal.";
    /// The text's heading.
    pub const TEXT: &str = "Text";
    /// Nothing heard.
    pub const NO_TEXT: &str = "Studio heard no speech in the recording.";
    /// The recording is over Studio's limit.
    pub const TOO_LARGE: &str = "The recording is over Unsloth Studio's 25 MB limit.";
    /// The recording cannot be read.
    pub const UNREADABLE: &str = "The desk could not read that recording. Check the path.";

    /// `whisper.cpp` and the like, for an engine's name as Studio sends it.
    #[must_use]
    pub fn engine(name: &str) -> &str {
        match name {
            "transformers" => "Transformers",
            "gguf" => "whisper.cpp",
            "mtmd" => "llama.cpp",
            "audiocpp" => "audio.cpp",
            other => other,
        }
    }

    /// `small.en on whisper.cpp, processor`.
    #[must_use]
    pub fn speech_loaded(model: &str, engine: &str, device: Option<&str>) -> String {
        match device {
            Some("cpu") => format!("{model} on {engine}, processor"),
            Some(_) => format!("{model} on {engine}, graphics card"),
            None => format!("{model} on {engine}"),
        }
    }

    /// `model, 5.0 GB of the graphics card`.
    #[must_use]
    pub fn holds(model: &str, gb: Option<&str>) -> String {
        gb.map_or_else(
            || model.to_owned(),
            |gb| format!("{model}, {gb} GB of the graphics card"),
        )
    }

    /// `9.4 s of speech, small.en`.
    #[must_use]
    pub fn heard(seconds: Option<&str>, model: &str) -> String {
        seconds.map_or_else(
            || format!("Written by {model}"),
            |s| format!("{s} s of speech, written by {model}"),
        )
    }
}

/// The Studio window's Train tab: fine-tuning a model, or a decision model,
/// in the Unsloth Studio the desk is connected to.
pub mod training {
    /// The Studio window's tab.
    pub const TAB: &str = "Train";
    /// Under the tab's title.
    pub const ABOUT: &str = "Fine-tune a model on your own dataset in the Unsloth Studio the desk is \
        connected to. The dataset file is copied into that Unsloth Studio.";
    /// What training cannot do.
    pub const NO_ORDERS: &str = "Training only makes a model. It never places, changes or \
        cancels an order, and it does not change the Laya model the desk already uses.";
    /// Under the form.
    pub const KEY_NOTE: &str = "Training goes through the desk's engine side, with the key \
        you connected with.";

    // The form.
    /// The form's heading.
    pub const NEW_RUN: &str = "New run";
    /// The base model field.
    pub const MODEL: &str = "Base model";
    /// Its hint.
    pub const MODEL_HINT: &str = "A Hugging Face model id, or a folder Unsloth Studio can read";
    /// The dataset field.
    pub const DATASET: &str = "Dataset file";
    /// Its hint.
    pub const DATASET_HINT: &str = "The full path of a .parquet, .jsonl, .json or .csv file";
    /// The method choice.
    pub const METHOD: &str = "Method";
    /// LoRA.
    pub const LORA: &str = "LoRA";
    /// QLoRA.
    pub const QLORA: &str = "QLoRA";
    /// Full fine-tuning.
    pub const FULL: &str = "Full";
    /// Under the method choice.
    pub const METHOD_DETAIL: &str = "LoRA trains a small adapter in 16-bit. QLoRA trains it on \
        a 4-bit model, which needs less memory. Full trains every weight and needs the most \
        memory.";
    /// The decision-model toggle.
    pub const DECISION: &str = "Decision model";
    /// Under it.
    pub const DECISION_DETAIL: &str = "For a Laya or Clef checkpoint. Unsloth Studio fills the fields \
        you leave empty from the checkpoint's own recipe, trains in 16-bit, and lets only its \
        owner start the run.";
    /// The hyper-parameters' heading.
    pub const SETTINGS: &str = "Settings";
    /// Under it.
    pub const SETTINGS_DETAIL: &str =
        "Leave a field empty to use Unsloth Studio's value, shown in grey.";
    /// Epochs.
    pub const EPOCHS: &str = "Epochs";
    /// Learning rate.
    pub const LEARNING_RATE: &str = "Learning rate";
    /// Batch size.
    pub const BATCH_SIZE: &str = "Batch size";
    /// Gradient accumulation.
    pub const GRAD_ACCUM: &str = "Gradient accumulation";
    /// Sequence length.
    pub const SEQ_LENGTH: &str = "Sequence length";
    /// Step limit.
    pub const MAX_STEPS: &str = "Step limit";
    /// LoRA rank.
    pub const LORA_R: &str = "LoRA rank";
    /// LoRA alpha.
    pub const LORA_ALPHA: &str = "LoRA alpha";
    /// The placeholder of a decision model's empty field.
    pub const FROM_RECIPE: &str = "From the recipe";
    /// The step limit's placeholder: none, so the epochs decide.
    pub const NO_STEP_LIMIT: &str = "None";

    // The buttons.
    /// Uploads the dataset and starts the run.
    pub const START: &str = "Start training";
    /// Stops the run and keeps what it learnt.
    pub const STOP: &str = "Stop";
    /// Reads the run, the hardware and the past runs again.
    pub const REFRESH: &str = "Refresh";

    // The run.
    /// The live run's heading.
    pub const RUN: &str = "This run";
    /// No run yet.
    pub const NO_RUN: &str = "No run in progress.";
    /// The loss chart's label.
    pub const LOSS: &str = "Loss";
    /// The hardware heading.
    pub const HARDWARE: &str = "Hardware";
    /// Past runs heading.
    pub const RUNS: &str = "Last runs";
    /// No past runs.
    pub const NO_RUNS: &str = "No runs yet.";
    /// Goes on from where a stopped or failed run left off.
    pub const RESUME: &str = "Resume";
    /// Writes a past run's model as GGUF files.
    pub const EXPORT: &str = "Export GGUF";
    /// Takes a past run off Studio's list.
    pub const DELETE: &str = "Delete";
    /// Under the past runs.
    pub const RUNS_DETAIL: &str = "Resume goes on from the run's last checkpoint as a new run. \
        Export GGUF writes the run's model as a Q4_K_M GGUF file in Unsloth Studio's exports \
        folder, where Unsloth Studio can load it. Delete takes the run off the list and keeps \
        its files.";
    /// Asking Studio for a past run to resume it.
    pub const RESUMING: &str = "Reading the run to go on from where it stopped";
    /// Deleting.
    pub const DELETING: &str = "Deleting";
    /// The decision model's lock holds.
    pub const LOCKED: &str = "Training and exports wait until outside market hours, so the \
        decision model is never unloaded while it may be needed.";

    // Studio's datasets.
    /// Their heading.
    pub const DATASETS: &str = "Datasets in Unsloth Studio";
    /// Under it.
    pub const DATASETS_DETAIL: &str = "Datasets already in Unsloth Studio: files uploaded before \
        and datasets made by a recipe. Use one to train on it without uploading again.";
    /// None yet.
    pub const NO_DATASETS: &str = "No datasets in Unsloth Studio yet.";
    /// An uploaded file.
    pub const UPLOADED: &str = "Uploaded";
    /// Made by a recipe.
    pub const MADE_BY_RECIPE: &str = "From a recipe";
    /// Trains on it.
    pub const USE: &str = "Use";
    /// The one chosen.
    pub const IN_USE: &str = "In use";
    /// Goes back to the file box.
    pub const USE_FILE: &str = "Use a file instead";
    /// The dataset box when one of Studio's is chosen.
    pub const STUDIO_DATASET: &str = "Training on a dataset already in Unsloth Studio.";

    // Export.
    /// The export's heading.
    pub const EXPORT_HEADING: &str = "Export";
    /// No export yet.
    pub const NO_EXPORT: &str = "Nothing exported in this session.";
    /// Cancelled.
    pub const EXPORT_CANCELLED: &str = "The export was cancelled.";
    /// Failed with no word from Studio.
    pub const EXPORT_FAILED: &str = "The export failed.";
    /// Cancels it.
    pub const CANCEL_EXPORT: &str = "Cancel export";
    /// The run has no checkpoint Studio lists.
    pub const NO_CHECKPOINT: &str = "Unsloth Studio lists no checkpoint for this run.";

    /// `12,000 rows`.
    #[must_use]
    pub fn rows(count: &str) -> String {
        format!("{count} rows")
    }

    /// `Loading run-3 to export it`.
    #[must_use]
    pub fn export_loading(run: &str) -> String {
        format!("Loading {run} to export it")
    }

    /// `Writing run-3 as GGUF`.
    #[must_use]
    pub fn export_writing(run: &str) -> String {
        format!("Writing {run} as GGUF")
    }

    /// `run-3 exported to run-3-gguf in Unsloth Studio's exports folder.`
    #[must_use]
    pub fn export_done(run: &str, folders: &str) -> String {
        format!("{run} exported to {folders} in Unsloth Studio's exports folder.")
    }

    // Where Studio stands, and what the run is doing.
    /// Not connected to Studio.
    pub const NOT_CONNECTED: &str = "The desk is not connected to Unsloth Studio. Connect in the \
        Connection tab.";
    /// Checking the connection.
    pub const CONNECTING: &str = "Connecting to Unsloth Studio";
    /// Ready for a run.
    pub const READY: &str = "Ready to train.";
    /// Copying the dataset into Studio.
    pub const UPLOADING: &str = "Copying the dataset into Unsloth Studio";
    /// Asking Studio to start.
    pub const STARTING: &str = "Asking Unsloth Studio to start the run";
    /// Asking Studio to stop.
    pub const STOPPING: &str = "Asking Unsloth Studio to stop at the next safe step";
    /// Loading the model.
    pub const LOADING_MODEL: &str = "Loading the model";
    /// Loading the dataset.
    pub const LOADING_DATASET: &str = "Loading the dataset";
    /// Configuring.
    pub const CONFIGURING: &str = "Getting the run ready";
    /// Training.
    pub const TRAINING: &str = "Training";
    /// Training the drafter for faster answers, after the fine-tune.
    pub const TRAINING_DRAFTER: &str = "Training the drafter";
    /// A step this desk does not know yet, from a newer Unsloth Studio.
    pub const WORKING: &str = "Working";
    /// Saving.
    pub const FINALIZING: &str = "Saving the model";
    /// Done.
    pub const COMPLETED: &str = "Finished";
    /// Stopped.
    pub const STOPPED: &str = "Stopped";
    /// Failed.
    pub const FAILED: &str = "Failed";
    /// Running, in the past runs list.
    pub const RUNNING: &str = "Running";
    /// A past run's state this desk does not know yet.
    pub const OTHER_STATE: &str = "Other";

    // What went wrong.
    /// Studio refused the key.
    pub const KEY_REFUSED: &str = "Unsloth Studio did not accept the key. The desk has dropped it; \
        connect again in the Connection tab with a key made in Unsloth Studio.";
    /// The key cannot do that.
    pub const FORBIDDEN: &str = "Unsloth Studio refused: the desk's key cannot do that.";
    /// Studio went quiet.
    pub const TIMED_OUT: &str = "Unsloth Studio stopped answering.";
    /// Nothing answered at Studio's address.
    pub const NO_ANSWER: &str = "Unsloth Studio did not answer at its address. Check that it is \
        running, then connect again.";
    /// The progress stream stopped.
    pub const BROKE_OFF: &str =
        "The progress updates stopped. Press Refresh to read the run again.";
    /// Too large an answer.
    pub const TOO_LARGE: &str = "Unsloth Studio's answer was too long for the desk to read.";
    /// An answer the desk cannot read.
    pub const UNREADABLE: &str = "Unsloth Studio answered in a way the desk cannot read.";
    /// The dataset file could not be read.
    pub const DATASET_UNREADABLE: &str = "The desk could not read the dataset file.";
    /// No base model.
    pub const NEED_MODEL: &str = "Enter the base model.";
    /// No dataset.
    pub const NEED_DATASET: &str = "Enter the dataset file.";
    /// A file Studio does not take.
    pub const DATASET_TYPE: &str =
        "Unsloth Studio takes .parquet, .jsonl, .json and .csv files only.";
    /// QLoRA on a decision model.
    pub const QLORA_DECISION: &str = "Decision models train in 16-bit, so choose LoRA or Full.";
    /// The learning rate is not a number between 0 and 1.
    pub const BAD_LEARNING_RATE: &str = "Enter the learning rate as a number above 0 and below 1, \
        such as 2e-4.";

    /// `Studio said: Training already active.`
    #[must_use]
    pub fn studio_said(detail: &str) -> String {
        super::assistant::studio_said(detail)
    }

    /// A whole-number field out of range.
    #[must_use]
    pub fn out_of_range(field: &str, low: u32, high: u32) -> String {
        format!(
            "Enter {} as a whole number from {} to {}.",
            field.to_lowercase(),
            crate::en_in::quantity(i64::from(low)),
            crate::en_in::quantity(i64::from(high))
        )
    }

    /// A dataset over Studio's upload limit.
    #[must_use]
    pub fn dataset_too_large(limit_mb: u64) -> String {
        format!(
            "The dataset file is larger than the {} MB Unsloth Studio takes in one upload.",
            crate::en_in::quantity(i64::try_from(limit_mb).unwrap_or(i64::MAX))
        )
    }

    /// `Step 12 of 60`.
    #[must_use]
    pub fn step_of(step: &str, total: &str) -> String {
        format!("Step {step} of {total}")
    }

    /// `loss 1.2345`.
    #[must_use]
    pub fn loss(value: &str) -> String {
        format!("loss {value}")
    }

    /// `epoch 1.50`.
    #[must_use]
    pub fn epoch(value: &str) -> String {
        format!("epoch {value}")
    }

    /// `about 4 min left`.
    #[must_use]
    pub fn left(duration: &str) -> String {
        format!("about {duration} left")
    }

    /// `took 12 min`.
    #[must_use]
    pub fn took(duration: &str) -> String {
        format!("took {duration}")
    }

    /// `final loss 0.8123`.
    #[must_use]
    pub fn final_loss(value: &str) -> String {
        format!("final loss {value}")
    }

    /// `NVIDIA GeForce RTX 4070 (cuda)`.
    #[must_use]
    pub fn device(name: &str, backend: &str) -> String {
        format!("{name} ({backend})")
    }

    /// No GPU: training runs on the processor, if at all.
    #[must_use]
    pub fn no_gpu(backend: &str) -> String {
        format!("No GPU found; Unsloth Studio reports {backend}. Training needs a GPU.")
    }

    /// `45% busy`.
    #[must_use]
    pub fn busy(percent: &str) -> String {
        format!("{percent} busy")
    }

    /// `6.20 GB of 12.00 GB`.
    #[must_use]
    pub fn memory(used: &str, total: &str) -> String {
        format!("{used} GB of {total} GB")
    }

    /// `61 °C`.
    #[must_use]
    pub fn temperature(value: &str) -> String {
        format!("{value} °C")
    }

    /// `180 W`.
    #[must_use]
    pub fn power(value: &str) -> String {
        format!("{value} W")
    }

    /// The labels of the hardware lines.
    pub const GPU: &str = "GPU";
    /// Load.
    pub const LOAD: &str = "Load";
    /// Memory.
    pub const MEMORY: &str = "Memory";
    /// Temperature.
    pub const TEMPERATURE: &str = "Temperature";
    /// Power.
    pub const POWER: &str = "Power";

    /// `1 h 05 min`, `4 min 10 s`, `40 s`.
    #[must_use]
    pub fn duration(seconds: u64) -> String {
        let (h, m, s) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
        if h > 0 {
            format!("{h} h {m:02} min")
        } else if m > 0 {
            format!("{m} min {s:02} s")
        } else {
            format!("{s} s")
        }
    }
}

/// The Evaluation window: the decision model's state, model runs with their
/// backtests and forward tests side by side, and adoptions. Read only.
pub mod evaluation {
    use crate::en_in;

    /// The window's title and menu item.
    pub const TITLE: &str = "Evaluation";
    /// Opens the window.
    pub const OPEN: &str = "Open Evaluation";

    // Why there is nothing to show.
    /// The heading when the engine is not signed in.
    pub const NEEDS_ENGINE: &str = "Evaluation needs a sign-in to the engine";
    /// Under [`NEEDS_ENGINE`].
    pub const NEEDS_ENGINE_DETAIL: &str = "This window shows the decision model's state, the \
        engine's model runs with their backtests and forward tests, and its adoptions. Press Sign in at the top of the desk to read them.";
    /// Opens Settings at System.
    pub const OPEN_SYSTEM: &str = "Open System settings";
    /// The engine stopped answering.
    pub const NOT_RUNNING: &str = "The engine is not running";
    /// Under [`NOT_RUNNING`].
    pub const NOT_RUNNING_DETAIL: &str = "Start FlintTrade on this computer, then press \
        Sign in at the top of the desk.";
    /// The session ran out.
    pub const SESSION_ENDED: &str = "The engine session ended";
    /// Under [`SESSION_ENDED`].
    pub const SESSION_ENDED_DETAIL: &str = "Press Sign in at the top of the desk to read \
        the engine's evaluations.";
    /// While reading.
    pub const READING: &str = "Reading the engine's evaluations";
    /// Reads again.
    pub const REFRESH: &str = "Refresh";
    /// The engine answered something the desk cannot read.
    pub const UNREADABLE: &str = "This could not be read. The desk log has the detail.";
    /// Above everything.
    pub const READ_ONLY_NOTE: &str = "Read only. Nothing here trains, grades, qualifies or \
        adopts a model.";
    /// Where adopting happens for now.
    pub const ADOPT_ELSEWHERE: &str = "Adopting a model for Practice happens in the terminal \
        for now. This window shows what was adopted, and on what evidence.";

    // The decision model.
    /// The section's heading.
    pub const DECISION_MODEL: &str = "Decision model (Laya)";
    /// The Practice model's state.
    pub const PRACTICE_MODEL: &str = "Practice";
    /// The Live model's state.
    pub const LIVE_MODEL: &str = "Live";
    /// Whether a Live qualification record exists.
    pub const LIVE_QUALIFICATION: &str = "Live qualification record";
    /// Why it is not ready.
    pub const WHY_NOT_READY: &str = "Why not ready";
    /// The engine's answer time.
    pub const READ_AT: &str = "Read at";
    /// The model answers.
    pub const READY: &str = "Ready";
    /// The model answers with a fault.
    pub const DEGRADED: &str = "Working with a fault";
    /// The model does not answer.
    pub const DOWN: &str = "Not running";
    /// A state or code the desk does not know.
    pub const UNKNOWN: &str = "Unknown";
    /// A Live qualification record exists.
    pub const RECORD_EXISTS: &str = "On record";
    /// No Live qualification record exists.
    pub const NO_RECORD: &str = "None";
    /// Under the Live lines: the gate stays shut on the desk.
    pub const LIVE_LOCKED: &str = "Live stays locked on this desk, whatever this record says.";

    /// Why the decision model is not ready, from its code.
    #[must_use]
    pub fn reason(code: &str) -> &'static str {
        match code {
            "not_started" => "Not started",
            "stopped" => "Stopped",
            "port_in_use" => "Its port is taken by another program",
            "still_loading" => "Still loading",
            "downloading" => "Downloading the model",
            "download_failed" => "The download failed",
            "unreachable" => "Not answering on its port",
            "wrong_revision" => "A different model revision is running",
            "unverified" => "The model files could not be verified",
            "key_rejected" => "The engine key was refused",
            "key_missing" => "No engine key is set",
            _ => UNKNOWN,
        }
    }

    // Looking up a model run or an adoption.
    /// The model run section's heading.
    pub const MODEL_RUN: &str = "Model run";
    /// The adoption section's heading.
    pub const ADOPTION: &str = "Adoption";
    /// The model run field's placeholder.
    pub const RUN_ID_HINT: &str = "Model run id";
    /// The adoption field's placeholder.
    pub const ADOPTION_ID_HINT: &str = "Adoption id";
    /// Reads the id typed.
    pub const SHOW: &str = "Show";
    /// The id typed is not one the engine could hold.
    pub const BAD_ID: &str = "An id is 1 to 128 letters, digits and . _ : - with no spaces.";
    /// The engine holds no model run with that id.
    pub const NO_RUN: &str = "The engine has no model run with this id.";
    /// The engine holds no adoption with that id.
    pub const NO_ADOPTION: &str = "The engine has no adoption with this id.";
    /// The session may not read the run's data.
    pub const RUN_NOT_ALLOWED: &str = "This engine session may not read this model run's data.";
    /// The session may not read the adoption.
    pub const ADOPTION_NOT_ALLOWED: &str = "This engine session may not read this adoption.";
    /// The engine runs no adoption owner.
    pub const ADOPTIONS_NOT_OPEN: &str = "The engine is not keeping adoptions just now.";
    /// The engine could not read a part.
    pub const NOT_OPEN: &str = "The engine could not read this just now. Try again in a \
        moment.";

    // A model run.
    /// The model.
    pub const MODEL: &str = "Model";
    /// The model's role.
    pub const ROLE: &str = "Role";
    /// What made the run.
    pub const MADE_BY: &str = "Made by";
    /// The strategy the model serves.
    pub const STRATEGY: &str = "Strategy";
    /// The data it ran on.
    pub const DATA: &str = "Data";
    /// Who grades the forward test.
    pub const GRADER: &str = "Graded by";
    /// The training job that made the model.
    pub const TRAINING_JOB: &str = "Training job";
    /// How many trials.
    pub const TRIALS: &str = "Trials";
    /// A value the engine did not give.
    pub const NOT_GIVEN: &str = "Not given";

    /// What made a model run, from its code.
    #[must_use]
    pub fn producer(code: &str) -> String {
        match code {
            "training" => "Training".to_owned(),
            "backtest" => "Backtest".to_owned(),
            other => plain(other),
        }
    }

    /// A model's role, from its code.
    #[must_use]
    pub fn role(code: &str) -> String {
        match code {
            "signal" => "Signal".to_owned(),
            "decision" => "Decision".to_owned(),
            "trading" => "Trading".to_owned(),
            "reasoning" => "Reasoning".to_owned(),
            other => plain(other),
        }
    }

    /// `history, qualified provenance`.
    #[must_use]
    pub fn data(source: &str, provenance: Option<&str>) -> String {
        let source = match source {
            "history" => "Recorded history".to_owned(),
            other => plain(other),
        };
        match provenance {
            Some("qualified") => format!("{source}, provenance qualified"),
            Some(other) => format!("{source}, provenance {}", plain(other)),
            None => source,
        }
    }

    /// An engine code as words: `max_drawdown` is `max drawdown`.
    #[must_use]
    pub fn plain(code: &str) -> String {
        code.replace(['_', '-'], " ").trim().to_owned()
    }

    /// `3 trials`.
    #[must_use]
    pub fn trials(n: usize) -> String {
        let unit = if n == 1 { "trial" } else { "trials" };
        format!(
            "{} {unit}",
            en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
        )
    }

    /// `2 trials could not be read.`
    #[must_use]
    pub fn trials_unread(n: usize) -> String {
        let verb = if n == 1 { "trial" } else { "trials" };
        format!(
            "{} {verb} could not be read.",
            en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
        )
    }

    /// `Read at 10:30:00 IST`.
    #[must_use]
    pub fn read_at(clock: &str) -> String {
        format!("Read at {clock}")
    }

    /// `Showing 12 of 15 trials.`
    #[must_use]
    pub fn trials_shown(shown: usize, total: usize) -> String {
        format!(
            "Showing the first {} of {}.",
            en_in::quantity(i64::try_from(shown).unwrap_or(i64::MAX)),
            trials(total)
        )
    }

    // Trials side by side.
    /// The heading over the trials.
    pub const SIDE_BY_SIDE: &str = "Backtest and forward test, side by side";
    /// A backtest's column.
    pub const BACKTEST: &str = "Backtest";
    /// A graded forward test's column.
    pub const FORWARD_TEST: &str = "Forward test (held-out, graded)";
    /// A trial with no evidence yet.
    pub const UNFINISHED: &str = "Not finished";
    /// A trial the desk could not read.
    pub const NOT_READ: &str = "Not read";
    /// The trial's state row.
    pub const STATE: &str = "State";
    /// The qualification row.
    pub const QUALIFIES: &str = "Qualifies";
    /// The suite row.
    pub const SUITE: &str = "Suite";
    /// The receipt row.
    pub const RECEIPT: &str = "Receipt";
    /// A metric a trial did not give.
    pub const NO_FIGURE: &str = "Not given";
    /// The trial qualifies.
    pub const YES: &str = "Yes";
    /// The trial does not qualify.
    pub const NO: &str = "No";
    /// No trial was read.
    pub const NO_TRIALS: &str = "This model run has no trials yet.";
    /// Walk-forward results.
    pub const WALK_FORWARD_NOTE: &str = "Walk-forward results are not shown: the engine \
        stores none. The terminal computes them when asked.";

    /// A trial's state, from its code.
    #[must_use]
    pub fn trial_status(code: &str) -> &'static str {
        match code {
            "completed" => "Completed",
            "partial" => "Partly done",
            "failed" => "Failed",
            "cancelled" => "Cancelled",
            "unknown" => "No result yet",
            _ => UNKNOWN,
        }
    }

    /// A metric's label, from its code.
    #[must_use]
    pub fn metric(code: &str) -> String {
        match code {
            "total_return" => "Total return".to_owned(),
            "cagr" => "CAGR".to_owned(),
            "sharpe_ratio" => "Sharpe ratio".to_owned(),
            "sortino_ratio" => "Sortino ratio".to_owned(),
            "max_drawdown" => "Max drawdown".to_owned(),
            "win_rate" => "Win rate".to_owned(),
            "profit_factor" => "Profit factor".to_owned(),
            "total_trades" => "Trades".to_owned(),
            "expectancy" => "Expectancy per trade".to_owned(),
            other => {
                let mut words = plain(other);
                if let Some(first) = words.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                words
            }
        }
    }

    // An adoption.
    /// The model it adopts.
    pub const CANDIDATE: &str = "Model";
    /// What was asked.
    pub const KIND: &str = "Asked to";
    /// The run it binds.
    pub const RUN: &str = "Run";
    /// Where it ended.
    pub const OUTCOME: &str = "Outcome";
    /// The last step it reached.
    pub const STEP: &str = "Last step";
    /// Why it was refused.
    pub const REASON: &str = "Engine's reason";
    /// The run before.
    pub const BEFORE: &str = "Before";
    /// The run after.
    pub const AFTER: &str = "After";
    /// The qualification heading.
    pub const QUALIFICATION: &str = "Qualification evidence";
    /// Whether an independent grader made it.
    pub const INDEPENDENT: &str = "Independent grader";
    /// The policy.
    pub const POLICY: &str = "Policy";
    /// When it stops counting.
    pub const VALID_UNTIL: &str = "Valid until";
    /// No qualification was attached.
    pub const NO_QUALIFICATION: &str = "No qualification evidence was attached.";
    /// The adopted-for-Practice line.
    pub const ADOPTED_FOR_PRACTICE: &str = "Adopted for Practice";

    /// What an adoption asked, from its code.
    #[must_use]
    pub fn kind(code: &str) -> String {
        match code {
            "adopt" => "Adopt".to_owned(),
            "rollback" => "Roll back".to_owned(),
            other => plain(other),
        }
    }

    /// Where an adoption ended, from its code.
    #[must_use]
    pub fn outcome(code: &str) -> &'static str {
        match code {
            "completed" => "Adopted",
            "refused" => "Refused",
            "failed" => "Failed",
            "rolled_back" => "Rolled back",
            "pending" | "unknown" => "Not finished",
            _ => UNKNOWN,
        }
    }

    /// A step of an adoption, from its code.
    #[must_use]
    pub fn step(code: &str) -> String {
        match code {
            "commit_intent" => "Recorded the intent".to_owned(),
            "verified" => "Verified".to_owned(),
            other => plain(other),
        }
    }

    /// An environment, from its code: `paper` is Practice.
    #[must_use]
    pub fn environment(code: &str) -> String {
        match code {
            "paper" => "Practice".to_owned(),
            "live" => "Live".to_owned(),
            other => plain(other),
        }
    }

    /// `nifty-signal-v3 in Practice, generation 5`.
    #[must_use]
    pub fn bound(binding: Option<&str>, environment: &str, generation: i64) -> String {
        format!(
            "{} in {}, generation {}",
            binding.unwrap_or(NOT_GIVEN),
            self::environment(environment),
            en_in::quantity(generation)
        )
    }

    // The lists.
    /// The model runs list's heading.
    pub const RUNS: &str = "Runs";
    /// The adoptions list's heading.
    pub const ADOPTIONS: &str = "Adoptions";
    /// Under the lists' headings.
    pub const PICK_TO_SHOW: &str = "Newest first. Pick one to show it in full below.";
    /// Reads the next page.
    pub const MORE: &str = "More";
    /// Shows a row in full.
    pub const SHOW_ROW: &str = "Show";
    /// The engine holds no model run this session may read.
    pub const NO_RUNS: &str = "The engine holds no model run this session may read.";
    /// The engine holds no adoption this session may read.
    pub const NO_ADOPTIONS: &str = "The engine holds no adoption this session may read.";
    /// The session may not read the list.
    pub const LIST_NOT_ALLOWED: &str = "This engine session may not read this list. Sign out \
        in Settings, under System, then sign in again with the account password.";
    /// Under the id boxes.
    pub const BY_ID: &str = "Or type an id the terminal shows.";
    /// A model run with no trials yet.
    pub const NO_TRIALS_YET: &str = "No trials yet";

    /// `Showing 20 of 45.`
    #[must_use]
    pub fn shown_of(shown: usize, total: u64) -> String {
        format!(
            "Showing {} of {}.",
            en_in::quantity(i64::try_from(shown).unwrap_or(i64::MAX)),
            en_in::quantity(i64::try_from(total).unwrap_or(i64::MAX))
        )
    }

    /// `NIFTY on NSE`, or the symbol alone.
    #[must_use]
    pub fn instrument(symbol: &str, exchange: Option<&str>) -> String {
        match exchange {
            Some(exchange) => format!("{symbol} on {exchange}"),
            None => symbol.to_owned(),
        }
    }

    /// `5m bars`.
    #[must_use]
    pub fn bars(interval: &str) -> String {
        format!("{interval} bars")
    }

    /// `2 Nov 2026 to 27 Nov 2026`.
    #[must_use]
    pub fn days(from: &str, to: &str) -> String {
        format!("{from} to {to}")
    }

    /// `From 2 Nov 2026`.
    #[must_use]
    pub fn from_day(from: &str) -> String {
        format!("From {from}")
    }

    /// `Up to 27 Nov 2026`.
    #[must_use]
    pub fn to_day(to: &str) -> String {
        format!("Up to {to}")
    }

    /// `₹2,50,000.00 to start`.
    #[must_use]
    pub fn capital(amount: &str) -> String {
        format!("{amount} to start")
    }

    /// `Newest trial: Completed`.
    #[must_use]
    pub fn newest_trial(status: &str) -> String {
        format!("Newest trial: {status}")
    }

    /// `nifty-signal-v3 for practice-signal`.
    #[must_use]
    pub fn adoption_title(candidate: &str, run: &str) -> String {
        format!("{candidate} for {run}")
    }

    /// `expected generation 4`, after what was asked.
    #[must_use]
    pub fn expected_generation(generation: i64) -> String {
        format!("expected generation {}", en_in::quantity(generation))
    }

    /// `last step Verified`, after what was asked.
    #[must_use]
    pub fn last_step(step: &str) -> String {
        format!("last step {step}")
    }

    // Saved model files.
    /// The section's heading.
    pub const MODEL_FILES: &str = "Model files";
    /// Under the heading.
    pub const MODEL_FILES_NOTE: &str = "Each saved model in the engine's model folders, and \
        whether its ONNX copy and manifest are beside it and match. Read only.";
    /// No saved model was found.
    pub const NO_MODEL_FILES: &str = "The engine found no saved model.";
    /// The ONNX copy and a matching manifest are beside the model.
    pub const FILES_READY: &str = "Ready";
    /// No model copy (Perpetual or ONNX) is beside the model.
    pub const MISSING_COPY: &str = "Missing model copy";
    /// A model copy but no manifest.
    pub const MISSING_MANIFEST: &str = "Missing manifest";
    /// The manifest does not match the export or the model copy.
    pub const MANIFEST_MISMATCH: &str = "Manifest does not match";
    /// Under [`MISSING_COPY`] when no manifest is there either.
    pub const NO_MANIFEST_EITHER: &str = "No manifest is beside it either.";
    /// Under [`MISSING_MANIFEST`].
    pub const COPY_WITHOUT_MANIFEST: &str = "The model copy has no manifest beside it.";
    /// A retrained signal bundle.
    pub const BUNDLE: &str = "Retrained signal bundle";
    /// A saved model.
    pub const SAVED_MODEL: &str = "Saved model";
    /// The model files summary line's label.
    pub const READY_COUNT: &str = "Ready";

    /// Why a manifest does not match, from the engine's code.
    #[must_use]
    pub fn manifest_reason(code: &str) -> String {
        match code {
            "schema" => "The manifest is not in the format the engine writes.".to_owned(),
            "name" => "The manifest names a different model.".to_owned(),
            "kind" => "The manifest gives a model kind the engine does not write.".to_owned(),
            "input" => "The manifest's input does not match the export: its name, type or \
                features."
                .to_owned(),
            "output" => "The manifest's output does not match the export: its probabilities \
                or labels."
                .to_owned(),
            "onnx_sha256" => {
                "The manifest's checksum for the ONNX copy is not a SHA-256.".to_owned()
            }
            "onnx_missing" => "The ONNX copy the manifest names is not there.".to_owned(),
            "onnx_sha256_mismatch" => {
                "The ONNX copy changed after the manifest was written.".to_owned()
            }
            "training" => "The manifest's training record is not one the engine writes: its \
                Perpetual version, budget or seed."
                .to_owned(),
            "model_sha256" => {
                "The manifest's checksum for the Perpetual copy is not a SHA-256.".to_owned()
            }
            "model_missing" => "The Perpetual copy the manifest names is not there.".to_owned(),
            "model_sha256_mismatch" => {
                "The Perpetual copy changed after the manifest was written.".to_owned()
            }
            "not_json" => "The manifest is not JSON.".to_owned(),
            "too_large" => "The manifest is too large to be one the engine wrote, so it was \
                not read."
                .to_owned(),
            "unreadable" => "The manifest could not be read.".to_owned(),
            other => format!("The manifest does not match the export ({}).", plain(other)),
        }
    }

    /// `Perpetual, 18 features, labels SELL, HOLD, BUY`.
    #[must_use]
    pub fn model_shape(
        kind: Option<&str>,
        features: Option<u64>,
        labels: Option<&[String]>,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(kind) = kind {
            parts.push(match kind {
                "perpetual" => "Perpetual".to_owned(),
                "catboost" => "CatBoost".to_owned(),
                "random_forest" => "Random forest".to_owned(),
                other => plain(other),
            });
        }
        if let Some(n) = features {
            let unit = if n == 1 { "feature" } else { "features" };
            parts.push(format!(
                "{} {unit}",
                en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
            ));
        }
        if let Some(labels) = labels.filter(|l| !l.is_empty()) {
            parts.push(format!("labels {}", labels.join(", ")));
        }
        parts.join(", ")
    }

    /// `Saved model, written 15 Dec 2026, 10:14:00 IST`.
    #[must_use]
    pub fn written(kind: &str, at: Option<&str>) -> String {
        match at {
            Some(at) => format!("{kind}, written {at}"),
            None => kind.to_owned(),
        }
    }

    /// `1 of 5 ready`.
    #[must_use]
    pub fn ready_of(ready: usize, total: u64) -> String {
        format!(
            "{} of {} ready",
            en_in::quantity(i64::try_from(ready).unwrap_or(i64::MAX)),
            en_in::quantity(i64::try_from(total).unwrap_or(i64::MAX))
        )
    }

    // Signal retraining.
    /// The section's heading.
    pub const RETRAINING: &str = "Retraining";
    /// Under the heading.
    pub const RETRAINING_NOTE: &str = "Signal model retraining attempts the engine holds since \
        it started, newest first. Older ones are only in the engine's retraining log.";
    /// No attempt yet.
    pub const NO_RETRAINING: &str = "No retraining attempt since the engine started.";
    /// The engine does not retrain signal models.
    pub const RETRAINING_NOT_OPEN: &str = "Signal retraining is not running in the engine.";
    /// The new model replaced the old one.
    pub const ACCEPTED: &str = "Accepted";
    /// The old model was kept.
    pub const KEPT_OLD: &str = "Old model kept";
    /// The attempt did not run to its end.
    pub const NOT_COMPLETED: &str = "Did not finish";

    /// `Test accuracy 58.74%, training 61.23%`.
    #[must_use]
    pub fn accuracy(test: &str, train: &str) -> String {
        format!("Test accuracy {test}, training {train}")
    }

    /// `Drift 0.21, drifted` or `Drift 0.04`.
    #[must_use]
    pub fn drift(score: &str, drifted: bool) -> String {
        if drifted {
            format!("Drift {score}, drifted")
        } else {
            format!("Drift {score}")
        }
    }

    /// `Took 42.4 seconds`.
    #[must_use]
    pub fn took(seconds: &str) -> String {
        format!("Took {seconds} seconds")
    }

    // The Live qualification record.
    /// The heading.
    pub const LIVE_RECORD: &str = "Live qualification";
    /// The suite line.
    pub const SUITE_LINE: &str = "Qualification suite";
    /// No suite is set up.
    pub const NOT_SET_UP: &str = "Not set up";
    /// The record line.
    pub const RECORD_HELD: &str = "Record held";
    /// No record is held.
    pub const NONE_HELD: &str = "None held";
    /// The record qualified.
    pub const QUALIFIED: &str = "Qualified";
    /// The record did not qualify.
    pub const NOT_QUALIFIED: &str = "Did not qualify";
    /// The model revision line.
    pub const MODEL_REVISION: &str = "Model revision";
    /// The policy revision line.
    pub const POLICY_REVISION: &str = "Policy revision";
    /// The expiry line.
    pub const EXPIRES: &str = "Counts until";
    /// The record ran out.
    pub const RAN_OUT: &str = "Ran out";
    /// Under [`RAN_OUT`].
    pub const RAN_OUT_DETAIL: &str = "The engine checks the record again before Live uses it.";
    /// The engine has no qualification owner.
    pub const LIVE_RECORD_NOT_OPEN: &str = "The engine is not keeping a Live qualification \
        record just now.";

    /// `4 cases, a record counts for 10 minutes`.
    #[must_use]
    pub fn suite(cases: u64, lifetime: Option<&str>) -> String {
        let unit = if cases == 1 { "case" } else { "cases" };
        let count = en_in::quantity(i64::try_from(cases).unwrap_or(i64::MAX));
        match lifetime {
            Some(lifetime) => format!("{count} {unit}, a record counts for {lifetime}"),
            None => format!("{count} {unit}"),
        }
    }

    /// `On 4 cases`.
    #[must_use]
    pub fn on_cases(cases: u64) -> String {
        let unit = if cases == 1 { "case" } else { "cases" };
        format!(
            "On {} {unit}",
            en_in::quantity(i64::try_from(cases).unwrap_or(i64::MAX))
        )
    }

    /// A span of seconds in words: `10 minutes`, `2 hours`, `45 seconds`.
    #[must_use]
    pub fn lifetime(seconds: u64) -> String {
        let (n, unit) = if seconds >= 3600 && seconds.is_multiple_of(3600) {
            (seconds / 3600, "hour")
        } else if seconds >= 60 && seconds.is_multiple_of(60) {
            (seconds / 60, "minute")
        } else {
            (seconds, "second")
        };
        let plural = if n == 1 { "" } else { "s" };
        format!(
            "{} {unit}{plural}",
            en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX))
        )
    }

    // Later.
    /// The heading of what the engine does not answer yet.
    pub const LATER: &str = "Not shown";
    /// What the engine does not answer yet.
    pub const LATER_ITEMS: [&str; 1] =
        ["Walk-forward results. The engine computes them when asked and stores none."];
}

/// Settings, Security: the password, the PIN and the authenticator.
pub mod security {
    /// Without a session.
    pub const NEEDS_ENGINE: &str = "Sign in under System to change these.";
    /// Goes there.
    pub const OPEN_SYSTEM: &str = "Open System settings";
    /// While the account is read.
    pub const READING: &str = "Reading your account…";
    /// The heading over the password.
    pub const PASSWORD_HEADING: &str = "Password";
    /// Under it.
    pub const PASSWORD_DETAIL: &str = "You sign in to FlintTrade with it.";
    /// What a new password does.
    pub const PASSWORD_LOSES: &str = "Every other screen that is signed in has to sign in again. \
        Nobody can reset this password for you, so keep it somewhere safe.";
    /// Opens and sends the change.
    pub const CHANGE_PASSWORD: &str = "Change password";
    /// The password in use, when another is to take its place.
    pub const PASSWORD_NOW: &str = "Password now";
    /// The new one.
    pub const PASSWORD_NEW: &str = "New password";
    /// The new one again.
    pub const PASSWORD_AGAIN: &str = "New password again";
    /// The password, for another change.
    pub const PASSWORD: &str = "Your password";
    /// The code of the authenticator in use.
    pub const CODE_NOW: &str = "Code from your authenticator app";
    /// It was changed.
    pub const PASSWORD_CHANGED: &str = "Your password is changed.";
    /// The heading over the PIN.
    pub const PIN_HEADING: &str = "PIN";
    /// Under it.
    pub const PIN_DETAIL: &str = "Six digits that unlock the desk and confirm changes to limits.";
    /// Under it while there is none.
    pub const NO_PIN_DETAIL: &str = "You have no PIN. With one, the desk can lock, and changes to \
        limits are confirmed with it.";
    /// Opens the change.
    pub const CHANGE_PIN: &str = "Change PIN";
    /// Opens it while there is none.
    pub const SET_PIN: &str = "Set a PIN";
    /// The new PIN.
    pub const PIN_NEW: &str = "New PIN";
    /// The new PIN again.
    pub const PIN_AGAIN: &str = "New PIN again";
    /// Sends it.
    pub const SAVE_PIN: &str = "Save PIN";
    /// It was changed.
    pub const PIN_CHANGED: &str = "Your PIN is saved.";
    /// The heading over the authenticator.
    pub const APP_HEADING: &str = "Authenticator app";
    /// Under it.
    pub const APP_DETAIL: &str = "In use. Signing in asks for its code as well as your password.";
    /// Under it while there is none.
    pub const NO_APP_DETAIL: &str = "Not set up. With one, signing in also asks for a code from \
        your phone. Live needs it.";
    /// Opens the change.
    pub const CHANGE_APP: &str = "Use another app or phone";
    /// Opens it while there is none.
    pub const SET_APP: &str = "Set up an app";
    /// What making another does.
    pub const APP_REPLACES: &str = "The codes and backup codes you have now stop working at once. \
        Lost your phone? Type one of your backup codes as the code.";
    /// Makes it.
    pub const MAKE_APP: &str = "Make a new key";
    /// It is in use.
    pub const APP_CHANGED: &str = "Your authenticator app is set up.";
    /// Leaves the change.
    pub const CANCEL: &str = "Cancel";
    /// The change is on its way.
    pub const ASKING: &str = "Saving…";
    /// The session is over.
    pub const SIGN_IN_AGAIN: &str = "The session ended. Sign in again under System.";
    /// The answer was lost.
    pub const NOT_KNOWN: &str = "No answer came, so it may or may not have been changed. Sign in \
        again to see.";
}

/// Settings, Practice: its money, and starting it again.
pub mod practice_settings {
    /// The heading over the money.
    pub const MONEY: &str = "Practice money";
    /// What the account began with and has.
    #[must_use]
    pub fn money_now(start: &str, now: &str) -> String {
        format!("You started with {start} and have {now} now, before open positions.")
    }
    /// Outside Practice.
    pub const NEEDS_PRACTICE: &str = "Choose Practice at the top to change these.";
    /// The box.
    pub const MONEY_BOX: &str = "Start with (₹)";
    /// Under it.
    pub const MONEY_DETAIL: &str = "At least ₹1,000. What you have now moves by the difference, and \
        your positions and orders stay.";
    /// Sends it.
    pub const MONEY_SAVE: &str = "Save";
    /// It is saved.
    pub const MONEY_SAVED: &str = "Your Practice money is changed.";
    /// Not an amount that can be used.
    pub const MONEY_WRONG: &str = "Type an amount of at least ₹1,000.";
    /// The heading over starting again, and its button.
    pub const AGAIN: &str = "Start Practice again";
    /// Under it.
    pub const AGAIN_DETAIL: &str = "Clears every Practice order, trade and position, also in the \
        Journal, and gives you the starting money back. Each strategy's own record stays, and so \
        do your limits. Stop any strategy or agent that is running first.";
    /// Asked once more.
    pub const SURE: &str = "This can't be undone. To keep a copy, make a backup first.";
    /// Does it.
    pub const CLEAR: &str = "Clear and start again";
    /// Does not.
    pub const KEEP: &str = "Keep it";
    /// It is done.
    pub const CLEARED: &str = "Practice starts again from here.";
    /// An engine without the routes.
    pub const NOT_THERE: &str = "This engine can't change Practice from here.";
    /// No answer.
    pub const NOT_KNOWN: &str = "The engine did not answer. Look at your Practice money before you \
        try again.";
}

/// The depository's approval before shares held are sold.
pub mod selling {
    /// The button beside an account, and its page's heading.
    pub const APPROVE: &str = "Approve selling";
    /// Leaves the page.
    pub const BACK: &str = "Back";
    /// While it is read.
    pub const READING: &str = "Asking your broker.";
    /// It could not be read.
    pub const NO_ANSWER: &str = "Your broker did not answer. Try again in a moment.";
    /// The account's sign-in has ended.
    pub const SIGN_IN: &str = "This account is signed out. Go back and sign in again first.";
    /// The desk's session may not do it.
    pub const NOT_ALLOWED: &str = "This session may not do that. Sign out of FlintTrade and in \
        again, then try again.";
    /// The engine has no such part.
    pub const NOT_THERE: &str = "The engine running now cannot show this.";
    /// What an approval is.
    pub const DETAIL: &str = "The shares you own are kept at a depository. Before your broker may \
        sell any, you approve it there with a TPIN, and the approval lasts for the day. Do it \
        before you sell. Approving sells nothing, and FlintTrade never sees your TPIN.";
    /// No approval is needed.
    pub const NOT_NEEDED: &str = "You have already given this broker a standing permission (a \
        DDPI or a power of attorney), so your shares can be sold without approving each time.";
    /// The broker's API has no page for it.
    #[must_use]
    pub fn in_the_app(broker: &str) -> String {
        format!(
            "{broker} has no page FlintTrade can open for this. If it asks for an approval, give \
             it in {broker}'s own app or site, then sell here."
        )
    }
    /// Opens the page.
    pub const OPEN: &str = "Open the approval page";
    /// Has the TPIN sent.
    pub const SEND_PIN: &str = "Send me a TPIN";
    /// Reads it again.
    pub const AGAIN: &str = "Check again";
    /// The page was opened.
    pub const OPENED: &str = "The page is open in your browser. Approve there, then press Check \
        again.";
    /// The TPIN was asked for.
    pub const PIN_SENT: &str = "The depository is sending the TPIN to your phone and email.";
    /// Every share is approved.
    pub const ALL_APPROVED: &str = "Every share here is approved for today.";
    /// There is nothing to approve.
    pub const NO_SHARES: &str = "This account has no delivered shares to approve.";
    /// The page's address was not one to open.
    pub const BAD_PAGE: &str = "The page your broker gave could not be opened.";
    /// A column.
    pub const SHARE: &str = "Share";
    /// A column.
    pub const HELD: &str = "Held";
    /// A column.
    pub const APPROVED: &str = "Approved today";
    /// The broker does not say how many are.
    pub const NOT_SAID: &str = "Not known";
    /// Some shares could not be read.
    pub const SOME_UNREAD: &str = "Some shares could not be read, so they are not listed.";
    /// Where to go after a sale was refused for want of it.
    pub const WHERE: &str = "Approve it in Settings, Brokers, Approve selling.";
}

/// What changed at the brokers while FlintTrade was not looking.
pub mod held_since {
    /// The part's heading in Settings, Brokers.
    pub const HEADING: &str = "Since FlintTrade last looked";
    /// Under it.
    pub const DETAIL: &str = "What each account holds is compared once after a start or a \
        sign-in. A change can be a trade in another app, an order that filled late or something \
        your broker did.";
    /// The notice's title.
    #[must_use]
    pub fn changed(account: &str) -> String {
        format!("{account} changed while FlintTrade was not looking")
    }
    /// When it last looked.
    #[must_use]
    pub fn since(when: &str) -> String {
        format!("Since {when}")
    }
    /// One change: `TCS was 10, now 0`.
    #[must_use]
    pub fn change(symbol: &str, was: &str, now: &str) -> String {
        format!("{symbol} was {was}, now {now}")
    }
    /// Those the notice has no room for.
    #[must_use]
    pub fn more(count: usize) -> String {
        format!("and {count} more")
    }
    /// Nothing changed.
    pub const NOTHING: &str = "Nothing changed";
    /// Nothing was kept of it before.
    pub const FIRST: &str = "First look";
    /// What was kept does not read.
    pub const UNREADABLE: &str = "What was kept could not be read";
    /// Not read whole yet.
    pub const WAITING: &str = "Not read yet";
}

/// What a broker would block for the legs of a basket or a strategy.
pub mod basket_margin {
    /// The figure.
    pub const MARGIN: &str = "Margin needed";
    /// The broker gave none.
    pub const NOT_KNOWN: &str = "Not known";
    /// The account's sign-in has ended.
    pub const SIGN_IN: &str = "The broker's sign-in has ended, so it gives no margin. Sign in \
        again in Settings.";
    /// It switched the read off.
    pub const CLOSED: &str = "The broker gives no margin just now.";

    /// `₹64,200 less with the hedge`.
    #[must_use]
    pub fn saved(amount: &str) -> String {
        format!("{amount} less with the hedge")
    }

    /// Whose figure it is and what it leaves out.
    #[must_use]
    pub fn from(account: &str) -> String {
        format!("Margin from {account}, for these legs alone. What you hold already isn't counted.")
    }
}

/// The Journal's tab of what the brokers say they charged.
pub mod broker_charges {
    /// The tab.
    pub const TAB: &str = "Charges";
    /// What it shows.
    pub const DETAIL: &str = "What the broker says it charged on these days, beside what FlintTrade \
        estimated for the trades it kept. Only Upstox gives this.";
    /// While it is read.
    pub const READING: &str = "Asking the broker what it charged.";
    /// No account of a broker that says it.
    pub const NO_ACCOUNT: &str = "No Upstox account is added. Other brokers do not say what they \
        charged, so their contract notes are the place to look.";
    /// The account is not signed in.
    pub const SIGN_IN: &str = "Sign in to this Upstox account to see what it was charged.";
    /// The broker did not answer.
    pub const LATER: &str = "Upstox did not answer. Press Refresh to ask again.";
    /// The engine is too old.
    pub const NEVER: &str = "The engine running now cannot ask for this.";
    /// More days than one ask takes.
    pub const TOO_LONG: &str = "Upstox gives at most a year at once. Choose fewer days.";
    /// Nothing was charged.
    pub const NOTHING: &str = "Nothing was charged and FlintTrade kept no trade on these days.";
    /// What was charged, in all.
    pub const CHARGED: &str = "Charged";
    /// FlintTrade's estimate.
    pub const ESTIMATED: &str = "Estimated";
    /// The gap between them.
    pub const DIFFERENCE: &str = "Difference";
    /// There is no estimate to hold it against.
    pub const NOT_KNOWN: &str = "Not known";
    /// The kind of trading, over its column.
    pub const KIND: &str = "Traded";
    /// How many trades FlintTrade kept, over its column.
    pub const TRADES: &str = "Trades kept";
    /// The heading over the charges by what they are for.
    pub const BY_KIND: &str = "What it was for";
    /// Shares.
    pub const SHARES: &str = "Shares";
    /// Futures and options.
    pub const FUTURES_OPTIONS: &str = "Futures and options";
    /// Commodities.
    pub const COMMODITIES: &str = "Commodities";
    /// Currency.
    pub const CURRENCY: &str = "Currency";
    /// The broker's own fee.
    pub const BROKERAGE: &str = "Brokerage";
    /// Securities or commodities transaction tax.
    pub const STT: &str = "STT or CTT";
    /// Goods and services tax.
    pub const GST: &str = "GST";
    /// Stamp duty.
    pub const STAMP_DUTY: &str = "Stamp duty";
    /// The exchange's fee.
    pub const EXCHANGE: &str = "Exchange fee";
    /// The clearing fee.
    pub const CLEARING: &str = "Clearing fee";
    /// The exchange's investor protection fund.
    pub const IPFT: &str = "Investor protection fund";
    /// SEBI's fee.
    pub const SEBI: &str = "SEBI fee";
    /// The depository's fee for shares sold.
    pub const DEPOSITORY: &str = "Depository fee";
    /// What the broker names no further.
    pub const OTHERS: &str = "Other charges";

    /// The name of a kind of trading, by the engine's code.
    #[must_use]
    pub fn kind(code: &str) -> &'static str {
        match code {
            "shares" => SHARES,
            "futures_options" => FUTURES_OPTIONS,
            "commodities" => COMMODITIES,
            "currency" => CURRENCY,
            _ => OTHERS,
        }
    }

    /// The broker said nothing of `kinds`.
    #[must_use]
    pub fn unread(kinds: &[&str]) -> String {
        format!(
            "Upstox gave no answer for {}. The total leaves that out.",
            kinds.join(", ").to_lowercase()
        )
    }

    /// Why there is no difference: trades with no estimate.
    #[must_use]
    pub fn not_estimated(count: u32) -> String {
        if count == 1 {
            "FlintTrade could not estimate 1 trade, so the two cannot be compared.".to_owned()
        } else {
            format!("FlintTrade could not estimate {count} trades, so the two cannot be compared.")
        }
    }

    /// FlintTrade kept fewer trades than were made, perhaps.
    pub const KEPT_ONLY: &str = "A broker lists only the day's trades, so FlintTrade has no \
        estimate for days it did not run. The broker's figure includes them.";
}

/// The widget of past prices: coins, and contracts that have expired.
pub mod past {
    /// A future, in a contract's name.
    pub const A_FUTURE: &str = "future";
    /// A call, in a contract's name.
    pub const A_CALL: &str = "call";
    /// A put, in a contract's name.
    pub const A_PUT: &str = "put";
    /// The list of coins.
    pub const COINS: &str = "Coins";
    /// The list of expired contracts.
    pub const EXPIRED: &str = "Expired contracts";
    /// No engine.
    pub const NEEDS_ENGINE: &str = "No past prices yet";
    /// What it needs.
    pub const NEEDS_ENGINE_DETAIL: &str = "Sign in to the engine to read them.";
    /// Goes back from a chart to the lists.
    pub const CHOOSE: &str = "Choose another";
    /// What the list of coins is.
    pub const COINS_DETAIL: &str = "Press a coin for its chart, in US dollars, from Delta Exchange. \
        No account is needed. Minutes go back a week, days two years.";
    /// What the list of expired contracts is.
    pub const EXPIRED_DETAIL: &str = "Futures and options of about the last six months, for going \
        over an old trade. They need an Upstox account with its Plus plan.";
    /// The heading of a coin's column.
    pub const COIN: &str = "Coin";
    /// The heading of the price's column.
    pub const PRICE: &str = "Price";
    /// The box that takes an index or a share.
    pub const ON: &str = "Index or share";
    /// What to type in it.
    pub const ON_HINT: &str = "NIFTY, SENSEX or RELIANCE";
    /// What was typed names neither.
    pub const NOT_A_CODE: &str = "No index or share has this code.";
    /// The heading over the days.
    pub const EXPIRED_ON: &str = "Expired on";
    /// Shows every day.
    pub const ALL_DAYS: &str = "Show all days";
    /// The heading over the contracts.
    pub const CONTRACTS: &str = "Contracts";
    /// The future's button.
    pub const FUTURE: &str = "Future";
    /// The heading of the strikes' column.
    pub const STRIKE: &str = "Strike";
    /// A call's button and its column.
    pub const CALL: &str = "Call";
    /// A put's button and its column.
    pub const PUT: &str = "Put";
    /// The box that finds a strike.
    pub const FIND_STRIKE: &str = "Find a strike";
    /// No strike has what was typed.
    pub const NO_STRIKE: &str = "No strike has these figures.";
    /// While a list is read.
    pub const READING: &str = "Reading the list.";
    /// While the candles are read.
    pub const READING_CANDLES: &str = "Reading the past prices.";
    /// The source did not answer.
    pub const LATER: &str = "The list did not come. It is asked for again in a minute.";
    /// The candles did not come.
    pub const LATER_CANDLES: &str = "The past prices did not come. They are asked for again in a \
        minute.";
    /// There is nothing for it.
    pub const NONE: &str = "Nothing is kept for this one.";
    /// There are no candles.
    pub const NO_CANDLES: &str = "There are no past prices for it. It may not have traded.";
    /// No Upstox account is signed in.
    pub const SIGN_IN: &str = "Sign in to an Upstox account first.";
    /// The account has no Plus plan.
    pub const PLAN: &str = "Upstox refused this account. Expired contracts need its Plus plan.";
    /// The engine is too old.
    pub const NEVER: &str = "The engine running now cannot read these.";
}

/// What an order costs before it is sent, and the brokerage of an account.
pub mod charges {
    /// The total's label.
    pub const ESTIMATED: &str = "Estimated charges";
    /// The label of the price at which closing gives the charges back.
    pub const BREAK_EVEN: &str = "Break-even";
    /// There is no estimate.
    pub const NOT_KNOWN: &str = "Not known";
    /// Practice's estimate has no brokerage in it.
    pub const PRACTICE_BROKERAGE: &str =
        "Practice takes no brokerage. In Live, your broker's is added.";
    /// The estimate uses the user's own rate.
    pub const OWN_BROKERAGE: &str = "With your own brokerage rate.";
    /// The engine is too old to estimate charges.
    pub const NOT_THERE: &str = "The engine running now cannot estimate charges.";
    /// The button beside an account, and its page's heading.
    pub const BROKERAGE: &str = "Brokerage";
    /// What the page is for.
    pub const BROKERAGE_DETAIL: &str = "What your broker takes for each order, before taxes and \
        exchange charges. If you have your own price with it, type it here. The estimates on the \
        order ticket and the basket use it. It changes nothing at the broker.";
    /// Leaves the page.
    pub const BACK: &str = "Back";
    /// While it is read.
    pub const READING: &str = "Reading the brokerage.";
    /// It could not be read.
    pub const NOT_READ: &str = "The brokerage could not be read. Go back and try again.";
    /// A change was sent and no answer came.
    pub const NOT_SAVED: &str = "The engine did not answer. Check the rate below and try again.";
    /// Types an own rate, or another one.
    pub const SET_OWN: &str = "Set your own";
    /// Changes the own rate.
    pub const CHANGE: &str = "Change";
    /// Goes back to the broker's rate.
    pub const USE_BROKERS: &str = "Remove yours";
    /// The rate is the user's own.
    pub const YOURS: &str = "Your own rate";
    /// No rate is known.
    pub const UNKNOWN: &str = "Not known";
    /// Why none is known.
    pub const UNKNOWN_DETAIL: &str = "Your broker does not publish one. Estimates leave it out.";
    /// A rate of nothing.
    pub const FREE: &str = "Free";
    /// The box for rupees an order.
    pub const PER_ORDER: &str = "Rupees an order";
    /// The box for a share of the value.
    pub const PERCENT: &str = "Percent of the order's value";
    /// The box for the least taken.
    pub const LEAST: &str = "The least it takes, in rupees";
    /// The box for rupees a lot.
    pub const PER_LOT: &str = "Rupees a lot";
    /// How the boxes work together.
    pub const RATE_DETAIL: &str = "Fill in what applies and leave the rest empty. With both \
        rupees and a percentage, the lower one is used. Type 0 if it is free.";
    /// Keeps the rate typed.
    pub const SAVE: &str = "Save rate";
    /// While it is saved.
    pub const SAVING: &str = "Saving";

    /// `₹20.00 an order`.
    #[must_use]
    pub fn an_order(rupees: &str) -> String {
        format!("{rupees} an order")
    }

    /// `0.05% of its value`.
    #[must_use]
    pub fn of_value(percent: &str) -> String {
        format!("{percent} of its value")
    }

    /// `₹20.00 an order or 0.05% of its value, the lower`.
    #[must_use]
    pub fn the_lower(flat: &str, percent: &str) -> String {
        format!("{flat} or {percent}, the lower")
    }

    /// `₹10.00 a lot`.
    #[must_use]
    pub fn a_lot(rupees: &str) -> String {
        format!("{rupees} a lot")
    }

    /// `, at least ₹5.00`, after a rate.
    #[must_use]
    pub fn at_least(rate: &str, rupees: &str) -> String {
        format!("{rate}, at least {rupees}")
    }

    /// Two rates taken together.
    #[must_use]
    pub fn plus(one: &str, other: &str) -> String {
        format!("{one}, plus {other}")
    }

    /// Where a broker's rate is from.
    #[must_use]
    pub fn published(broker: &str, read_on: &str) -> String {
        format!("{broker}'s own price list, read on {read_on}")
    }

    /// The broker's rate, under the user's own.
    #[must_use]
    pub fn broker_publishes(broker: &str, rate: &str) -> String {
        format!("Yours. {broker} publishes {rate}")
    }
}

/// The adopted signal model's calls on the chart and the option chain.
pub mod signals {
    /// The chart's switch that shows the model's call on each bar.
    pub const TOGGLE: &str = "Model signals";
    /// The switch's note when the engine's models folder holds no signal
    /// model the desk can score with.
    pub const NO_MODEL: &str = "No adopted model";
    /// The switch's note when the model's files are there but refused.
    pub const REFUSED: &str = "Model refused";
    /// The switch's note on an option's chart: the model scores the
    /// future's bars only.
    pub const FUTURE_ONLY: &str = "Future only";
    /// The switch's note on candles longer than a minute: the model scores
    /// one-minute bars only.
    pub const MINUTE_ONLY: &str = "1-minute candles only";
    /// The option chain's figure for the underlying's latest call.
    pub const CHAIN_FIGURE: &str = "Model signal";
    /// The chain figure while there are too few closed bars to score.
    pub const WARMING_UP: &str = "Warming up";
    /// A long call.
    pub const LONG: &str = "Long";
    /// A short call.
    pub const SHORT: &str = "Short";
    /// A flat call.
    pub const FLAT: &str = "Flat";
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
        let names: Vec<&str> = InterfaceFace::ALL
            .iter()
            .map(|&v| interface_face(v))
            .collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        let names: Vec<&str> = NumbersFace::ALL.iter().map(|&v| numbers_face(v)).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
    }

    #[test]
    fn typeface_words_name_the_shipped_faces() {
        // The shipped faces read as their family names.
        assert_eq!(
            Some(interface_face(InterfaceFace::Barlow)),
            InterfaceFace::Barlow.family()
        );
        assert_eq!(
            Some(numbers_face(NumbersFace::GeistMono)),
            NumbersFace::GeistMono.family()
        );
        for name in [
            interface_face(InterfaceFace::System),
            numbers_face(NumbersFace::SystemMono),
        ] {
            assert!(name.starts_with("System"), "{name}");
        }
        assert_ne!(desk::INTERFACE_TEXT, desk::NUMBERS_TEXT);
        assert!(desk::TYPEFACE_DETAIL.ends_with('.'));
        assert!(desk::TYPEFACE_DETAIL.contains("Barlow"));
        assert!(desk::TYPEFACE_DETAIL.contains("Geist Mono"));
        assert!(desk::SETTINGS_DETAIL.contains("typefaces"));
        // Indian English: "colour", "centre"; no American spellings.
        for word in [
            desk::INTERFACE_TEXT,
            desk::NUMBERS_TEXT,
            desk::TYPEFACE_DETAIL,
            interface_face(InterfaceFace::System),
            numbers_face(NumbersFace::SystemMono),
        ] {
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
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
    fn signal_words_are_set_and_tell_the_three_calls_apart() {
        let all = [
            signals::TOGGLE,
            signals::NO_MODEL,
            signals::REFUSED,
            signals::FUTURE_ONLY,
            signals::MINUTE_ONLY,
            signals::CHAIN_FIGURE,
            signals::WARMING_UP,
            signals::LONG,
            signals::SHORT,
            signals::FLAT,
        ];
        for word in all {
            assert!(!word.is_empty());
            assert_eq!(word, word.trim());
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        let calls = [signals::LONG, signals::SHORT, signals::FLAT];
        assert!(
            calls
                .iter()
                .enumerate()
                .all(|(i, a)| !calls[i + 1..].contains(a))
        );
        // A call is never worded as an order side.
        for call in calls {
            assert_ne!(call, side(Side::Buy));
            assert_ne!(call, side(Side::Sell));
        }
    }

    #[test]
    fn desk_words_are_set_and_spelt_the_indian_english_way() {
        let all = [
            desk::APP_NAME,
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
            desk::ORDERS_FOOTNOTE,
            desk::LOCKED_TITLE,
            desk::PIN_PROMPT,
            desk::LOCKED_ELSEWHERE,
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
            desk::SETTINGS,
            desk::SETTINGS_DETAIL,
            desk::APPEARANCE,
            desk::SHORTCUTS,
            desk::LOGS,
            desk::PIN_LOCK,
            desk::LINK_COLOUR,
            desk::LINK_COLOUR_DETAIL,
            desk::APPEARANCE_DETAIL,
            desk::INTERFACE_TEXT,
            desk::NUMBERS_TEXT,
            desk::TYPEFACE_DETAIL,
            desk::KEYS,
            desk::ACTION,
            desk::CHANGE_KEYS_DETAIL,
            desk::SHORTCUT_SETTINGS,
            desk::SHORTCUT_LOCK,
            desk::SHORTCUT_QUIT,
            desk::SHORTCUT_CLOSE_SETTINGS,
            desk::SHORTCUT_UNLOCK,
            desk::SHORTCUT_REMOVE_DIGIT,
            desk::SHORTCUT_CLEAR_DIGITS,
            desk::LOG_FILE,
            desk::LOG_DETAIL,
            desk::LOG_UNAVAILABLE,
            desk::COPY_PATH,
            desk::PATH_COPIED,
            desk::OPEN_FOLDER,
            desk::IDLE_LOCK,
            desk::IDLE_LOCK_DETAIL,
            desk::IDLE_LOCK_NO_PIN,
            desk::LESS,
            desk::MORE,
            desk::SHOW_DESK,
            desk::QUIT,
            desk::TRAY_TOOLTIP,
            desk::QUIT_QUESTION,
            desk::QUIT_NOTE,
            desk::KEEP_RUNNING,
            desk::NO_GPU_NOTICE,
            desk::NO_GPU_DETAIL,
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
            desk::TOOL_RAY,
            desk::TOOL_HORIZONTAL_LINE,
            desk::TOOL_RECTANGLE,
            desk::TOOL_FIB,
            desk::TOOL_MEASURE,
        ];
        assert!(
            tools
                .iter()
                .enumerate()
                .all(|(i, a)| !tools[i + 1..].contains(a))
        );
        // The way back to the newest candle must not read as the Live mode.
        assert_ne!(desk::LATEST, mode(Mode::Live));
        assert!(desk::ORDERS_FOOTNOTE.ends_with('.'));
    }

    #[test]
    fn pin_lock_words_read_as_one_set() {
        // Full sentences end with a full stop; the lockout line is followed
        // by a time, so it does not.
        for sentence in [
            desk::PIN_PROMPT,
            desk::LOCKED_ELSEWHERE,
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
    fn settings_tray_and_quit_words_read_as_one_set() {
        for sentence in [
            desk::SETTINGS_DETAIL,
            desk::LINK_COLOUR_DETAIL,
            desk::APPEARANCE_DETAIL,
            desk::TYPEFACE_DETAIL,
            desk::CHANGE_KEYS_DETAIL,
            desk::LOG_DETAIL,
            desk::LOG_UNAVAILABLE,
            desk::PATH_COPIED,
            desk::IDLE_LOCK_DETAIL,
            desk::IDLE_LOCK_NO_PIN,
            desk::QUIT_NOTE,
            desk::NO_GPU_DETAIL,
        ] {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        // Headings, labels and the top bar's notice are not sentences.
        for label in [
            desk::SETTINGS,
            desk::APPEARANCE,
            desk::SHORTCUTS,
            desk::LOGS,
            desk::PIN_LOCK,
            desk::LINK_COLOUR,
            desk::SHOW_DESK,
            desk::QUIT,
            desk::NO_GPU_NOTICE,
        ] {
            assert!(!label.ends_with('.'), "{label}");
        }
        assert!(desk::QUIT_QUESTION.ends_with('?'));
        // The Settings sections have distinct names.
        let sections = [
            desk::APPEARANCE,
            desk::SHORTCUTS,
            desk::LOGS,
            desk::PIN_LOCK,
        ];
        assert!(
            sections
                .iter()
                .enumerate()
                .all(|(i, a)| !sections[i + 1..].contains(a))
        );
        // The quit question says what is kept, and never reads as Live.
        assert!(desk::QUIT_NOTE.contains("kept"));
        for word in [desk::QUIT, desk::KEEP_RUNNING, desk::SHOW_DESK] {
            for &value in Mode::ALL {
                assert_ne!(word, mode(value));
            }
        }
        // The logs line promises that PINs are never written.
        assert!(desk::LOG_DETAIL.contains("PINs"));
        // The idle lock's bounds are the ones the desk enforces.
        assert!(desk::IDLE_LOCK_DETAIL.contains("From 1 to 120 minutes"));
        // Indian English: "colour", never "color".
        assert!(desk::LINK_COLOUR.contains("colour"));
    }

    #[test]
    fn settings_panel_words_read_as_one_set() {
        use super::settings as s;
        let sentences = [
            s::DISPLAY_NAME_DETAIL,
            s::NAME_TOO_LONG,
            s::NAME_SAVED,
            s::MODE_DETAIL,
            s::LIVE_LOCKED_DETAIL,
            s::SESSION_NO_PIN,
            s::ON_CLOSE_DETAIL,
            s::AWAKE_DETAIL,
            s::NO_TRAY,
            s::ENGINE_NOTE,
            s::DESK_LIMITS_DETAIL,
            s::ORDER_LIMITS_DETAIL,
            s::LIMITS_SAVED,
            s::LIMITS_NOT_KNOWN,
            s::PAUSE_ACCOUNTS_DETAIL,
            s::ACCOUNT_PAUSED,
            s::ACCOUNT_RESUMED,
            s::PAUSE_NOT_KNOWN,
            s::LIMITS_REFUSED,
            s::DAY_PAUSED,
            s::DAY_CLOSED,
            s::DESK_FILES_DETAIL,
            s::ABOUT_DETAIL,
            desk::SETTINGS_DETAIL,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        let labels = [
            s::GROUP_ACCOUNT,
            s::GROUP_PREFERENCES,
            s::GROUP_TRADING,
            s::GROUP_SYSTEM,
            s::PROFILE,
            s::SECURITY,
            s::WINDOW,
            s::RISK,
            s::PRACTICE,
            s::BROKERS,
            s::DATA,
            s::SYSTEM,
            s::ABOUT,
            s::DISPLAY_NAME,
            s::DEFAULT_NAME,
            s::SAVE_NAME,
            s::MODE,
            s::LIVE_ORDERS,
            s::SESSION,
            s::ON_CLOSE,
            s::HIDE_TO_TRAY,
            s::ASK_TO_QUIT,
            s::AWAKE,
            s::AWAKE_ON,
            s::AWAKE_OFF,
            s::IN_THE_ENGINE,
            s::RESUME_PIN,
            s::DESK_LIMITS,
            s::LOTS_PER_ORDER,
            s::BREAKER_LOSS,
            s::ORDER_LIMITS,
            s::LIMITS_PIN,
            s::PAUSE_ACCOUNTS,
            s::PAUSE_ACCOUNT,
            s::RESUME_ACCOUNT,
            s::ACCOUNT_IS_PAUSED,
            s::ACCOUNT_TAKES_ORDERS,
            s::AI_LIVE,
            s::AI_CODEX,
            s::AI_STUDIO,
            s::AI_LIVE_WHICH,
            s::AI_LIVE_ACCOUNT,
            s::AI_LIVE_LAST_DAY,
            s::AI_LIVE_GIVE,
            s::AI_LIVE_REPLACE,
            s::AI_LIVE_STOP,
            s::SAVE_LIMITS,
            s::PRACTICE_DAY,
            s::DAY_OPENING,
            s::DAY_PNL,
            s::DAY_PAUSES_AT,
            s::DAY_CLOSES_AT,
            s::ENGINE_LIMITS,
            s::DAILY_LOSS_PAUSE,
            s::DAILY_LOSS_STOP,
            s::MTM_STOP,
            s::MTM_TARGET,
            s::RISK_CAPITAL,
            s::MAX_POSITIONS,
            s::MAX_MARGIN,
            s::MAX_NET_DELTA,
            s::MAX_NET_VEGA,
            s::BROKER_ACCOUNTS,
            s::BROKER_LIMITS,
            s::DESK_FILES,
            s::FILE_LAYOUTS,
            s::FILE_LOOK,
            s::FILE_SETTINGS,
            s::FILE_WATCHLISTS,
            s::FILE_VIDEOS,
            s::FILE_SOUNDS,
            s::ENGINE_DATA,
            s::STORAGE_FOLDERS,
            s::HISTORY_DOWNLOADS,
            s::DOWNLOAD_LIST,
            s::TICK_RETENTION,
            s::GRAPHICS,
            s::GRAPHICS_CARD,
            s::GRAPHICS_SOFTWARE,
            s::GRAPHICS_METAL,
            s::GRAPHICS_UNKNOWN,
            s::GRAPHICS_NOT_CHECKED,
            s::ENGINE_HEALTH,
            s::HEALTH_FIGURES,
            s::ORDER_LATENCY,
            s::VERSION,
            s::LICENCE,
            s::LICENCE_NAME,
            s::TYPEFACES,
            s::TYPEFACES_CREDIT,
            s::PROFILE_MENU,
            s::SIZE,
            s::DEFAULT,
        ];
        for label in labels {
            assert!(!label.is_empty());
            assert!(!label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        // Indian English throughout.
        for word in sentences.iter().chain(labels.iter()) {
            for american in [
                "color", "center", "behavior", "canceled", "gray", "license ", "licensed",
            ] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        // "Licence" is the noun; the font licence's own name keeps its spelling.
        assert_eq!(s::LICENCE, "Licence");
        assert!(s::TYPEFACES_CREDIT.ends_with("Open Font License"));
        // The groups and every section, old and new, have distinct names.
        let groups = [
            s::GROUP_ACCOUNT,
            s::GROUP_PREFERENCES,
            s::GROUP_TRADING,
            s::GROUP_SYSTEM,
        ];
        let sections = [
            s::PROFILE,
            s::SECURITY,
            s::WINDOW,
            s::RISK,
            s::PRACTICE,
            s::BROKERS,
            s::DATA,
            s::SYSTEM,
            s::ABOUT,
            desk::APPEARANCE,
            desk::SHORTCUTS,
            desk::SOUNDS,
            desk::LOGS,
            desk::PIN_LOCK,
        ];
        let all: Vec<&str> = groups.iter().chain(sections.iter()).copied().collect();
        assert!(
            all.iter()
                .enumerate()
                .all(|(i, a)| !all[i + 1..].contains(a))
        );
        // The name's bound is the one the desk enforces.
        assert!(s::DISPLAY_NAME_DETAIL.contains("40 characters"));
        assert!(s::NAME_TOO_LONG.contains("40 characters"));
        // The Live lock never offers a way to unlock it.
        assert!(s::LIVE_LOCKED_DETAIL.contains("Nothing in Settings unlocks it"));
        for &value in Mode::ALL {
            assert_ne!(s::LIVE_ORDERS, mode(value));
        }
        // The engine's sections say plainly that nothing changes orders.
        assert!(s::ENGINE_NOTE.contains("signed in"));
        assert!(s::IN_THE_ENGINE.contains("engine"));
        // The two closing choices differ, and the default name is a name.
        assert_ne!(s::HIDE_TO_TRAY, s::ASK_TO_QUIT);
        assert!(s::DEFAULT_NAME.chars().all(char::is_alphabetic));
    }

    #[test]
    fn phase_seven_words_read_as_one_set() {
        let labels = [
            desk::LAYOUTS,
            desk::NEW_LAYOUT,
            desk::MY_LAYOUT,
            desk::ADD_LAYOUT,
            desk::REMOVE_LAYOUT,
            desk::PICK_LAYOUT,
            desk::USE_TEMPLATE,
            desk::TEMPLATE_SCALPER,
            desk::TEMPLATE_VOLATILITY,
            desk::TEMPLATE_CLASSIC,
            desk::TEMPLATE_WATCHLIST,
            desk::TEMPLATE_MARKET,
            desk::TEMPLATE_HOLDINGS,
            desk::TEMPLATE_STRATEGIES,
            desk::WIDGETS,
            desk::GROUP_TRADING,
            desk::GROUP_TRACKING,
            desk::GROUP_UTILITIES,
            desk::COMING_IN_PHASE_7,
            desk::WIDGET_OPEN_INTEREST,
            desk::WIDGET_STRADDLE,
            desk::WIDGET_DEPTH,
            desk::WIDGET_FLOW,
            desk::WIDGET_LADDER,
            desk::WIDGET_PARTS,
            desk::WIDGET_POSITIONS,
            desk::WIDGET_PORTFOLIO,
            desk::WIDGET_ORDERS,
            desk::WIDGET_WATCHLISTS,
            desk::WIDGET_NEWS,
            desk::WIDGET_COMPANY,
            desk::WIDGET_SCANNER,
            desk::WIDGET_BRIEF,
            desk::WIDGET_HEATMAP,
            desk::WIDGET_OVERNIGHT,
            desk::WIDGET_SEASONALITY,
            desk::WIDGET_VOLATILITY,
            desk::WIDGET_PAIRS,
            desk::WIDGET_ROTATION,
            desk::WIDGET_REPLAY,
            desk::WIDGET_PAST,
            desk::GROUP_STUDIES,
            desk::WIDGET_MARKET,
            desk::WIDGET_DATES,
            desk::WIDGET_COMMODITIES,
            desk::WIDGET_CURRENCY,
            desk::WIDGET_ARBITRAGE,
            desk::WIDGET_CRYPTO,
            desk::WIDGET_PRICE_ALERTS,
            desk::WIDGET_COVERED,
            desk::WIDGET_REBALANCE,
            desk::WIDGET_ASSISTANT,
            desk::WIDGET_POMODORO,
            desk::WIDGET_CALCULATOR,
            desk::WIDGET_VIDEO,
            desk::WIDGET_ADDED,
            desk::LINK_WIDGET,
            desk::INSTRUMENT,
            desk::UNDERLYING,
            desk::FUTURE,
            desk::SPOT,
            desk::ATM,
            desk::ITM,
            desk::OTM,
            desk::STRIKE_DOWN,
            desk::STRIKE_UP,
            desk::STRIKE_ATM,
            desk::BUY_CALL,
            desk::SELL_CALL,
            desk::BUY_PUT,
            desk::SELL_PUT,
            desk::EXIT_ALL,
            desk::LOT_LESS,
            desk::LOT_MORE,
            desk::VALUE,
            desk::ORDER_NOT_PLACED,
            desk::SCALPER_HOTKEYS,
            desk::SHORTCUT_BUY_CALL,
            desk::SHORTCUT_SELL_CALL,
            desk::SHORTCUT_BUY_PUT,
            desk::SHORTCUT_SELL_PUT,
            desk::ON,
            desk::OFF,
            desk::SOUNDS,
            desk::SOUND_EFFECTS,
            desk::SOUND_PREVIEW,
            desk::SOUND_TAB,
            desk::SOUND_START,
            desk::SOUND_FILLED,
            desk::SOUND_FAILED,
            desk::SOUND_TIMER,
        ];
        let sentences = [
            desk::LAYOUT_LIMIT,
            desk::PICK_LAYOUT_DETAIL,
            desk::TEMPLATE_SCALPER_DETAIL,
            desk::TEMPLATE_VOLATILITY_DETAIL,
            desk::TEMPLATE_CLASSIC_DETAIL,
            desk::TEMPLATE_WATCHLIST_DETAIL,
            desk::TEMPLATE_MARKET_DETAIL,
            desk::TEMPLATE_HOLDINGS_DETAIL,
            desk::TEMPLATE_STRATEGIES_DETAIL,
            desk::WIDGETS_DETAIL,
            desk::ADD_HERE,
            desk::COMING_DETAIL,
            desk::HOTKEYS_OFF,
            desk::HOTKEYS_ON,
            desk::REFUSED_NO_MODE,
            desk::REFUSED_LOTS,
            desk::SCALPER_HOTKEYS_DETAIL,
            desk::SOUNDS_DETAIL,
            desk::SOUNDS_UNAVAILABLE,
            desk::LINK_COLOUR_DETAIL,
            desk::SETTINGS_DETAIL,
        ];
        for word in labels.iter().chain(sentences.iter()) {
            assert!(!word.is_empty());
            assert_eq!(*word, word.trim());
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        for label in labels {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        // The templates and the three groups have distinct names.
        for names in [
            &[
                desk::TEMPLATE_SCALPER,
                desk::TEMPLATE_VOLATILITY,
                desk::TEMPLATE_CLASSIC,
                desk::TEMPLATE_WATCHLIST,
                desk::TEMPLATE_MARKET,
                desk::TEMPLATE_HOLDINGS,
                desk::TEMPLATE_STRATEGIES,
            ][..],
            &[
                desk::GROUP_TRADING,
                desk::GROUP_TRACKING,
                desk::GROUP_UTILITIES,
            ],
            &[
                desk::BUY_CALL,
                desk::SELL_CALL,
                desk::BUY_PUT,
                desk::SELL_PUT,
            ],
        ] {
            assert!(
                names
                    .iter()
                    .enumerate()
                    .all(|(i, a)| !names[i + 1..].contains(a))
            );
        }
        // The lot bounds are the ones the desk enforces, and the refusal
        // never reads as if Practice or Live could be opened here.
        assert!(desk::REFUSED_LOTS.contains("from 1"));
        assert!(desk::REFUSED_NO_MODE.contains("Live stays locked"));
        assert!(desk::REFUSED_NO_MODE.contains("broker"));
        assert!(desk::COMING_IN_PHASE_7.contains("Phase 7"));
        for word in [desk::ON, desk::OFF, desk::EXIT_ALL, desk::SPOT] {
            for &value in Mode::ALL {
                assert_ne!(word, mode(value));
            }
        }
    }

    #[test]
    fn broker_data_words_read_as_one_set() {
        let labels = [
            broker_charges::TAB,
            broker_charges::CHARGED,
            broker_charges::ESTIMATED,
            broker_charges::DIFFERENCE,
            broker_charges::NOT_KNOWN,
            broker_charges::KIND,
            broker_charges::TRADES,
            broker_charges::BY_KIND,
            broker_charges::SHARES,
            broker_charges::FUTURES_OPTIONS,
            broker_charges::COMMODITIES,
            broker_charges::CURRENCY,
            broker_charges::BROKERAGE,
            broker_charges::STT,
            broker_charges::GST,
            broker_charges::STAMP_DUTY,
            broker_charges::EXCHANGE,
            broker_charges::CLEARING,
            broker_charges::IPFT,
            broker_charges::SEBI,
            broker_charges::DEPOSITORY,
            broker_charges::OTHERS,
            past::A_FUTURE,
            past::A_CALL,
            past::A_PUT,
            past::COINS,
            past::EXPIRED,
            past::NEEDS_ENGINE,
            past::CHOOSE,
            past::COIN,
            past::PRICE,
            past::ON,
            past::ON_HINT,
            past::EXPIRED_ON,
            past::ALL_DAYS,
            past::CONTRACTS,
            past::FUTURE,
            past::STRIKE,
            past::CALL,
            past::PUT,
            past::FIND_STRIKE,
        ];
        let sentences = [
            broker_charges::DETAIL,
            broker_charges::READING,
            broker_charges::NO_ACCOUNT,
            broker_charges::SIGN_IN,
            broker_charges::LATER,
            broker_charges::NEVER,
            broker_charges::TOO_LONG,
            broker_charges::NOTHING,
            broker_charges::KEPT_ONLY,
            past::NEEDS_ENGINE_DETAIL,
            past::COINS_DETAIL,
            past::EXPIRED_DETAIL,
            past::NOT_A_CODE,
            past::NO_STRIKE,
            past::READING,
            past::READING_CANDLES,
            past::LATER,
            past::LATER_CANDLES,
            past::NONE,
            past::NO_CANDLES,
            past::SIGN_IN,
            past::PLAN,
            past::NEVER,
        ];
        for word in labels.iter().chain(&sentences) {
            assert_eq!(*word, word.trim());
            assert!(!word.is_empty() && !word.contains("  "), "{word}");
        }
        for label in labels {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        assert_eq!(
            broker_charges::unread(&[broker_charges::CURRENCY]),
            "Upstox gave no answer for currency. The total leaves that out."
        );
        assert!(broker_charges::not_estimated(1).contains("1 trade,"));
        assert!(broker_charges::not_estimated(3).contains("3 trades,"));
    }

    #[test]
    fn options_widget_words_read_as_one_set() {
        let labels = [
            desk::OI_BY_STRIKE,
            desk::OI_CHANGE,
            desk::OI_TRACKER,
            desk::OI_SIGNALS,
            desk::OI_SIGNAL_FUTURE,
            desk::PCR_TODAY,
            desk::OI_UNUSUAL,
            desk::GEX,
            desk::CALL_OI,
            desk::PUT_OI,
            desk::CALL_OI_CHANGE,
            desk::PUT_OI_CHANGE,
            desk::PCR,
            desk::PCR_VOLUME,
            desk::MAX_PAIN,
            desk::NET_GEX,
            desk::GAMMA_FLIP,
            desk::NO_GAMMA_FLIP,
            desk::GAMMA_DENSITY,
            desk::PEAK_GAMMA,
            desk::EXPECTED_MOVE,
            desk::MOST_CALL_OI,
            desk::MOST_PUT_OI,
            desk::FEWER_STRIKES,
            desk::MORE_STRIKES,
            desk::STRIKES_EACH_SIDE,
            desk::NOT_AVAILABLE,
            desk::CALLS,
            desk::PUTS,
            desk::NOW,
            desk::ATM_STRADDLE,
            desk::CUSTOM_STRADDLE,
            desk::STRADDLE,
            desk::STRANGLE,
            desk::PREMIUM,
            desk::SYNTHETIC_FUTURE,
            desk::ATM_IV,
            desk::IV_SMILE,
            desk::PREMIUM_CHART,
            desk::IV_OVER_TIME,
            desk::SKEW,
            desk::CALL_STRIKE,
            desk::PUT_STRIKE,
            desk::SHORT,
            desk::LONG,
            desk::DAY_PNL,
            desk::SINCE_OPEN,
            desk::CALL_IV,
            desk::PUT_IV,
            desk::MID_IV,
            desk::NO_IV,
            desk::NO_IV_AT,
            desk::STRIKES,
            desk::BID,
            desk::ASK,
            desk::ORDERS,
            desk::VOLUME,
            desk::TOTAL_BID,
            desk::TOTAL_ASK,
            desk::SPREAD,
            desk::OPEN,
            desk::HIGH,
            desk::LOW,
            desk::PREV_CLOSE,
        ];
        let sentences = [
            desk::OI_UNIT_UNKNOWN,
            desk::GEX_DETAIL,
            desk::OI_IN_UNITS,
            desk::TRACKER_DETAIL,
            desk::DAY_PNL_DETAIL,
            desk::FORWARD_NOTE,
            desk::NO_MARKET_DATA,
            desk::NO_MARKET_DATA_DETAIL,
            desk::CHAIN_LIVE_DETAIL,
            desk::PRESS_ADDS_LEG,
            desk::PRESS_SHOWS_OPTION,
            desk::NO_CONTRACTS,
            desk::NO_CONTRACTS_DETAIL,
            desk::LINK_TO_CHART,
            desk::OI_LIVE_DETAIL,
            desk::OI_TRACKER_LIVE_DETAIL,
            desk::OI_SIGNALS_DETAIL,
        ];
        let reasons: Vec<&str> = NoIv::ALL.iter().map(|&r| no_iv(r)).collect();
        let moods: Vec<&str> = PcrSentiment::ALL
            .iter()
            .map(|&p| pcr_sentiment(p))
            .collect();
        let sources: Vec<&str> = ForwardSource::ALL
            .iter()
            .map(|&f| forward_source(f))
            .collect();
        for word in labels
            .iter()
            .chain(sentences.iter())
            .chain(&reasons)
            .chain(&moods)
            .chain(&sources)
        {
            assert!(!word.is_empty());
            assert_eq!(*word, word.trim());
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        for label in labels.iter().chain(&reasons) {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        for names in [&reasons, &moods, &sources] {
            assert!(
                names
                    .iter()
                    .enumerate()
                    .all(|(i, a)| !names[i + 1..].contains(a))
            );
        }
        // The unknown-unit note names what it holds back.
        for what in ["GEX", "gamma flip", "max pain"] {
            assert!(desk::OI_UNIT_UNKNOWN.contains(what), "{what}");
        }
        // With no prices, a market widget says so and makes nothing up.
        assert!(desk::NO_MARKET_DATA.starts_with("No market data"));
        assert!(desk::NO_MARKET_DATA_DETAIL.contains("choose Practice"));
        // The live chain says whose IV it shows and why a column is empty.
        assert!(desk::CHAIN_LIVE_DETAIL.contains("from your broker"));
        assert!(desk::CHAIN_LIVE_DETAIL.contains("worked out from the last prices"));
        assert!(desk::CHAIN_LIVE_DETAIL.contains("OI change"));
        // The live open interest widget says where the change counts from
        // and that the figures it counts from are not written down.
        assert!(desk::OI_LIVE_DETAIL.contains("from your broker"));
        assert!(desk::OI_LIVE_DETAIL.contains("in memory only"));
        assert_eq!(
            desk::oi_counted_from("11:00", true),
            "OI change counts from 11:00, when the desk first saw these figures, not from the open."
        );
        assert_eq!(
            desk::oi_counted_from("12:05", false),
            "OI change counts from when the desk first saw each figure today, as late as 12:05, \
             not from the open."
        );
        for one_time in [true, false] {
            let sentence = desk::oi_counted_from("11:00", one_time);
            assert!(
                sentence.ends_with('.') && !sentence.contains("  "),
                "{sentence}"
            );
        }
        assert!(desk::DAY_PNL_DETAIL.contains("Nothing is placed"));
    }

    #[test]
    fn tracking_widget_words_read_as_one_set() {
        let labels = [
            desk::NO_VALUE,
            desk::TO,
            desk::SIDE,
            desk::FLAT,
            desk::OPEN_POSITIONS,
            desk::CLOSED_POSITIONS,
            desk::TOTAL_PNL,
            desk::UNREALISED_PNL,
            desk::REALISED_PNL,
            desk::TOTAL,
            desk::EXIT,
            desk::NO_MODE,
            desk::PNL_THROUGH_SESSION,
            desk::TIME,
            desk::STATUS,
            desk::REFUSED,
            desk::ALL,
            desk::ALL_POSITIONS,
            desk::NO_ORDERS,
            desk::PLACED_WITH,
            desk::FROM_BUTTON,
            desk::FROM_HOTKEY,
            desk::NAME,
            desk::CHANGE,
            desk::CHANGE_PCT,
            desk::MY_WATCHLIST,
            desk::OPTIONS_WATCHLIST,
            desk::NEW_WATCHLIST,
            desk::ADD_WATCHLIST,
            desk::ADD_SCAN_VIEW,
            desk::REMOVE_WATCHLIST,
            desk::RENAME_WATCHLIST,
            desk::WATCHLIST_MENU,
            desk::ADD_SYMBOL,
            desk::FIND_SHARE,
            desk::REMOVE_SYMBOL,
            desk::MOVE_UP,
            desk::MOVE_DOWN,
            desk::STOCKS,
            desk::OPTIONS,
            desk::SCAN_VIEW,
            desk::SCAN,
            desk::SCAN_RSI_STRONG,
            desk::SCAN_RSI_WEAK,
            desk::SCAN_EMA_UP,
            desk::SCAN_MACD_UP,
            desk::SCAN_VOLUME,
            desk::HEATMAP_SOURCE,
            desk::LARGEST_COMPANIES,
            desk::TILES_EQUAL,
            desk::TILES_BY_SIZE,
            desk::TILES_BY_SECTOR,
            desk::TILES_NOT_PLACED,
            desk::SIZES_OF,
            desk::ALL_SYMBOLS,
            desk::ABOVE,
            desk::BELOW,
            desk::AND,
            desk::LEGEND,
        ];
        let sentences = [
            desk::NO_POSITIONS_DETAIL,
            desk::NO_ORDERS_DETAIL,
            desk::ORDERS_DETAIL,
            desk::WATCHLIST_LIMIT,
            desk::WATCHLIST_FULL,
            desk::ALREADY_LISTED,
            desk::SCAN_VIEW_FIXED,
            desk::EMPTY_WATCHLIST,
            desk::WATCHLIST_DETAIL,
            desk::FINDING_SHARES,
            desk::NO_SHARE_FOUND,
            desk::FIND_SHARES_SIGNED_OUT,
            desk::FIND_SHARES_FAILED,
            desk::NO_MATCHES,
            desk::SCAN_DETAIL,
            desk::HEATMAP_DETAIL,
            desk::TILES_BY_SIZE_DETAIL,
            desk::COMPANIES_LATER,
            desk::COMPANIES_NONE,
            desk::EMPTY_HEATMAP,
        ];
        let indicators: Vec<&str> = Indicator::ALL.iter().map(|&i| scan_indicator(i)).collect();
        let operators: Vec<&str> = Operator::ALL.iter().map(|&o| scan_operator(o)).collect();
        let shares: Vec<&str> = desk::STARTER_SHARES.to_vec();
        for word in labels
            .iter()
            .chain(sentences.iter())
            .chain(&indicators)
            .chain(&operators)
            .chain(&shares)
        {
            assert!(!word.is_empty());
            assert_eq!(*word, word.trim());
            assert!(!word.contains("  "), "{word}");
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        for label in labels.iter().chain(&indicators).chain(&operators) {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        for names in [&indicators, &operators, &shares] {
            assert!(
                names
                    .iter()
                    .enumerate()
                    .all(|(i, a)| !names[i + 1..].contains(a))
            );
        }
        assert!(desk::NO_POSITIONS_DETAIL.contains("connected broker"));
        assert!(desk::ORDERS_DETAIL.contains("Practice account"));
    }

    #[test]
    fn utility_safety_and_automation_words_read_as_one_set() {
        let labels = [
            desk::GROUP_CONTROL,
            desk::WIDGET_SAFETY,
            desk::WIDGET_AUTOMATION,
            desk::WIDGET_AGENT,
            desk::POMODORO_FOCUS,
            desk::POMODORO_SHORT_BREAK,
            desk::POMODORO_LONG_BREAK,
            desk::TIMER_START,
            desk::TIMER_PAUSE,
            desk::TIMER_RESET,
            desk::TIMER_SKIP,
            desk::TIMER_SETTINGS,
            desk::FOCUS_MINUTES,
            desk::SHORT_BREAK_MINUTES,
            desk::LONG_BREAK_MINUTES,
            desk::ROUNDS_BEFORE_LONG_BREAK,
            desk::AUTO_START_BREAKS,
            desk::AUTO_START_FOCUS,
            desk::USUAL_TIMES,
            desk::SESSION,
            desk::OF,
            desk::SESSIONS_DONE,
            desk::CALC_CLEAR,
            desk::CALC_BACK,
            desk::CALC_DIVIDE_BY_ZERO,
            desk::CALC_TOO_LARGE,
            desk::VIDEO_LINK_HINT,
            desk::VIDEO_ADD,
            desk::VIDEO_OPEN,
            desk::VIDEO_REMOVE,
            desk::VIDEO_FROM,
            desk::NO_VIDEOS,
            desk::KILL_SWITCH,
            desk::KILL_CLOSE_AGAIN,
            desk::TURN_OFF,
            desk::KILL_STOP,
            desk::KILL_CLOSE,
            desk::KILL_SWITCH_ON,
            desk::SHORTCUT_KILL_STOP,
            desk::DAY_LOSS,
            desk::SAFETY_NOTICE,
            desk::MTM_BREAKER,
            desk::ARMED,
            desk::TRIPPED,
            desk::DAY_MTM,
            desk::DAY_LOSS_LIMIT,
            desk::KILL_OFF_ANYWAY,
            desk::LIMIT_USED,
            desk::RISK_LIMITS,
            desk::LOTS_PER_ORDER,
            desk::OTHER_MODES,
            desk::LOCKED,
            desk::SCAN_ALERTS,
        ];
        let sentences = [
            desk::POMODORO_DETAIL,
            desk::CALC_DETAIL,
            desk::VIDEO_NOTHING_PASTED,
            desk::VIDEO_NOT_A_LINK,
            desk::VIDEO_ALREADY_SAVED,
            desk::VIDEO_LIST_FULL,
            desk::NO_VIDEOS_DETAIL,
            desk::VIDEO_DETAIL,
            desk::KILL_SWITCH_DETAIL,
            desk::KILL_SWITCH_ON_NOTICE,
            desk::KILL_SWITCH_OFF_NOTICE,
            desk::BREAKER_TRIPPED_NOTICE,
            desk::SAFETY_DETAIL,
            desk::SAFETY_SHARED_DETAIL,
            desk::KILL_SWITCH_SHARED,
            desk::KILL_SWITCH_OFF,
            desk::KILL_STOPPED,
            desk::KILL_CLOSING,
            desk::KILL_WAITING,
            desk::KILL_CLOSE_REACH,
            desk::KILL_CLOSE_REACH_LIVE,
            desk::KILL_CLOSE_LIVE,
            desk::KILL_LIVE_LEFT,
            desk::KILL_DESK_ONLY,
            desk::KILL_LIVE_OPEN,
            desk::KILL_UNREADABLE,
            desk::KILL_CLOSE_LOST,
            desk::KILL_NEEDS_LIVE,
            desk::REFUSED_KILL_SWITCH,
            desk::REFUSED_BREAKER,
            desk::NO_SCAN_ALERTS,
            desk::AUTOMATION_DETAIL,
        ];
        for word in labels.iter().chain(sentences.iter()) {
            assert!(!word.is_empty());
            assert_eq!(*word, word.trim());
            assert!(!word.contains("  "), "{word}");
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        for label in labels {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        // The four groups and the three pomodoro periods have distinct names.
        for names in [
            &[
                desk::GROUP_TRADING,
                desk::GROUP_TRACKING,
                desk::GROUP_UTILITIES,
                desk::GROUP_CONTROL,
            ][..],
            &[
                desk::POMODORO_FOCUS,
                desk::POMODORO_SHORT_BREAK,
                desk::POMODORO_LONG_BREAK,
            ],
        ] {
            assert!(
                names
                    .iter()
                    .enumerate()
                    .all(|(i, a)| !names[i + 1..].contains(a))
            );
        }
        // The safety words say new orders are refused and never read as
        // Live.
        for word in [
            desk::KILL_SWITCH_DETAIL,
            desk::KILL_SWITCH_ON_NOTICE,
            desk::BREAKER_TRIPPED_NOTICE,
            desk::REFUSED_KILL_SWITCH,
            desk::REFUSED_BREAKER,
        ] {
            assert!(word.contains("refuse"), "{word}");
            assert!(!word.contains("Exits"), "{word}");
        }
        assert!(desk::SAFETY_DETAIL.contains("Practice"));
        assert!(desk::AUTOMATION_DETAIL.contains("Nothing here places an order"));
        assert!(desk::VIDEO_DETAIL.contains("no network"));
        assert_eq!(desk::OTHER_MODES, "Live orders");
        for word in [desk::KILL_STOP, desk::TURN_OFF] {
            for &value in Mode::ALL {
                assert_ne!(word, mode(value));
            }
        }
    }

    #[test]
    fn options_tools_words_read_as_one_set() {
        let labels = [
            desk::GROUP_TOOLS,
            desk::WIDGET_BASKET,
            desk::WIDGET_PAYOFF,
            desk::WIDGET_STRATEGY_BUILDER,
            desk::WIDGET_PNL_DASHBOARD,
            desk::CHAIN_TABLE,
            desk::GREEKS_HEATMAP,
            desk::GREEKS,
            desk::GAMMA,
            desk::THETA,
            desk::VEGA,
            desk::INTRINSIC,
            desk::TIME_VALUE,
            desk::OI_IN_LOTS,
            desk::OI_IN_QUANTITY,
            desk::CLICK_ADDS_BUY,
            desk::CLICK_ADDS_SELL,
            desk::PER_UNIT,
            desk::PER_POSITION,
            desk::PER_DAY,
            desk::PER_IV_POINT,
            desk::BUY,
            desk::SELL,
            desk::FUT,
            desk::MULTIPLIER,
            desk::PLACE_BASKET,
            desk::CLEAR_BASKET,
            desk::REMOVE_LEG,
            desk::LEGS,
            desk::NET_PREMIUM,
            desk::DEBIT,
            desk::CREDIT,
            desk::AT_MARKET,
            desk::EMPTY_BASKET,
            desk::NO_STRATEGY_STRIKES,
            desk::LEGS_SENT,
            desk::AT_EXPIRY,
            desk::TARGET_DAY,
            desk::IV_CHANGE,
            desk::POINTS,
            desk::BREAKEVENS,
            desk::NO_BREAKEVEN,
            desk::MAX_PROFIT,
            desk::MAX_LOSS,
            desk::UNLIMITED,
            desk::POP,
            desk::NET_GREEKS,
            desk::FUTURE_AT_EXPIRY,
            desk::EMPTY_PAYOFF,
            desk::BULLISH,
            desk::BEARISH,
            desk::NEUTRAL,
            desk::OTHERS,
            desk::BULL_CALL_SPREAD,
            desk::BULL_PUT_SPREAD,
            desk::BEAR_PUT_SPREAD,
            desk::BEAR_CALL_SPREAD,
            desk::SHORT_STRADDLE,
            desk::SHORT_STRANGLE,
            desk::IRON_CONDOR,
            desk::LONG_STRADDLE,
            desk::LONG_STRANGLE,
            desk::LONG_CALL_BUTTERFLY,
            desk::ADD_TO_BASKET,
            desk::STRIKE_GAP,
            desk::BY_POSITION,
            desk::WINNERS,
            desk::LOSERS,
            desk::BEST_POSITION,
            desk::WORST_POSITION,
            desk::DAY_HIGH_PNL,
            desk::DAY_LOW_PNL,
            desk::ORDERS_FILLED,
            desk::ORDERS_REFUSED,
            desk::TURNOVER,
        ];
        let sentences = [
            desk::CHAIN_DETAIL,
            desk::LATER_EXPIRY_NOTE,
            desk::HEATMAP_SHADING,
            desk::LEG_ADDED,
            desk::BASKET_FULL,
            desk::BASKET_OTHER_UNDERLYING,
            desk::EMPTY_BASKET_DETAIL,
            desk::BASKET_DETAIL,
            desk::BASKET_EMPTY_REFUSED,
            desk::BASKET_LATER_EXPIRY,
            desk::BASKET_TOO_MANY_LOTS,
            desk::BASKET_STOPPED,
            desk::BASKET_MOVED,
            desk::HEDGE_OPEN,
            desk::LEG_REFUSED_STAYS,
            desk::HEDGE_REFUSED,
            desk::HEDGE_UNKNOWN,
            desk::PLACING_BASKET,
            desk::EMPTY_PAYOFF_DETAIL,
            desk::PAYOFF_DETAIL,
            desk::NEAREST_IV_NOTE,
            desk::STRATEGY_DETAIL,
            desk::NO_STRATEGY_STRIKES_DETAIL,
            desk::PNL_DASHBOARD_DETAIL,
        ];
        for word in labels.iter().chain(sentences.iter()) {
            assert!(!word.is_empty());
            assert_eq!(*word, word.trim());
            assert!(!word.contains("  "), "{word}");
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        for label in labels {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        // The five groups, the four outlooks and the ten strategies have
        // distinct names.
        for names in [
            &[
                desk::GROUP_TRADING,
                desk::GROUP_TRACKING,
                desk::GROUP_UTILITIES,
                desk::GROUP_CONTROL,
                desk::GROUP_TOOLS,
            ][..],
            &[desk::BULLISH, desk::BEARISH, desk::NEUTRAL, desk::OTHERS],
            &[
                desk::BULL_CALL_SPREAD,
                desk::BULL_PUT_SPREAD,
                desk::BEAR_PUT_SPREAD,
                desk::BEAR_CALL_SPREAD,
                desk::SHORT_STRADDLE,
                desk::SHORT_STRANGLE,
                desk::IRON_CONDOR,
                desk::LONG_STRADDLE,
                desk::LONG_STRANGLE,
                desk::LONG_CALL_BUTTERFLY,
            ],
        ] {
            assert!(
                names
                    .iter()
                    .enumerate()
                    .all(|(i, a)| !names[i + 1..].contains(a))
            );
        }
        // The basket's refusals say nothing went; the tools say which unit
        // their Greeks are in and that the strategy builder places nothing.
        for word in [
            desk::BASKET_EMPTY_REFUSED,
            desk::BASKET_LATER_EXPIRY,
            desk::BASKET_TOO_MANY_LOTS,
        ] {
            assert!(word.ends_with("nothing was placed."), "{word}");
        }
        assert!(desk::BASKET_DETAIL.contains("desk order gate"));
        assert!(desk::CHAIN_DETAIL.contains("per unit"));
        assert!(desk::PAYOFF_DETAIL.contains("every leg together"));
        assert!(desk::STRATEGY_DETAIL.contains("Nothing is placed here"));
        assert!(desk::PNL_DASHBOARD_DETAIL.starts_with("In Practice"));
        for word in [desk::BUY, desk::SELL, desk::PLACE_BASKET] {
            for &value in Mode::ALL {
                assert_ne!(word, mode(value));
            }
        }
    }

    #[test]
    fn notice_and_basis_words_read_as_one_set() {
        let labels = [
            desk::SOUND_SAFETY,
            desk::NOTICES,
            desk::UNREAD,
            desk::ALL_NOTICES,
            desk::NOTICES_ORDERS,
            desk::NOTICES_SAFETY,
            desk::NOTICES_SYSTEM,
            desk::NOTICES_AI,
            desk::MARK_READ,
            desk::MARK_ALL_READ,
            desk::DISMISS,
            desk::CLEAR_NOTICES,
            desk::ACKNOWLEDGE,
            desk::CLOSE,
            desk::NOTICE_UNREAD,
            desk::NO_NOTICES,
            desk::SHOWING_NEWEST,
            desk::SEARCH_NOTICES,
            desk::SCAN_ALERT,
            desk::NOW_MATCHES,
            desk::BASIS,
            desk::SYNTHETIC_BASIS,
            desk::BASIS_PERCENT,
            desk::PARITY_GAP,
            desk::SHORTCUT_NOTICES,
            desk::SHORTCUT_NOTICE_MOVE_UP,
            desk::SHORTCUT_NOTICE_MOVE_DOWN,
            desk::SHORTCUT_NOTICE_OPEN,
            desk::SHORTCUT_NOTICE_READ,
            desk::SHORTCUT_NOTICE_DISMISS,
            desk::SHORTCUT_NOTICE_CLOSE,
        ];
        let sentences = [
            desk::SOUNDS_DETAIL,
            desk::SAFETY_SOUND_DETAIL,
            desk::NO_NOTICES_DETAIL,
            desk::NOTICES_DETAIL,
            desk::NOTICES_NOT_SAVED,
            desk::BASIS_DETAIL,
        ];
        for word in labels.iter().chain(sentences.iter()) {
            assert!(!word.is_empty());
            assert_eq!(*word, word.trim());
            assert!(!word.contains("  "), "{word}");
            for american in ["color", "center", "behavior", "canceled", "gray"] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        for label in labels {
            assert!(!label.ends_with('.'), "{label}");
        }
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        // The four categories and the history's actions have distinct names.
        for names in [
            &[
                desk::ALL_NOTICES,
                desk::NOTICES_ORDERS,
                desk::NOTICES_SAFETY,
                desk::NOTICES_SYSTEM,
                desk::NOTICES_AI,
            ][..],
            &[
                desk::MARK_READ,
                desk::MARK_ALL_READ,
                desk::DISMISS,
                desk::CLEAR_NOTICES,
                desk::OPEN,
                desk::ACKNOWLEDGE,
                desk::CLOSE,
            ],
        ] {
            assert!(
                names
                    .iter()
                    .enumerate()
                    .all(|(i, a)| !names[i + 1..].contains(a))
            );
        }
        // The sounds list names the safety alert; its rule names Live and
        // says the switch can silence it while Live is locked; the history
        // says how much it keeps, in Indian grouping.
        assert!(desk::SOUNDS_DETAIL.contains("safety alert"));
        assert!(desk::SAFETY_SOUND_DETAIL.contains("Live"));
        assert!(desk::SAFETY_SOUND_DETAIL.contains("locked"));
        assert!(desk::NOTICES_DETAIL.contains("5,000"));
        assert!(desk::BASIS_DETAIL.starts_with("Spot"));
        for word in [desk::ACKNOWLEDGE, desk::DISMISS] {
            for &value in Mode::ALL {
                assert_ne!(word, mode(value));
            }
        }
    }

    #[test]
    fn minutes_read_in_words() {
        assert_eq!(minutes(1), "1 minute");
        assert_eq!(minutes(15), "15 minutes");
        assert_eq!(minutes(120), "120 minutes");
        assert_eq!(minutes(0), "0 minutes");
        assert_eq!(minutes(1500), "1,500 minutes");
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

    #[test]
    fn system_panel_words_read_as_one_set() {
        use super::system as s;
        let sentences = [
            s::ENGINE_ADDRESS_DETAIL,
            s::NOT_RUNNING_DETAIL,
            s::NOT_LOCAL_DETAIL,
            s::NOT_SET_UP_DETAIL,
            s::ACCOUNT_LOCKED_DETAIL,
            s::ENGINE_PAUSED_DETAIL,
            s::SIGNED_OUT_DETAIL,
            s::SESSION_ENDED_DETAIL,
            s::UNREADABLE_DETAIL,
            s::SIGNED_IN_DETAIL,
            s::AUTHENTICATOR_DETAIL,
            s::WRONG_SIGN_IN,
            s::TOO_MANY_TRIES,
            s::SIGN_IN_FAILED,
            s::NO_HEALTH,
            s::NO_LATENCY,
            s::ACTIONS_DETAIL,
            s::ORDER_AUDIT_DETAIL,
            s::NO_ACTIONS,
            s::NO_EVENTS,
            s::AUDIT_NOT_ALLOWED,
            s::AUDIT_NOT_OPEN,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        let labels = [
            s::ENGINE,
            s::ENGINE_ADDRESS,
            s::CHECKING,
            s::NOT_RUNNING,
            s::NOT_LOCAL,
            s::NOT_SET_UP,
            s::ACCOUNT_LOCKED,
            s::ENGINE_PAUSED,
            s::SIGNED_OUT,
            s::SESSION_ENDED,
            s::UNREADABLE,
            s::SIGNED_IN_AS,
            s::SESSION_UNTIL,
            s::READ_AT,
            s::PASSWORD,
            s::AUTHENTICATOR_CODE,
            s::SIGN_IN,
            s::SIGN_OUT,
            s::SIGNING_IN,
            s::REFRESH,
            s::OVERALL,
            s::BROKER_SESSIONS,
            s::STORAGE,
            s::DISK,
            s::MEMORY,
            s::ENGINE_MEMORY,
            s::PROCESSOR,
            s::GRAPHICS_MEMORY,
            s::NETWORK,
            s::OF,
            s::SENT,
            s::RECEIVED,
            s::CORES,
            s::BROKERS_SIGNED_IN,
            s::NOT_SIGNED_IN,
            s::GB,
            s::MB,
            s::AT,
            s::NO_BROKERS,
            s::NOT_MEASURED,
            s::NOT_CHECKED,
            s::STORES_OPEN,
            s::HEALTHY,
            s::DEGRADED,
            s::FAULT,
            s::UNKNOWN,
            s::BROKER,
            s::ORDERS,
            s::AVERAGE,
            s::P50,
            s::P95,
            s::P99,
            s::MS,
            s::ACTIONS,
            s::ORDER_AUDIT,
            s::TIME,
            s::ACTION,
            s::WHO,
            s::EVENT,
            s::DETAILS,
            s::NO_TIME,
            s::BY_ENGINE,
            s::PASSED,
            s::REFUSED,
        ];
        for label in labels {
            assert!(!label.is_empty());
            assert!(!label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        for word in sentences.iter().chain(labels.iter()) {
            for american in [
                "color", "center", "behavior", "canceled", "gray", "license ",
            ] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        // The promise the sign-in makes: memory only, never saved.
        assert!(s::SIGNED_OUT_DETAIL.contains("memory only"));
        assert!(s::SIGNED_OUT_DETAIL.contains("never saved"));
        // Known codes read as words; unknown codes pass through.
        assert_eq!(s::action("auth.login"), "Signed in");
        assert_eq!(
            s::action("gateway.session.refresh"),
            "Broker session renewed"
        );
        assert_eq!(s::action("order.cancelled"), "Order cancelled");
        assert_eq!(s::action("brand.new"), "brand.new");
        assert_eq!(s::audit_event("SAFETY_CHECK"), "Safety check");
        assert_eq!(s::audit_event("SOMETHING_NEW"), "SOMETHING_NEW");
    }

    #[test]
    fn journal_words_read_as_one_set() {
        use super::journal as j;
        use crate::engine::Traded;
        let sentences = [
            j::BAD_START,
            j::BAD_END,
            j::REVERSED,
            j::NEEDS_ENGINE_DETAIL,
            j::NOT_RUNNING_DETAIL,
            j::SESSION_ENDED_DETAIL,
            j::UNREADABLE_DETAIL,
            j::NOT_ALLOWED,
            j::NOT_OPEN,
            j::NO_FILLS,
            j::NO_CLOSED,
            j::EQUITY_DETAIL,
            j::CALENDAR_DETAIL,
            j::HOLDING_DETAIL,
            j::NO_HOLDING,
            j::NO_REWARD_SPREAD,
            j::NO_MATCH,
            j::AT_BROKERS_DETAIL,
            j::NO_BROKER_FILLS,
            j::NOTE_DETAIL,
            j::SAVE_FAILED,
            j::NOTE_TOO_LONG,
            j::NOTE_LOCKED,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
        }
        let labels = [
            j::TITLE,
            j::PERFORMANCE,
            j::CALENDAR,
            j::BREAKDOWN,
            j::FILLS,
            j::NOTES,
            j::FROM,
            j::TO,
            j::STRATEGY,
            j::ALL_STRATEGIES,
            j::SHOW,
            j::TODAY,
            j::WEEK,
            j::MONTH,
            j::QUARTER,
            j::YEAR,
            j::NEEDS_ENGINE,
            j::OPEN_SYSTEM,
            j::NOT_RUNNING,
            j::SESSION_ENDED,
            j::UNREADABLE,
            j::READING,
            j::REFRESH,
            j::NET_PNL,
            j::TRADES,
            j::WIN_RATE,
            j::PROFIT_FACTOR,
            j::NO_LOSSES,
            j::EXPECTANCY,
            j::PER_TRADE,
            j::AVERAGE_WIN,
            j::AVERAGE_LOSS,
            j::REWARD_TO_RISK,
            j::BEST_TRADE,
            j::WORST_TRADE,
            j::MAX_DRAWDOWN,
            j::EQUITY,
            j::STREAKS,
            j::STREAK,
            j::LONGEST_WINS,
            j::LONGEST_LOSSES,
            j::NONE,
            j::by_group(Traded::Practice),
            j::by_group(Traded::AtBrokers),
            j::traded(Traded::Practice),
            j::traded(Traded::AtBrokers),
            j::group(Traded::AtBrokers),
            j::BY_MONTH,
            j::BY_WEEKDAY,
            j::BY_SYMBOL,
            j::PREVIOUS,
            j::NEXT,
            j::THIS_MONTH,
            j::TRADING_DAYS,
            j::GREEN_DAYS,
            j::RED_DAYS,
            j::LOSS,
            j::GAIN,
            j::AVERAGE_PER_TRADE,
            j::HOLDING,
            j::AVERAGE,
            j::MEDIAN,
            j::SHORTEST,
            j::LONGEST,
            j::WEEKLY_WIN_RATE,
            j::MONTHLY_WIN_RATE,
            j::BEST_DAYS,
            j::WORST_DAYS,
            j::INSTRUMENTS,
            j::REWARD_SPREAD,
            j::TIME,
            j::SYMBOL,
            j::EXCHANGE,
            j::SIDE,
            j::QUANTITY,
            j::PRICE,
            j::VALUE,
            j::PNL,
            j::CHARGES,
            j::ALL,
            j::BUY,
            j::SELL,
            j::SEARCH_SYMBOL,
            j::COPY_CSV,
            j::COPIED,
            j::NO_TIME,
            j::NOTE_PLACEHOLDER,
            j::READING_NOTE,
            j::NO_NOTE_YET,
            j::UNSAVED,
            j::SAVING,
            j::TRY_AGAIN,
            j::CLEAR,
            desk::SHORTCUT_JOURNAL,
            desk::SHORTCUT_CLOSE_JOURNAL,
            desk::SHORTCUT_AUTOMATION,
            desk::SHORTCUT_CLOSE_AUTOMATION,
            desk::SHORTCUT_EVALUATION,
            desk::SHORTCUT_CLOSE_EVALUATION,
        ];
        for label in labels {
            assert!(!label.is_empty());
            assert!(!label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        for word in sentences.iter().chain(labels.iter()) {
            for american in [
                "color", "center", "behavior", "canceled", "gray", "realized",
            ] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
            // Nothing on this screen speaks for a model or an assistant.
            for cut in ["coach", " ai ", "assistant"] {
                assert!(!word.to_lowercase().contains(cut), "{word}");
            }
        }
        // With no sign-in, no fill is made up, and it says so.
        assert!(j::NEEDS_ENGINE_DETAIL.contains("Nothing is shown until then"));
        assert_eq!(j::fills(1), "1 fill");
        assert_eq!(j::fills(12_345), "12,345 fills");
        assert_eq!(j::losses(1), "1 loss");
        assert_eq!(j::word_count(0), "0 words");
        assert_eq!(
            j::restored(1),
            "1 fill restored from a backup is left out of the scores."
        );
        assert_eq!(
            j::slice_note(1000, 123_456),
            "Showing the first 1,000 of 1,23,456 fills. Narrow the days to score them all."
        );
        assert_eq!(j::held(flinttrade_core::Decimal::new(375, 1)), "38 min");
        assert_eq!(j::held(flinttrade_core::Decimal::from(125)), "2 h 05 min");
        assert_eq!(j::held(flinttrade_core::Decimal::ZERO), "Under 1 min");
        assert_eq!(j::reward_bucket(5, Some(10)), "0.5 to 1 ×");
        assert_eq!(j::reward_bucket(30, None), "3 × and over");
        assert_eq!(j::range("14 Dec 2026", "14 Dec 2026"), "14 Dec 2026");
        assert_eq!(j::WEEKDAYS[0], "Mon");
    }

    #[test]
    fn setup_words_are_plain_and_promise_nothing() {
        use super::first_run as f;
        for sentence in [
            f::LOCKED,
            f::WELCOME_DETAIL,
            f::RISK_MEANING,
            f::RISK_DETAIL,
            f::ACCOUNT_DETAIL,
            f::USERNAME_RULE,
            f::EMAIL_RULE,
            f::EMAIL_WRONG,
            f::PASSWORD_RULE,
            f::PASSWORDS_DIFFER,
            f::PIN_RULE,
            f::PIN_WRONG,
            f::PIN_EASY,
            f::PINS_DIFFER,
            f::FINISH_DETAIL,
            f::NOT_RUNNING,
            f::WRONG,
            f::TOO_MANY,
            f::EXISTS,
            f::FAILED,
            f::UNFINISHED,
            f::TRADE_DETAIL,
            f::BROKER_DETAIL,
            f::BROKER_WITHOUT,
            f::LIMITS_DETAIL,
            f::READY_DETAIL,
            f::READY_NO_BROKER,
        ] {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains("  "), "{sentence}");
        }
        assert!(f::RISK_DETAIL.contains("afford to lose"));
        assert_eq!(f::brokers_connected(1), "1 broker account connected");
        assert_eq!(f::brokers_connected(2), "2 broker accounts connected");
    }

    #[test]
    fn sign_in_words_are_plain_and_say_where_a_key_goes() {
        use super::broker_sign_in as s;
        for sentence in [
            s::KEEP_KEYS,
            s::KEPT_NOTE,
            s::BAD_ID,
            s::WAITING_DETAIL,
            s::CLOSED_DETAIL,
            s::LOCKED_DETAIL,
            s::REMOVE_DETAIL,
            s::VAULT_CLOSED,
            s::INVALID,
            s::BUSY,
            s::NOT_FOUND,
            s::FRESH_NEEDED,
            s::PAGE_EXPIRED,
            s::CANCELLED,
            s::ALREADY_CONNECTED,
            s::NAME_TAKEN,
            s::NOT_SAVED,
            s::NOT_ALLOWED,
            s::TOO_SOON,
            s::NO_REPLY,
            s::UNKNOWN,
            s::BAD_PAGE,
        ] {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains("  "), "{sentence}");
        }
        assert!(s::LOCKED_DETAIL.contains("never"));
        assert_eq!(s::connect("Upstox"), "Connect Upstox");
        assert_eq!(s::remove("Upstox ••••4821"), "Remove Upstox ••••4821?");
    }

    #[test]
    fn broker_words_are_plain_and_promise_no_live_orders() {
        use super::brokers as b;
        let sentences = [
            b::NEEDS_ENGINE_DETAIL,
            b::NOT_RUNNING_DETAIL,
            b::SESSION_ENDED_DETAIL,
            b::UNREADABLE,
            b::NOT_ALLOWED,
            b::NOT_OPEN,
            b::VAULT_CLOSED,
            b::LIVE_NOTE,
            b::ACCOUNTS_DETAIL,
            b::NO_ACCOUNTS,
            b::NEO_READ_ONLY,
            b::SIGN_IN_AGAIN_LINE,
            b::BROKERS_DETAIL,
            b::NO_BROKERS,
            b::LIMITS_DETAIL,
            b::NO_LIMITS,
            b::ORDER_CAP_NOTE,
            b::DATA_OFF_NOTE,
            b::LATER_DETAIL,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains("  "), "{sentence}");
        }
        let labels = [
            b::NEEDS_ENGINE,
            b::OPEN_SYSTEM,
            b::NOT_RUNNING,
            b::SESSION_ENDED,
            b::READING,
            b::REFRESH,
            b::ACCOUNTS,
            b::SIGNED_IN,
            b::NEED_SIGN_IN,
            b::OPEN_BROKERS,
            b::ACCOUNTS_HEADING,
            b::PRIMARY,
            b::READ_ONLY,
            b::CONNECTED_READ,
            b::CONNECTED,
            b::SIGN_IN_REJECTED,
            b::SIGN_IN_UNCONFIRMED,
            b::COMING_SOON,
            b::NEEDS_FRESH_SIGN_IN,
            b::RETRY_LATER,
            b::NO_SESSION,
            b::UNKNOWN_BROKER,
            b::BROKERS_HEADING,
            b::SIGN_IN_OPEN,
            b::STATIC_IP,
            b::WAITING_ON,
            b::SIGN_IN_WITH,
            b::EXCHANGES,
            b::SDK,
            b::IN_BROWSER,
            b::SDK_NOT_NEEDED,
            b::SDK_UNKNOWN,
            b::LIMITS_HEADING,
            b::ORDERS,
            b::DATA,
            b::QUOTES,
            b::NO_LIMIT,
            b::NOT_SET,
            b::LATER_HEADING,
            b::LATER_PRIMARY,
            b::LATER_LIMITS,
        ];
        for label in labels {
            assert!(!label.is_empty());
            assert!(!label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        for word in sentences.iter().chain(labels.iter()) {
            for american in [
                "color",
                "center",
                "behavior",
                "canceled",
                "gray",
                "authorize",
            ] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        // Signing in never reads as turning on live orders, and no account
        // is made up before it.
        assert!(b::LIVE_NOTE.contains("does not turn on live orders"));
        assert!(b::NEEDS_ENGINE_DETAIL.contains("None is shown until then"));
        assert_eq!(b::of(2, 5), "2 of 5");
        assert_eq!(b::accounts(1), "1 account");
        assert_eq!(b::accounts(12_345), "12,345 accounts");
        assert_eq!(b::per_second("2.5"), "2.5 a second");
        assert_eq!(
            b::sdk_mismatch("pkg 1.0", None),
            "pkg 1.0 wanted, another version installed"
        );
    }

    #[test]
    fn data_words_are_plain_and_promise_no_writes() {
        use super::data as d;
        let sentences = [
            d::NEEDS_ENGINE_DETAIL,
            d::NOT_RUNNING_DETAIL,
            d::SESSION_ENDED_DETAIL,
            d::UNREADABLE,
            d::NOT_ALLOWED,
            d::NOT_OPEN,
            d::READ_ONLY_NOTE,
            d::STORAGE_DETAIL,
            d::TICKS_DETAIL,
            d::TICKS_OFF_DETAIL,
            d::RECORDER_DETAIL,
            d::RECORDER_DISK_LOW,
            d::RECORDER_FULL,
            d::RECORDER_NOT_WRITTEN,
            d::RECORDER_NOT_PACKED,
            d::RECORDER_SETTINGS,
            d::RECORDER_LIMIT_DETAIL,
            d::RECORDER_NOT_CHANGED,
            d::FAULT_FEED,
            d::FAULT_WRITE,
            d::FAULT_TIME,
            d::FAULT_SETUP,
            d::FAULT_OTHER,
            d::FAULT_LOG,
            d::STORE_DETAIL,
            d::STORE_EMPTY,
            d::DATASETS_DETAIL,
            d::NO_HISTORIES,
            d::NATIVE_DETAIL,
            d::LATER_DETAIL,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains("  "), "{sentence}");
        }
        let labels = [
            d::NEEDS_ENGINE,
            d::OPEN_SYSTEM,
            d::NOT_RUNNING,
            d::SESSION_ENDED,
            d::READING,
            d::REFRESH,
            d::BARS_KEPT,
            d::TICKS_KEPT,
            d::HISTORIES,
            d::STORAGE_HEADING,
            d::TICKS_HEADING,
            d::TICKS_UNAVAILABLE,
            d::TICKS_DEGRADED,
            d::TICKS_RECORDING,
            d::TICKS_RECONNECTING,
            d::TICKS_CONNECTING,
            d::TICKS_FAULT,
            d::TICKS_STOPPED,
            d::TICKS_WRITTEN,
            d::TICKS_RECEIVED,
            d::TICKS_WAITING,
            d::TICKS_DROPPED,
            d::TICKS_REFUSED,
            d::CAPTURED,
            d::NO_SYMBOLS,
            d::STORE_HEADING,
            d::BAR_LENGTH,
            d::ROWS,
            d::SYMBOLS,
            d::SPAN,
            d::ONE_MINUTE,
            d::FIVE_MINUTES,
            d::FIFTEEN_MINUTES,
            d::ONE_HOUR,
            d::DAILY,
            d::NO_DATE,
            d::DATASETS_HEADING,
            d::COMPLETE,
            d::PARTIAL,
            d::UNAVAILABLE,
            d::UNKNOWN,
            d::NATIVE_QUOTES,
            d::NATIVE_HISTORY,
            d::NATIVE_TICKS,
            d::NATIVE_OTHER,
            d::OTHER_DATASET,
            d::LATER_HEADING,
            d::LATER_FOLDERS,
            d::LATER_DOWNLOADS,
        ];
        for label in labels {
            assert!(!label.is_empty());
            assert!(!label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        for word in sentences.iter().chain(labels.iter()) {
            for american in [
                "color", "center", "behavior", "canceled", "gray", "catalog ",
            ] {
                assert!(!word.to_lowercase().contains(american), "{word}");
            }
        }
        // The part changes the recorder alone, and makes up no data.
        assert!(d::READ_ONLY_NOTE.contains("nothing here sends an order"));
        assert!(d::NEEDS_ENGINE_DETAIL.contains("Nothing is shown until then"));
        assert_eq!(d::count(147_900), "1,47,900");
        assert_eq!(d::gigabytes(0), "0 GB");
        assert_eq!(d::gigabytes(9_000_000), "Under 0.1 GB");
        assert_eq!(d::room(1_240_000_000, 20_000_000_000), "1.2 GB of 20 GB");
        assert_eq!(d::days_kept(1, "29 Dec 2026"), "1 day, 29 Dec 2026");
        assert_eq!(d::bars_of(3, 4), "3 of 4 bars");
        assert_eq!(d::missing(1), "1 bar missing");
        assert_eq!(d::missing(2), "2 bars missing");
        assert_eq!(d::bar_length(60), "1-minute bars");
        assert_eq!(d::bar_length(3_600), "1-hour bars");
        assert_eq!(d::bar_length(86_400), "Daily bars");
        assert_eq!(d::bar_length(30), "30-second bars");
        assert_eq!(d::span("16 Dec 2026", "16 Dec 2026"), "16 Dec 2026");
    }

    #[test]
    fn studio_words_are_plain_and_promise_no_orders() {
        use super::studio as s;
        let sentences = [
            s::ABOUT,
            s::SAFETY_NOTE,
            s::ANOTHER_MACHINE,
            s::KEY_BOX_DETAIL,
            s::VERSION_DETAIL,
            s::NOT_CONNECTED_DETAIL,
            s::KEY_MISSING,
            s::KEY_NOT_A_KEY,
            s::KEY_REFUSED_DETAIL,
            s::UNREACHABLE_NO_ANSWER,
            s::UNREACHABLE_NOT_STUDIO,
            s::UNREACHABLE_SECURE,
            s::UNREACHABLE_FAILED,
            s::KEY_DETAIL,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains("  "), "{sentence}");
        }
        let labels = [
            s::TITLE,
            s::CONNECTION_TAB,
            s::ADDRESS_BOX,
            s::KEY_BOX,
            s::KEY_HINT,
            s::CONNECT,
            s::DISCONNECT,
            s::OPEN,
            s::STATUS,
            s::ADDRESS,
            s::KEY,
            s::VERSION,
            s::NOT_CONNECTED,
            s::CONNECTING,
            s::CONNECTED,
            s::KEY_REFUSED,
            s::UNREACHABLE,
            s::ENCRYPTED,
            s::NOT_ENCRYPTED,
            s::KEY_HELD,
            s::KEY_NONE,
        ];
        for label in labels {
            assert!(!label.is_empty() && !label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        // The reasons an address is refused follow "Address refused: ".
        let reasons = [
            s::ADDRESS_EMPTY,
            s::ADDRESS_NOT_AN_ADDRESS,
            s::ADDRESS_SCHEME,
            s::ADDRESS_USER_INFO,
            s::ADDRESS_PATH,
            s::ADDRESS_QUERY,
            s::ADDRESS_FRAGMENT,
            s::ADDRESS_HOST,
            s::ADDRESS_PORT,
            s::ADDRESS_UNUSABLE,
            s::ADDRESS_HTTP_NAME,
            s::ADDRESS_HTTP_PUBLIC,
        ];
        for reason in reasons {
            assert!(!reason.ends_with('.'), "{reason}");
            assert!(reason.starts_with(|c: char| c.is_lowercase()), "{reason}");
            assert!(!reason.contains("  "), "{reason}");
        }
        for word in sentences.iter().chain(labels.iter()).chain(reasons.iter()) {
            let lower = word.to_lowercase();
            for american in [
                "color", "center", "behavior", "canceled", "gray", "realized",
            ] {
                assert!(!lower.contains(american), "{word}");
            }
            assert!(!lower.contains("password"), "{word}");
            // The desk no longer installs, starts or signs in to Studio.
            for gone in [
                "install studio",
                "start studio",
                "sign in to studio",
                "mint",
            ] {
                assert!(!lower.contains(gone), "{word}");
            }
        }
        assert!(s::SAFETY_NOTE.contains("Nothing here places an order"));
        assert!(s::KEY_DETAIL.contains("vault"));
        assert_eq!(
            s::version("2026.12.14", "01bb3ee850"),
            "2026.12.14 (01bb3ee)"
        );
        assert_eq!(
            s::address_refused(s::ADDRESS_PATH),
            "Address refused: leave out any path after the port"
        );
    }

    #[test]
    fn assistant_words_are_plain_and_promise_no_orders() {
        use super::assistant as a;
        let sentences = [
            a::ABOUT,
            a::NO_ORDERS,
            a::NO_MODELS,
            a::MODELS_DETAIL,
            a::STOPPED,
            a::NOT_CONNECTED,
            a::NO_MODEL,
            a::KEY_REFUSED,
            a::FORBIDDEN,
            a::NO_ANSWER,
            a::TIMED_OUT,
            a::BROKE_OFF,
            a::TOO_LARGE,
            a::UNREADABLE,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains("  "), "{sentence}");
        }
        let labels = [
            a::TAB,
            a::MODELS,
            a::REFRESH,
            a::LOAD,
            a::UNLOAD,
            a::CHOOSE,
            a::CHOSEN,
            a::LOADED,
            a::NOT_LOADED,
            a::LOADING,
            a::UNLOADING,
            a::YOU,
            a::ASSISTANT,
            a::HINT,
            a::SEND,
            a::STOP,
            a::NEW_CHAT,
            a::EMPTY,
            a::WRITING,
            a::LISTING,
            a::CONNECTING,
        ];
        for label in labels {
            assert!(!label.is_empty() && !label.ends_with('.'), "{label}");
            assert_eq!(label.trim(), label);
        }
        for word in sentences.iter().chain(labels.iter()) {
            let lower = word.to_lowercase();
            for american in [
                "color", "center", "behavior", "canceled", "gray", "realized",
            ] {
                assert!(!lower.contains(american), "{word}");
            }
        }
        assert!(a::NO_ORDERS.contains("never places, changes or cancels an order"));
        assert_eq!(
            a::studio_said("No model loaded"),
            "Unsloth Studio said: No model loaded."
        );
        assert_eq!(
            a::studio_said(" Crashed. "),
            "Unsloth Studio said: Crashed."
        );
        assert_eq!(a::studio_said(""), "Unsloth Studio could not answer.");
        assert_eq!(
            a::studio_said(&"x".repeat(400)).len(),
            "Unsloth Studio said: .".len() + 300
        );
        assert_eq!(a::ready("m"), "Ready: m");
        assert!(a::loading("m").ends_with('.'));
        assert_eq!(a::unloading("m"), "Unloading m");
    }

    #[test]
    fn live_price_words_are_plain() {
        use super::prices as p;
        let sentences = [
            p::STARTED_DETAIL,
            p::SIGN_IN_AGAIN,
            p::NO_PRICES_BROKER,
            p::NO_BROKER,
            p::ENGINE_REFUSED,
            p::RECONNECTING,
            p::MARKET_CLOSED,
            desk::NO_MARKET_DATA_DETAIL,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains('!'), "{sentence}");
            assert!(!sentence.contains(" - "), "{sentence}");
            assert!(
                !sentence.contains('\u{2014}') && !sentence.contains('\u{2013}'),
                "{sentence}"
            );
            assert!(!sentence.contains("  "), "{sentence}");
        }
        for label in [
            p::STARTED,
            p::STOPPED,
            p::NO_LIVE_PRICE,
            top_bar::FEED_CLOSED,
        ] {
            assert!(!label.ends_with('.'), "{label}");
            assert!(
                label.chars().next().is_some_and(char::is_uppercase),
                "{label}"
            );
        }
        // They name no broker: the prices come from whichever is signed in.
        for sentence in sentences {
            assert!(!sentence.contains("Upstox"), "{sentence}");
        }
    }

    #[test]
    fn ticket_words_are_plain_and_keep_live_locked() {
        use super::ticket as t;
        let sentences = [
            t::MODE_NOTE,
            t::LIVE_LOCKED_REASON,
            t::NO_LIVE_COMMODITY,
            t::CONTRACT_NOT_NAMED,
            t::PRICE_NO_CONTRACT,
            t::PRICE_NONE,
            t::PRICE_STALE,
            t::MARKET_AT_LIVE,
            t::LIMIT_AT_LIVE,
            t::LIMIT_PAST_BEST,
            t::LIMIT_YOURS,
            t::LIVE_LIMIT,
            t::BAND_UNKNOWN,
            t::OUTSIDE_BAND,
            t::PRICE_NOT_READ,
            t::PRICE_NOT_POSITIVE,
            t::LOTS_NOT_READ,
            t::LOTS_HELD_HIGH,
            t::LOTS_HELD_LOW,
            t::READY,
            t::NOT_READY_NO_MODE,
        ];
        for sentence in sentences {
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.contains('!'), "{sentence}");
            assert!(
                !sentence.contains('\u{2014}') && !sentence.contains('\u{2013}'),
                "{sentence}"
            );
            assert!(!sentence.contains("  "), "{sentence}");
        }
        let labels = [
            t::MODE,
            t::LIVE_LOCKED,
            t::INSTRUMENT,
            t::SIDE,
            t::PRODUCT,
            t::ORDER_TYPE,
            t::LIVE_PRICE,
            t::ESTIMATED_VALUE,
            t::PRICE_BAND,
            t::ORDER_GATE,
            t::FEWER_LOTS,
            t::MORE_LOTS,
            t::LAST_ORDER,
            desk::WIDGET_ORDER_TICKET,
        ];
        for label in labels {
            assert!(!label.ends_with('.'), "{label}");
            assert!(
                label.chars().next().is_some_and(char::is_uppercase),
                "{label}"
            );
        }
        assert!(
            labels
                .iter()
                .enumerate()
                .all(|(i, a)| !labels[i + 1..].contains(a))
        );
        // The owner's reason, word for word, and no way to unlock.
        assert!(
            t::LIVE_LOCKED_REASON
                .starts_with("Live unlocks after the Rust order path passes its checks.")
        );
        assert!(t::LIVE_LOCKED_REASON.contains("Nothing on the desk unlocks it"));
        // The Live layout offers a limit only.
        assert!(t::LIVE_LIMIT.contains("LIMIT"));
        assert!(!t::LIVE_LIMIT.contains("MARKET"));
        assert_eq!(
            t::contract("NIFTY29DEC26FUT", "65"),
            "NIFTY29DEC26FUT · lot of 65"
        );
        assert_eq!(t::units(&t::lots("1", true), "65"), "1 lot · 65 units");
        assert_eq!(t::units(&t::lots("2", false), "130"), "2 lots · 130 units");
        assert_eq!(
            t::snapped("₹181.10", "₹0.05"),
            "Goes as ₹181.10. Prices here move in steps of ₹0.05."
        );
        assert_eq!(t::shares("1", true), "1 share");
        assert_eq!(t::shares("40", false), "40 shares");
        assert_eq!(t::send("BUY", true), "BUY in Practice");
        assert_eq!(t::send("SELL", false), "SELL");
        assert_eq!(t::band("₹1.00", "₹2.00"), "₹1.00 to ₹2.00");
        assert_eq!(
            t::last_order("BUY", "2 lots", "NIFTY FUT", "10:20:30 IST"),
            "BUY 2 lots NIFTY FUT at 10:20:30 IST"
        );
    }
}
