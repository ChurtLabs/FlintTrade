//! Quantity freeze limits and whole-lot freeze chunks.
//!
//! NSE and BSE cap the quantity of one F&O order (the quantity freeze). The
//! broker's own `freeze_qty` for the contract wins; without it the index
//! tables in `crates/core/data/orders/freeze_quantities.json` apply. The
//! exchange ceiling is not always a whole number of lots, so the largest
//! placeable order is the freeze rounded down to whole lots: NIFTY's freeze of
//! 1,800 at a lot of 65 places at most 1,755.
//!
//! This is a port of `flinttrade_engine.qty_freeze`. An order above the cap
//! is refused, never split behind the caller's back: [`freeze_chunks`] only
//! proposes the orders a caller may send instead.
//!
//! Unlike the Python, admission fails closed: a quantity of zero, an unknown
//! lot size or an unknown freeze is a refusal, not a pass.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

use super::OrderError;

const TABLE_NAME: &str = "freeze_quantities.json";
const TABLE_JSON: &str = include_str!("../../data/orders/freeze_quantities.json");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimits {
    effective_from: Option<String>,
    citation: String,
    units: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    version: u32,
    #[allow(dead_code)]
    notes: String,
    nse_index: RawLimits,
    bse_index_options: RawLimits,
    bse_index_futures: RawLimits,
}

/// One freeze table: index name to the most units one order may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreezeTable {
    /// The circular or notices the limits come from.
    pub citation: String,
    /// Names, longest first, with their limits in units.
    pub units: Vec<(String, u64)>,
}

impl FreezeTable {
    fn from_raw(raw: RawLimits) -> Result<Self, OrderError> {
        if let Some(text) = raw.effective_from.as_deref()
            && super::parse_date(text).is_none()
        {
            return Err(invalid(format!("effective_from {text:?}")));
        }
        let mut units: Vec<(String, u64)> = raw.units.into_iter().collect();
        if units
            .iter()
            .any(|(name, limit)| name.is_empty() || *limit == 0)
        {
            return Err(invalid("a blank name or a zero limit".to_owned()));
        }
        units.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        Ok(Self {
            citation: raw.citation,
            units,
        })
    }

    fn prefix_of(&self, compact: &str) -> Option<(&str, u64)> {
        self.units
            .iter()
            .find(|(name, _)| compact.starts_with(name.as_str()))
            .map(|(name, limit)| (name.as_str(), *limit))
    }
}

/// The three freeze tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreezeTables {
    /// NSE index limits, for any contract whose symbol starts with the name.
    pub nse_index: FreezeTable,
    /// BSE index option limits (symbols ending CE or PE).
    pub bse_index_options: FreezeTable,
    /// BSE index future limits (symbols ending FUT).
    pub bse_index_futures: FreezeTable,
}

fn invalid(detail: String) -> OrderError {
    OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    }
}

fn parse_table(json: &str) -> Result<FreezeTables, OrderError> {
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    if raw.version != 1 {
        return Err(invalid(format!("version {}", raw.version)));
    }
    Ok(FreezeTables {
        nse_index: FreezeTable::from_raw(raw.nse_index)?,
        bse_index_options: FreezeTable::from_raw(raw.bse_index_options)?,
        bse_index_futures: FreezeTable::from_raw(raw.bse_index_futures)?,
    })
}

static TABLE: OnceLock<Result<FreezeTables, OrderError>> = OnceLock::new();

/// The freeze tables.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn tables() -> Result<&'static FreezeTables, OrderError> {
    TABLE
        .get_or_init(|| parse_table(TABLE_JSON))
        .as_ref()
        .map_err(Clone::clone)
}

fn compact(symbol: &str) -> String {
    symbol.to_uppercase().split_whitespace().collect()
}

/// The NSE index named at the start of a contract symbol, if one is listed.
/// Longer names are tried first, so NIFTYNXT50 is not read as NIFTY.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn index_underlying(symbol: &str) -> Result<Option<&'static str>, OrderError> {
    let compact = compact(symbol);
    if compact.is_empty() {
        return Ok(None);
    }
    Ok(tables()?
        .nse_index
        .prefix_of(&compact)
        .map(|(name, _)| name))
}

