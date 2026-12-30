//! Delta's order requests, as JSON bodies, and what its refusals mean.
//!
//! - A size is a whole number of contracts, and prices are text.
//! - An exit says `reduce_only`: Delta then only closes, and never opens the
//!   other way.
//! - A stop is triggered by Delta's mark price, as in the Python gateway: one
//!   odd trade does not set it off.
//! - Spot pairs (`BTC_INR`) are refused: what one unit of a spot order's size
//!   is worth is not proven.

use std::collections::BTreeMap;

use flinttrade_core::brokers::delta::{
    delta_error_kind, to_delta_exchange, to_delta_order_type, to_delta_side, to_delta_symbol,
    to_delta_validity,
};
use flinttrade_core::brokers::{BrokerErrorKind, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::client::Failed;
use super::reads;
use crate::error::WriteError;
use crate::gated::PlaceFields;
use crate::number::{json_number, parse_decimal, whole};
use crate::transport::TransportError;

/// The longest `client_order_id`.
const TAG_LENGTH: usize = 32;
const TRIGGERED_BY: &str = "mark_price";

fn order_type(code: &str) -> Result<OrderType, WriteError> {
    OrderType::from_code(&code.trim().to_uppercase()).map_err(|_| WriteError::UnknownOrderType)
}

/// DAY when none is given, which at Delta is good till cancelled, or IOC.
fn validity(code: Option<&str>) -> Result<&'static str, WriteError> {
    let validity = match code.unwrap_or_default().trim().to_uppercase().as_str() {
        "" | "DAY" => Validity::Day,
        "IOC" => Validity::Ioc,
        _ => return Err(WriteError::UnsupportedValidity),
    };
    to_delta_validity(validity).map_err(|_| WriteError::UnsupportedValidity)
}

/// Adds the prices `kind` takes to `body`. One it does not take is left out,
/// and one it needs must be above zero.
fn priced(body: &mut Value, kind: OrderType, price: &str, trigger: &str) -> Result<(), WriteError> {
    let read = |text: &str| parse_decimal(text).ok_or(WriteError::BadPrice);
    let limits = matches!(kind, OrderType::Limit | OrderType::StopLimit);
    let stops = matches!(kind, OrderType::StopLimit | OrderType::StopMarket);
    for (name, taken, value) in [
        ("limit_price", limits, read(price)?),
        ("stop_price", stops, read(trigger)?),
    ] {
        if taken {
            if value <= Decimal::ZERO {
                return Err(WriteError::BadPrice);
            }
            body[name] = json!(json_number(value));
        }
    }
    Ok(())
}

fn tag(tag: &str) -> Result<Option<&str>, WriteError> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    if tag.len() > TAG_LENGTH || !tag.bytes().all(plain) {
        return Err(WriteError::PayloadInvalid("tag"));
    }
    Ok(Some(tag).filter(|tag| !tag.is_empty()))
}

/// The order number `id` is; Delta's are whole numbers.
pub(super) fn number(id: &str) -> Result<u64, WriteError> {
    id.parse().map_err(|_| WriteError::BadOrderId)
}

/// The body that places `order`.
///
/// # Errors
///
/// [`WriteError`] for what Delta could not take.
pub(super) fn place(order: &PlaceFields, tagged: &str) -> Result<Value, WriteError> {
    match order.variety.trim().to_lowercase().as_str() {
        "regular" | "" => {}
        "bracket" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    }
    // Delta could hold both with the order, which is not here yet: never
    // dropped unsaid.
    for held in [&order.stop_loss_price, &order.target_price] {
        if !parse_decimal(held).is_some_and(|price| price.is_zero()) {
            return Err(WriteError::VarietyNotPorted);
        }
    }
    let exchange =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    to_delta_exchange(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    let symbol = to_delta_symbol(&order.symbol).map_err(|_| WriteError::InstrumentUnresolved)?;
    let product = Product::from_code(&order.product.to_uppercase());
    if product != Ok(Product::Nrml) || reads::product(symbol) != Product::Nrml {
        return Err(WriteError::UnsupportedProduct);
    }
    let side =
        Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
    let kind = order_type(&order.pricetype)?;
    let size = whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?;
    if whole(&order.disclosed_quantity, 0) != Some(0) {
        return Err(WriteError::PayloadInvalid("disclosed_quantity"));
    }
    if order.market_protection == Some(true) {
        return Err(WriteError::MarketProtectionRefused);
    }
    let (order_type, stop) = to_delta_order_type(kind);
    let mut body = json!({
        "product_symbol": symbol,
        "size": size,
        "side": to_delta_side(side),
        "order_type": order_type,
        "time_in_force": validity(order.validity.as_deref())?,
        "reduce_only": order.exit_only,
    });
    if let Some(stop) = stop {
        body["stop_order_type"] = json!(stop);
        body["stop_trigger_method"] = json!(TRIGGERED_BY);
    }
    priced(&mut body, kind, &order.price, &order.trigger_price)?;
    if let Some(tag) = tag(tagged)? {
        body["client_order_id"] = json!(tag);
    }
    Ok(body)
}

/// The order a change is made to, as Delta has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Changed {
    pub product_id: u64,
    pub kind: OrderType,
    pub validity: Option<String>,
    /// Whether its trigger follows the price.
    pub trails: bool,
    pub post_only: bool,
}

