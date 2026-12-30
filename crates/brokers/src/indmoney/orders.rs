//! INDmoney's order requests, and what its answers mean.
//!
//! - An order names its instrument by exchange, segment and security id; the
//!   keys here are its scrip codes (`NFO_51011`), as its quotes use.
//! - INDmoney has two desks. Market and limit orders go to `/order`. One that
//!   waits for a trigger goes to `/smart/order` and stays there.
//! - A stop order without a limit is not sent: INDmoney makes it a limit order
//!   at the trigger, which may never fill.
//! - Nothing INDmoney takes makes a second copy of an order harmless: its
//!   `remarks` are a label only.

use std::collections::BTreeMap;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::indmoney::{
    indmoney_error_kind, to_indmoney_exchange, to_indmoney_product, to_indmoney_side,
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

/// The most shares one order may be for. INDmoney's words leave open whether
/// 75,000 itself is taken.
pub(super) const MOST_SHARES: u64 = 74_999;

/// Which of INDmoney's desks an order is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Desk {
    /// Market and limit orders.
    Plain,
    /// Orders with a trigger, a stop-loss or a target.
    Smart,
}

/// Where an order is: its desk and its segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub desk: Desk,
    pub segment: &'static str,
}

/// What a cancel names a place by.
const PLACES: [(&str, Place); 6] = {
    const fn at(desk: Desk, segment: &'static str) -> Place {
        Place { desk, segment }
    }
    [
        ("equity", at(Desk::Plain, "EQUITY")),
        ("derivative", at(Desk::Plain, "DERIVATIVE")),
        ("commodity", at(Desk::Plain, "COMMODITY")),
        ("smart_equity", at(Desk::Smart, "EQUITY")),
        ("smart_derivative", at(Desk::Smart, "DERIVATIVE")),
        ("smart_commodity", at(Desk::Smart, "COMMODITY")),
    ]
};

impl Place {
    pub fn code(self) -> Option<&'static str> {
        let mut places = PLACES.iter();
        places
            .find(|(_, place)| *place == self)
            .map(|(code, _)| *code)
    }

    pub fn from_code(code: &str) -> Option<Self> {
        let mut places = PLACES.iter();
        places
            .find(|(own, _)| *own == code)
            .map(|(_, place)| *place)
    }

    /// Where the order `id` is, by its id alone. A smart order's own id does
    /// not say its segment.
    pub fn of_id(id: &str) -> Option<Self> {
        let segment = match id.split_once('-')?.0 {
            "EQ" => "EQUITY",
            "DRV" => "DERIVATIVE",
            "COM" => "COMMODITY",
            _ => return None,
        };
        Some(Self {
            desk: Desk::Plain,
            segment,
        })
    }

    pub const fn cancel_path(self) -> &'static str {
        match self.desk {
            Desk::Plain => "/order/cancel",
            Desk::Smart => "/smart/order/cancel",
        }
    }
}

/// One request that places an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Placing {
    pub path: &'static str,
    pub body: Value,
}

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

