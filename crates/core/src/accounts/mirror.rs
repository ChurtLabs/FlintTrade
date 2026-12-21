//! Sizing a source order for each target account, and what a mirror session
//! does after one.
//!
//! The Python's `compute_allocation`, `compute_multiplier_allocation`, the
//! sizing and skipping in `PositionMirror.execute`, its live-only mode check
//! and the session's verdict on a mirrored order's results. The dispatch
//! itself (the gated router, the per-account admission lease) stays with the
//! caller.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};

use super::{Account, py_strip};
use crate::codes::Mode;

/// How a source quantity is shared out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AllocationMode {
    /// Every target gets the source quantity.
    Equal,
    /// Each target gets its share of the source quantity by weight, at
    /// least 1.
    Weighted,
    /// Each target gets its share by free margin, no more than it can pay
    /// for at the price; a target with no share is skipped.
    MarginAware,
    /// As weighted, in whole lots of the symbol's lot size, at least one lot.
    LotBased,
    /// Each target gets the source quantity times its multiplier, at least
    /// 1; a target whose multiplier is not above zero is skipped.
    Multiplier,
}

impl AllocationMode {
    /// Every mode, in the Python's order.
    pub const ALL: &'static [Self] = &[
        Self::Equal,
        Self::Weighted,
        Self::MarginAware,
        Self::LotBased,
        Self::Multiplier,
    ];

    /// The stable code (`EQUAL`, `WEIGHTED`, ...), as the Python's enum.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Equal => "EQUAL",
            Self::Weighted => "WEIGHTED",
            Self::MarginAware => "MARGIN_AWARE",
            Self::LotBased => "LOT_BASED",
            Self::Multiplier => "MULTIPLIER",
        }
    }

    /// The lower-case code the session's status reports (`equal`, ...).
    #[must_use]
    pub const fn api_code(self) -> &'static str {
        match self {
            Self::Equal => "equal",
            Self::Weighted => "weighted",
            Self::MarginAware => "margin_aware",
            Self::LotBased => "lot_based",
            Self::Multiplier => "multiplier",
        }
    }

    /// Reads a mode as a session start request names it: trimmed, any
    /// case, with `PROPORTIONAL` for weighted and `FIXED` for equal.
    ///
    /// # Errors
    ///
    /// [`UnknownMode`] for anything else.
    pub fn parse(text: &str) -> Result<Self, UnknownMode> {
        match py_strip(text).to_uppercase().as_str() {
            "PROPORTIONAL" | "WEIGHTED" => Ok(Self::Weighted),
            "FIXED" | "EQUAL" => Ok(Self::Equal),
            "MARGIN_AWARE" => Ok(Self::MarginAware),
            "LOT_BASED" => Ok(Self::LotBased),
            "MULTIPLIER" => Ok(Self::Multiplier),
            _ => Err(UnknownMode),
        }
    }
}

/// A mode name [`AllocationMode::parse`] does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownMode;

impl UnknownMode {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        "unsupported_allocation_mode"
    }
}

/// Per-account multipliers for [`AllocationMode::Multiplier`]: one for every
/// account, and overrides by account id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multipliers {
    /// The multiplier for an account with no override (default 1).
    pub default: Decimal,
    /// Overrides by account id.
    pub per_account: BTreeMap<String, Decimal>,
}

impl Default for Multipliers {
    fn default() -> Self {
        Self {
            default: Decimal::ONE,
            per_account: BTreeMap::new(),
        }
    }
}

impl Multipliers {
    /// The multiplier for `account_id`.
    #[must_use]
    pub fn get(&self, account_id: &str) -> Decimal {
        self.per_account
            .get(account_id)
            .copied()
            .unwrap_or(self.default)
    }
}

/// A sizing whose arithmetic left the range of a [`Decimal`] or of a
/// 64-bit quantity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflow;

impl Overflow {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        "allocation_overflow"
    }
}

