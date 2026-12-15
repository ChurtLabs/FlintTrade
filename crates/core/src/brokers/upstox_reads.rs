//! Upstox account reads: the order book, positions, holdings, the trade book,
//! the margin check, funds and the trade history, normalised exactly as the
//! gateway's Python reads did.
//!
//! Each read takes one Upstox record (the margin check, funds and the trade
//! history take the whole answer) as tagged JSON (see [`super::reads`]) and
//! answers the Python value the gateway's read answered, as tagged JSON too:
//! every dict is a `{"$py": "dict", "items": [...]}` tag in the order Python
//! wrote its keys. Prices and quantities keep Upstox's own text; a value the
//! read only copies (`multiplier`, `fx_rate`, `close_price`, an envelope's
//! data) is copied as it came. Python's `str()` of a list, dict or foreign
//! object is a `str_of` tag that the Python side writes.
//!
//! The exchange comes from the record or, when blank, from the instrument
//! token's segment through [`super::upstox`]. Order type and product map
//! there too, except product `D`, which the read takes as NRML on a
//! derivative exchange or a segment naming `_FO`, `_CD` or `_COM`, else CNC,
//! as the gateway did. A value the mapping refuses is a
//! [`ReadError::Refused`] carrying the mapping's code.
//!
//! The order book's pending quantity and the position's accounting check are
//! worked out as Python did: whole numbers exactly, the accounting sum in
//! Python's default decimal context. Funds add amounts as Python floats.
//!
//! Nothing here talks to Upstox or decides whether an order is sent.

use std::cmp::Ordering;

use serde_json::{Map, Value};

use super::reads::PyDict;
pub use super::reads::ReadError;
use super::reads::pydecimal::{INT_TEXT_LIMIT, Parsed, PyDecimal, PyNat};
use super::reads::pyvalue::{
    Dict, Py, float_repr, int_text_error, is_blank, py_float, py_str, py_strip, view,
};
use super::upstox;
use crate::codes::Exchange;

/// A normalised answer as tagged JSON, or why the record could not be read.
pub type ReadResult = Result<Value, ReadError>;

/// Which Upstox answer a read normalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstoxRead {
    /// An order-book row (`from_upstox_order`).
    Order,
    /// A position row (`from_upstox_position`).
    Position,
    /// A holding row (`from_upstox_holding`).
    Holding,
    /// A trade-book row (`from_upstox_trade`).
    Trade,
    /// The margin-check answer, envelope included (`from_upstox_margin`).
    Margin,
    /// The funds answer, envelope included (`from_upstox_funds`).
    Funds,
    /// The historical-trades answer, envelope included
    /// (`from_upstox_trade_history`).
    TradeHistory,
}

impl UpstoxRead {
    /// Every read, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Order,
        Self::Position,
        Self::Holding,
        Self::Trade,
        Self::Margin,
        Self::Funds,
        Self::TradeHistory,
    ];

    /// The stable code: `order`, `position`, `holding`, `trade`, `margin`,
    /// `funds` or `trade_history`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Position => "position",
            Self::Holding => "holding",
            Self::Trade => "trade",
            Self::Margin => "margin",
            Self::Funds => "funds",
            Self::TradeHistory => "trade_history",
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
        match self {
            Self::Order => from_upstox_order(value),
            Self::Position => from_upstox_position(value),
            Self::Holding => from_upstox_holding(value),
            Self::Trade => from_upstox_trade(value),
            Self::Margin => from_upstox_margin(value),
            Self::Funds => from_upstox_funds(value),
            Self::TradeHistory => from_upstox_trade_history(value),
        }
    }
}

type Read<T> = Result<T, ReadError>;

const fn invalid<T>() -> Read<T> {
    Err(ReadError::Invalid)
}

/// A number field: Python's `str()` of it and its decimal.
struct Num {
    text: String,
    value: PyDecimal,
}

/// `_response_record`: a dict whose keys are all `str`.
fn record(value: &Value) -> Read<Dict<'_>> {
    match view(value) {
        Py::Dict(dict) if dict.text_keys() => Ok(dict),
        _ => invalid(),
    }
}

/// `None`, or text that is blank once stripped.
fn none_or_blank(value: &Value) -> bool {
    match view(value) {
        Py::None => true,
        Py::Str(s) => is_blank(s),
        _ => false,
    }
}

