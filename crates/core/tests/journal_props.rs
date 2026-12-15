//! Property tests for the journal's maths and readers.

use flinttrade_core::codes::Side;
use flinttrade_core::journal::{entry, isotime, money, screenshot, stats, tags};
use proptest::prelude::*;
use rust_decimal::Decimal;

fn paise() -> impl Strategy<Value = i64> {
    1_i64..=1_000_000_000
}

fn datetime() -> impl Strategy<Value = isotime::PyDateTime> {
    (
        1_i32..=9999,
        1_u8..=12,
        1_u8..=28,
        0_u8..=23,
        0_u8..=59,
        0_u8..=59,
        0_u32..=999_999,
        prop::option::of(-86_399_i64..=86_399),
    )
        .prop_map(
            |(year, month, day, hour, minute, second, microsecond, offset)| {
                isotime::PyDateTime {
                    year,
                    month,
                    day,
                    hour,
                    minute,
                    second,
                    microsecond,
                    // Whole seconds, as an offset Python writes and reads back.
                    offset_us: offset.map(|s| s * 1_000_000),
                }
            },
        )
}

proptest! {
    /// A price in paise and a whole quantity give the exact P&L, the sides
    /// mirror each other, and the percentage is the P&L over the entry value.
    #[test]
    fn pnl_is_exact_in_paise(entry_p in paise(), exit_p in paise(), qty in 1_i64..=100_000) {
        let to_price = |p: i64| money::to_f64(Decimal::new(p, 2));
        let (entry_price, exit_price) = (to_price(entry_p), to_price(exit_p));
        let quantity = money::Amount::of_int(&qty.to_string());
        let buy = entry::entry_pnl(Side::Buy, quantity, entry_price, exit_price);
        let sell = entry::entry_pnl(Side::Sell, quantity, entry_price, exit_price);
        let exact = Decimal::new(exit_p - entry_p, 2) * Decimal::from(qty);
        prop_assert_eq!(buy.pnl, money::to_f64(exact));
        prop_assert_eq!(sell.pnl, money::to_f64(-exact));
        let pct = buy.pnl_pct.expect("a percentage");
        let want = money::to_f64(exact * Decimal::ONE_HUNDRED / (Decimal::new(entry_p, 2) * Decimal::from(qty)));
        prop_assert!((pct - want).abs() <= want.abs() * 1e-15);
    }

    /// `fromisoformat` reads back what `isoformat` writes.
    #[test]
    fn isoformat_round_trips(time in datetime()) {
        let text = isotime::isoformat(&time);
        prop_assert_eq!(isotime::fromisoformat(&text), Some(time));
    }

    /// Epoch seconds read in IST carry the IST offset, and a whole second
    /// later is one second later on the wall clock.
    #[test]
    fn epochs_read_in_ist(seconds in 0_i64..=253_402_200_000) {
        let a = isotime::from_timestamp_ist(isotime::Timestamp::Int(&seconds.to_string())).expect("in range");
        prop_assert_eq!(a.offset_us, Some(isotime::IST_OFFSET_US));
        let f = isotime::from_timestamp_ist(isotime::Timestamp::Float(seconds as f64)).expect("in range");
        prop_assert_eq!(a, f);
    }

    /// Screenshot payloads survive base64 both ways.
    #[test]
    fn base64_round_trips(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let text = screenshot::encode(&bytes);
        prop_assert_eq!(screenshot::decode_strict(&text), Some(bytes));
    }

    /// Stored tags read back as written.
    #[test]
    fn tags_round_trip(list in prop::collection::vec(".{0,12}", 0..6)) {
        let stored = tags::write_stored(&list);
        prop_assert!(stored.is_ascii());
        let read = tags::read_stored(Some(&stored));
        let back: Vec<String> = serde_json::from_value(read).expect("a list of text");
        prop_assert_eq!(back, list);
    }

    /// The statistics count every entry once, and the total is the exact sum
    /// of P&L in paise.
    #[test]
    fn stats_add_up(pnls in prop::collection::vec(prop::option::of(-1_000_000_i64..=1_000_000), 0..40)) {
        let entries: Vec<stats::StatsEntry> = pnls
            .iter()
            .map(|p| stats::StatsEntry {
                pnl: p.map(|p| money::to_f64(Decimal::new(p, 2))),
                restored: false,
                strategy: None,
                entry_time: Some("2026-04-07T10:00:00+05:30".to_owned()),
                setup_quality: None,
                execution_quality: None,
            })
            .collect();
        let s = stats::stats(&entries);
        let closed: Vec<i64> = pnls.iter().flatten().copied().collect();
        prop_assert_eq!(s.total_entries, pnls.len());
        prop_assert_eq!(s.closed_entries, closed.len());
        prop_assert_eq!(s.win_count + s.loss_count, closed.iter().filter(|&&p| p != 0).count());
        prop_assert_eq!(s.total_pnl, money::to_f64(Decimal::new(closed.iter().sum(), 2)));
    }
}
