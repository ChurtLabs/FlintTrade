//! INDmoney (INDstocks) account reads: the order book, the trade book, an
//! order's fills, positions, holdings, funds and the margin answer,
//! normalised exactly as the gateway's Python reads did.
//!
//! Each read takes one INDstocks record (funds and margin take the whole
//! answer, envelope included) as tagged JSON (see [`super::reads`]) and
//! answers the Python value the gateway's read answered, as tagged JSON too:
//! every dict is a `{"$py": "dict", "items": [...]}` tag in the order Python
//! wrote its keys. Prices and quantities are INDstocks' own text (an int or a
//! float as Python's `str()` writes it); identifiers must be printable text
//! without spaces or `/`, `?`, `#` and `\`, and quantities whole numbers no
//! longer than 256 characters with an exponent up to 308.
//!
//! Exchanges, segments and products map through [`super::indmoney`]: a row
//! the mapping refuses is malformed, except a trade row's `exchange_segment`
//! and `product_type`, whose refusal keeps its code (`unknown_exchange`,
//! `unknown_product`) as the gateway's `BrokerValueRefused` did.
//!
//! Funds and margin read the envelope as the gateway's `unwrap` did: a dict
//! whose `status` reads `error` in any case is [`ReadError::ApiError`], and
//! its `data` is read when present. Funds add as Python floats and round the
//! used margin to two places as Python's `round` does.
//!
//! Nothing here talks to INDstocks or decides whether an order is sent.

use std::cmp::Ordering;

use serde_json::Value;

use super::indmoney;
use super::reads::PyDict;
pub use super::reads::ReadError;
use super::reads::pydecimal::{Parsed, PyDecimal};
use super::reads::pyvalue::{
    Dict, Py, float_repr, int_text_error, int_value, is_blank, is_printable, is_py_space, py_float,
    py_str, truth, view,
};

/// A normalised answer as tagged JSON, or why the record could not be read.
pub type ReadResult = Result<Value, ReadError>;

/// Which INDstocks answer a read normalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndMoneyRead {
    /// An order-book or order-detail row (`from_indmoney_order`).
    Order,
    /// A trade row in the older populated schema (`from_indmoney_trade`).
    Trade,
    /// One fill of a named order, `[row, order_id]`
    /// (`from_indmoney_order_fill`).
    OrderFill,
    /// A segment trade-book row (`from_indmoney_tradebook_row`).
    TradebookRow,
    /// A position row with the product its book was asked for,
    /// `[row, product]` (`from_indmoney_position`).
    Position,
    /// A demat-holding row (`from_indmoney_holding`).
    Holding,
    /// The funds answer, envelope included (`from_indmoney_funds`).
    Funds,
    /// The margin answer, envelope included (`from_indmoney_margin`).
    Margin,
}

impl IndMoneyRead {
    /// Every read, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Order,
        Self::Trade,
        Self::OrderFill,
        Self::TradebookRow,
        Self::Position,
        Self::Holding,
        Self::Funds,
        Self::Margin,
    ];

    /// The stable code: `order`, `trade`, `order_fill`, `tradebook_row`,
    /// `position`, `holding`, `funds` or `margin`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Trade => "trade",
            Self::OrderFill => "order_fill",
            Self::TradebookRow => "tradebook_row",
            Self::Position => "position",
            Self::Holding => "holding",
            Self::Funds => "funds",
            Self::Margin => "margin",
        }
    }

    /// Parses a code exactly as [`Self::code`] writes it.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|read| read.code() == code)
    }

    /// Runs this read on `value`.
    ///
    /// # Errors
    ///
    /// The read's own [`ReadError`].
    pub fn read(self, value: &Value) -> ReadResult {
        let pair = || match value.as_array().map(Vec::as_slice) {
            Some([first, second]) => Ok((first, second)),
            _ => Err(ReadError::Invalid),
        };
        match self {
            Self::Order => from_indmoney_order(value),
            Self::Trade => from_indmoney_trade(value),
            Self::OrderFill => {
                let (row, order_id) = pair()?;
                from_indmoney_order_fill(row, order_id)
            }
            Self::TradebookRow => from_indmoney_tradebook_row(value),
            Self::Position => {
                let (row, product) = pair()?;
                from_indmoney_position(row, product)
            }
            Self::Holding => from_indmoney_holding(value),
            Self::Funds => from_indmoney_funds(value),
            Self::Margin => from_indmoney_margin(value),
        }
    }
}

