//! Dhan account reads: the order book, positions, holdings, trade book and
//! fund limit, normalised exactly as the gateway's Python reads did.
//!
//! Each read takes one Dhan record (the fund limit takes the whole answer) and
//! answers the normalised record, or a [`ReadError`] with a stable code. The
//! answers are the gateway's field names with text values for prices and
//! quantities, copied from Dhan's own text, so nothing is rounded on the way.
//!
//! # Values
//!
//! Input and output are `serde_json` values standing for Python values, since
//! the gateway reads Python objects, not JSON text. An object with the key
//! `"$py"` is a tag:
//!
//! - `{"$py": "float", "value": "nan" | "inf" | "-inf"}`: a float that is not finite;
//! - `{"$py": "int", "value": "<digits>"}`: an int beyond 64 bits; without
//!   `value`, an int whose decimal text Python refuses to write;
//! - `{"$py": "str", ...}`: text holding an unpaired surrogate;
//! - `{"$py": "dict", "items": [[key, value], ...]}`: a dict with a key that is not text;
//! - `{"$py": "foreign", ...}`: any other object, which no read looks inside.
//!
//! A real key spelt `$py` followed by any number of `$` crosses with one more
//! `$`. Tags may carry an `id` that the Python side uses to give back the very
//! object; the reads copy a tag they pass through unchanged. One tag appears
//! only in answers: `{"$py": "str_of", "value": ...}`, Python's `str()` of a
//! list, dict or foreign object, which the Python side writes.
//! `flinttrade_native.tagged` writes and reads this form.
//!
//! # Numbers
//!
//! The reads accept what Python's `decimal.Decimal` accepts and add the way
//! its default context does (28 digits, half-even, an overflow refused), so
//! the arithmetic lives in `pydecimal`, not in `rust_decimal`: see there.
//!
//! Nothing here talks to Dhan or decides whether an order is sent.

mod pydecimal;
mod pyvalue;

use std::cmp::Ordering;

use serde_json::{Map, Value};

use self::pydecimal::{Parsed, PyDecimal};
use self::pyvalue::{
    Dict, Py, float_repr, float_value, is_blank, json_evidence, py_strip, str_of, view,
};
use super::{BrokerMapError, dhan};
use crate::codes::Exchange;

/// Why a Dhan record could not be read.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    /// The answer is malformed (`broker_read_response_invalid`).
    Invalid,
    /// A Dhan value the mapping does not know; carries the mapping's code.
    Refused(BrokerMapError),
    /// A sum passed the decimal context's exponent range (`decimal_overflow`).
    Overflow,
    /// An int too long for Python to write as decimal text
    /// (`int_text_limit`); carries the int tag's `id`.
    IntText(Value),
    /// Dhan answered `status: failure` (`dhan_api_rejection`). The code and
    /// message are Dhan's own when they are text, else `""`; `message` is
    /// the raw message (or remarks) for the Python side's error text.
    Rejection {
        /// `remarks.error_code`.
        broker_code: Value,
        /// `remarks.error_message`, or the remarks themselves.
        broker_message: Value,
        /// The value Python's error text is made from.
        message: Value,
    },
}

impl ReadError {
    /// The stable code for this error.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "broker_read_response_invalid",
            Self::Refused(error) => error.code(),
            Self::Overflow => "decimal_overflow",
            Self::IntText(_) => "int_text_limit",
            Self::Rejection { .. } => "dhan_api_rejection",
        }
    }
}

/// A normalised record, or why it could not be read.
pub type ReadResult = Result<Map<String, Value>, ReadError>;

/// Which Dhan answer a read normalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DhanRead {
    /// An order-book row.
    Order,
    /// A position row.
    Position,
    /// A holding row.
    Holding,
    /// A trade-book row.
    Trade,
    /// The fund-limit answer, envelope included.
    Funds,
}

