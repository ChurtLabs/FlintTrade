//! The trade logger's sums: a trade's slippage and a day's summary.

use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value;

use super::money;
use super::{Raise, pytext};
use crate::brokers::reads::pyvalue::{Py, view};

/// `abs(price - expected)` when an expected price is given and the fill
/// price is positive.
#[must_use]
pub fn slippage(price: f64, expected: Option<f64>) -> Option<f64> {
    let expected = expected?;
    if price.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return None;
    }
    Some(
        money::exact(price)
            .zip(money::exact(expected))
            .and_then(|(p, e)| money::sub(p, e))
            .map_or_else(|| (price - expected).abs(), |d| money::to_f64(d.abs())),
    )
}

/// A day's trades summed for one strategy.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct DaySummary {
    /// Trades read.
    pub total_trades: usize,
    /// Trades with a P&L above zero.
    pub winning_trades: usize,
    /// Trades with a P&L below zero.
    pub losing_trades: usize,
    /// Sum of P&L.
    pub gross_pnl: f64,
    /// Sum of fees.
    pub fees: f64,
    /// `gross_pnl - fees`.
    pub net_pnl: f64,
    /// The largest fall of the running P&L from its peak (the peak starts at 0).
    pub max_drawdown: f64,
}

fn number(value: &Value) -> Result<Option<f64>, Raise> {
    match view(value) {
        Py::None => Ok(None),
        Py::Bool(_) | Py::Int(..) | Py::Float(_) => pytext::float(value).map(Some),
        _ => Err(Raise::Type),
    }
}

/// The summary of `trades`, each a `(pnl, fees)` pair of numbers or `None`.
///
/// # Errors
///
/// [`Raise::Type`] for a P&L or fee that is not a number.
pub fn day_summary(trades: &[(Value, Value)]) -> Result<DaySummary, Raise> {
    let mut rows = Vec::with_capacity(trades.len());
    for (pnl, fees) in trades {
        rows.push((number(pnl)?, number(fees)?));
    }
    let winning = rows
        .iter()
        .filter(|(p, _)| p.is_some_and(|p| p > 0.0))
        .count();
    let losing = rows
        .iter()
        .filter(|(p, _)| p.is_some_and(|p| p < 0.0))
        .count();
    let exact = exact_sums(&rows).and_then(|(gross, fees, drawdown)| {
        let net = money::sub(gross, fees)?;
        Some([gross, fees, net, drawdown].map(money::to_f64))
    });
    let [gross, fees, net, drawdown] = exact.unwrap_or_else(|| {
        let (gross, fees, drawdown) = float_sums(&rows);
        [gross, fees, gross - fees, drawdown]
    });
    Ok(DaySummary {
        total_trades: trades.len(),
        winning_trades: winning,
        losing_trades: losing,
        gross_pnl: gross,
        fees,
        net_pnl: net,
        max_drawdown: drawdown,
    })
}

fn exact_sums(rows: &[(Option<f64>, Option<f64>)]) -> Option<(Decimal, Decimal, Decimal)> {
    let (mut gross, mut running, mut peak, mut drawdown, mut fees) = (
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
    );
    for (pnl, fee) in rows {
        if let Some(pnl) = pnl {
            let pnl = money::exact(*pnl)?;
            gross = money::add(gross, pnl)?;
            running = money::add(running, pnl)?;
            if running > peak {
                peak = running;
            }
            let fall = money::sub(peak, running)?;
            if fall > drawdown {
                drawdown = fall;
            }
        }
        if let Some(fee) = fee {
            fees = money::add(fees, money::exact(*fee)?)?;
        }
    }
    Some((gross, fees, drawdown))
}

fn float_sums(rows: &[(Option<f64>, Option<f64>)]) -> (f64, f64, f64) {
    let (mut gross, mut running, mut peak, mut drawdown, mut fees) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (pnl, fee) in rows {
        if let Some(pnl) = pnl {
            gross += pnl;
            running += pnl;
            if running > peak {
                peak = running;
            }
            let fall = peak - running;
            if fall > drawdown {
                drawdown = fall;
            }
        }
        if let Some(fee) = fee {
            fees += fee;
        }
    }
    (gross, fees, drawdown)
}

/// Winning trades as a percentage of all; 0 with none.
#[must_use]
#[allow(clippy::cast_precision_loss)] // counts
pub fn win_rate(total: usize, winning: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        (winning as f64 / total as f64) * 100.0
    }
}

/// Net P&L per trade; 0 with none.
#[must_use]
#[allow(clippy::cast_precision_loss)] // counts
pub fn average_per_trade(net: f64, total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    money::exact(net)
        .and_then(|n| money::div_f64(n, Decimal::from(total)))
        .unwrap_or(net / total as f64)
}
