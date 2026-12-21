//! The per-account risk book: daily P&L, margin in use, open positions and
//! a trade's potential loss, against each account's limits.
//!
//! The Python's `RiskManager`, `RiskConfig` and `AccountRiskState`. Its
//! alerts are codes with the values they were decided on; the Python's
//! sentences are worded by the UI.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

/// One account's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RiskConfig {
    /// The daily loss, in rupees, that pauses the account (default 50,000).
    pub max_loss_daily: Decimal,
    /// The combined daily loss over every account (default 2,00,000).
    pub max_loss_combined: Decimal,
    /// How many open positions it may hold (default 10).
    pub max_positions: i64,
    /// Margin use, in percent, that warns (default 70).
    pub margin_warn_pct: Decimal,
    /// Margin use, in percent, that blocks new orders (default 90).
    pub margin_block_pct: Decimal,
    /// The most a single trade may stand to lose (default 25,000).
    pub max_single_trade_loss: Decimal,
}

impl Default for RiskConfig {
    fn default() -> Self {
        Self {
            max_loss_daily: Decimal::new(50_000, 0),
            max_loss_combined: Decimal::new(200_000, 0),
            max_positions: 10,
            margin_warn_pct: Decimal::new(70, 0),
            margin_block_pct: Decimal::new(90, 0),
            max_single_trade_loss: Decimal::new(25_000, 0),
        }
    }
}

/// An account's risk status, least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// Within every limit.
    Ok,
    /// Margin use past the warning level, or the position limit reached.
    Warning,
    /// Margin use past the blocking level.
    Critical,
    /// Paused: the daily loss limit was reached, or the operator paused it.
    Paused,
}

impl Status {
    /// The stable code, as the Python's status.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warning => "WARNING",
            Self::Critical => "CRITICAL",
            Self::Paused => "PAUSED",
        }
    }
}

/// One alert on an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alert {
    /// The daily loss limit was reached: P&L and the limit.
    DailyLossPaused {
        /// Today's P&L.
        pnl: Decimal,
        /// The daily loss limit.
        limit: Decimal,
    },
    /// Margin use at or past the blocking level.
    MarginCritical {
        /// Margin use, in percent.
        utilisation: Decimal,
        /// The blocking level.
        limit: Decimal,
    },
    /// Margin use at or past the warning level.
    MarginWarning {
        /// Margin use, in percent.
        utilisation: Decimal,
        /// The warning level.
        limit: Decimal,
    },
    /// The open-position limit reached.
    PositionLimit {
        /// Open positions.
        count: i64,
        /// The limit.
        limit: i64,
    },
    /// The operator paused the account.
    ManuallyPaused,
}

impl Alert {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::DailyLossPaused { .. } => "daily_loss_paused",
            Self::MarginCritical { .. } => "margin_critical",
            Self::MarginWarning { .. } => "margin_warning",
            Self::PositionLimit { .. } => "position_limit",
            Self::ManuallyPaused => "manually_paused",
        }
    }

    /// Whether it is one of the pause alerts a resume clears.
    #[must_use]
    pub const fn is_pause(&self) -> bool {
        matches!(self, Self::DailyLossPaused { .. } | Self::ManuallyPaused)
    }
}

/// One account's risk state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRisk {
    /// Its status.
    pub status: Status,
    /// Today's P&L.
    pub daily_pnl: Decimal,
    /// Open positions.
    pub position_count: i64,
    /// Margin use, in percent.
    pub margin_utilisation_pct: Decimal,
    /// Trades today.
    pub trade_count: u64,
    /// Of which won (P&L above zero).
    pub winning_trades: u64,
    /// Of which did not (P&L zero or below).
    pub losing_trades: u64,
    /// Its alerts, in the order they were raised.
    pub alerts: Vec<Alert>,
}

impl Default for AccountRisk {
    fn default() -> Self {
        Self {
            status: Status::Ok,
            daily_pnl: Decimal::ZERO,
            position_count: 0,
            margin_utilisation_pct: Decimal::ZERO,
            trade_count: 0,
            winning_trades: 0,
            losing_trades: 0,
            alerts: Vec::new(),
        }
    }
}

impl AccountRisk {
    /// Winning trades as a percentage of all trades (0 with none), as the
    /// Python's float arithmetic gives it.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn win_rate(&self) -> f64 {
        if self.trade_count == 0 {
            return 0.0;
        }
        (self.winning_trades as f64 / self.trade_count as f64) * 100.0
    }
}

