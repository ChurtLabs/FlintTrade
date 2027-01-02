//! `POST …/<broker>/<account>/basket-margin`: what the broker would block for
//! several orders placed together, with what each saves the others taken off.
//!
//! It only asks the broker's margin calculator. Nothing is placed, and what
//! the account holds already is not counted.

use flinttrade_brokers::ReadError;
use flinttrade_brokers::account::MarginFor;
use flinttrade_core::Decimal;
use flinttrade_core::brokers::{Broker, is_uncounted};
use flinttrade_core::codes::{Exchange, OrderType};
use flinttrade_engine::live::OrderBody;
use http::{Response, StatusCode};
use serde_json::{Value, json};

use super::{BrokerRoutes, READ_SCOPE, Refusal, answer, refuse};
use crate::link::AccountRef;
use crate::reply::Body;

fn unavailable(reason: &str) -> Refusal {
    Box::new(answer(
        StatusCode::CONFLICT,
        json!({"error": "basket_margin_unavailable", "reason": reason}),
    ))
}

/// The orders in `body`, each written as for `orders/place`.
fn orders(body: &Value) -> Option<Vec<OrderBody>> {
    let rows = body.get("orders")?.as_array()?;
    let orders: Option<Vec<OrderBody>> = rows
        .iter()
        .map(|row| {
            let order = OrderBody::read(row.as_object()?).ok()?;
            (order.quantity > 0).then_some(order)
        })
        .collect();
    orders.filter(|orders| !orders.is_empty())
}

impl BrokerRoutes {
    /// What the account's broker would block for the orders in `body`.
    pub(super) async fn basket_margin(
        &self,
        request: &flinttrade_engine::Request,
        account: &AccountRef,
        body: &Value,
    ) -> Result<Response<Body>, Refusal> {
        self.allowed(request, READ_SCOPE)?;
        let orders = orders(body)
            .ok_or_else(|| Box::new(refuse(StatusCode::BAD_REQUEST, "basket_invalid")))?;
        let unsupported = || unavailable(ReadError::Unsupported.code());
        let at = Broker::from_code(&account.adapter).ok_or_else(unsupported)?;
        let broker = self
            .accounts
            .broker(&account.adapter)
            .ok_or_else(unsupported)?;
        match broker.most_in_basket() {
            0 => return Err(unsupported()),
            most if orders.len() > most => return Err(unavailable("too_many_orders")),
            _ => {}
        }
        let (names, now) = (self.accounts.names().of(at), self.clock.now());
        let asked = orders
            .iter()
            .map(|order| {
                if Exchange::from_code(&order.exchange).is_ok_and(is_uncounted) {
                    return Err(unavailable("quantity_unit_unproven"));
                }
                Ok(MarginFor {
                    instrument: names
                        .key(&order.exchange, &order.symbol, now)
                        .ok_or_else(|| unavailable("contract_unknown"))?,
                    side: order.side,
                    product: order.product,
                    units: order.quantity,
                    price: matches!(order.order_type, OrderType::Limit | OrderType::StopLimit)
                        .then_some(order.price)
                        .filter(|price| *price > Decimal::ZERO),
                })
            })
            .collect::<Result<Vec<_>, Refusal>>()?;
        self.accounts.wake().await;
        let session = self
            .accounts
            .session(account)
            .ok_or_else(|| unavailable(ReadError::SignInNeeded.code()))?;
        let read = broker.basket_margin(&session, &asked).await;
        // Signed out here while the broker was being asked: say nothing.
        self.allowed(request, READ_SCOPE)?;
        let margin = read.map_err(|why| {
            if why == ReadError::SignInNeeded {
                self.accounts.ended(account, &session);
            }
            unavailable(why.code())
        })?;
        let text = |figure: Decimal| figure.normalize().to_string();
        Ok(answer(
            StatusCode::OK,
            json!({"status": "success", "data": {
                "together": text(margin.together),
                "apart": margin.apart.map(text),
            }}),
        ))
    }
}