/// The lot size of the longest underlying in `lots` that is part of the
/// upper-cased symbol; the first of equally long ones. `lots` is the
/// caller's table in its own order: the instrument master's sizes and the
/// built-in table ([`crate::orders::lots`]).
#[must_use]
pub fn lot_for_symbol(symbol: &str, lots: &[(String, u64)]) -> Option<u64> {
    let symbol = symbol.to_uppercase();
    let mut best: Option<(usize, u64)> = None;
    for (name, lot) in lots {
        if symbol.contains(name.as_str()) && best.is_none_or(|(len, _)| name.len() > len) {
            best = Some((name.len(), *lot));
        }
    }
    best.map(|(_, lot)| lot)
}

/// What sizing by margin or lots needs besides the accounts.
#[derive(Debug, Clone, Copy)]
pub struct SizingInputs<'a> {
    /// The order's symbol, for its lot size.
    pub symbol: &'a str,
    /// Free margin by account id. Every entry counts towards the total,
    /// listed target or not, as in the Python.
    pub margins: &'a BTreeMap<String, Decimal>,
    /// The price of one unit, for the most each account can pay for.
    pub price: Decimal,
    /// The lot table (see [`lot_for_symbol`]).
    pub lots: &'a [(String, u64)],
}

fn half_even(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(0, RoundingStrategy::MidpointNearestEven)
}

fn whole(value: Decimal) -> Result<i64, Overflow> {
    i64::try_from(value.trunc()).map_err(|_| Overflow)
}

fn mul(a: Decimal, b: Decimal) -> Result<Decimal, Overflow> {
    a.checked_mul(b).ok_or(Overflow)
}

fn div(a: Decimal, b: Decimal) -> Result<Decimal, Overflow> {
    a.checked_div(b).ok_or(Overflow)
}

fn sum<'a>(mut values: impl Iterator<Item = &'a Decimal>) -> Result<Decimal, Overflow> {
    values.try_fold(Decimal::ZERO, |total, value| {
        total.checked_add(*value).ok_or(Overflow)
    })
}

/// The weights' total, or the number of accounts when it is not above zero.
fn weight_total(accounts: &[&Account]) -> Result<Decimal, Overflow> {
    let total = sum(accounts.iter().map(|account| &account.allocation_weight))?;
    Ok(if total <= Decimal::ZERO {
        Decimal::from(accounts.len())
    } else {
        total
    })
}

/// Each account's quantity by `mode`, keyed by account id (an id listed
/// twice keeps its last answer). An account missing from the answer gets
/// nothing.
///
/// [`AllocationMode::Multiplier`] here gives every account the source
/// quantity, as the Python's `compute_allocation` does when no multipliers
/// are given; [`allocate_by_multiplier`] uses them.
///
/// With [`AllocationMode::LotBased`] and a symbol whose lot size is not
/// known, no account gets anything.
///
/// # Errors
///
/// [`Overflow`] when a product or a quantity leaves the range.
pub fn allocate(
    master_qty: i64,
    accounts: &[&Account],
    mode: AllocationMode,
    inputs: SizingInputs<'_>,
) -> Result<BTreeMap<String, i64>, Overflow> {
    let mut result = BTreeMap::new();
    if accounts.is_empty() {
        return Ok(result);
    }
    let master = Decimal::from(master_qty);
    match mode {
        AllocationMode::Equal | AllocationMode::Multiplier => {
            for account in accounts {
                result.insert(account.account_id.clone(), master_qty);
            }
        }
        AllocationMode::Weighted => {
            let total = weight_total(accounts)?;
            for account in accounts {
                let share = div(mul(master, account.allocation_weight)?, total)?;
                let qty = whole(half_even(share))?.max(1);
                result.insert(account.account_id.clone(), qty);
            }
        }
        AllocationMode::MarginAware => {
            let total_margin = sum(inputs.margins.values())?;
            if total_margin <= Decimal::ZERO || inputs.price <= Decimal::ZERO {
                for account in accounts {
                    result.insert(account.account_id.clone(), master_qty);
                }
            } else {
                for account in accounts {
                    let free = inputs
                        .margins
                        .get(&account.account_id)
                        .copied()
                        .unwrap_or(Decimal::ZERO);
                    let affordable = whole(div(free, inputs.price)?)?;
                    let share = whole(half_even(div(mul(master, free)?, total_margin)?))?;
                    let qty = share.min(affordable).max(0);
                    if qty > 0 {
                        result.insert(account.account_id.clone(), qty);
                    }
                }
            }
        }
        AllocationMode::LotBased => {
            let Some(lot) = lot_for_symbol(inputs.symbol, inputs.lots) else {
                return Ok(result);
            };
            let lot_dec = Decimal::from(lot);
            let total = weight_total(accounts)?;
            for account in accounts {
                let raw = mul(master, account.allocation_weight)?;
                let lots = whole(half_even(div(raw, mul(total, lot_dec)?)?))?.max(1);
                let qty = lots
                    .checked_mul(i64::try_from(lot).map_err(|_| Overflow)?)
                    .ok_or(Overflow)?;
                result.insert(account.account_id.clone(), qty);
            }
        }
    }
    Ok(result)
}