/// The freeze limit in units for one order: the broker's `freeze_qty` when it
/// gives a positive one, else the NSE or BSE index table. `None` when neither
/// knows the contract.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn resolve_freeze_quantity(
    symbol: &str,
    broker_freeze_qty: Option<u64>,
) -> Result<Option<u64>, OrderError> {
    if let Some(supplied) = broker_freeze_qty.filter(|q| *q > 0) {
        return Ok(Some(supplied));
    }
    let tables = tables()?;
    let compact = compact(symbol);
    if compact.is_empty() {
        return Ok(None);
    }
    if let Some((_, limit)) = tables.nse_index.prefix_of(&compact) {
        return Ok(Some(limit));
    }
    let bse = if compact.ends_with("CE") || compact.ends_with("PE") {
        &tables.bse_index_options
    } else if compact.ends_with("FUT") {
        &tables.bse_index_futures
    } else {
        return Ok(None);
    };
    Ok(bse.prefix_of(&compact).map(|(_, limit)| limit))
}

/// The largest whole number of lots, in units, that is at most `freeze`.
/// Zero when the freeze is smaller than one lot.
///
/// # Errors
///
/// [`OrderError::InvalidLotSize`] for a lot size of zero.
pub fn placeable_cap(freeze: u64, lot_size: u64) -> Result<u64, OrderError> {
    if lot_size == 0 {
        return Err(OrderError::InvalidLotSize);
    }
    Ok(freeze / lot_size * lot_size)
}

/// The largest lot multiple that does not exceed the contract's freeze, or
/// `None` when no freeze or no lot size is known.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn max_placeable_quantity(
    symbol: &str,
    lot_size: Option<u64>,
    broker_freeze_qty: Option<u64>,
) -> Result<Option<u64>, OrderError> {
    let Some(limit) = resolve_freeze_quantity(symbol, broker_freeze_qty)? else {
        return Ok(None);
    };
    match lot_size.filter(|lot| *lot > 0) {
        Some(lot) => placeable_cap(limit, lot).map(Some),
        None => Ok(None),
    }
}

/// Why a quantity cannot be split or sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantityRefusal {
    /// The quantity is zero.
    NotPositive,
    /// No lot size is known for the contract.
    LotUnknown,
    /// No freeze is known for the contract (no broker `freeze_qty`, no table row).
    FreezeUnknown,
    /// The freeze is smaller than one lot, so no order can be placed.
    FreezeBelowOneLot {
        /// The freeze, in units.
        freeze: u64,
        /// The lot size.
        lot: u64,
    },
    /// The quantity is above the largest placeable order.
    OverMax {
        /// The largest placeable quantity (the freeze in whole lots, or the
        /// raw freeze when the lot size is unknown).
        cap: u64,
    },
    /// The quantity is not a whole number of lots.
    NotLotMultiple {
        /// The lot size.
        lot: u64,
    },
    /// Splitting would take more than [`MAX_CHUNKS`] orders.
    TooManyOrders {
        /// How many orders it would take.
        orders: u64,
    },
}

/// The most orders [`freeze_chunks`] proposes for one quantity. A larger
/// split is refused rather than built.
pub const MAX_CHUNKS: u64 = 1_000;

impl QuantityRefusal {
    /// A stable code for the refusal.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotPositive => "not_positive",
            Self::LotUnknown => "lot_unknown",
            Self::FreezeUnknown => "freeze_unknown",
            Self::FreezeBelowOneLot { .. } => "freeze_below_one_lot",
            Self::OverMax { .. } => "over_max",
            Self::NotLotMultiple { .. } => "lot_multiple",
            Self::TooManyOrders { .. } => "too_many_orders",
        }
    }
}

/// Splits `quantity` into orders of whole lots, each at most `freeze`.
///
/// Every chunk but the last is the freeze rounded down to whole lots; the
/// last is the remainder. The chunks add up to `quantity`.
///
/// # Errors
///
/// A [`QuantityRefusal`] when the quantity is zero or not whole lots, the lot
/// size is zero, the freeze is smaller than one lot, or the split would take
/// more than [`MAX_CHUNKS`] orders.
pub fn freeze_chunks(
    quantity: u64,
    lot_size: u64,
    freeze: u64,
) -> Result<Vec<u64>, QuantityRefusal> {
    if lot_size == 0 {
        return Err(QuantityRefusal::LotUnknown);
    }
    if freeze == 0 {
        return Err(QuantityRefusal::FreezeUnknown);
    }
    let cap = freeze / lot_size * lot_size;
    if cap < lot_size {
        return Err(QuantityRefusal::FreezeBelowOneLot {
            freeze,
            lot: lot_size,
        });
    }
    if quantity == 0 {
        return Err(QuantityRefusal::NotPositive);
    }
    if !quantity.is_multiple_of(lot_size) {
        return Err(QuantityRefusal::NotLotMultiple { lot: lot_size });
    }
    let full = quantity / cap;
    let rest = quantity % cap;
    let orders = full + u64::from(rest > 0);
    if orders > MAX_CHUNKS {
        return Err(QuantityRefusal::TooManyOrders { orders });
    }
    let mut chunks =
        vec![cap; usize::try_from(full).map_err(|_| QuantityRefusal::TooManyOrders { orders })?];
    if rest > 0 {
        chunks.push(rest);
    }
    Ok(chunks)
}

