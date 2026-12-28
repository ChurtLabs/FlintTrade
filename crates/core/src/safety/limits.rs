//! The order limits the user sets, with FlintTrade's starting values.
//!
//! [`OrderLimits`] holds every limit that is FlintTrade's own and not an
//! exchange's or a broker's: how many lots an order may carry, how much of
//! the day's opening money may be lost, how many positions and how much
//! margin may be in use, and how often one contract may be entered. Rules
//! (freeze, lot, price range, market hours) are not here, because no setting
//! may change them.
//!
//! [`OrderLimits::change`] reads a change from JSON and refuses a value
//! outside [`FIELDS`]' range, so whatever is stored is safe to use.

use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use super::SafetyConfig;
use super::overtrading::OvertradingConfig;
use crate::orders::lots::{LotLimits, Trader};

/// FlintTrade's own limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderLimits {
    /// The most lots in one order.
    pub lots: LotLimits,
    /// A day's loss, in percent of its opening money, that pauses entries.
    pub loss_pause_pct: Decimal,
    /// A day's loss, in percent, that closes everything.
    pub loss_close_pct: Decimal,
    /// A day's loss in rupees that closes everything, when it is less than
    /// [`Self::loss_close_pct`].
    pub loss_close_rupees: Decimal,
    /// Positions open at once, counting each leg.
    pub open_positions: u32,
    /// Margin in use, in percent of the money.
    pub margin_pct: Decimal,
    /// Seconds between two entries in one contract; 0 is no wait.
    pub entry_wait_seconds: u32,
    /// Entries in one contract a day; 0 is no limit.
    pub entries_per_contract: u32,
    /// Losing trades in a row that pause entries; 0 never does.
    pub losses_in_a_row: u32,
    /// Seconds that pause lasts.
    pub losses_pause_seconds: u32,
}

/// One limit's name and the least and most it may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    /// Its name in JSON.
    pub name: &'static str,
    /// The least it may be.
    pub least: Decimal,
    /// The most it may be.
    pub most: Decimal,
    /// Whether it is a whole number.
    pub whole: bool,
}

const fn count(name: &'static str, least: i64, most: i64) -> Field {
    Field {
        name,
        least: Decimal::from_parts(least as u32, 0, 0, false, 0),
        most: Decimal::from_parts(most as u32, 0, 0, false, 0),
        whole: true,
    }
}

const fn amount(name: &'static str, least: (u32, u32), most: u32) -> Field {
    Field {
        name,
        least: Decimal::from_parts(least.0, 0, 0, false, least.1),
        most: Decimal::from_parts(most, 0, 0, false, 0),
        whole: false,
    }
}

/// Every limit, in the order a screen lists them.
pub const FIELDS: [Field; 11] = [
    count("lots_per_order", 1, 500),
    count("ai_lots_per_order", 1, 500),
    amount("loss_pause_pct", (1, 1), 50),
    amount("loss_close_pct", (1, 1), 50),
    amount("loss_close_rupees", (100, 0), 1_000_000_000),
    count("open_positions", 1, 100),
    amount("margin_pct", (1, 0), 100),
    count("entry_wait_seconds", 0, 3_600),
    count("entries_per_contract", 0, 1_000),
    count("losses_in_a_row", 0, 100),
    count("losses_pause_seconds", 0, 86_400),
];

/// Why a change was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitsError {
    /// Nothing in it, or not an object.
    Empty,
    /// It names something that is not a limit.
    Unknown(String),
    /// A value is not a number, or not a whole one where it must be.
    NotNumber(&'static str),
    /// A value is outside its range.
    OutOfRange(Field),
    /// The loss that closes everything is not above the one that pauses.
    CloseNotAbovePause,
    /// AI would be allowed more lots than the user.
    AiAboveUser,
}

impl LimitsError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Empty => "limits_empty",
            Self::Unknown(_) => "limit_unknown",
            Self::NotNumber(_) => "limit_not_number",
            Self::OutOfRange(_) => "limit_out_of_range",
            Self::CloseNotAbovePause => "loss_close_not_above_pause",
            Self::AiAboveUser => "ai_lots_above_user",
        }
    }
}

