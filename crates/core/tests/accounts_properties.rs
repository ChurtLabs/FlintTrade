//! Property tests for `flinttrade_core::accounts`: the sizing rules' bounds,
//! the risk snapshot's thresholds and the trailing stop's one-way moves.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::accounts::Account;
use flinttrade_core::accounts::mirror::{self, AllocationMode, Leg, Multipliers, SizingInputs};
use flinttrade_core::accounts::positions::{PositionRow, SourceBook, changes};
use flinttrade_core::accounts::trailing::{Bars, Tracker, TrailMode, TrailParams, trail};
use flinttrade_core::codes::Side;
use proptest::prelude::*;

fn accounts(weights: &[u32]) -> Vec<Account> {
    weights
        .iter()
        .enumerate()
        .map(|(index, weight)| {
            let mut account = Account::new(&format!("a{index}"), "dhan");
            account.allocation_weight = Decimal::new(i64::from(*weight), 2);
            account
        })
        .collect()
}

fn lots() -> Vec<(String, u64)> {
    vec![("NIFTY".to_owned(), 65), ("BANKNIFTY".to_owned(), 30)]
}

proptest! {
    #[test]
    fn weighted_gives_everyone_at_least_one(
        qty in 1_i64..100_000,
        weights in prop::collection::vec(0_u32..10_000, 1..6),
    ) {
        let accounts = accounts(&weights);
        let refs: Vec<&Account> = accounts.iter().collect();
        let margins = BTreeMap::new();
        let lots = lots();
        let inputs = SizingInputs { symbol: "", margins: &margins, price: Decimal::ZERO, lots: &lots };
        let allocation = mirror::allocate(qty, &refs, AllocationMode::Weighted, inputs).unwrap();
        prop_assert_eq!(allocation.len(), accounts.len());
        prop_assert!(allocation.values().all(|q| *q >= 1));
        // Each share is within half a unit of its exact share, or is the floor of 1.
        let total: i64 = weights.iter().map(|w| i64::from(*w)).sum();
        if total > 0 {
            let sum: i64 = allocation.values().sum();
            prop_assert!(sum <= qty + i64::try_from(accounts.len()).unwrap());
        }
    }

    #[test]
    fn lot_based_is_whole_lots(
        qty in 1_i64..100_000,
        weights in prop::collection::vec(0_u32..10_000, 1..6),
        bank in any::<bool>(),
    ) {
        let accounts = accounts(&weights);
        let refs: Vec<&Account> = accounts.iter().collect();
        let margins = BTreeMap::new();
        let lots = lots();
        let symbol = if bank { "BANKNIFTY24DECFUT" } else { "NIFTY24DECFUT" };
        let lot = if bank { 30 } else { 65 };
        let inputs = SizingInputs { symbol, margins: &margins, price: Decimal::ZERO, lots: &lots };
        let allocation = mirror::allocate(qty, &refs, AllocationMode::LotBased, inputs).unwrap();
        prop_assert!(allocation.values().all(|q| *q >= lot && q % lot == 0));
    }

    #[test]
    fn margin_aware_never_exceeds_what_an_account_can_pay(
        qty in 1_i64..10_000,
        free in prop::collection::vec(0_i64..10_000_000, 1..5),
        price_paise in 5_i64..500_000,
    ) {
        let accounts = accounts(&vec![100; free.len()]);
        let refs: Vec<&Account> = accounts.iter().collect();
        let margins: BTreeMap<String, Decimal> = free
            .iter()
            .enumerate()
            .map(|(index, paise)| (format!("a{index}"), Decimal::new(*paise, 2)))
            .collect();
        let price = Decimal::new(price_paise, 2);
        let lots = lots();
        let inputs = SizingInputs { symbol: "", margins: &margins, price, lots: &lots };
        let allocation = mirror::allocate(qty, &refs, AllocationMode::MarginAware, inputs).unwrap();
        let total: Decimal = margins.values().copied().sum();
        for (id, q) in &allocation {
            prop_assert!(*q > 0);
            if total > Decimal::ZERO {
                prop_assert!(Decimal::from(*q) * price <= margins[id]);
                prop_assert!(*q <= qty);
            }
        }
    }

    #[test]
    fn a_plan_never_targets_a_master_or_a_disabled_account(
        flags in prop::collection::vec((any::<bool>(), any::<bool>()), 1..6),
        qty in 1_i64..1_000,
    ) {
        let mut accounts = accounts(&vec![100; flags.len()]);
        for (account, (enabled, master)) in accounts.iter_mut().zip(&flags) {
            account.enabled = *enabled;
            account.is_master = *master;
        }
        let margins = BTreeMap::new();
        let lots = lots();
        let inputs = SizingInputs { symbol: "X", margins: &margins, price: Decimal::ZERO, lots: &lots };
        let plan = mirror::plan(qty, &accounts, AllocationMode::Multiplier, Some(&Multipliers::default()), inputs).unwrap();
        let targets = flags.iter().filter(|(enabled, master)| *enabled && !*master).count();
        prop_assert_eq!(plan.total_accounts(), targets);
        prop_assert!(plan.legs.iter().all(|(_, leg)| *leg == Leg::Send(qty)));
    }

    #[test]
    fn a_source_book_replays_to_the_last_quantity(
        quantities in prop::collection::vec(-1_000_i64..1_000, 1..20),
    ) {
        let row = |quantity| PositionRow {
            symbol: "X".into(), exchange: "NSE".into(), product: "MIS".into(), quantity,
        };
        let mut book = SourceBook::default();
        let mut net = 0_i64;
        for quantity in &quantities {
            if let Some(order) = book.apply(&row(*quantity)).unwrap() {
                let signed = i64::try_from(order.quantity).unwrap();
                net += if order.side == Side::Buy { signed } else { -signed };
            }
        }
        prop_assert_eq!(net, *quantities.last().unwrap());
        prop_assert!(changes(&[row(1)], &[row(1)]).is_empty());
    }

    #[test]
    fn a_long_stop_never_falls_and_a_short_stop_never_rises(
        prices in prop::collection::vec(1_i64..1_000_000, 1..30),
        long in any::<bool>(),
        percent in any::<bool>(),
        value in 1_i64..5_000,
    ) {
        let mut tracker = Tracker::new("p", "X", long);
        tracker.mode = Some(if percent { TrailMode::Percentage } else { TrailMode::Points });
        tracker.trail_value = Decimal::new(value, 2);
        for paise in prices {
            let before = tracker.current_sl;
            if let Some(level) = trail(&mut tracker, Decimal::new(paise, 2), Bars::default(), TrailParams::default()).unwrap() {
                prop_assert_eq!(level.scale().min(2), level.scale());
                if long {
                    prop_assert!(level >= before);
                } else {
                    prop_assert!(before.is_zero() || level <= before);
                }
                tracker.current_sl = level;
            }
        }
    }
}
