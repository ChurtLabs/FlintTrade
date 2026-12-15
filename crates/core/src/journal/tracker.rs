//! The P&L tracker: realised P&L from closed trades and open (marked to
//! market) P&L from positions at their last traded price.

use serde::Serialize;
use serde_json::Value;

use super::money::{self, Amount};
use super::{Raise, pytext};
use crate::brokers::reads::pyvalue::{Dict, Py, truth, view};

/// One P&L snapshot's sums.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Snapshot {
    /// Realised P&L of the closed trades.
    pub realized: f64,
    /// Open P&L of the positions.
    pub unrealized: f64,
    /// `realized + unrealized`.
    pub total: f64,
    /// Closed trades counted.
    pub trade_count: usize,
}

fn dict(value: &Value) -> Result<Dict<'_>, Raise> {
    match view(value) {
        Py::Dict(dict) => Ok(dict),
        _ => Err(Raise::Attribute),
    }
}

fn float_or(dict: Dict<'_>, key: &str, default: f64) -> Result<f64, Raise> {
    dict.get(key).map_or(Ok(default), pytext::float)
}

fn is_none(value: Option<&Value>) -> bool {
    value.is_none_or(|v| matches!(view(v), Py::None))
}

/// A snapshot of `trades` (dicts with `action`, `quantity`, `entry_price`,
/// `exit_price`), `positions` (dicts with `symbol`, `exchange`, `quantity`,
/// `average_price`) and `ltp` (a dict keyed `EXCHANGE:SYMBOL` or `SYMBOL`).
///
/// # Errors
///
/// The exception Python raised for a record it could not read.
pub fn snapshot(trades: &[Value], positions: &[Value], ltp: &Value) -> Result<Snapshot, Raise> {
    let mut realized_terms = Vec::new();
    for trade in trades {
        let trade = dict(trade)?;
        let entry = trade.get("entry_price");
        let exit = trade.get("exit_price");
        let quantity = float_or(trade, "quantity", 0.0)?;
        let action = pytext::upper(
            &trade
                .get("action")
                .map_or(Ok("BUY".to_owned()), pytext::text)?,
        );
        if !is_none(entry) && !is_none(exit) && quantity > 0.0 {
            let (entry, exit) = (entry.unwrap_or(&Value::Null), exit.unwrap_or(&Value::Null));
            let (high, low) = if action == "BUY" {
                let high = pytext::float(exit)?;
                (high, pytext::float(entry)?)
            } else {
                let high = pytext::float(entry)?;
                (high, pytext::float(exit)?)
            };
            realized_terms.push((Amount::of(high), Amount::of(low), Amount::of(quantity)));
        }
    }
    let ltp = dict(ltp)?;
    let mut open_terms = Vec::new();
    for position in positions {
        let position = dict(position)?;
        let symbol = position
            .get("symbol")
            .map_or(Ok(String::new()), pytext::text)?;
        let exchange = position
            .get("exchange")
            .map_or(Ok(String::new()), pytext::text)?;
        let quantity = float_or(position, "quantity", 0.0)?;
        let average = float_or(position, "average_price", 0.0)?;
        #[allow(clippy::float_cmp)] // Python's `qty == 0`
        if quantity == 0.0 {
            continue;
        }
        let price = ltp
            .get(&format!("{exchange}:{symbol}"))
            .filter(|v| truth(v))
            .or_else(|| ltp.get(&symbol));
        if let Some(price) = price.filter(|v| !matches!(view(v), Py::None))
            && average > 0.0
        {
            let price = pytext::float(price)?;
            open_terms.push((Amount::of(price), Amount::of(average), Amount::of(quantity)));
        }
    }
    let (realized, realized_exact) = money::sum_of_products(&realized_terms);
    let (unrealized, unrealized_exact) = money::sum_of_products(&open_terms);
    let total = realized_exact
        .zip(unrealized_exact)
        .and_then(|(r, u)| money::add(r, u))
        .map_or(realized + unrealized, money::to_f64);
    Ok(Snapshot {
        realized,
        unrealized,
        total,
        trade_count: realized_terms.len(),
    })
}

/// The tracker's summary over its snapshots, oldest first: the latest
/// snapshot's sums, the highest and lowest total (as Python's `max()` and
/// `min()` pick them) and the snapshot count. All zero with none.
#[must_use]
pub fn summary(snapshots: &[Snapshot]) -> Value {
    let Some(latest) = snapshots.last() else {
        return serde_json::json!({
            "realized": 0.0, "unrealized": 0.0, "total": 0.0,
            "max_total": 0.0, "min_total": 0.0, "trade_count": 0, "data_points": 0,
        });
    };
    let totals: Vec<f64> = snapshots.iter().map(|s| s.total).collect();
    let first = totals[0];
    let max = totals[1..]
        .iter()
        .fold(first, |m, &v| if v > m { v } else { m });
    let min = totals[1..]
        .iter()
        .fold(first, |m, &v| if v < m { v } else { m });
    let f = crate::brokers::reads::pyvalue::float_value;
    serde_json::json!({
        "realized": f(latest.realized),
        "unrealized": f(latest.unrealized),
        "total": f(latest.total),
        "max_total": f(max),
        "min_total": f(min),
        "trade_count": latest.trade_count,
        "data_points": snapshots.len(),
    })
}
