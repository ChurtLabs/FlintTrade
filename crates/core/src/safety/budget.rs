//! A broker's published order budget and modification cap.
//!
//! Some brokers publish more limits than the per-second cap: Dhan takes at
//! most 10 orders a second, 250 a minute, 1,000 an hour and 7,000 a day,
//! and 25 changes to one order; Upstox takes at most 10 a second, 500 a
//! minute and 2,000 in 30 minutes. Those limits are dated rows of the order
//! rules table (`order_budget` and `modification_cap` checks, read through
//! [`crate::orders::rules`]). A broker with no budget row in force has no
//! window here; the 25 changes hold for every broker, and a
//! `modification_cap` row that only warns is read by
//! [`OrderBudget::change_note`].
//!
//! [`OrderBudget::check_and_record`] refuses a write that would go over any
//! window of a budget row, and a modify that would go over a modification
//! cap; a refused write is not counted. [`OrderBudget::record`] counts a
//! write that must never be refused, such as a cancel. This is a port of
//! `flinttrade_core.order_rules.OrderBudget`. The clock is the caller's
//! monotonic seconds, from any fixed origin; the table's date is the
//! caller's IST day.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use time::Date;

use crate::brokers::reads::pyvalue::py_strip;
use crate::orders::OrderError;
use crate::orders::rules::{self, Check, Level, Rule, RuleResult, RuleValue};

/// A day in seconds: the longest window, and how long a write is kept.
const DAY_SECONDS: Decimal = Decimal::from_parts(86_400, 0, 0, false, 0);

crate::codes::codes! {
    /// One window of a broker's order budget.
    Window, "budget window" {
        /// One second (`per_second`).
        Second => "second",
        /// One minute (`per_minute`).
        Minute => "minute",
        /// Thirty minutes (`per_30_minutes`).
        HalfHour => "30 minutes",
        /// One hour (`per_hour`).
        Hour => "hour",
        /// One day (`per_day`).
        Day => "day",
    }
}

impl Window {
    /// The row parameter that holds this window's limit.
    #[must_use]
    pub const fn parameter(self) -> &'static str {
        match self {
            Self::Second => "per_second",
            Self::Minute => "per_minute",
            Self::HalfHour => "per_30_minutes",
            Self::Hour => "per_hour",
            Self::Day => "per_day",
        }
    }

    /// The window's length in seconds.
    #[must_use]
    pub const fn seconds(self) -> u32 {
        match self {
            Self::Second => 1,
            Self::Minute => 60,
            Self::HalfHour => 1_800,
            Self::Hour => 3_600,
            Self::Day => 86_400,
        }
    }
}

/// Why a write was refused.
#[derive(Debug, Clone, PartialEq)]
pub enum BudgetRefusal {
    /// The write would go over a window of a budget row.
    WindowFull {
        /// The row that refused.
        rule: &'static Rule,
        /// The window's limit.
        limit: u64,
        /// The window.
        window: Window,
        /// Whole seconds until the oldest write in the window leaves it, at
        /// least one.
        wait_seconds: u64,
    },
    /// The modify would go over the changes allowed to one order.
    ModificationsUsed {
        /// The row that refused.
        rule: &'static Rule,
        /// Changes allowed to one order.
        limit: u64,
    },
}

impl BudgetRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::WindowFull { .. } => "order_budget_exceeded",
            Self::ModificationsUsed { .. } => "modification_cap_reached",
        }
    }

    /// The row that refused.
    #[must_use]
    pub const fn rule(&self) -> &'static Rule {
        match self {
            Self::WindowFull { rule, .. } | Self::ModificationsUsed { rule, .. } => rule,
        }
    }
}

/// The key the table scopes a broker by: stripped and lower-cased.
#[must_use]
pub fn broker_key(broker: &str) -> String {
    py_strip(broker).to_lowercase()
}

/// The rows of `check` in force on `on` for `key` or for every broker.
fn rows(check: Check, key: &str, on: Date) -> Result<Vec<&'static Rule>, OrderError> {
    Ok(rules::rules()?
        .iter()
        .filter(|row| row.check == check && row.in_force(on))
        .filter(|row| row.broker == "all" || row.broker == key)
        .collect())
}

/// Whether `stamp` is less than `window` seconds before `now` (a stamp after
/// `now`, from a clock that stepped back, is inside).
pub(crate) fn within(now: Decimal, stamp: Decimal, window: Decimal) -> bool {
    now.checked_sub(stamp)
        .map_or(stamp > now, |age| age < window)
}

fn whole(row: &'static Rule, name: &'static str) -> Result<u64, OrderError> {
    row.parameters
        .get(name)
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| OrderError::InvalidParameter {
            rule: row.id.clone(),
            name,
        })
}

