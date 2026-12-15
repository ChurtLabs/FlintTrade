//! The journal's statistics over a set of entries.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::{isotime, money};

/// The `by_strategy` key for entries with no strategy.
pub const NO_STRATEGY_KEY: &str = "Unknown";

/// The `by_day_of_week` keys, Monday first, as the stats JSON has them.
pub const DAY_KEYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// What the statistics read from one entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatsEntry {
    /// The entry's P&L; `None` while it is open.
    pub pnl: Option<f64>,
    /// Whether the entry is a fill restored from a backup: it counts in the
    /// P&L, never in the win rate, the quality averages or a strategy's score.
    pub restored: bool,
    /// The strategy name.
    pub strategy: Option<String>,
    /// The entry time as `isoformat()` wrote it.
    pub entry_time: Option<String>,
    /// The setup quality score.
    pub setup_quality: Option<i64>,
    /// The execution quality score.
    pub execution_quality: Option<i64>,
}

/// The statistics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Entries read.
    pub total_entries: usize,
    /// Entries with a P&L.
    pub closed_entries: usize,
    /// Closed entries in profit (restored fills left out).
    pub win_count: usize,
    /// Closed entries at a loss (restored fills left out).
    pub loss_count: usize,
    /// Wins as a percentage of the scored entries, to 2 places.
    pub win_rate: f64,
    /// Mean P&L of the closed entries, to 2 places.
    pub avg_pnl: f64,
    /// Total P&L of the closed entries, to 2 places.
    pub total_pnl: f64,
    /// The highest P&L, as Python's `max()` picks it.
    pub best_trade_pnl: Option<f64>,
    /// The lowest P&L, as Python's `min()` picks it.
    pub worst_trade_pnl: Option<f64>,
    /// Mean setup quality (restored fills left out), to 2 places.
    pub avg_setup_quality: Option<f64>,
    /// Mean execution quality (restored fills left out), to 2 places.
    pub avg_execution_quality: Option<f64>,
    /// P&L per strategy, in the order strategies first appear.
    pub by_strategy: Vec<(String, f64)>,
    /// P&L per weekday of the entry time, in the order days first appear.
    pub by_day_of_week: Vec<(String, f64)>,
}

/// Python's `max()` (or `min()` with `greater` reversed): the first value,
/// replaced by each later one that compares greater.
fn py_extreme(values: &[f64], greater: impl Fn(f64, f64) -> bool) -> Option<f64> {
    let mut iter = values.iter().copied();
    let first = iter.next()?;
    Some(iter.fold(first, |best, v| if greater(v, best) { v } else { best }))
}

/// Sums of P&L per key, in first-seen order: exact when every P&L has an
/// exact form, else floats added left to right from `0.0`.
fn bucket_sums(rows: &[(String, f64)]) -> Vec<(String, f64)> {
    let mut order: Vec<String> = Vec::new();
    for (key, _) in rows {
        if !order.contains(key) {
            order.push(key.clone());
        }
    }
    let exact: Option<Vec<(String, f64)>> = order
        .iter()
        .map(|key| {
            rows.iter()
                .filter(|(k, _)| k == key)
                .try_fold(Decimal::ZERO, |sum, (_, pnl)| {
                    money::add(sum, money::exact(*pnl)?)
                })
                .map(|sum| (key.clone(), money::to_f64(sum)))
        })
        .collect();
    exact.unwrap_or_else(|| {
        order
            .iter()
            .map(|key| {
                let mut sum = 0.0;
                for (_, pnl) in rows.iter().filter(|(k, _)| k == key) {
                    sum += pnl;
                }
                (key.clone(), sum)
            })
            .collect()
    })
}

fn mean_score(scores: &[i64]) -> Option<f64> {
    if scores.is_empty() {
        return None;
    }
    #[allow(clippy::cast_precision_loss)] // scores are 1 to 5
    let mean = scores.iter().sum::<i64>() as f64 / scores.len() as f64;
    Some(money::py_round(mean, 2))
}