impl DhanRead {
    /// Every read, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Order,
        Self::Position,
        Self::Holding,
        Self::Trade,
        Self::Funds,
    ];

    /// The stable code: `order`, `position`, `holding`, `trade` or `funds`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Position => "position",
            Self::Holding => "holding",
            Self::Trade => "trade",
            Self::Funds => "funds",
        }
    }

    /// Parses a code exactly as [`Self::code`] writes it.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|read| read.code() == code)
    }

    /// Every field this read can answer, in the order the Python read wrote
    /// them; an answer holds a subset, in this order.
    #[must_use]
    pub const fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Order => &[
                "orderid",
                "exchange_order_id",
                "correlation_id",
                "status",
                "symbol",
                "instrument_id",
                "exchange",
                "action",
                "pricetype",
                "product",
                "option_type",
                "expiry",
                "underlying",
                "leg_name",
                "remarks",
                "strike_price",
                "quantity",
                "filled_quantity",
                "price",
                "trigger_price",
                "average_price",
                "disclosed_quantity",
            ],
            Self::Position => &[
                "symbol",
                "exchange",
                "product",
                "quantity",
                "multiplier",
                "fx_rate",
                "close_price",
                "option_type",
                "expiry",
                "underlying",
                "strike_price",
                "instrument_id",
                "average_price",
                "ltp",
                "buy_quantity",
                "sell_quantity",
                "buy_avg",
                "sell_avg",
                "day_buy_quantity",
                "day_sell_quantity",
                "carry_forward_buy_quantity",
                "carry_forward_sell_quantity",
                "cross_currency",
                "pnl",
                "overnight_quantity",
                "accounting_complete",
                "settlement_price",
                "mark_source",
            ],
            Self::Holding => &[
                "symbol",
                "exchange",
                "quantity",
                "multiplier",
                "fx_rate",
                "close_price",
                "instrument_id",
                "product",
                "average_price",
                "ltp",
                "pnl",
                "settled_quantity",
                "t1_quantity",
                "cross_currency",
                "accounting_complete",
            ],
            Self::Trade => &[
                "orderid",
                "symbol",
                "instrument_id",
                "exchange",
                "action",
                "quantity",
                "price",
                "product",
                "timestamp",
                "multiplier",
                "fx_rate",
                "fill_id",
                "exchange_order_id",
                "broker_account_id",
                "broker_exchange_segment",
                "broker_product_type",
                "created_at",
                "updated_at",
                "exchange_time",
                "expiry",
                "option_type",
                "strike_price",
                "cross_currency",
                "broker_fields",
            ],
            Self::Funds => &[
                "available_balance",
                "used_margin",
                "total_balance",
                "opening_risk_capital",
                "ledger_balance",
                "futures_mtm_in_ledger",
                "extra",
            ],
        }
    }

    /// Runs this read on `value`.
    ///
    /// # Errors
    ///
    /// The read's own [`ReadError`].
    pub fn read(self, value: &Value) -> ReadResult {
        match self {
            Self::Order => from_dhan_order(value),
            Self::Position => from_dhan_position(value),
            Self::Holding => from_dhan_holding(value),
            Self::Trade => from_dhan_trade(value),
            Self::Funds => from_dhan_funds(value),
        }
    }
}

type Read<T> = Result<T, ReadError>;

/// A number field: Python's `str(value)` and its decimal.
struct Num {
    text: Value,
    value: PyDecimal,
}

fn record(value: &Value) -> Read<Dict<'_>> {
    match view(value) {
        Py::Dict(dict) if dict.text_keys() => Ok(dict),
        _ => Err(ReadError::Invalid),
    }
}

fn parsed(text: &str) -> Read<PyDecimal> {
    match PyDecimal::parse(text) {
        Parsed::Finite(value) => Ok(value),
        Parsed::NotFinite | Parsed::Invalid => Err(ReadError::Invalid),
    }
}

fn int_text_error(tag: &Value) -> ReadError {
    ReadError::IntText(tag.get("id").cloned().unwrap_or(Value::Null))
}

/// `str(value)` for an int, float or str, which every number field is.
fn number_text(value: &Value) -> Read<String> {
    match view(value) {
        Py::Int(Some(text), _) => Ok(text.text().into_owned()),
        Py::Int(None, tag) => Err(int_text_error(tag)),
        Py::Float(f) => Ok(float_repr(f)),
        Py::Str(s) => Ok(s.to_owned()),
        _ => Err(ReadError::Invalid),
    }
}

/// `_response_decimal`: an exact int, a finite float or non-blank number text.
fn decimal(value: &Value) -> Read<PyDecimal> {
    match view(value) {
        Py::Int(Some(text), _) => parsed(&text.text()),
        Py::Int(None, tag) => Err(int_text_error(tag)),
        Py::Float(f) if f.is_finite() => parsed(&float_repr(f)),
        Py::Str(s) if !is_blank(s) => parsed(s),
        _ => Err(ReadError::Invalid),
    }
}

fn is_none_or_blank(value: &Value) -> bool {
    match view(value) {
        Py::None => true,
        Py::Str(s) => is_blank(s),
        _ => false,
    }
}

