//! What the exchange limits today: the price range of an instrument, and the
//! surveillance measures on a share.
//!
//! A price outside the range and a share under a measure are warned about,
//! never refused: the exchange can widen a range during the day, and it has
//! the last word. An order that only reduces a position is not warned.
//! Only an intraday entry in a share that settles by delivery is refused.

use flinttrade_core::Decimal;
use flinttrade_core::orders::nse_daily::Measures;

use crate::live::OrderBody;
use crate::words;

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
