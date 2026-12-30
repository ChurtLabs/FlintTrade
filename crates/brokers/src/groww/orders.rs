//! Groww's order requests, and what its refusals mean.
//!
//! - An order names its instrument by exchange, segment and trading symbol
//!   (`NSE_FNO|NIFTY29DEC2626000CE`), the names its books use.
//! - Every order carries a reference of FlintTrade's own, and Groww refuses
//!   one it has had before (`GA007`).
//! - Its documents know no after-market order, disclosed quantity or IOC, so
//!   an order that asks for one is refused here.
//! - They do not say what becomes of an order over the exchange's freeze
//!   quantity, so an exit over it is split here ([`pieces`]).

use std::collections::BTreeMap;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::groww::{
    from_groww_exchange, groww_error_kind, to_groww_exchange, to_groww_order_type,
    to_groww_product, to_groww_side,
};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use serde_json::{Value, json};

use super::client::Failed;
use crate::emergency::hash_of;
use crate::error::WriteError;
use crate::gated::PlaceFields;
use crate::number::whole;
use crate::request::{Exit, order_type, priced};
use crate::split::pieces;
use crate::transport::TransportError;

/// Blank or DAY, in any case and padding.
fn day_only(validity: Option<&str>) -> Result<(), WriteError> {
    match validity.unwrap_or_default().trim().to_uppercase().as_str() {
        "" | "DAY" => Ok(()),
        _ => Err(WriteError::UnsupportedValidity),
    }
}

fn undisclosed(units: &str) -> Result<(), WriteError> {
    if whole(units, 0) == Some(0) {
        Ok(())
    } else {
        Err(WriteError::PayloadInvalid("disclosed_quantity"))
    }
}

/// The exchange and the trading symbol in an instrument key.
fn instrument(key: &str) -> Result<(Exchange, &str), WriteError> {
    let named = || {
        let (market, symbol) = key.split_once('|')?;
        let (exchange, segment) = market.split_once('_')?;
        let exchange = from_groww_exchange(exchange, segment).ok()?;
        (!symbol.is_empty() && symbol.trim() == symbol).then_some((exchange, symbol))
    };
    named().ok_or(WriteError::InstrumentUnresolved)
}

/// The reference of piece `piece` of the order that consumed `gate_id`: no
/// two orders share one. Groww takes 8 to 20 letters and digits.
fn reference(gate_id: &str, piece: usize) -> String {
    let hash = hash_of(vec![("gate_id", GateValue::Text(gate_id.to_owned()))]);
    format!("FT{}{piece:02}", hash.get(..16).unwrap_or(&hash))
}