/// Each account's quantity as the source quantity times its multiplier,
/// rounded to a whole number and at least 1. An account whose multiplier is
/// not above zero gets nothing.
///
/// # Errors
///
/// [`Overflow`] when a product or a quantity leaves the range.
pub fn allocate_by_multiplier(
    master_qty: i64,
    accounts: &[&Account],
    multipliers: &Multipliers,
) -> Result<BTreeMap<String, i64>, Overflow> {
    let master = Decimal::from(master_qty);
    let mut result = BTreeMap::new();
    for account in accounts {
        let multiplier = multipliers.get(&account.account_id);
        if multiplier <= Decimal::ZERO {
            continue;
        }
        let qty = whole(half_even(mul(master, multiplier)?))?.max(1);
        result.insert(account.account_id.clone(), qty);
    }
    Ok(result)
}

/// Why a target gets no order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Lot-based sizing and the symbol's lot size is not known.
    LotUnknown,
    /// Its share came to nothing.
    ZeroAllocation,
}

impl SkipReason {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::LotUnknown => "lot_unknown",
            Self::ZeroAllocation => "zero_allocation",
        }
    }
}

/// One target's part of a mirrored order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leg {
    /// Send it this quantity.
    Send(i64),
    /// Send it nothing.
    Skip(SkipReason),
}

/// A source order shared out over the targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorPlan {
    /// The mode it was sized by.
    pub mode: AllocationMode,
    /// The targets, each with its leg, in the order given: the enabled,
    /// non-master accounts.
    pub legs: Vec<(String, Leg)>,
}

impl MirrorPlan {
    /// How many targets there are, skipped ones included.
    #[must_use]
    pub fn total_accounts(&self) -> usize {
        self.legs.len()
    }

    /// How many targets are skipped.
    #[must_use]
    pub fn skipped(&self) -> usize {
        self.legs
            .iter()
            .filter(|(_, leg)| matches!(leg, Leg::Skip(_)))
            .count()
    }
}

/// Shares a source order of `order_qty` over `accounts`, as
/// `PositionMirror.execute` does before it dispatches: only enabled,
/// non-master accounts are targets; [`AllocationMode::Multiplier`] uses
/// `multipliers` (1 for every account when there are none); a target with
/// no quantity is skipped, as `LotUnknown` when lot-based sizing found no
/// lot size and `ZeroAllocation` otherwise.
///
/// # Errors
///
/// [`Overflow`] when a product or a quantity leaves the range.
pub fn plan(
    order_qty: i64,
    accounts: &[Account],
    mode: AllocationMode,
    multipliers: Option<&Multipliers>,
    inputs: SizingInputs<'_>,
) -> Result<MirrorPlan, Overflow> {
    let targets: Vec<&Account> = accounts
        .iter()
        .filter(|account| account.is_mirror_target())
        .collect();
    let allocation = if mode == AllocationMode::Multiplier {
        let fallback = Multipliers::default();
        allocate_by_multiplier(order_qty, &targets, multipliers.unwrap_or(&fallback))?
    } else {
        allocate(order_qty, &targets, mode, inputs)?
    };
    let skip = if mode == AllocationMode::LotBased
        && lot_for_symbol(inputs.symbol, inputs.lots).is_none()
    {
        SkipReason::LotUnknown
    } else {
        SkipReason::ZeroAllocation
    };
    let legs = targets
        .iter()
        .map(|account| {
            let qty = allocation.get(&account.account_id).copied().unwrap_or(0);
            let leg = if qty <= 0 {
                Leg::Skip(skip)
            } else {
                Leg::Send(qty)
            };
            (account.account_id.clone(), leg)
        })
        .collect();
    Ok(MirrorPlan { mode, legs })
}

