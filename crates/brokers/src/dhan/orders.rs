//! Dhan's order requests, and what its refusals mean.
//!
//! - An order names its instrument by segment and security id
//!   (`NSE_FNO|43210`), the ids its books use.
//! - Dhan turns every market order into a limit inside its own price
//!   protection. It does not say how far that is, nor what becomes of a part
//!   that does not fill: the order book is what tells.
//! - It splits an order at an address of its own, whose answer its documents
//!   do not show, so an exit over the freeze quantity is split here
//!   ([`pieces`]).
//! - What a currency order counts in is not documented, so none is sent.

use std::collections::BTreeMap;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::dhan::{
    dhan_rejection, from_dhan_exchange, to_dhan_instrument, to_dhan_order_type, to_dhan_product,
    to_dhan_side,
};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;
use serde_json::{Number, Value, json};

use super::client::Failed;
use crate::error::WriteError;
use crate::gated::PlaceFields;
use crate::kept::{KeptExit, WHOLE_VARIETY};
use crate::number::{json_number, parse_decimal, whole};
use crate::request::{Exit, order_type, priced};
use crate::split::pieces;
use crate::transport::TransportError;

/// Dhan's longest correlation id.
const TAG_LENGTH: usize = 30;

/// What a cancel has to know of an order: Dhan keeps four books.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    /// An order of its own.
    Regular,
    /// An entry with a target and a stop.
    Super,
    /// A trigger that rests for up to a year.
    Forever,
    /// A trigger on a price or an indicator.
    Alert,
}

impl Family {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Super => "super",
            Self::Forever => "forever",
            Self::Alert => "alert",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [Self::Regular, Self::Super, Self::Forever, Self::Alert]
            .into_iter()
            .find(|family| family.code() == code)
    }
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

/// How Dhan is told that an order has no such price.
fn none() -> Value {
    json!(0)
}

fn tag(tag: &str) -> Result<Option<&str>, WriteError> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'_' | b'-');
    if tag.len() > TAG_LENGTH || !tag.bytes().all(plain) {
        return Err(WriteError::PayloadInvalid("tag"));
    }
    Ok(Some(tag).filter(|tag| !tag.is_empty()))
}

/// The exchange, segment and security id in an instrument key.
fn instrument(key: &str) -> Result<(Exchange, &'static str, String), WriteError> {
    let (segment, id) = key
        .split_once('|')
        .ok_or(WriteError::InstrumentUnresolved)?;
    let exchange = from_dhan_exchange(segment).map_err(|_| WriteError::InstrumentUnresolved)?;
    let (segment, id) =
        to_dhan_instrument(exchange, id).map_err(|_| WriteError::InstrumentUnresolved)?;
    Ok((exchange, segment, id))
}

