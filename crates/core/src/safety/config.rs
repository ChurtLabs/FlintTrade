//! The tuneable L1–L4 limits, their defaults and the rules a stored
//! configuration must meet.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde_json::{Map, Value};

use super::{daily, greeks, order, position};
use crate::brokers::reads::pyvalue::py_strip;

/// Every L1–L4 setting. [`Default`] is the engine's.
#[derive(Debug, Clone, PartialEq)]
pub struct SafetyConfig {
    /// L1: the band around the LTP, in percent (0–100).
    pub price_deviation_pct: f64,
    /// L1: single-order quantity limits by exchange code.
    pub qty_limits: BTreeMap<String, i64>,
    /// L2: open positions allowed (0 or more).
    pub max_positions: i64,
    /// L2: margin in use allowed, in percent (0–100).
    pub max_margin_pct: f64,
    /// L3: net-delta limit (0 or more).
    pub max_net_delta: f64,
    /// L3: net-vega limit (0 or more).
    pub max_net_vega: f64,
    /// L4: the pause, in percent of opening capital (above 0).
    pub pnl_pause_pct: f64,
    /// L4: the hard stop, in percent (above the pause).
    pub pnl_kill_pct: f64,
    /// L4: the hard stop in rupees, when it is reached before the percentage.
    /// Not a stored field here: [`super::limits::OrderLimits`] sets it.
    pub pnl_kill_rupees: Option<Decimal>,
    /// L1: how far past the reference a price may be in rupees, when that is
    /// wider than [`Self::price_deviation_pct`]. Not a stored field here
    /// either.
    pub price_guard_inr: Decimal,
    /// L1: whether market hours are checked.
    pub check_market_hours: bool,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            price_deviation_pct: order::DEFAULT_PRICE_DEVIATION_PCT,
            qty_limits: super::default_qty_limits(),
            max_positions: position::DEFAULT_MAX_POSITIONS,
            max_margin_pct: position::DEFAULT_MAX_MARGIN_PCT,
            max_net_delta: greeks::DEFAULT_MAX_NET_DELTA,
            max_net_vega: greeks::DEFAULT_MAX_NET_VEGA,
            pnl_pause_pct: daily::DEFAULT_PAUSE_PCT,
            pnl_kill_pct: daily::DEFAULT_KILL_PCT,
            pnl_kill_rupees: None,
            price_guard_inr: order::PRICE_GUARD_FLOOR_INR,
            check_market_hours: true,
        }
    }
}

impl SafetyConfig {
    /// These limits for an account whose money is not rupees: the limits in
    /// rupees are left out, never read as another currency, and what is a
    /// share or a percentage stays. A price guard that was in rupees alone
    /// becomes the starting percentage.
    #[must_use]
    pub fn outside_rupees(self) -> Self {
        Self {
            pnl_kill_rupees: None,
            price_guard_inr: Decimal::ZERO,
            price_deviation_pct: if self.price_deviation_pct == 0.0 {
                order::DEFAULT_PRICE_DEVIATION_PCT
            } else {
                self.price_deviation_pct
            },
            ..self
        }
    }
}