impl Default for OrderLimits {
    fn default() -> Self {
        Self::START
    }
}

fn number(value: &Value) -> Option<Decimal> {
    let text = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    text.parse()
        .ok()
        .or_else(|| Decimal::from_scientific(&text).ok())
}

impl OrderLimits {
    /// What FlintTrade starts with.
    pub const START: Self = Self {
        lots: LotLimits::START,
        loss_pause_pct: Decimal::from_parts(3, 0, 0, false, 0),
        loss_close_pct: Decimal::from_parts(5, 0, 0, false, 0),
        loss_close_rupees: Decimal::from_parts(50_000, 0, 0, false, 0),
        open_positions: 10,
        margin_pct: Decimal::from_parts(60, 0, 0, false, 0),
        entry_wait_seconds: 60,
        entries_per_contract: 10,
        losses_in_a_row: 3,
        losses_pause_seconds: 300,
    };

    fn get(&self, name: &str) -> Decimal {
        match name {
            "lots_per_order" => self.lots.of(Trader::User).into(),
            "ai_lots_per_order" => self.lots.of(Trader::Ai).into(),
            "loss_pause_pct" => self.loss_pause_pct,
            "loss_close_pct" => self.loss_close_pct,
            "loss_close_rupees" => self.loss_close_rupees,
            "open_positions" => self.open_positions.into(),
            "margin_pct" => self.margin_pct,
            "entry_wait_seconds" => self.entry_wait_seconds.into(),
            "entries_per_contract" => self.entries_per_contract.into(),
            "losses_in_a_row" => self.losses_in_a_row.into(),
            _ => self.losses_pause_seconds.into(),
        }
    }

    fn set(&mut self, name: &str, value: Decimal) {
        // In range by now, and every whole one fits.
        let whole = u32::try_from(value).unwrap_or(u32::MAX);
        match name {
            "lots_per_order" => self.lots.user = whole,
            "ai_lots_per_order" => self.lots.ai = whole,
            "loss_pause_pct" => self.loss_pause_pct = value,
            "loss_close_pct" => self.loss_close_pct = value,
            "loss_close_rupees" => self.loss_close_rupees = value,
            "open_positions" => self.open_positions = whole,
            "margin_pct" => self.margin_pct = value,
            "entry_wait_seconds" => self.entry_wait_seconds = whole,
            "entries_per_contract" => self.entries_per_contract = whole,
            "losses_in_a_row" => self.losses_in_a_row = whole,
            _ => self.losses_pause_seconds = whole,
        }
    }

    /// These limits with `changes` made to them. A limit that is not named
    /// stays as it is.
    ///
    /// # Errors
    ///
    /// The first [`LimitsError`]; nothing is changed then.
    pub fn change(&self, changes: &Map<String, Value>) -> Result<Self, LimitsError> {
        if changes.is_empty() {
            return Err(LimitsError::Empty);
        }
        if let Some(unknown) = changes
            .keys()
            .find(|name| !FIELDS.iter().any(|field| field.name == **name))
        {
            return Err(LimitsError::Unknown(unknown.clone()));
        }
        let mut changed = *self;
        for field in FIELDS {
            let Some(value) = changes.get(field.name) else {
                continue;
            };
            let value = number(value)
                .filter(|value| !field.whole || value.is_integer())
                .ok_or(LimitsError::NotNumber(field.name))?;
            if value < field.least || value > field.most {
                return Err(LimitsError::OutOfRange(field));
            }
            changed.set(field.name, value.normalize());
        }
        if changed.loss_close_pct <= changed.loss_pause_pct {
            return Err(LimitsError::CloseNotAbovePause);
        }
        if changed.lots.ai > changed.lots.user {
            return Err(LimitsError::AiAboveUser);
        }
        Ok(changed)
    }