/// `_response_number`: the first present alias that is not `None` or blank,
/// an int, a finite float or text `Decimal()` reads as finite, copied as
/// Python's `str()` of it.
fn number(d: Dict<'_>, keys: &[&str], required: bool) -> Read<Option<Num>> {
    for key in keys {
        let Some(value) = d.get(key) else { continue };
        if none_or_blank(value) {
            if required {
                return invalid();
            }
            continue;
        }
        let text = match view(value) {
            Py::Int(Some(int), _) => int.text().into_owned(),
            Py::Int(None, tag) => return Err(int_text_error(tag)),
            Py::Float(f) if f.is_finite() => float_repr(f),
            Py::Str(s) => s.to_owned(),
            _ => return invalid(),
        };
        return match PyDecimal::parse(&text) {
            Parsed::Finite(value) => Ok(Some(Num { text, value })),
            Parsed::NotFinite | Parsed::Invalid => invalid(),
        };
    }
    if required {
        return invalid();
    }
    Ok(None)
}

fn required_number(d: Dict<'_>, keys: &[&str]) -> Read<Num> {
    number(d, keys, true)?.ok_or(ReadError::Invalid)
}

/// `_response_quantity`: an optional number that is whole and not negative.
fn quantity(d: Dict<'_>, key: &str) -> Read<Option<Num>> {
    let value = number(d, &[key], false)?;
    if let Some(number) = &value
        && (number.value.is_negative() || !number.value.is_integral())
    {
        return invalid();
    }
    Ok(value)
}

/// `_response_text_or_empty`: the first present alias that is not `None` or
/// blank, which must be text (copied as it came), else `""`.
fn text(d: Dict<'_>, keys: &[&str]) -> Read<Value> {
    for key in keys {
        let Some(value) = d.get(key) else { continue };
        if none_or_blank(value) {
            continue;
        }
        return match view(value) {
            Py::Str(_) | Py::BadStr => Ok(value.clone()),
            _ => invalid(),
        };
    }
    Ok(Value::from(""))
}

/// Python's truth value of a text the reads hold.
fn truthy(text: &Value) -> bool {
    match view(text) {
        Py::Str(s) => !s.is_empty(),
        _ => true,
    }
}

/// The characters of a text Python looks inside. Text Rust cannot read (an
/// unpaired surrogate) is refused here as an invalid answer.
fn chars(text: &Value) -> Read<&str> {
    match view(text) {
        Py::Str(s) => Ok(s),
        _ => invalid(),
    }
}

/// `exchange_from_segment` (`read_value`): blank stays blank.
fn exchange_from_segment(segment: &str) -> Read<Value> {
    if is_blank(segment) {
        return Ok(Value::from(""));
    }
    upstox::from_upstox_exchange(segment)
        .map(|exchange| Value::from(exchange.code()))
        .map_err(ReadError::Refused)
}

/// The record's `exchange`, or, when it is blank, the exchange of the
/// instrument token's segment (`_exchange_of_token`).
fn exchange(d: Dict<'_>, token: &Value) -> Read<Value> {
    let exchange = text(d, &["exchange"])?;
    if truthy(&exchange) {
        return Ok(exchange);
    }
    let token = chars(token)?;
    exchange_from_segment(token.split('|').next().unwrap_or_default())
}

/// `order_type_from_upstox` (`read_value`): blank stays blank.
fn order_type(value: &Value) -> Read<Value> {
    let value = chars(value)?;
    if is_blank(value) {
        return Ok(Value::from(""));
    }
    upstox::from_upstox_order_type(value)
        .map(|order_type| Value::from(order_type.code()))
        .map_err(ReadError::Refused)
}

/// FlintTrade exchanges whose `D` product is carry-forward F&O (NRML).
const DERIVATIVE_EXCHANGES: &[&str] = &["NFO", "BFO", "CDS", "BCD", "MCX"];