/// The fields that say what is traded. Shares are bought for delivery or for
/// the day, contracts on margin or for the day.
fn traded(key: &str, product: Product) -> Result<(Exchange, Value), WriteError> {
    let (exchange, id) = reads::scrip(key).ok_or(WriteError::InstrumentUnresolved)?;
    // What an MCX position counts in is not documented, so none is opened.
    let (venue, segment) =
        to_indmoney_exchange(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    let goes = match product {
        Product::Cnc => segment == "EQUITY",
        Product::Nrml => segment == "DERIVATIVE",
        Product::Mis => true,
        Product::Mtf => false,
    };
    if !goes {
        return Err(WriteError::UnsupportedProduct);
    }
    let fields = json!({
        "exchange": venue,
        "segment": segment,
        "security_id": id,
        "product": to_indmoney_product(product).map_err(|_| WriteError::UnsupportedProduct)?,
        "validity": "DAY",
    });
    Ok((exchange, fields))
}

/// The orders that place `order` on the instrument INDmoney names `key`. One
/// order, but for an exit over `most` units.
///
/// - `regular`, `amo` or blank are placed;
/// - `iceberg` and `gtt` are not here yet; anything else is refused.
///
/// # Errors
///
/// [`WriteError`] for what INDmoney could not take.
pub(super) fn place(
    order: &PlaceFields,
    key: &str,
    most: Option<u64>,
) -> Result<Vec<Placing>, WriteError> {
    let amo = match order.variety.trim().to_lowercase().as_str() {
        "regular" | "" => false,
        "amo" => true,
        "iceberg" | "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    };
    let asked =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    let side =
        Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
    let kind = order_type(&order.pricetype)?;
    let product = Product::from_code(&order.product.to_uppercase())
        .map_err(|_| WriteError::UnsupportedProduct)?;
    let quantity = whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?;
    undisclosed(&order.disclosed_quantity)?;
    day_only(order.validity.as_deref())?;
    let (price, trigger) = priced(kind, &order.price, &order.trigger_price)?;
    let (exchange, mut body) = traded(key, product)?;
    if exchange != asked {
        return Err(WriteError::InstrumentUnresolved);
    }
    body["txn_type"] = json!(to_indmoney_side(side));
    let path = match kind {
        OrderType::Market | OrderType::Limit => {
            body["order_type"] = json!(kind.code());
            body["is_amo"] = json!(amo);
            if let Some(price) = price {
                body["limit_price"] = price;
            }
            "/order"
        }
        OrderType::StopLimit => {
            // Its smart orders have no place for one after the market.
            if amo {
                return Err(WriteError::VarietyRefused);
            }
            body["order_type"] = json!("TRIGGER");
            body["trigger_price"] = json!(trigger);
            body["trigger_limit_price"] = json!(price);
            "/smart/order"
        }
        OrderType::StopMarket => return Err(WriteError::UnknownOrderType),
    };
    let sizes = match most.filter(|most| order.exit_only && *most > 0) {
        Some(most) => pieces(quantity, most)?,
        None => vec![quantity],
    };
    let sized = |size| {
        let mut body = body.clone();
        body["qty"] = json!(size);
        Placing { path, body }
    };
    Ok(sizes.into_iter().map(sized).collect())
}

/// The market order `exit` asks for, its tag for a label.
pub(super) fn exit(exit: &Exit) -> Result<Placing, WriteError> {
    let (_, mut body) = traded(&exit.key, exit.product()?)?;
    body["txn_type"] = json!(to_indmoney_side(exit.side));
    body["order_type"] = json!("MARKET");
    body["is_amo"] = json!(false);
    body["qty"] = json!(exit.quantity);
    body["remarks"] = json!(exit.tag);
    Ok(Placing {
        path: "/order",
        body,
    })
}

/// What a change asks for.
#[derive(Debug, Clone)]
pub(super) struct Change {
    quantity: u64,
    price: Value,
    /// Of an order that waits for one.
    trigger: Option<Value>,
}

/// What has to be known of an order to change it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Standing {
    pub place: Place,
    pub exchange: Exchange,
    /// Whether it waits for a trigger to open or close by itself, not as a
    /// leg of another.
    pub triggered: bool,
}

impl Change {
    /// The quantity and the limit must be given. INDmoney does not say
    /// whether the quantity counts what has filled already; it is sent as all
    /// the order is for, as at every other broker.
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
            quantity,
            // A market order has none to change.
            price: price.ok_or(WriteError::UnknownOrderType)?,
            trigger,
        })
    }

    /// The path and the request for the order `id`, which stands as
    /// `standing`. INDmoney does not turn one type into another.
    pub fn request(self, id: &str, standing: &Standing) -> Result<Placing, WriteError> {
        let Standing {
            place, exchange, ..
        } = standing;
        to_indmoney_exchange(*exchange).map_err(|_| WriteError::UnsupportedExchange)?;
        if self.trigger.is_some() != standing.triggered {
            return Err(WriteError::UnknownOrderType);
        }
        let mut body = json!({
            "order_id": id,
            "segment": place.segment,
            "qty": self.quantity,
        });
        if let Some(trigger) = self.trigger {
            body["trigger_price"] = trigger;
            body["trigger_limit_price"] = self.price;
        } else {
            body["limit_price"] = self.price;
        }
        if place.desk == Desk::Plain {
            return Ok(Placing {
                path: "/order/modify",
                body,
            });
        }
        // The one its documents give anyone.
        body["algo_id"] = json!(match exchange {
            Exchange::Bse | Exchange::Bfo => "9999999999999999",
            _ => "99999",
        });
        Ok(Placing {
            path: "/smart/order/modify",
            body,
        })
    }
}