/// Why a configuration was refused. Fields are named as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// The stored value is not a JSON object.
    NotAnObject,
    /// Fields are missing or unknown; each list is sorted.
    Fields {
        /// Required fields that are absent.
        missing: Vec<String>,
        /// Fields that are not settings.
        unknown: Vec<String>,
    },
    /// A setting is not a number (a boolean is not one).
    NotNumeric(&'static str),
    /// A number is not finite or is outside its range.
    OutOfRange(&'static str),
    /// `max_positions` is not a whole number.
    MaxPositionsNotInteger,
    /// `max_positions` is negative.
    MaxPositionsNegative,
    /// The pause is not above zero, or the hard stop is not above the pause.
    PnlLimitsOrder,
    /// `check_market_hours` is not a boolean.
    CheckMarketHoursNotBoolean,
    /// `qty_limits` is not an object, or is empty.
    QtyLimitsEmpty,
    /// `qty_limits` names an empty exchange.
    QtyLimitsBlankExchange,
    /// A quantity limit is not a positive whole number.
    QtyLimitNotPositive(String),
}

impl ConfigError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotAnObject => "not_an_object",
            Self::Fields { .. } => "fields",
            Self::NotNumeric(_) => "not_numeric",
            Self::OutOfRange(_) => "out_of_range",
            Self::MaxPositionsNotInteger => "max_positions_not_integer",
            Self::MaxPositionsNegative => "max_positions_negative",
            Self::PnlLimitsOrder => "pnl_limits_order",
            Self::CheckMarketHoursNotBoolean => "check_market_hours_not_boolean",
            Self::QtyLimitsEmpty => "qty_limits_empty",
            Self::QtyLimitsBlankExchange => "qty_limits_blank_exchange",
            Self::QtyLimitNotPositive(_) => "qty_limit_not_positive",
        }
    }
}

const FIELDS: [&str; 9] = [
    "price_deviation_pct",
    "qty_limits",
    "max_positions",
    "max_margin_pct",
    "max_net_delta",
    "max_net_vega",
    "pnl_pause_pct",
    "pnl_kill_pct",
    "check_market_hours",
];

fn in_range(name: &'static str, value: f64, max: Option<f64>) -> Result<f64, ConfigError> {
    if !value.is_finite() || value < 0.0 || max.is_some_and(|max| value > max) {
        return Err(ConfigError::OutOfRange(name));
    }
    Ok(value)
}

fn number(
    fields: &Map<String, Value>,
    name: &'static str,
    max: Option<f64>,
) -> Result<f64, ConfigError> {
    let value = fields
        .get(name)
        .and_then(Value::as_f64)
        .ok_or(ConfigError::NotNumeric(name))?;
    in_range(name, value, max)
}

fn whole(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        value
            .as_u64()
            .map(|big| i64::try_from(big).unwrap_or(i64::MAX))
    })
}

fn pnl_order(pause: f64, kill: f64) -> Result<(), ConfigError> {
    if pause <= 0.0 || kill <= pause {
        return Err(ConfigError::PnlLimitsOrder);
    }
    Ok(())
}

fn qty_limit(exchange: &str, limit: Option<i64>) -> Result<(String, i64), ConfigError> {
    let exchange = py_strip(exchange).to_uppercase();
    if exchange.is_empty() {
        return Err(ConfigError::QtyLimitsBlankExchange);
    }
    match limit {
        Some(limit) if limit > 0 => Ok((exchange, limit)),
        _ => Err(ConfigError::QtyLimitNotPositive(exchange)),
    }
}