/// `_response_number`: the first present alias that is not `None` or blank,
/// checked as a decimal and copied as Python's `str()` of it.
fn number(d: Dict<'_>, keys: &[&str], required: bool) -> Read<Option<Num>> {
    for key in keys {
        let Some(value) = d.get(key) else { continue };
        if is_none_or_blank(value) {
            if required {
                return Err(ReadError::Invalid);
            }
            continue;
        }
        let parsed = decimal(value)?;
        return Ok(Some(Num {
            text: Value::String(number_text(value)?),
            value: parsed,
        }));
    }
    if required {
        return Err(ReadError::Invalid);
    }
    Ok(None)
}

/// `_response_text` (never `integer`): the first present alias that is not
/// `None` or blank, which must be text.
fn text(d: Dict<'_>, keys: &[&str], required: bool) -> Read<Option<Value>> {
    for key in keys {
        let Some(value) = d.get(key) else { continue };
        if is_none_or_blank(value) {
            if required {
                return Err(ReadError::Invalid);
            }
            continue;
        }
        return match view(value) {
            Py::Str(_) | Py::BadStr => Ok(Some(value.clone())),
            _ => Err(ReadError::Invalid),
        };
    }
    if required {
        return Err(ReadError::Invalid);
    }
    Ok(None)
}

fn text_or_empty(d: Dict<'_>, keys: &[&str]) -> Read<Value> {
    Ok(text(d, keys, false)?.unwrap_or_else(|| Value::from("")))
}

/// The characters of a text value; text Rust cannot read is refused here,
/// where Python would look inside it.
fn chars(value: &Value) -> Read<&str> {
    match view(value) {
        Py::Str(s) => Ok(s),
        _ => Err(ReadError::Invalid),
    }
}

/// `observation_data`'s same-meaning aliases: every present alias is a
/// decimal and all agree; answers `str()` of the first.
fn observed(d: Dict<'_>, keys: &[&str], required: bool) -> Read<Option<Num>> {
    let present: Vec<&Value> = keys.iter().filter_map(|key| d.get(key)).collect();
    let values = present
        .iter()
        .map(|value| decimal(value))
        .collect::<Read<Vec<_>>>()?;
    let (Some(first), Some(first_value)) = (present.first(), values.first()) else {
        return if required {
            Err(ReadError::Invalid)
        } else {
            Ok(None)
        };
    };
    if values
        .iter()
        .any(|value| value.compare(first_value) != Ordering::Equal)
    {
        return Err(ReadError::Invalid);
    }
    Ok(Some(Num {
        text: Value::String(number_text(first)?),
        value: first_value.clone(),
    }))
}

/// `d.get(key)`, `None` when absent.
fn get_or_none(d: Dict<'_>, key: &str) -> Value {
    d.get(key).cloned().unwrap_or(Value::Null)
}

