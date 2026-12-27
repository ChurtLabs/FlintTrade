//! Upstox's published order budget, and the changes one order may take with
//! any broker, from the rows of the order rules table.

use flinttrade_core::Decimal;
use flinttrade_core::safety::budget::{BudgetRefusal, OrderBudget, Window};
use time::macros::date;

const TODAY: time::Date = date!(2026 - 12 - 28);

fn place(budget: &mut OrderBudget, broker: &str, now: Decimal) -> Option<BudgetRefusal> {
    budget
        .check_and_record(broker, now, TODAY, None)
        .expect("rules")
}

fn change(budget: &mut OrderBudget, broker: &str, now: u32) -> Option<BudgetRefusal> {
    budget
        .check_and_record(broker, Decimal::from(now), TODAY, Some("A1"))
        .expect("rules")
}

#[test]
fn upstox_takes_five_hundred_orders_a_minute() {
    let mut budget = OrderBudget::new();
    for i in 0..500_u32 {
        assert_eq!(
            place(&mut budget, "upstox", Decimal::new(i64::from(i) * 105, 3)),
            None,
            "{i}"
        );
    }
    match place(&mut budget, "upstox", Decimal::from(55)) {
        Some(BudgetRefusal::WindowFull {
            rule,
            limit,
            window,
            wait_seconds,
        }) => {
            assert_eq!(rule.id, "upstox-order-rate-limits");
            assert_eq!((limit, window, wait_seconds), (500, Window::Minute, 5));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn upstox_takes_two_thousand_orders_in_thirty_minutes() {
    let mut budget = OrderBudget::new();
    for i in 0..2_000_u32 {
        assert_eq!(
            place(&mut budget, "upstox", Decimal::new(i64::from(i) * 8, 1)),
            None,
            "{i}"
        );
    }
    match place(&mut budget, "upstox", Decimal::from(1_700)) {
        Some(BudgetRefusal::WindowFull {
            limit,
            window,
            wait_seconds,
            ..
        }) => assert_eq!(
            (limit, window.code(), wait_seconds),
            (2_000, "30 minutes", 100)
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(place(&mut budget, "upstox", Decimal::from(1_801)), None);
}

#[test]
fn every_broker_stops_at_twenty_five_changes_and_warns_from_the_twentieth() {
    for broker in ["upstox", "kotakneo", "dhan"] {
        let mut budget = OrderBudget::new();
        for i in 1..=25_u32 {
            assert_eq!(change(&mut budget, broker, i), None, "{broker} {i}");
            let note = budget.change_note(broker, "A1", TODAY).expect("rules");
            assert_eq!(note.is_some(), i >= 20, "{broker} {i}");
        }
        let refused = change(&mut budget, broker, 26).expect("refused");
        assert_eq!(refused.code(), "modification_cap_reached", "{broker}");
        assert_eq!(budget.change_note(broker, "B2", TODAY), Ok(None));
    }
}
