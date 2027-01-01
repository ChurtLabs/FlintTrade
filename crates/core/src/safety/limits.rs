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
//!
//! They are the user's to change or, with 0, to switch off, for their own
//! orders. AI is never without one: an order of its own is held to the
//! starting value of a limit that is off ([`OrderLimits::for_trader`]), and
//! its price guard is never wider than the starting one.

use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use super::SafetyConfig;
use super::order::PRICE_GUARD_FLOOR_INR;
use super::overtrading::{OffForUser, OvertradingConfig};
use crate::orders::lots::{LotLimits, Trader};

/// FlintTrade's own limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderLimits {
    /// The most lots in one order; 0 for the user is no limit.
    pub lots: LotLimits,
    /// A day's loss, in percent of its opening money, that pauses entries;
    /// 0 never does.
    pub loss_pause_pct: Decimal,
    /// A day's loss, in percent, that closes everything; 0 never does.
    pub loss_close_pct: Decimal,
    /// A day's loss in rupees that closes everything, when it is less than
    /// [`Self::loss_close_pct`]; 0 never does.
    pub loss_close_rupees: Decimal,
    /// A day's loss in rupees over every Live account together that holds
    /// new Live orders in all of them; 0 never does.
    pub loss_all_rupees: Decimal,
    /// Positions open at once, counting each leg; 0 is no limit.
    pub open_positions: u32,
    /// Margin in use, in percent of the money; 0 is no limit.
    pub margin_pct: Decimal,
    /// Seconds between two entries in one contract; 0 is no wait.
    pub entry_wait_seconds: u32,
    /// Entries in one contract a day; 0 is no limit.
    pub entries_per_contract: u32,
    /// Losing trades in a row that pause entries; 0 never does.
    pub losses_in_a_row: u32,
    /// Seconds that pause lasts; 0 is no pause.
    pub losses_pause_seconds: u32,
    /// How far past the market a limit price may be on the side that fills
    /// badly, in percent; 0 with [`Self::price_guard_rupees`] is no guard.
    pub price_guard_pct: Decimal,
    /// The same in rupees, when that is wider.
    pub price_guard_rupees: Decimal,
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

const fn amount(name: &'static str, most: u32) -> Field {
    Field {
        name,
        least: Decimal::ZERO,
        most: Decimal::from_parts(most, 0, 0, false, 0),
        whole: false,
    }
}

