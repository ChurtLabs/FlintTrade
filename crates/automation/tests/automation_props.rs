//! Property tests for flinttrade-automation: the report's figures, the run
//! ledger, the trigger-argument filter and the amounts in the texts.

use proptest::prelude::*;
use rust_decimal::Decimal;

use flinttrade_automation::jobs::{self, CRON_FIELDS};
use flinttrade_automation::message;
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

    #[test]
    fn history_keeps_the_last_entries(len in 0_usize..200, max in -10_i64..120) {
        let from = jobs::history_keep_from(len, max);
        prop_assert!(from <= len);
        if max > 0 {
            prop_assert_eq!(len - from, len.min(usize::try_from(max).unwrap()));
        }
        if max == 0 {
            prop_assert_eq!(from, 0);
        }
    }

    #[test]
    fn a_run_counts_once(runs in 0_i64..1_000_000, errors in 0_i64..1_000, ok: bool, secs in 0.0_f64..10_000.0) {
        let ledger = jobs::record_run(runs, errors, 0, 50, ok, secs).unwrap();
        prop_assert_eq!(ledger.run_count, runs + 1);
        prop_assert_eq!(ledger.error_count, errors + i64::from(!ok));
        prop_assert!((ledger.duration_seconds - secs).abs() <= 0.0005 + f64::EPSILON * secs);
        prop_assert_eq!(ledger.keep_from, 0);
    }

    #[test]
    fn cron_fields_are_a_subset(keys in prop::collection::vec(prop_oneof![
        Just(Some("hour")), Just(Some("minute")), Just(Some("day_of_week")), Just(Some("timezone")),
        Just(Some("jitter")), Just(Some("start_date")), Just(None),
    ], 0..6), ist: bool) {
        match jobs::ist_cron_fields(&keys, ist) {
            None => prop_assert!(!ist || keys.iter().any(|k| !matches!(k, Some(f) if *f == "timezone" || CRON_FIELDS.contains(f)))),
            Some(fields) => {
                prop_assert!(ist);
                prop_assert!(fields.iter().all(|f| CRON_FIELDS.contains(f)));
                prop_assert_eq!(fields.len(), keys.iter().filter(|k| **k != Some("timezone")).count());
            }
        }
    }

    #[test]
    fn amounts_read_back(p in -10_000_000_000_i64..10_000_000_000) {
        let value = rupees(p);
        let text = message::amount(value);
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        let whole: i64 = digits.parse().unwrap();
        let rounded = Decimal::new(p, 2)
            .round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
        prop_assert_eq!(Decimal::from(whole), rounded.abs());
        if rounded.is_zero() {
            prop_assert_eq!(text.as_str(), "0");
        } else {
            prop_assert_eq!(text.starts_with('-'), p < 0);
            prop_assert_eq!(text.starts_with('+'), p > 0);
        }
        // Indian grouping: the last group has three digits, the others two.
        let body = text.trim_start_matches(['+', '-']);
        let groups: Vec<&str> = body.split(',').collect();
        prop_assert!(groups.last().unwrap().len() <= 3);
        if groups.len() > 1 {
            prop_assert_eq!(groups.last().unwrap().len(), 3);
            prop_assert!(groups[1..groups.len() - 1].iter().all(|g| g.len() == 2));
            prop_assert!((1..=2).contains(&groups[0].len()));
        }
    }
}
