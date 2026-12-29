//! FlintTrade's own limit on an order's size, and the built-in lot-size table.
//!
//! [`LotLimits`] is the one size limit FlintTrade sets itself: whole lots per
//! order, for the user and for AI. The exchange's freeze still applies above
//! it, so no setting lets an order past the freeze.
//!
//! The broker's instrument master is the source of a contract's lot size.
//! This table, `crates/core/data/orders/lot_sizes.json`, holds the
//! multipliers used only when the master has no row for an underlying. It is
//! the static part of `flinttrade_screener.lot_sizes.FALLBACK_LOT_SIZES`.
//! NIFTY, BANKNIFTY and SENSEX are deliberately absent: their sizes come only
//! from the master, so a lookup here fails closed for them.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

use super::OrderError;

/// Who an order comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trader {
    /// The user, from a screen.
    User,
    /// AI, or any other automation.
    Ai,
}

impl Trader {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::User => "operator",
            Self::Ai => "automation",
        }
    }
}

/// The most lots one derivative order may carry; 0 is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LotLimits {
    /// The user's own orders; 0 is no limit but the exchange's freeze.
    pub user: u32,
    /// Orders from AI or other automation.
    pub ai: u32,
}

impl LotLimits {
    /// The limits FlintTrade starts with.
    pub const START: Self = Self { user: 5, ai: 1 };

    /// The limit for `trader`.
    #[must_use]
    pub const fn of(self, trader: Trader) -> u32 {
        match trader {
            Trader::User => self.user,
            Trader::Ai => self.ai,
        }
    }
}

impl Default for LotLimits {
    fn default() -> Self {
        Self::START
    }
}

const TABLE_NAME: &str = "lot_sizes.json";
const TABLE_JSON: &str = include_str!("../../data/orders/lot_sizes.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    version: u32,
    #[allow(dead_code)]
    notes: String,
    lots: BTreeMap<String, u64>,
}

fn invalid(detail: String) -> OrderError {
    OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    }
}

fn parse_table(json: &str) -> Result<BTreeMap<String, u64>, OrderError> {
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    if raw.version != 1 {
        return Err(invalid(format!("version {}", raw.version)));
    }
    if raw
        .lots
        .iter()
        .any(|(name, lot)| name.trim().is_empty() || *lot == 0)
    {
        return Err(invalid("a blank name or a zero lot size".to_owned()));
    }
    Ok(raw.lots)
}

static TABLE: OnceLock<Result<BTreeMap<String, u64>, OrderError>> = OnceLock::new();

/// Every row of the table: underlying to units per lot.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn table() -> Result<&'static BTreeMap<String, u64>, OrderError> {
    TABLE
        .get_or_init(|| parse_table(TABLE_JSON))
        .as_ref()
        .map_err(Clone::clone)
}

/// The built-in lot size of an underlying (upper-cased and trimmed), or
/// `None` when the table has no row for it.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn fallback_lot_size(underlying: &str) -> Result<Option<u64>, OrderError> {
    let key = underlying.to_uppercase();
    Ok(table()?.get(key.trim()).copied())
}

/// How many whole lots `quantity` is.
///
/// # Errors
///
/// [`OrderError::InvalidLotSize`] for a lot size of zero; `None` inside `Ok`
/// when the quantity is not a whole number of lots.
pub fn whole_lots(quantity: u64, lot_size: u64) -> Result<Option<u64>, OrderError> {
    if lot_size == 0 {
        return Err(OrderError::InvalidLotSize);
    }
    Ok(quantity
        .is_multiple_of(lot_size)
        .then_some(quantity / lot_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_sizes_come_only_from_the_master() {
        assert_eq!(fallback_lot_size("NIFTY"), Ok(None));
        assert_eq!(fallback_lot_size(" gold "), Ok(Some(100)));
        assert_eq!(whole_lots(130, 65), Ok(Some(2)));
        assert_eq!(whole_lots(100, 65), Ok(None));
        assert_eq!(whole_lots(1, 0), Err(OrderError::InvalidLotSize));
    }
}