/// What a change asks for.
#[derive(Debug, Clone)]
pub(super) struct Change {
    kind: OrderType,
    validity: Option<&'static str>,
    /// Its size and prices.
    body: Value,
}

impl Change {
    /// The size must be given, and so must the prices the order's type
    /// takes. Delta reads the size as the whole order's, filled part
    /// included, as FlintTrade does.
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
        let size = text("quantity")
            .and_then(|size| whole(&size, 1))
            .ok_or(WriteError::BadQuantity)?;
        if text("disclosed_quantity").is_some_and(|units| whole(&units, 0) != Some(0)) {
            return Err(WriteError::PayloadInvalid("disclosed_quantity"));
        }
        let zero = || "0".to_owned();
        let mut body = json!({ "size": size });
        priced(
            &mut body,
            kind,
            &text("price").unwrap_or_else(zero),
            &text("trigger_price").unwrap_or_else(zero),
        )?;
        let validity = text("validity").map(|code| validity(Some(&code)));
        Ok(Self {
            kind,
            validity: validity.transpose()?,
            body,
        })
    }

    /// The body that makes the change to `order`. Its type, its validity and
    /// a trigger that trails are not Delta's to change.
    pub fn request(self, id: u64, order: &Changed) -> Result<Value, WriteError> {
        if order.kind != self.kind {
            return Err(WriteError::PayloadInvalid("pricetype"));
        }
        if order.trails {
            return Err(WriteError::PayloadInvalid("trigger_price"));
        }
        if let (Some(asked), Some(has)) = (self.validity, &order.validity)
            && asked != has
        {
            return Err(WriteError::UnsupportedValidity);
        }
        let mut body = self.body;
        body["id"] = json!(id);
        body["product_id"] = json!(order.product_id);
        if order.post_only {
            // Left out, Delta could take it for an order that may trade at
            // once.
            body["post_only"] = json!(true);
        }
        Ok(body)
    }
}

/// What an emergency exit asks for, read from its signed payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Exit {
    /// Delta's number for the contract.
    pub product_id: String,
    symbol: String,
    pub buys: bool,
    pub size: u64,
    tag: String,
}

impl Exit {
    pub fn read(fields: &BTreeMap<String, GateValue>) -> Result<Self, WriteError> {
        let text = |name: &'static str| match fields.get(name) {
            Some(GateValue::Text(text)) if !text.trim().is_empty() => Ok(text.clone()),
            _ => Err(WriteError::PayloadInvalid(name)),
        };
        let exit = Self {
            product_id: text("instrument_token")?,
            symbol: text("symbol")?,
            buys: match text("action")?.as_str() {
                "BUY" => true,
                "SELL" => false,
                _ => return Err(WriteError::UnknownSide),
            },
            size: whole(&text("quantity")?, 1).ok_or(WriteError::BadQuantity)?,
            tag: text("emergency_tag")?,
        };
        tag(&exit.tag)?;
        Ok(exit)
    }

    /// One market order that can only close. What it cannot fill at once is
    /// cancelled, and asked for again.
    pub fn request(&self) -> Value {
        json!({
            "product_symbol": self.symbol,
            "size": self.size,
            "side": to_delta_side(if self.buys { Side::Buy } else { Side::Sell }),
            "order_type": "market_order",
            "time_in_force": "ioc",
            "reduce_only": true,
            "client_order_id": self.tag,
        })
    }
}

/// FlintTrade's class for a refusal.
fn kind_of(status: u16, code: &str, message: &str) -> BrokerErrorKind {
    match code {
        "invalid_api_key" | "Signature Mismatch" => BrokerErrorKind::SessionExpired,
        // Older than the five seconds Delta allows. The key is still good.
        "SignatureExpired" => BrokerErrorKind::Timeout,
        // An address not on the key's list, or a permission it lacks.
        _ if matches!(status, 401 | 403) => BrokerErrorKind::AuthFailed,
        "insufficient_commission" => BrokerErrorKind::InsufficientFunds,
        "invalid_contract" => BrokerErrorKind::InvalidSymbol,
        // About what the book offers, not about the size asked for.
        "order_size_exceed_available" | "order_size_not_available_in_orderbook" => {
            BrokerErrorKind::OrderRejected
        }
        _ => delta_error_kind(status, code, message),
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
        } => {
            // `"success": false` is a refusal whatever it came with.
            let status = if status < 400 { 400 } else { status };
            WriteError::Broker {
                kind: kind_of(status, &code, &message),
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
