//! What the Live orders window shows and what the top bar warns of: a Live
//! account's orders with no clear answer, and the stops and targets that
//! are not at the exchange, as the engine last told them.
//!
//! Nothing here sends an order. The person's word on an unclear order goes
//! with exactly the orders they were shown, so the engine can refuse it when
//! the broker's list has changed since.

use flinttrade_core::Decimal;
use flinttrade_view::{
    en_in,
    live_orders::{Bracket, BracketState, LossClose, UnclearOrder},
    words::live_orders as w,
};

use crate::engine::client::AccountId;

/// One account with what was read of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    /// The account.
    pub id: AccountId,
    /// What the person calls it.
    pub name: String,
    /// Orders with no clear answer.
    pub unclear: Vec<UnclearOrder>,
    /// Stops and targets not done yet.
    pub brackets: Vec<Bracket>,
    /// What the daily loss limit did to it today.
    pub loss_close: Option<LossClose>,
    /// Why some of it could not be read.
    pub missing: Option<String>,
}

/// Every signed-in account's orders, as last read.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveCheck {
    /// The session is not a Live one, or this engine keeps no such list.
    NotLive,
    /// Each account; none when no account is signed in.
    Accounts(Vec<Checked>),
}

/// What the person is warned of. The top bar shows the first: an open
/// position with no stop, then an account that is still being closed, then an
/// order nobody knows the outcome of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alert {
    /// Units open with no stop or target.
    Unprotected(Decimal),
    /// Orders with no clear answer.
    Unclear(usize),
    /// The daily loss limit closed this account, or is closing it.
    Loss {
        /// What the person calls it.
        account: String,
        /// How far it is.
        close: LossClose,
    },
}

impl Alert {
    /// Its words.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Unprotected(units) => w::alert_open(&en_in::number(*units, 0)),
            Self::Unclear(count) => w::alert_unclear(*count),
            Self::Loss { close, .. } => match close {
                LossClose::Done => w::ALERT_LOSS.to_owned(),
                LossClose::Unfinished => w::ALERT_LOSS_CLOSING.to_owned(),
            },
        }
    }

    /// What it means, in a sentence.
    #[must_use]
    pub fn detail(&self) -> String {
        match self {
            Self::Unprotected(_) => w::UNPROTECTED_DETAIL.to_owned(),
            Self::Unclear(_) => w::UNCLEAR_DETAIL.to_owned(),
            Self::Loss { account, close } => w::loss_close(account, *close == LossClose::Done),
        }
    }
}

impl LiveCheck {
    fn accounts(&self) -> &[Checked] {
        match self {
            Self::NotLive => &[],
            Self::Accounts(all) => all,
        }
    }

    /// Every unclear order, with its account.
    pub fn unclear(&self) -> impl Iterator<Item = (&Checked, &UnclearOrder)> {
        self.accounts()
            .iter()
            .flat_map(|account| account.unclear.iter().map(move |order| (account, order)))
    }

    /// Every stop or target not done yet, with its account; those that need
    /// the person come first.
    #[must_use]
    pub fn brackets(&self) -> Vec<(&Checked, &Bracket)> {
        let mut all: Vec<_> = self
            .accounts()
            .iter()
            .flat_map(|account| account.brackets.iter().map(move |b| (account, b)))
            .collect();
        all.sort_by_key(|(_, bracket)| match bracket.state {
            BracketState::Unprotected => 0,
            BracketState::Unclear => 1,
            BracketState::Waiting => 2,
            BracketState::Protected => 3,
        });
        all
    }

    /// The accounts of which something could not be read, with the reason.
    pub fn unread(&self) -> impl Iterator<Item = (&Checked, &str)> {
        self.accounts()
            .iter()
            .filter_map(|account| Some((account, account.missing.as_deref()?)))
    }

    /// The accounts the daily loss limit closed today, or is closing.
    pub fn losses(&self) -> impl Iterator<Item = Alert> {
        self.accounts().iter().filter_map(|account| {
            Some(Alert::Loss {
                account: account.name.clone(),
                close: account.loss_close?,
            })
        })
    }