/// `_product_from_upstox`: `D` is NRML on a derivative exchange or a segment
/// naming `_FO`, `_CD` or `_COM`, else CNC; any other code maps through
/// [`upstox::from_upstox_product`] (blank stays blank).
fn product(code: &Value, exchange: &Value, segment: &Value) -> Read<Value> {
    let code = chars(code)?.to_uppercase();
    if code != "D" {
        if is_blank(&code) {
            return Ok(Value::from(""));
        }
        return upstox::from_upstox_product(&code, Exchange::Nse)
            .map(|product| Value::from(product.code()))
            .map_err(ReadError::Refused);
    }
    // Text with an unpaired surrogate is never one of the exchanges.
    let derivative_exchange = match view(exchange) {
        Py::Str(s) => DERIVATIVE_EXCHANGES.contains(&s.to_uppercase().as_str()),
        _ => false,
    };
    if derivative_exchange {
        return Ok(Value::from("NRML"));
    }
    let segment = chars(segment)?.to_uppercase();
    let derivative_segment = ["_FO", "_CD", "_COM"]
        .iter()
        .any(|marker| segment.contains(marker));
    Ok(Value::from(if derivative_segment { "NRML" } else { "CNC" }))
}

/// `d.get(key)`, `None` when absent.
fn get_or_none(d: Dict<'_>, key: &str) -> Value {
    d.get(key).cloned().unwrap_or(Value::Null)
}

