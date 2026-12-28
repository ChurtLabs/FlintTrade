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
//! lot size, or an unknown freeze on any contract but a stock future or
//! option is a refusal, not a pass. Stock F&O passes without a known freeze,
//! as the Python does, until a daily load of NSE's quantity-freeze file
//! supplies one ([`parse_nse_freeze_file`] reads that file).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

use super::OrderError;
use super::symbol::{parse_future_symbol, parse_option_symbol};
use crate::instrument::symbol::{SymbolClass, classify_symbol};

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

/// What a contract is written on, as far as the freeze rules care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractUnderlying {
    /// An index: NIFTY, SENSEX and the like.
    Index,
    /// A stock.
    Stock,
    /// A commodity or currency, or a symbol that does not read as a future
    /// or an option.
    Other,
}

impl ContractUnderlying {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Stock => "stock",
            Self::Other => "other",
        }
    }
}

/// The underlying named in a future or option spelling, upper-cased.
#[must_use]
pub fn underlying_name(symbol: &str) -> Option<String> {
    let compact = compact(symbol);
    parse_option_symbol(&compact)
        .map(|parts| parts.underlying)
        .or_else(|| parse_future_symbol(&compact).map(|parts| parts.underlying))
}

/// Whether `symbol` is a future or option on an index, on a stock, or on
/// neither (a commodity, a currency, or a symbol that does not read as a
/// contract). An NSE index named in the freeze table counts as an index
/// whatever follows it.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded table did not parse.
pub fn contract_underlying(symbol: &str) -> Result<ContractUnderlying, OrderError> {
    if index_underlying(symbol)?.is_some() {
        return Ok(ContractUnderlying::Index);
    }
    let Some(name) = underlying_name(symbol) else {
        return Ok(ContractUnderlying::Other);
    };
    Ok(match classify_symbol(&name) {
        SymbolClass::Index => ContractUnderlying::Index,
        SymbolClass::Equity => ContractUnderlying::Stock,
        SymbolClass::Currency
        | SymbolClass::Commodity
        | SymbolClass::Option
        | SymbolClass::Future => ContractUnderlying::Other,
    })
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
/// No freeze known is a refusal for index, commodity and currency contracts
/// and for symbols that do not read as a contract. A stock future or option
/// ([`ContractUnderlying::Stock`]) passes without one, as today's Python
/// does, until a daily load of NSE's quantity-freeze file supplies it.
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
            if freeze.is_some() || contract_underlying(symbol) == Ok(ContractUnderlying::Stock) {
                Ok(())
            } else {
                Err(QuantityRefusal::FreezeUnknown)
            }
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

// ---------------------------------------------------------------------------
// NSE's quantity-freeze file
// ---------------------------------------------------------------------------

/// The header of NSE's quantity-freeze file (`qtyfreeze.csv`, linked from
/// NSE's equity derivatives contract information page), with each field's
/// padding trimmed.
pub const NSE_FREEZE_FILE_HEADER: [&str; 3] = ["S.No.", "SYMBOL", "VOL_FRZ_QTY"];

/// Why NSE's quantity-freeze file was refused. The whole file is refused for
/// one bad line, so a loader keeps the limits it already has rather than load
/// part of a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreezeFileFault {
    /// The first line is not the file's header.
    BadHeader,
    /// The file lists no symbols.
    NoRows,
    /// A line is not a serial number, a symbol and a whole quantity.
    BadRow,
    /// A line gives a freeze quantity of zero.
    ZeroLimit,
    /// A symbol is listed twice.
    DuplicateSymbol,
}

impl FreezeFileFault {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::BadHeader => "bad_header",
            Self::NoRows => "no_rows",
            Self::BadRow => "bad_row",
            Self::ZeroLimit => "zero_limit",
            Self::DuplicateSymbol => "duplicate_symbol",
        }
    }
}

/// A refused freeze file: the fault and the line it was found on (1-based;
/// for [`FreezeFileFault::NoRows`], the last line).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreezeFileError {
    /// What is wrong.
    pub fault: FreezeFileFault,
    /// The line, counting from 1.
    pub line: usize,
}

/// The freeze limits NSE publishes for each F&O underlying, in units.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NseFreezeFile {
    limits: BTreeMap<String, u64>,
}

impl NseFreezeFile {
    /// Every underlying and its freeze quantity, by symbol.
    #[must_use]
    pub const fn limits(&self) -> &BTreeMap<String, u64> {
        &self.limits
    }

