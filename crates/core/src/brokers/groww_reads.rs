//! Groww account reads: the order book, the trade book, positions, holdings
//! and the margin (funds) answer, normalised exactly as the gateway's Python
//! reads did.
//!
//! Each read takes one Groww record as tagged JSON (see [`super::reads`]) and
//! answers the Python value the gateway's read answered, as tagged JSON too:
//! every dict is a `{"$py": "dict", "items": [...]}` tag in the order Python
//! wrote its keys. Numbers keep Groww's own value (an int stays an int, a
//! float a float, text the text), and the funds answer is copied whole as
//! `raw`.
//!
//! The gateway keeps Groww's own tables here until its open register rows are
//! settled, and so does this port: exchange and segment pairs (MCX and
//! `COMMODITY` included), products (`MARGIN` is NRML), order types (`SL-M`,
//! `SLM`, `STOP_LOSS_LIMIT`, `STOP_LOSS_MARKET` too). Only the side and the
//! order status go through [`super::groww`] and [`super::wire`], as the
//! gateway's did; a status the mapping refuses is `UNKNOWN`.
//!
//! A trade read takes the list `[row, missing]`: `missing` is the gateway's
//! own marker object, which Python's read answers as the trade id of a row
//! that has none, so the port answers it too.
//!
//! Nothing here talks to Groww or decides whether an order is sent.

use std::cmp::Ordering;

use serde_json::Value;

use super::reads::PyDict;
pub use super::reads::ReadError;
use super::reads::pydecimal::{INT_TEXT_LIMIT, Parsed, PyDecimal, PyNat};
use super::reads::pyvalue::{
    Dict, Py, float_repr, float_value, int_text_error, int_value, is_blank, py_float, view,
};
use super::{Broker, groww, wire};

/// A normalised answer as tagged JSON, or why the record could not be read.
pub type ReadResult = Result<Value, ReadError>;

/// Which Groww answer a read normalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowwRead {
    /// An order-book row (`from_order`).
    Order,
    /// A trade row with the gateway's missing marker: `[row, missing]`
    /// (`from_trade`).
    Trade,
    /// A position row (`from_position`).
    Position,
    /// A holding row (`from_holding`).
    Holding,
    /// The margin answer's payload (`from_funds`).
    Funds,
}

impl GrowwRead {
    /// Every read, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Order,
        Self::Trade,
        Self::Position,
        Self::Holding,
        Self::Funds,
    ];

    /// The stable code: `order`, `trade`, `position`, `holding` or `funds`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Trade => "trade",
            Self::Position => "position",
            Self::Holding => "holding",
            Self::Funds => "funds",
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
            Self::Order => from_groww_order(value),
            Self::Trade => match value.as_array().map(Vec::as_slice) {
                Some([row, missing]) => from_groww_trade(row, missing),
                _ => Err(ReadError::Invalid),
            },
            Self::Position => from_groww_position(value),
            Self::Holding => from_groww_holding(value),
            Self::Funds => from_groww_funds(value),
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

/// `_response_text`: the first present alias, `None` skipped unless
/// `required`; it must be non-empty text.
fn text(d: Dict<'_>, names: &[&str], required: bool) -> Read<Option<String>> {
    for name in names {
        let Some(value) = d.get(name) else { continue };
        return match view(value) {
            Py::None if !required => continue,
            Py::Str(s) if !s.is_empty() => Ok(Some(s.to_owned())),
            Py::BadStr => Err(utf8_error(value)),
            _ => invalid(),
        };
    }
    if required {
        return invalid();
    }
    Ok(None)
}

fn required_text(d: Dict<'_>, names: &[&str]) -> Read<String> {
    text(d, names, true)?.ok_or(ReadError::Invalid)
}

