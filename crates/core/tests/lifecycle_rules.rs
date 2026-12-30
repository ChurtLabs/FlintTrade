//! The lifecycle ledger's rules for unknown broker outcomes
//! (`docs/ORDER_SAFETY.md`, Unknown Broker Outcomes): one test per rule.

use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::lifecycle::{
    Decision, DispatchIntent, DispatchState, FieldValue, LifecycleError, LifecycleLedger,
    ObservedOrder, OrderIntent, ResolutionOutcome, ResolutionStatus, RouterClearReceipt,
};
use time::macros::{date, time};

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn at(seconds: i64) -> IstDateTime {
    IstDateTime::from_offset(
        IstDateTime::new(date!(2026 - 12 - 21), time!(10:30)).as_offset()
            + time::Duration::seconds(seconds),
    )
}

fn item(symbol: &str) -> OrderIntent {
    OrderIntent {
        symbol: symbol.to_owned(),
        exchange: "NSE".to_owned(),
        product: "MIS".to_owned(),
        action: "BUY".to_owned(),
        price_type: "LIMIT".to_owned(),
        variety: "regular".to_owned(),
        validity: "DAY".to_owned(),
        strategy: String::new(),
        quantity: d("10"),
        price: d("2500"),
        trigger_price: Decimal::ZERO,
    }
}

fn observed(id: &str, intent: &OrderIntent, status: &str) -> ObservedOrder {
    ObservedOrder {
        broker_order_id: id.to_owned(),
        symbol: Some(intent.symbol.clone()),
        exchange: Some(intent.exchange.clone()),
        product: Some(intent.product.clone()),
        action: Some(intent.action.clone()),
        price_type: Some(intent.price_type.clone()),
        variety: Some(intent.variety.clone()),
        validity: Some(intent.validity.clone()),
        strategy: Some(intent.strategy.clone()),
        quantity: Some(intent.quantity),
        price: Some(intent.price),
        trigger_price: Some(intent.trigger_price),
        status: status.to_owned(),
    }
}

/// A ledger with one attempt of `intent`, invoked at 0 s and unknown at 1 s.
fn unknown(intent: DispatchIntent) -> (LifecycleLedger, String) {
    let mut ledger = LifecycleLedger::new();
    let id = ledger.prepare_dispatch(intent, false, at(0)).unwrap();
    ledger.mark_invoked(&id, at(0)).unwrap();
    ledger
        .mark_outcome_unknown(&id, "ack_invalid", at(1))
        .unwrap();
    (ledger, id)
}

fn placement(items: Vec<OrderIntent>, operation: &str) -> DispatchIntent {
    DispatchIntent {
        adapter_id: "upstox".to_owned(),
        account_id: "A1".to_owned(),
        operation: operation.to_owned(),
        items,
        ..DispatchIntent::default()
    }
}

fn decision(attempt_id: &str, outcome: ResolutionOutcome, ids: &[&str]) -> Decision {
    Decision {
        attempt_id: attempt_id.to_owned(),
        adapter_id: "upstox".to_owned(),
        account_id: "A1".to_owned(),
        business_date: date!(2026 - 12 - 21),
        outcome,
        broker_order_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        broker_order_item_indexes: Vec::new(),
        not_applied_item_indexes: Vec::new(),
        actor_type: "user".to_owned(),
        actor_id: "operator".to_owned(),
        note: "checked at the broker".to_owned(),
        required_generation: None,
    }
}

fn evidence(error: Result<impl std::fmt::Debug, LifecycleError>) -> &'static str {
    error.unwrap_err().code()
}

const AUDIT: &str = "audit-receipt-1";
/// The account every attempt here is on.
const HERE: &str = "upstox:A1";

fn audit_ok(reference: &str, _resolution: &str, _digest: &str) -> bool {
    reference == AUDIT
}

// ---------------------------------------------------------------------------
// Row 43 and 46: unknown outcomes block, a crash after the call is unknown
// ---------------------------------------------------------------------------

#[test]
fn an_unknown_outcome_blocks_ordinary_writes_until_its_decision_is_committed() {
    let (ledger, _) = unknown(placement(vec![item("RELIANCE")], "place_order"));
    assert_eq!(
        ledger.assert_write_ready(HERE),
        Err(LifecycleError::OutcomeUnresolved)
    );
    let mut critical = LifecycleLedger::new();
    critical.mark_health_critical("acknowledgement_not_recorded");
    assert_eq!(
        evidence(critical.assert_write_ready(HERE)),
        "lifecycle_critical"
    );
}