/// The orders that place `order` on the instrument Dhan names `key`. One
/// order, but for an exit over `most` units.
///
/// - `regular`, `amo` or blank are placed;
/// - `iceberg` (split over the freeze quantity) and `gtt` are not here yet;
///   anything else is refused.
///
/// # Errors
///
/// [`WriteError`] for what Dhan could not take.
pub(super) fn place(
    client_id: &str,
    order: &PlaceFields,
    key: &str,
    most: Option<u64>,
    tagged: &str,
) -> Result<Vec<Value>, WriteError> {
    let amo = match order.variety.trim().to_lowercase().as_str() {
        "regular" | "" => false,
        "amo" => true,
        "iceberg" | "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    };
    let asked =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    if !matches!(
        asked,
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo
    ) {
        return Err(WriteError::UnsupportedExchange);
    }
    let (exchange, segment, id) = instrument(key)?;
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
    let mut whole_order = json!({
        "dhanClientId": client_id,
        "transactionType": to_dhan_side(side),
        "exchangeSegment": segment,
        "productType": to_dhan_product(product),
        "orderType": to_dhan_order_type(kind),
        "validity": validity(order.validity.as_deref())?.unwrap_or("DAY"),
        "securityId": id,
        "price": price.unwrap_or_else(none),
        "triggerPrice": trigger.unwrap_or_else(none),
        "afterMarketOrder": amo,
    });
    if amo {
        whole_order["amoTime"] = json!("OPEN");
    }
    if let Some(tag) = tag(tagged)? {
        whole_order["correlationId"] = json!(tag);
    }
    let sizes = match most.filter(|most| order.exit_only && *most > 0) {
        Some(most) => pieces(quantity, most)?,
        None => vec![quantity],
    };
    Ok(sizes
        .into_iter()
        .map(|size| {
            let mut piece = whole_order.clone();
            piece["quantity"] = json!(size);
            piece["disclosedQuantity"] = json!(disclosed.min(size));
            piece
        })
        .collect())
}

/// Whether `order` is an entry that goes with its stop and target.
pub(super) fn is_whole(order: &PlaceFields) -> bool {
    order.variety.trim().eq_ignore_ascii_case(WHOLE_VARIETY)
}

/// The super order that enters on the instrument Dhan names `key` and leaves
/// a stop and a target there for what fills of it, the stop following the
/// price in steps of the trailing jump, if there is one.
///
/// # Errors
///
/// [`WriteError`] for what Dhan could not take. A quantity over `most` is
/// refused: each order of a split would have a stop and target of its own.
pub(super) fn with_exits(
    client_id: &str,
    order: &PlaceFields,
    key: &str,
    most: Option<u64>,
    tagged: &str,
) -> Result<Value, WriteError> {
    if order.exit_only {
        return Err(WriteError::VarietyRefused);
    }
    if whole(&order.quantity, 1).is_none_or(|units| most.is_some_and(|most| units > most)) {
        return Err(WriteError::BadQuantity);
    }
    if whole(&order.disclosed_quantity, 0) != Some(0) {
        return Err(WriteError::BadDisclosedQuantity);
    }
    if validity(order.validity.as_deref())? == Some("IOC") {
        return Err(WriteError::UnsupportedValidity);
    }
    let kind = order_type(&order.pricetype)?;
    if !matches!(kind, OrderType::Market | OrderType::Limit) {
        return Err(WriteError::UnknownOrderType);
    }
    let price = |text: &str| parse_decimal(text).ok_or(WriteError::BadPrice);
    let (stop, target) = (price(&order.stop_loss_price)?, price(&order.target_price)?);
    let trail = price(&order.trailing_jump)?;
    let buys = order.action.trim().eq_ignore_ascii_case(Side::Buy.code());
    let (low, high) = if buys { (stop, target) } else { (target, stop) };
    let mut fits = low > Decimal::ZERO && low < high && trail >= Decimal::ZERO;
    if kind == OrderType::Limit {
        let entry = price(&order.price)?;
        let away = (entry - stop).abs();
        // The furthest Dhan lets a stop follow.
        fits &= low < entry && entry < high && trail <= away.max(Decimal::ONE);
    }
    if !fits {
        return Err(WriteError::BadPrice);
    }
    let plain = PlaceFields {
        variety: String::new(),
        ..order.clone()
    };
    let mut entry = place(client_id, &plain, key, None, tagged)?;
    let mut entry = entry.pop().ok_or(WriteError::BadQuantity)?;
    if let Some(fields) = entry.as_object_mut() {
        for unknown in [
            "validity",
            "triggerPrice",
            "afterMarketOrder",
            "disclosedQuantity",
        ] {
            fields.remove(unknown);
        }
    }
    for (name, value) in [
        ("targetPrice", target),
        ("stopLossPrice", stop),
        ("trailingJump", trail),
    ] {
        entry[name] = number(value)?;
    }
    Ok(entry)
}

fn number(price: Decimal) -> Result<Value, WriteError> {
    let number: Result<Number, _> = json_number(price).parse();
    number.map(Value::Number).map_err(|_| WriteError::BadPrice)
}

/// The forever order that leaves `exit` with Dhan, on the instrument it names
/// `key`. The trigger of a pair's stop is its second one.
///
/// # Errors
///
/// [`WriteError`] for what Dhan could not take.
pub(super) fn kept(client_id: &str, exit: &KeptExit, key: &str) -> Result<Value, WriteError> {
    if !matches!(
        exit.exchange,
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo
    ) {
        return Err(WriteError::UnsupportedExchange);
    }
    let (exchange, segment, id) = instrument(key)?;
    if exchange != exit.exchange {
        return Err(WriteError::InstrumentUnresolved);
    }
    let stop = exit.stop.map(|stop| (stop.trigger, stop.limit));
    let target = exit.target.map(|target| (target, target));
    let (first, second) = match (target, stop) {
        (Some(target), stop) => (target, stop),
        (None, Some(stop)) => (stop, None),
        (None, None) => return Err(WriteError::UnknownOrderType),
    };
    let mut order = json!({
        "dhanClientId": client_id,
        "orderFlag": if second.is_some() { "OCO" } else { "SINGLE" },
        "transactionType": to_dhan_side(exit.side),
        "exchangeSegment": segment,
        "productType": to_dhan_product(exit.product),
        "orderType": "LIMIT",
        "validity": "DAY",
        "securityId": id,
        "quantity": exit.quantity,
        "disclosedQuantity": 0,
        "price": number(first.1)?,
        "triggerPrice": number(first.0)?,
    });
    if let Some((trigger, limit)) = second {
        order["price1"] = number(limit)?;
        order["triggerPrice1"] = number(trigger)?;
        order["quantity1"] = json!(exit.quantity);
    }
    Ok(order)
}

/// What a change leaves as the order has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Standing {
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
    /// Dhan takes the whole order again: the quantity must be given, and so
    /// must the prices its type takes. The quantity is all the order is for,
    /// what has filled included.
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

    pub fn request(
        self,
        client_id: &str,
        order_id: &str,
        order: &Standing,
    ) -> Result<Value, WriteError> {
        let stands = validity(order.validity.as_deref())?.unwrap_or("DAY");
        Ok(json!({
            "dhanClientId": client_id,
            "orderId": order_id,
            "orderType": to_dhan_order_type(self.kind),
            "legName": "ENTRY_LEG",
            "quantity": self.quantity,
            "price": self.price.unwrap_or_else(none),
            "disclosedQuantity": self
                .disclosed
                .unwrap_or_else(|| order.disclosed.min(self.quantity)),
            "triggerPrice": self.trigger.unwrap_or_else(none),
            "validity": self.validity.unwrap_or(stands),
        }))
    }
}