/// `_response_number`: the first present alias, `None` skipped unless
/// `required` and blank text skipped with `empty_absent`; an int, a finite
/// float or text `Decimal()` reads as finite, answered as it came.
fn number(d: Dict<'_>, names: &[&str], required: bool, empty_absent: bool) -> Read<Option<Value>> {
    for name in names {
        let Some(value) = d.get(name) else { continue };
        return match view(value) {
            Py::None if !required => continue,
            Py::Int(..) => Ok(Some(value.clone())),
            Py::Float(f) if f.is_finite() => Ok(Some(value.clone())),
            Py::Str(s) if is_blank(s) => {
                if empty_absent && !required {
                    continue;
                }
                invalid()
            }
            Py::Str(s) => match PyDecimal::parse(s) {
                Parsed::Finite(_) => Ok(Some(value.clone())),
                Parsed::NotFinite | Parsed::Invalid => invalid(),
            },
            _ => invalid(),
        };
    }
    if required {
        return invalid();
    }
    Ok(None)
}

fn required_number(d: Dict<'_>, names: &[&str]) -> Read<Value> {
    number(d, names, true, false)?.ok_or(ReadError::Invalid)
}

/// `Decimal(str(value))` of a number `number` answered.
fn decimal_of(value: &Value) -> Read<PyDecimal> {
    let text = match view(value) {
        Py::Int(Some(int), _) => int.text().into_owned(),
        Py::Int(None, tag) => return Err(int_text_error(tag)),
        Py::Float(f) => float_repr(f),
        Py::Str(s) => s.to_owned(),
        _ => return invalid(),
    };
    match PyDecimal::parse(&text) {
        Parsed::Finite(number) => Ok(number),
        Parsed::NotFinite | Parsed::Invalid => invalid(),
    }
}

/// The gateway's `_DECIMAL_TEXT`: ASCII digits with an optional sign, point
/// and exponent.
fn decimal_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let whole = digits(&mut i);
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let fraction = digits(&mut i);
        if whole == 0 && fraction == 0 {
            return false;
        }
    } else if whole == 0 {
        return false;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == bytes.len()
}

/// `_response_quantity`: an optional quantity that is whole and not
/// negative, answered as it came, with its decimal.
fn quantity(d: Dict<'_>, name: &str) -> Read<Option<(Value, PyDecimal)>> {
    let Some(value) = number(d, &[name], false, true)? else {
        return Ok(None);
    };
    if let Py::Str(s) = view(&value)
        && !decimal_text(s)
    {
        return invalid();
    }
    let number = decimal_of(&value)?;
    if number.is_negative() || !number.is_integral() {
        return invalid();
    }
    Ok(Some((value, number)))
}

/// `_response_exchange`: the FlintTrade exchange for Groww's exchange and
/// segment. `strict` needs both and one of Groww's pairs; otherwise an
/// absent exchange is absent and a known exchange with a blank or known
/// segment is read.
fn exchange(d: Dict<'_>, strict: bool) -> Read<Option<String>> {
    let exchange = text(d, &["exchange"], false)?;
    if !strict && exchange.is_none() {
        return Ok(None);
    }
    let segment = text(d, &["segment"], false)?;
    if strict {
        let (Some(exchange), Some(segment)) = (exchange, segment) else {
            return invalid();
        };
        let mapped = match (
            exchange.to_uppercase().as_str(),
            segment.to_uppercase().as_str(),
        ) {
            ("NSE", "CASH") => "NSE",
            ("BSE", "CASH") => "BSE",
            ("NSE", "FNO") => "NFO",
            ("BSE", "FNO") => "BFO",
            ("MCX", "COMMODITY") => "MCX",
            _ => return invalid(),
        };
        return Ok(Some(mapped.to_owned()));
    }
    let exchange = exchange.unwrap_or_default().to_uppercase();
    let segment = segment.unwrap_or_default().to_uppercase();
    if !["NSE", "BSE", "MCX"].contains(&exchange.as_str())
        || !["", "CASH", "FNO", "COMMODITY"].contains(&segment.as_str())
    {
        return invalid();
    }
    if segment == "COMMODITY" || exchange == "MCX" {
        return Ok(Some("MCX".to_owned()));
    }
    if segment == "FNO" {
        return Ok(Some(
            if exchange == "BSE" { "BFO" } else { "NFO" }.to_owned(),
        ));
    }
    Ok(Some(exchange))
}

