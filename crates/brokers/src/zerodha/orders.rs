//! Kite's write requests and their answers.
//!
//! The requests are forms, their prices written from exact decimals: the
//! SDK's own order parameters hold prices as floats, so they are not used.
//!
//! - Kite takes a market order (`MARKET`, `SL-M`) by API only with market
//!   protection, so one always asks for Kite's automatic band.
//! - A change or a cancel names the order's variety in its address.
//! - `autoslice` splits an order over the exchange's freeze quantity into at
//!   most [`MOST_SLICES`]; each slice is its own order in the book, and some
//!   may be refused while others stand.

use std::collections::BTreeMap;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::zerodha::{EXCHANGES, from_zerodha_key, zerodha_error_kind};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use kiteconnect::{Error, Request};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::broker::WriteSummary;
use crate::error::WriteError;
use crate::gated::{PlaceFields, is_canonical_order_id};
use crate::kept::KeptExit;
use crate::number::{json_number, parse_decimal, whole};
use crate::transport::{TransportError, encode};

/// The slices Kite makes of one order at most.
pub const MOST_SLICES: u64 = 10;
/// The variety that stands for a GTT, whose cancel has an address of its own.
pub(super) const GTT: &str = "gtt";
/// Kite's tag takes this many letters and digits.
const TAG_LENGTH: usize = 20;
/// Kite's automatic market protection.
const AUTO_PROTECTION: &str = "-1";

type Form = Vec<(&'static str, String)>;

fn order_type(code: &str) -> Result<OrderType, WriteError> {
    OrderType::from_code(&code.trim().to_uppercase()).map_err(|_| WriteError::UnknownOrderType)
}

/// DAY when none is given, else DAY or IOC in any case and padding.
fn validity(value: Option<&str>) -> Result<&'static str, WriteError> {
    match value.unwrap_or_default().trim().to_uppercase().as_str() {
        "" | "DAY" => Ok("DAY"),
        "IOC" => Ok("IOC"),
        _ => Err(WriteError::UnsupportedValidity),
    }
}

/// The price, trigger and protection an order type takes. A price it does
/// not take is left out, and one it needs must be above zero.
fn priced(kind: OrderType, price: &str, trigger: &str) -> Result<Form, WriteError> {
    let read = |text: &str| parse_decimal(text).ok_or(WriteError::BadPrice);
    let needed = |value: Decimal| {
        (value > Decimal::ZERO)
            .then(|| json_number(value))
            .ok_or(WriteError::BadPrice)
    };
    let (price, trigger) = (read(price)?, read(trigger)?);
    let mut form = Vec::new();
    if matches!(kind, OrderType::Limit | OrderType::StopLimit) {
        form.push(("price", needed(price)?));
    }
    if matches!(kind, OrderType::StopLimit | OrderType::StopMarket) {
        form.push(("trigger_price", needed(trigger)?));
    }
    if matches!(kind, OrderType::Market | OrderType::StopMarket) {
        form.push(("market_protection", AUTO_PROTECTION.to_owned()));
    }
    Ok(form)
}

