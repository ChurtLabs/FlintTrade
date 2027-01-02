//! Property tests for the day's report figures.

use proptest::prelude::*;
use rust_decimal::Decimal;

use flinttrade_automation::report::{self, RESTORED_FROM_BACKUP, Trade};

/// Amounts in paise, as the trade store's P&L usually is.
fn paise() -> impl Strategy<Value = i64> {
    -100_000_000_i64..100_000_000
}

fn strategy_label() -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        Just(None),
        Just(Some("")),
        Just(Some("EMA")),
        Just(Some("RSI")),
        Just(Some("Breakout")),
        Just(Some(RESTORED_FROM_BACKUP)),
    ]
}

#[allow(clippy::cast_precision_loss)]
fn rupees(p: i64) -> f64 {
    // The float nearest the amount, as the store holds it.
    format!("{}", Decimal::new(p, 2)).parse().expect("float")
}

proptest! {
    #[test]
    fn totals_in_paise_are_exact(amounts in prop::collection::vec(paise(), 0..60)) {
        let floats: Vec<f64> = amounts.iter().map(|p| rupees(*p)).collect();
        let exact: i64 = amounts.iter().sum();
        let want = rupees(exact);
        prop_assert_eq!(report::total(&floats).to_bits(), want.to_bits());
    }

    #[test]
    fn figures_hang_together(
        trades in prop::collection::vec((paise(), strategy_label()), 1..50),
    ) {
        let read: Vec<Trade<'_>> = trades
            .iter()
            .map(|(p, s)| Trade { pnl: rupees(*p), strategy: *s })
            .collect();
        let figures = report::build(&read);
        let scored = read.iter().filter(|t| !t.restored()).count();
        prop_assert_eq!(figures.total_trades, i64::try_from(scored).unwrap());
        prop_assert_eq!(figures.winning_trades + figures.losing_trades, figures.total_trades);

        // Best and worst are of every trade, restored fills included, and the first such.
        let best = figures.best.unwrap();
        let worst = figures.worst.unwrap();
        prop_assert!(read.iter().all(|t| t.pnl <= read[best].pnl));
        prop_assert!(read.iter().all(|t| t.pnl >= read[worst].pnl));
        prop_assert!(read[..best].iter().all(|t| t.pnl < read[best].pnl));
        prop_assert!(read[..worst].iter().all(|t| t.pnl > read[worst].pnl));

        // The gross total counts every trade; the breakdown only the scored ones.
        let all: i64 = trades.iter().map(|(p, _)| p).sum();
        prop_assert_eq!(figures.gross_pnl.to_bits(), rupees(all).to_bits());
        let counted: i64 = figures.breakdown.iter().map(|s| s.total_trades).sum();
        prop_assert_eq!(counted, figures.total_trades);
        prop_assert!(figures.breakdown.iter().all(|s| s.strategy != RESTORED_FROM_BACKUP));
        prop_assert!(figures.breakdown.windows(2).all(|w| w[0].net_pnl >= w[1].net_pnl));
        prop_assert!(figures.breakdown.iter().all(|s| !s.strategy.is_empty()));
    }

    #[test]
    fn win_rate_is_a_percentage(total in 1_i64..1_000_000, share in 0.0_f64..=1.0) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let winning = ((total as f64) * share) as i64;
        let rate = report::win_rate(winning, total);
        prop_assert!((0.0..=100.0).contains(&rate));
        prop_assert_eq!(report::win_rate(winning, 0).to_bits(), 0.0_f64.to_bits());
    }
}