/// `_response_product`: Groww's product, `MARGIN` read as NRML.
fn product(d: Dict<'_>) -> Read<Option<&'static str>> {
    let Some(value) = text(d, &["product"], false)? else {
        return Ok(None);
    };
    match value.to_uppercase().as_str() {
        "MIS" => Ok(Some("MIS")),
        "CNC" => Ok(Some("CNC")),
        "NRML" | "MARGIN" => Ok(Some("NRML")),
        _ => invalid(),
    }
}

/// `_response_side`: BUY or SELL through [`groww::from_groww_side`].
fn side(value: &str) -> Read<&'static str> {
    groww::from_groww_side(value)
        .map(crate::codes::Side::code)
        .map_err(|_| ReadError::Invalid)
}

/// `str(int)` of a whole number the read made, as `_quantity` writes it.
fn nat_text(number: &PyNat) -> Read<String> {
    if number.digit_count() > INT_TEXT_LIMIT {
        return Err(ReadError::NewIntText(number.digit_count()));
    }
    Ok(number.text())
}

/// `_status`: FlintTrade's status for Groww's, by the order's quantity and
/// filled quantity; a status the mapping refuses is `UNKNOWN`.
fn status(raw: &str, quantity: &PyNat, filled: &PyNat) -> Read<String> {
    let quantity = nat_text(quantity)?;
    let filled = nat_text(filled)?;
    Ok(
        wire::call(Broker::Groww, "order_status", &[raw, &quantity, &filled])
            .ok()
            .and_then(|mut answer| answer.pop())
            .unwrap_or_else(|| "UNKNOWN".to_owned()),
    )
}

fn whole(number: &PyDecimal) -> Read<PyNat> {
    number.whole().ok_or(ReadError::Memory)
}

fn put(out: &mut PyDict, name: &str, value: Option<Value>) {
    if let Some(value) = value {
        out.set(name, value);
    }
}

fn put_text(out: &mut PyDict, name: &str, value: Option<String>) {
    put(out, name, value.map(Value::String));
}

/// Normalises a Groww order-book row (`from_order`).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, quantities that are negative,
/// fractional or filled past the order, or an exchange, side, order type or
/// product the gateway's tables do not hold; [`ReadError::Utf8`] for text
/// with an unpaired surrogate.
pub fn from_groww_order(value: &Value) -> ReadResult {
    let d = record(value)?;
    let ordered = quantity(d, "quantity")?;
    let filled = quantity(d, "filled_quantity")?;
    let remaining = quantity(d, "remaining_quantity")?;
    let total = ordered.as_ref().map(|(_, n)| whole(n)).transpose()?;
    let filled_count = filled.as_ref().map(|(_, n)| whole(n)).transpose()?;
    let remaining_count = remaining.as_ref().map(|(_, n)| whole(n)).transpose()?;
    if let Some(total) = &total {
        let zero = PyNat::zero();
        let known = filled_count
            .as_ref()
            .unwrap_or(&zero)
            .add(remaining_count.as_ref().unwrap_or(&zero));
        if known.compare(total) == Ordering::Greater {
            return invalid();
        }
    }
    let raw_status = required_text(d, &["order_status", "status"])?;
    let zero = PyNat::zero();
    let (status_quantity, status_filled) = match &total {
        Some(total) => (total, filled_count.as_ref().unwrap_or(&zero)),
        None => (&zero, &zero),
    };
    let canonical = status(&raw_status, status_quantity, status_filled)?;
    let mut order = PyDict::new();
    order.set("status", Value::String(canonical));
    order.set("raw_status", Value::String(raw_status));
    let order_id = text(d, &["groww_order_id", "order_id"], false)?;
    let symbol = text(d, &["trading_symbol"], false)?;
    let exchange = if d.contains("exchange") || d.contains("segment") {
        exchange(d, true)?
    } else {
        None
    };
    let price = number(d, &["price"], false, true)?;
    let trigger_price = number(d, &["trigger_price"], false, true)?;
    let average_price = number(d, &["average_fill_price", "average_price"], false, true)?;
    let timestamp = text(d, &["created_at", "order_date_time"], false)?;
    let reference = text(d, &["order_reference_id"], false)?;
    let remark = text(d, &["remark"], false)?;
    put_text(&mut order, "orderid", order_id);
    put_text(&mut order, "symbol", symbol);
    put_text(&mut order, "exchange", exchange);
    put(&mut order, "quantity", ordered.map(|(v, _)| v));
    put(&mut order, "filled_quantity", filled.map(|(v, _)| v));
    put(&mut order, "remaining_quantity", remaining.map(|(v, _)| v));
    put(&mut order, "price", price);
    put(&mut order, "trigger_price", trigger_price);
    put(&mut order, "average_price", average_price);
    put_text(&mut order, "order_timestamp", timestamp);
    put_text(&mut order, "order_reference_id", reference);
    put_text(&mut order, "remark", remark);
    if let Some(action) = text(d, &["transaction_type"], false)? {
        let action = side(&action)?;
        order.set("action", Value::from(action));
        order.set("transaction_type", Value::from(action));
    }
    if let Some(kind) = text(d, &["order_type"], false)? {
        let mapped = match kind.to_uppercase().as_str() {
            "MARKET" => "MARKET",
            "LIMIT" => "LIMIT",
            "SL" | "STOP_LOSS_LIMIT" => "SL",
            "SL-M" | "SLM" | "SL_M" | "STOP_LOSS_MARKET" => "SL-M",
            _ => return invalid(),
        };
        order.set("pricetype", Value::from(mapped));
        order.set("order_type", Value::from(mapped));
    }
    put(&mut order, "product", product(d)?.map(Value::from));
    Ok(order.into_value())
}