type Read<T> = Result<T, ReadError>;

const fn invalid<T>() -> Read<T> {
    Err(ReadError::Invalid)
}

/// `_response_record`: a dict whose keys are all `str`.
fn record(value: &Value) -> Read<Dict<'_>> {
    match view(value) {
        Py::Dict(dict) if dict.text_keys() => Ok(dict),
        _ => invalid(),
    }
}

/// Python's `text.encode("utf-8")` of text with an unpaired surrogate, which
/// raises; the Python side raises it from the very object.
fn utf8_error(value: &Value) -> ReadError {
    ReadError::Utf8(value.get("id").cloned().unwrap_or(Value::Null))
}

/// A value of a record: absent and `None` alike.
fn present<'a>(d: Dict<'a>, name: &str) -> Option<&'a Value> {
    d.get(name).filter(|value| !matches!(view(value), Py::None))
}

/// `_response_text`: text, `None` and absent alike. Empty text is absent
/// with `empty_absent`, refused when `required` and kept otherwise.
fn text(d: Dict<'_>, name: &str, required: bool, empty_absent: bool) -> Read<Option<String>> {
    let Some(value) = present(d, name) else {
        return if required { invalid() } else { Ok(None) };
    };
    match view(value) {
        Py::Str("") if empty_absent && !required => Ok(None),
        Py::Str("") if required => invalid(),
        Py::Str(s) => Ok(Some(s.to_owned())),
        Py::BadStr => Err(utf8_error(value)),
        _ => invalid(),
    }
}

fn required_text(d: Dict<'_>, name: &str) -> Read<String> {
    text(d, name, true, false)?.ok_or(ReadError::Invalid)
}

/// `_response_number_text`: an int or a finite float as Python's `str()`
/// writes it, or text `Decimal()` reads as finite, kept as it came. Blank
/// text is absent with `empty_absent`, refused otherwise.
fn number_text(
    d: Dict<'_>,
    name: &str,
    required: bool,
    empty_absent: bool,
) -> Read<Option<String>> {
    let Some(value) = present(d, name) else {
        return if required { invalid() } else { Ok(None) };
    };
    match view(value) {
        Py::Int(Some(int), _) => Ok(Some(int.text().into_owned())),
        Py::Int(None, tag) => Err(int_text_error(tag)),
        Py::Float(f) if f.is_finite() => Ok(Some(float_repr(f))),
        Py::Str(s) if is_blank(s) => {
            if empty_absent && !required {
                Ok(None)
            } else {
                invalid()
            }
        }
        Py::Str(s) => match PyDecimal::parse(s) {
            Parsed::Finite(_) => Ok(Some(s.to_owned())),
            Parsed::NotFinite | Parsed::Invalid => invalid(),
        },
        _ => invalid(),
    }
}

fn required_number_text(d: Dict<'_>, name: &str) -> Read<String> {
    number_text(d, name, true, false)?.ok_or(ReadError::Invalid)
}

/// `Decimal(text)` of a number text the reads hold.
fn decimal(text: &str) -> Read<PyDecimal> {
    match PyDecimal::parse(text) {
        Parsed::Finite(number) => Ok(number),
        Parsed::NotFinite | Parsed::Invalid => invalid(),
    }
}

/// `_request_identity`: non-empty printable text without whitespace or any
/// of `/?#\`.
fn is_identity(text: &str) -> bool {
    !text.is_empty()
        && is_printable(text)
        && !text.chars().any(is_py_space)
        && !text.contains(['/', '?', '#', '\\'])
}