/// The orders a lot-aligned quantity splits into at the contract's
/// placeable freeze (see [`freeze_chunks`]).
///
/// # Errors
///
/// [`QuantityRefusal::FreezeUnknown`] when no freeze is known, otherwise as
/// [`freeze_chunks`]. A broken embedded table refuses as `FreezeUnknown`.
pub fn slice_order_quantities(
    symbol: &str,
    quantity: u64,
    lot_size: Option<u64>,
    broker_freeze_qty: Option<u64>,
) -> Result<Vec<u64>, QuantityRefusal> {
    let lot = lot_size
        .filter(|lot| *lot > 0)
        .ok_or(QuantityRefusal::LotUnknown)?;
    let freeze = resolve_freeze_quantity(symbol, broker_freeze_qty)
        .ok()
        .flatten()
        .ok_or(QuantityRefusal::FreezeUnknown)?;
    freeze_chunks(quantity, lot, freeze)
}

/// Whether one order of `quantity` may be sent.
///
/// The checks run in this order, so a quantity that breaks an exchange rule
/// is refused for that rule first: zero; then, with a lot size, over the
/// placeable cap, then not a whole number of lots, then no freeze known;
/// without a lot size, over the raw freeze, then no lot size known. Nothing
/// here splits the order.
///
/// # Errors
///
/// The [`QuantityRefusal`] that stops the order.
pub fn admit_quantity(
    symbol: &str,
    quantity: u64,
    lot_size: Option<u64>,
    broker_freeze_qty: Option<u64>,
) -> Result<(), QuantityRefusal> {
    if quantity == 0 {
        return Err(QuantityRefusal::NotPositive);
    }
    let freeze = resolve_freeze_quantity(symbol, broker_freeze_qty)
        .map_err(|_| QuantityRefusal::FreezeUnknown)?;
    match lot_size.filter(|lot| *lot > 0) {
        Some(lot) => {
            if let Some(limit) = freeze {
                let cap = limit / lot * lot;
                if quantity > cap {
                    return Err(QuantityRefusal::OverMax { cap });
                }
            }
            if !quantity.is_multiple_of(lot) {
                return Err(QuantityRefusal::NotLotMultiple { lot });
            }
            freeze.map(|_| ()).ok_or(QuantityRefusal::FreezeUnknown)
        }
        None => {
            if let Some(limit) = freeze
                && quantity > limit
            {
                return Err(QuantityRefusal::OverMax { cap: limit });
            }
            Err(QuantityRefusal::LotUnknown)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nifty_places_at_most_whole_lots_under_the_freeze() {
        assert_eq!(
            max_placeable_quantity("NIFTY25NOV2624000CE", Some(65), None),
            Ok(Some(1755))
        );
        assert_eq!(
            freeze_chunks(3600 - 3600 % 65, 65, 1800),
            Ok(vec![1755, 1755, 65])
        );
    }

    #[test]
    fn longer_names_win() {
        assert_eq!(
            index_underlying("NIFTYNXT5030DEC2670000CE"),
            Ok(Some("NIFTYNXT50"))
        );
        assert_eq!(
            resolve_freeze_quantity("SENSEX5027NOV2680000CE", None),
            Ok(Some(1800))
        );
        assert_eq!(
            resolve_freeze_quantity("SENSEX27NOV2680000CE", None),
            Ok(Some(1000))
        );
        assert_eq!(
            resolve_freeze_quantity("SENSEX26DECFUT", None),
            Ok(Some(500))
        );
    }

    #[test]
    fn admission_fails_closed() {
        assert_eq!(
            admit_quantity("NIFTY25NOV2624000CE", 0, Some(65), None),
            Err(QuantityRefusal::NotPositive)
        );
        assert_eq!(
            admit_quantity("RELIANCE26DEC261500CE", 500, Some(500), None),
            Err(QuantityRefusal::FreezeUnknown)
        );
        assert_eq!(
            admit_quantity("NIFTY25NOV2624000CE", 65, None, None),
            Err(QuantityRefusal::LotUnknown)
        );
        assert_eq!(
            admit_quantity("NIFTY25NOV2624000CE", 1820, Some(65), None),
            Err(QuantityRefusal::OverMax { cap: 1755 })
        );
        assert_eq!(
            admit_quantity("NIFTY25NOV2624000CE", 1755, Some(65), None),
            Ok(())
        );
    }
}