    /// Everything to warn of, the most pressing first.
    #[must_use]
    pub fn alerts(&self) -> Vec<Alert> {
        // What a bracket with no clear answer leaves open counts too.
        let open: Decimal = self.brackets().iter().map(|(_, b)| b.unprotected).sum();
        let unclear = self.unclear().count();
        let (done, closing): (Vec<_>, Vec<_>) = self.losses().partition(|loss| {
            matches!(
                loss,
                Alert::Loss {
                    close: LossClose::Done,
                    ..
                }
            )
        });
        (open > Decimal::ZERO)
            .then_some(Alert::Unprotected(open))
            .into_iter()
            .chain(closing)
            .chain((unclear > 0).then_some(Alert::Unclear(unclear)))
            .chain(done)
            .collect()
    }

    /// What to warn of first, if anything.
    #[must_use]
    pub fn alert(&self) -> Option<Alert> {
        self.alerts().into_iter().next()
    }
}

/// What `order` asked for, in words.
#[must_use]
pub fn asked(order: &UnclearOrder) -> String {
    if let Some(number) = &order.order_id {
        return w::change(order.operation.starts_with("cancel"), number);
    }
    let words: Vec<String> = order
        .orders
        .iter()
        .map(|o| {
            let price = [o.price, o.trigger_price]
                .into_iter()
                .find(|price| !price.is_zero())
                .map(price_words);
            w::order(
                o.action == "BUY",
                &en_in::number(o.quantity, 0),
                &o.symbol,
                price.as_deref(),
            )
        })
        .collect();
    words.join(", ")
}

/// A price as the exchange writes it: two places, or four where it has them.
#[must_use]
pub fn price_words(price: Decimal) -> String {
    let places = if price.normalize().scale() > 2 { 4 } else { 2 };
    en_in::rupees(price, places)
}

/// The person's word on one order, made from what was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// The account.
    pub account: AccountId,
    /// FlintTrade's number for the order.
    pub id: String,
    /// The orders at the broker the person was shown.
    pub seen: Vec<String>,
    /// The one it was, or none of them.
    pub found: Option<String>,
}

impl Word {
    /// That `order` on `account` was `found`; `None` when that is not one of
    /// those shown, or it is too soon to say.
    #[must_use]
    pub fn of(account: &AccountId, order: &UnclearOrder, found: Option<&str>) -> Option<Self> {
        let seen: Vec<String> = order.may_be.iter().map(|o| o.order_id.clone()).collect();
        let shown = found.is_none_or(|found| seen.iter().any(|id| id == found));
        (order.can_settle && shown).then(|| Self {
            account: account.clone(),
            id: order.id.clone(),
            seen,
            found: found.map(str::to_owned),
        })
    }

