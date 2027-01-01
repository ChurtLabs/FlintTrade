//! What the person starts the agent with. The agent can't change any of it.

use flinttrade_core::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::options::{INDICES, venue};

/// The most shares one run may trade.
const MOST_SYMBOLS: usize = 20;
/// The longest plan in the person's own words.
const LONGEST_PLAN: usize = 2_000;
/// The tokens an answer gets besides those for each share.
const ANSWER_TOKENS: u32 = 100;
const TOKENS_EACH: u32 = 120;

/// What a run trades.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trades {
    /// Shares, bought and sold short.
    #[default]
    Shares,
    /// One lot of a bought call or put on an index.
    IndexOptions,
}

/// The limits and shares of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Plan {
    #[serde(skip_serializing)]
    pub mode: String,
    pub trades: Trades,
    /// The shares, or the indices whose options it buys.
    pub symbols: Vec<String>,
    /// The shares' exchange; empty for options, which each have their own.
    pub exchange: String,
    pub product: String,
    /// Shares; lots of an option.
    pub max_position_size: u64,
    #[serde(with = "number")]
    pub stop_loss_pct: Decimal,
    #[serde(with = "number")]
    pub take_profit_pct: Decimal,
    /// Below zero.
    #[serde(with = "number")]
    pub daily_stop_loss: Decimal,
    pub max_trades_per_symbol: u64,
    pub cycle_interval_sec: u64,
    /// The person's own words.
    pub entry_rationale: String,
    /// The most questions in a day.
    pub model_call_limit: u64,
    /// The longest answer in tokens; by the number of shares when not given.
    pub model_output_limit: Option<u32>,
    /// The AI model asked; the one loaded when not given.
    pub model: String,
    /// Whose model it is, and the name of that exact choice. The host sets
    /// both; they can't be asked for.
    #[serde(skip_deserializing, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(skip_deserializing, skip_serializing_if = "String::is_empty")]
    pub ai_version: String,
}

/// Written as the number the desk reads, and read exactly from it.
mod number {
    use flinttrade_core::Decimal;
    use serde::{Deserialize as _, Deserializer, Serialize as _, Serializer};
    use serde_json::Number;

    pub fn serialize<S: Serializer>(value: &Decimal, to: S) -> Result<S::Ok, S::Error> {
        match value.normalize().to_string().parse::<Number>() {
            Ok(number) => number.serialize(to),
            Err(_) => to.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Decimal, D::Error> {
        let number = Number::deserialize(from)?.to_string();
        number
            .parse()
            .or_else(|_| Decimal::from_scientific(&number))
            .map_err(serde::de::Error::custom)
    }
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            mode: "practice".to_owned(),
            trades: Trades::Shares,
            symbols: Vec::new(),
            exchange: "NSE".to_owned(),
            product: "MIS".to_owned(),
            max_position_size: 1,
            stop_loss_pct: Decimal::from(2),
            take_profit_pct: Decimal::from(4),
            daily_stop_loss: Decimal::from(-10_000),
            max_trades_per_symbol: 5,
            cycle_interval_sec: 60,
            entry_rationale: String::new(),
            model_call_limit: 500,
            model_output_limit: None,
            model: String::new(),
            provider: String::new(),
            ai_version: String::new(),
        }
    }
}

fn is_symbol(text: &str) -> bool {
    text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "&._+- ".contains(c))
}