/// `_response_identifier`: optional text (empty is absent) that must be an
/// identity.
fn identifier(d: Dict<'_>, name: &str) -> Read<Option<String>> {
    let value = text(d, name, false, true)?;
    if value.as_deref().is_some_and(|value| !is_identity(value)) {
        return invalid();
    }
    Ok(value)
}

/// `_response_quantity_text`: optional number text (blank is absent) that is
/// a whole number, not negative, at most 256 characters long and with an
/// adjusted exponent up to 308; answered with its decimal.
fn quantity_text(d: Dict<'_>, name: &str) -> Read<Option<(String, PyDecimal)>> {
    let Some(value) = number_text(d, name, false, true)? else {
        return Ok(None);
    };
    if value.chars().count() > 256 {
        return invalid();
    }
    let number = decimal(&value)?;
    if number.adjusted() > 308 || number.is_negative() || !number.is_integral() {
        return invalid();
    }
    Ok(Some((value, number)))
}

/// `_response_alias`: every present alias read in order; the texts found
/// must agree (as decimals for quantities), and the first is answered.
fn alias(d: Dict<'_>, names: &[&str], quantity: bool, required: bool) -> Read<Option<String>> {
    let mut values: Vec<(String, Option<PyDecimal>)> = Vec::new();
    for name in names {
        if !d.contains(name) {
            continue;
        }
        if quantity {
            if let Some((value, number)) = quantity_text(d, name)? {
                values.push((value, Some(number)));
            }
        } else if let Some(value) = identifier(d, name)? {
            values.push((value, None));
        }
    }
    let Some((first, first_number)) = values.first() else {
        return if required { invalid() } else { Ok(None) };
    };
    let agree = values
        .iter()
        .all(|(value, number)| match (number, first_number) {
            (Some(number), Some(first_number)) => number.compare(first_number) == Ordering::Equal,
            _ => value == first,
        });
    if !agree {
        return invalid();
    }
    Ok(Some(first.clone()))
}

fn required_alias(d: Dict<'_>, names: &[&str]) -> Read<String> {
    alias(d, names, false, true)?.ok_or(ReadError::Invalid)
}

