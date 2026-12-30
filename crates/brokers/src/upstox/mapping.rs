//! Upstox's write requests and their answers, ported from the gateway's
//! `upstox_mapping.py` (`to_place_order_params`, `to_place_order_v3_params`,
//! `to_modify_order_params`, `extract_order_ids`, `map_upstox_error`) and the
//! adapter's variety dispatch in `upstox.py`.
//!
//! Bodies are written as JSON text from exact decimals: a price `101.05`
//! goes out as `101.05`, where Python sent the float nearest to it. The keys
//! keep Python's order.

use flinttrade_core::brokers::upstox::{
    from_upstox_instrument_key, from_upstox_order_status, to_upstox_exchange, to_upstox_order_type,
    to_upstox_product, to_upstox_side, upstox_error_kind,
};
use flinttrade_core::brokers::{BrokerErrorKind, OrderStatus};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::broker::WriteSummary;
use crate::error::WriteError;
use crate::gated::{PlaceFields, is_canonical_order_id};
use crate::kept::KeptExit;
use crate::number::{json_number, parse_decimal, whole};
use crate::transport::{Method, Request, Response};

/// The version 3 place endpoint. Upstox has marked the version 2 place,
/// modify and cancel for retirement.
pub const PLACE_PATH: &str = "/v3/order/place";
/// The version 3 modify endpoint.
pub const MODIFY_PATH: &str = "/v3/order/modify";
/// The version 3 cancel endpoint.
pub const CANCEL_PATH: &str = "/v3/order/cancel";
/// The version 3 place of a GTT order.
pub const PLACE_GTT_PATH: &str = "/v3/order/gtt/place";
/// The version 3 cancel of a GTT order.
pub const CANCEL_GTT_PATH: &str = "/v3/order/gtt/cancel";
/// The resting GTT orders.
pub const GTT_BOOK_PATH: &str = "/v3/order/gtt";
/// The day's orders.
pub const ORDER_BOOK_PATH: &str = "/v2/order/retrieve-all";
/// Upstox's own exit of every position in a segment.
pub const EXIT_POSITIONS_PATH: &str = "/v2/order/positions/exit";
/// One order's latest state.
pub const ORDER_DETAILS_PATH: &str = "/v2/order/details";
/// The day's positions.
pub const POSITIONS_PATH: &str = "/v2/portfolio/short-term-positions";
/// The margin-trading positions.
pub const MTF_POSITIONS_PATH: &str = "/v3/portfolio/mtf-positions";

/// Upstox's GTT ids start with this, in any case.
const GTT_PREFIX: &str = "GTT-";

/// Whether `order_id` names an Upstox GTT order.
#[must_use]
pub fn is_gtt_order_id(order_id: &str) -> bool {
    order_id
        .get(..GTT_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(GTT_PREFIX))
}

// ---------------------------------------------------------------------------
// JSON bodies
// ---------------------------------------------------------------------------

enum Field {
    Text(String),
    Whole(u64),
    Decimal(Decimal),
    Bool(bool),
    /// JSON already written.
    Json(String),
}

fn body(fields: &[(&str, Field)]) -> String {
    let mut out = String::from("{");
    for (index, (key, value)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&Value::String((*key).to_owned()).to_string());
        out.push(':');
        match value {
            Field::Text(text) => out.push_str(&Value::String(text.clone()).to_string()),
            Field::Whole(number) => out.push_str(&number.to_string()),
            Field::Decimal(number) => out.push_str(&json_number(*number)),
            Field::Json(json) => out.push_str(json),
            Field::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        }
    }
    out.push('}');
    out
}

// ---------------------------------------------------------------------------
// Shared field checks
// ---------------------------------------------------------------------------

fn order_type(code: &str) -> Result<&'static str, WriteError> {
    OrderType::from_code(&code.to_uppercase())
        .map(to_upstox_order_type)
        .map_err(|_| WriteError::UnknownOrderType)
}

