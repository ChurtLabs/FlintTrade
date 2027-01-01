//! The day's report: what was closed, what it made or lost, and what it cost.
//!
//! It is worked out from the journal's own fills each time it is asked for,
//! so it never says anything else than the journal. Practice and the brokers
//! each have their own; their results are never added together.

use std::path::Path;

use flinttrade_automation::report::{self, Figures, RESTORED_FROM_BACKUP, Trade, difference};
use flinttrade_core::journal::money;
use flinttrade_store::broker_trades::{self, BrokerTradesDb};
use flinttrade_store::practice::{journal_fills, practice_path};
use flinttrade_view::en_in;
use serde_json::{Value, json};
use time::Date;

/// One fill, as far as the report reads it.
struct Fill {
    symbol: String,
    strategy: String,
    pnl: Option<f64>,
    /// It closed something, or may have, and its result can't be worked out.
    unclear: bool,
    fees: Option<f64>,
    /// It was made after the day's first report.
    in_the_evening: bool,
}

/// One side's day.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    /// `practice` or `live`.
    pub account: &'static str,
    /// Everything that filled, openings included.
    pub fills: usize,
    /// Those that closed something, before charges.
    pub figures: Figures,
    /// The estimated charges of every fill; `None` when one isn't known.
    pub charges: Option<f64>,
    /// The fills that closed something, or may have, with a result that can't
    /// be worked out. The day's result is not known then.
    pub unclear: usize,
    /// Something filled after the day's first report.
    pub in_the_evening: bool,
    best: Option<(String, f64)>,
    worst: Option<(String, f64)>,
}

impl Side {
    fn of(account: &'static str, fills: &[Fill]) -> Self {
        let closed: Vec<(&Fill, f64)> = fills
            .iter()
            .filter_map(|fill| Some((fill, fill.pnl?)))
            .collect();
        let trades: Vec<Trade<'_>> = closed
            .iter()
            .map(|(fill, pnl)| Trade {
                pnl: *pnl,
                strategy: Some(&fill.strategy),
            })
            .collect();
        let figures = report::build(&trades);
        let named = |at: Option<usize>| at.map(|at| (closed[at].0.symbol.clone(), closed[at].1));
        let charges: Option<Vec<f64>> = fills.iter().map(|fill| fill.fees).collect();
        Self {
            account,
            fills: fills.len(),
            best: named(figures.best),
            worst: named(figures.worst),
            charges: charges.map(|all| report::total(&all)),
            unclear: fills.iter().filter(|fill| fill.unclear).count(),
            in_the_evening: fills.iter().any(|fill| fill.in_the_evening),
            figures,
        }
    }

    /// What was made before charges, where every result is known.
    fn gross(&self) -> Option<f64> {
        (self.unclear == 0).then_some(self.figures.gross_pnl)
    }

    /// What is left after charges, where they are known.
    fn net(&self) -> Option<f64> {
        Some(difference(self.gross()?, self.charges?))
    }

    pub fn shown(&self) -> Value {
        let named = |one: &Option<(String, f64)>| {
            one.as_ref()
                .map(|(symbol, pnl)| json!({"symbol": symbol, "pnl": pnl}))
        };
        let parts = self.figures.breakdown.iter().map(|part| {
            json!({"name": part.strategy, "trades": part.total_trades,
                "won": part.winning_trades, "pnl": part.gross_pnl})
        });
        json!({
            "account": self.account,
            "fills": self.fills,
            "trades": self.figures.total_trades,
            "won": self.figures.winning_trades,
            "lost": self.figures.losing_trades,
            "unclear": self.unclear,
            "gross_pnl": self.gross(),
            "charges": self.charges,
            "net_pnl": self.net(),
            "best": named(&self.best),
            "worst": named(&self.worst),
            "parts": parts.collect::<Vec<_>>(),
        })
    }

    /// The side in one sentence.
    fn sentence(&self) -> String {
        let name = if self.account == "practice" {
            "Practice"
        } else {
            "Your brokers"
        };
        let count = |n: i64, one: &str, more: &str| {
            format!("{} {}", en_in::quantity(n), if n == 1 { one } else { more })
        };
        let trades = self.figures.total_trades;
        let fills = i64::try_from(self.fills).unwrap_or(i64::MAX);
        let filled = count(fills, "order filled", "orders filled");
        if self.unclear > 0 {
            return format!(
                "{name}: {filled}. The day's result is not known: {} of them can't be worked out.",
                en_in::quantity(i64::try_from(self.unclear).unwrap_or(i64::MAX)),
            );
        }
        if trades == 0 {
            return format!("{name}: {filled}, nothing closed yet.");
        }
        let amount = |value: f64| {
            money::exact(value).map_or_else(|| "not known".to_owned(), |v| en_in::rupees(v, 2))
        };
        let result = match (self.net(), self.charges) {
            (Some(net), Some(charges)) => {
                format!("{} after {} of charges", amount(net), amount(charges))
            }
            _ => format!("{} before charges", amount(self.figures.gross_pnl)),
        };
        format!(
            "{name}: {}, {} won, {result}.",
            count(trades, "trade closed", "trades closed"),
            en_in::quantity(self.figures.winning_trades),
        )
    }
}

