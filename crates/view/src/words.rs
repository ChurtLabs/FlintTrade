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

use crate::theme::{InterfaceFace, LinkColour, NumbersFace, TextSize, ThemeId};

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

    /// The Settings window's title, and its item in the View menu and the tray.
    pub const SETTINGS: &str = "Settings";
    /// The Settings button's tooltip in the top bar.
    pub const SETTINGS_DETAIL: &str = "Theme, text size, typefaces, link colour, \
        shortcuts and hotkeys, sounds, logs and the idle lock.";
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
    /// Under the shortcut list.
    pub const SHORTCUTS_DETAIL: &str = "Shortcuts cannot be changed yet.";
    /// Shortcut: opens Settings.
    pub const SHORTCUT_SETTINGS: &str = "Open Settings";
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
    /// Quits the desk, in the tray, the View menu and the quit question.
    pub const QUIT: &str = "Quit";
    /// The tray icon's tooltip.
    pub const TRAY_TOOLTIP: &str = "FlintTrade desk";
    /// The quit question.
    pub const QUIT_QUESTION: &str = "Quit the desk?";
    /// Under the quit question, in Demo with nothing open.
    pub const QUIT_DEMO_NOTE: &str = "The made-up market stops. Your layout and settings are kept.";
    /// Under the quit question, in Demo with a position open.
    pub const QUIT_DEMO_POSITION: &str = "A Demo position is open. Demo positions are kept in memory only, \
        so it will be lost when the desk quits.";
    /// Closes the quit question and keeps the desk running.
    pub const KEEP_RUNNING: &str = "Keep running";
    /// The top bar's notice when the window is drawn without a graphics card.
    pub const NO_GPU_NOTICE: &str = "Running without a graphics card: the chart may be slow";
    /// The notice's tooltip.
    pub const NO_GPU_DETAIL: &str = "The desk is drawn by the processor (software rendering). \
        Check the graphics driver, or start the desk with --gpu-info to see what was found.";

    // Layouts and the widgets panel.
    /// The layout bar's heading and the template menu's button.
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
    /// The button that opens the widgets panel.
    pub const WIDGETS: &str = "Widgets";
    /// The widgets panel's tooltip.
    pub const WIDGETS_DETAIL: &str = "Add a widget to the layout being shown.";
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
    /// The positions widget.
    pub const WIDGET_POSITIONS: &str = "Positions";
    /// The orders widget.
    pub const WIDGET_ORDERS: &str = "Orders";
    /// The watchlists widget.
    pub const WIDGET_WATCHLISTS: &str = "Watchlists";
    /// The news widget.
    pub const WIDGET_NEWS: &str = "News";
    /// The heatmap widget.
    pub const WIDGET_HEATMAP: &str = "Heatmap";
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
    /// The made-up underlying's name in a symbol.
    pub const DEMO_UNDERLYING: &str = "NIFTY";
    /// Ends every made-up symbol.
    pub const MADE_UP: &str = "(made-up)";
    /// The future, as the chart's instrument menu names it.
    pub const FUTURE: &str = "FUT";

    // The scalper.
    /// The scalper's spot chart: the made-up future stands in for spot.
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
    /// Closes every open Demo position.
    pub const EXIT_ALL: &str = "Exit all";
    /// One lot fewer.
    pub const LOT_LESS: &str = "One lot fewer";
    /// One lot more.
    pub const LOT_MORE: &str = "One lot more";
    /// The order's value: premium times quantity.
    pub const VALUE: &str = "Value";
    /// The scalper's total, across every Demo position.
    pub const DEMO_PNL: &str = "Demo P&L";
    /// Under the order cards while the hotkeys are off.
    pub const HOTKEYS_OFF: &str = "Hotkeys are off. Turn them on in Settings, Shortcuts.";
    /// Under the order cards while the hotkeys are on.
    pub const HOTKEYS_ON: &str =
        "Hotkeys are on while this widget has focus: Shift with an arrow key.";

    // Orders: the Demo order gate's refusals and the toasts.
    /// Refused: only Demo orders are filled here.
    pub const REFUSED_NOT_DEMO: &str = "Only Demo orders are filled on this desk. \
        Practice and Live stay locked.";
    /// Refused: the lots are outside 1 to 500.
    pub const REFUSED_LOTS: &str = "Lots must be from 1 to 500.";
    /// Refused: nothing to close.
    pub const REFUSED_NOTHING_OPEN: &str = "There is no open Demo position to close.";
    /// Refused: the made-up market has no price for the instrument.
    pub const REFUSED_NO_PRICE: &str = "The made-up market has no price for this instrument.";
    /// A toast's heading for an order that filled.
    pub const ORDER_FILLED: &str = "Demo order filled";
    /// A toast's heading for an order that was refused.
    pub const ORDER_NOT_PLACED: &str = "Demo order not placed";
    /// Every open Demo position was closed.
    pub const EXITED_ALL: &str = "Every open Demo position was closed.";

    // Shortcuts: the scalper's hotkeys.
    /// The hotkeys setting's label.
    pub const SCALPER_HOTKEYS: &str = "Scalper hotkeys";
    /// Under the hotkeys setting.
    pub const SCALPER_HOTKEYS_DETAIL: &str = "Shift with an arrow key places a Demo order \
        from the Scalper widget that has focus. Off until you turn them on. \
        Holding a key down places one order, not one for every repeat.";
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
        a tab change, the desk opening, an order filled, an order refused and a timer. \
        Toasts still show when sounds are off.";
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
    /// No program to play sounds was found.
    pub const SOUNDS_UNAVAILABLE: &str = "The desk found no way to play sounds on this computer, \
        so it stays quiet. Toasts still show.";
}