/// The statistics over `entries`.
#[must_use]
#[allow(clippy::cast_precision_loss)] // counts
pub fn stats(entries: &[StatsEntry]) -> Stats {
    let closed: Vec<&StatsEntry> = entries.iter().filter(|e| e.pnl.is_some()).collect();
    let scored: Vec<&StatsEntry> = closed.iter().copied().filter(|e| !e.restored).collect();
    let pnls: Vec<f64> = closed.iter().filter_map(|e| e.pnl).collect();
    let win_count = scored.iter().filter(|e| e.pnl.unwrap_or(0.0) > 0.0).count();
    let loss_count = scored.iter().filter(|e| e.pnl.unwrap_or(0.0) < 0.0).count();

    let exact_total = pnls.iter().try_fold(Decimal::ZERO, |sum, pnl| {
        money::add(sum, money::exact(*pnl)?)
    });
    let (total_pnl, avg_pnl) = match exact_total {
        Some(total) => {
            let avg = if pnls.is_empty() {
                0.0
            } else {
                total
                    .checked_div(Decimal::from(pnls.len()))
                    .map_or(f64::NAN, |mean| money::to_f64(money::round_even(mean, 2)))
            };
            (money::to_f64(money::round_even(total, 2)), avg)
        }
        None => {
            let mut total = 0.0;
            for pnl in &pnls {
                total += pnl;
            }
            let avg = if pnls.is_empty() {
                0.0
            } else {
                money::py_round(total / pnls.len() as f64, 2)
            };
            (money::py_round(total, 2), avg)
        }
    };
    let win_rate = if scored.is_empty() {
        0.0
    } else {
        money::py_round(win_count as f64 / scored.len() as f64 * 100.0, 2)
    };

    let unrestored = entries.iter().filter(|e| !e.restored);
    let setup: Vec<i64> = unrestored.clone().filter_map(|e| e.setup_quality).collect();
    let execution: Vec<i64> = unrestored.filter_map(|e| e.execution_quality).collect();

    let strategy_rows: Vec<(String, f64)> = scored
        .iter()
        .map(|e| {
            let key = match e.strategy.as_deref() {
                Some(name) if !name.is_empty() => name.to_owned(),
                _ => NO_STRATEGY_KEY.to_owned(),
            };
            (key, e.pnl.unwrap_or(0.0))
        })
        .collect();
    let day_rows: Vec<(String, f64)> = closed
        .iter()
        .filter_map(|e| {
            let time = isotime::fromisoformat(e.entry_time.as_deref()?)?;
            Some((
                DAY_KEYS[usize::from(time.weekday())].to_owned(),
                e.pnl.unwrap_or(0.0),
            ))
        })
        .collect();

    Stats {
        total_entries: entries.len(),
        closed_entries: closed.len(),
        win_count,
        loss_count,
        win_rate,
        avg_pnl,
        total_pnl,
        best_trade_pnl: py_extreme(&pnls, |a, b| a > b),
        worst_trade_pnl: py_extreme(&pnls, |a, b| a < b),
        avg_setup_quality: mean_score(&setup),
        avg_execution_quality: mean_score(&execution),
        by_strategy: bucket_sums(&strategy_rows),
        by_day_of_week: bucket_sums(&day_rows),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed(pnl: f64, strategy: &str) -> StatsEntry {
        StatsEntry {
            pnl: Some(pnl),
            restored: false,
            strategy: Some(strategy.to_owned()),
            entry_time: Some("2026-04-06T09:30:00+05:30".to_owned()),
            setup_quality: None,
            execution_quality: None,
        }
    }

    #[test]
    fn empty_journal() {
        let s = stats(&[]);
        assert_eq!((s.total_entries, s.win_rate, s.total_pnl), (0, 0.0, 0.0));
        assert_eq!(s.best_trade_pnl, None);
    }

    #[test]
    fn exact_totals_and_buckets() {
        let entries: Vec<_> = (0..3).map(|_| closed(0.1, "")).collect();
        let s = stats(&entries);
        assert_eq!(s.by_strategy, vec![(NO_STRATEGY_KEY.to_owned(), 0.3)]);
        assert_eq!(s.by_day_of_week, vec![("Monday".to_owned(), 0.3)]);
        assert_eq!(s.total_pnl, 0.3);
        assert_eq!(s.avg_pnl, 0.1);
    }
}
