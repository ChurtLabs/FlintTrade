//! The sentences the routes answer with, filled from the shared order rules
//! table the way the engine fills them, so the desk shows the same words
//! whichever engine answered.

use std::sync::OnceLock;

use flinttrade_core::Decimal;
use flinttrade_core::orders::freeze::index_underlying;
use flinttrade_core::orders::rules::{MarketBand, RuleResult, RuleValue, rule_by_id, table_text};
use flinttrade_core::safety::Refusal as SafetyRefusal;
use flinttrade_core::safety::overtrading::OvertradingRefusal;
use rust_decimal::RoundingStrategy;
use serde_json::{Value, json};

fn messages() -> &'static serde_json::Map<String, Value> {
    static MESSAGES: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    MESSAGES.get_or_init(|| {
        serde_json::from_str::<Value>(table_text())
            .ok()
            .and_then(|table| table.get("messages").and_then(Value::as_object).cloned())
            .unwrap_or_default()
    })
}

/// A Practice refusal from the table (`practice_price_unavailable`,
/// `practice_no_live_price`, `practice_exit_no_live_price`) for `symbol`.
#[must_use]
pub fn practice_refusal(key: &str, symbol: &str) -> String {
    let table = messages();
    let fallback = table
        .get("practice_symbol_fallback")
        .and_then(Value::as_str)
        .unwrap_or("this symbol");
    let name = symbol.trim().to_uppercase();
    let name = if name.is_empty() {
        fallback.to_owned()
    } else {
        name
    };
    table
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("Not placed.")
        .replace("{symbol}", &name)
}

/// Rupees as the ticket writes them: no `.00`, else two places.
#[must_use]
pub fn money(value: Decimal) -> String {
    let rounded = value.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    if rounded.fract().is_zero() {
        rounded.trunc().normalize().to_string()
    } else {
        let mut two = rounded;
        two.rescale(2);
        two.to_string()
    }
}

/// Rupees without paise, grouped the Indian way.
#[must_use]
pub fn whole_rupees(value: Decimal) -> String {
    let whole = u64::try_from(value.round().abs()).unwrap_or(u64::MAX);
    format!("\u{20b9}{}", indian_quantity(whole))
}

/// Why a safety layer stopped an order, in words.
#[must_use]
pub fn safety_words(refusal: &SafetyRefusal) -> String {
    match refusal {
        SafetyRefusal::KillSwitchActive { .. } => {
            "The kill switch is on. Reset it to place new orders.".to_owned()
        }
        SafetyRefusal::DailyPnlUnavailable
        | SafetyRefusal::DailyLossLatchUnavailable
        | SafetyRefusal::DailyLossStateUnavailable => {
            "Today's loss could not be read, so no new order goes out. You can still close positions."
                .to_owned()
        }
        SafetyRefusal::DailyLossHardStop { .. } | SafetyRefusal::DailyLossHardStopActive => {
            "Today's loss reached your limit for closing everything. New orders start again tomorrow."
                .to_owned()
        }
        SafetyRefusal::DailyLossPause { .. } | SafetyRefusal::DailyLossPauseActive => {
            "Today's loss reached your daily pause. You can close positions; new orders start again tomorrow."
                .to_owned()
        }
        SafetyRefusal::ExchangeNotTradeable { exchange } => {
            format!("FlintTrade doesn't trade on {exchange}.")
        }
        SafetyRefusal::MarketClosed { exchange, .. } => {
            format!("{exchange} is closed for this order now.")
        }
        SafetyRefusal::LimitOrdersOnly { exchange } => {
            format!("{exchange} takes only limit orders now. Give a price.")
        }
        SafetyRefusal::SymbolEmpty => "The order names no contract.".to_owned(),
        SafetyRefusal::QuantityNotPositive { .. }
        | SafetyRefusal::SecondLegNotInteger
        | SafetyRefusal::SecondLegNotPositive { .. } => {
            "The quantity must be a whole number above zero.".to_owned()
        }
        SafetyRefusal::QuantityAboveLimit {
            exchange, limit, ..
        }
        | SafetyRefusal::SecondLegAboveLimit {
            exchange, limit, ..
        } => format!(
            "One order on {exchange} can have at most {} units.",
            indian_quantity(limit.unsigned_abs())
        ),
        SafetyRefusal::ValidityUnknown { validity } => {
            format!("{validity} isn't a validity FlintTrade knows.")
        }
        SafetyRefusal::PriceOutsideBand { ltp, .. } | SafetyRefusal::PriceUnbounded { ltp, .. } => {
            format!(
                "The price is too far past the last price of {}, so it could fill badly. Check it, or change the limit in Settings.",
                money(*ltp)
            )
        }
        SafetyRefusal::PositionsAtLimit { open, waiting, limit } if *waiting > 0 => format!(
            "You have {open} positions open and orders waiting to open {waiting} more, and your limit is {limit}. Close or cancel one, or change the limit in Settings."
        ),
        SafetyRefusal::PositionsAtLimit { open, limit, .. } => format!(
            "You have {open} positions open, and your limit is {limit}. Close one, or change the limit in Settings."
        ),
        SafetyRefusal::MarginAtLimit { limit_pct, .. } => format!(
            "This order would use more than {limit_pct}% of your money as margin. Use a smaller order, or change the limit in Settings."
        ),
        SafetyRefusal::NetDeltaAboveLimit { .. } | SafetyRefusal::NetVegaAboveLimit { .. } => {
            "Your positions already move too much with the market.".to_owned()
        }
    }
}