/// The report of `day` from the journal of the workspace at `root`: one part
/// for each side that traded, Practice first.
///
/// # Errors
///
/// What could not be read, for the user.
pub fn of(root: &Path, day: Date) -> Result<Vec<Side>, &'static str> {
    let practice = journal_fills(&practice_path(root), day, day, None).map_err(|error| {
        eprintln!("flinttrade-host: the day's report: {error}");
        "The Practice trades can't be read."
    })?;
    // Those put back from a backup were not traded that day.
    // The times are written in UTC.
    let evening = format!("{day}T10:15:00");
    let practice: Vec<Fill> = practice
        .into_iter()
        .filter(|fill| fill.strategy != RESTORED_FROM_BACKUP)
        .map(|fill| Fill {
            symbol: fill.symbol,
            strategy: fill.strategy,
            pnl: fill.pnl,
            unclear: fill.unclear,
            fees: fill.fees_known.then_some(fill.fees),
            in_the_evening: fill.timestamp >= evening,
        })
        .collect();
    let live = BrokerTradesDb::open(&root.join(broker_trades::DB_NAME))
        .and_then(|mut db| db.journal(day, day))
        .map_err(|error| {
            eprintln!("flinttrade-host: the day's report: {error}");
            "Your brokers' trades can't be read."
        })?;
    let live: Vec<Fill> = live
        .into_iter()
        .map(|fill| Fill {
            symbol: fill.symbol,
            // No broker says which strategy a trade came from.
            strategy: fill.account,
            pnl: fill.pnl.map(money::to_f64),
            unclear: fill.unclear,
            fees: fill.fees.map(money::to_f64),
            in_the_evening: fill.timestamp >= evening,
        })
        .collect();
    Ok([("practice", practice), ("live", live)]
        .into_iter()
        .filter(|(_, fills)| !fills.is_empty())
        .map(|(account, fills)| Side::of(account, &fills))
        .collect())
}

/// What the user is told of a day on which they traded.
pub fn words(day: Date, sides: &[Side]) -> (String, String) {
    let title = format!("The report of {} is ready", en_in::day_month(day));
    let body: Vec<String> = sides.iter().map(Side::sentence).collect();
    (title, body.join(" "))
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    fn fill(symbol: &str, strategy: &str, pnl: Option<f64>, fees: Option<f64>) -> Fill {
        Fill {
            symbol: symbol.to_owned(),
            strategy: strategy.to_owned(),
            pnl,
            unclear: false,
            fees,
            in_the_evening: false,
        }
    }

    #[test]
    fn it_counts_what_was_closed_and_takes_off_every_charge() {
        let side = Side::of(
            "practice",
            &[
                fill("ITC", "Up", None, Some(10.1)),
                fill("ITC", "Up", Some(250.0), Some(10.2)),
                fill("SBIN", "manual", None, Some(5.0)),
                fill("SBIN", "manual", Some(-100.0), Some(5.0)),
            ],
        );
        let shown = side.shown();
        assert_eq!(shown["fills"], 4);
        assert_eq!((&shown["trades"], &shown["won"]), (&json!(2), &json!(1)));
        assert_eq!(shown["gross_pnl"], 150.0);
        assert_eq!(shown["charges"], 30.3);
        assert_eq!(shown["net_pnl"], 119.7);
        assert_eq!(shown["best"], json!({"symbol": "ITC", "pnl": 250.0}));
        assert_eq!(shown["worst"]["symbol"], "SBIN");
        assert_eq!(shown["parts"][0]["name"], "Up");
        let (title, body) = words(date!(2026 - 12 - 18), &[side]);
        assert!(title.contains("18"), "{title}");
        assert_eq!(
            body,
            "Practice: 2 trades closed, 1 won, ₹119.70 after ₹30.30 of charges."
        );
    }

    #[test]
    fn a_charge_that_is_not_known_is_never_counted_as_none() {
        let fills = [
            fill("ITC", "a", None, None),
            fill("ITC", "a", Some(50.0), Some(1.0)),
        ];
        let side = Side::of("live", &fills);
        assert_eq!(side.shown()["charges"], Value::Null);
        assert_eq!(side.shown()["net_pnl"], Value::Null);
        assert!(side.sentence().contains("₹50.00 before charges"));
        let open = Side::of("practice", &fills[..1]);
        assert_eq!(
            open.sentence(),
            "Practice: 1 order filled, nothing closed yet."
        );
    }

    #[test]
    fn a_close_that_cant_be_worked_out_leaves_the_result_out() {
        let fills = [
            fill("CRUDEOIL", "a", None, Some(1.0)),
            Fill {
                unclear: true,
                ..fill("CRUDEOIL", "a", None, Some(1.0))
            },
            fill("ITC", "a", Some(50.0), Some(1.0)),
        ];
        let side = Side::of("live", &fills);
        let shown = side.shown();
        assert_eq!(shown["unclear"], 1);
        assert_eq!(shown["gross_pnl"], Value::Null);
        assert_eq!(shown["net_pnl"], Value::Null);
        assert_eq!(
            side.sentence(),
            "Your brokers: 3 orders filled. The day's result is not known: 1 of them can't be \
             worked out."
        );
    }

    #[test]
    fn a_day_without_a_trade_has_no_part() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(of(dir.path(), date!(2026 - 12 - 18)), Ok(Vec::new()));
    }
}
