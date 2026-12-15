//! How the post-market job reads one stored trade row.
//!
//! The trade store answers each row as a dict. The job reads it as Python
//! did: `str(row.get("symbol") or "")` for the text fields,
//! `int(row.get("quantity") or 0)` and `float(row.get("pnl") or 0.0)` for
//! the numbers. The row crosses as tagged JSON (`flinttrade_native.tagged`),
//! so each value is the Python value the store gave.

use flinttrade_core::journal::{Raise, pytext};
use serde::Serialize;
use serde_json::Value;

/// A stored trade as the report reads it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TradeRow {
    /// `symbol`, as text.
    pub symbol: String,
    /// `exchange`, as text.
    pub exchange: String,
    /// `action`, as text.
    pub action: String,
    /// `quantity`, a whole number as decimal text (`-` for a negative).
    pub quantity: String,
    /// `entry_price`.
    pub entry_price: f64,
    /// `exit_price`.
    pub exit_price: f64,
    /// `pnl`.
    pub pnl: f64,
    /// `strategy`, as text.
    pub strategy: String,
}

fn field<'a>(row: &'a Value, key: &str) -> Result<Option<&'a Value>, Raise> {
    Ok(pytext::get(row, key)?.filter(|value| pytext::truth(value)))
}

fn text(row: &Value, key: &str) -> Result<String, Raise> {
    field(row, key)?.map_or_else(|| Ok(String::new()), pytext::text)
}

fn number(row: &Value, key: &str) -> Result<f64, Raise> {
    field(row, key)?.map_or(Ok(0.0), pytext::float)
}

/// Reads one stored trade row.
///
/// # Errors
///
/// The exception Python raised: [`Raise::Attribute`] for a row that is not
/// a dict, [`Raise::Type`] or [`Raise::Value`] for a number that does not
/// read, [`Raise::Overflow`] for an infinite quantity or an int past the
/// float range, and [`Raise::ObjectText`] for a value only Python can read
/// (a `Decimal`, a `datetime`).
pub fn read(row: &Value) -> Result<TradeRow, Raise> {
    let symbol = text(row, "symbol")?;
    let exchange = text(row, "exchange")?;
    let action = text(row, "action")?;
    let quantity = field(row, "quantity")?.map_or_else(|| Ok("0".to_owned()), pytext::int)?;
    let entry_price = number(row, "entry_price")?;
    let exit_price = number(row, "exit_price")?;
    let pnl = number(row, "pnl")?;
    let strategy = text(row, "strategy")?;
    Ok(TradeRow {
        symbol,
        exchange,
        action,
        quantity,
        entry_price,
        exit_price,
        pnl,
        strategy,
    })
}
