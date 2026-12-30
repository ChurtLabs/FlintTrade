//! Kotak Neo's order requests, and what its answers mean.
//!
//! - An order names its instrument by its trading symbol, not by the token
//!   the books go by.
//! - Everything goes as text, in the form field `jData`.
//! - Market protection is always off, as Kotak's own SDK has it.
//! - Kotak brings an order's tag back in its book, and does not say that a
//!   second order with the same tag is refused.

use std::collections::BTreeMap;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::kotakneo::{
    to_kotakneo_order_type, to_kotakneo_product, to_kotakneo_side,
};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use serde_json::{Value, json};

use super::client::Failed;
use super::reads;
use crate::error::WriteError;
use crate::gated::{PlaceFields, is_canonical_order_id};
use crate::number::whole;
use crate::request::{Exit, order_type, priced};
use crate::split::pieces;
use crate::transport::TransportError;

/// What Kotak's own SDK says an order came from.
const SOURCE: &str = "NEOTRADEAPI";

/// Kotak's word for an order for after the market.
pub(super) const fn after_market(amo: bool) -> &'static str {
    if amo { "YES" } else { "NO" }
}

/// DAY or IOC in any case and padding; `None` when none is given.
fn validity(value: Option<&str>) -> Result<Option<&'static str>, WriteError> {
    match value.unwrap_or_default().trim().to_uppercase().as_str() {
        "" => Ok(None),
        "DAY" => Ok(Some("DAY")),
        "IOC" => Ok(Some("IOC")),
        _ => Err(WriteError::UnsupportedValidity),
    }
}

/// A price as Kotak takes it, "0" for one its order type has not.
fn text(price: Option<Value>) -> Value {
    json!(price.map_or_else(|| "0".to_owned(), |price| price.to_string()))
}

/// The segment and exchange of an instrument orders go out for. What a
/// commodity's quantity counts in is not documented, so none is ordered.
pub(super) fn traded(key: &str) -> Result<(&str, Exchange), WriteError> {
    let (segment, exchange, _) = reads::instrument(key).ok_or(WriteError::InstrumentUnresolved)?;
    match exchange {
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo => Ok((segment, exchange)),
        _ => Err(WriteError::UnsupportedExchange),
    }
}

/// Shares are bought for delivery, for the day or with Kotak's money, and
/// contracts on margin or for the day. Funded shares are not sold first:
/// `allowed` is for a purchase or an exit. Kotak does not say which shares and
/// accounts it funds, so it is Kotak that refuses one it does not.
fn product_on(
    exchange: Exchange,
    product: Product,
    allowed: bool,
) -> Result<&'static str, WriteError> {
    let share = matches!(exchange, Exchange::Nse | Exchange::Bse);
    let goes = match product {
        Product::Mis => true,
        Product::Cnc => share,
        Product::Nrml => !share,
        Product::Mtf => share && allowed,
    };
    if goes {
        Ok(to_kotakneo_product(product))
    } else {
        Err(WriteError::UnsupportedProduct)
    }
}

/// The orders that place `order` on the instrument Kotak names `key`, and
/// calls `symbol` in an order. One order, but for an exit over `most` units.
///
/// - `regular`, `amo` or blank are placed;
/// - `iceberg` and `gtt` are not here yet; anything else is refused.
///
/// # Errors
///
/// [`WriteError`] for what Kotak could not take.
pub(super) fn place(
    order: &PlaceFields,
    key: &str,
    symbol: &str,
    most: Option<u64>,
) -> Result<Vec<Value>, WriteError> {
    let amo = match order.variety.trim().to_lowercase().as_str() {
        "regular" | "" => false,
        "amo" => true,
        "iceberg" | "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    };
    let asked =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    let (segment, exchange) = traded(key)?;
    if exchange != asked {
        return Err(WriteError::InstrumentUnresolved);
    }
    let side =
        Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
    let kind = order_type(&order.pricetype)?;
    let product = Product::from_code(&order.product.to_uppercase())
        .map_err(|_| WriteError::UnsupportedProduct)?;
    let quantity = whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?;
    let disclosed = whole(&order.disclosed_quantity, 0).ok_or(WriteError::BadDisclosedQuantity)?;
    if disclosed > quantity {
        return Err(WriteError::DisclosedOverQuantity);
    }
    let (price, trigger) = priced(kind, &order.price, &order.trigger_price)?;
    let whole_order = json!({
        "am": after_market(amo),
        "es": segment,
        "mp": "0",
        "os": SOURCE,
        "pc": product_on(exchange, product, side == Side::Buy || order.exit_only)?,
        "pr": text(price),
        "pt": to_kotakneo_order_type(kind),
        "rt": validity(order.validity.as_deref())?.unwrap_or("DAY"),
        "tp": text(trigger),
        "ts": symbol,
        "tt": to_kotakneo_side(side),
    });
    let sizes = match most.filter(|most| order.exit_only && *most > 0) {
        Some(most) => pieces(quantity, most)?,
        None => vec![quantity],
    };
    let sized = |size: u64| {
        let mut piece = whole_order.clone();
        piece["qt"] = json!(size.to_string());
        piece["dq"] = json!(disclosed.min(size).to_string());
        piece
    };
    Ok(sizes.into_iter().map(sized).collect())
}

/// The market order `exit` asks for, for what Kotak calls `symbol`.
pub(super) fn exit(exit: &Exit, symbol: &str) -> Result<Value, WriteError> {
    let (segment, exchange) = traded(&exit.key)?;
    Ok(json!({
        "am": after_market(false),
        "dq": "0",
        "es": segment,
        "ig": exit.tag,
        "mp": "0",
        "os": SOURCE,
        "pc": product_on(exchange, exit.product()?, true)?,
        "pr": "0",
        "pt": to_kotakneo_order_type(OrderType::Market),
        "qt": exit.quantity.to_string(),
        "rt": "DAY",
        "tp": "0",
        "ts": symbol,
        "tt": to_kotakneo_side(exit.side),
    }))
}

/// What a change leaves as the order has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Standing {
    pub amo: bool,
    pub disclosed: u64,
    pub validity: Option<String>,
}

