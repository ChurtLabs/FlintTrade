//! The post-market report's figures.
//!
//! The daily report counts the day's trades, totals their P&L, picks the
//! best and worst trade and breaks the scored trades down by strategy. A
//! fill restored from a Practice backup stays in the P&L totals and in the
//! best and worst trade, but is not scored: it is left out of the counts,
//! the win rate and the strategy breakdown.
//!
//! Money is exact decimal arithmetic on each float's shortest text, as the
//! trade journal's is (`flinttrade_core::journal::money`): `0.1 + 0.2` is
//! `0.3`. A total with a value that is not finite or does not fit a decimal
//! is Python's float `sum` instead. The counts and the win rate are Python's
//! own arithmetic.

use std::cmp::Ordering;

use flinttrade_core::journal::money;
use flinttrade_core::options::chain::num::py_sum;
use rust_decimal::Decimal;
use serde::Serialize;

/// The strategy label of a fill restored from a Practice backup.
pub const RESTORED_FROM_BACKUP: &str = "Restored from backup";

/// The strategy a trade with no strategy label is counted under.
pub const DEFAULT_STRATEGY: &str = "default";

/// One of the day's trades, as the report reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trade<'a> {
    /// The trade's P&L.
    pub pnl: f64,
    /// Its strategy label; `None` or empty for none.
    pub strategy: Option<&'a str>,
}

impl Trade<'_> {
    /// Whether the trade is a fill restored from a Practice backup.
    #[must_use]
    pub fn restored(&self) -> bool {
        self.strategy == Some(RESTORED_FROM_BACKUP)
    }

    fn strategy_name(&self) -> &str {
        match self.strategy {
            Some(name) if !name.is_empty() => name,
            _ => DEFAULT_STRATEGY,
        }
    }
}

/// One strategy's figures for the day.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StrategyFigures {
    /// The strategy.
    pub strategy: String,
    /// Its scored trades.
    pub total_trades: i64,
    /// Those with a P&L above zero.
    pub winning_trades: i64,
    /// Those with a P&L at or below zero.
    pub losing_trades: i64,
    /// The total of their P&L.
    pub gross_pnl: f64,
    /// The same total (no fees are taken yet).
    pub net_pnl: f64,
}

/// The day's figures.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Figures {
    /// The scored trades (restored fills left out).
    pub total_trades: i64,
    /// Scored trades with a P&L above zero.
    pub winning_trades: i64,
    /// Scored trades with a P&L at or below zero.
    pub losing_trades: i64,
    /// The total P&L of every trade, restored fills included.
    pub gross_pnl: f64,
    /// The gross P&L less fees.
    pub net_pnl: f64,
    /// Fees (none are taken yet).
    pub fees: f64,
    /// The index of the best trade (the first with the highest P&L), of
    /// every trade.
    pub best: Option<usize>,
    /// The index of the worst trade (the first with the lowest P&L).
    pub worst: Option<usize>,
    /// The scored trades by strategy, highest net P&L first.
    pub breakdown: Vec<StrategyFigures>,
}

/// `(winning / total) * 100`, as Python's float division does it, or 0 for
/// no trades.
#[must_use]
#[allow(clippy::cast_precision_loss)] // counts past 2^53 divide as floats
pub fn win_rate(winning: i64, total: i64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    (winning as f64 / total as f64) * 100.0
}

/// The total of `values`: exact on their shortest text when every value and
/// the total fit a decimal, else Python's float `sum` from the int `0`.
/// Zero is `0.0`, never `-0.0`, as `0 + -0.0` is.
#[must_use]
pub fn total(values: &[f64]) -> f64 {
    let exact = values.iter().try_fold(Decimal::ZERO, |sum, value| {
        money::add(sum, money::exact(*value)?)
    });
    match exact {
        Some(sum) if sum.is_zero() => 0.0,
        Some(sum) => money::to_f64(sum),
        None => py_sum(values).unwrap_or(0.0),
    }
}

/// `a - b` for money: exact when both fit a decimal, else in floats.
#[must_use]
pub fn difference(a: f64, b: f64) -> f64 {
    match (money::exact(a), money::exact(b)) {
        (Some(x), Some(y)) => match money::sub(x, y) {
            Some(d) if d.is_zero() => a - b,
            Some(d) => money::to_f64(d),
            None => a - b,
        },
        _ => a - b,
    }
}