/// The order in an answer INDmoney calls a success. It can still say that
/// the order was refused.
fn accepted(answer: &Value) -> Result<&Value, WriteError> {
    let order = match answer.get("order_data") {
        None => answer,
        // One order is asked for at a time.
        Some(Value::Array(orders)) => match orders.as_slice() {
            [order] => order,
            _ => return Err(WriteError::AckInvalid),
        },
        Some(_) => return Err(WriteError::AckInvalid),
    };
    let status = order["order_status"].as_str().unwrap_or_default();
    if ["FAILED", "REJECTED"].contains(&status.to_uppercase().as_str()) {
        let reason = order["reason"].as_str().unwrap_or_default();
        return Err(refusal(400, status, reason, BrokerErrorKind::OrderRejected));
    }
    Ok(order)
}

/// The id of the order an answer says was placed.
pub(super) fn placed(answer: &Value) -> Result<String, WriteError> {
    accepted(answer)?["order_id"]
        .as_str()
        .filter(|id| is_canonical_order_id(id))
        .map(ToOwned::to_owned)
        .ok_or(WriteError::AckInvalid)
}

/// Whether a change or a cancel was done.
pub(super) fn done(answer: &Value) -> Result<(), WriteError> {
    accepted(answer).map(|_| ())
}

fn refusal(status: u16, code: &str, message: &str, kind: BrokerErrorKind) -> WriteError {
    WriteError::Broker {
        kind,
        status,
        broker_code: if code.is_empty() {
            status.to_string()
        } else {
            code.to_owned()
        },
        message: message.to_owned(),
    }
}

/// FlintTrade's class for a refusal, and the status that stands for it.
/// Trouble of INDmoney's own is no answer about the order, whatever status
/// it comes with: it may have been saved and only its state be unknown.
fn meaning(status: u16, kind: &str, message: &str) -> (BrokerErrorKind, u16) {
    let own = matches!(
        kind,
        "InternalServerException"
            | "GeneralException"
            | "GatewayTimeoutException"
            | "NetworkException"
            | "ServiceUnavailableException"
    );
    if own || status >= 500 {
        return (BrokerErrorKind::BrokerInternal, status.max(500));
    }
    // One that says no does so whatever it came with.
    let said = status.max(400);
    match kind {
        "TooManyRequestsException" => (BrokerErrorKind::RateLimited, 429),
        // Its risk checks refuse under this name too.
        "RequestValidationException" => {
            match indmoney_error_kind(status, "OrderException", message) {
                BrokerErrorKind::RateLimited => (BrokerErrorKind::RateLimited, 429),
                kind => (kind, said),
            }
        }
        "InvalidRequestException" => (BrokerErrorKind::OrderInvalid, said),
        "" if status == 401 => (BrokerErrorKind::SessionExpired, said),
        "" if status == 403 => (BrokerErrorKind::AuthFailed, said),
        _ => (indmoney_error_kind(status, kind, message), said),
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
            kind,
            message,
        } => {
            let (class, status) = meaning(status, &kind, &message);
            refusal(status, &kind, &message, class)
        }
    }
}