impl Plan {
    /// The plan in `body`, checked.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in words.
    pub fn read(body: &Value) -> Result<Self, String> {
        let mut plan: Self = serde_json::from_value(body.clone())
            .map_err(|error| format!("Not started: {error}."))?;
        if plan.mode != "practice" {
            return Err("The agent trades in Practice only.".to_owned());
        }
        let mut symbols: Vec<String> = Vec::new();
        for symbol in &plan.symbols {
            let symbol = symbol.trim().to_uppercase();
            if !is_symbol(&symbol) {
                return Err(format!("{symbol:?} is not a share's symbol."));
            }
            if !symbols.contains(&symbol) {
                symbols.push(symbol);
            }
        }
        if !(1..=MOST_SYMBOLS).contains(&symbols.len()) {
            return Err(format!("Name 1 to {MOST_SYMBOLS} shares."));
        }
        plan.symbols = symbols;
        let options = plan.trades == Trades::IndexOptions;
        plan.exchange = if options {
            String::new()
        } else {
            plan.exchange.trim().to_uppercase()
        };
        plan.product = plan.product.trim().to_uppercase();
        plan.entry_rationale = plan.entry_rationale.trim().to_owned();
        plan.model = plan.model.trim().to_owned();
        let percent = |value: Decimal| value > Decimal::ZERO && value <= Decimal::ONE_HUNDRED;
        let within = |value: u64, most: u64| (1..=most).contains(&value);
        let is_index = |symbol: &String| INDICES.contains(&symbol.as_str());
        let wrong = if plan.product != "MIS" {
            "The agent trades within the day only."
        } else if options && !plan.symbols.iter().all(is_index) {
            "The agent buys options on NIFTY and SENSEX only."
        } else if options && plan.max_position_size != 1 {
            "The agent buys one lot of an option at a time."
        } else if !options && !matches!(&*plan.exchange, "NSE" | "BSE") {
            "The agent trades shares on NSE or BSE only."
        } else if !within(plan.max_position_size, 1_000_000) {
            "The most units in a position must be from 1 to 1,000,000."
        } else if !within(plan.max_trades_per_symbol, 1_000) {
            "The entries a day in one share must be from 1 to 1,000."
        } else if !percent(plan.stop_loss_pct) || !percent(plan.take_profit_pct) {
            "The stop-loss and the target must be above 0% and at most 100%."
        } else if plan.daily_stop_loss >= Decimal::ZERO {
            "The loss for the day must be below zero."
        } else if !(15..=3_600).contains(&plan.cycle_interval_sec) {
            "The time between two looks must be from 15 seconds to an hour."
        } else if !within(plan.model_call_limit, 10_000) {
            "The questions a day must be from 1 to 10,000."
        } else if plan
            .model_output_limit
            .is_some_and(|limit| !(64..=8_192).contains(&limit))
        {
            "The longest answer must be from 64 to 8,192 tokens."
        } else if plan.entry_rationale.chars().count() > LONGEST_PLAN {
            "Your plan must be under 2,000 characters."
        } else {
            return Ok(plan);
        };
        Err(wrong.to_owned())
    }

    /// The exchange `symbol` is traded on.
    pub fn venue(&self, symbol: &str) -> &str {
        match self.trades {
            Trades::Shares => &self.exchange,
            Trades::IndexOptions => venue(symbol),
        }
    }

    /// The loss it stops at for the day, above zero.
    pub fn day_loss(&self) -> Decimal {
        self.daily_stop_loss.abs()
    }

    /// The longest answer about `shares` shares, in tokens.
    pub fn output_limit(&self, shares: usize) -> u32 {
        let shares = u32::try_from(shares).unwrap_or(u32::MAX);
        self.model_output_limit
            .unwrap_or_else(|| ANSWER_TOKENS.saturating_add(TOKENS_EACH.saturating_mul(shares)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_plan_keeps_its_numbers_exactly() {
        let plan = Plan::read(&json!({
            "symbols": [" itc ", "ITC", "M&M"], "stop_loss_pct": 1.1, "daily_stop_loss": -2500.5,
        }))
        .expect("plan");
        assert_eq!(plan.symbols, ["ITC", "M&M"]);
        assert_eq!(plan.stop_loss_pct.to_string(), "1.1");
        assert_eq!(plan.day_loss().to_string(), "2500.5");
        let kept = serde_json::to_value(&plan).expect("json");
        assert_eq!(kept["stop_loss_pct"], json!(1.1));
        assert_eq!(Plan::read(&kept), Ok(plan));
    }

    #[test]
    fn options_are_bought_one_lot_at_a_time_on_two_indices_only() {
        let plan = |more: Value| {
            let mut body = json!({"trades": "index_options", "symbols": ["nifty", "SENSEX"]});
            let into = body.as_object_mut().expect("object");
            into.extend(more.as_object().expect("object").clone());
            Plan::read(&body)
        };
        let read = plan(json!({})).expect("plan");
        assert_eq!(read.venue("NIFTY"), "NFO");
        assert_eq!(read.venue("SENSEX"), "BFO");
        let kept = serde_json::to_value(&read).expect("json");
        assert_eq!(Plan::read(&kept), Ok(read));
        for wrong in [
            json!({"symbols": ["BANKNIFTY"]}),
            json!({"symbols": ["NIFTY", "ITC"]}),
            json!({"max_position_size": 2}),
            json!({"product": "NRML"}),
            json!({"trades": "index_futures"}),
        ] {
            assert!(plan(wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_plan_beyond_its_bounds_is_refused() {
        for (key, value) in [
            ("symbols", json!([])),
            ("symbols", json!(["=1+1"])),
            ("mode", json!("live")),
            ("exchange", json!("NFO")),
            ("product", json!("CNC")),
            ("max_position_size", json!(0)),
            ("stop_loss_pct", json!(0)),
            ("take_profit_pct", json!(101)),
            ("daily_stop_loss", json!(5)),
            ("cycle_interval_sec", json!(1)),
            ("model_call_limit", json!(0)),
            ("surprise", json!(1)),
        ] {
            let mut body = json!({"symbols": ["ITC"]});
            body[key] = value;
            assert!(Plan::read(&body).is_err(), "{body}");
        }
    }
}
