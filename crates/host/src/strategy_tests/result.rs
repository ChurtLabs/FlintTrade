//! What a test found, as it is shown.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::FillTime;
use flinttrade_strategy::orders::{Candle, FillReason, OrderState, OrderUpdate};
use flinttrade_strategy::plain::trades;
use flinttrade_strategy::runner::SkipReason;
use flinttrade_strategy_import::compare::{Comparison, ListedTrade, compare, our_trades};
use serde_json::{Value, json};

use super::ask::Ask;

/// The trades of a test on `candles`, and how they compare with the other
/// platform's.
pub fn of(updates: &[OrderUpdate], candles: &[Candle], fill: FillTime, ask: &Ask) -> Value {
    let ours = our_trades(updates, candles, fill);
    let reasons = trades(updates).into_iter().map(|trade| trade.exit.reason);
    let shown: Vec<Value> = ours
        .iter()
        .zip(reasons)
        .map(|(trade, reason)| {
            let mut shown = listed(trade);
            shown["exit_reason"] = json!(reason);
            shown
        })
        .collect();
    let mut refused: BTreeMap<&str, usize> = BTreeMap::new();
    let mut open = Decimal::ZERO;
    for update in updates {
        match &update.state {
            OrderState::Refused { code } => *refused.entry(code).or_default() += 1,
            OrderState::Filled(fill) if fill.reason == FillReason::Entry => open += fill.units,
            OrderState::Filled(fill) => open -= fill.units,
            OrderState::Waiting | OrderState::Cancelled => {}
        }
    }
    json!({
        "instrument": ask.instrument.to_string(),
        "candle": ask.candle.to_string(),
        "candles": candles.len(),
        "first": candles.first().map(|candle| candle.open_time),
        "last": candles.last().map(|candle| candle.open_time),
        "trades": shown,
        "open_units": open,
        "refused": refused,
        "comparison": ask.list.as_ref().map(|list| {
            let found = compare(&list.trades, &ours, candles, ask.price_step);
            compared(&found, list.still_open)
        }),
    })
}

/// Marks the trades of `result` that were opened or closed in one of the
/// candles that opened at `quiet`, in which nothing was traded: a real order
/// may not have been filled there. How many there were.
pub fn mark_without_trading(result: &mut Value, quiet: &[IstDateTime]) -> usize {
    let quiet: Vec<Value> = quiet.iter().map(|at| json!(at)).collect();
    let trades = result["trades"].as_array_mut().into_iter().flatten();
    trades
        .filter_map(|trade| {
            let is_quiet = [&trade["entry_time"], &trade["exit_time"]]
                .iter()
                .any(|&at| quiet.contains(at));
            is_quiet.then(|| trade["without_trading"] = json!(true))
        })
        .count()
}

/// How often each reason came up.
pub fn counted(reasons: &[SkipReason]) -> Value {
    let mut counts = serde_json::Map::new();
    for reason in reasons {
        if let Value::String(code) = json!(reason) {
            let count = counts.get(&code).and_then(Value::as_u64).unwrap_or(0);
            counts.insert(code, json!(count + 1));
        }
    }
    Value::Object(counts)
}

fn listed(trade: &ListedTrade) -> Value {
    json!({
        "side": trade.side,
        "units": trade.units,
        "entry_time": trade.entry_time,
        "entry_price": trade.entry_price,
        "exit_time": trade.exit_time,
        "exit_price": trade.exit_price,
    })
}

fn compared(found: &Comparison, still_open: usize) -> Value {
    let differences: Vec<Value> = found
        .differences
        .iter()
        .map(|difference| {
            json!({
                "kind": difference.kind,
                "theirs": difference.theirs.as_ref().map(listed),
                "ours": difference.ours.as_ref().map(listed),
            })
        })
        .collect();
    json!({
        "label": found.label,
        "same": found.same,
        "theirs": found.theirs,
        "ours": found.ours,
        "outside": found.outside,
        "still_open": still_open,
        "differences": differences,
        "reason": found.reason.map(|reason| reason.sentence()),
    })
}