/// A wait in words, rounded up: seconds under a minute, else minutes.
fn wait(seconds: i64) -> String {
    let (count, unit) = if seconds < 60 {
        (seconds.max(1), "second")
    } else {
        ((seconds + 59) / 60, "minute")
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// Why the overtrading guard stopped an entry in `symbol`, in words.
#[must_use]
pub fn overtrading_words(refusal: OvertradingRefusal, symbol: &str) -> String {
    match refusal {
        // A win since the pause began sets the streak to zero; the pause
        // still runs its time.
        OvertradingRefusal::Paused {
            remaining_seconds, ..
        } => format!(
            "New orders are paused after several losses in a row. They start again in {}.",
            wait(remaining_seconds)
        ),
        OvertradingRefusal::Cooldown { remaining_seconds } => format!(
            "You last traded {symbol} a moment ago. Wait {}, or change the wait in Settings.",
            wait(remaining_seconds)
        ),
        OvertradingRefusal::DailyLimit { limit } => format!(
            "You have placed {limit} orders in {symbol} today, which is your limit for one contract."
        ),
        OvertradingRefusal::Unavailable => {
            "Your recent orders could not be read. You can still close positions.".to_owned()
        }
    }
}

fn band(band: MarketBand) -> String {
    match band {
        MarketBand::Rupees(amount) => format!("\u{20b9}{amount}"),
        MarketBand::Percent(amount) => format!("{amount}%"),
    }
}

/// One result as the API lists it: level, source, rule id and the filled
/// message. `broker_name` fills `{broker_name}` in the source.
#[must_use]
pub fn rule_json(result: &RuleResult, broker_name: &str) -> Value {
    let name = if broker_name.is_empty() {
        "Broker"
    } else {
        broker_name
    };
    let mut message = result.message.to_owned();
    for (key, value) in &result.values {
        let text = match value {
            RuleValue::Rupees(amount) => money(*amount),
            RuleValue::Quantity(quantity) => quantity.to_string(),
            RuleValue::Band(value) => band(*value),
            RuleValue::Parameter(text) => text.clone(),
        };
        message = message.replace(&format!("{{{key}}}"), &text);
    }
    json!({
        "level": result.level.code(),
        "source": result.source.replace("{broker_name}", name),
        "rule_id": result.rule_id,
        "message": message,
    })
}

/// The ticket line for a list of results: the first one's source, a middle
/// dot, then its message.
#[must_use]
pub fn headline(results: &[Value]) -> String {
    results.first().map_or_else(String::new, |top| {
        format!(
            "{} \u{b7} {}",
            top["source"].as_str().unwrap_or_default(),
            top["message"].as_str().unwrap_or_default()
        )
    })
}

/// The first words of a rate refusal for each action.
fn action_lead(action: &str) -> Option<&'static str> {
    match action {
        "place" => Some("Not placed."),
        "modify" => Some("Not modified."),
        "cancel" => Some("Not cancelled."),
        _ => None,
    }
}

/// The `order-rate-threshold` row as one result for `action`, with its
/// first words naming the action: `Regulation · Not placed. Limit is 10
/// orders per second per exchange. Retry in 1 second.` and the same with
/// `Not modified.` or `Not cancelled.`
#[must_use]
pub fn order_rate_result(action: &str) -> Value {
    let (level, source, message) = rule_by_id("order-rate-threshold").map_or_else(
        |_| {
            (
                "block".to_owned(),
                "Regulation".to_owned(),
                "Not placed. Limit is 10 orders per second per exchange. Retry in 1 second."
                    .to_owned(),
            )
        },
        |row| {
            let mut message = row.message.clone();
            for (key, value) in &row.parameters {
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                message = message.replace(&format!("{{{key}}}"), &text);
            }
            (row.level.code().to_owned(), row.source.clone(), message)
        },
    );
    let message = match (action_lead(action), message.split_once(". ")) {
        (Some(lead), Some((_, rest))) if !rest.is_empty() => format!("{lead} {rest}"),
        _ => message,
    };
    json!({
        "level": level,
        "source": source,
        "rule_id": "order-rate-threshold",
        "message": message,
    })
}

/// A quantity with Indian digit grouping: 1,00,000.
#[must_use]
pub fn indian_quantity(value: u64) -> String {
    let text = value.to_string();
    if text.len() <= 3 {
        return text;
    }
    let (head, tail) = text.split_at(text.len() - 3);
    let mut groups = vec![tail.to_owned()];
    let mut head = head.to_owned();
    while !head.is_empty() {
        let cut = head.len().saturating_sub(2);
        groups.push(head[cut..].to_owned());
        head.truncate(cut);
    }
    groups.reverse();
    groups.join(",")
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// The underlying a quantity refusal names: an NSE index the freeze table
/// lists, else the contract's name before its expiry, else its first word;
/// `this contract` when blank.
#[must_use]
pub fn order_symbol_label(symbol: &str) -> String {
    let text = symbol
        .to_uppercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return "this contract".to_owned();
    }
    if let Ok(Some(index)) = index_underlying(&text) {
        return index.to_owned();
    }
    let head = text.split([' ', '-']).next().unwrap_or_default();
    let chars: Vec<char> = head.chars().collect();
    for cut in 1..chars.len() {
        let name_ok = chars[..cut]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '&');
        if !name_ok {
            break;
        }
        let digits = chars
            .get(cut..cut + 2)
            .is_some_and(|two| two.iter().all(char::is_ascii_digit));
        let month: String = chars
            .get(cut + 2..cut + 5)
            .map(|m| m.iter().collect())
            .unwrap_or_default();
        if digits && MONTHS.contains(&month.as_str()) {
            return chars[..cut].iter().collect();
        }
    }
    head.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_refusals_name_their_action() {
        assert_eq!(
            headline(&[order_rate_result("place")]),
            "Regulation \u{b7} Not placed. Limit is 10 orders per second per exchange. Retry in 1 second."
        );
        assert_eq!(
            headline(&[order_rate_result("modify")]),
            "Regulation \u{b7} Not modified. Limit is 10 orders per second per exchange. Retry in 1 second."
        );
        assert_eq!(
            headline(&[order_rate_result("cancel")]),
            "Regulation \u{b7} Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second."
        );
    }

    #[test]
    fn quantities_group_the_indian_way() {
        assert_eq!(indian_quantity(600), "600");
        assert_eq!(indian_quantity(1_800), "1,800");
        assert_eq!(indian_quantity(100_000), "1,00,000");
        assert_eq!(indian_quantity(12_345_678), "1,23,45,678");
    }

    #[test]
    fn the_label_is_the_underlying() {
        assert_eq!(order_symbol_label("NIFTY24DEC24500CE"), "NIFTY");
        assert_eq!(order_symbol_label("RELIANCE26JANFUT"), "RELIANCE");
        assert_eq!(order_symbol_label(""), "this contract");
        assert_eq!(order_symbol_label("M&M"), "M&M");
    }

    #[test]
    fn practice_refusals_come_from_the_table() {
        assert_eq!(
            practice_refusal("practice_price_unavailable", "infy"),
            "No live price for INFY. Market orders need a live price from a connected broker."
        );
        assert_eq!(
            practice_refusal("practice_exit_no_live_price", ""),
            "No live price for this symbol. Use a limit exit."
        );
    }
}