/// The orders that place `order`, which consumed `gate_id`, on the
/// instrument Groww names `key`. One order, but for an exit over `most`
/// units.
///
/// - `regular` or blank are placed;
/// - `iceberg` and `gtt` are not here yet; anything else is refused.
///
/// # Errors
///
/// [`WriteError`] for what Groww could not take.
pub(super) fn place(
    order: &PlaceFields,
    gate_id: &str,
    key: &str,
    most: Option<u64>,
) -> Result<Vec<Value>, WriteError> {
    match order.variety.trim().to_lowercase().as_str() {
        "regular" | "" => {}
        "iceberg" | "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    }
    let asked =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    let (venue, segment) = to_groww_exchange(asked).map_err(|_| WriteError::UnsupportedExchange)?;
    let (exchange, symbol) = instrument(key)?;
    if exchange != asked {
        return Err(WriteError::InstrumentUnresolved);
    }
    let side =
        Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
    let kind = order_type(&order.pricetype)?;
    let product = Product::from_code(&order.product.to_uppercase())
        .map_err(|_| WriteError::UnsupportedProduct)?;
    let quantity = whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?;
    undisclosed(&order.disclosed_quantity)?;
    day_only(order.validity.as_deref())?;
    let (price, trigger) = priced(kind, &order.price, &order.trigger_price)?;
    let mut whole_order = json!({
        "trading_symbol": symbol,
        "validity": "DAY",
        "exchange": venue,
        "segment": segment,
        "product": to_groww_product(product).map_err(|_| WriteError::UnsupportedProduct)?,
        "order_type": to_groww_order_type(kind),
        "transaction_type": to_groww_side(side),
    });
    add_prices(&mut whole_order, price, trigger);
    let sizes = match most.filter(|most| order.exit_only && *most > 0) {
        Some(most) => pieces(quantity, most)?,
        None => vec![quantity],
    };
    Ok(sizes
        .into_iter()
        .enumerate()
        .map(|(index, size)| {
            let mut piece = whole_order.clone();
            piece["quantity"] = json!(size);
            piece["order_reference_id"] = json!(reference(gate_id, index));
            piece
        })
        .collect())
}

fn add_prices(order: &mut Value, price: Option<Value>, trigger: Option<Value>) {
    if let Some(price) = price {
        order["price"] = price;
    }
    if let Some(trigger) = trigger {
        order["trigger_price"] = trigger;
    }
}

/// The market order `exit` asks for, its tag for a reference.
pub(super) fn exit(exit: &Exit) -> Result<Value, WriteError> {
    let (exchange, symbol) = instrument(&exit.key)?;
    let (venue, segment) =
        to_groww_exchange(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    if !(8..=20).contains(&exit.tag.len()) {
        return Err(WriteError::PayloadInvalid("emergency_tag"));
    }
    Ok(json!({
        "trading_symbol": symbol,
        "quantity": exit.quantity,
        "validity": "DAY",
        "exchange": venue,
        "segment": segment,
        "product": to_groww_product(exit.product()?).map_err(|_| WriteError::UnsupportedProduct)?,
        "order_type": "MARKET",
        "transaction_type": to_groww_side(exit.side),
        "order_reference_id": exit.tag,
    }))
}

/// What a change asks for.
#[derive(Debug, Clone)]
pub(super) struct Change {
    kind: OrderType,
    quantity: u64,
    price: Option<Value>,
    trigger: Option<Value>,
}

impl Change {
    /// The quantity must be given, and so must the prices the order's type
    /// takes. Groww does not say whether the quantity counts what has filled
    /// already; it is sent as all the order is for, as at every other broker.
    pub fn read(changes: &BTreeMap<String, GateValue>) -> Result<Self, WriteError> {
        let text = |name: &str| match changes.get(name) {
            Some(GateValue::Text(text)) => Some(text.clone()),
            Some(GateValue::Int(number)) => Some(number.to_string()),
            _ => None,
        };
        let kind = text("pricetype")
            .or_else(|| text("order_type"))
            .ok_or(WriteError::UnknownOrderType)?;
        let kind = order_type(&kind)?;
        let quantity = text("quantity")
            .and_then(|units| whole(&units, 1))
            .ok_or(WriteError::BadQuantity)?;
        let zero = || "0".to_owned();
        undisclosed(&text("disclosed_quantity").unwrap_or_else(zero))?;
        day_only(text("validity").as_deref())?;
        let (price, trigger) = priced(
            kind,
            &text("price").unwrap_or_else(zero),
            &text("trigger_price").unwrap_or_else(zero),
        )?;
        Ok(Self {
            kind,
            quantity,
            price,
            trigger,
        })
    }

    pub fn request(self, order_id: &str, segment: &str) -> Value {
        let mut request = json!({
            "groww_order_id": order_id,
            "segment": segment,
            "order_type": to_groww_order_type(self.kind),
            "quantity": self.quantity,
        });
        add_prices(&mut request, self.price, self.trigger);
        request
    }
}

/// FlintTrade's class for a refusal, and the status that stands for it.
/// Trouble of Groww's own is no answer about the order, whatever status it
/// comes with, and an order it has already is one that got through.
fn meaning(status: u16, code: &str, message: &str, path: &str) -> (BrokerErrorKind, u16) {
    match code {
        "GA000" | "GA003" => return (BrokerErrorKind::BrokerInternal, status.max(500)),
        "GA007" => return (BrokerErrorKind::OrderRejected, status.max(500)),
        _ if status >= 500 => return (BrokerErrorKind::BrokerInternal, status),
        _ => {}
    }
    // One that says no does so whatever it came with.
    let said = status.max(400);
    match groww_error_kind(status, message, path) {
        BrokerErrorKind::RateLimited => (BrokerErrorKind::RateLimited, 429),
        BrokerErrorKind::Unclassified if status == 403 => (BrokerErrorKind::AuthFailed, said),
        BrokerErrorKind::OrderRejected if code == "GA005" => (BrokerErrorKind::AuthFailed, said),
        kind => (kind, said),
    }
}

/// FlintTrade's error for a call that gave nothing. An answer that cannot be
/// read gives `unreadable`.
pub(super) fn write_error(failed: Failed, unreadable: WriteError) -> WriteError {
    match failed {
        Failed::NotSent => WriteError::Transport(TransportError::Refused),
        Failed::NoAnswer => WriteError::Transport(TransportError::Failed),
        Failed::Unreadable => unreadable,
        Failed::Refused {
            status,
            code,
            message,
            path,
        } => {
            let (kind, status) = meaning(status, &code, &message, &path);
            WriteError::Broker {
                kind,
                status,
                broker_code: if code.is_empty() {
                    status.to_string()
                } else {
                    code
                },
                message,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_order_and_piece_has_a_reference_of_its_own() {
        let of = |gate: &str, piece| reference(gate, piece);
        assert_eq!(of("gate-1", 0), of("gate-1", 0));
        for other in [of("gate-1", 1), of("gate-2", 0)] {
            assert_eq!(other.len(), 20);
            assert_ne!(other, of("gate-1", 0));
        }
    }
}
