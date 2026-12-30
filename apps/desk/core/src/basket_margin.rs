//! What the broker would block for the legs of a basket or a strategy, with
//! the hedge counted: what is asked ([`Question`]), when again
//! ([`Margins`]) and what is shown ([`Shown`]).
//!
//! The broker is asked, so unlike the charges it is not asked again as
//! prices move: only when the legs change, or after [`FRESH`].

use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::basket_margin::BasketMargin;
use flinttrade_view::en_in;
use flinttrade_view::words::{basket_margin as w, desk};
use serde_json::Value;

use crate::engine::client::{AccountId, Held};
use crate::live::prices::LivePrices;
use crate::live_account::LiveAccount;
use crate::order_gate::{self, DeskOrder};

/// How long an answer stands.
pub const FRESH: Duration = Duration::from_mins(2);

/// What the broker is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The account.
    pub account: AccountId,
    /// Its name with its id masked.
    pub name: String,
    /// The orders, each as it would be sent.
    pub orders: Vec<Value>,
}

impl Question {
    /// What to ask of `orders` at the live prices of `now`. `None` with
    /// nothing to ask: no account, no legs, or one with no price.
    #[must_use]
    pub fn of(
        live: &LivePrices,
        orders: &[DeskOrder],
        account: Option<&LiveAccount>,
        now: IstDateTime,
    ) -> Option<Self> {
        let account = account?;
        let orders: Vec<Value> = orders
            .iter()
            .map(|order| {
                let order = order.clone().at_market(false);
                let ticket =
                    order_gate::live_ticket_of(live, &order, Some(&account.id), now).ok()?;
                serde_json::from_slice(&ticket.body()).ok()
            })
            .collect::<Option<_>>()?;
        (!orders.is_empty()).then(|| Self {
            account: account.id.clone(),
            name: account.name.clone(),
            orders,
        })
    }

    /// Whether `other` asks of the same orders, at whatever prices.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        let unpriced = |orders: &[Value]| -> Vec<Value> {
            let mut orders = orders.to_vec();
            for order in &mut orders {
                if let Some(order) = order.as_object_mut() {
                    order.remove("price");
                }
            }
            orders
        };
        self.account == other.account && unpriced(&self.orders) == unpriced(&other.orders)
    }
}

/// The last answer, and what it was to.
#[derive(Debug, Clone, Default)]
pub struct Margins {
    known: Option<(Question, Held<BasketMargin>)>,
}

impl Margins {
    /// Drops an answer that is not to `wanted`; whether it did.
    pub fn follow(&mut self, wanted: Option<&Question>) -> bool {
        let kept = self
            .known
            .as_ref()
            .is_some_and(|(of, _)| wanted.is_some_and(|wanted| wanted.same(of)));
        !kept && self.known.take().is_some()
    }

    /// Whether to ask: nothing is known, or it is `old`.
    #[must_use]
    pub fn wants(&self, old: Option<Duration>) -> bool {
        self.known.is_none() || old.is_none_or(|old| old >= FRESH)
    }

    /// Takes the broker's answer to `of`.
    pub fn take(&mut self, of: Question, answer: Held<BasketMargin>) {
        self.known = Some((of, answer));
    }

    /// What to show while `wanted` is what the legs ask; `None` with nothing
    /// to ask, or at a broker that does not work it out.
    #[must_use]
    pub fn shown(&self, wanted: Option<&Question>) -> Option<Shown> {
        let wanted = wanted?;
        let value = |value: &str, note: Option<String>| {
            Some(Shown {
                value: value.to_owned(),
                saved: None,
                note,
            })
        };
        match self.known.as_ref().map(|(_, held)| held) {
            None => value(desk::NO_VALUE, None),
            Some(Held::Read(margin)) => Some(Shown {
                value: en_in::rupees(margin.together, 0),
                saved: margin
                    .saved()
                    .map(|saved| w::saved(&en_in::rupees(saved, 0))),
                note: Some(w::from(&wanted.name)),
            }),
            Some(Held::Unsupported | Held::NotAllowed) => None,
            Some(Held::SignInNeeded) => value(w::NOT_KNOWN, Some(w::SIGN_IN.to_owned())),
            Some(Held::Closed) => value(w::NOT_KNOWN, Some(w::CLOSED.to_owned())),
            Some(Held::NoAnswer) => value(w::NOT_KNOWN, None),
        }
    }
}

/// The margin as a screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// `₹48,200`, or that it is not known.
    pub value: String,
    /// `₹64,200 less with the hedge`.
    pub saved: Option<String>,
    /// Whose it is, or why there is none.
    pub note: Option<String>,
}

#[cfg(test)]
mod tests {
    use flinttrade_core::Decimal;
    use serde_json::json;

    use super::*;

    fn question(price: &str, quantity: u32) -> Question {
        Question {
            account: AccountId {
                adapter: "upstox".into(),
                account: "main".into(),
            },
            name: "Upstox ••••01".into(),
            orders: vec![json!({"symbol": "NIFTY", "quantity": quantity, "price": price})],
        }
    }

    fn margin(together: i64, apart: Option<i64>) -> Held<BasketMargin> {
        Held::Read(BasketMargin {
            together: Decimal::from(together),
            apart: apart.map(Decimal::from),
        })
    }

    #[test]
    fn an_answer_stays_while_only_prices_move_and_goes_with_the_legs() {
        let mut margins = Margins::default();
        assert!(margins.wants(None));
        margins.take(question("100", 75), margin(48_200, Some(112_400)));
        assert!(!margins.follow(Some(&question("101", 75))));
        assert!(!margins.wants(Some(Duration::from_secs(5))));
        assert!(margins.wants(Some(FRESH)));
        assert!(margins.follow(Some(&question("101", 150))));
        assert!(margins.wants(Some(Duration::ZERO)));
    }

    #[test]
    fn the_hedge_is_named_only_when_the_broker_gives_both() {
        let mut margins = Margins::default();
        let wanted = question("100", 75);
        let shown = |margins: &Margins| margins.shown(Some(&wanted));
        assert_eq!(shown(&margins).expect("waits").value, desk::NO_VALUE);
        margins.take(wanted.clone(), margin(48_200, Some(112_400)));
        let both = shown(&margins).expect("read");
        assert_eq!(both.value, "₹48,200");
        assert_eq!(both.saved.as_deref(), Some("₹64,200 less with the hedge"));
        margins.take(wanted.clone(), margin(48_200, None));
        assert_eq!(shown(&margins).expect("read").saved, None);
        margins.take(wanted.clone(), Held::NoAnswer);
        assert_eq!(shown(&margins).expect("said").value, w::NOT_KNOWN);
        margins.take(wanted.clone(), Held::Unsupported);
        assert_eq!(shown(&margins), None);
        assert_eq!(margins.shown(None), None);
    }
}