/// Why mirroring is refused in a trading mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeRefused(pub Mode);

impl ModeRefused {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        "mirror_not_live"
    }
}

/// Mirroring writes straight to live broker accounts, so it is admitted
/// only in Live; a Practice session never mirrors.
///
/// # Errors
///
/// [`ModeRefused`] in any mode but Live.
pub const fn admit_mode(mode: Mode) -> Result<(), ModeRefused> {
    match mode {
        Mode::Live => Ok(()),
        Mode::Practice => Err(ModeRefused(mode)),
    }
}

/// How one target's leg ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegOutcome {
    /// Skipped before dispatch (no quantity).
    Skipped,
    /// The broker took the order.
    Placed,
    /// The target's risk state or daily loss limit blocked it.
    RiskBlocked,
    /// Refused or failed in dispatch; the broker's answer may be unknown.
    Failed,
}

/// What the session does after a mirrored order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every target that was sent an order took it, and at least one was:
    /// record the sync time and carry on.
    Synced,
    /// Stop mirroring and ask for the targets to be reconciled.
    Pause(PauseReason),
}

/// Why a session pauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    /// A target's risk state or daily loss limit blocked mirroring.
    TargetRisk,
    /// A mirrored order did not complete (or nothing was sent at all).
    Reconcile,
}

impl PauseReason {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::TargetRisk => "target_risk_blocked",
            Self::Reconcile => "reconciliation_required",
        }
    }
}

/// The session's verdict on one mirrored order's legs, and how many were
/// placed (the count of mirrored positions grows by it either way).
///
/// A failed or blocked leg pauses the session, as does an order where every
/// leg was skipped; the reason is target risk when any leg was blocked by
/// it.
#[must_use]
pub fn verdict(outcomes: &[LegOutcome]) -> (Verdict, usize) {
    let placed = outcomes
        .iter()
        .filter(|outcome| **outcome == LegOutcome::Placed)
        .count();
    let failed = outcomes
        .iter()
        .any(|outcome| matches!(outcome, LegOutcome::RiskBlocked | LegOutcome::Failed));
    if !failed && placed > 0 {
        return (Verdict::Synced, placed);
    }
    let reason = if outcomes.contains(&LegOutcome::RiskBlocked) {
        PauseReason::TargetRisk
    } else {
        PauseReason::Reconcile
    };
    (Verdict::Pause(reason), placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lots() -> Vec<(String, u64)> {
        vec![("NIFTY".into(), 65), ("BANKNIFTY".into(), 30)]
    }

    #[test]
    fn longest_underlying_wins() {
        assert_eq!(lot_for_symbol("banknifty24julfut", &lots()), Some(30));
        assert_eq!(lot_for_symbol("NIFTY24JULFUT", &lots()), Some(65));
        assert_eq!(lot_for_symbol("RELIANCE", &lots()), None);
    }

    #[test]
    fn modes_read_their_aliases() {
        assert_eq!(
            AllocationMode::parse(" proportional "),
            Ok(AllocationMode::Weighted)
        );
        assert_eq!(AllocationMode::parse("fixed"), Ok(AllocationMode::Equal));
        assert_eq!(AllocationMode::parse("demo"), Err(UnknownMode));
    }

    #[test]
    fn practice_never_mirrors() {
        assert_eq!(admit_mode(Mode::Live), Ok(()));
        assert_eq!(admit_mode(Mode::Practice), Err(ModeRefused(Mode::Practice)));
    }

    #[test]
    fn all_skipped_pauses() {
        assert_eq!(
            verdict(&[LegOutcome::Skipped]),
            (Verdict::Pause(PauseReason::Reconcile), 0)
        );
        assert_eq!(
            verdict(&[LegOutcome::Placed, LegOutcome::Skipped]),
            (Verdict::Synced, 1)
        );
        assert_eq!(
            verdict(&[
                LegOutcome::Placed,
                LegOutcome::Failed,
                LegOutcome::RiskBlocked
            ]),
            (Verdict::Pause(PauseReason::TargetRisk), 1)
        );
    }
}
