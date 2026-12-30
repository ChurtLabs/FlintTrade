//! What the safety widget shows: the kill switch and the MTM breaker of the
//! desk order gate, and the limits the gate enforces.
//!
//! The kill switch and the breaker are the order gate's own (see
//! [`crate::order_gate::Halt`]); this module only reads them. The day's MTM
//! is the Practice account's, as the engine last reported it, in `Decimal`;
//! zero outside Practice and before it is read.

use flinttrade_core::Decimal;
use flinttrade_view::engine::{KillSwitchPage, LossDay};
use flinttrade_view::{
    en_in,
    words::{desk, settings},
};

use crate::order_gate::{self, Account, Halt};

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
    /// The engine shares its kill switch with the desk.
    pub shared: bool,
    /// The kill switch in a sentence.
    pub switch: &'static str,
    /// The Practice account's day against the loss steps, when the engine
    /// watches them. The desk's own breaker is then off.
    pub day: Option<LossDay>,
    /// The desk is in Live, so closing everything reaches Live accounts.
    pub live: bool,
}

/// The kill switch in a sentence: this desk's, and the engine's when it
/// shares it.
#[must_use]
pub fn switch_words(account: &Account, engine: Option<&KillSwitchPage>) -> &'static str {
    let on = account.halt() == Some(Halt::KillSwitch);
    match engine {
        Some(page) if !on && !page.readable => desk::KILL_UNREADABLE,
        _ if !on => desk::KILL_SWITCH_OFF,
        Some(_) if account.waiting().is_some() => desk::KILL_WAITING,
        None if account.waiting().is_some() => desk::KILL_DESK_ONLY,
        Some(page) if page.is_active && page.live_closed == Some(false) => desk::KILL_LIVE_OPEN,
        Some(page) if page.is_active && page.closing => desk::KILL_CLOSING,
        _ => desk::KILL_STOPPED,
    }
}

/// The first sentence of [`switch_words`], for a menu's one line.
#[must_use]
pub fn switch_short(account: &Account, engine: Option<&KillSwitchPage>) -> &'static str {
    let words = switch_words(account, engine);
    words.find(". ").map_or(words, |end| &words[..=end])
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

    /// The lots one order may carry, in words: `1 to 5`.
    #[must_use]
    pub fn lots_text() -> String {
        match order_gate::max_lots() {
            order_gate::NO_LIMIT_LOTS => settings::LIMIT_OFF.to_owned(),
            most => format!(
                "{} {} {}",
                order_gate::MIN_LOTS,
                desk::TO,
                en_in::quantity(i64::from(most))
            ),
        }
    }
}

/// The widget's figures for `account`, with the day's MTM `mtm`, the
/// engine's kill switch when it shares it, and the Practice account's day
/// when the engine watches its loss.
#[must_use]
pub fn build(
    account: &Account,
    mtm: Decimal,
    engine: Option<&KillSwitchPage>,
    day: Option<&LossDay>,
) -> SafetyView {
    SafetyView {
        halt: account.halt(),
        mtm,
        limit: order_gate::MTM_LIMIT,
        used: used(mtm, order_gate::MTM_LIMIT),
        shared: engine.is_some(),
        switch: switch_words(account, engine),
        day: day.cloned(),
        live: false,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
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
    fn the_switch_says_how_far_it_has_got() {
        let mut account = Account::default();
        let mut page = KillSwitchPage::default();
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_UNREADABLE);
        page.readable = true;
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_SWITCH_OFF);
        order_gate::press_kill_switch(&mut account, true);
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_WAITING);
        // Signed out, or an engine that does not share its switch.
        assert_eq!(switch_words(&account, None), desk::KILL_DESK_ONLY);
        order_gate::kill_switch_answered(&mut account, true);
        page.is_active = true;
        page.closing = true;
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_CLOSING);
        assert_eq!(switch_short(&account, Some(&page)), "On, and closing.");
        page.closing = false;
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_STOPPED);
        page.live_closed = Some(true);
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_STOPPED);
        page.live_closed = Some(false);
        assert_eq!(switch_words(&account, Some(&page)), desk::KILL_LIVE_OPEN);
        assert_eq!(switch_words(&account, None), desk::KILL_STOPPED);
    }

    #[::core::prelude::v1::test]
    fn the_widget_reads_the_gates_switch_and_breaker() {
        let mut account = Account::default();
        let v = build(&account, d("-10625"), None, None);
        assert_eq!(v.halt, None);
        assert!(!v.kill_switch() && !v.tripped());
        assert_eq!(v.breaker_word(), desk::ARMED);
        assert_eq!(v.used_text(), "42.5%");
        assert_eq!(v.limit, d("25000"));
        order_gate::set_kill_switch(&mut account, true);
        let v = build(&account, d("-10625"), None, None);
        assert!(v.kill_switch() && !v.tripped());
        // Past the limit reads as tripped even before the next check.
        let v = build(&Account::default(), d("-25000"), None, None);
        assert!(v.tripped());
        assert_eq!(v.breaker_word(), desk::TRIPPED);
        let mut account = Account::default();
        order_gate::check_breaker(&mut account, d("-30000"), order_gate::MTM_LIMIT);
        let v = build(&account, d("-30000"), None, None);
        assert_eq!(v.halt, Some(Halt::Breaker));
        assert!(v.tripped() && !v.kill_switch());
        assert_eq!(SafetyView::lots_text(), "1 to 5");
    }
}
