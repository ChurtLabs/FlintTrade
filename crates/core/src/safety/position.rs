//! L2: the position limits.
//!
//! Two limits, on the account as a whole: the number of open positions,
//! with those that resting Live orders would open (default 5), and the margin in use as a percentage of the balance (default
//! 60 %). There is no per-symbol limit. An order that can only move one
//! exact position (same symbol, exchange and product) toward zero passes
//! either limit: it reduces risk. The same test decides whether L1 treats
//! the order as an exit when the market hours are read.

use std::cmp::Ordering;

use rust_decimal::Decimal;

use super::{LayerResult, OrderFields, PositionFields, Refusal, ratio};
use crate::brokers::reads::pyvalue::{parse_float, py_strip};

/// The engine's open-position limit.
pub const DEFAULT_MAX_POSITIONS: i64 = 5;
/// The engine's margin limit, in percent of the balance.
pub const DEFAULT_MAX_MARGIN_PCT: f64 = 60.0;

/// L2's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Open positions allowed at once.
    pub max_positions: i64,
    /// Margin in use allowed, in percent of the balance.
    pub max_margin_pct: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_positions: DEFAULT_MAX_POSITIONS,
            max_margin_pct: DEFAULT_MAX_MARGIN_PCT,
        }
    }
}

/// A broker quantity as the engine reads it leniently: the float its text
/// reads as, truncated toward zero; 0 when it does not read, or is infinite
/// or NaN. Saturates past `i128`.
#[must_use]
pub fn lenient_quantity(text: &str) -> i128 {
    match parse_float(text) {
        // `as` truncates toward zero and saturates, as the Python's
        // `int(float(...))` truncates (an int that large has no limit there).
        #[allow(clippy::cast_possible_truncation)]
        Some(value) if value.is_finite() => value as i128,
        _ => 0,
    }
}

/// A code compared the engine's way: stripped and upper-cased.
fn normalised(text: &str) -> String {
    py_strip(text).to_uppercase()
}

/// Whether `order` can only move one exact position toward zero: a SELL no
/// larger than a long net quantity, or a BUY no larger than a short one,
/// over the positions with the same symbol, exchange and product.
#[must_use]
pub fn is_strict_reduction(
    order: Option<&OrderFields<'_>>,
    positions: &[PositionFields<'_>],
) -> bool {
    let Some(order) = order else {
        return false;
    };
    let quantity = lenient_quantity(order.quantity);
    if quantity <= 0 {
        return false;
    }
    let key = (
        normalised(order.symbol),
        normalised(order.exchange),
        normalised(order.product),
    );
    if key.0.is_empty() || key.1.is_empty() || key.2.is_empty() {
        return false;
    }
    let net = positions
        .iter()
        .filter(|position| {
            normalised(position.symbol) == key.0
                && normalised(position.exchange) == key.1
                && normalised(position.product) == key.2
        })
        .fold(0_i128, |net, position| {
            net.saturating_add(lenient_quantity(position.quantity))
        });
    let action = normalised(order.action);
    match net.cmp(&0) {
        Ordering::Greater => action == "SELL" && quantity <= net,
        Ordering::Less => action == "BUY" && quantity <= net.saturating_abs(),
        Ordering::Equal => false,
    }
}

/// L2's verdict. Positions with a zero (or unreadable) quantity are not
/// open. `waiting` is how many more the account's resting orders would open;
/// each counts as one. The margin is checked only for a positive balance.
#[must_use]
pub fn check(
    limits: &Limits,
    positions: &[PositionFields<'_>],
    waiting: usize,
    used_margin: Decimal,
    total_balance: Decimal,
    order: Option<&OrderFields<'_>>,
) -> LayerResult {
    let open: Vec<PositionFields<'_>> = positions
        .iter()
        .filter(|position| lenient_quantity(position.quantity) != 0)
        .copied()
        .collect();
    let reduction = is_strict_reduction(order, &open);
    let pass = LayerResult::pass(super::Layer::Position);
    let count = i64::try_from(open.len().saturating_add(waiting)).unwrap_or(i64::MAX);
    if count >= limits.max_positions {
        return if reduction {
            pass
        } else {
            LayerResult::fail(Refusal::PositionsAtLimit {
                open: open.len(),
                waiting,
                limit: limits.max_positions,
            })
        };
    }
    if total_balance > Decimal::ZERO
        && matches!(
            ratio::compare_pct(used_margin, total_balance, limits.max_margin_pct),
            Some(Ordering::Greater | Ordering::Equal)
        )
    {
        return if reduction {
            pass
        } else {
            LayerResult::fail(Refusal::MarginAtLimit {
                margin_pct: ratio::pct(used_margin, total_balance),
                limit_pct: limits.max_margin_pct,
            })
        };
    }
    pass
}
