//! The margin the broker blocks for a contract sold first, or a future.
//!
//! Practice holds the broker's own figure for a short, not an estimate, so a
//! sale that opens one is refused while the figure cannot be read. A future
//! bought then blocks the Practice policy's margin instead: its whole value,
//! unless the account sets a leverage.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use rust_decimal::RoundingStrategy;

/// The units of one contract about to be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    /// FlintTrade's id for the contract's prices (`NFO:50110`).
    pub instrument: String,
    /// Buy or sell.
    pub side: Side,
    /// Units.
    pub units: u64,
    /// Product.
    pub product: Product,
    /// The limit; `None` at the market.
    pub price: Option<Decimal>,
}

/// The broker's margin calculator.
pub trait BrokerMargins: Send + Sync {
    /// The rupees the broker blocks for `opening` on its own; `None` when that
    /// cannot be read. It may take a while, so the routes let the state go
    /// meanwhile.
    fn required(&self, opening: &Opening) -> Option<Decimal>;
}

/// No broker bound: no margin is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMargins;

impl BrokerMargins for NoMargins {
    fn required(&self, _opening: &Opening) -> Option<Decimal> {
        None
    }
}

impl<T: BrokerMargins + ?Sized> BrokerMargins for std::sync::Arc<T> {
    fn required(&self, opening: &Opening) -> Option<Decimal> {
        (**self).required(opening)
    }
}

/// The margin for each unit of `opening`, rounded up; `None` when the broker's
/// figure cannot be read or is not positive.
#[must_use]
pub fn per_unit(margins: &dyn BrokerMargins, opening: &Opening) -> Option<Decimal> {
    let total = margins.required(opening)?;
    if opening.units == 0 || total <= Decimal::ZERO {
        return None;
    }
    total
        .checked_div(Decimal::from(opening.units))
        .map(|each| each.round_dp_with_strategy(4, RoundingStrategy::ToPositiveInfinity))
}