#[test]
fn a_crash_after_adapter_entry_is_marked_outcome_unknown() {
    let mut ledger = LifecycleLedger::new();
    let prepared = ledger
        .prepare_dispatch(placement(vec![item("TCS")], "place_order"), false, at(0))
        .unwrap();
    let invoked = ledger
        .prepare_dispatch(placement(vec![item("INFY")], "place_order"), false, at(0))
        .unwrap();
    ledger.mark_invoked(&invoked, at(0)).unwrap();

    assert_eq!(
        ledger.recover_after_restart(at(5)),
        std::slice::from_ref(&invoked)
    );
    let before = ledger.attempt(&prepared).unwrap();
    assert_eq!(before.state, DispatchState::FailedBeforeInvoke);
    assert_eq!(before.error_kind, "process_restart_before_invoke");
    let after = ledger.attempt(&invoked).unwrap();
    assert_eq!(after.state, DispatchState::OutcomeUnknown);
    assert_eq!(after.error_kind, "process_restart_after_invoke");
    assert!(ledger.assert_write_ready(HERE).is_err());
}

// ---------------------------------------------------------------------------
// Row 44: the operator's decision against a fresh selector snapshot
// ---------------------------------------------------------------------------

#[test]
fn snapshots_only_move_forward_and_keep_every_observation() {
    let mut ledger = LifecycleLedger::new();
    let order = observed("B1", &item("RELIANCE"), "OPEN");
    assert_eq!(
        ledger.record_snapshot("upstox", "A1", std::slice::from_ref(&order), at(10)),
        Ok(1)
    );
    // The same snapshot again is the same generation.
    assert_eq!(
        ledger.record_snapshot("upstox", "A1", std::slice::from_ref(&order), at(10)),
        Ok(1)
    );
    // Same time, other content: refused.
    assert_eq!(
        evidence(ledger.record_snapshot("upstox", "A1", &[], at(10))),
        "snapshot_conflict"
    );
    // Older: refused.
    assert_eq!(
        evidence(ledger.record_snapshot("upstox", "A1", &[], at(9))),
        "snapshot_stale"
    );
    // An order id twice: refused.
    assert_eq!(
        evidence(ledger.record_snapshot("upstox", "A1", &[order.clone(), order], at(11))),
        "snapshot_invalid"
    );
    assert_eq!(ledger.record_snapshot("upstox", "A1", &[], at(12)), Ok(2));
    assert_eq!(ledger.latest_generation("upstox", "A1"), Some(2));
    assert_eq!(ledger.latest_generation("upstox", "A2"), None);
}

#[test]
fn a_decision_needs_its_exact_selector_and_a_snapshot_after_the_unknown_outcome() {
    let intent = item("RELIANCE");
    let (mut ledger, id) = unknown(placement(vec![intent.clone()], "place_order"));
    // A snapshot from the moment the outcome became unknown is not fresh.
    ledger
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(1))
        .unwrap();
    let applied = decision(&id, ResolutionOutcome::Applied, &["B1"]);
    assert_eq!(
        evidence(ledger.prepare_resolution(&applied)),
        "decision_snapshot_not_fresh"
    );
    // The selector and date must be typed exactly.
    let mut wrong = applied.clone();
    wrong.account_id = "A2".to_owned();
    assert_eq!(
        evidence(ledger.prepare_resolution(&wrong)),
        "decision_selector_mismatch"
    );
    let mut wrong = applied.clone();
    wrong.business_date = date!(2026 - 12 - 22);
    assert_eq!(
        evidence(ledger.prepare_resolution(&wrong)),
        "decision_selector_mismatch"
    );

    ledger
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(20))
        .unwrap();
    let pending = ledger.prepare_resolution(&applied).unwrap();
    assert_eq!(pending.status, ResolutionStatus::PendingAudit);
    assert_eq!(pending.snapshot_generation, 2);
    // A pending decision does not unblock anything.
    assert!(ledger.assert_write_ready(HERE).is_err());

    // A retry needs a newer forced generation; the earlier one is archived.
    assert_eq!(
        evidence(ledger.prepare_resolution(&applied)),
        "decision_needs_newer_generation"
    );
    ledger
        .record_snapshot(
            "upstox",
            "A1",
            &[observed("B1", &intent, "COMPLETE")],
            at(30),
        )
        .unwrap();
    let mut retry = applied;
    retry.required_generation = Some(3);
    let newer = ledger.prepare_resolution(&retry).unwrap();
    assert_ne!(newer.resolution_id, pending.resolution_id);
    assert_eq!(ledger.archived_resolutions().len(), 1);
}

