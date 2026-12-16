//! What the safety widget shows: the kill switch and the MTM breaker on the
//! Demo account, the limits the Demo order gate enforces, and the decision
//! model's state and the last reconciliation, which Demo makes up.
//!
//! The kill switch and the breaker are the order gate's own (see
//! [`crate::order_gate::Halt`]); this module only reads them. The day's MTM
//! is the Demo account's P&L at the made-up prices, in `Decimal`.

use flinttrade_core::{Decimal, ist::IstDateTime};
use flinttrade_view::{en_in, words::desk};
use time::Time;

use crate::order_gate::{self, Account, Halt};

/// How often Demo makes up a reconciliation, in minutes.
pub const RECONCILE_EVERY: u8 = 5;

/// The safety widget's figures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafetyView {
    /// Why new orders are refused, if they are.
    pub halt: Option<Halt>,
    /// The day's marked-to-market P&L.
    pub mtm: Decimal,
    /// The day's loss at which the breaker trips.
    pub limit: Decimal,
    /// How much of the limit the day's loss has used, in percent, 0 to 100.
    pub used: Decimal,
    /// Whether any position is open, for Exit all.
    pub open: bool,
    /// The made-up last reconciliation's time.
    pub reconciled_at: Time,
}

impl SafetyView {
    /// Whether the kill switch is on.
    #[must_use]
    pub fn kill_switch(&self) -> bool {
        self.halt == Some(Halt::KillSwitch)
    }

    /// Whether the breaker has tripped: the account is halted by it, or the
    /// loss is past the limit (it trips at the next check).
    #[must_use]
    pub fn tripped(&self) -> bool {
        self.halt == Some(Halt::Breaker) || order_gate::breached(self.mtm, self.limit)
    }

    /// The breaker's state in a word.
    #[must_use]
    pub fn breaker_word(&self) -> &'static str {
        if self.tripped() {
            desk::TRIPPED
        } else {
            desk::ARMED
        }
    }

    /// The share of the limit used, as the widget shows it: `42.5%`.
    #[must_use]
    pub fn used_text(&self) -> String {
        en_in::percent(self.used, 1)
    }

    /// The lots one order may carry, in words: `1 to 500`.
    #[must_use]
    pub fn lots_text() -> String {
        format!(
            "{} {} {}",
            order_gate::MIN_LOTS,
            desk::TO,
            en_in::quantity(i64::from(order_gate::MAX_LOTS))
        )
    }
}

/// The widget's figures for `account`, whose P&L at the made-up prices is
/// `mtm`, at `now`.
#[must_use]
pub fn build(account: &Account, mtm: Decimal, now: IstDateTime) -> SafetyView {
    SafetyView {
        halt: account.halt(),
        mtm,
        limit: order_gate::MTM_LIMIT,
        used: used(mtm, order_gate::MTM_LIMIT),
        open: account.position_open(),
        reconciled_at: reconciled_at(now.time()),
    }
}

/// How much of `limit` the loss in `mtm` has used, in percent: 0 for a
/// profit or a limit of nothing, at most 100, to one decimal place.
#[must_use]
pub fn used(mtm: Decimal, limit: Decimal) -> Decimal {
    let limit = limit.abs();
    if !mtm.is_sign_negative() || limit.is_zero() {
        return Decimal::ZERO;
    }
    let share = (-mtm)
        .checked_mul(Decimal::ONE_HUNDRED)
        .and_then(|v| v.checked_div(limit))
        .unwrap_or(Decimal::ONE_HUNDRED);
    share.min(Decimal::ONE_HUNDRED).round_dp(1)
}

/// The made-up last reconciliation: the last five-minute mark at or before
/// `now`.
#[must_use]
pub fn reconciled_at(now: Time) -> Time {
    let minute = now.minute() - now.minute() % RECONCILE_EVERY;
    Time::from_hms(now.hour(), minute, 0).unwrap_or(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    fn at(h: u8, m: u8, s: u8) -> Time {
        Time::from_hms(h, m, s).expect("time")
    }

    #[::core::prelude::v1::test]
    fn the_share_of_the_limit_used_is_a_decimal_percent() {
        let limit = d("25000");
        assert_eq!(used(d("1500"), limit), Decimal::ZERO);
        assert_eq!(used(Decimal::ZERO, limit), Decimal::ZERO);
        assert_eq!(used(d("-10625"), limit), d("42.5"));
        assert_eq!(used(d("-1"), limit), Decimal::ZERO);
        assert_eq!(used(d("-13"), limit), d("0.1"));
        assert_eq!(used(d("-25000"), limit), d("100"));
        assert_eq!(used(d("-90000"), limit), d("100"));
        assert_eq!(used(d("-5"), Decimal::ZERO), Decimal::ZERO);
        assert_eq!(used(Decimal::MIN, limit), d("100"));
    }

    #[::core::prelude::v1::test]
    fn the_widget_reads_the_gates_switch_and_breaker() {
        let now = IstDateTime::new(
            time::Date::from_calendar_date(2026, time::Month::December, 15).expect("date"),
            at(11, 48, 30),
        );
        let mut account = Account::default();
        let v = build(&account, d("-10625"), now);
        assert_eq!(v.halt, None);
        assert!(!v.kill_switch() && !v.tripped() && !v.open);
        assert_eq!(v.breaker_word(), desk::ARMED);
        assert_eq!(v.used_text(), "42.5%");
        assert_eq!(v.limit, d("25000"));
        assert_eq!(v.reconciled_at, at(11, 45, 0));
        order_gate::set_kill_switch(&mut account, true);
        let v = build(&account, d("-10625"), now);
        assert!(v.kill_switch() && !v.tripped());
        // Past the limit reads as tripped even before the next check.
        let v = build(&Account::default(), d("-25000"), now);
        assert!(v.tripped());
        assert_eq!(v.breaker_word(), desk::TRIPPED);
        let mut account = Account::default();
        order_gate::check_breaker(&mut account, d("-30000"), order_gate::MTM_LIMIT);
        let v = build(&account, d("-30000"), now);
        assert_eq!(v.halt, Some(Halt::Breaker));
        assert!(v.tripped() && !v.kill_switch());
        assert_eq!(SafetyView::lots_text(), "1 to 500");
    }

    #[::core::prelude::v1::test]
    fn the_made_up_reconciliation_falls_on_five_minute_marks() {
        assert_eq!(reconciled_at(at(10, 0, 0)), at(10, 0, 0));
        assert_eq!(reconciled_at(at(10, 4, 59)), at(10, 0, 0));
        assert_eq!(reconciled_at(at(10, 5, 0)), at(10, 5, 0));
        assert_eq!(reconciled_at(at(23, 59, 59)), at(23, 55, 0));
        assert_eq!(en_in::time_hm(reconciled_at(at(14, 32, 1))), "14:30");
    }
}