/// The idle lock's length: `1 minute`, `15 minutes`.
#[must_use]
pub fn minutes(count: u16) -> String {
    let unit = if count == 1 { "minute" } else { "minutes" };
    format!("{} {unit}", crate::en_in::quantity(i64::from(count)))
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
            desk::SHORTCUTS_DETAIL,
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
            desk::QUIT_DEMO_NOTE,
            desk::QUIT_DEMO_POSITION,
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
    fn settings_tray_and_quit_words_read_as_one_set() {
        for sentence in [
            desk::SETTINGS_DETAIL,
            desk::LINK_COLOUR_DETAIL,
            desk::APPEARANCE_DETAIL,
            desk::TYPEFACE_DETAIL,
            desk::SHORTCUTS_DETAIL,
            desk::LOG_DETAIL,
            desk::LOG_UNAVAILABLE,
            desk::PATH_COPIED,
            desk::IDLE_LOCK_DETAIL,
            desk::IDLE_LOCK_NO_PIN,
            desk::QUIT_DEMO_NOTE,
            desk::QUIT_DEMO_POSITION,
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
        // The quit question says what Demo loses, and never reads as Live.
        assert!(desk::QUIT_DEMO_POSITION.contains("Demo"));
        assert!(desk::QUIT_DEMO_POSITION.contains("lost"));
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
            desk::WIDGETS,
            desk::GROUP_TRADING,
            desk::GROUP_TRACKING,
            desk::GROUP_UTILITIES,
            desk::COMING_IN_PHASE_7,
            desk::WIDGET_OPEN_INTEREST,
            desk::WIDGET_STRADDLE,
            desk::WIDGET_DEPTH,
            desk::WIDGET_POSITIONS,
            desk::WIDGET_ORDERS,
            desk::WIDGET_WATCHLISTS,
            desk::WIDGET_NEWS,
            desk::WIDGET_HEATMAP,
            desk::WIDGET_ASSISTANT,
            desk::WIDGET_POMODORO,
            desk::WIDGET_CALCULATOR,
            desk::WIDGET_VIDEO,
            desk::WIDGET_ADDED,
            desk::LINK_WIDGET,
            desk::INSTRUMENT,
            desk::DEMO_UNDERLYING,
            desk::MADE_UP,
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
            desk::DEMO_PNL,
            desk::ORDER_FILLED,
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
            desk::WIDGETS_DETAIL,
            desk::COMING_DETAIL,
            desk::HOTKEYS_OFF,
            desk::HOTKEYS_ON,
            desk::REFUSED_NOT_DEMO,
            desk::REFUSED_LOTS,
            desk::REFUSED_NOTHING_OPEN,
            desk::REFUSED_NO_PRICE,
            desk::EXITED_ALL,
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
        // The five templates and the three groups have distinct names.
        for names in [
            &[
                desk::TEMPLATE_SCALPER,
                desk::TEMPLATE_VOLATILITY,
                desk::TEMPLATE_CLASSIC,
                desk::TEMPLATE_WATCHLIST,
                desk::TEMPLATE_MARKET,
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
        assert!(desk::REFUSED_LOTS.contains("1 to 500"));
        assert!(desk::REFUSED_NOT_DEMO.contains("stay locked"));
        assert!(desk::COMING_IN_PHASE_7.contains("Phase 7"));
        // The symbol parts read as a made-up instrument.
        assert!(desk::DEMO_INSTRUMENT.starts_with(desk::DEMO_UNDERLYING));
        assert!(desk::DEMO_INSTRUMENT.ends_with(desk::MADE_UP));
        assert!(desk::DEMO_INSTRUMENT.contains(desk::FUTURE));
        for word in [desk::ON, desk::OFF, desk::EXIT_ALL, desk::SPOT] {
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
}