/// `_response_exchange`: the FlintTrade exchange for the order row's
/// `exchange` and `segment`, both required.
fn order_exchange(d: Dict<'_>) -> Read<&'static str> {
    let exchange = required_text(d, "exchange")?;
    let segment = required_text(d, "segment")?;
    indmoney::from_indmoney_exchange(&exchange, &segment)
        .map(crate::codes::Exchange::code)
        .map_err(|_| ReadError::Invalid)
}

/// `_response_exchange_segment`: the FlintTrade exchange for a row's
/// required `exchange_segment`.
fn exchange_segment(d: Dict<'_>) -> Read<&'static str> {
    let segment = required_text(d, "exchange_segment")?;
    indmoney::from_indmoney_exchange_segment(&segment)
        .map(crate::codes::Exchange::code)
        .map_err(|_| ReadError::Invalid)
}

/// `_response_product`: the FlintTrade product for a required product.
fn order_product(value: &str) -> Read<&'static str> {
    indmoney::from_indmoney_product(value)
        .map(crate::codes::Product::code)
        .map_err(|_| ReadError::Invalid)
}

/// A number text that must not be negative (`Decimal(price) < 0` refused).
fn price(d: Dict<'_>) -> Read<Option<String>> {
    let price = number_text(d, "price", false, true)?;
    if let Some(price) = &price
        && decimal(price)?.is_negative()
    {
        return invalid();
    }
    Ok(price)
}

fn put(out: &mut PyDict, name: &str, value: Option<String>) {
    if let Some(value) = value {
        out.set(name, Value::String(value));
    }
}

/// Normalises an order-book or order-detail row (`from_indmoney_order`):
/// quantities and prices as INDstocks wrote them, nothing filled or counted
/// that the row does not say, and the attempt state from the exact REST
/// status (`UNKNOWN` for a smart order or a status the mapping refuses).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, a filled quantity above the
/// order's, aliases that disagree, or an exchange, segment or product the
/// mapping refuses; [`ReadError::Utf8`] and [`ReadError::IntText`] where
/// Python's text handling raised.
pub fn from_indmoney_order(value: &Value) -> ReadResult {
    let d = record(value)?;
    let security_id = identifier(d, "security_id")?;
    let quantity = alias(d, &["requested_qty", "quantity"], true, false)?;
    let filled = alias(d, &["traded_qty", "filled_quantity"], true, false)?;
    if let (Some(quantity), Some(filled)) = (&quantity, &filled)
        && decimal(filled)?.compare(&decimal(quantity)?) == Ordering::Greater
    {
        return invalid();
    }
    let Some(status) = text(d, "status", false, false)? else {
        return invalid();
    };
    let order_id = required_alias(d, &["id", "order_id", "orderid"])?;
    let symbol = required_text(d, "name")?;
    let exchange = order_exchange(d)?;
    let action = required_text(d, "txn_type")?;
    let pricetype = required_text(d, "order_type")?;
    let product = order_product(&required_text(d, "product")?)?;
    let smart = order_id.starts_with("GTT-") || ["GTT", "OCO", "TRIGGER"].contains(&&*pricetype);
    let attempt_state = if smart {
        "UNKNOWN"
    } else {
        indmoney::indmoney_attempt_state(&status).map_or("UNKNOWN", |state| state.code())
    };
    let mut order = PyDict::new();
    order.set("orderid", Value::String(order_id));
    order.set("status", Value::String(status));
    order.set("symbol", Value::String(symbol));
    order.set("exchange", Value::from(exchange));
    order.set("action", Value::String(action));
    order.set("pricetype", Value::String(pricetype));
    order.set("product", Value::from(product));
    order.set("attempt_state", Value::from(attempt_state));
    put(&mut order, "quantity", quantity);
    put(&mut order, "filled_quantity", filled);
    put(&mut order, "instrument_id", security_id.clone());
    put(&mut order, "security_id", security_id);
    for field in [
        "sl_trigger_price",
        "sl_limit_price",
        "tgt_trigger_price",
        "tgt_limit_price",
    ] {
        put(&mut order, field, number_text(d, field, false, true)?);
    }
    for field in [
        "extra_info",
        "remarks",
        "created_at",
        "updated_at",
        "validity",
    ] {
        put(&mut order, field, text(d, field, false, false)?);
    }
    let exchange_order_id = alias(d, &["exch_order_id", "exchange_order_id"], false, false)?;
    put(&mut order, "exchange_order_id", exchange_order_id);
    for (field, source) in [
        ("price", "requested_price"),
        ("trigger_price", "trigger_price"),
        ("trigger_limit_price", "trigger_limit_price"),
        ("average_price", "traded_price"),
    ] {
        put(&mut order, field, number_text(d, source, false, true)?);
    }
    Ok(order.into_value())
}

/// `read_value`: blank text stays blank; any other maps through `map`, whose
/// refusal keeps its code.
fn read_value(
    value: &str,
    map: impl Fn(&str) -> Result<&'static str, super::BrokerMapError>,
) -> Read<Value> {
    if is_blank(value) {
        return Ok(Value::from(""));
    }
    map(value).map(Value::from).map_err(ReadError::Refused)
}

/// Normalises a trade row in the older populated schema
/// (`from_indmoney_trade`): text fields default to `""`, the segment and
/// product map through [`super::indmoney`].
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, a missing order id or a
/// negative price; [`ReadError::Refused`] for a segment or product the
/// mapping refuses.
pub fn from_indmoney_trade(value: &Value) -> ReadResult {
    let d = record(value)?;
    let mut trade = PyDict::new();
    trade.set(
        "orderid",
        Value::String(required_alias(d, &["order_id", "orderid"])?),
    );
    for field in ["symbol", "exchange", "action", "product", "timestamp"] {
        trade.set(field, Value::from(""));
    }
    for (target, source) in [
        ("symbol", "trading_symbol"),
        ("action", "transaction_type"),
        ("timestamp", "trade_timestamp"),
        ("trade_id", "trade_id"),
    ] {
        put(&mut trade, target, text(d, source, false, false)?);
    }
    if let Some(segment) = text(d, "exchange_segment", false, false)? {
        let exchange = read_value(&segment, |segment| {
            indmoney::from_indmoney_exchange_segment(segment).map(crate::codes::Exchange::code)
        })?;
        trade.set("exchange", exchange);
    }
    if let Some(product) = text(d, "product_type", false, false)? {
        let product = read_value(&product, |product| {
            indmoney::from_indmoney_product(product).map(crate::codes::Product::code)
        })?;
        trade.set("product", product);
    }
    put(
        &mut trade,
        "quantity",
        quantity_text(d, "quantity")?.map(|(v, _)| v),
    );
    put(&mut trade, "price", price(d)?);
    Ok(trade.into_value())
}

/// `_from_indmoney_fill`: a current fill row, bound to `order_id` when it is
/// not `None`.
fn fill(value: &Value, order_id: &Value) -> ReadResult {
    let d = record(value)?;
    let observed = alias(d, &["order_id", "orderid"], false, false)?;
    let bound = !matches!(view(order_id), Py::None);
    if bound {
        let Py::Str(wanted) = view(order_id) else {
            return invalid();
        };
        if !is_identity(wanted) || observed.as_deref().is_some_and(|seen| seen != wanted) {
            return invalid();
        }
    }
    let Some((_, fill_id)) = quantity_text(d, "fill_id")? else {
        return invalid();
    };
    let exchange_id = required_alias(d, &["exch_order_id", "exchange_order_id"])?;
    let timestamp = required_text(d, "trade_date")?;
    let mut out = PyDict::new();
    let order = if bound {
        order_id.clone()
    } else {
        Value::String(observed.unwrap_or_default())
    };
    out.set("orderid", order);
    out.set("fill_id", int_value(&fill_id.int_text()));
    out.set("exchange_order_id", Value::String(exchange_id.clone()));
    out.set("exch_order_id", Value::String(exchange_id));
    out.set("timestamp", Value::String(timestamp.clone()));
    out.set("trade_date", Value::String(timestamp));
    for field in ["symbol", "exchange", "action", "product"] {
        out.set(field, Value::from(""));
    }
    put(
        &mut out,
        "quantity",
        quantity_text(d, "quantity")?.map(|(v, _)| v),
    );
    put(&mut out, "price", price(d)?);
    for field in ["trade_serial_no", "scrip_code", "remarks"] {
        put(&mut out, field, text(d, field, false, false)?);
    }
    if let Some(scrip) = out.get("scrip_code").cloned() {
        out.set("symbol", scrip);
    }
    Ok(out.into_value())
}

/// Normalises one fill of the order `order_id` (`from_indmoney_order_fill`).
/// A row in the older populated schema (a `trade_timestamp` and none of
/// `fill_id`, `exch_order_id` and `trade_date`) reads as a trade whose order
/// id must be `order_id`; any other row reads as a current fill bound to it.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or one naming another order,
/// and the errors of [`from_indmoney_trade`].
pub fn from_indmoney_order_fill(value: &Value, order_id: &Value) -> ReadResult {
    let d = record(value)?;
    let historical = d.contains("trade_timestamp")
        && !["fill_id", "exch_order_id", "trade_date"]
            .iter()
            .any(|name| d.contains(name));
    if historical {
        let observed = required_alias(d, &["order_id", "orderid"])?;
        if !matches!(view(order_id), Py::Str(wanted) if wanted == observed) {
            return invalid();
        }
        return from_indmoney_trade(value);
    }
    fill(value, order_id)
}

/// Normalises a segment trade-book row (`from_indmoney_tradebook_row`): a
/// current fill, its order id as the row gives it (`""` when absent).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row.
pub fn from_indmoney_tradebook_row(value: &Value) -> ReadResult {
    fill(value, &Value::Null)
}

/// Normalises a position row (`from_indmoney_position`) for the book's
/// `product`, which must be CNC, MIS or NRML in any case.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, another product or a segment
/// the mapping refuses.
pub fn from_indmoney_position(value: &Value, product: &Value) -> ReadResult {
    let d = record(value)?;
    let product = match view(product) {
        Py::Str(s) => s.to_uppercase(),
        _ => String::new(),
    };
    if !["CNC", "MIS", "NRML"].contains(&product.as_str()) {
        return invalid();
    }
    let security_id = text(d, "security_id", false, false)?;
    let mut position = PyDict::new();
    position.set("symbol", Value::String(required_text(d, "trading_symbol")?));
    position.set("exchange", Value::from(exchange_segment(d)?));
    position.set("product", Value::String(product));
    position.set(
        "quantity",
        Value::String(required_number_text(d, "net_quantity")?),
    );
    put(&mut position, "instrument_id", security_id.clone());
    put(&mut position, "security_id", security_id);
    for (field, source) in [
        ("average_price", "average_price"),
        ("ltp", "last_traded_price"),
        ("pnl", "pnl_absolute"),
    ] {
        put(&mut position, field, number_text(d, source, false, false)?);
    }
    Ok(position.into_value())
}

/// Normalises a demat-holding row (`from_indmoney_holding`).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or a segment the mapping
/// refuses.
pub fn from_indmoney_holding(value: &Value) -> ReadResult {
    let d = record(value)?;
    let security_id = text(d, "security_id", false, false)?;
    let mut holding = PyDict::new();
    holding.set("symbol", Value::String(required_text(d, "trading_symbol")?));
    holding.set("exchange", Value::from(exchange_segment(d)?));
    holding.set(
        "quantity",
        Value::String(required_number_text(d, "quantity")?),
    );
    put(&mut holding, "instrument_id", security_id.clone());
    put(&mut holding, "security_id", security_id);
    put(&mut holding, "isin", text(d, "isin", false, true)?);
    for (field, source) in [
        ("average_price", "average_price"),
        ("ltp", "last_traded_price"),
        ("pnl", "pnl_absolute"),
        ("pnl_percent", "pnl_percent"),
    ] {
        put(&mut holding, field, number_text(d, source, false, false)?);
    }
    Ok(holding.into_value())
}

/// `unwrap`: a dict whose `status` reads `error` in any case is an API
/// error (Python writes its text, `resp.get("message") or resp`); a dict's `data` when it has one; anything else as it came. A dict
/// subclass is a foreign object here.
fn unwrap(resp: &Value) -> Read<&Value> {
    let Py::Dict(envelope) = view(resp) else {
        return Ok(resp);
    };
    let empty = Value::from("");
    let status = py_str(envelope.get("status").unwrap_or(&empty))?;
    if status
        .as_str()
        .is_some_and(|status| status.to_lowercase() == "error")
    {
        // The error text writes `resp.get("message") or resp`, which raises
        // for an int too long to write before the API error is raised.
        let message = envelope.get("message").filter(|message| truth(message));
        py_str(message.unwrap_or(resp))?;
        return Err(ReadError::ApiError);
    }
    Ok(envelope.get("data").unwrap_or(resp))
}

/// `_num`: Python's `float()`, 0.0 where it raises `TypeError` or
/// `ValueError`.
fn num(value: Option<&Value>) -> Read<f64> {
    match value {
        None => Ok(0.0),
        Some(value) => Ok(py_float(value)?.map_or(0.0, |(number, _)| number)),
    }
}

/// Python's `round(x, 2)`: correctly rounded to two places, ties to even,
/// infinities and NaN unchanged.
fn round2(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.2}").parse().unwrap_or(x)
}