/// DAY when none is given, else DAY or IOC in any case and padding.
fn validity(value: Option<&str>) -> Result<&'static str, WriteError> {
    let code = value.map(str::trim).unwrap_or_default().to_uppercase();
    match code.as_str() {
        "" | "DAY" => Ok("DAY"),
        "IOC" => Ok("IOC"),
        _ => Err(WriteError::UnsupportedValidity),
    }
}

fn read_price(text: &str) -> Result<Decimal, WriteError> {
    parse_decimal(text).ok_or(WriteError::BadPrice)
}

/// Checks the resolver's key the way the gateway's `_search_row_matches`
/// does: `SEGMENT|TOKEN` with the order's own segment and a token.
///
/// # Errors
///
/// [`WriteError::UnsupportedExchange`] for an exchange Upstox does not
/// serve, [`WriteError::InstrumentUnresolved`] for any other key.
pub fn check_instrument_key(exchange: &str, key: &str) -> Result<(), WriteError> {
    let exchange = Exchange::from_code(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    to_upstox_exchange(exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    match from_upstox_instrument_key(key) {
        Ok((found, _)) if found == exchange => Ok(()),
        _ => Err(WriteError::InstrumentUnresolved),
    }
}

/// Upstox's word for `product` on the instrument `key` names. Funded shares
/// (MTF) are bought, or sold to close a position (`allowed`): they are not
/// sold first, and nothing but a share is funded.
fn product_on(product: Product, key: &str, allowed: bool) -> Result<&'static str, WriteError> {
    if product != Product::Mtf {
        return to_upstox_product(product).map_err(|_| WriteError::UnsupportedProduct);
    }
    if allowed && is_share(key) {
        Ok("MTF")
    } else {
        Err(WriteError::UnsupportedProduct)
    }
}

/// Whether `key` names a share.
pub(super) fn is_share(key: &str) -> bool {
    from_upstox_instrument_key(key)
        .is_ok_and(|(exchange, _)| matches!(exchange, Exchange::Nse | Exchange::Bse))
}

/// The fields every place shares (`_validated_core`), checked in its order.
fn core(order: &PlaceFields, key: &str) -> Result<Vec<(&'static str, Field)>, WriteError> {
    let side =
        Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
    let order_type = order_type(&order.pricetype)?;
    let product = Product::from_code(&order.product.to_uppercase())
        .map_err(|_| WriteError::UnsupportedProduct)
        .and_then(|product| product_on(product, key, side == Side::Buy || order.exit_only))?;
    let quantity = whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?;
    let disclosed = whole(&order.disclosed_quantity, 0).ok_or(WriteError::BadDisclosedQuantity)?;
    if disclosed > quantity {
        return Err(WriteError::DisclosedOverQuantity);
    }
    let validity = validity(order.validity.as_deref())?;
    let price = read_price(&order.price)?;
    let trigger = read_price(&order.trigger_price)?;
    Ok(vec![
        ("instrument_token", Field::Text(key.to_owned())),
        ("quantity", Field::Whole(quantity)),
        ("product", Field::Text(product.to_owned())),
        ("validity", Field::Text(validity.to_owned())),
        ("price", Field::Decimal(price)),
        ("order_type", Field::Text(order_type.to_owned())),
        (
            "transaction_type",
            Field::Text(to_upstox_side(side).to_owned()),
        ),
        ("disclosed_quantity", Field::Whole(disclosed)),
        ("trigger_price", Field::Decimal(trigger)),
    ])
}

// ---------------------------------------------------------------------------
// Place
// ---------------------------------------------------------------------------

/// The request that places `order` on instrument `key` with `tag` (empty
/// for none), as the adapter's variety dispatch builds it:
///
/// - `regular`, `amo` or blank (any case): `slice` on for an exit only, so
///   Upstox splits one over the freeze quantity; `is_amo` for `amo` (Upstox
///   now works that out from the hour);
/// - `iceberg`: `slice` on, so Upstox splits an order over the freeze
///   quantity into exchange legs;
/// - either way the generic market-protection switch is refused, as
///   Upstox's field is a percentage;
/// - `gtt`: goes by [`kept_request`] ([`WriteError::VarietyNotPorted`] here);
/// - anything else (bracket, cover): refused.
///
/// # Errors
///
/// The first [`WriteError`] the gateway's checks would raise, in its order.
pub fn place_request(order: &PlaceFields, key: &str, tag: &str) -> Result<Request, WriteError> {
    let variety = order.variety.to_lowercase();
    let mut fields = match variety.as_str() {
        "regular" | "amo" | "" => {
            if order.market_protection.is_some() {
                return Err(WriteError::MarketProtectionRefused);
            }
            let mut fields = core(order, key)?;
            fields.push(("is_amo", Field::Bool(variety == "amo")));
            fields.push(("slice", Field::Bool(order.exit_only)));
            fields
        }
        "iceberg" => {
            let mut fields = core(order, key)?;
            if order.market_protection.is_some() {
                return Err(WriteError::MarketProtectionRefused);
            }
            fields.push(("is_amo", Field::Bool(false)));
            fields.push(("slice", Field::Bool(true)));
            fields
        }
        "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    };
    fields.push(("tag", Field::Text(tag.to_owned())));
    Ok(Request {
        method: Method::Post,
        path: PLACE_PATH,
        query: Vec::new(),
        body: Some(body(&fields)),
    })
}

/// The request that leaves `exit` with Upstox, on instrument `key`: one rule
/// that waits for a price. When it comes Upstox sends a limit order at that
/// same price, so a stop cannot name a limit of its own. A stop and a target
/// together Upstox takes only behind an entry, never for units held.
///
/// # Errors
///
/// [`WriteError`] for what Upstox could not take.
pub fn kept_request(exit: &KeptExit, key: &str) -> Result<Request, WriteError> {
    let (price, falls) = match (exit.stop, exit.target) {
        (Some(stop), None) if stop.limit == stop.trigger => (stop.trigger, exit.side == Side::Sell),
        (Some(_), None) => return Err(WriteError::BadPrice),
        (None, Some(target)) => (target, exit.side == Side::Buy),
        _ => return Err(WriteError::VarietyRefused),
    };
    let product = match exit.product {
        Product::Mtf => "MTF",
        product => to_upstox_product(product).map_err(|_| WriteError::UnsupportedProduct)?,
    };
    let rule = body(&[
        ("strategy", Field::Text("ENTRY".to_owned())),
        (
            "trigger_type",
            Field::Text(if falls { "BELOW" } else { "ABOVE" }.to_owned()),
        ),
        ("trigger_price", Field::Decimal(price)),
    ]);
    Ok(Request {
        method: Method::Post,
        path: PLACE_GTT_PATH,
        query: Vec::new(),
        body: Some(body(&[
            ("type", Field::Text("SINGLE".to_owned())),
            ("quantity", Field::Whole(exit.quantity)),
            ("product", Field::Text(product.to_owned())),
            ("rules", Field::Json(format!("[{rule}]"))),
            ("instrument_token", Field::Text(key.to_owned())),
            (
                "transaction_type",
                Field::Text(to_upstox_side(exit.side).to_owned()),
            ),
        ])),
    })
}

/// The id Upstox gave a kept exit.
///
/// # Errors
///
/// [`WriteError::AckInvalid`] for an answer that does not give one GTT id.
pub fn kept_id(answer: &Value) -> Result<String, WriteError> {
    let ids = answer
        .pointer("/data/gtt_order_ids")
        .and_then(Value::as_array)
        .ok_or(WriteError::AckInvalid)?;
    match (answer.get("status").and_then(Value::as_str), ids.as_slice()) {
        (Some("success"), [id]) => canonical_id(id)
            .ok()
            .filter(|id| is_gtt_order_id(id))
            .ok_or(WriteError::AckInvalid),
        _ => Err(WriteError::AckInvalid),
    }
}

// ---------------------------------------------------------------------------
// Modify and cancel
// ---------------------------------------------------------------------------

fn number_text(value: &GateValue) -> Option<String> {
    match value {
        GateValue::Text(text) => Some(text.clone()),
        GateValue::Int(number) => Some(number.to_string()),
        _ => None,
    }
}

fn change_price(
    changes: &std::collections::BTreeMap<String, GateValue>,
    key: &str,
) -> Result<Decimal, WriteError> {
    match changes.get(key) {
        None | Some(GateValue::Null) => Ok(Decimal::ZERO),
        Some(value) => number_text(value)
            .and_then(|text| parse_decimal(&text))
            .ok_or(WriteError::BadPrice),
    }
}

/// The request that modifies `order_id` with `changes` (`to_modify_order_params`).
///
/// The order type is `pricetype`, else `order_type`, else LIMIT, in any
/// case. A quantity or disclosed quantity left out, or a disclosed quantity
/// of 0, is not sent, and Upstox keeps the order's own (version 3 takes no
/// 0); a quantity given must be at least 1. A price or trigger left out is
/// 0. A GTT order is not ported.
///
/// # Errors
///
/// [`WriteError::BadOrderId`], [`WriteError::VarietyNotPorted`], then the
/// field checks.
pub fn modify_request(
    order_id: &str,
    changes: &std::collections::BTreeMap<String, GateValue>,
) -> Result<Request, WriteError> {
    if !is_canonical_order_id(order_id) {
        return Err(WriteError::BadOrderId);
    }
    let gtt_variety =
        matches!(changes.get("variety"), Some(GateValue::Text(v)) if v.eq_ignore_ascii_case("gtt"));
    if is_gtt_order_id(order_id) || gtt_variety {
        return Err(WriteError::VarietyNotPorted);
    }
    let type_text = match (changes.get("pricetype"), changes.get("order_type")) {
        (Some(GateValue::Text(text)), _) => text.clone(),
        (None | Some(GateValue::Null), None | Some(GateValue::Null)) => "LIMIT".to_owned(),
        (None | Some(GateValue::Null), Some(GateValue::Text(text))) => text.clone(),
        _ => return Err(WriteError::UnknownOrderType),
    };
    let order_type = order_type(&type_text)?;
    let quantity = match changes.get("quantity") {
        None => 0,
        Some(value) => number_text(value)
            .and_then(|text| whole(&text, 1))
            .ok_or(WriteError::BadQuantity)?,
    };
    let disclosed = match changes.get("disclosed_quantity") {
        None => 0,
        Some(value) => number_text(value)
            .and_then(|text| whole(&text, 0))
            .ok_or(WriteError::BadDisclosedQuantity)?,
    };
    if quantity > 0 && disclosed > quantity {
        return Err(WriteError::DisclosedOverQuantity);
    }
    let price = change_price(changes, "price")?;
    let trigger = change_price(changes, "trigger_price")?;
    let validity = match changes.get("validity") {
        None | Some(GateValue::Null) => validity(None)?,
        Some(GateValue::Text(text)) => validity(Some(text))?,
        Some(_) => return Err(WriteError::UnsupportedValidity),
    };
    let mut fields = vec![
        ("order_id", Field::Text(order_id.to_owned())),
        ("order_type", Field::Text(order_type.to_owned())),
        ("price", Field::Decimal(price)),
        ("trigger_price", Field::Decimal(trigger)),
        ("validity", Field::Text(validity.to_owned())),
    ];
    for (key, units) in [("quantity", quantity), ("disclosed_quantity", disclosed)] {
        if units > 0 {
            fields.push((key, Field::Whole(units)));
        }
    }
    Ok(Request {
        method: Method::Put,
        path: MODIFY_PATH,
        query: Vec::new(),
        body: Some(body(&fields)),
    })
}

/// The request that cancels `order_id`, a GTT order included.
///
/// # Errors
///
/// [`WriteError::BadOrderId`].
pub fn cancel_request(order_id: &str) -> Result<Request, WriteError> {
    if !is_canonical_order_id(order_id) {
        return Err(WriteError::BadOrderId);
    }
    if is_gtt_order_id(order_id) {
        return Ok(Request {
            method: Method::Delete,
            path: CANCEL_GTT_PATH,
            query: Vec::new(),
            body: Some(body(&[("gtt_order_id", Field::Text(order_id.to_owned()))])),
        });
    }
    Ok(Request {
        method: Method::Delete,
        path: CANCEL_PATH,
        query: vec![("order_id", order_id.to_owned())],
        body: None,
    })
}

// ---------------------------------------------------------------------------
// Emergency writes
// ---------------------------------------------------------------------------

/// What an emergency exit asks for: the instrument as Upstox's own position
/// names it, the side, the units and the exit's tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReducingOrder {
    /// The instrument key.
    pub token: String,
    /// The FlintTrade product.
    pub product: String,
    /// Whether it buys back a sold position.
    pub buys: bool,
    /// Units.
    pub quantity: u64,
    /// The exit's tag.
    pub tag: String,
}

/// Reads an emergency exit from its signed payload.
///
/// # Errors
///
/// [`WriteError::PayloadInvalid`] for a field missing or not text,
/// [`WriteError::UnknownSide`] or [`WriteError::BadQuantity`].
pub fn reducing_order(
    fields: &std::collections::BTreeMap<String, GateValue>,
) -> Result<ReducingOrder, WriteError> {
    let text = |key: &'static str| match fields.get(key) {
        Some(GateValue::Text(text)) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(WriteError::PayloadInvalid(key)),
    };
    Ok(ReducingOrder {
        token: text("instrument_token")?,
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

/// The request that sends an emergency exit: a market order, which Upstox
/// holds inside its automatic price protection when none is named, split by
/// Upstox at the exchange's freeze quantity.
///
/// # Errors
///
/// [`WriteError::UnsupportedProduct`] for a product Upstox does not have.
pub fn reducing_request(order: &ReducingOrder) -> Result<Request, WriteError> {
    let product = match Product::from_code(&order.product) {
        Ok(Product::Mtf) => "MTF",
        Ok(product) => to_upstox_product(product).map_err(|_| WriteError::UnsupportedProduct)?,
        Err(_) => return Err(WriteError::UnsupportedProduct),
    };
    let side = if order.buys { Side::Buy } else { Side::Sell };
    Ok(Request {
        method: Method::Post,
        path: PLACE_PATH,
        query: Vec::new(),
        body: Some(body(&[
            ("instrument_token", Field::Text(order.token.clone())),
            ("quantity", Field::Whole(order.quantity)),
            ("product", Field::Text(product.to_owned())),
            ("validity", Field::Text("DAY".to_owned())),
            ("price", Field::Whole(0)),
            ("order_type", Field::Text("MARKET".to_owned())),
            (
                "transaction_type",
                Field::Text(to_upstox_side(side).to_owned()),
            ),
            ("disclosed_quantity", Field::Whole(0)),
            ("trigger_price", Field::Whole(0)),
            ("is_amo", Field::Bool(false)),
            ("slice", Field::Bool(true)),
            ("tag", Field::Text(order.tag.clone())),
        ])),
    })
}

/// The request for Upstox's own exit of every position in `segment`.
#[must_use]
pub fn exit_segment_request(segment: &str) -> Request {
    Request {
        method: Method::Post,
        path: EXIT_POSITIONS_PATH,
        query: vec![("segment", segment.to_owned())],
        body: None,
    }
}

/// What Upstox's exit-all did (`from_upstox_cancel_exit`): the ids, how
/// many it tried and took, and each error's code.
///
/// # Errors
///
/// [`WriteError::AckInvalid`] when the answer does not add up.
pub fn exit_summary(answer: &Value) -> Result<WriteSummary, WriteError> {
    let status = answer.get("status").and_then(Value::as_str);
    let ids = answer
        .pointer("/data/order_ids")
        .and_then(Value::as_array)
        .ok_or(WriteError::AckInvalid)?
        .iter()
        .map(canonical_id)
        .collect::<Result<Vec<_>, _>>()?;
    let count = |key: &str| {
        answer
            .pointer(&format!("/summary/{key}"))
            .and_then(Value::as_u64)
            .ok_or(WriteError::AckInvalid)
    };
    let (total, success, failed) = (count("total")?, count("success")?, count("error")?);
    let errors: Vec<String> = match answer.get("errors") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(errors)) => errors
            .iter()
            .map(|error| {
                error
                    .as_object()
                    .and_then(|error| first_truthy(error, &["errorCode", "error_code"]))
                    .map(py_str)
                    .unwrap_or_default()
            })
            .collect(),
        Some(_) => return Err(WriteError::AckInvalid),
    };
    let distinct: std::collections::BTreeSet<&String> = ids.iter().collect();
    let adds_up = success.checked_add(failed) == Some(total)
        && ids.len() as u64 == success
        && distinct.len() == ids.len()
        && errors.len() as u64 == failed
        && match status {
            Some("success") => failed == 0,
            Some("partial_success") => failed > 0,
            _ => false,
        };
    if !adds_up {
        return Err(WriteError::AckInvalid);
    }
    Ok(WriteSummary {
        order_ids: ids,
        total,
        success,
        errors,
    })
}

const fn read_request(path: &'static str) -> Request {
    Request {
        method: Method::Get,
        path,
        query: Vec::new(),
        body: None,
    }
}

/// The request for the day's orders.
#[must_use]
pub const fn order_book_request() -> Request {
    read_request(ORDER_BOOK_PATH)
}

/// The request for the resting GTT orders.
#[must_use]
pub const fn gtt_book_request() -> Request {
    read_request(GTT_BOOK_PATH)
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/// The body of a successful answer as JSON, or the broker's refusal.
///
/// # Errors
///
/// [`broker_error`] for any status outside 2xx, `invalid` for a 2xx body
/// that is not JSON.
pub fn answer(response: &Response, invalid: WriteError) -> Result<Value, WriteError> {
    if !(200..300).contains(&response.status) {
        return Err(broker_error(response));
    }
    serde_json::from_str(&response.body).map_err(|_| invalid)
}

fn canonical_id(value: &Value) -> Result<String, WriteError> {
    match value {
        Value::String(id) if is_canonical_order_id(id) => Ok(id.clone()),
        _ => Err(WriteError::AckInvalid),
    }
}

/// Every order id a placement acknowledged (`extract_order_ids`).
///
/// The answer must be an object whose `status`, when present, is `success`
/// and whose `errors`, when present and not null, is an empty list. Its
/// `data` (or the answer itself when there is no `data`) must be an object
/// with `order_ids`, a non-empty list of distinct ids, or `order_id`; when
/// both are given the single id must be the first of the list.
///
/// # Errors
///
/// [`WriteError::AckInvalid`] for anything else.
pub fn order_ids(answer: &Value) -> Result<Vec<String>, WriteError> {
    let Value::Object(root) = answer else {
        return Err(WriteError::AckInvalid);
    };
    if root
        .get("status")
        .is_some_and(|status| status.as_str() != Some("success"))
    {
        return Err(WriteError::AckInvalid);
    }
    match root.get("errors") {
        None | Some(Value::Null) => {}
        Some(Value::Array(errors)) if errors.is_empty() => {}
        Some(_) => return Err(WriteError::AckInvalid),
    }
    let data = match root.get("data") {
        Some(Value::Object(data)) => data,
        Some(_) => return Err(WriteError::AckInvalid),
        None => root,
    };
    let single = data.get("order_id").filter(|value| !value.is_null());
    match data.get("order_ids").filter(|value| !value.is_null()) {
        Some(Value::Array(raw)) if !raw.is_empty() => {
            let ids = raw
                .iter()
                .map(canonical_id)
                .collect::<Result<Vec<_>, _>>()?;
            let mut seen = std::collections::BTreeSet::new();
            if !ids.iter().all(|id| seen.insert(id.as_str())) {
                return Err(WriteError::AckInvalid);
            }
            if let Some(single) = single
                && canonical_id(single)? != ids[0]
            {
                return Err(WriteError::AckInvalid);
            }
            Ok(ids)
        }
        Some(_) => Err(WriteError::AckInvalid),
        None => match single {
            Some(single) => Ok(vec![canonical_id(single)?]),
            None => Err(WriteError::AckInvalid),
        },
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
    }
}

/// Python's `str()` of a JSON value, for the error code and message. Lists
/// and objects are written as JSON, not as Python's repr.
fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn first_truthy<'a>(
    fields: &'a serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<&'a Value> {
    keys.iter()
        .filter_map(|key| fields.get(*key))
        .find(|value| truthy(value))
}

/// The error code and message an Upstox error body carries
/// (`_parse_error_body`): the first of `errors` when it is an object, else
/// the body's own `errorCode` (or `error_code`) and `message`. A body that
/// is not JSON is all message.
fn parse_error_body(text: &str) -> (String, String) {
    let Ok(payload) = serde_json::from_str::<Value>(text) else {
        return (String::new(), text.trim().to_owned());
    };
    let Value::Object(fields) = &payload else {
        let message = if truthy(&payload) {
            py_str(&payload)
        } else {
            String::new()
        };
        return (String::new(), message.trim().to_owned());
    };
    let record = match fields.get("errors") {
        Some(Value::Array(errors)) => match errors.first() {
            Some(Value::Object(first)) => first,
            _ => fields,
        },
        _ => fields,
    };
    let code = first_truthy(record, &["errorCode", "error_code"])
        .map(py_str)
        .unwrap_or_default();
    let message = record
        .get("message")
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_default();
    (code, message)
}

/// FlintTrade's error for an Upstox answer outside 2xx (`map_upstox_error`):
/// the class from the status, code and message (see
/// [`upstox_error_kind`]), the broker's code (or the status when it gave
/// none) and its message (or the reason phrase, or a line naming the
/// status).
#[must_use]
pub fn broker_error(response: &Response) -> WriteError {
    let (code, mut message) = parse_error_body(&response.body);
    if message.is_empty() {
        message = if response.reason.is_empty() {
            format!("Upstox API error (HTTP {})", response.status)
        } else {
            response.reason.clone()
        };
    }
    let kind: BrokerErrorKind = upstox_error_kind(response.status, &code, &message);
    let broker_code = if code.is_empty() {
        response.status.to_string()
    } else {
        code
    };
    WriteError::Broker {
        kind,
        status: response.status,
        broker_code,
        message,
    }
}

// ---------------------------------------------------------------------------
// Reads a write needs
// ---------------------------------------------------------------------------

pub(super) fn rows(answer: &Value) -> Result<&Vec<Value>, WriteError> {
    let Value::Object(root) = answer else {
        return Err(WriteError::ReadInvalid);
    };
    if root.get("status").and_then(Value::as_str) != Some("success") {
        return Err(WriteError::ReadInvalid);
    }
    match root.get("data") {
        Some(Value::Array(rows)) if rows.iter().all(Value::is_object) => Ok(rows),
        _ => Err(WriteError::ReadInvalid),
    }
}

fn dict_item<'a>(dict: &'a Value, key: &str) -> Option<&'a Value> {
    dict.get("items")?.as_array()?.iter().find_map(|item| {
        let pair = item.as_array()?;
        (pair.first()?.as_str()? == key)
            .then(|| pair.get(1))
            .flatten()
    })
}