#[test]
fn an_attempt_that_is_not_unknown_takes_no_decision() {
    let mut ledger = LifecycleLedger::new();
    let id = ledger
        .prepare_dispatch(
            placement(vec![item("RELIANCE")], "place_order"),
            false,
            at(0),
        )
        .unwrap();
    ledger.mark_invoked(&id, at(0)).unwrap();
    ledger.acknowledge(&id, &["B1".to_owned()], at(1)).unwrap();
    assert_eq!(
        evidence(ledger.prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &["B1"]))),
        "decision_not_awaited"
    );
}

// ---------------------------------------------------------------------------
// Row 45: evidence
// ---------------------------------------------------------------------------

#[test]
fn an_applied_placement_needs_a_matching_order_first_seen_after_the_call() {
    let intent = item("RELIANCE");
    let applied = |id: &str| decision(id, ResolutionOutcome::Applied, &["B1"]);

    // Seen before the call: it could be another order.
    let (mut ledger, id) = unknown(placement(vec![intent.clone()], "place_order"));
    let mut ledger_before = ledger.clone();
    ledger_before
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(-5))
        .unwrap();
    ledger_before
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(20))
        .unwrap();
    assert_eq!(
        evidence(ledger_before.prepare_resolution(&applied(&id))),
        "decision_evidence_insufficient"
    );

    // A material field that differs, is missing, or reads UNKNOWN.
    let mut differs = observed("B1", &intent, "OPEN");
    differs.price = Some(d("2501"));
    let mut missing = observed("B1", &intent, "OPEN");
    missing.validity = None;
    let mut marker = observed("B1", &intent, "OPEN");
    marker.variety = Some("UNKNOWN".to_owned());
    for (seconds, row) in [(20, differs), (21, missing), (22, marker)] {
        ledger
            .record_snapshot("upstox", "A1", &[row], at(seconds))
            .unwrap();
        assert_eq!(
            evidence(ledger.prepare_resolution(&applied(&id))),
            "decision_evidence_insufficient"
        );
    }
    // The id must be in the fresh snapshot.
    ledger.record_snapshot("upstox", "A1", &[], at(23)).unwrap();
    assert!(ledger.prepare_resolution(&applied(&id)).is_err());

    ledger
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(24))
        .unwrap();
    assert!(ledger.prepare_resolution(&applied(&id)).is_ok());

    // An applied placement needs exactly one id; not applied none.
    let (ledger2, id2) = unknown(placement(vec![intent], "place_order"));
    let mut ledger2 = ledger2;
    assert_eq!(
        evidence(ledger2.prepare_resolution(&decision(&id2, ResolutionOutcome::Applied, &[]))),
        "decision_invalid"
    );
    assert_eq!(
        evidence(ledger2.prepare_resolution(&decision(
            &id2,
            ResolutionOutcome::NotApplied,
            &["B1"]
        ))),
        "decision_invalid"
    );
}

#[test]
fn not_applied_conflicts_with_any_matching_order_seen_since_the_call() {
    let intent = item("RELIANCE");
    let (mut ledger, id) = unknown(placement(vec![intent.clone()], "place_order"));
    // A matching order was seen once after the call, then vanished: the
    // earlier observation still counts.
    ledger
        .record_snapshot(
            "upstox",
            "A1",
            &[observed("B7", &intent, "COMPLETE")],
            at(10),
        )
        .unwrap();
    ledger.record_snapshot("upstox", "A1", &[], at(20)).unwrap();
    let not_applied = decision(&id, ResolutionOutcome::NotApplied, &[]);
    assert_eq!(
        evidence(ledger.prepare_resolution(&not_applied)),
        "decision_evidence_insufficient"
    );

    // With no such order it may be confirmed not applied, with a note.
    let (mut clean, id) = unknown(placement(vec![intent], "place_order"));
    clean.record_snapshot("upstox", "A1", &[], at(20)).unwrap();
    let mut no_note = decision(&id, ResolutionOutcome::NotApplied, &[]);
    no_note.note = String::new();
    assert_eq!(
        evidence(clean.prepare_resolution(&no_note)),
        "decision_invalid"
    );
    assert!(
        clean
            .prepare_resolution(&decision(&id, ResolutionOutcome::NotApplied, &[]))
            .is_ok()
    );
}