/// `_response_trade_id`: `groww_trade_id` when it is non-empty text, else
/// `exchange_trade_id`, else `missing`.
fn trade_id(d: Dict<'_>, missing: &Value) -> Read<Value> {
    if let Some(primary) = d.get("groww_trade_id") {
        match view(primary) {
            Py::Str("") => {}
            Py::Str(s) if is_blank(s) => return invalid(),
            Py::Str(s) => return Ok(Value::from(s)),
            Py::BadStr => return Err(utf8_error(primary)),
            _ => return invalid(),
        }
    }
    match text(d, &["exchange_trade_id"], false)? {
        Some(secondary) if is_blank(&secondary) => invalid(),
        Some(secondary) => Ok(Value::String(secondary)),
        None => Ok(missing.clone()),
    }
}

/// Normalises a Groww trade row (`from_trade`); `missing` is the gateway's
/// marker, answered as the trade id when the row has none.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or one without a symbol,
/// exchange, side, quantity, price, product or time; [`ReadError::Utf8`] for
/// text with an unpaired surrogate.
pub fn from_groww_trade(value: &Value, missing: &Value) -> ReadResult {
    let d = record(value)?;
    let mut trade = PyDict::new();
    trade.set("tradeid", trade_id(d, missing)?);
    trade.set(
        "symbol",
        Value::String(required_text(d, &["trading_symbol"])?),
    );
    let exchange = exchange(d, true)?.ok_or(ReadError::Invalid)?;
    trade.set("exchange", Value::String(exchange));
    let action = required_text(d, &["transaction_type"])?;
    trade.set("action", Value::from(side(&action)?));
    trade.set("quantity", required_number(d, &["quantity"])?);
    trade.set("price", required_number(d, &["price", "average_price"])?);
    trade.set(
        "product",
        Value::from(product(d)?.ok_or(ReadError::Invalid)?),
    );
    trade.set(
        "timestamp",
        Value::String(required_text(d, &["trade_date_time", "created_at"])?),
    );
    put_text(&mut trade, "orderid", text(d, &["groww_order_id"], false)?);
    Ok(trade.into_value())
}

