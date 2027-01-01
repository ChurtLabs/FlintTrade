//! Whole Pine scripts, converted and run on 3,250 made-up 15-minute candles,
//! against the trades PineWASM makes from the same script. Neither is
//! TradingView itself.

mod common;

use common::{candles, options, our_trades, their_trades};
use flinttrade_strategy_import::pine;

/// Checks every trade but the first `skip`. PineWASM does not run versions
/// before 5, so its trades come from the same rules written in version 6, kept beside
/// them as `.v6`.
fn same(source: &str, theirs: &str, skip: usize) {
    let import = pine::convert(source, &options());
    let report = &import.report;
    assert!(report.can_start(), "{report:#?}");
    let candles = candles();
    // Parts closed at one price may be listed in either order.
    let in_order = |mut trades: Vec<common::Row>| {
        trades.sort_by(|a, b| (a.2, a.0, &a.3, &a.4).cmp(&(b.2, b.0, &b.3, &b.4)));
        trades
    };
    let expected = in_order(their_trades(theirs));
    let found = in_order(our_trades(&import, &candles));
    let code = flinttrade_strategy::code::write(import.strategy.as_ref().unwrap());
    assert!(expected.len() > skip + 5, "only {} trades", expected.len());
    for (index, (found, expected)) in found.iter().zip(&expected[skip..]).enumerate() {
        assert_eq!(found, expected, "trade {index}\n{code}");
    }
    assert_eq!(
        found.len(),
        expected.len() - skip,
        "number of trades\n{code}"
    );
}

macro_rules! same_trades {
    ($($name:ident),+ $(,)?) => {
        $(#[test]
        fn $name() {
            let source = include_str!(concat!("pine/", stringify!($name), ".pine"));
            same(source, stringify!($name), 0);
        })+
    };
}

same_trades!(
    averages,
    bracket,
    breakout_stops,
    chosen_side,
    day_orders,
    drawdown,
    earlier_value,
    ema_cross,
    equity_size,
    extremes,
    ladder,
    larger_candles,
    limit_adds,
    linked_entries,
    list_changes,
    list_functions,
    list_levels,
    list_loops,
    lost_days,
    loop_steps,
    loops,
    more_oscillators,
    one_side,
    opening_range,
    oscillators,
    own_functions,
    own_objects,
    own_types,
    partial_exits,
    plain_orders,
    past_results,
    percent_exits,
    pivots,
    risk_size,
    same_close,
    sessions,
    statistics,
    trail,
    trail_ticks,
    trend_state,
    volume_flow,
    while_loops,
    yesterday,
);

/// TradingView's Supertrend starts pointing down and FlintTrade's points up,
/// so Pine takes one trade more when it first turns.
#[test]
fn supertrend_after_its_first_trade() {
    let source = include_str!("pine/supertrend.pine");
    same(source, "supertrend", 1);
}

/// PineWASM smooths ADX over the first length; Pine's manual says the second,
/// so its trades come from the manual's own formula, kept as `.long`.
#[test]
fn adx_smoothing() {
    let source = include_str!("pine/adx_smoothing.pine");
    same(source, "adx_smoothing.long", 0);
}

#[test]
fn version_two() {
    let source = include_str!("pine/version_two.pine");
    same(source, "version_two.v6", 0);
}

#[test]
fn version_four() {
    let source = include_str!("pine/version_four.pine");
    same(source, "version_four.v6", 0);
}

/// Before version 6 a period that is not whole was cut to one.
#[test]
fn half_periods() {
    let source = include_str!("pine/hull.pine");
    same(source, "hull.v6", 0);
}

/// PineWASM reads no Heikin Ashi candles, so its trades come from their
/// formula written out.
#[test]
fn heikin_ashi_candles() {
    let source = include_str!("pine/heikin_ashi.pine");
    same(source, "heikin_ashi.v6", 0);
}