/// Counts each broker's order writes, and each order's changes, against the
/// table's limits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderBudget {
    writes: BTreeMap<String, Vec<Decimal>>,
    modifications: BTreeMap<(String, String), u64>,
}

impl OrderBudget {
    /// An empty budget.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Refuses a write that would go over the broker's budget on `on`, or
    /// counts it. `modify_order_id` names the order a modify changes; an
    /// empty id is a place.
    ///
    /// # Errors
    ///
    /// [`OrderError`] when the rules table cannot be read or a row's limit
    /// is not a whole number.
    pub fn check_and_record(
        &mut self,
        broker: &str,
        now: Decimal,
        on: Date,
        modify_order_id: Option<&str>,
    ) -> Result<Option<BudgetRefusal>, OrderError> {
        let key = broker_key(broker);
        let modify = modify_order_id.filter(|id| !id.is_empty());
        let budget_rows = rows(Check::OrderBudget, &key, on)?;
        let cap_rows = if modify.is_some() {
            rows(Check::ModificationCap, &key, on)?
                .into_iter()
                .filter(|row| row.level == Level::Block)
                .collect()
        } else {
            Vec::new()
        };
        if budget_rows.is_empty() && cap_rows.is_empty() {
            return Ok(None);
        }
        let mut history = self.kept(&key, now);
        for row in budget_rows {
            // Shortest first, as declared.
            for &window in Window::ALL {
                if !row.parameters.contains_key(window.parameter()) {
                    continue;
                }
                let limit = whole(row, window.parameter())?;
                let seconds = Decimal::from(window.seconds());
                let recent: Vec<Decimal> = history
                    .iter()
                    .copied()
                    .filter(|&stamp| within(now, stamp, seconds))
                    .collect();
                if recent.len() as u64 >= limit {
                    let wait_seconds = recent
                        .iter()
                        .copied()
                        .min()
                        .and_then(|oldest| now.checked_sub(oldest))
                        .and_then(|age| seconds.checked_sub(age))
                        .and_then(|left| left.ceil().to_u64())
                        .unwrap_or(1)
                        .max(1);
                    return Ok(Some(BudgetRefusal::WindowFull {
                        rule: row,
                        limit,
                        window,
                        wait_seconds,
                    }));
                }
            }
        }
        if let Some(order_id) = modify {
            for row in cap_rows {
                let limit = whole(row, "max_modifications")?;
                let count = self
                    .modifications
                    .get(&(key.clone(), order_id.to_owned()))
                    .copied()
                    .unwrap_or(0);
                if count >= limit {
                    return Ok(Some(BudgetRefusal::ModificationsUsed { rule: row, limit }));
                }
            }
        }
        history.push(now);
        self.writes.insert(key.clone(), history);
        if let Some(order_id) = modify {
            *self
                .modifications
                .entry((key, order_id.to_owned()))
                .or_insert(0) += 1;
        }
        Ok(None)
    }

    /// Counts a write that must never be refused, such as a cancel, when
    /// the broker has a budget on `on`.
    ///
    /// # Errors
    ///
    /// [`OrderError`] when the rules table cannot be read.
    pub fn record(&mut self, broker: &str, now: Decimal, on: Date) -> Result<(), OrderError> {
        let key = broker_key(broker);
        if rows(Check::OrderBudget, &key, on)?.is_empty() {
            return Ok(());
        }
        let mut history = self.kept(&key, now);
        history.push(now);
        self.writes.insert(key, history);
        Ok(())
    }

    /// The warning that the changes to one order are building up, once a
    /// row that warns has been reached.
    ///
    /// # Errors
    ///
    /// [`OrderError`] when the rules table cannot be read or a row's limit
    /// is not a whole number.
    pub fn change_note(
        &self,
        broker: &str,
        order_id: &str,
        on: Date,
    ) -> Result<Option<RuleResult>, OrderError> {
        let key = broker_key(broker);
        let warns = rows(Check::ModificationCap, &key, on)?
            .into_iter()
            .filter(|row| row.level == Level::Warn)
            .collect::<Vec<_>>();
        let count = self
            .modifications
            .get(&(key, order_id.to_owned()))
            .copied()
            .unwrap_or(0);
        for row in warns {
            if count >= whole(row, "max_modifications")? {
                return Ok(Some(RuleResult::new(
                    row,
                    vec![(
                        "count",
                        RuleValue::Quantity(i64::try_from(count).unwrap_or(i64::MAX)),
                    )],
                )));
            }
        }
        Ok(None)
    }

    /// The broker's writes still inside a day of `now`.
    fn kept(&self, key: &str, now: Decimal) -> Vec<Decimal> {
        self.writes
            .get(key)
            .map(|stamps| {
                stamps
                    .iter()
                    .copied()
                    .filter(|&stamp| within(now, stamp, DAY_SECONDS))
                    .collect()
            })
            .unwrap_or_default()
    }
}