/// Normalises a Groww position row (`from_position`). Without `quantity`,
/// the net is `credit_quantity - debit_quantity` in Python's default decimal
/// context: an int for two ints, a float when either is a float, else text.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, a net past the float range or
/// an exchange or product the gateway's tables do not hold;
/// [`ReadError::Overflow`] for a net past the decimal range.
pub fn from_groww_position(value: &Value) -> ReadResult {
    let d = record(value)?;
    let quantity = if d.contains("quantity") {
        required_number(d, &["quantity"])?
    } else {
        let credit = required_number(d, &["credit_quantity"])?;
        let debit = required_number(d, &["debit_quantity"])?;
        let net = decimal_of(&credit)?
            .sub(&decimal_of(&debit)?)
            .map_err(|_| ReadError::Overflow)?;
        match (view(&credit), view(&debit)) {
            (Py::Int(..), Py::Int(..)) => int_value(&net.int_text()),
            (Py::Float(_), _) | (_, Py::Float(_)) => {
                let float = net.to_f64();
                if !float.is_finite() {
                    return invalid();
                }
                float_value(float)
            }
            _ => Value::String(net.to_text()),
        }
    };
    let mut position = PyDict::new();
    position.set("quantity", quantity);
    let symbol = text(d, &["trading_symbol"], false)?;
    let exchange = exchange(d, true)?;
    let product = product(d)?;
    let average_price = number(d, &["average_price", "net_price"], false, false)?;
    let ltp = number(d, &["ltp", "last_price"], false, false)?;
    let pnl = number(d, &["pnl", "realised_pnl", "unrealised_pnl"], false, false)?;
    put_text(&mut position, "symbol", symbol);
    put_text(&mut position, "exchange", exchange);
    put(&mut position, "product", product.map(Value::from));
    put(&mut position, "average_price", average_price);
    put(&mut position, "ltp", ltp);
    put(&mut position, "pnl", pnl);
    Ok(position.into_value())
}

/// Normalises a Groww holding row (`from_holding`).
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or an exchange or product the
/// gateway's tables do not hold; [`ReadError::Utf8`] for text with an
/// unpaired surrogate.
pub fn from_groww_holding(value: &Value) -> ReadResult {
    let d = record(value)?;
    let mut holding = PyDict::new();
    holding.set("quantity", required_number(d, &["quantity"])?);
    let symbol = text(d, &["trading_symbol"], false)?;
    let exchange = exchange(d, false)?;
    let product = product(d)?;
    let average_price = number(d, &["average_price"], false, false)?;
    let ltp = number(d, &["ltp", "last_price"], false, false)?;
    let isin = text(d, &["isin"], false)?;
    put_text(&mut holding, "symbol", symbol);
    put_text(&mut holding, "exchange", exchange);
    put(&mut holding, "product", product.map(Value::from));
    put(&mut holding, "average_price", average_price);
    put(&mut holding, "ltp", ltp);
    put_text(&mut holding, "isin", isin);
    Ok(holding.into_value())
}

/// `_float`: `None`, `""` and anything Python's `float()` refuses read as
/// 0.0; answers the float and the Python object it is.
fn amount(d: Dict<'_>, key: &str) -> Read<(f64, Value)> {
    let zero = || (0.0, float_value(0.0));
    let Some(value) = d.get(key) else {
        return Ok(zero());
    };
    match view(value) {
        Py::None => Ok(zero()),
        Py::Str("") => Ok(zero()),
        _ => Ok(py_float(value)?.unwrap_or_else(zero)),
    }
}

/// Normalises Groww's margin payload (`from_funds`): cash, collateral,
/// margin used and charges as Python floats, and the payload as it came.
///
/// # Errors
///
/// [`ReadError::NoAttribute`] for a payload that is not a dict (Python's
/// `get` is missing) and [`ReadError::FloatOverflow`] for an int past the
/// float range.
pub fn from_groww_funds(value: &Value) -> ReadResult {
    let Py::Dict(d) = view(value) else {
        return Err(ReadError::NoAttribute);
    };
    let mut funds = PyDict::new();
    funds.set("availablecash", amount(d, "clear_cash")?.1);
    funds.set("available_cash", amount(d, "clear_cash")?.1);
    let total = amount(d, "clear_cash")?.0 + amount(d, "collateral_available")?.0;
    funds.set("total_balance", float_value(total));
    funds.set("used_margin", amount(d, "net_margin_used")?.1);
    funds.set("collateral", amount(d, "collateral_available")?.1);
    funds.set(
        "brokerage_and_charges",
        amount(d, "brokerage_and_charges")?.1,
    );
    funds.set("raw", value.clone());
    Ok(funds.into_value())
}
