//! Practice's options after their expiry day, through the engine.

mod support;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::PracticeStatus;
use flinttrade_engine::settlement::FinalLevel;
use support::*;
use time::macros::{date, time};

const INDEX: &str = "NSE_INDEX|Nifty 50";

/// An engine whose Practice account bought 65 of [`NIFTY_CALL`] at ₹118, on
/// 21 December 2026.
fn holding_the_call() -> (flinttrade_engine::Engine, Shared) {
    let (engine, world) = engine();
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &call_buy(65)));
    assert!(answer.status.is_success(), "{:?}", answer.body);
    engine.on_tick("NFO", NIFTY_CALL, d("118"), open_market());
    assert_eq!(net(&engine), 65);
    (engine, world)
}

fn net(engine: &flinttrade_engine::Engine) -> i64 {
    engine.with_state(|state| state.practice.book.positions[0].net_qty)
}

#[test]
fn an_option_settles_by_itself_the_day_after_it_expires() {
    let (engine, world) = holding_the_call();
    world.with(|w| {
        w.closes.insert(INDEX.to_owned(), d("24700"));
        w.now = Some(IstDateTime::new(date!(2026 - 12 - 29), time!(16:00)));
    });
    assert!(engine.settle_practice_expiry().settled.is_empty());
    assert_eq!(world.with(|w| w.close_asks.len()), 0, "not expired yet");

    world.with(|w| w.now = Some(IstDateTime::new(date!(2026 - 12 - 30), time!(0:05))));
    let done = engine.settle_practice_expiry();
    assert_eq!(done.settled[0].value, d("200"));
    assert_eq!(
        world.with(|w| w.close_asks.clone()),
        [(INDEX.to_owned(), date!(2026 - 12 - 29))]
    );
    assert_eq!(net(&engine), 0);
    engine.with_state(|state| {
        let trade = state.practice.book.trades.last().expect("trade");
        assert_eq!(trade.charges.total(), d("19.50"), "0.15% of 200 x 65");
    });
    assert!(engine.settle_practice_expiry().settled.is_empty(), "once");
}

#[test]
fn an_option_waits_for_the_closing_price() {
    let (engine, world) = holding_the_call();
    world.with(|w| w.now = Some(IstDateTime::new(date!(2026 - 12 - 30), time!(0:05))));
    assert_eq!(engine.settle_practice_expiry().needs_price, ["NIFTY"]);
    assert_eq!(net(&engine), 65);
    world.with(|w| w.closes.insert(INDEX.to_owned(), d("24000")));
    let done = engine.settle_practice_expiry();
    assert_eq!(done.settled[0].value, d("0"));
    assert_eq!(net(&engine), 0);
}

#[test]
fn an_order_resting_past_the_expiry_is_cancelled() {
    let (engine, world) = engine();
    let _ = engine.handle(&post(PLACE, Some(&practice_token()), &call_buy(65)));
    world.with(|w| w.now = Some(IstDateTime::new(date!(2026 - 12 - 30), time!(0:05))));
    assert_eq!(engine.settle_practice_expiry().cancelled, [1]);
    engine.with_state(|state| {
        let order = state.practice.book.order(1).expect("order");
        assert_eq!(order.status, PracticeStatus::Cancelled);
    });
}

#[test]
fn the_exchanges_own_final_level_comes_before_the_close() {
    let (engine, world) = holding_the_call();
    world.with(|w| {
        w.closes.insert(INDEX.to_owned(), d("24700"));
        w.final_level = Some(FinalLevel::Later);
        w.now = Some(IstDateTime::new(date!(2026 - 12 - 30), time!(0:05)));
    });
    // Not out yet: the close does not stand in for it.
    assert!(engine.settle_practice_expiry().settled.is_empty());
    assert_eq!(world.with(|w| w.close_asks.len()), 0);
    assert_eq!(net(&engine), 65);
    world.with(|w| w.final_level = Some(FinalLevel::Known(d("24650.5"))));
    let done = engine.settle_practice_expiry();
    assert_eq!(done.settled[0].value, d("150.5"));
    assert_eq!(world.with(|w| w.close_asks.len()), 0);
}