    /// The request's body.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        serde_json::json!({
            "broker": self.account.adapter,
            "account_id": self.account.account,
            "id": self.id,
            "seen": self.seen,
            "found": self.found,
        })
        .to_string()
        .into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::live_orders::{Brackets, UnclearOrders};

    fn account() -> AccountId {
        AccountId {
            adapter: "upstox".into(),
            account: "A1".into(),
        }
    }

    fn unclear(operation: &str, can_settle: bool) -> UnclearOrder {
        let answer = serde_json::json!({"status": "success", "unclear": [{
            "id": "a-1", "operation": operation, "sent_at": "2026-12-30T10:41:00+05:30",
            "orders": [{"symbol": "SBIN", "exchange": "NSE", "action": "BUY", "product": "MIS",
                "pricetype": "LIMIT", "quantity": "10", "price": "812.5", "trigger_price": "0"}],
            "order_id": if operation == "place_order" { None } else { Some("77") },
            "may_be": [{"order_id": "7", "symbol": "SBIN", "exchange": "NSE", "action": "BUY",
                "product": "MIS", "quantity": 10, "filled": 0, "price": "812.5",
                "trigger_price": "0", "average_price": null, "status": "OPEN", "message": null,
                "placed_at": null}],
            "sent_before_today": false, "can_settle": can_settle}]});
        let read: UnclearOrders = serde_json::from_value(answer).expect("readable");
        read.unclear.into_iter().next().expect("one")
    }

    fn bracket(state: &str, unprotected: i64) -> Bracket {
        let answer = serde_json::json!({"status": "success", "brackets": [{
            "id": "b-1", "symbol": "SBIN", "exchange": "NSE", "product": "MIS",
            "exit_action": "SELL", "exit": "stop_loss", "price": "790.0",
            "trigger_price": "800", "quantity": 10, "filled": 10, "unprotected": unprotected,
            "state": state, "code": null, "entry_order_ids": ["7"], "exit_order_ids": []}]});
        let read: Brackets = serde_json::from_value(answer).expect("readable");
        read.brackets.into_iter().next().expect("one")
    }

    fn check(unclear: Vec<UnclearOrder>, brackets: Vec<Bracket>) -> LiveCheck {
        LiveCheck::Accounts(vec![Checked {
            id: account(),
            name: "Main".into(),
            unclear,
            brackets,
            loss_close: None,
            missing: None,
        }])
    }

    #[::core::prelude::v1::test]
    fn an_account_the_loss_limit_closed_is_warned_of_beside_the_rest() {
        let told = |close: serde_json::Value| {
            let answer = serde_json::json!({"unclear": [], "loss_close": close});
            let read: UnclearOrders = serde_json::from_value(answer).expect("readable");
            let mut all = check(vec![unclear("place_order", true)], vec![]);
            let LiveCheck::Accounts(accounts) = &mut all else {
                panic!("accounts");
            };
            accounts[0].loss_close = read.loss_close;
            let said = |alert: &Alert| alert.words();
            all.alerts().iter().map(said).collect::<Vec<_>>()
        };
        assert_eq!(told(serde_json::Value::Null), ["1 order unclear"]);
        assert_eq!(
            told("done".into()),
            ["1 order unclear", "Loss limit reached"]
        );
        // Still open, or a word the desk does not know: before the order.
        for close in ["unfinished", "paused"] {
            assert_eq!(
                told(close.into()),
                ["Loss limit: still closing", "1 order unclear"]
            );
        }
        let closed = Alert::Loss {
            account: "Main".into(),
            close: LossClose::Done,
        };
        assert!(closed.detail().starts_with("Main reached the day's loss"));
    }

    #[::core::prelude::v1::test]
    fn an_open_position_with_no_stop_is_warned_of_before_an_unclear_order() {
        assert_eq!(check(vec![], vec![]).alert(), None);
        assert_eq!(LiveCheck::NotLive.alert(), None);
        let order = unclear("place_order", true);
        let calm = check(vec![order.clone()], vec![bracket("protected", 0)]);
        assert_eq!(calm.alert(), Some(Alert::Unclear(1)));
        assert_eq!(calm.alert().expect("one").words(), "1 order unclear");
        let open = check(vec![order], vec![bracket("unprotected", 10)]);
        let alert = open.alert().expect("one");
        assert_eq!(alert, Alert::Unprotected(Decimal::from(10)));
        assert_eq!(alert.words(), "No stop: 10 units");
        // One waiting on an unclear order can hold open units too.
        assert_eq!(
            check(vec![], vec![bracket("unclear", 5)]).alert(),
            Some(Alert::Unprotected(Decimal::from(5)))
        );
    }

    #[::core::prelude::v1::test]
    fn a_state_the_desk_does_not_know_is_never_taken_as_fine() {
        assert_eq!(bracket("paused", 0).state, BracketState::Unclear);
        let all = check(
            vec![],
            vec![
                bracket("protected", 0),
                bracket("waiting", 0),
                bracket("unprotected", 3),
            ],
        );
        let first = all.brackets()[0].1;
        assert_eq!(first.state, BracketState::Unprotected);
    }

    #[::core::prelude::v1::test]
    fn the_word_on_an_order_carries_exactly_what_was_shown() {
        let order = unclear("place_order", true);
        let word = Word::of(&account(), &order, Some("7")).expect("allowed");
        let body: serde_json::Value = serde_json::from_slice(&word.body()).expect("json");
        assert_eq!(
            body,
            serde_json::json!({"broker": "upstox", "account_id": "A1", "id": "a-1",
                "seen": ["7"], "found": "7"})
        );
        // None of them is said out loud, never left out.
        let none = Word::of(&account(), &order, None).expect("allowed");
        let body: serde_json::Value = serde_json::from_slice(&none.body()).expect("json");
        assert!(body.get("found").is_some_and(serde_json::Value::is_null));
        assert_eq!(Word::of(&account(), &order, Some("8")), None);
        assert_eq!(
            Word::of(&account(), &unclear("place_order", false), Some("7")),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn an_order_says_what_it_asked_for() {
        assert_eq!(
            asked(&unclear("place_order", true)),
            "Buy 10 SBIN at ₹812.50"
        );
        assert_eq!(asked(&unclear("cancel_order", true)), "Cancel order 77");
        assert_eq!(asked(&unclear("modify_order", true)), "Change order 77");
    }
}
