//! A mirror session's rules: the checks before it starts, the target
//! accounts' daily-loss admission before each mirrored order, and the
//! per-account rows of the risk snapshot.
//!
//! The decision parts of the Python's `DittoRuntime.start`,
//! `_prove_target_risk` and `risk_snapshot`. The session's lifecycle, its
//! locks, the watcher and router it owns and the emergency flatten stay with
//! the caller.

use rust_decimal::{Decimal, RoundingStrategy};

use super::mirror::{AllocationMode, UnknownMode};
use super::{Account, py_strip};

/// What a start request names.
#[derive(Debug, Clone, Copy)]
pub struct StartRequest<'a> {
    /// The source account's id.
    pub source: &'a str,
    /// The target accounts' ids.
    pub targets: &'a [String],
    /// The allocation mode as the request spells it.
    pub mode: &'a str,
    /// The operator who asked.
    pub actor_id: &'a str,
    /// The request's one-time token id.
    pub jti: &'a str,
}

/// Why a session may not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartRefusal {
    /// No source, no targets, or a blank id.
    AccountsRequired,
    /// A target is named twice, or the source is also a target.
    NotDistinct,
    /// The operator or token is blank.
    NoOperator,
    /// The allocation mode is unknown.
    UnknownMode,
    /// The source or a target is not a managed account.
    NotFound,
    /// The source or a target is disabled.
    Disabled,
    /// A target is the master account.
    MasterTarget,
    /// No target can be sent orders.
    NoTargets,
}

impl StartRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::AccountsRequired => "accounts_required",
            Self::NotDistinct => "accounts_not_distinct",
            Self::NoOperator => "operator_unavailable",
            Self::UnknownMode => UnknownMode.code(),
            Self::NotFound => "account_not_found",
            Self::Disabled => "account_disabled",
            Self::MasterTarget => "master_target",
            Self::NoTargets => "no_targets",
        }
    }
}

/// A session that may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPlan {
    /// The source account.
    pub source: Account,
    /// The targets, in the request's order.
    pub targets: Vec<Account>,
    /// The allocation mode.
    pub mode: AllocationMode,
}

/// Checks a start request against the managed accounts, in the Python's
/// order, and answers the source, targets and mode. Ids are trimmed. When
/// two brokers hold the same account id, the last in `accounts`' order is
/// the one named.
///
/// # Errors
///
/// The first [`StartRefusal`] that applies.
pub fn check_start(
    request: StartRequest<'_>,
    accounts: &[Account],
) -> Result<SessionPlan, StartRefusal> {
    let source_id = py_strip(request.source);
    let target_ids: Vec<&str> = request.targets.iter().map(|id| py_strip(id)).collect();
    if source_id.is_empty() || target_ids.is_empty() || target_ids.iter().any(|id| id.is_empty()) {
        return Err(StartRefusal::AccountsRequired);
    }
    let duplicate = target_ids
        .iter()
        .enumerate()
        .any(|(i, id)| target_ids[..i].contains(id));
    if duplicate || target_ids.contains(&source_id) {
        return Err(StartRefusal::NotDistinct);
    }
    if py_strip(request.actor_id).is_empty() || py_strip(request.jti).is_empty() {
        return Err(StartRefusal::NoOperator);
    }
    let mode = AllocationMode::parse(request.mode).map_err(|_| StartRefusal::UnknownMode)?;
    let by_id = |id: &str| {
        accounts
            .iter()
            .rev()
            .find(|account| account.account_id == id)
    };
    let source = by_id(source_id).ok_or(StartRefusal::NotFound)?;
    let targets: Vec<&Account> = target_ids
        .iter()
        .map(|id| by_id(id))
        .collect::<Option<_>>()
        .ok_or(StartRefusal::NotFound)?;
    if !source.enabled || targets.iter().any(|account| !account.enabled) {
        return Err(StartRefusal::Disabled);
    }
    if targets.iter().any(|account| account.is_master) {
        return Err(StartRefusal::MasterTarget);
    }
    let targets: Vec<Account> = targets
        .into_iter()
        .filter(|account| account.is_mirror_target())
        .cloned()
        .collect();
    if targets.is_empty() {
        return Err(StartRefusal::NoTargets);
    }
    Ok(SessionPlan {
        source: source.clone(),
        targets,
        mode,
    })
}