#[test]
fn basket_ids_are_bound_to_child_indexes_that_partition_every_child() {
    let children = vec![item("RELIANCE"), item("TCS"), item("INFY")];
    let (mut ledger, id) = unknown(placement(children.clone(), "place_multi_order"));
    ledger
        .record_snapshot(
            "upstox",
            "A1",
            &[
                observed("B1", &children[0], "OPEN"),
                observed("B3", &children[2], "OPEN"),
            ],
            at(20),
        )
        .unwrap();
    let mut partial = decision(&id, ResolutionOutcome::Partial, &["B3", "B1"]);
    // Ids without indexes, or indexes that leave a child out or repeat one.
    assert_eq!(
        evidence(ledger.prepare_resolution(&partial)),
        "decision_invalid"
    );
    partial.broker_order_item_indexes = vec![2, 0];
    assert_eq!(
        evidence(ledger.prepare_resolution(&partial)),
        "decision_invalid"
    );
    partial.not_applied_item_indexes = vec![1, 2];
    assert_eq!(
        evidence(ledger.prepare_resolution(&partial)),
        "decision_invalid"
    );
    // An id bound to the wrong child does not match its intent.
    partial.broker_order_item_indexes = vec![0, 2];
    partial.not_applied_item_indexes = vec![1];
    assert_eq!(
        evidence(ledger.prepare_resolution(&partial)),
        "decision_evidence_insufficient"
    );
    // Bound right: kept, in child order.
    partial.broker_order_item_indexes = vec![2, 0];
    let kept = ledger.prepare_resolution(&partial).unwrap();
    assert_eq!(kept.decision.broker_order_item_indexes, [0, 2]);
    assert_eq!(kept.decision.broker_order_ids, ["B1", "B3"]);

    // Partial is only for a basket.
    let (mut single, id) = unknown(placement(vec![item("RELIANCE")], "place_order"));
    single.record_snapshot("upstox", "A1", &[], at(20)).unwrap();
    assert_eq!(
        evidence(single.prepare_resolution(&decision(&id, ResolutionOutcome::Partial, &[]))),
        "decision_invalid"
    );
}

fn target_intent(operation: &str) -> DispatchIntent {
    DispatchIntent {
        adapter_id: "upstox".to_owned(),
        account_id: "A1".to_owned(),
        operation: operation.to_owned(),
        target_order_id: Some("B1".to_owned()),
        ..DispatchIntent::default()
    }
}

#[test]
fn a_cancel_is_proven_by_the_fresh_orders_status() {
    let row = |status: &str| observed("B1", &item("RELIANCE"), status);
    for (status, outcome, ok) in [
        ("CANCELLED", ResolutionOutcome::Applied, true),
        ("OPEN", ResolutionOutcome::Applied, false),
        ("OPEN", ResolutionOutcome::NotApplied, true),
        ("PARTIALLY_FILLED", ResolutionOutcome::NotApplied, true),
        ("CANCEL_PENDING", ResolutionOutcome::Applied, false),
        ("CANCEL_PENDING", ResolutionOutcome::NotApplied, false),
        ("COMPLETE", ResolutionOutcome::NotApplied, false),
    ] {
        let (mut ledger, id) = unknown(target_intent("cancel_order"));
        ledger
            .record_snapshot("upstox", "A1", &[row(status)], at(20))
            .unwrap();
        let result = ledger.prepare_resolution(&decision(&id, outcome, &[]));
        assert_eq!(result.is_ok(), ok, "{status} {outcome:?}");
    }
    // The target missing from the snapshot stays blocked.
    let (mut ledger, id) = unknown(target_intent("cancel_order"));
    ledger.record_snapshot("upstox", "A1", &[], at(20)).unwrap();
    assert!(
        ledger
            .prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &[]))
            .is_err()
    );
}