/// `d.get("fx_rate", d.get("reference_rate"))`.
fn fx_rate(d: Dict<'_>) -> Value {
    d.get("fx_rate")
        .or_else(|| d.get("reference_rate"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn put_number(out: &mut PyDict, name: &str, value: Option<Num>) {
    if let Some(value) = value {
        out.set(name, Value::String(value.text));
    }
}

/// `int(Decimal(text))` of a checked quantity.
fn whole(number: &Num) -> Read<PyNat> {
    number.value.whole().ok_or(ReadError::Memory)
}

/// `str(int)` of a whole number the read made.
fn nat_text(number: &PyNat) -> Read<String> {
    if number.digit_count() > INT_TEXT_LIMIT {
        return Err(ReadError::NewIntText(number.digit_count()));
    }
    Ok(number.text())
}

/// Normalises an Upstox order-book row (`from_upstox_order`). A missing
/// pending quantity is the quantity less the filled quantity when both are
/// given.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or quantities that are
/// negative, fractional or filled past the order; [`ReadError::Refused`] for
/// a segment, order type or product Upstox does not document.
pub fn from_upstox_order(value: &Value) -> ReadResult {
    let d = record(value)?;
    let token = text(d, &["instrument_token"])?;
    let exchange = exchange(d, &token)?;
    let ordered = quantity(d, "quantity")?;
    let filled = quantity(d, "filled_quantity")?;
    let pending = quantity(d, "pending_quantity")?;
    if let Some(total) = &ordered {
        let total = whole(total)?;
        let mut known = PyNat::zero();
        for part in [&filled, &pending].into_iter().flatten() {
            known = known.add(&whole(part)?);
        }
        if known.compare(&total) == Ordering::Greater {
            return invalid();
        }
    }
    let pending = match (&pending, &ordered, &filled) {
        (Some(pending), _, _) => Some(pending.text.clone()),
        (None, Some(total), Some(filled)) => Some(nat_text(&whole(total)?.sub(&whole(filled)?))?),
        _ => None,
    };
    let order_kind = text(d, &["order_type"])?;
    let product_code = text(d, &["product"])?;
    let mut order = PyDict::new();
    order.set("orderid", text(d, &["order_id"])?);
    order.set("status", text(d, &["status"])?);
    order.set("symbol", text(d, &["trading_symbol", "tradingsymbol"])?);
    order.set("exchange", exchange.clone());
    order.set("segment", text(d, &["segment"])?);
    order.set("instrument_token", token.clone());
    order.set("tag", text(d, &["tag"])?);
    order.set("action", text(d, &["transaction_type"])?);
    order.set("pricetype", order_type(&order_kind)?);
    let segment = text(d, &["segment"])?;
    order.set("product", product(&product_code, &exchange, &segment)?);
    if let Some(pending) = pending {
        order.set("pending_quantity", Value::String(pending));
    }
    if truthy(&token) {
        order.set("instrument_id", token);
    }
    put_number(&mut order, "quantity", ordered);
    put_number(&mut order, "filled_quantity", filled);
    for field in ["price", "trigger_price", "average_price"] {
        let value = number(d, &[field], false)?;
        put_number(&mut order, field, value);
    }
    let disclosed = match number(d, &["disclosed_quantity"], false)? {
        Some(value) => Some(value),
        None => number(d, &["disclosedQuantity"], false)?,
    };
    put_number(&mut order, "disclosed_quantity", disclosed);
    Ok(order.into_value())
}

/// Normalises an Upstox position row (`from_upstox_position`). With the
/// overnight and both day quantities given, the net quantity must equal
/// overnight + day buy - day sell, and the answer is marked
/// `accounting_complete`.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or accounting that does not
/// add up, [`ReadError::Overflow`] for a sum past the decimal range and
/// [`ReadError::Refused`] for a segment or product Upstox does not document.
pub fn from_upstox_position(value: &Value) -> ReadResult {
    let d = record(value)?;
    let token = text(d, &["instrument_token"])?;
    let exchange = exchange(d, &token)?;
    let quantity = required_number(d, &["quantity"])?;
    let product_code = text(d, &["product"])?;
    let segment = text(d, &["segment"])?;
    let option_type = text(d, &["instrument_type", "option_type"])?;
    let option_type = py_strip(chars(&option_type)?).to_uppercase();
    let mut position = PyDict::new();
    position.set("symbol", text(d, &["trading_symbol", "tradingsymbol"])?);
    position.set("exchange", exchange.clone());
    position.set("segment", segment.clone());
    position.set("instrument_token", token.clone());
    position.set("product", product(&product_code, &exchange, &segment)?);
    position.set("quantity", Value::String(quantity.text.clone()));
    position.set("multiplier", get_or_none(d, "multiplier"));
    position.set("fx_rate", fx_rate(d));
    position.set("close_price", get_or_none(d, "close_price"));
    position.set("option_type", Value::String(option_type));
    position.set("expiry", text(d, &["expiry", "expiry_date"])?);
    position.set("underlying", text(d, &["underlying", "underlying_symbol"])?);
    if truthy(&token) {
        position.set("instrument_id", token);
    }
    for (field, keys) in [
        ("overnight_quantity", &["overnight_quantity"][..]),
        ("day_buy_quantity", &["day_buy_quantity"][..]),
        ("day_sell_quantity", &["day_sell_quantity"][..]),
        ("average_price", &["average_price", "buy_price"][..]),
        ("ltp", &["last_price"][..]),
        ("pnl", &["pnl"][..]),
    ] {
        let value = number(d, keys, false)?;
        put_number(&mut position, field, value);
    }
    if let Some(strike) = d.get("strike_price")
        && !matches!(view(strike), Py::None)
    {
        required_number(d, &["strike_price"])?;
        position.set("strike_price", strike.clone());
    }
    close_price_trusted(d, &mut position)?;
    let overnight = number(d, &["overnight_quantity"], false)?;
    let day_buy = number(d, &["day_buy_quantity"], false)?;
    let day_sell = number(d, &["day_sell_quantity"], false)?;
    if let (Some(overnight), Some(day_buy), Some(day_sell)) = (overnight, day_buy, day_sell) {
        let net = overnight
            .value
            .add(&day_buy.value)
            .and_then(|sum| sum.sub(&day_sell.value))
            .map_err(|_| ReadError::Overflow)?;
        if quantity.value.compare(&net) != Ordering::Equal {
            return invalid();
        }
        position.set("_emergency_accounting_complete", Value::Bool(true));
        position.set("accounting_complete", Value::Bool(true));
    }
    Ok(position.into_value())
}

/// A `close_price` that is given (not `None`) must be a number; it marks the
/// previous close as trusted.
fn close_price_trusted(d: Dict<'_>, out: &mut PyDict) -> Read<()> {
    if let Some(close) = d.get("close_price")
        && !matches!(view(close), Py::None)
    {
        required_number(d, &["close_price"])?;
        out.set("previous_close_trusted", Value::Bool(true));
    }
    Ok(())
}

/// Normalises an Upstox holding row (`from_upstox_holding`).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row and [`ReadError::Refused`] for
/// a segment or product Upstox does not document.
pub fn from_upstox_holding(value: &Value) -> ReadResult {
    let d = record(value)?;
    let token = text(d, &["instrument_token"])?;
    let exchange = exchange(d, &token)?;
    let product_code = text(d, &["product"])?;
    let mut holding = PyDict::new();
    holding.set("symbol", text(d, &["trading_symbol", "tradingsymbol"])?);
    holding.set("exchange", exchange.clone());
    let segment = text(d, &["segment"])?;
    holding.set("product", product(&product_code, &exchange, &segment)?);
    holding.set(
        "quantity",
        Value::String(required_number(d, &["quantity"])?.text),
    );
    holding.set("multiplier", get_or_none(d, "multiplier"));
    holding.set("fx_rate", fx_rate(d));
    holding.set("close_price", get_or_none(d, "close_price"));
    if truthy(&token) {
        holding.set("instrument_id", token);
    }
    for (field, key) in [
        ("average_price", "average_price"),
        ("ltp", "last_price"),
        ("pnl", "pnl"),
        ("t1_quantity", "t1_quantity"),
    ] {
        let value = number(d, &[key], false)?;
        put_number(&mut holding, field, value);
    }
    close_price_trusted(d, &mut holding)?;
    Ok(holding.into_value())
}

/// Normalises an Upstox trade-book row (`from_upstox_trade`).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or one without a quantity or
/// price, and [`ReadError::Refused`] for a segment or product Upstox does not
/// document.
pub fn from_upstox_trade(value: &Value) -> ReadResult {
    let d = record(value)?;
    let token = text(d, &["instrument_token"])?;
    let exchange = exchange(d, &token)?;
    let product_code = text(d, &["product"])?;
    let mut trade = PyDict::new();
    trade.set("orderid", text(d, &["order_id"])?);
    trade.set("symbol", text(d, &["trading_symbol", "tradingsymbol"])?);
    trade.set("exchange", exchange.clone());
    trade.set("action", text(d, &["transaction_type"])?);
    trade.set(
        "quantity",
        Value::String(required_number(d, &["quantity"])?.text),
    );
    trade.set(
        "price",
        Value::String(required_number(d, &["average_price", "price"])?.text),
    );
    let segment = text(d, &["segment"])?;
    trade.set("product", product(&product_code, &exchange, &segment)?);
    trade.set(
        "timestamp",
        text(d, &["exchange_timestamp", "order_timestamp"])?,
    );
    trade.set("multiplier", get_or_none(d, "multiplier"));
    trade.set("fx_rate", fx_rate(d));
    if truthy(&token) {
        trade.set("instrument_id", token);
    }
    Ok(trade.into_value())
}

/// An envelope's data as Python's reads take it:
/// `resp.get("data", resp) if isinstance(resp, dict) else {}`. A dict
/// subclass is a foreign object here.
fn envelope_data(resp: &Value) -> Value {
    match view(resp) {
        Py::Dict(envelope) => envelope.get("data").unwrap_or(resp).clone(),
        _ => Value::Object(Map::new()),
    }
}

/// `str(d.get(key, default))` with `default` a Python int.
fn str_of_key(d: Option<Dict<'_>>, key: &str, default: i64) -> Read<Value> {
    match d.and_then(|d| d.get(key)) {
        Some(value) => py_str(value),
        None => Ok(Value::String(default.to_string())),
    }
}

fn as_dict(value: &Value) -> Option<Dict<'_>> {
    match view(value) {
        Py::Dict(dict) => Some(dict),
        _ => None,
    }
}

/// Normalises the Upstox margin-check answer (`from_upstox_margin`): the
/// required and final margin as Python's `str()` of them (0 when absent),
/// no balance (`"0"`), and the data as it came.
///
/// # Errors
///
/// [`ReadError::IntText`] for an amount Python cannot write as text.
pub fn from_upstox_margin(value: &Value) -> ReadResult {
    let mut data = envelope_data(value);
    if as_dict(&data).is_none() {
        data = Value::Object(Map::new());
    }
    let fields = as_dict(&data);
    let mut margin = PyDict::new();
    margin.set("required_margin", str_of_key(fields, "required_margin", 0)?);
    margin.set("final_margin", str_of_key(fields, "final_margin", 0)?);
    margin.set("available_balance", Value::from("0"));
    margin.set("extra", data.clone());
    Ok(margin.into_value())
}

/// `_num`: a bool is 0.0, as is anything Python's `float()` refuses.
fn num(value: &Value) -> Read<f64> {
    if matches!(view(value), Py::Bool(_)) {
        return Ok(0.0);
    }
    Ok(py_float(value)?.map_or(0.0, |(number, _)| number))
}

/// `value.get(key, {})`, read as `{}` when it is not a dict.
fn sub_dict<'a>(d: Option<Dict<'a>>, key: &str) -> Option<Dict<'a>> {
    d.and_then(|d| d.get(key)).and_then(as_dict)
}

