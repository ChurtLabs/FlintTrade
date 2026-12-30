//! What the exchange limits today: the price range of an instrument, the
//! surveillance measures on a share, and a stock's futures and options near
//! the day they settle in shares.
//!
//! A price outside the range and a share under a measure are warned about,
//! never refused: the exchange can widen a range during the day, and it has
//! the last word. An order that only reduces a position is not warned.
//! Only an intraday entry in a share that settles by delivery is refused.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::orders::expiry::DeliveredContract;
use flinttrade_core::orders::nse_daily::Measures;
use time::Date;

use crate::live::OrderBody;
use crate::{Market, words};

/// How many trading days before its expiry a stock's contract is warned
/// about: from then the exchange asks for a growing share of the delivery
/// margin.
pub const DELIVERY_DAYS: u8 = 4;

/// Where today's limits come from.
pub trait DayLimits: Send + Sync {
    /// The lowest and highest price the exchange takes now for the
    /// instrument the broker names `key`; `None` when not known. It may take
    /// a while, so it is asked only after the order has gone.
    fn range(&self, key: &str) -> Option<(Decimal, Decimal)>;

    /// The measures the NSE share `symbol` is under today; `None` when no
    /// list says.
    fn measures(&self, symbol: &str) -> Option<Measures>;
}

/// No source bound: nothing is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDayLimits;

impl DayLimits for NoDayLimits {
    fn range(&self, _key: &str) -> Option<(Decimal, Decimal)> {
        None
    }

    fn measures(&self, _symbol: &str) -> Option<Measures> {
        None
    }
}

/// The warning for a limit price or a stop's trigger of `order` outside
/// `range`.
#[must_use]
pub fn range_warning(order: &OrderBody, range: (Decimal, Decimal)) -> Option<String> {
    let (low, high) = range;
    if low <= Decimal::ZERO || high < low {
        return None;
    }
    let (price, _) = order
        .prices()
        .find(|(price, _)| !(low..=high).contains(price))?;
    Some(format!(
        "\u{20b9}{} is outside today's price range for {} (\u{20b9}{} to \u{20b9}{}). \
         The exchange refuses orders outside it.",
        words::money(price),
        words::order_symbol_label(&order.symbol),
        words::money(low),
        words::money(high),
    ))
}

/// The warning for an order in a share under `measures`.
#[must_use]
pub fn surveillance_warning(order: &OrderBody, measures: &Measures) -> Option<String> {
    if !measures.under_surveillance() {
        return None;
    }
    let mut named: Vec<String> = [
        ("GSM", measures.gsm),
        ("long-term ASM", measures.long_term_asm),
        ("short-term ASM", measures.short_term_asm),
        ("ESM", measures.esm),
    ]
    .into_iter()
    .filter_map(|(name, stage)| Some(format!("{name} stage {}", stage?)))
    .collect();
    if measures.insolvency.is_some() {
        named.push("insolvency".to_owned());
    }
    Some(format!(
        "{} is under exchange surveillance: {}. It can need full margin and be hard to sell.",
        words::order_symbol_label(&order.symbol),
        named.join(", "),
    ))
}

/// The warning for an entry on `today` in a stock's future or option that
/// settles in shares within [`DELIVERY_DAYS`] trading days, when its product
/// is carried overnight. A day the calendar does not know counts as a trading
/// day unless it is a weekend, so the warning can only come late by a holiday.
#[must_use]
pub fn delivery_warning(order: &OrderBody, market: &dyn Market, today: Date) -> Option<String> {
    if order.product == Product::Mis {
        return None;
    }
    let contract = DeliveredContract::read(&order.symbol, &order.exchange)?;
    let trades = |on: Date| {
        market
            .trading_day(&order.exchange, on)
            .unwrap_or_else(|| on.weekday().number_from_monday() < 6)
    };
    let mut last = contract.expiry;
    while last > today && !trades(last) {
        last = last.previous_day()?;
    }
    if last < today {
        return None;
    }
    let mut day = today;
    let mut left = 0;
    while day < last {
        day = day.next_day()?;
        left += u8::from(trades(day));
        if left > DELIVERY_DAYS {
            return None;
        }
    }
    let shares = if contract.takes_shares(order.side == Side::Buy) {
        "pay for all its shares"
    } else {
        "hand over all its shares"
    };
    let settles = if contract.option_type.is_some() {
        format!("If it ends in the money, you must {shares}.")
    } else {
        format!("You must {shares}.")
    };
    Some(format!(
        "This {} contract expires on {} {} and settles in shares, not cash. {settles} \
         Until then brokers ask for more margin each day, and can refuse new orders or close it. \
         Close it before expiry if you don't want that.",
        contract.underlying,
        last.day(),
        last.month(),
    ))
}