#[test]
fn a_modify_is_proven_by_its_requested_fields_and_a_mixed_state_stays_blocked() {
    let mut intent = target_intent("modify_order");
    intent
        .modify_requested
        .insert("price".to_owned(), FieldValue::Number(d("2490")));
    intent
        .modify_requested
        .insert("quantity".to_owned(), FieldValue::Number(d("20")));
    intent
        .modify_baseline
        .insert("price".to_owned(), FieldValue::Number(d("2500")));
    intent
        .modify_baseline
        .insert("quantity".to_owned(), FieldValue::Number(d("10")));
    let row = |price: &str, quantity: &str| {
        let mut order = observed("B1", &item("RELIANCE"), "OPEN");
        order.price = Some(d(price));
        order.quantity = Some(d(quantity));
        order
    };
    for (observed_row, outcome, ok) in [
        (row("2490", "20"), ResolutionOutcome::Applied, true),
        (row("2500", "10"), ResolutionOutcome::NotApplied, true),
        (row("2490", "10"), ResolutionOutcome::Applied, false),
        (row("2490", "10"), ResolutionOutcome::NotApplied, false),
        (row("2480", "20"), ResolutionOutcome::Applied, false),
    ] {
        let (mut ledger, id) = unknown(intent.clone());
        ledger
            .record_snapshot("upstox", "A1", &[observed_row], at(20))
            .unwrap();
        assert_eq!(
            ledger
                .prepare_resolution(&decision(&id, outcome, &[]))
                .is_ok(),
            ok
        );
    }
    // A modify takes no broker ids.
    let (mut ledger, id) = unknown(intent);
    ledger
        .record_snapshot("upstox", "A1", &[row("2490", "20")], at(20))
        .unwrap();
    assert_eq!(
        evidence(ledger.prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &["B1"]))),
        "decision_invalid"
    );
}

#[test]
fn an_operation_without_recovery_evidence_stays_blocked() {
    let (mut ledger, id) = unknown(target_intent("convert_position"));
    ledger.record_snapshot("upstox", "A1", &[], at(20)).unwrap();
    assert_eq!(
        evidence(ledger.prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &[]))),
        "decision_evidence_insufficient"
    );
}

// ---------------------------------------------------------------------------
// Row 46: audit, router clear, commit
// ---------------------------------------------------------------------------

#[test]
fn a_decision_is_audited_then_cleared_by_the_router_then_committed() {
    let intent = item("RELIANCE");
    let (mut ledger, id) = unknown(placement(vec![intent.clone()], "place_order"));
    ledger
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(20))
        .unwrap();
    let pending = ledger
        .prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &["B1"]))
        .unwrap();
    let rid = pending.resolution_id.clone();

    // No router clear before audit.
    assert_eq!(ledger.pending_router_clear(&id), None);
    // A receipt that does not verify finalises nothing.
    assert_eq!(
        evidence(ledger.finalize_resolution(&rid, "forged", &audit_ok)),
        "audit_receipt_invalid"
    );
    let finalised = ledger.finalize_resolution(&rid, AUDIT, &audit_ok).unwrap();
    assert_eq!(finalised.status, ResolutionStatus::PendingRouterClear);
    assert_eq!(
        ledger.attempt(&id).unwrap().state,
        DispatchState::ConfirmedApplied
    );
    // Still blocked until the router clears it.
    assert!(ledger.assert_write_ready(HERE).is_err());
    assert_eq!(
        ledger.pending_router_clear(&id),
        Some((rid.clone(), "upstox:A1".to_owned()))
    );

    let receipt = RouterClearReceipt {
        receipt_id: "r1".to_owned(),
        resolution_id: rid.clone(),
        attempt_id: id.clone(),
        selector: "upstox:A1".to_owned(),
        router_generation: "router-7".to_owned(),
    };
    // A receipt the router does not stand by, or for another selector.
    assert_eq!(
        evidence(ledger.complete_resolution(&rid, &receipt, &audit_ok, &|_| false)),
        "router_clear_invalid"
    );
    let mut other = receipt.clone();
    other.selector = "upstox:A2".to_owned();
    assert_eq!(
        evidence(ledger.complete_resolution(&rid, &other, &audit_ok, &|_| true)),
        "router_clear_invalid"
    );
    // A stale binding: the snapshot it rests on must still be the same.
    let committed = ledger
        .complete_resolution(&rid, &receipt, &audit_ok, &|_| true)
        .unwrap();
    assert_eq!(committed.status, ResolutionStatus::Committed);
    assert_eq!(committed.router_generation.as_deref(), Some("router-7"));
    assert_eq!(ledger.assert_write_ready(HERE), Ok(()));

    // The same decision again answers the committed one; another conflicts.
    assert_eq!(
        ledger
            .prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &["B1"]))
            .unwrap()
            .status,
        ResolutionStatus::Committed
    );
    assert_eq!(
        evidence(ledger.prepare_resolution(&decision(&id, ResolutionOutcome::NotApplied, &[]))),
        "decision_conflict"
    );
}