/// Normalises the Upstox funds answer (`from_upstox_funds`): the data is
/// copied as it came, a list included. The V3
/// `available_to_trade` breakdown gives the available total, the cash and
/// pledge margin used and the opening cash balance; a V2 answer gives the
/// equity's available and used margin and no opening capital. Totals add as
/// Python floats.
///
/// # Errors
///
/// [`ReadError::IntText`] for an amount Python cannot write as text and
/// [`ReadError::FloatOverflow`] for an int past the float range.
pub fn from_upstox_funds(value: &Value) -> ReadResult {
    let data = envelope_data(value);
    let fields = as_dict(&data);
    let zero = Value::from(0);
    let breakdown = fields
        .and_then(|d| d.get("available_to_trade"))
        .and_then(as_dict);
    let (available, used, opening) = if let Some(breakdown) = breakdown {
        let cash_available = sub_dict(Some(breakdown), "cash_available_to_trade");
        let pledge_available = sub_dict(Some(breakdown), "pledge_available_to_trade");
        let cash_margin = sub_dict(cash_available, "margin_used");
        let pledge_margin = sub_dict(pledge_available, "margin_used");
        let cash = sub_dict(cash_available, "cash");
        let available = breakdown.get("total").unwrap_or(&zero);
        let cash_used = num(cash_margin.and_then(|d| d.get("total")).unwrap_or(&zero))?;
        let pledge_used = num(pledge_margin.and_then(|d| d.get("total")).unwrap_or(&zero))?;
        let used = super::reads::pyvalue::float_value(cash_used + pledge_used);
        let opening = cash.and_then(|d| d.get("opening_balance")).unwrap_or(&zero);
        (available, used, opening)
    } else {
        let equity = sub_dict(fields, "equity");
        let available = equity
            .and_then(|d| d.get("available_margin"))
            .unwrap_or(&zero);
        let used = equity
            .and_then(|d| d.get("used_margin"))
            .unwrap_or(&zero)
            .clone();
        (available, used, &zero)
    };
    let mut funds = PyDict::new();
    funds.set("available_balance", py_str(available)?);
    funds.set("used_margin", py_str(&used)?);
    let total = num(available)? + num(&used)?;
    funds.set("total_balance", Value::String(float_repr(total)));
    funds.set("opening_risk_capital", py_str(opening)?);
    funds.set("extra", data.clone());
    Ok(funds.into_value())
}