/// The two fields that name a contract.
type Named = [(&'static str, String); 2];

/// `NFO:NIFTY26DECFUT` as Kite's exchange and trading symbol.
fn contract(key: &str) -> Result<(Exchange, Named), WriteError> {
    let (exchange, symbol) = from_zerodha_key(key).map_err(|_| WriteError::InstrumentUnresolved)?;
    Ok((
        exchange,
        [
            ("exchange", exchange.code().to_owned()),
            ("tradingsymbol", symbol.to_owned()),
        ],
    ))
}

fn tagged(form: &mut Form, tag: &str) -> Result<(), WriteError> {
    if tag.is_empty() {
        return Ok(());
    }
    if tag.len() > TAG_LENGTH || !tag.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(WriteError::PayloadInvalid("tag"));
    }
    form.push(("tag", tag.to_owned()));
    Ok(())
}

/// The request that places `order` on the instrument Kite names `key`:
///
/// - `regular`, `amo` or blank: sliced over the freeze quantity for an exit
///   only;
/// - `iceberg`, FlintTrade's word for an order split over the freeze
///   quantity: sliced;
/// - `gtt`: goes by [`kept_request`]; anything else is refused.
///
/// # Errors
///
/// [`WriteError`] for what Kite could not take.
pub fn place_request(order: &PlaceFields, key: &str, tag: &str) -> Result<Request, WriteError> {
    let variety = order.variety.trim().to_lowercase();
    let (address, sliced) = match variety.as_str() {
        "regular" | "" => ("/orders/regular", order.exit_only),
        "amo" => ("/orders/amo", order.exit_only),
        "iceberg" => ("/orders/regular", true),
        "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    };
    let asked =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    if !EXCHANGES.iter().any(|(served, _)| *served == asked) {
        return Err(WriteError::UnsupportedExchange);
    }
    let (exchange, named) = contract(key)?;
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
    // Kite's protection cannot be turned off, only set.
    if order.market_protection == Some(false)
        && matches!(kind, OrderType::Market | OrderType::StopMarket)
    {
        return Err(WriteError::MarketProtectionRefused);
    }
    let mut form = Form::from(named);
    form.extend([
        ("transaction_type", side.code().to_owned()),
        ("order_type", kind.code().to_owned()),
        ("product", product.code().to_owned()),
        ("quantity", quantity.to_string()),
        ("validity", validity(order.validity.as_deref())?.to_owned()),
    ]);
    form.extend(priced(kind, &order.price, &order.trigger_price)?);
    if disclosed > 0 {
        form.push(("disclosed_quantity", disclosed.to_string()));
    }
    if sliced {
        form.push(("autoslice", "true".to_owned()));
    }
    tagged(&mut form, tag)?;
    Ok(Request::post(address).form(form))
}

/// The request that leaves `exit` with Kite, on the instrument Kite names
/// `key`, whose price is `last`. Kite judges from that price which way a
/// trigger is crossed, so an exit whose price has come already is refused
/// here. Each leg goes out as a limit order: Kite takes no other.
///
/// # Errors
///
/// [`WriteError`] for what Kite could not take.
pub(super) fn kept_request(
    exit: &KeptExit,
    key: &str,
    last: Decimal,
) -> Result<Request, WriteError> {
    if !EXCHANGES.iter().any(|(served, _)| *served == exit.exchange) {
        return Err(WriteError::UnsupportedExchange);
    }
    let (exchange, [(_, exchange_code), (_, symbol)]) = contract(key)?;
    if exchange != exit.exchange {
        return Err(WriteError::InstrumentUnresolved);
    }
    // The trigger and the limit of each leg. A target is a limit already.
    let mut legs = Vec::new();
    legs.extend(exit.stop.map(|stop| (stop.trigger, stop.limit)));
    legs.extend(exit.target.map(|target| (target, target)));
    // Kite takes the lower one first.
    legs.sort_unstable();
    let text = |text: &str| Value::String(text.to_owned()).to_string();
    let named = format!(
        r#""exchange":{},"tradingsymbol":{}"#,
        text(&exchange_code),
        text(&symbol)
    );
    let triggers: Vec<String> = legs.iter().map(|leg| json_number(leg.0)).collect();
    let orders: Vec<String> = legs
        .iter()
        .map(|(_, limit)| {
            format!(
                r#"{{{named},"transaction_type":"{}","quantity":{},"order_type":"LIMIT","product":"{}","price":{}}}"#,
                exit.side.code(),
                exit.quantity,
                exit.product.code(),
                json_number(*limit),
            )
        })
        .collect();
    let condition = format!(
        r#"{{{named},"trigger_values":[{}],"last_price":{}}}"#,
        triggers.join(","),
        json_number(last),
    );
    let kind = if legs.len() == 2 { "two-leg" } else { "single" };
    Ok(Request::post("/gtt/triggers").form([
        ("type", kind.to_owned()),
        ("condition", condition),
        ("orders", format!("[{}]", orders.join(","))),
    ]))
}

/// The id Kite gave a kept exit.
///
/// # Errors
///
/// [`WriteError::AckInvalid`] for an answer without one.
pub(super) fn kept_id(data: &Value) -> Result<String, WriteError> {
    let id = data.get("trigger_id").and_then(Value::as_u64);
    id.map(|id| id.to_string()).ok_or(WriteError::AckInvalid)
}

fn address(variety: &str, order_id: &str) -> Result<String, WriteError> {
    if !is_canonical_order_id(order_id) {
        return Err(WriteError::BadOrderId);
    }
    Ok(format!("/orders/{}/{}", encode(variety), encode(order_id)))
}

/// The request that makes `order_id`, of `variety`, what `changes` say. Kite
/// does not say what it does with a figure left out, so the whole order is
/// named: the quantity must be given, and so must the prices its type takes.
///
/// # Errors
///
/// [`WriteError`] for what Kite could not take.
pub fn modify_request(
    order_id: &str,
    variety: &str,
    changes: &BTreeMap<String, GateValue>,
) -> Result<Request, WriteError> {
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
    let mut form = vec![
        ("order_type", kind.code().to_owned()),
        ("quantity", quantity.to_string()),
        (
            "validity",
            validity(text("validity").as_deref())?.to_owned(),
        ),
    ];
    let zero = || "0".to_owned();
    form.extend(priced(
        kind,
        &text("price").unwrap_or_else(zero),
        &text("trigger_price").unwrap_or_else(zero),
    )?);
    if let Some(units) = text("disclosed_quantity") {
        let disclosed = whole(&units, 0).ok_or(WriteError::BadDisclosedQuantity)?;
        if disclosed > quantity {
            return Err(WriteError::DisclosedOverQuantity);
        }
        form.push(("disclosed_quantity", disclosed.to_string()));
    }
    Ok(Request::put(address(variety, order_id)?).form(form))
}

/// The request that cancels `order_id`, of `variety`. `parent` is the order
/// it belongs to, which Kite may ask for on a cover order's second leg.
///
/// # Errors
///
/// [`WriteError::BadOrderId`].
pub fn cancel_request(
    order_id: &str,
    variety: &str,
    parent: Option<&str>,
) -> Result<Request, WriteError> {
    if variety == GTT {
        if !order_id.bytes().all(|byte| byte.is_ascii_digit()) || order_id.is_empty() {
            return Err(WriteError::BadOrderId);
        }
        return Ok(Request::delete(format!("/gtt/triggers/{order_id}")));
    }
    let request = Request::delete(address(variety, order_id)?);
    Ok(match parent {
        Some(parent) => request.query([("parent_order_id", parent)]),
        None => request,
    })
}

/// What an emergency exit asks for, read from its signed payload: the
/// instrument as Kite's own position names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Exit {
    pub key: String,
    pub product: String,
    pub buys: bool,
    pub quantity: u64,
    tag: String,
}

impl Exit {
    pub fn read(fields: &BTreeMap<String, GateValue>) -> Result<Self, WriteError> {
        let text = |name: &'static str| match fields.get(name) {
            Some(GateValue::Text(text)) if !text.trim().is_empty() => Ok(text.clone()),
            _ => Err(WriteError::PayloadInvalid(name)),
        };
        Ok(Self {
            key: text("instrument_token")?,
            product: text("product")?,
            buys: match text("action")?.as_str() {
                "BUY" => true,
                "SELL" => false,
                _ => return Err(WriteError::UnknownSide),
            },
            quantity: whole(&text("quantity")?, 1).ok_or(WriteError::BadQuantity)?,
            tag: text("emergency_tag")?,
        })
    }

    /// A market order inside Kite's automatic protection, sliced by Kite. A
    /// cover order's position is closed by cancelling its second leg, never
    /// by an order of our own.
    pub fn request(&self) -> Result<Request, WriteError> {
        let product =
            Product::from_code(&self.product).map_err(|_| WriteError::UnsupportedProduct)?;
        let side = if self.buys { Side::Buy } else { Side::Sell };
        let mut form = Form::from(contract(&self.key)?.1);
        form.extend([
            ("transaction_type", side.code().to_owned()),
            ("order_type", OrderType::Market.code().to_owned()),
            ("product", product.code().to_owned()),
            ("quantity", self.quantity.to_string()),
            ("validity", "DAY".to_owned()),
            ("market_protection", AUTO_PROTECTION.to_owned()),
            ("autoslice", "true".to_owned()),
        ]);
        tagged(&mut form, &self.tag)?;
        Ok(Request::post("/orders/regular").form(form))
    }
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/// The orders a placement made. A sliced one answers with an entry for each
/// slice, an order id or an error; the id over them all is not an order in
/// the book. Kite's documentation shows the entries under `children` and
/// also says that they are the answer itself, so both are read.
///
/// # Errors
///
/// Kite's own refusal when it refused every slice, and
/// [`WriteError::AckInvalid`] for an answer that cannot be read.
pub(super) fn placed(data: &Value) -> Result<WriteSummary, WriteError> {
    let slices = match data {
        Value::Array(slices) => Some(slices),
        _ => data
            .get("children")
            .and_then(Value::as_array)
            .filter(|slices| !slices.is_empty()),
    };
    let id = |of: &Value| match of.get("order_id") {
        Some(Value::String(id)) if is_canonical_order_id(id) => Ok(id.clone()),
        _ => Err(WriteError::AckInvalid),
    };
    let Some(slices) = slices else {
        return Ok(WriteSummary {
            order_ids: vec![id(data)?],
            total: 1,
            success: 1,
            errors: Vec::new(),
        });
    };
    let mut done = WriteSummary {
        total: slices.len() as u64,
        ..WriteSummary::default()
    };
    let mut first = None;
    for slice in slices {
        let Some(error) = slice.get("error").filter(|error| !error.is_null()) else {
            let id = id(slice)?;
            if done.order_ids.contains(&id) {
                return Err(WriteError::AckInvalid);
            }
            done.order_ids.push(id);
            continue;
        };
        let class = error
            .get("error_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        done.errors.push(class.to_owned());
        let status = error.get("code").and_then(Value::as_u64);
        let status = status.and_then(|status| u16::try_from(status).ok());
        first.get_or_insert_with(|| {
            let message = error.get("message").and_then(Value::as_str);
            refusal(status.unwrap_or(0), class, message.unwrap_or_default())
        });
    }
    done.success = done.order_ids.len() as u64;
    if done.success == 0 {
        return Err(first.unwrap_or(WriteError::AckInvalid));
    }
    Ok(done)
}

fn refusal(status: u16, class: &str, message: &str) -> WriteError {
    let kind: BrokerErrorKind = zerodha_error_kind(status, class);
    WriteError::Broker {
        kind,
        status,
        broker_code: if class.is_empty() {
            status.to_string()
        } else {
            class.to_owned()
        },
        message: message.to_owned(),
    }
}

/// FlintTrade's error for one of the SDK's. An answer that cannot be read
/// gives `unreadable`.
pub(super) fn write_error(error: &Error, unreadable: WriteError) -> WriteError {
    match error {
        Error::Api(said) => refusal(said.status, said.kind.as_str(), &said.message),
        Error::Http { status, .. } | Error::Blocked { status, .. } => refusal(*status, "", ""),
        Error::Decode { .. } => unreadable,
        // The SDK answers these before it sends.
        Error::InvalidInput(_) | Error::InvalidUrl(_) | Error::NoAccessToken => {
            WriteError::Transport(TransportError::Refused)
        }
        _ => WriteError::Transport(TransportError::Failed),
    }
}