    /// The freeze quantity for an underlying as NSE spells it (`NIFTY`,
    /// `M&M`, `BAJAJ-AUTO`).
    #[must_use]
    pub fn for_underlying(&self, symbol: &str) -> Option<u64> {
        self.limits
            .get(symbol.trim().to_uppercase().as_str())
            .copied()
    }

    /// The freeze quantity for a future or option on a listed underlying
    /// (`RELIANCE26DEC261500CE`), to pass to [`admit_quantity`] and the
    /// other freeze functions as the supplied freeze. `None` when the
    /// symbol does not read as a contract or its underlying is not listed.
    #[must_use]
    pub fn for_contract(&self, symbol: &str) -> Option<u64> {
        underlying_name(symbol).and_then(|name| self.for_underlying(&name))
    }
}

fn nse_symbol(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '&' | '-' | '_'))
}

fn whole(text: &str) -> Option<u64> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Reads NSE's quantity-freeze file from its text.
///
/// The file is comma-separated with space-padded fields: a header
/// `S.No.,SYMBOL,VOL_FRZ_QTY`, then one line per underlying with a serial
/// number, the underlying's NSE symbol and its freeze quantity in units.
/// A byte-order mark, `CRLF` line ends, padding and blank lines are
/// accepted; anything else that does not fit refuses the whole file.
/// Nothing here fetches the file.
///
/// # Errors
///
/// A [`FreezeFileError`] naming the first line that does not fit.
pub fn parse_nse_freeze_file(text: &str) -> Result<NseFreezeFile, FreezeFileError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty());
    let refuse = |fault, line| FreezeFileError { fault, line };
    let (header_line, header) = lines
        .next()
        .ok_or_else(|| refuse(FreezeFileFault::BadHeader, 1))?;
    let fields: Vec<&str> = header.split(',').map(str::trim).collect();
    if fields.len() != NSE_FREEZE_FILE_HEADER.len()
        || fields
            .iter()
            .zip(NSE_FREEZE_FILE_HEADER)
            .any(|(found, wanted)| !found.eq_ignore_ascii_case(wanted))
    {
        return Err(refuse(FreezeFileFault::BadHeader, header_line));
    }
    let mut limits = BTreeMap::new();
    let mut last = header_line;
    for (number, line) in lines {
        last = number;
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let [serial, symbol, quantity] = fields.as_slice() else {
            return Err(refuse(FreezeFileFault::BadRow, number));
        };
        if whole(serial).is_none_or(|serial| serial == 0) || !nse_symbol(symbol) {
            return Err(refuse(FreezeFileFault::BadRow, number));
        }
        let quantity = whole(quantity).ok_or_else(|| refuse(FreezeFileFault::BadRow, number))?;
        if quantity == 0 {
            return Err(refuse(FreezeFileFault::ZeroLimit, number));
        }
        if limits.insert((*symbol).to_owned(), quantity).is_some() {
            return Err(refuse(FreezeFileFault::DuplicateSymbol, number));
        }
    }
    if limits.is_empty() {
        return Err(refuse(FreezeFileFault::NoRows, last));
    }
    Ok(NseFreezeFile { limits })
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
        // A stock contract with no known freeze passes, as the Python does,
        // until NSE's freeze file is loaded daily.
        assert_eq!(
            admit_quantity("RELIANCE26DEC261500CE", 500, Some(500), None),
            Ok(())
        );
        assert_eq!(
            admit_quantity("RELIANCE26DEC261500CE", 250, Some(500), None),
            Err(QuantityRefusal::NotLotMultiple { lot: 500 })
        );
        assert_eq!(
            admit_quantity("RELIANCE26DEC261500CE", 500, None, None),
            Err(QuantityRefusal::LotUnknown)
        );
        // Index, commodity and unreadable contracts still need a freeze.
        for symbol in ["SENSEX", "BSEPOWER26DECFUT", "CRUDEOIL26DECFUT", "", "XYZ"] {
            assert_eq!(
                admit_quantity(symbol, 100, Some(100), None),
                Err(QuantityRefusal::FreezeUnknown),
                "{symbol}"
            );
        }
        // A supplied freeze applies to a stock as to an index.
        assert_eq!(
            admit_quantity("RELIANCE26DEC261500CE", 20_500, Some(500), Some(20_000)),
            Err(QuantityRefusal::OverMax { cap: 20_000 })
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

    #[test]
    fn contracts_are_read_as_index_stock_or_other() {
        for (symbol, expected) in [
            ("NIFTY25NOV2624000CE", ContractUnderlying::Index),
            ("nifty 24000 ce", ContractUnderlying::Index),
            ("SENSEX26DECFUT", ContractUnderlying::Index),
            ("BSEPOWER26DECFUT", ContractUnderlying::Index),
            ("RELIANCE26DEC261500CE", ContractUnderlying::Stock),
            ("M&M26DECFUT", ContractUnderlying::Stock),
            ("CRUDEOIL26DECFUT", ContractUnderlying::Other),
            ("USDINR26DECFUT", ContractUnderlying::Other),
            ("SENSEX", ContractUnderlying::Other),
            ("RELIANCE", ContractUnderlying::Other),
            ("", ContractUnderlying::Other),
        ] {
            assert_eq!(contract_underlying(symbol), Ok(expected), "{symbol}");
        }
    }

    // Lines in the layout NSE publishes (byte-order mark, padding and CRLF
    // included); the quantities are for illustration.
    const NSE_FILE: &str = "\u{feff}S.No.,SYMBOL    ,VOL_FRZ_QTY    \r
1    ,BANKNIFTY ,600            \r
2    ,FINNIFTY  ,1200           \r
4    ,NIFTY     ,1800           \r
7    ,360ONE    ,20000          \r
8    ,BAJAJ-AUTO,3750           \r
9    ,M&M       ,8400           \r
10   ,RELIANCE  ,10000          \r
\r
";

    #[test]
    fn reads_the_nse_freeze_file() {
        let file = parse_nse_freeze_file(NSE_FILE).expect("parses");
        assert_eq!(file.limits().len(), 7);
        assert_eq!(file.for_underlying("NIFTY"), Some(1800));
        assert_eq!(file.for_underlying(" m&m "), Some(8400));
        assert_eq!(file.for_underlying("BAJAJ-AUTO"), Some(3750));
        assert_eq!(file.for_contract("RELIANCE26DEC261500CE"), Some(10_000));
        assert_eq!(file.for_contract("BANKNIFTY30DEC2652000PE"), Some(600));
        assert_eq!(file.for_contract("SBIN26DECFUT"), None);
        assert_eq!(file.for_contract("RELIANCE"), None);
        // Fed in as the supplied freeze, it caps a stock order.
        let freeze = file.for_contract("RELIANCE26DEC261500CE");
        assert_eq!(
            admit_quantity("RELIANCE26DEC261500CE", 10_500, Some(500), freeze),
            Err(QuantityRefusal::OverMax { cap: 10_000 })
        );
    }

    #[test]
    fn a_bad_freeze_file_is_refused_whole() {
        let fault = |text: &str| {
            parse_nse_freeze_file(text)
                .map(|_| ())
                .map_err(|e| (e.fault, e.line))
        };
        let header = "S.No.,SYMBOL,VOL_FRZ_QTY\n";
        assert_eq!(fault(""), Err((FreezeFileFault::BadHeader, 1)));
        assert_eq!(
            fault("SYMBOL,VOL_FRZ_QTY\nNIFTY,1800\n"),
            Err((FreezeFileFault::BadHeader, 1))
        );
        assert_eq!(fault(header), Err((FreezeFileFault::NoRows, 1)));
        for (row, expected) in [
            ("1,NIFTY", FreezeFileFault::BadRow),
            ("1,NIFTY,1800,9", FreezeFileFault::BadRow),
            ("0,NIFTY,1800", FreezeFileFault::BadRow),
            ("x,NIFTY,1800", FreezeFileFault::BadRow),
            ("1,,1800", FreezeFileFault::BadRow),
            ("1,nifty,1800", FreezeFileFault::BadRow),
            ("1,\"NIFTY\",1800", FreezeFileFault::BadRow),
            ("1,NIFTY,1800.5", FreezeFileFault::BadRow),
            ("1,NIFTY,-1800", FreezeFileFault::BadRow),
            ("1,NIFTY,", FreezeFileFault::BadRow),
            ("1,NIFTY,0", FreezeFileFault::ZeroLimit),
        ] {
            let text = format!("{header}2,BANKNIFTY,600\n{row}\n");
            assert_eq!(fault(&text), Err((expected, 3)), "{row}");
        }
        assert_eq!(
            fault(&format!("{header}1,NIFTY,1800\n2,NIFTY,1800\n")),
            Err((FreezeFileFault::DuplicateSymbol, 3))
        );
    }
}