/// Why an order is refused for an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The account is paused.
    Paused,
    /// Margin use is at or past the blocking level.
    MarginBlocked {
        /// Margin use, in percent.
        utilisation: Decimal,
        /// The blocking level.
        limit: Decimal,
    },
    /// The open-position limit is reached.
    PositionLimit {
        /// Open positions.
        count: i64,
        /// The limit.
        limit: i64,
    },
    /// The trade could lose more than one trade may.
    TradeLoss {
        /// What it could lose.
        potential: Decimal,
        /// The limit.
        limit: Decimal,
    },
}

impl Refusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Paused => "account_paused",
            Self::MarginBlocked { .. } => "margin_blocked",
            Self::PositionLimit { .. } => "position_limit",
            Self::TradeLoss { .. } => "trade_loss_limit",
        }
    }

    /// The status the refusal reports.
    #[must_use]
    pub const fn status(&self) -> Status {
        match self {
            Self::Paused => Status::Paused,
            Self::MarginBlocked { .. } => Status::Critical,
            Self::PositionLimit { .. } | Self::TradeLoss { .. } => Status::Warning,
        }
    }
}

/// The verdict on an order for one account: allowed with the account's
/// status, or refused.
pub type Check = Result<Status, Refusal>;

/// Every account's limits and risk state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RiskBook {
    default_config: RiskConfig,
    configs: BTreeMap<String, RiskConfig>,
    states: BTreeMap<String, AccountRisk>,
}

impl RiskBook {
    /// A book whose accounts use `default_config` unless given their own.
    #[must_use]
    pub fn new(default_config: RiskConfig) -> Self {
        Self {
            default_config,
            configs: BTreeMap::new(),
            states: BTreeMap::new(),
        }
    }

    /// Gives an account its own limits.
    pub fn set_config(&mut self, account_id: &str, config: RiskConfig) {
        self.configs.insert(account_id.to_owned(), config);
    }

    /// An account's limits.
    #[must_use]
    pub fn config(&self, account_id: &str) -> RiskConfig {
        self.configs
            .get(account_id)
            .copied()
            .unwrap_or(self.default_config)
    }

    /// An account's state, made fresh the first time it is asked for.
    pub fn state(&mut self, account_id: &str) -> &AccountRisk {
        self.state_mut(account_id)
    }

    /// The accounts the book holds a state for.
    #[must_use]
    pub fn states(&self) -> &BTreeMap<String, AccountRisk> {
        &self.states
    }

    fn state_mut(&mut self, account_id: &str) -> &mut AccountRisk {
        self.states.entry(account_id.to_owned()).or_default()
    }

    /// Sets today's P&L and re-evaluates the account.
    pub fn update_pnl(&mut self, account_id: &str, daily_pnl: Decimal) {
        self.state_mut(account_id).daily_pnl = daily_pnl;
        self.evaluate(account_id);
    }

    /// Sets the open-position count and re-evaluates the account.
    pub fn update_positions(&mut self, account_id: &str, position_count: i64) {
        self.state_mut(account_id).position_count = position_count;
        self.evaluate(account_id);
    }

    /// Sets margin use and re-evaluates the account.
    pub fn update_margin(&mut self, account_id: &str, utilisation_pct: Decimal) {
        self.state_mut(account_id).margin_utilisation_pct = utilisation_pct;
        self.evaluate(account_id);
    }

    /// Counts a finished trade: a win when its P&L is above zero.
    pub fn record_trade(&mut self, account_id: &str, pnl: Decimal) {
        let state = self.state_mut(account_id);
        state.trade_count += 1;
        if pnl > Decimal::ZERO {
            state.winning_trades += 1;
        } else {
            state.losing_trades += 1;
        }
    }

    /// The Python's `_evaluate_risk`. The alerts are rebuilt. A daily loss
    /// at the limit pauses the account and nothing else is checked. Margin
    /// use sets Critical or Warning; the position limit raises the status to
    /// at least Warning, from whatever it was. With no alert the account is
    /// Ok again; otherwise a status the checks did not set is kept.
    fn evaluate(&mut self, account_id: &str) {
        let config = self.config(account_id);
        let state = self.state_mut(account_id);
        state.alerts.clear();
        if state.daily_pnl <= -config.max_loss_daily {
            state.status = Status::Paused;
            state.alerts.push(Alert::DailyLossPaused {
                pnl: state.daily_pnl,
                limit: config.max_loss_daily,
            });
            return;
        }
        let margin = state.margin_utilisation_pct;
        if margin >= config.margin_block_pct {
            state.status = Status::Critical;
            state.alerts.push(Alert::MarginCritical {
                utilisation: margin,
                limit: config.margin_block_pct,
            });
        } else if margin >= config.margin_warn_pct {
            state.status = Status::Warning;
            state.alerts.push(Alert::MarginWarning {
                utilisation: margin,
                limit: config.margin_warn_pct,
            });
        }
        if state.position_count >= config.max_positions {
            state.status = state.status.max(Status::Warning);
            state.alerts.push(Alert::PositionLimit {
                count: state.position_count,
                limit: config.max_positions,
            });
        }
        if state.alerts.is_empty() {
            state.status = Status::Ok;
        }
    }