    /// Every limit by its name: whole numbers as numbers, percentages and
    /// rupees as decimal text.
    #[must_use]
    pub fn to_json(&self) -> Map<String, Value> {
        FIELDS
            .iter()
            .map(|field| {
                let value = self.get(field.name);
                let value = if field.whole {
                    json!(u32::try_from(value).unwrap_or(u32::MAX))
                } else {
                    json!(value.normalize().to_string())
                };
                (field.name.to_owned(), value)
            })
            .collect()
    }

    /// The safety layers' settings under these limits; what is not a limit
    /// here stays as `base` has it.
    #[must_use]
    pub fn safety(&self, base: SafetyConfig) -> SafetyConfig {
        let float = |value: Decimal| f64::try_from(value).unwrap_or(0.0);
        SafetyConfig {
            max_positions: self.open_positions.into(),
            max_margin_pct: float(self.margin_pct),
            pnl_pause_pct: float(self.loss_pause_pct),
            pnl_kill_pct: float(self.loss_close_pct),
            pnl_kill_rupees: Some(self.loss_close_rupees),
            ..base
        }
    }

    /// The overtrading guard's settings under these limits.
    #[must_use]
    pub fn overtrading(&self) -> OvertradingConfig {
        OvertradingConfig {
            cooldown_seconds: self.entry_wait_seconds.into(),
            daily_trade_limit_per_symbol: self.entries_per_contract.into(),
            max_consecutive_losses: match self.losses_in_a_row {
                0 => i64::MAX,
                losses => losses.into(),
            },
            loss_pause_seconds: self.losses_pause_seconds.into(),
            ..OvertradingConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(value: Value) -> Result<OrderLimits, LimitsError> {
        OrderLimits::START.change(value.as_object().expect("object"))
    }

    #[test]
    fn it_starts_with_the_limits_that_were_agreed() {
        assert_eq!(
            Value::Object(OrderLimits::START.to_json()),
            json!({
                "lots_per_order": 5, "ai_lots_per_order": 1,
                "loss_pause_pct": "3", "loss_close_pct": "5", "loss_close_rupees": "50000",
                "open_positions": 10, "margin_pct": "60",
                "entry_wait_seconds": 60, "entries_per_contract": 10,
                "losses_in_a_row": 3, "losses_pause_seconds": 300,
            })
        );
        let same = OrderLimits::START.change(&OrderLimits::START.to_json());
        assert_eq!(same, Ok(OrderLimits::START));
    }

    #[test]
    fn a_change_keeps_what_it_does_not_name() {
        let changed = change(json!({"lots_per_order": 8, "loss_pause_pct": "2.5"})).expect("ok");
        assert_eq!((changed.lots.user, changed.lots.ai), (8, 1));
        assert_eq!(changed.loss_pause_pct, Decimal::new(25, 1));
        assert_eq!(changed.loss_close_pct, Decimal::from(5));
    }

    #[test]
    fn a_change_that_makes_no_sense_is_refused() {
        let code = |value| change(value).expect_err("refused").code();
        assert_eq!(code(json!({})), "limits_empty");
        assert_eq!(code(json!({"freeze": 9})), "limit_unknown");
        assert_eq!(code(json!({"lots_per_order": 1.5})), "limit_not_number");
        assert_eq!(code(json!({"lots_per_order": true})), "limit_not_number");
        assert_eq!(code(json!({"lots_per_order": 0})), "limit_out_of_range");
        assert_eq!(code(json!({"loss_pause_pct": 0})), "limit_out_of_range");
        assert_eq!(code(json!({"margin_pct": 101})), "limit_out_of_range");
        assert_eq!(
            code(json!({"loss_pause_pct": 5})),
            "loss_close_not_above_pause"
        );
        assert_eq!(code(json!({"ai_lots_per_order": 6})), "ai_lots_above_user");
    }

    #[test]
    fn no_losses_in_a_row_never_pauses() {
        let limits = change(json!({"losses_in_a_row": 0})).expect("ok");
        assert_eq!(limits.overtrading().max_consecutive_losses, i64::MAX);
    }
}