/// The index Python's `max(items, key=...)` (`greater`) or `min` picks: the
/// first item, replaced by each later one that compares strictly beyond it.
fn pick(values: &[f64], beyond: impl Fn(f64, f64) -> bool) -> Option<usize> {
    let mut best = 0;
    for (index, value) in values.iter().enumerate().skip(1) {
        if beyond(*value, values[best]) {
            best = index;
        }
    }
    (!values.is_empty()).then_some(best)
}

/// Highest net P&L first; equal ones keep their order. A strategy whose net
/// P&L is not a number goes after every other.
fn by_net_descending(a: &StrategyFigures, b: &StrategyFigures) -> Ordering {
    match (a.net_pnl.is_nan(), b.net_pnl.is_nan()) {
        (false, false) => b.net_pnl.partial_cmp(&a.net_pnl).unwrap_or(Ordering::Equal),
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (true, true) => Ordering::Equal,
    }
}

/// The day's figures for `trades`.
#[must_use]
pub fn build(trades: &[Trade<'_>]) -> Figures {
    let mut figures = Figures {
        total_trades: 0,
        winning_trades: 0,
        losing_trades: 0,
        gross_pnl: 0.0,
        net_pnl: 0.0,
        fees: 0.0,
        best: None,
        worst: None,
        breakdown: Vec::new(),
    };
    if trades.is_empty() {
        return figures;
    }
    let scored: Vec<&Trade<'_>> = trades.iter().filter(|t| !t.restored()).collect();
    let count = |items: &[&Trade<'_>], won: bool| -> i64 {
        let n = items
            .iter()
            .filter(|t| if won { t.pnl > 0.0 } else { t.pnl <= 0.0 })
            .count();
        i64::try_from(n).unwrap_or(i64::MAX)
    };
    figures.total_trades = i64::try_from(scored.len()).unwrap_or(i64::MAX);
    figures.winning_trades = count(&scored, true);
    figures.losing_trades = count(&scored, false);
    let pnls: Vec<f64> = trades.iter().map(|t| t.pnl).collect();
    figures.gross_pnl = total(&pnls);
    figures.net_pnl = difference(figures.gross_pnl, figures.fees);
    figures.best = pick(&pnls, |a, b| a > b);
    figures.worst = pick(&pnls, |a, b| a < b);

    let mut groups: Vec<(&str, Vec<&Trade<'_>>)> = Vec::new();
    for trade in &scored {
        let name = trade.strategy_name();
        match groups.iter_mut().find(|(group, _)| *group == name) {
            Some((_, members)) => members.push(trade),
            None => groups.push((name, vec![trade])),
        }
    }
    figures.breakdown = groups
        .into_iter()
        .map(|(name, members)| {
            let pnls: Vec<f64> = members.iter().map(|t| t.pnl).collect();
            let gross = total(&pnls);
            StrategyFigures {
                strategy: name.to_owned(),
                total_trades: i64::try_from(members.len()).unwrap_or(i64::MAX),
                winning_trades: count(&members, true),
                losing_trades: count(&members, false),
                gross_pnl: gross,
                net_pnl: gross,
            }
        })
        .collect();
    figures.breakdown.sort_by(by_net_descending);
    figures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trade(pnl: f64, strategy: &str) -> Trade<'_> {
        Trade {
            pnl,
            strategy: Some(strategy),
        }
    }

    #[test]
    fn totals_are_exact() {
        assert_eq!(total(&[0.1, 0.2]).to_bits(), 0.3_f64.to_bits());
        assert_eq!(total(&[-0.0]).to_bits(), 0.0_f64.to_bits());
        assert!(total(&[f64::INFINITY, f64::NEG_INFINITY]).is_nan());
    }

    #[test]
    fn restored_fills_are_not_scored() {
        let trades = [trade(100.0, RESTORED_FROM_BACKUP), trade(-5.0, "EMA")];
        let figures = build(&trades);
        assert_eq!(figures.total_trades, 1);
        assert_eq!(figures.best, Some(0));
        assert_eq!(figures.breakdown.len(), 1);
        assert_eq!(figures.gross_pnl.to_bits(), 95.0_f64.to_bits());
    }
}
