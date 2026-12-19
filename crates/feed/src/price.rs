//! Prices off the wire, as exact decimals on the tick grid.
//!
//! Upstox sends every price as a 64-bit float. Each one is read once
//! through its shortest text (the digits a float prints as, so `101.05` is
//! exactly 101.05) with [`flinttrade_core::journal::money::exact`], then
//! moved to the nearest whole tick with
//! [`flinttrade_core::orders::tick::round_to_tick`]. No float is kept past
//! that point.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::journal::money;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};

use crate::FeedError;
use crate::model::InstrumentId;

/// NSE F&O's tick, ₹0.05: the default for every tradable instrument.
pub const NSE_FNO_TICK: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// The grid an index's value is kept on: 0.01. An index is not traded, so
/// its value is not moved to a trading tick; Upstox sends it to two places.
pub const INDEX_TICK: Decimal = Decimal::from_parts(1, 0, 0, false, 2);

/// The tick each instrument's prices are rounded to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticks {
    default: Decimal,
    by_instrument: BTreeMap<InstrumentId, Decimal>,
}

impl Default for Ticks {
    fn default() -> Self {
        Self::nse_fno()
    }
}

impl Ticks {
    /// ₹0.05 for every tradable instrument, 0.01 for an index.
    #[must_use]
    pub fn nse_fno() -> Self {
        Self {
            default: NSE_FNO_TICK,
            by_instrument: BTreeMap::new(),
        }
    }

    /// `tick` for every tradable instrument without its own.
    ///
    /// # Errors
    ///
    /// [`FeedError::BadTick`] when `tick` is zero or negative.
    pub fn with_default(tick: Decimal) -> Result<Self, FeedError> {
        Ok(Self {
            default: checked(tick)?,
            by_instrument: BTreeMap::new(),
        })
    }

    /// Gives one instrument its own tick, as the instrument master lists it.
    ///
    /// # Errors
    ///
    /// [`FeedError::BadTick`] when `tick` is zero or negative.
    pub fn set(&mut self, instrument: &InstrumentId, tick: Decimal) -> Result<(), FeedError> {
        self.by_instrument
            .insert(instrument.clone(), checked(tick)?);
        Ok(())
    }

    /// The tick for `instrument`: its own, else [`INDEX_TICK`] for an
    /// index, else the default.
    #[must_use]
    pub fn for_instrument(&self, instrument: &InstrumentId) -> Decimal {
        if let Some(tick) = self.by_instrument.get(instrument) {
            return *tick;
        }
        if matches!(
            instrument.exchange(),
            Exchange::NseIndex | Exchange::BseIndex
        ) {
            INDEX_TICK
        } else {
            self.default
        }
    }
}

fn checked(tick: Decimal) -> Result<Decimal, FeedError> {
    if tick > Decimal::ZERO {
        Ok(tick)
    } else {
        Err(FeedError::BadTick)
    }
}

/// `value` as an exact decimal on the grid of `tick`, nearest tick, a price
/// exactly halfway going away from zero.
///
/// `None` when `value` is not finite, has no exact decimal form, or is too
/// large for the grid, or when `tick` is not more than zero.
#[must_use]
pub fn on_tick(value: f64, tick: Decimal) -> Option<Decimal> {
    let exact = money::exact(value)?;
    round_to_tick(exact, tick, TickRounding::Nearest).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn reads_the_shortest_text_then_rounds_to_the_tick() {
        assert_eq!(on_tick(101.05, NSE_FNO_TICK), Some(d("101.05")));
        assert_eq!(on_tick(101.07, NSE_FNO_TICK), Some(d("101.05")));
        assert_eq!(on_tick(101.075, NSE_FNO_TICK), Some(d("101.10")));
        assert_eq!(on_tick(0.1 + 0.2, NSE_FNO_TICK), Some(d("0.30")));
        assert_eq!(
            on_tick(40.0, NSE_FNO_TICK).map(|p| p.to_string()),
            Some("40.00".to_owned())
        );
        assert_eq!(on_tick(24_123.47, INDEX_TICK), Some(d("24123.47")));
    }

    #[test]
    fn refuses_what_is_not_a_price() {
        assert_eq!(on_tick(f64::NAN, NSE_FNO_TICK), None);
        assert_eq!(on_tick(f64::INFINITY, NSE_FNO_TICK), None);
        assert_eq!(on_tick(1e300, NSE_FNO_TICK), None);
        assert_eq!(on_tick(1.0, Decimal::ZERO), None);
    }

    #[test]
    fn picks_the_tick_for_each_instrument() {
        let id = |text: &str| -> InstrumentId { text.parse().expect("instrument") };
        let mut ticks = Ticks::nse_fno();
        ticks.set(&id("NSE:INE002A01018"), d("0.10")).expect("tick");
        assert_eq!(ticks.for_instrument(&id("NSE:INE002A01018")), d("0.10"));
        assert_eq!(ticks.for_instrument(&id("NFO:35000")), NSE_FNO_TICK);
        assert_eq!(ticks.for_instrument(&id("NSE_INDEX:Nifty 50")), INDEX_TICK);
        assert_eq!(
            ticks.set(&id("NFO:1"), Decimal::ZERO),
            Err(FeedError::BadTick)
        );
        assert_eq!(Ticks::with_default(d("-0.05")), Err(FeedError::BadTick));
    }
}