/// The market order `exit` asks for.
pub(super) fn exit(client_id: &str, exit: &Exit) -> Result<Value, WriteError> {
    let (_, segment, id) = instrument(&exit.key)?;
    Ok(json!({
        "dhanClientId": client_id,
        "correlationId": tag(&exit.tag)?,
        "transactionType": to_dhan_side(exit.side),
        "exchangeSegment": segment,
        "productType": to_dhan_product(exit.product()?),
        "orderType": "MARKET",
        "validity": "DAY",
        "securityId": id,
        "quantity": exit.quantity,
        "disclosedQuantity": 0,
        "price": 0,
        "triggerPrice": 0,
        "afterMarketOrder": false,
    }))
}

/// FlintTrade's class for a refusal, and the status that stands for it.
/// Dhan's own trouble behind its door is no answer about the order, whatever
/// status it comes with.
fn meaning(status: u16, code: &str, message: &str) -> (BrokerErrorKind, u16) {
    match code {
        "DH-908" => return (BrokerErrorKind::BrokerInternal, status.max(500)),
        "DH-909" => return (BrokerErrorKind::Network, status.max(500)),
        _ => {}
    }
    if status >= 500 {
        return (BrokerErrorKind::BrokerInternal, status);
    }
    // One that says no does so whatever it came with.
    let said = status.max(400);
    let kind = match (code, said) {
        ("DH-904" | "805", _) | (_, 429) => return (BrokerErrorKind::RateLimited, 429),
        // An address Dhan does not have on the account's list. The sign-in
        // is still good.
        _ if dhan_rejection(code, message).is_some() => BrokerErrorKind::AuthFailed,
        ("DH-901" | "807" | "808" | "809" | "810", _) | ("", 401) => {
            BrokerErrorKind::SessionExpired
        }
        ("DH-902" | "DH-903" | "DH-911", _) | (_, 401 | 403) => BrokerErrorKind::AuthFailed,
        ("DH-905", _) => BrokerErrorKind::OrderInvalid,
        ("DH-906", _) => BrokerErrorKind::OrderRejected,
        ("DH-907", _) => BrokerErrorKind::DataError,
        _ => BrokerErrorKind::Unclassified,
    };
    (kind, said)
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
            let (kind, status) = meaning(status, &code, &message);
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
    fn a_tag_is_one_dhan_takes() {
        assert_eq!(tag(""), Ok(None));
        assert_eq!(tag("FTE a_1-2"), Ok(Some("FTE a_1-2")));
        assert_eq!(tag(&"a".repeat(30)).map(|tag| tag.is_some()), Ok(true));
        for bad in ["a".repeat(31), "a:b".to_owned()] {
            assert_eq!(tag(&bad), Err(WriteError::PayloadInvalid("tag")));
        }
    }
}