/// A target account's funds and positions as its broker reported them. A
/// field is `None` when the broker gave nothing, or nothing that is a
/// finite number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RiskState {
    /// Free cash and margin.
    pub available_balance: Option<Decimal>,
    /// Margin in use.
    pub used_margin: Option<Decimal>,
    /// Total balance (the account's capital).
    pub total_balance: Option<Decimal>,
    /// Today's realised and open P&L.
    pub pnl_today: Option<Decimal>,
    /// How many positions are open.
    pub positions: Option<Decimal>,
}

/// The fields of [`RiskState`], in the order they are checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskField {
    /// `available_balance`.
    AvailableBalance,
    /// `used_margin`.
    UsedMargin,
    /// `total_balance`.
    TotalBalance,
    /// `pnl_today`.
    PnlToday,
    /// `positions`.
    Positions,
}

impl RiskField {
    /// The field's name.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::AvailableBalance => "available_balance",
            Self::UsedMargin => "used_margin",
            Self::TotalBalance => "total_balance",
            Self::PnlToday => "pnl_today",
            Self::Positions => "positions",
        }
    }
}

/// Why a target blocks mirroring. Any of them pauses the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetRefusal {
    /// No targets were given, or their risk could not be read.
    NoTargets,
    /// A field of the target's risk state is missing.
    Unavailable(RiskField),
    /// The target's daily loss limit is negative.
    InvalidLimit,
    /// Today's loss has reached the target's daily loss limit.
    DailyLossReached,
}

impl TargetRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoTargets | Self::Unavailable(_) => "risk_state_unavailable",
            Self::InvalidLimit => "risk_config_invalid",
            Self::DailyLossReached => "daily_loss_reached",
        }
    }
}

/// Admits one target before a mirrored order: every field of its risk
/// state must be there, its daily loss limit must not be negative, and,
/// when the limit is above zero, today's P&L must be above minus the limit.
///
/// # Errors
///
/// The first [`TargetRefusal`] that applies.
pub fn admit_target(account: &Account, state: &RiskState) -> Result<(), TargetRefusal> {
    let fields = [
        (RiskField::AvailableBalance, state.available_balance),
        (RiskField::UsedMargin, state.used_margin),
        (RiskField::TotalBalance, state.total_balance),
        (RiskField::PnlToday, state.pnl_today),
        (RiskField::Positions, state.positions),
    ];
    for (field, value) in fields {
        if value.is_none() {
            return Err(TargetRefusal::Unavailable(field));
        }
    }
    let cap = account.max_loss_daily;
    if cap < Decimal::ZERO {
        return Err(TargetRefusal::InvalidLimit);
    }
    let pnl = state.pnl_today.unwrap_or_default();
    if cap > Decimal::ZERO && pnl <= -cap {
        return Err(TargetRefusal::DailyLossReached);
    }
    Ok(())
}

/// Admits every target, in order, before a mirrored order.
///
/// # Errors
///
/// [`TargetRefusal::NoTargets`] for an empty list, else the first target's
/// refusal.
pub fn admit_targets(targets: &[(Account, RiskState)]) -> Result<(), TargetRefusal> {
    if targets.is_empty() {
        return Err(TargetRefusal::NoTargets);
    }
    targets
        .iter()
        .try_for_each(|(account, state)| admit_target(account, state))
}