/// Every limit, in the order a screen lists them.
pub const FIELDS: [Field; 14] = [
    count("lots_per_order", 0, 500),
    count("ai_lots_per_order", 1, 500),
    amount("loss_pause_pct", 50),
    amount("loss_close_pct", 50),
    amount("loss_close_rupees", 1_000_000_000),
    amount("loss_all_rupees", 1_000_000_000),
    count("open_positions", 0, 100),
    amount("margin_pct", 100),
    count("entry_wait_seconds", 0, 3_600),
    count("entries_per_contract", 0, 1_000),
    count("losses_in_a_row", 0, 100),
    count("losses_pause_seconds", 0, 86_400),
    amount("price_guard_pct", 100),
    amount("price_guard_rupees", 100_000),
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
        loss_all_rupees: Decimal::ZERO,
        open_positions: 10,
        margin_pct: Decimal::from_parts(60, 0, 0, false, 0),
        entry_wait_seconds: 60,
        entries_per_contract: 10,
        losses_in_a_row: 3,
        losses_pause_seconds: 300,
        price_guard_pct: Decimal::from_parts(5, 0, 0, false, 0),
        price_guard_rupees: PRICE_GUARD_FLOOR_INR,
    };

    fn get(&self, name: &str) -> Decimal {
        match name {
            "lots_per_order" => self.lots.of(Trader::User).into(),
            "ai_lots_per_order" => self.lots.of(Trader::Ai).into(),
            "loss_pause_pct" => self.loss_pause_pct,
            "loss_close_pct" => self.loss_close_pct,
            "loss_close_rupees" => self.loss_close_rupees,
            "loss_all_rupees" => self.loss_all_rupees,
            "open_positions" => self.open_positions.into(),
            "margin_pct" => self.margin_pct,
            "entry_wait_seconds" => self.entry_wait_seconds.into(),
            "entries_per_contract" => self.entries_per_contract.into(),
            "losses_in_a_row" => self.losses_in_a_row.into(),
            "losses_pause_seconds" => self.losses_pause_seconds.into(),
            "price_guard_pct" => self.price_guard_pct,
            _ => self.price_guard_rupees,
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
            "loss_all_rupees" => self.loss_all_rupees = value,
            "open_positions" => self.open_positions = whole,
            "margin_pct" => self.margin_pct = value,
            "entry_wait_seconds" => self.entry_wait_seconds = whole,
            "entries_per_contract" => self.entries_per_contract = whole,
            "losses_in_a_row" => self.losses_in_a_row = whole,
            "losses_pause_seconds" => self.losses_pause_seconds = whole,
            "price_guard_pct" => self.price_guard_pct = value,
            _ => self.price_guard_rupees = value,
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
        if !changed.loss_close_pct.is_zero() && changed.loss_close_pct <= changed.loss_pause_pct {
            return Err(LimitsError::CloseNotAbovePause);
        }
        if changed.lots.user != 0 && changed.lots.ai > changed.lots.user {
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

    /// The limits on an order from `trader`. The user's are these; AI's have
    /// the starting value of each that is off, and a price guard no wider
    /// than the starting one or the user's.
    #[must_use]
    pub fn for_trader(&self, trader: Trader) -> Self {
        if trader == Trader::User {
            return *self;
        }
        let mut limits = *self;
        for field in FIELDS {
            let start = Self::START.get(field.name);
            let value = self.get(field.name);
            let held = match field.name {
                // AI has a limit of its own.
                "lots_per_order" => true,
                // Half of a guard that is on can be 0.
                "price_guard_pct" | "price_guard_rupees" => self.guards_price() && value <= start,
                _ => !value.is_zero(),
            };
            if !held {
                limits.set(field.name, start);
            }
        }
        limits
    }

    const fn guards_price(&self) -> bool {
        !self.price_guard_pct.is_zero() || !self.price_guard_rupees.is_zero()
    }

    /// Whether a day's loss can pause entries.
    #[must_use]
    pub const fn pauses_on_loss(&self) -> bool {
        !self.loss_pause_pct.is_zero()
    }

    /// Whether a day's loss can close everything.
    #[must_use]
    pub const fn closes_on_loss(&self) -> bool {
        !self.loss_close_pct.is_zero() || !self.loss_close_rupees.is_zero()
    }

    /// The safety layers' settings under these limits; what is not a limit
    /// here stays as `base` has it.
    #[must_use]
    pub fn safety(&self, base: SafetyConfig) -> SafetyConfig {
        let float = |value: Decimal| f64::try_from(value).unwrap_or(0.0);
        let or_none = |value: Decimal| {
            if value.is_zero() {
                f64::INFINITY
            } else {
                float(value)
            }
        };
        SafetyConfig {
            max_positions: match self.open_positions {
                0 => i64::MAX,
                most => most.into(),
            },
            max_margin_pct: or_none(self.margin_pct),
            pnl_pause_pct: or_none(self.loss_pause_pct),
            pnl_kill_pct: or_none(self.loss_close_pct),
            pnl_kill_rupees: Some(self.loss_close_rupees),
            price_deviation_pct: if self.guards_price() {
                float(self.price_guard_pct)
            } else {
                f64::INFINITY
            },
            price_guard_inr: self.price_guard_rupees,
            ..base
        }
    }

    /// The overtrading guard's settings under these limits: AI's, and which
    /// of them the user's own entries are not held to.
    #[must_use]
    pub fn overtrading(&self) -> OvertradingConfig {
        let held = self.for_trader(Trader::Ai);
        OvertradingConfig {
            cooldown_seconds: held.entry_wait_seconds.into(),
            daily_trade_limit_per_symbol: held.entries_per_contract.into(),
            max_consecutive_losses: held.losses_in_a_row.into(),
            loss_pause_seconds: held.losses_pause_seconds.into(),
            off_for_user: OffForUser {
                wait: self.entry_wait_seconds == 0,
                count: self.entries_per_contract == 0,
                losses: self.losses_in_a_row == 0 || self.losses_pause_seconds == 0,
            },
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
                "loss_all_rupees": "0",
                "open_positions": 10, "margin_pct": "60",
                "entry_wait_seconds": 60, "entries_per_contract": 10,
                "losses_in_a_row": 3, "losses_pause_seconds": 300,
                "price_guard_pct": "5", "price_guard_rupees": "2",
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
        assert_eq!(code(json!({"lots_per_order": 501})), "limit_out_of_range");
        assert_eq!(code(json!({"loss_pause_pct": "-1"})), "limit_out_of_range");
        assert_eq!(code(json!({"ai_lots_per_order": 0})), "limit_out_of_range");
        assert_eq!(code(json!({"margin_pct": 101})), "limit_out_of_range");
        assert_eq!(
            code(json!({"loss_pause_pct": 5})),
            "loss_close_not_above_pause"
        );
        assert_eq!(code(json!({"ai_lots_per_order": 6})), "ai_lots_above_user");
    }

    #[test]
    fn ai_keeps_the_starting_value_of_a_limit_the_user_switched_off() {
        let off: Map<String, Value> = FIELDS
            .iter()
            .filter(|field| field.least.is_zero())
            .map(|field| (field.name.to_owned(), json!(0)))
            .collect();
        let limits = OrderLimits::START.change(&off).expect("ok");
        assert_eq!(limits.for_trader(Trader::User), limits);
        let mut ai = limits.for_trader(Trader::Ai);
        assert_eq!(ai.lots.user, 0);
        ai.lots.user = OrderLimits::START.lots.user;
        assert_eq!(ai, OrderLimits::START);
        assert!(!limits.pauses_on_loss() && !limits.closes_on_loss());
    }

    #[test]
    fn ai_follows_a_limit_that_is_on_but_never_a_wider_price_guard() {
        let limits = change(json!({"open_positions": 40, "price_guard_pct": 20,
            "price_guard_rupees": 1}))
        .expect("ok");
        let ai = limits.for_trader(Trader::Ai);
        assert_eq!(ai.open_positions, 40);
        assert_eq!(ai.price_guard_pct, Decimal::from(5));
        assert_eq!(ai.price_guard_rupees, Decimal::ONE);
    }

    #[test]
    fn half_a_price_guard_is_as_narrow_for_ai() {
        let limits = change(json!({"price_guard_pct": 1, "price_guard_rupees": 0})).expect("ok");
        let ai = limits.for_trader(Trader::Ai);
        assert_eq!(ai.price_guard_pct, Decimal::ONE);
        assert_eq!(ai.price_guard_rupees, Decimal::ZERO);
    }

    #[test]
    fn a_step_that_is_off_is_not_compared_with_the_other() {
        assert!(change(json!({"loss_pause_pct": 0})).is_ok());
        assert!(change(json!({"loss_close_pct": 0})).is_ok());
        assert!(change(json!({"lots_per_order": 0, "ai_lots_per_order": 9})).is_ok());
    }
}
