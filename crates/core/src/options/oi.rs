//! Open interest with its unit.
//!
//! Feeds report open interest either in contracts (lots) or in units of the
//! underlying (shares, or an MCX contract's quantity), and some do not say
//! which. Today's GEX and max-pain code multiplies open interest by the lot
//! size, which double-counts when the feed already sent units. Here the unit
//! travels with the number, and an unknown unit converts to nothing rather
//! than to a guess.

use rust_decimal::Decimal;

use crate::codes::codes;

codes! {
    /// The unit an open-interest figure is in.
    OiUnit, "open interest unit" {
        /// Contracts, also called lots.
        Contracts => "CONTRACTS",
        /// Units of the underlying: shares, or the commodity quantity.
        Units => "UNITS",
        /// The feed did not say.
        Unknown => "UNKNOWN",
    }
}

/// An open-interest figure and its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OpenInterest {
    /// The figure as the feed sent it.
    pub value: u64,
    /// Its unit.
    pub unit: OiUnit,
}

impl OpenInterest {
    /// Open interest in contracts for a lot size of `lot_size` units.
    ///
    /// `None` when the unit is unknown or the lot size is zero. A unit figure
    /// that is not a whole number of lots (a lot size changed while the
    /// contract was open) gives the exact fraction.
    #[must_use]
    pub fn in_contracts(self, lot_size: u64) -> Option<Decimal> {
        if lot_size == 0 {
            return None;
        }
        match self.unit {
            OiUnit::Contracts => Some(Decimal::from(self.value)),
            OiUnit::Units => Decimal::from(self.value).checked_div(Decimal::from(lot_size)),
            OiUnit::Unknown => None,
        }
    }

    /// Open interest in units of the underlying for a lot size of `lot_size`.
    ///
    /// `None` when the unit is unknown, the lot size is zero, or the product
    /// overflows.
    #[must_use]
    pub fn in_units(self, lot_size: u64) -> Option<u64> {
        if lot_size == 0 {
            return None;
        }
        match self.unit {
            OiUnit::Contracts => self.value.checked_mul(lot_size),
            OiUnit::Units => Some(self.value),
            OiUnit::Unknown => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_only_when_the_unit_is_known() {
        let lots = OpenInterest {
            value: 1_200,
            unit: OiUnit::Contracts,
        };
        assert_eq!(lots.in_units(65), Some(78_000));
        assert_eq!(lots.in_contracts(65), Some(Decimal::from(1_200)));
        let units = OpenInterest {
            value: 78_000,
            unit: OiUnit::Units,
        };
        assert_eq!(units.in_contracts(65), Some(Decimal::from(1_200)));
        assert_eq!(units.in_units(65), Some(78_000));
        let unknown = OpenInterest {
            value: 78_000,
            unit: OiUnit::Unknown,
        };
        assert_eq!(unknown.in_contracts(65), None);
        assert_eq!(unknown.in_units(65), None);
        assert_eq!(lots.in_units(0), None);
    }

    #[test]
    fn odd_units_after_a_lot_size_change_stay_exact() {
        let units = OpenInterest {
            value: 100,
            unit: OiUnit::Units,
        };
        let lots = units.in_contracts(75).unwrap();
        assert_eq!(lots, Decimal::from(100) / Decimal::from(75));
        assert!(lots > Decimal::new(1_333, 3) && lots < Decimal::new(1_334, 3));
    }
}
