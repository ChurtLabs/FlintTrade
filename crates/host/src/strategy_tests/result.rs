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
        "comparison": compared_with(&ours, candles, ask),
    })
}

/// How the trades of `updates` compare with the other platform's.
pub fn comparison(updates: &[OrderUpdate], candles: &[Candle], fill: FillTime, ask: &Ask) -> Value {
    compared_with(&our_trades(updates, candles, fill), candles, ask)
}

fn compared_with(ours: &[ListedTrade], candles: &[Candle], ask: &Ask) -> Value {
    ask.list.as_ref().map_or(Value::Null, |list| {
        let found = compare(&list.trades, ours, candles, ask.price_step);
        compared(&found, list.still_open)
    })
}

/// Marks the trades of `result` that were opened or closed in one of the
/// candles that opened at `quiet`, in which nothing was traded: a real order
/// may not have been filled there.
pub fn mark_without_trading(result: &mut Value, quiet: &[IstDateTime]) {
    let quiet: Vec<Value> = quiet.iter().map(|at| json!(at)).collect();
    let trades = result["trades"].as_array_mut().into_iter().flatten();
    for trade in trades {
        let times = [&trade["entry_time"], &trade["exit_time"]];
        if times.iter().any(|&at| quiet.contains(at)) {
            trade["without_trading"] = json!(true);
        }
    }
}

/// How many trades have such a mark.
pub fn count_without_trading(result: &Value) -> usize {
    let trades = result["trades"].as_array().into_iter().flatten();
    trades
        .filter(|trade| trade["without_trading"] == true)
        .count()
}

/// Says which symbol the trades of `result` were in.
pub fn name(result: &mut Value, symbol: &str) {
    for trade in result["trades"].as_array_mut().into_iter().flatten() {
        trade["symbol"] = json!(symbol);
    }
}

/// Adds what a script did in another symbol to `result`.
pub fn add(result: &mut Value, its: &Value) {
    let decimal = |value: &Value| serde_json::from_value::<Decimal>(value.clone()).ok();
    if let (Some(open), Some(more)) = (decimal(&result["open_units"]), decimal(&its["open_units"]))
    {
        result["open_units"] = json!(open + more);
    }
    for (code, more) in its["refused"].as_object().into_iter().flatten() {
        let before = result["refused"][code].as_u64().unwrap_or(0);
        result["refused"][code] = json!(before + more.as_u64().unwrap_or(0));
    }
    let (Some(trades), Some(more)) = (result["trades"].as_array_mut(), its["trades"].as_array())
    else {
        return;
    };
    trades.extend(more.iter().cloned());
    // All are in India's time, so their text sorts as they do.
    trades.sort_by(|a, b| a["exit_time"].as_str().cmp(&b["exit_time"].as_str()));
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