/// Normalises the funds answer (`from_indmoney_funds`): the withdrawal
/// balance as available, the start-of-day balance as the total, their
/// difference (not below zero, rounded to two places) as used, all as
/// Python's `str()` of a float, and the data as it came.
///
/// # Errors
///
/// [`ReadError::ApiError`] for an envelope whose status is `error`,
/// [`ReadError::FloatOverflow`] for an int past the float range and
/// [`ReadError::IntText`] for a status Python cannot write as text.
pub fn from_indmoney_funds(value: &Value) -> ReadResult {
    let data = unwrap(value)?;
    let mut funds = PyDict::new();
    let Py::Dict(d) = view(data) else {
        for field in ["available_balance", "used_margin", "total_balance"] {
            funds.set(field, Value::from("0"));
        }
        funds.set("extra", PyDict::new().into_value());
        return Ok(funds.into_value());
    };
    let sod = num(d.get("sod_balance"))?;
    let withdrawal = num(d.get("withdrawal_balance"))?;
    let difference = sod - withdrawal;
    // Python's max(difference, 0.0) keeps the first unless 0.0 is greater.
    let used = round2(if 0.0 > difference { 0.0 } else { difference });
    funds.set("available_balance", Value::String(float_repr(withdrawal)));
    funds.set("used_margin", Value::String(float_repr(used)));
    funds.set("total_balance", Value::String(float_repr(sod)));
    funds.set("extra", data.clone());
    Ok(funds.into_value())
}