impl SafetyConfig {
    /// Reads a stored configuration: every field present and none other,
    /// each checked in the engine's order. Exchange codes are stripped and
    /// upper-cased.
    ///
    /// # Errors
    ///
    /// The first [`ConfigError`] found.
    pub fn from_json(value: &Value) -> Result<Self, ConfigError> {
        let fields = value.as_object().ok_or(ConfigError::NotAnObject)?;
        let mut missing: Vec<String> = FIELDS
            .iter()
            .filter(|name| !fields.contains_key(**name))
            .map(|name| (*name).to_owned())
            .collect();
        let mut unknown: Vec<String> = fields
            .keys()
            .filter(|name| !FIELDS.contains(&name.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() || !unknown.is_empty() {
            missing.sort();
            unknown.sort();
            return Err(ConfigError::Fields { missing, unknown });
        }

        let price_deviation_pct = number(fields, "price_deviation_pct", Some(100.0))?;
        let max_positions = fields
            .get("max_positions")
            .filter(|value| value.is_i64() || value.is_u64())
            .and_then(whole)
            .ok_or(ConfigError::MaxPositionsNotInteger)?;
        if max_positions < 0 {
            return Err(ConfigError::MaxPositionsNegative);
        }
        let max_margin_pct = number(fields, "max_margin_pct", Some(100.0))?;
        let max_net_delta = number(fields, "max_net_delta", None)?;
        let max_net_vega = number(fields, "max_net_vega", None)?;
        let pnl_pause_pct = number(fields, "pnl_pause_pct", None)?;
        let pnl_kill_pct = number(fields, "pnl_kill_pct", None)?;
        pnl_order(pnl_pause_pct, pnl_kill_pct)?;
        let check_market_hours = fields
            .get("check_market_hours")
            .and_then(Value::as_bool)
            .ok_or(ConfigError::CheckMarketHoursNotBoolean)?;
        let limits = fields
            .get("qty_limits")
            .and_then(Value::as_object)
            .filter(|limits| !limits.is_empty())
            .ok_or(ConfigError::QtyLimitsEmpty)?;
        let mut qty_limits = BTreeMap::new();
        for (exchange, limit) in limits {
            let limit = (limit.is_i64() || limit.is_u64())
                .then(|| whole(limit))
                .flatten();
            let (exchange, limit) = qty_limit(exchange, limit)?;
            qty_limits.insert(exchange, limit);
        }
        Ok(Self {
            price_deviation_pct,
            qty_limits,
            max_positions,
            max_margin_pct,
            max_net_delta,
            max_net_vega,
            pnl_pause_pct,
            pnl_kill_pct,
            pnl_kill_rupees: None,
            price_guard_inr: order::PRICE_GUARD_FLOOR_INR,
            check_market_hours,
        })
    }

    /// Checks a configuration built in code against the same rules, and
    /// returns it with exchange codes stripped and upper-cased.
    ///
    /// # Errors
    ///
    /// The first [`ConfigError`] found.
    pub fn validated(mut self) -> Result<Self, ConfigError> {
        in_range("price_deviation_pct", self.price_deviation_pct, Some(100.0))?;
        if self.max_positions < 0 {
            return Err(ConfigError::MaxPositionsNegative);
        }
        in_range("max_margin_pct", self.max_margin_pct, Some(100.0))?;
        in_range("max_net_delta", self.max_net_delta, None)?;
        in_range("max_net_vega", self.max_net_vega, None)?;
        in_range("pnl_pause_pct", self.pnl_pause_pct, None)?;
        in_range("pnl_kill_pct", self.pnl_kill_pct, None)?;
        pnl_order(self.pnl_pause_pct, self.pnl_kill_pct)?;
        if self.qty_limits.is_empty() {
            return Err(ConfigError::QtyLimitsEmpty);
        }
        let mut limits = BTreeMap::new();
        for (exchange, limit) in &self.qty_limits {
            let (exchange, limit) = qty_limit(exchange, Some(*limit))?;
            limits.insert(exchange, limit);
        }
        self.qty_limits = limits;
        Ok(self)
    }

    /// L1's settings.
    #[must_use]
    pub fn order_limits(&self) -> order::Limits {
        order::Limits {
            price_deviation_pct: self.price_deviation_pct,
            price_guard: order::PriceGuard::BadSide,
            price_guard_inr: self.price_guard_inr,
            qty_limits: self.qty_limits.clone(),
            check_market_hours: self.check_market_hours,
        }
    }

    /// L2's settings.
    #[must_use]
    pub const fn position_limits(&self) -> position::Limits {
        position::Limits {
            max_positions: self.max_positions,
            max_margin_pct: self.max_margin_pct,
        }
    }

    /// L3's settings.
    #[must_use]
    pub const fn greeks_limits(&self) -> greeks::Limits {
        greeks::Limits {
            max_net_delta: self.max_net_delta,
            max_net_vega: self.max_net_vega,
        }
    }

    /// L4's settings.
    #[must_use]
    pub const fn daily_limits(&self) -> daily::Limits {
        daily::Limits {
            pause_pct: self.pnl_pause_pct,
            kill_pct: self.pnl_kill_pct,
            kill_rupees: self.pnl_kill_rupees,
        }
    }
}