/// An account's place in the risk snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskStatus {
    /// Below 80 % of its daily loss limit.
    Ok,
    /// At 80 % of its daily loss limit or more.
    Warning,
    /// At its daily loss limit or past it.
    Critical,
    /// Disabled.
    Paused,
}

impl RiskStatus {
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

/// One account's row in the risk snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskRow {
    /// The account id.
    pub id: String,
    /// Its name, or its id when it has none.
    pub name: String,
    /// Margin in use as a percentage of the total balance, to two places
    /// (0 when the balance is not above zero).
    pub margin_used_pct: Decimal,
    /// Today's P&L.
    pub pnl_today: Decimal,
    /// Open positions, the whole part of what the broker said.
    pub positions: i64,
    /// Where it stands against its daily loss limit.
    pub status: RiskStatus,
    /// Its total balance.
    pub capital: Decimal,
}

/// The snapshot row for one account. A missing field reads as 0 here.
#[must_use]
pub fn risk_row(account: &Account, state: &RiskState) -> RiskRow {
    let capital = state.total_balance.unwrap_or_default();
    let used_margin = state.used_margin.unwrap_or_default();
    let pnl = state.pnl_today.unwrap_or_default();
    let limit = account.max_loss_daily;
    let status = if !account.enabled {
        RiskStatus::Paused
    } else if pnl < Decimal::ZERO && limit > Decimal::ZERO {
        // -pnl / limit against 1 and 0.8, compared exactly.
        let loss = -pnl;
        if loss >= limit {
            RiskStatus::Critical
        } else if loss * Decimal::TEN >= limit * Decimal::new(8, 0) {
            RiskStatus::Warning
        } else {
            RiskStatus::Ok
        }
    } else {
        RiskStatus::Ok
    };
    let margin_used_pct = if capital > Decimal::ZERO {
        used_margin
            .checked_mul(Decimal::ONE_HUNDRED)
            .and_then(|value| value.checked_div(capital))
            .map_or(Decimal::ZERO, |value| {
                value.round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven)
            })
    } else {
        Decimal::ZERO
    };
    let positions = state
        .positions
        .and_then(|value| i64::try_from(value.trunc()).ok())
        .unwrap_or(0);
    RiskRow {
        id: account.account_id.clone(),
        name: account.display_name().to_owned(),
        margin_used_pct,
        pnl_today: pnl,
        positions,
        status,
        capital,
    }
}

/// The snapshot's totals: today's P&L and capital over every row.
#[must_use]
pub fn risk_totals(rows: &[RiskRow]) -> (Decimal, Decimal) {
    rows.iter()
        .fold((Decimal::ZERO, Decimal::ZERO), |(pnl, capital), row| {
            (
                pnl.saturating_add(row.pnl_today),
                capital.saturating_add(row.capital),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(pnl: i64) -> RiskState {
        RiskState {
            available_balance: Some(Decimal::ZERO),
            used_margin: Some(Decimal::ZERO),
            total_balance: Some(Decimal::ZERO),
            pnl_today: Some(Decimal::from(pnl)),
            positions: Some(Decimal::ZERO),
        }
    }

    #[test]
    fn loss_at_the_limit_blocks() {
        let mut account = Account::new("a", "dhan");
        account.max_loss_daily = Decimal::from(100);
        assert_eq!(admit_target(&account, &state(-99)), Ok(()));
        assert_eq!(
            admit_target(&account, &state(-100)),
            Err(TargetRefusal::DailyLossReached)
        );
        account.max_loss_daily = Decimal::ZERO;
        assert_eq!(admit_target(&account, &state(-1_000_000)), Ok(()));
    }

    #[test]
    fn warning_from_eighty_percent() {
        let mut account = Account::new("a", "dhan");
        account.max_loss_daily = Decimal::from(100);
        assert_eq!(risk_row(&account, &state(-80)).status, RiskStatus::Warning);
        assert_eq!(risk_row(&account, &state(-79)).status, RiskStatus::Ok);
    }
}