#[test]
fn finalising_checks_the_evidence_again() {
    let intent = item("RELIANCE");
    let (mut ledger, id) = unknown(placement(vec![intent.clone()], "place_order"));
    ledger
        .record_snapshot("upstox", "A1", &[observed("B1", &intent, "OPEN")], at(20))
        .unwrap();
    let pending = ledger
        .prepare_resolution(&decision(&id, ResolutionOutcome::Applied, &["B1"]))
        .unwrap();
    // A newer snapshot does not change the generation the decision is bound
    // to, and the evidence there still holds.
    ledger.record_snapshot("upstox", "A1", &[], at(25)).unwrap();
    assert!(
        ledger
            .finalize_resolution(&pending.resolution_id, AUDIT, &audit_ok)
            .is_ok()
    );
}

#[test]
fn a_person_ends_an_unknown_order_only_on_the_orders_they_saw() {
    let intent = item("NIFTY29DEC2624500CE");
    let (mut ledger, attempt) = unknown(placement(vec![intent.clone()], "place_order"));
    let selector = ledger.attempt(&attempt).expect("kept").selector();
    let mut piece = observed("71", &intent, "OPEN");
    piece.quantity = Some(intent.quantity / d("2"));
    piece.product = Some("NRML".to_owned());
    let mut other_side = observed("72", &intent, "OPEN");
    other_side.action = Some("SELL".to_owned());
    let mut unnamed = observed("73", &intent, "REJECTED");
    unnamed.symbol = None;
    let book = [piece, other_side, unnamed];
    let shown: Vec<&str> = ledger
        .may_be(ledger.attempt(&attempt).expect("kept"), &book)
        .iter()
        .map(|order| order.broker_order_id.as_str())
        .collect();
    assert_eq!(shown, ["71", "73"], "a contract not named may be it");

    let saw = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let both = saw(&["73", "71"]);
    let later = at(1_000);
    let mut settle = |seen: &[String], found, when| {
        ledger.settle(&attempt, &selector, (seen, found), (&book, when))
    };
    assert_eq!(settle(&both, None, at(1)), Err(LifecycleError::TooSoon));
    let changed = Err(LifecycleError::OrdersChanged);
    assert_eq!(settle(&saw(&["71"]), None, later), changed);
    assert_eq!(settle(&[], None, later), changed);
    assert!(matches!(
        settle(&both, Some("72"), later),
        Err(LifecycleError::DecisionInvalid(_))
    ));
    let ended = settle(&both, Some("71"), later).expect("settled");
    assert_eq!(ended.intent.items, [intent]);
    assert!(ledger.assert_write_ready(&selector).is_ok());
    assert!(ledger.attempt(&attempt).is_none());
}

#[test]
fn a_person_is_shown_the_order_a_cancel_was_for_and_no_known_one() {
    let intent = item("NIFTY29DEC2624500CE");
    let (mut ledger, attempt) = unknown(target_intent("cancel_order"));
    let target = ledger.attempt(&attempt).expect("kept");
    let id = target.intent.target_order_id.clone().expect("target");
    let book = [
        observed(&id, &intent, "OPEN"),
        observed("other", &intent, "OPEN"),
    ];
    assert_eq!(ledger.may_be(target, &book), [&book[0]]);

    // One whose write was answered is not taken for one that was not.
    let answered = ledger
        .prepare_dispatch(
            placement(vec![intent.clone()], "place_order"),
            false,
            at(20),
        )
        .expect("prepared");
    ledger.mark_invoked(&answered, at(20)).expect("invoked");
    ledger
        .acknowledge(&answered, &["other".to_owned()], at(21))
        .expect("answered");
    let lost = ledger
        .prepare_dispatch(placement(vec![intent], "place_order"), false, at(22))
        .expect("prepared");
    let lost = ledger.attempt(&lost).expect("kept");
    assert_eq!(ledger.may_be(lost, &book), [&book[0]]);
}