pub(super) fn item_text(dict: &Value, key: &str) -> String {
    dict_item(dict, key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The net units of the contract `key` names, in one product, from a
/// positions answer: each row normalised by the core's
/// `from_upstox_position`, matched on its key and product (MIS when blank).
/// No row is 0. The gateway matched on the symbol, which Upstox writes its
/// own way for a future or option, so an exit of one found nothing open.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] for an answer or row that cannot be read, a
/// matching row whose quantity is not whole, or two matching rows.
pub fn net_position(answer: &Value, key: &str, product: &str) -> Result<i64, WriteError> {
    let want = (
        key.to_owned(),
        if product.is_empty() {
            "MIS".to_owned()
        } else {
            product.to_uppercase()
        },
    );
    let mut net = None;
    for row in rows(answer)? {
        let position = flinttrade_core::brokers::upstox_reads::from_upstox_position(row)
            .map_err(|_| WriteError::ReadInvalid)?;
        let row_product = item_text(&position, "product").to_uppercase();
        let key = (
            item_text(&position, "instrument_token"),
            if row_product.is_empty() {
                "MIS".to_owned()
            } else {
                row_product
            },
        );
        if key != want {
            continue;
        }
        let quantity = parse_decimal(&item_text(&position, "quantity"))
            .filter(|quantity| quantity.fract() == Decimal::ZERO)
            .and_then(|quantity| rust_decimal::prelude::ToPrimitive::to_i64(&quantity));
        match (net, quantity) {
            (None, Some(quantity)) => net = Some(quantity),
            _ => return Err(WriteError::ReadInvalid),
        }
    }
    Ok(net.unwrap_or(0))
}

/// The request for one order's latest state.
#[must_use]
pub fn order_details_request(order_id: &str) -> Request {
    Request {
        method: Method::Get,
        path: ORDER_DETAILS_PATH,
        query: vec![("order_id", order_id.to_owned())],
        body: None,
    }
}

/// The request for the day's positions.
#[must_use]
pub const fn positions_request() -> Request {
    Request {
        method: Method::Get,
        path: POSITIONS_PATH,
        query: Vec::new(),
        body: None,
    }
}

/// The request for the margin-trading (MTF) positions, which Upstox leaves
/// out of the day's positions.
#[must_use]
pub const fn mtf_positions_request() -> Request {
    read_request(MTF_POSITIONS_PATH)
}

/// FlintTrade's status for an order-details answer: Upstox's `status`,
/// promoted to partly filled when some but not all of `quantity` has
/// `filled_quantity`.
///
/// # Errors
///
/// [`WriteError::ReadInvalid`] for an answer that is not a success with a
/// `data` object holding a status and whole quantities, or a status Upstox
/// does not document.
pub fn order_status(answer: &Value) -> Result<OrderStatus, WriteError> {
    let data = match answer {
        Value::Object(root) if root.get("status").and_then(Value::as_str) == Some("success") => {
            root.get("data").and_then(Value::as_object)
        }
        _ => None,
    }
    .ok_or(WriteError::ReadInvalid)?;
    let raw = data
        .get("status")
        .and_then(Value::as_str)
        .ok_or(WriteError::ReadInvalid)?;
    let units = |key: &str| -> Result<Decimal, WriteError> {
        match data.get(key) {
            None | Some(Value::Null) => Ok(Decimal::ZERO),
            Some(Value::Number(number)) => number
                .as_u64()
                .map(Decimal::from)
                .ok_or(WriteError::ReadInvalid),
            Some(_) => Err(WriteError::ReadInvalid),
        }
    };
    from_upstox_order_status(raw, units("quantity")?, units("filled_quantity")?)
        .map_err(|_| WriteError::ReadInvalid)
}
