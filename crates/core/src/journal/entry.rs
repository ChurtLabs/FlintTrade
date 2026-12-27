//! A journal entry's checks and its P&L.

use rust_decimal::Decimal;

use super::money::{self, Amount};
use crate::codes::Side;

/// The side an entry's text names, as `str.upper()` reads it: `BUY` or
/// `SELL` in any case (`ſell` too, which upper-cases to `SELL`), nothing
/// else.
#[must_use]
pub fn side(text: &str) -> Option<Side> {
    match text.to_uppercase().as_str() {
        "BUY" => Some(Side::Buy),
        "SELL" => Some(Side::Sell),
        _ => None,
    }
}

/// Whether a quality score is in range (1 to 5).
#[must_use]
pub fn quality_ok(score: i128) -> bool {
    (1..=5).contains(&score)
}

/// Whether an edit to these fields clears a stored P&L, so it is worked
/// again from the prices: the exit or entry price, the quantity or the side.
#[must_use]
pub fn update_clears_pnl<'a>(keys: impl IntoIterator<Item = &'a str>) -> bool {
    keys.into_iter()
        .any(|key| matches!(key, "exit_price" | "entry_price" | "quantity" | "side"))
}

/// A closed entry's P&L and its P&L as a percentage of the entry value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntryPnl {
    /// `(exit - entry) * quantity` for a buy, `(entry - exit) * quantity` for a sell.
    pub pnl: f64,
    /// `pnl / (entry * quantity) * 100`; `None` when the entry value is zero.
    pub pnl_pct: Option<f64>,
}

/// The P&L of an entry closed at `exit`. `quantity` is the entry's whole
/// number of units.
#[must_use]
pub fn entry_pnl(side: Side, quantity: Amount, entry: f64, exit: f64) -> EntryPnl {
    let (entry_a, exit_a) = (Amount::of(entry), Amount::of(exit));
    let (high, low) = match side {
        Side::Buy => (exit_a, entry_a),
        Side::Sell => (entry_a, exit_a),
    };
    if let Some(pnl) = exact_pnl(high, low, quantity) {
        let pnl_pct = match entry_a.exact.zip(quantity.exact) {
            Some((e, q)) => match money::mul(e, q) {
                Some(value) if value.is_zero() => None,
                Some(value) => money::mul(pnl, Decimal::ONE_HUNDRED)
                    .and_then(|scaled| money::div_f64(scaled, value))
                    .or_else(|| float_pct(money::to_f64(pnl), entry, quantity.float)),
                None => float_pct(money::to_f64(pnl), entry, quantity.float),
            },
            None => float_pct(money::to_f64(pnl), entry, quantity.float),
        };
        return EntryPnl {
            pnl: money::to_f64(pnl),
            pnl_pct,
        };
    }
    let pnl = (high.float - low.float) * quantity.float;
    EntryPnl {
        pnl,
        pnl_pct: float_pct(pnl, entry, quantity.float),
    }
}

fn exact_pnl(high: Amount, low: Amount, quantity: Amount) -> Option<Decimal> {
    money::mul(money::sub(high.exact?, low.exact?)?, quantity.exact?)
}

fn float_pct(pnl: f64, entry: f64, quantity: f64) -> Option<f64> {
    let value = entry * quantity;
    #[allow(clippy::float_cmp)] // Python's `entry_value != 0`
    let nonzero = value != 0.0;
    nonzero.then_some((pnl / value) * 100.0)
}

/// The trade logger's P&L of a closed trade: a buy when `action` upper-cases
/// to `BUY`, else a sell.
#[must_use]
pub fn trade_pnl(action: &str, quantity: Amount, entry: f64, exit: f64) -> f64 {
    let side = if action.to_uppercase() == "BUY" {
        Side::Buy
    } else {
        Side::Sell
    };
    entry_pnl(side, quantity, entry, exit).pnl
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_read_as_upper_case() {
        assert_eq!(side("sElL"), Some(Side::Sell));
        assert_eq!(side("\u{17f}ell"), Some(Side::Sell));
        assert_eq!(side(" BUY"), None);
    }

    #[test]
    fn pnl_is_exact() {
        let pnl = entry_pnl(Side::Buy, Amount::of_int("1"), 0.1, 0.3);
        assert_eq!(pnl.pnl.to_bits(), 0.2_f64.to_bits());
        assert_eq!(pnl.pnl_pct.map(f64::to_bits), Some(200.0_f64.to_bits()));
        let zero = entry_pnl(Side::Buy, Amount::of_int("10"), 0.0, 5.0);
        assert_eq!(zero.pnl_pct, None);
    }
}