/// `str(data.get(key, 0))`.
fn str_of_key(d: Option<Dict<'_>>, key: &str) -> Read<Value> {
    match d.and_then(|d| d.get(key)) {
        Some(value) => py_str(value),
        None => Ok(Value::from("0")),
    }
}

/// Normalises the margin answer (`from_indmoney_margin`): each margin figure
/// as Python's `str()` of it (`"0"` when absent), the total also as the
/// required margin, and the charges as they came (`{}` when absent or
/// false).
///
/// # Errors
///
/// [`ReadError::ApiError`] for an envelope whose status is `error` and
/// [`ReadError::IntText`] for a value Python cannot write as text.
pub fn from_indmoney_margin(value: &Value) -> ReadResult {
    let data = unwrap(value)?;
    let d = match view(data) {
        Py::Dict(d) => Some(d),
        _ => None,
    };
    let total = str_of_key(d, "total_margin")?;
    let mut margin = PyDict::new();
    margin.set("required_margin", total.clone());
    margin.set("total_margin", total);
    for field in [
        "span_margin",
        "exposure_margin",
        "available_balance",
        "insufficient_balance",
        "brokerage",
        "var_margin",
        "delivery_margin",
        "hedge_benefit",
    ] {
        margin.set(field, str_of_key(d, field)?);
    }
    let charges = d
        .and_then(|d| d.get("charges"))
        .filter(|charges| truth(charges))
        .cloned()
        .unwrap_or_else(|| PyDict::new().into_value());
    margin.set("charges", charges);
    Ok(margin.into_value())
}

#[cfg(test)]
mod tests {
    use super::super::reads::pyvalue::float_value;
    use super::*;
    use serde_json::json;

    #[test]
    fn round2_ties_to_even_on_the_exact_value() {
        assert_eq!(round2(0.125), 0.12);
        assert_eq!(round2(0.375), 0.38);
        assert_eq!(round2(2.675), 2.67);
        assert!(round2(-0.0).is_sign_negative());
        assert!(round2(f64::NAN).is_nan());
        assert_eq!(float_value(round2(1e300)), float_value(1e300));
    }

    #[test]
    fn identities_refuse_spaces_and_separators() {
        assert!(is_identity("EQ-1234"));
        for text in [
            "",
            "A B",
            "A/B",
            "A?B",
            "A#B",
            "A\\B",
            "A\u{7}",
            "A\u{3000}B",
        ] {
            assert!(!is_identity(text), "{text:?}");
        }
    }

    #[test]
    fn an_error_envelope_is_an_api_error() {
        let answer = json!({"status": "ERROR", "message": "x"});
        assert_eq!(from_indmoney_funds(&answer), Err(ReadError::ApiError));
        assert_eq!(from_indmoney_margin(&answer), Err(ReadError::ApiError));
    }
}
