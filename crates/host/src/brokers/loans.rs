//! `GET …/<broker>/<account>/mtf-loans`: what the broker has lent on each
//! margin-funded position (MTF) and what a day of it costs.
//!
//! No broker says either, so both are estimates. The person's own part is
//! what the broker's margin calculator asks today for buying the same shares
//! at the price paid; the rest of what was paid is the loan. What was asked on
//! the day they were bought may have differed.

use flinttrade_brokers::ReadError;
use flinttrade_brokers::account::MarginFor;
use flinttrade_core::Decimal;
use flinttrade_core::accounts::loan::{self, LoanRate};
use flinttrade_core::brokers::Broker;
use flinttrade_core::codes::{Product, Side};
use http::{Response, StatusCode};
use serde_json::{Value, json};

use super::{BrokerRoutes, READ_SCOPE, Refusal, answer};
use crate::link::AccountRef;
use crate::proxy::Body;

fn unavailable(reason: &str) -> Refusal {
    Box::new(answer(
        StatusCode::CONFLICT,
        json!({"error": "mtf_loans_unavailable", "reason": reason}),
    ))
}

fn text(figure: Decimal) -> String {
    figure.normalize().to_string()
}

/// What was paid for a position, and the person's own part of it.
struct Paid {
    value: Decimal,
    own: Decimal,
    lent: Decimal,
}

fn add(sums: Option<Paid>, more: Option<&Paid>) -> Option<Paid> {
    let (sums, more) = (sums?, more?);
    Some(Paid {
        value: sums.value.checked_add(more.value)?,
        own: sums.own.checked_add(more.own)?,
        lent: sums.lent.checked_add(more.lent)?,
    })
}

fn told(paid: Option<&Paid>) -> Value {
    json!({
        "value": paid.map(|paid| text(paid.value)),
        "own": paid.map(|paid| text(paid.own)),
        "loan": paid.map(|paid| text(paid.lent)),
    })
}

impl BrokerRoutes {
    /// What the account's broker has lent, position by position.
    pub(super) async fn mtf_loans(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        self.accounts.wake().await;
        let (Some(at), Some(broker), Some(session)) = (
            Broker::from_code(&account.adapter),
            self.accounts.broker(&account.adapter),
            self.accounts.session(account),
        ) else {
            return Err(unavailable(ReadError::SignInNeeded.code()));
        };
        let failed = |why: ReadError| {
            if why == ReadError::SignInNeeded {
                self.accounts.ended(account, &session);
            }
            unavailable(why.code())
        };
        let book = broker.positions(&session).await.map_err(failed)?;
        let mut sums = book.is_whole().then_some(Paid {
            value: Decimal::ZERO,
            own: Decimal::ZERO,
            lent: Decimal::ZERO,
        });
        let mut rows = Vec::new();
        for held in &book.rows {
            if held.product != Product::Mtf || held.quantity <= Decimal::ZERO {
                continue;
            }
            let bought = held.average_price.filter(|price| *price > Decimal::ZERO);
            let units = held
                .quantity
                .is_integer()
                .then(|| i64::try_from(held.quantity).ok())
                .flatten();
            let paid = match (bought, units) {
                (Some(price), Some(units)) => {
                    let order = MarginFor {
                        instrument: held.instrument.clone(),
                        side: Side::Buy,
                        product: Product::Mtf,
                        units,
                        price: Some(price),
                    };
                    match broker.margin(&session, &order).await {
                        Ok(asked) => price
                            .checked_mul(held.quantity)
                            .and_then(|value| {
                                let own = asked.min(value);
                                let lent = loan::lent(value, own)?;
                                Some(Paid { value, own, lent })
                            })
                            // Nothing asked of the person is no answer: a
                            // funded share always needs some of their money.
                            .filter(|paid| paid.own > Decimal::ZERO)
                            .ok_or(ReadError::Unreadable.code()),
                        Err(ReadError::SignInNeeded) => {
                            return Err(failed(ReadError::SignInNeeded));
                        }
                        Err(why) => Err(why.code()),
                    }
                }
                (None, _) => Err("price_not_given"),
                (_, None) => Err(ReadError::Unreadable.code()),
            };
            sums = add(sums, paid.as_ref().ok());
            let mut row = told(paid.as_ref().ok());
            row["exchange"] = json!(held.exchange.code());
            row["symbol"] = json!(held.symbol);
            row["instrument"] = json!(held.instrument);
            row["quantity"] = json!(text(held.quantity));
            row["average_price"] = json!(bought.map(text));
            row["reason"] = json!(paid.as_ref().err());
            rows.push(row);
        }
        // Signed out here while the broker was being asked: say nothing.
        self.allowed(request, READ_SCOPE)?;
        let rate = LoanRate::of(at);
        let a_day = sums
            .as_ref()
            .and_then(|sums| rate.as_ref()?.a_day(sums.lent));
        let mut data = told(sums.as_ref());
        data["estimate"] = json!(true);
        data["positions"] = json!(rows);
        data["interest_a_day"] = json!(a_day.map(text));
        data["rate"] =
            json!(rate.map(|rate| {
                json!({"source": rate.source, "read_on": rate.read_on.to_string()})
            }));
        Ok(answer(
            StatusCode::OK,
            json!({"status": "success", "data": data, "read_at": self.clock.now()}),
        ))
    }
}