/// What a change asks for.
#[derive(Debug, Clone)]
pub(super) struct Change {
    kind: OrderType,
    quantity: u64,
    disclosed: Option<u64>,
    price: Option<Value>,
    trigger: Option<Value>,
    validity: Option<&'static str>,
}

impl Change {
    /// Kotak takes the whole order again: the quantity must be given, and so
    /// must the prices its type takes. Kotak does not say whether the
    /// quantity counts what has filled already; it is sent as all the order
    /// is for, as at every other broker.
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
        let disclosed = text("disclosed_quantity")
            .map(|units| whole(&units, 0).ok_or(WriteError::BadDisclosedQuantity))
            .transpose()?;
        if disclosed.is_some_and(|units| units > quantity) {
            return Err(WriteError::DisclosedOverQuantity);
        }
        let zero = || "0".to_owned();
        let (price, trigger) = priced(
            kind,
            &text("price").unwrap_or_else(zero),
            &text("trigger_price").unwrap_or_else(zero),
        )?;
        Ok(Self {
            kind,
            quantity,
            disclosed,
            price,
            trigger,
            validity: validity(text("validity").as_deref())?,
        })
    }

    /// The request for the order `id`, which stands as `order`.
    pub fn request(self, id: &str, order: &Standing) -> Result<Value, WriteError> {
        let stands = validity(order.validity.as_deref())?.unwrap_or("DAY");
        let kept = order.disclosed.min(self.quantity);
        Ok(json!({
            "am": after_market(order.amo),
            "dq": self.disclosed.unwrap_or(kept).to_string(),
            "mp": "0",
            "no": id,
            "os": SOURCE,
            "pr": text(self.price),
            "pt": to_kotakneo_order_type(self.kind),
            "qt": self.quantity.to_string(),
            "tp": text(self.trigger),
            "vd": self.validity.unwrap_or(stands),
        }))
    }
}

/// The id of the order an answer says was taken. Only a whole yes is one.
pub(super) fn placed(answer: &Value) -> Result<String, WriteError> {
    let yes = answer["stat"]
        .as_str()
        .is_some_and(|said| said.eq_ignore_ascii_case("Ok"))
        && answer["stCode"] == 200;
    answer["nOrdNo"]
        .as_str()
        .filter(|id| yes && is_canonical_order_id(id))
        .map(ToOwned::to_owned)
        .ok_or(WriteError::AckInvalid)
}

/// Whether a change or a cancel of the order `id` was taken.
pub(super) fn done(answer: &Value, id: &str) -> Result<(), WriteError> {
    if placed(answer)? == id {
        Ok(())
    } else {
        Err(WriteError::AckInvalid)
    }
}

/// FlintTrade's class for a refusal, and the status that stands for it.
/// Kotak lists no codes for its own trouble, so words that tell of it leave
/// the outcome open, as a server's error does.
fn meaning(status: i64, code: &str, message: &str) -> (BrokerErrorKind, u16) {
    let message = message.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if status == 408 || (500..600).contains(&status) || says(&["internal", "timeout", "timed out"])
    {
        return (BrokerErrorKind::BrokerInternal, 500);
    }
    match status {
        429 => (BrokerErrorKind::RateLimited, 429),
        401 | 403 => (BrokerErrorKind::SessionExpired, 401),
        // Neither a yes nor a no.
        ..=399 if code.is_empty() => (BrokerErrorKind::BrokerInternal, 500),
        _ if says(&["insufficient", "margin"]) => (BrokerErrorKind::InsufficientFunds, 400),
        _ => (BrokerErrorKind::OrderRejected, 400),
    }
}

/// FlintTrade's error for a call that gave nothing. An answer that cannot be
/// read gives `unreadable`.
pub(super) fn write_error(failed: Failed, unreadable: WriteError) -> WriteError {
    match failed {
        Failed::NotSent => WriteError::Transport(TransportError::Refused),
        Failed::NoAnswer => WriteError::Transport(TransportError::Failed),
        // Kotak has no such answer to a write.
        Failed::Unreadable | Failed::NoData => unreadable,
        Failed::Refused {
            status,
            code,
            message,
        } => {
            let (kind, stands_for) = meaning(status, &code, &message);
            WriteError::Broker {
                kind,
                status: stands_for,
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