/// `str(d.get(key, default))` for a trade-history row.
fn row_str(d: Dict<'_>, key: &str, default: &Value) -> Read<Value> {
    py_str(d.get(key).unwrap_or(default))
}

/// Normalises the historical-trades answer (`from_upstox_trade_history`):
/// one dict for each dict row of a `data` list (other rows are skipped), its
/// identifiers, amounts and dates as Python's `str()` of them and its
/// symbol, exchange, segment and side as they came.
///
/// # Errors
///
/// [`ReadError::IntText`] for a value Python cannot write as text.
pub fn from_upstox_trade_history(value: &Value) -> ReadResult {
    let empty = Value::from("");
    let zero = Value::from(0);
    let rows = match view(value) {
        Py::Dict(envelope) => envelope.get("data"),
        _ => None,
    };
    let mut out = Vec::new();
    for row in rows.and_then(Value::as_array).into_iter().flatten() {
        let Py::Dict(d) = view(row) else { continue };
        let mut trade = PyDict::new();
        trade.set("trade_id", row_str(d, "trade_id", &empty)?);
        let symbol = d
            .get("symbol")
            .or_else(|| d.get("scrip_name"))
            .unwrap_or(&empty);
        trade.set("symbol", symbol.clone());
        for (field, key) in [
            ("exchange", "exchange"),
            ("segment", "segment"),
            ("action", "transaction_type"),
        ] {
            trade.set(field, d.get(key).unwrap_or(&empty).clone());
        }
        for field in ["quantity", "price", "amount"] {
            trade.set(field, row_str(d, field, &zero)?);
        }
        for field in ["trade_date", "isin", "instrument_token"] {
            trade.set(field, row_str(d, field, &empty)?);
        }
        out.push(trade.into_value());
    }
    Ok(Value::Array(out))
}
