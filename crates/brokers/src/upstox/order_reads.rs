//! What the checks before an order read from Upstox: prices, Greeks and the
//! margin calculator.

use std::collections::BTreeMap;

use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::upstox::to_upstox_product;
use flinttrade_core::codes::Product;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive as _;
use serde_json::{Map, Number, Value, json};

use super::UpstoxAccount;
use super::account::PRICE_PATH;
use super::mapping::is_share;
use crate::account::{BasketMargin, Call, MarginFor, OrderReads, ReadError};
use crate::number::parse_decimal;
use crate::signin::BrokerSession;
use crate::transport::{Method, Request};

const GREEKS_PATH: &str = "/v3/market-quote/option-greek";
const MARGIN_PATH: &str = "/v2/charges/margin";
/// Instruments in one question, the most Upstox takes.
const MOST_PRICES: usize = 500;
const MOST_GREEKS: usize = 50;
/// Orders in one question of the margin calculator.
const MOST_LEGS: usize = 20;

/// A number exactly as Upstox writes it; `None` when it is not there or is
/// not one.
fn number(row: &Map<String, Value>, name: &str) -> Option<Decimal> {
    match row.get(name)? {
        Value::Number(number) => parse_decimal(&number.to_string()),
        Value::String(text) => parse_decimal(text),
        _ => None,
    }
}

/// `order` as the margin calculator takes it.
fn asked(order: &MarginFor) -> Result<Value, ReadError> {
    let product = match order.product {
        Product::Mtf if is_share(&order.instrument) => "MTF",
        product => to_upstox_product(product).map_err(|_| ReadError::Unsupported)?,
    };
    let mut asked = json!({
        "instrument_key": order.instrument,
        "quantity": order.units,
        "product": product,
        "transaction_type": order.side.code(),
    });
    if let Some(price) = order.price {
        let price: Number = price
            .normalize()
            .to_string()
            .parse()
            .map_err(|_| ReadError::Unsupported)?;
        asked["price"] = Value::Number(price);
    }
    Ok(asked)
}

impl UpstoxAccount {
    /// What `orders` need, and what of it is left once their hedge is
    /// counted.
    async fn margins(
        &self,
        session: &BrokerSession,
        orders: &[MarginFor],
    ) -> Result<(Decimal, Decimal), ReadError> {
        let asked: Vec<Value> = orders.iter().map(asked).collect::<Result<_, _>>()?;
        let request = Request {
            method: Method::Post,
            path: MARGIN_PATH,
            query: Vec::new(),
            body: Some(json!({ "instruments": asked }).to_string()),
        };
        let answer = self.answered(&session.token, &request).await?;
        let data = answer
            .get("data")
            .and_then(Value::as_object)
            .ok_or(ReadError::Unreadable)?;
        // Orders that block nothing answer zero; less is a mistake.
        let figure = |name| {
            number(data, name)
                .filter(|figure| *figure >= Decimal::ZERO)
                .ok_or(ReadError::Unreadable)
        };
        Ok((figure("required_margin")?, figure("final_margin")?))
    }

    /// What `read` makes of each instrument's row, by its key.
    async fn quotes<T>(
        &self,
        session: &BrokerSession,
        path: &'static str,
        instruments: &[String],
        most: usize,
        read: impl Fn(&Map<String, Value>) -> Option<T>,
    ) -> Result<BTreeMap<String, T>, ReadError> {
        let mut found = BTreeMap::new();
        for some in instruments.chunks(most) {
            let query = vec![("instrument_key", some.join(","))];
            let answer = self.ask(&session.token, path, query).await?;
            let rows = answer
                .get("data")
                .and_then(Value::as_object)
                .ok_or(ReadError::Unreadable)?;
            for row in rows.values().filter_map(Value::as_object) {
                let Some(key) = row.get("instrument_token").and_then(Value::as_str) else {
                    return Err(ReadError::Unreadable);
                };
                if let Some(quote) = read(row)
                    && found.insert(key.to_owned(), quote).is_some()
                {
                    return Err(ReadError::Unreadable);
                }
            }
        }
        Ok(found)
    }
}

impl OrderReads for UpstoxAccount {
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(
            self.quotes(session, PRICE_PATH, instruments, MOST_PRICES, |row| {
                Some(Price {
                    last: number(row, "last_price")?,
                    previous_close: number(row, "cp"),
                })
            }),
        )
    }

    fn greeks<'a>(
        &'a self,
        session: &'a BrokerSession,
        options: &'a [String],
    ) -> Call<'a, BTreeMap<String, Greek>, ReadError> {
        Box::pin(
            self.quotes(session, GREEKS_PATH, options, MOST_GREEKS, |row| {
                Some(Greek {
                    delta: number(row, "delta")?.to_f64()?,
                    vega: number(row, "vega")?.to_f64()?,
                })
            }),
        )
    }

    fn margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        order: &'a MarginFor,
    ) -> Call<'a, Decimal, ReadError> {
        Box::pin(async move {
            let orders = std::slice::from_ref(order);
            let (required, last) = self.margins(session, orders).await?;
            Ok(required.max(last))
        })
    }

    fn most_in_basket(&self) -> usize {
        MOST_LEGS
    }

    fn basket_margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        orders: &'a [MarginFor],
    ) -> Call<'a, BasketMargin, ReadError> {
        Box::pin(async move {
            let (required, last) = self.margins(session, orders).await?;
            Ok(BasketMargin {
                together: last,
                apart: Some(required),
            })
        })
    }
}