    /// Whether an order may go to the account: refused while it is paused,
    /// while margin use is at the blocking level, at the position limit, or
    /// when the trade could lose more than one trade may; in that order.
    ///
    /// # Errors
    ///
    /// The first [`Refusal`] that applies.
    pub fn check_order(&mut self, account_id: &str, trade_loss_potential: Decimal) -> Check {
        let config = self.config(account_id);
        let state = self.state_mut(account_id);
        if state.status == Status::Paused {
            return Err(Refusal::Paused);
        }
        if state.margin_utilisation_pct >= config.margin_block_pct {
            return Err(Refusal::MarginBlocked {
                utilisation: state.margin_utilisation_pct,
                limit: config.margin_block_pct,
            });
        }
        if state.position_count >= config.max_positions {
            return Err(Refusal::PositionLimit {
                count: state.position_count,
                limit: config.max_positions,
            });
        }
        if trade_loss_potential > config.max_single_trade_loss {
            return Err(Refusal::TradeLoss {
                potential: trade_loss_potential,
                limit: config.max_single_trade_loss,
            });
        }
        Ok(state.status)
    }

    /// Today's P&L over every account the book holds.
    #[must_use]
    pub fn combined_daily_pnl(&self) -> Decimal {
        self.states.values().fold(Decimal::ZERO, |total, state| {
            total.saturating_add(state.daily_pnl)
        })
    }

    /// Whether the combined loss is within `limit`: the combined P&L must
    /// be above minus the limit. With no limit, or a limit of zero, the
    /// default limits' combined loss is used.
    #[must_use]
    pub fn combined_loss_within(&self, limit: Option<Decimal>) -> bool {
        let limit = match limit {
            Some(value) if !value.is_zero() => value,
            _ => self.default_config.max_loss_combined,
        };
        self.combined_daily_pnl() > -limit
    }

    /// Pauses an account by hand.
    pub fn pause(&mut self, account_id: &str) {
        let state = self.state_mut(account_id);
        state.status = Status::Paused;
        state.alerts.push(Alert::ManuallyPaused);
    }

    /// Resumes an account: Ok again, with its pause alerts cleared.
    pub fn resume(&mut self, account_id: &str) {
        let state = self.state_mut(account_id);
        state.status = Status::Ok;
        state.alerts.retain(|alert| !alert.is_pause());
    }

    /// The start of a new day: P&L and trade counts back to zero, alerts
    /// cleared, and a paused account Ok again. Margin use, positions and any
    /// other status are kept.
    pub fn reset_daily(&mut self) {
        for state in self.states.values_mut() {
            state.daily_pnl = Decimal::ZERO;
            state.trade_count = 0;
            state.winning_trades = 0;
            state.losing_trades = 0;
            state.alerts.clear();
            if state.status == Status::Paused {
                state.status = Status::Ok;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_margin_is_not_lowered_by_the_position_limit() {
        let mut book = RiskBook::default();
        book.update_positions("a", 10);
        book.update_margin("a", Decimal::from(95));
        assert_eq!(book.state("a").status, Status::Critical);
        assert_eq!(book.state("a").alerts.len(), 2);
    }

    #[test]
    fn a_loss_at_the_limit_pauses_and_a_new_day_resumes() {
        let mut book = RiskBook::default();
        book.update_pnl("a", Decimal::from(-50_000));
        assert_eq!(book.check_order("a", Decimal::ZERO), Err(Refusal::Paused));
        book.reset_daily();
        assert_eq!(book.check_order("a", Decimal::ZERO), Ok(Status::Ok));
    }

    #[test]
    fn zero_combined_limit_means_the_default() {
        let mut book = RiskBook::default();
        book.update_pnl("a", Decimal::from(-1));
        assert!(book.combined_loss_within(Some(Decimal::ZERO)));
        assert!(!book.combined_loss_within(Some(Decimal::ONE)));
    }
}