/// `d.get("rbiReferenceRate", d.get("referenceRate"))`.
fn fx_rate(d: Dict<'_>) -> Value {
    d.get("rbiReferenceRate")
        .or_else(|| d.get("referenceRate"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn cross_currency(d: Dict<'_>, out: &mut Map<String, Value>) -> Read<()> {
    match d.get("crossCurrency").map(view) {
        None | Some(Py::None) => Ok(()),
        Some(Py::Bool(flag)) => {
            out.insert("cross_currency".to_owned(), Value::Bool(flag));
            Ok(())
        }
        Some(_) => Err(ReadError::Invalid),
    }
}

/// The dhan mapping's `_read`: the value upper-cased, blank stays blank.
fn read_code<T>(
    value: &Value,
    map: impl Fn(&str) -> Result<T, BrokerMapError>,
    code: impl Fn(T) -> &'static str,
) -> Read<Value> {
    let upper = chars(value)?.to_uppercase();
    if is_blank(&upper) {
        return Ok(Value::from(""));
    }
    map(&upper)
        .map(|found| Value::from(code(found)))
        .map_err(ReadError::Refused)
}

fn exchange_from_segment(value: &Value) -> Read<Value> {
    read_code(value, dhan::from_dhan_exchange, Exchange::code)
}

fn side_from_dhan(value: &Value) -> Read<Value> {
    read_code(value, dhan::from_dhan_side, crate::codes::Side::code)
}

fn order_type_from_dhan(value: &Value) -> Read<Value> {
    read_code(
        value,
        dhan::from_dhan_order_type,
        crate::codes::OrderType::code,
    )
}

fn product_from_dhan(value: &Value) -> Read<Value> {
    read_code(value, dhan::from_dhan_product, crate::codes::Product::code)
}

/// A Dhan segment, or a FlintTrade exchange Dhan has a segment for.
fn exchange_from_segment_or_code(value: &Value) -> Read<Value> {
    let upper = py_strip(chars(value)?).to_uppercase();
    if let Ok(exchange) = Exchange::from_code(&upper)
        && dhan::to_dhan_exchange(exchange).is_ok()
    {
        return Ok(Value::from(upper));
    }
    exchange_from_segment(&Value::from(upper))
}

/// The option identity every order and position read derives.
struct Contract {
    option_type: String,
    expiry: Value,
    strike: Option<f64>,
    underlying: String,
}

/// `_option_contract_identity`: the option kind from `drvOptionType`, else a
/// CE/PE symbol suffix; the strike from `drvStrikePrice`, else the symbol.
fn contract(d: Dict<'_>) -> Read<Contract> {
    let raw_kind = text_or_empty(d, &["drvOptionType"])?;
    let symbol_value = text_or_empty(d, &["tradingSymbol"])?;
    let symbol = chars(&symbol_value)?;
    let parts: Vec<&str> = symbol.split('-').collect();
    let suffix = parts
        .last()
        .map(|part| part.to_uppercase())
        .unwrap_or_default();
    let raw_kind = py_strip(chars(&raw_kind)?).to_uppercase();
    let option_type = if !raw_kind.is_empty() {
        dhan::from_dhan_option_kind(&raw_kind)
            .map_err(ReadError::Refused)?
            .map_or("", crate::codes::OptionKind::code)
            .to_owned()
    } else if suffix == "CE" || suffix == "PE" {
        suffix.clone()
    } else {
        String::new()
    };
    let underlying = if parts.len() >= 4 && (suffix == "CE" || suffix == "PE") {
        parts[..parts.len() - 3].join("-")
    } else {
        String::new()
    };
    let raw_strike = d.get("drvStrikePrice");
    let strike_missing = raw_strike.is_none_or(is_none_or_blank);
    let strike = if strike_missing && !option_type.is_empty() && parts.len() >= 3 {
        let from_symbol = parts[parts.len() - 2];
        if is_blank(from_symbol) {
            None
        } else {
            Some(parsed(from_symbol)?.to_f64())
        }
    } else {
        match raw_strike {
            Some(value) if !is_none_or_blank(value) => Some(decimal(value)?.to_f64()),
            _ => None,
        }
    };
    Ok(Contract {
        option_type,
        expiry: text_or_empty(d, &["drvExpiryDate"])?,
        strike,
        underlying,
    })
}

fn put(out: &mut Map<String, Value>, name: &str, value: Option<Value>) {
    if let Some(value) = value {
        out.insert(name.to_owned(), value);
    }
}

fn put_number(out: &mut Map<String, Value>, name: &str, value: Option<Num>) {
    put(out, name, value.map(|num| num.text));
}

fn put_contract(out: &mut Map<String, Value>, contract: Contract) {
    out.insert(
        "option_type".to_owned(),
        Value::String(contract.option_type),
    );
    out.insert("expiry".to_owned(), contract.expiry);
    out.insert("underlying".to_owned(), Value::String(contract.underlying));
    if let Some(strike) = contract.strike {
        out.insert("strike_price".to_owned(), float_value(strike));
    }
}

/// Normalises a Dhan order-book row.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, [`ReadError::Refused`] for a
/// segment, side, order type, product or option kind Dhan does not document.
pub fn from_dhan_order(value: &Value) -> ReadResult {
    let d = record(value)?;
    let seg = text_or_empty(d, &["exchangeSegment"])?;
    let contract = contract(d)?;
    let mut out = Map::new();
    out.insert("orderid".to_owned(), text_or_empty(d, &["orderId"])?);
    out.insert(
        "exchange_order_id".to_owned(),
        text_or_empty(d, &["exchangeOrderId"])?,
    );
    out.insert(
        "correlation_id".to_owned(),
        text_or_empty(d, &["correlationId"])?,
    );
    out.insert("status".to_owned(), text_or_empty(d, &["orderStatus"])?);
    out.insert("symbol".to_owned(), text_or_empty(d, &["tradingSymbol"])?);
    out.insert(
        "instrument_id".to_owned(),
        text_or_empty(d, &["securityId"])?,
    );
    out.insert("exchange".to_owned(), exchange_from_segment(&seg)?);
    let side = text_or_empty(d, &["transactionType"])?;
    out.insert("action".to_owned(), side_from_dhan(&side)?);
    let order_type = text_or_empty(d, &["orderType"])?;
    out.insert("pricetype".to_owned(), order_type_from_dhan(&order_type)?);
    let product = text_or_empty(d, &["productType"])?;
    out.insert("product".to_owned(), product_from_dhan(&product)?);
    let strike = contract.strike;
    put_contract(
        &mut out,
        Contract {
            strike: None,
            ..contract
        },
    );
    out.insert("leg_name".to_owned(), text_or_empty(d, &["legName"])?);
    out.insert(
        "remarks".to_owned(),
        text_or_empty(d, &["omsErrorDescription", "remarks", "Remarks"])?,
    );
    if let Some(strike) = strike {
        out.insert("strike_price".to_owned(), float_value(strike));
    }
    for (field, keys) in [
        ("quantity", &["quantity"][..]),
        ("filled_quantity", &["filledQty", "tradedQty"][..]),
        ("price", &["price"][..]),
        ("trigger_price", &["triggerPrice"][..]),
        ("average_price", &["averageTradedPrice"][..]),
        (
            "disclosed_quantity",
            &["disclosedQuantity", "disclosed_quantity"][..],
        ),
    ] {
        put_number(&mut out, field, number(d, keys, false)?);
    }
    Ok(out)
}

/// Normalises a Dhan position row, with its P&L, overnight quantity,
/// accounting check and futures mark base.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or quantities that do not add
/// up, [`ReadError::Refused`] for a value Dhan does not document and
/// [`ReadError::Overflow`] for a sum past the decimal range.
pub fn from_dhan_position(value: &Value) -> ReadResult {
    let d = record(value)?;
    let seg = required_text(d, "exchangeSegment")?;
    let symbol = required_text(d, "tradingSymbol")?;
    let product = required_text(d, "productType")?;
    let net = number(d, &["netQty"], true)?.ok_or(ReadError::Invalid)?;
    let contract = contract(d)?;
    let mut out = Map::new();
    out.insert("symbol".to_owned(), symbol);
    out.insert("exchange".to_owned(), exchange_from_segment(&seg)?);
    out.insert("product".to_owned(), product_from_dhan(&product)?);
    out.insert("quantity".to_owned(), net.text.clone());
    out.insert("multiplier".to_owned(), get_or_none(d, "multiplier"));
    out.insert("fx_rate".to_owned(), fx_rate(d));
    out.insert("close_price".to_owned(), get_or_none(d, "closePrice"));
    put_contract(&mut out, contract);
    put(&mut out, "instrument_id", text(d, &["securityId"], false)?);
    for (field, keys) in [
        ("average_price", &["costPrice", "buyAvg"][..]),
        ("ltp", &["lastTradedPrice", "ltp"][..]),
        ("buy_quantity", &["buyQty"][..]),
        ("sell_quantity", &["sellQty"][..]),
        ("buy_avg", &["buyAvg"][..]),
        ("sell_avg", &["sellAvg"][..]),
        ("day_buy_quantity", &["dayBuyQty"][..]),
        ("day_sell_quantity", &["daySellQty"][..]),
        ("carry_forward_buy_quantity", &["carryForwardBuyQty"][..]),
        ("carry_forward_sell_quantity", &["carryForwardSellQty"][..]),
    ] {
        put_number(&mut out, field, number(d, keys, false)?);
    }
    cross_currency(d, &mut out)?;
    let realised = number(d, &["realizedProfit"], false)?;
    let unrealised = number(d, &["unrealizedProfit"], false)?;
    if let (Some(realised), Some(unrealised)) = (realised, unrealised) {
        let pnl = realised
            .value
            .add(&unrealised.value)
            .map_err(|_| ReadError::Overflow)?;
        let text = pnl.to_text();
        let text = if pnl.is_integral() && !text.contains('.') {
            format!("{text}.0")
        } else {
            text
        };
        out.insert("pnl".to_owned(), Value::String(text));
    }
    let carry_buy = number(d, &["carryForwardBuyQty"], false)?;
    let carry_sell = number(d, &["carryForwardSellQty"], false)?;
    let day_buy = number(d, &["dayBuyQty"], false)?;
    let day_sell = number(d, &["daySellQty"], false)?;
    if let (Some(buy), Some(sell)) = (&carry_buy, &carry_sell) {
        let overnight = buy
            .value
            .sub(&sell.value)
            .map_err(|_| ReadError::Overflow)?;
        out.insert(
            "overnight_quantity".to_owned(),
            Value::String(overnight.to_text()),
        );
    }
    if let (Some(cb), Some(cs), Some(db), Some(ds)) = (&carry_buy, &carry_sell, &day_buy, &day_sell)
    {
        let sum = cb
            .value
            .sub(&cs.value)
            .and_then(|v| v.add(&db.value))
            .and_then(|v| v.sub(&ds.value))
            .map_err(|_| ReadError::Overflow)?;
        if net.value.compare(&sum) != Ordering::Equal {
            return Err(ReadError::Invalid);
        }
        out.insert("accounting_complete".to_owned(), Value::Bool(true));
    }
    futures_settlement(d, &mut out, &net.value)?;
    Ok(out)
}

fn required_text(d: Dict<'_>, key: &str) -> Read<Value> {
    text(d, &[key], true)?.ok_or(ReadError::Invalid)
}

/// The futures mark base for net worth. Dhan's positions have no settlement
/// price: `buyAvg`/`sellAvg` are the mark-to-market average (`mark_source`
/// `avg`); without it `costPrice`, the actual cost, stands in (`fallback`).
/// Options and other exchanges get none.
fn futures_settlement(d: Dict<'_>, out: &mut Map<String, Value>, net: &PyDecimal) -> Read<()> {
    let option = out
        .get("option_type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_uppercase();
    if ["CE", "PE", "CALL", "PUT"].contains(&option.as_str()) {
        return Ok(());
    }
    let exchange = out.get("exchange").and_then(Value::as_str);
    if !matches!(exchange, Some("NFO" | "BFO" | "CDS" | "MCX")) {
        return Ok(());
    }
    let field = if net.is_positive() {
        "buyAvg"
    } else if net.is_negative() {
        "sellAvg"
    } else {
        return Ok(());
    };
    if let Some(mtm) = number(d, &[field], false)? {
        out.insert("settlement_price".to_owned(), mtm.text);
        out.insert("mark_source".to_owned(), Value::from("avg"));
    } else if let Some(cost) = number(d, &["costPrice"], false)? {
        out.insert("settlement_price".to_owned(), cost.text);
        out.insert("mark_source".to_owned(), Value::from("fallback"));
    }
    Ok(())
}

/// Normalises a Dhan holding row, with its settled/T1 accounting check.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or quantities that do not add
/// up, [`ReadError::Refused`] for an exchange or product Dhan does not
/// document and [`ReadError::Overflow`] for a sum past the decimal range.
pub fn from_dhan_holding(value: &Value) -> ReadResult {
    let d = record(value)?;
    let raw_exchange =
        text(d, &["exchange", "exchangeSegment"], true)?.ok_or(ReadError::Invalid)?;
    let total = number(d, &["totalQty"], true)?.ok_or(ReadError::Invalid)?;
    let mut out = Map::new();
    out.insert("symbol".to_owned(), required_text(d, "tradingSymbol")?);
    out.insert(
        "exchange".to_owned(),
        exchange_from_segment_or_code(&raw_exchange)?,
    );
    out.insert("quantity".to_owned(), total.text.clone());
    out.insert("multiplier".to_owned(), get_or_none(d, "multiplier"));
    out.insert("fx_rate".to_owned(), fx_rate(d));
    out.insert("close_price".to_owned(), get_or_none(d, "closePrice"));
    put(&mut out, "instrument_id", text(d, &["securityId"], false)?);
    if let Some(product) = text(d, &["productType"], false)? {
        out.insert("product".to_owned(), product_from_dhan(&product)?);
    }
    for (field, keys) in [
        ("average_price", &["avgCostPrice"][..]),
        ("ltp", &["lastTradedPrice"][..]),
        ("pnl", &["unrealizedProfit", "pnl"][..]),
        ("settled_quantity", &["dpQty"][..]),
        ("t1_quantity", &["t1Qty"][..]),
    ] {
        put_number(&mut out, field, number(d, keys, false)?);
    }
    cross_currency(d, &mut out)?;
    let settled = number(d, &["dpQty"], false)?;
    let t1 = number(d, &["t1Qty"], false)?;
    if let (Some(settled), Some(t1)) = (settled, t1) {
        let sum = settled
            .value
            .add(&t1.value)
            .map_err(|_| ReadError::Overflow)?;
        if total.value.compare(&sum) != Ordering::Equal {
            return Err(ReadError::Invalid);
        }
        out.insert("accounting_complete".to_owned(), Value::Bool(true));
    }
    Ok(out)
}

/// Text fields of a trade row: (answer field, Dhan field).
const TRADE_TEXTS: &[(&str, &str)] = &[
    ("fill_id", "exchangeTradeId"),
    ("exchange_order_id", "exchangeOrderId"),
    ("broker_account_id", "dhanClientId"),
    ("broker_exchange_segment", "exchangeSegment"),
    ("broker_product_type", "productType"),
    ("created_at", "createTime"),
    ("updated_at", "updateTime"),
    ("exchange_time", "exchangeTime"),
    ("expiry", "drvExpiryDate"),
];

/// Number fields of a trade row that are checked and kept as evidence only.
const TRADE_NUMBERS: &[&str] = &[
    "sebiTax",
    "stt",
    "brokerageCharges",
    "serviceTax",
    "exchangeTransactionCharges",
    "stampDuty",
    "multiplier",
    "rbiReferenceRate",
    "referenceRate",
];

/// The fields a trade row keeps as `broker_fields` evidence, in the order
/// the Python read kept them.
pub const TRADE_EVIDENCE_FIELDS: &[&str] = &[
    "exchangeTradeId",
    "exchangeOrderId",
    "dhanClientId",
    "exchangeSegment",
    "productType",
    "createTime",
    "updateTime",
    "exchangeTime",
    "drvExpiryDate",
    "sebiTax",
    "stt",
    "brokerageCharges",
    "serviceTax",
    "exchangeTransactionCharges",
    "stampDuty",
    "multiplier",
    "rbiReferenceRate",
    "referenceRate",
    "orderId",
    "securityId",
    "tradingSymbol",
    "transactionType",
    "orderType",
    "tradedQuantity",
    "quantity",
    "tradedPrice",
    "price",
    "drvOptionType",
    "drvStrikePrice",
    "crossCurrency",
    "customSymbol",
    "isin",
    "instrument",
];

/// Normalises a Dhan trade-book row (a fill), keeping Dhan's own fields as
/// `broker_fields` evidence.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, a quantity that is negative,
/// fractional or disagrees with its alias, or a negative price;
/// [`ReadError::Refused`] for a segment, side or product Dhan does not document.
pub fn from_dhan_trade(value: &Value) -> ReadResult {
    let d = record(value)?;
    let seg = text_or_empty(d, &["exchangeSegment"])?;
    let product = text_or_empty(d, &["productType"])?;
    let mut out = Map::new();
    out.insert("orderid".to_owned(), text_or_empty(d, &["orderId"])?);
    out.insert("symbol".to_owned(), text_or_empty(d, &["tradingSymbol"])?);
    out.insert(
        "instrument_id".to_owned(),
        text_or_empty(d, &["securityId"])?,
    );
    out.insert("exchange".to_owned(), exchange_from_segment(&seg)?);
    let side = text_or_empty(d, &["transactionType"])?;
    out.insert("action".to_owned(), side_from_dhan(&side)?);
    let quantity = observed(d, &["tradedQuantity", "quantity"], true)?.ok_or(ReadError::Invalid)?;
    let price = observed(d, &["tradedPrice", "price"], true)?.ok_or(ReadError::Invalid)?;
    out.insert("product".to_owned(), product_from_dhan(&product)?);
    out.insert(
        "timestamp".to_owned(),
        text_or_empty(d, &["exchangeTime", "createTime"])?,
    );
    out.insert("multiplier".to_owned(), get_or_none(d, "multiplier"));
    out.insert("fx_rate".to_owned(), fx_rate(d));
    if quantity.value.is_negative() || !quantity.value.is_integral() || price.value.is_negative() {
        return Err(ReadError::Invalid);
    }
    out.insert("quantity".to_owned(), quantity.text);
    out.insert("price".to_owned(), price.text);
    for &(field, native) in TRADE_TEXTS {
        let required = native == "dhanClientId" && d.contains(native);
        put(&mut out, field, text(d, &[native], required)?);
    }
    if let Some(right) = text(d, &["drvOptionType"], false)? {
        let option = match chars(&right)? {
            "CALL" | "CE" => "CE",
            "PUT" | "PE" => "PE",
            "NA" => "",
            _ => return Err(ReadError::Invalid),
        };
        out.insert("option_type".to_owned(), Value::from(option));
    }
    put_number(
        &mut out,
        "strike_price",
        observed(d, &["drvStrikePrice"], false)?,
    );
    for native in TRADE_NUMBERS {
        if let Some(value) = d.get(native) {
            decimal(value)?;
        }
    }
    cross_currency(d, &mut out)?;
    for native in ["customSymbol", "isin", "instrument", "orderType"] {
        text(d, &[native], false)?;
    }
    let mut evidence = Map::new();
    for &key in TRADE_EVIDENCE_FIELDS {
        if let Some(value) = d.get(key) {
            if !json_evidence(value, 1) {
                return Err(ReadError::Invalid);
            }
            evidence.insert(key.to_owned(), value.clone());
        }
    }
    out.insert("broker_fields".to_owned(), Value::Object(evidence));
    Ok(out)
}

/// `str(value)` for a fund-limit field. A list, dict or foreign object is
/// left to Python as a `str_of` tag.
fn py_str(value: &Value) -> Read<Value> {
    Ok(match view(value) {
        Py::None => Value::from("None"),
        Py::Bool(true) => Value::from("True"),
        Py::Bool(false) => Value::from("False"),
        Py::Int(Some(text), _) => Value::String(text.text().into_owned()),
        Py::Int(None, tag) => return Err(int_text_error(tag)),
        Py::Float(f) => Value::String(float_repr(f)),
        Py::Str(_) | Py::BadStr => value.clone(),
        Py::List | Py::Dict(_) | Py::Foreign => str_of(value),
    })
}

/// A fund-limit amount as a finite decimal, or 0 when unusable (a bool, a
/// value that is not an int, float or text, or text that is not a number).
fn money(value: &Value) -> PyDecimal {
    let text = match view(value) {
        Py::Int(Some(text), _) => text.text().into_owned(),
        Py::Float(f) => float_repr(f),
        Py::Str(s) => s.to_owned(),
        _ => String::new(),
    };
    match PyDecimal::parse(&text) {
        Parsed::Finite(value) => value,
        Parsed::NotFinite | Parsed::Invalid => PyDecimal::zero(false, 0),
    }
}

/// Text values of a rejection: Dhan's own when it is text, else `""`.
fn text_or_blank(value: Option<&Value>) -> Value {
    match value.map(view) {
        Some(Py::Str(_) | Py::BadStr) => value.cloned().unwrap_or_default(),
        _ => Value::from(""),
    }
}

/// Normalises Dhan's fund-limit answer.
///
/// `ledger_balance` is the running cash ledger, `availabelBalance` (Dhan's
/// spelling) plus `utilizedAmount`: blocked margin stays in it and it
/// follows the day's cash debits and credits. `sodLimit`, the start-of-day
/// balance, already holds earlier days' futures MTM, so
/// `futures_mtm_in_ledger` is true. An answer that is not a dict reads as
/// zero balances.
///
/// # Errors
///
/// [`ReadError::Rejection`] for `status: failure`, [`ReadError::Overflow`] for
/// a ledger past the decimal range and [`ReadError::IntText`] for an amount
/// Python cannot write as text.
pub fn from_dhan_funds(value: &Value) -> ReadResult {
    let mut data = value;
    if let Py::Dict(envelope) = view(value) {
        if let Some(Py::Str("failure")) = envelope.get("status").map(view) {
            let remarks = envelope.get("remarks");
            let (message, code) = match remarks.map(view) {
                Some(Py::Dict(r)) => (r.get("error_message"), r.get("error_code")),
                _ => (remarks, None),
            };
            return Err(ReadError::Rejection {
                broker_code: text_or_blank(code),
                broker_message: text_or_blank(message),
                message: message.cloned().unwrap_or(Value::Null),
            });
        }
        if let Some(inner) = envelope.get("data") {
            data = inner;
        }
    }
    let Py::Dict(d) = view(data) else {
        let mut out = Map::new();
        for field in [
            "available_balance",
            "used_margin",
            "total_balance",
            "opening_risk_capital",
        ] {
            out.insert(field.to_owned(), Value::from("0"));
        }
        return Ok(out);
    };
    let default = Value::from(0);
    let available = d
        .get("availabelBalance")
        .or_else(|| d.get("availableBalance"))
        .unwrap_or(&default);
    let used = d.get("utilizedAmount").unwrap_or(&default);
    let total = d.get("sodLimit").unwrap_or(available);
    let opening = d.get("sodLimit").unwrap_or(&default);
    let ledger = money(available)
        .add(&money(used))
        .map_err(|_| ReadError::Overflow)?;
    let mut out = Map::new();
    out.insert("available_balance".to_owned(), py_str(available)?);
    out.insert("used_margin".to_owned(), py_str(used)?);
    out.insert("total_balance".to_owned(), py_str(total)?);
    out.insert("opening_risk_capital".to_owned(), py_str(opening)?);
    out.insert("ledger_balance".to_owned(), Value::String(ledger.to_text()));
    out.insert("futures_mtm_in_ledger".to_owned(), Value::Bool(true));
    out.insert("extra".to_owned(), data.clone());
    Ok(out)
}
