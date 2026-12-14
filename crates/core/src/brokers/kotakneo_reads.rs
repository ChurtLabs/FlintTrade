//! Kotak Neo account reads: the order report and order history, the trade
//! report, positions, holdings and the margin check, normalised exactly as the
//! gateway's Python reads did.
//!
//! Each read takes one Neo record (order history and the margin check take the
//! whole answer) as tagged JSON (see [`super::reads`]) and answers the Python
//! value the gateway's read answered, as tagged JSON too: every dict is a
//! `{"$py": "dict", "items": [...]}` tag in the order Python wrote its keys,
//! since that order varies (an order's `variety` lands before or after `amo`).
//! A record Neo should not have sent is [`ReadError::Invalid`]
//! (`broker_read_response_invalid`); the Python reads raised nothing else.
//!
//! Prices and quantities keep Neo's own text. A position's net line, average
//! prices and realised P&L are worked out from its carry-forward and day legs
//! in Python's default decimal context, and its fixed-point text rounds
//! half-even, as Python's `format` does. Segment, side, product and order type
//! map through [`super::kotakneo`]; a value it refuses makes the record invalid.
//!
//! Nothing here talks to Kotak Neo or decides whether an order is sent.

use std::cmp::Ordering;

use serde_json::Value;

use super::reads::PyDict;
pub use super::reads::ReadError;
use super::reads::pydecimal::{Overflow, Parsed, PyDecimal};
use super::reads::pyvalue::{
    Dict, Py, float_repr, is_blank, is_printable, is_py_digit, is_py_space, py_strip, view,
};
use super::{AttemptState, kotakneo};

/// A normalised answer as tagged JSON, or why the record could not be read.
pub type ReadResult = Result<Value, ReadError>;

/// Which Kotak Neo answer a read normalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KotakNeoRead {
    /// An order-report or order-history row (`from_kotak_order`).
    Order,
    /// The order-history answer, envelope included, read into its rows
    /// (`order_history_rows`).
    OrderHistory,
    /// A trade-report row with its keywords (`from_kotak_trade`): the list
    /// `[row, order_evidence, expected_account_id]`.
    Trade,
    /// A position row (`from_kotak_position`).
    Position,
    /// A holding row (`from_kotak_holding`).
    Holding,
    /// The margin-check answer, envelope included (`from_kotak_margin`).
    Margin,
}

impl KotakNeoRead {
    /// Every read, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Order,
        Self::OrderHistory,
        Self::Trade,
        Self::Position,
        Self::Holding,
        Self::Margin,
    ];

    /// The stable code: `order`, `order_history`, `trade`, `position`,
    /// `holding` or `margin`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::OrderHistory => "order_history",
            Self::Trade => "trade",
            Self::Position => "position",
            Self::Holding => "holding",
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
    /// [`ReadError::Invalid`] for a record the Python read refused.
    pub fn read(self, value: &Value) -> ReadResult {
        match self {
            Self::Order => from_kotakneo_order(value),
            Self::OrderHistory => kotakneo_order_history_rows(value),
            Self::Trade => match value.as_array().map(Vec::as_slice) {
                Some([row, evidence, account]) => from_kotakneo_trade(row, evidence, account),
                _ => Err(ReadError::Invalid),
            },
            Self::Position => from_kotakneo_position(value),
            Self::Holding => from_kotakneo_holding(value),
            Self::Margin => from_kotakneo_margin(value),
        }
    }
}

type Read<T> = Result<T, ReadError>;

const fn invalid<T>() -> Read<T> {
    Err(ReadError::Invalid)
}

/// A number field: its decimal and the text Python copied for it.
struct Num {
    value: PyDecimal,
    text: String,
}

/// `_response_record`: a dict whose keys are all `str`.
fn record(value: &Value) -> Read<Dict<'_>> {
    match view(value) {
        Py::Dict(dict) if dict.text_keys() => Ok(dict),
        _ => invalid(),
    }
}

/// `_response_text`: the first present alias. `None` is skipped unless
/// `required`; `""` is skipped with `empty_absent` and refused when
/// `required`. Text that is not UTF-8 is refused.
fn text(d: Dict<'_>, names: &[&str], required: bool, empty_absent: bool) -> Read<Option<String>> {
    for name in names {
        let Some(value) = d.get(name) else { continue };
        match view(value) {
            Py::None if !required => {}
            Py::Str(s) if s.is_empty() && empty_absent && !required => {}
            Py::Str(s) if s.is_empty() && required => return invalid(),
            Py::Str(s) => return Ok(Some(s.to_owned())),
            _ => return invalid(),
        }
    }
    if required {
        return invalid();
    }
    Ok(None)
}

fn required_text(d: Dict<'_>, names: &[&str]) -> Read<String> {
    text(d, names, true, false)?.ok_or(ReadError::Invalid)
}

/// `_bounded_decimal_shape`: at most 64 digits, 64 integer digits and 16
/// decimal places.
fn bounded(number: &PyDecimal) -> bool {
    let digits = i64::try_from(number.digit_count()).unwrap_or(i64::MAX);
    let exponent = number.exponent();
    digits <= 64 && (digits + exponent).max(0) <= 64 && (-exponent).max(0) <= 16
}

/// `_response_decimal` and `_response_number_text` together: the first
/// present alias as a finite, bounded decimal, with `str()` of it.
fn number(d: Dict<'_>, names: &[&str], required: bool, empty_absent: bool) -> Read<Option<Num>> {
    for name in names {
        let Some(value) = d.get(name) else { continue };
        let text = match view(value) {
            Py::None if !required => continue,
            Py::Int(Some(int), _) => int.text().into_owned(),
            Py::Float(f) => float_repr(f),
            Py::Str(s) if is_blank(s) => {
                if empty_absent && !required {
                    continue;
                }
                return invalid();
            }
            Py::Str(s) => s.to_owned(),
            _ => return invalid(),
        };
        return match PyDecimal::parse(&text) {
            Parsed::Finite(number) if bounded(&number) => Ok(Some(Num {
                value: number,
                text,
            })),
            _ => invalid(),
        };
    }
    if required {
        return invalid();
    }
    Ok(None)
}

fn required_number(d: Dict<'_>, names: &[&str]) -> Read<Num> {
    number(d, names, true, false)?.ok_or(ReadError::Invalid)
}

/// `_response_identifier`: required text with no surrounding or inner
/// whitespace, all printable.
fn identifier_text(value: String) -> Read<String> {
    if value != py_strip(&value) || !is_printable(&value) || value.chars().any(is_py_space) {
        return invalid();
    }
    Ok(value)
}

fn identifier(d: Dict<'_>, name: &str) -> Read<String> {
    identifier_text(required_text(d, &[name])?)
}

/// `_response_exchange`: the FlintTrade exchange for a required segment.
fn exchange(d: Dict<'_>, names: &[&str]) -> Read<&'static str> {
    let segment = required_text(d, names)?;
    kotakneo::from_kotakneo_exchange(&segment)
        .map(crate::codes::Exchange::code)
        .map_err(|_| ReadError::Invalid)
}

fn product_code(value: &str) -> Read<&'static str> {
    kotakneo::from_kotakneo_product(value)
        .map(crate::codes::Product::code)
        .map_err(|_| ReadError::Invalid)
}

/// `kotak_attempt_state`: the exact token after `strip().upper()`.
fn attempt_state(status: &str) -> &'static str {
    let key = py_strip(status).to_uppercase();
    kotakneo::ATTEMPT_STATES
        .iter()
        .find(|(name, _)| *name == key)
        .map_or("UNKNOWN", |&(_, state)| AttemptState::code(state))
}

/// `canonical_instrument_token`: a positive int or ASCII digit text, at most
/// 64 digits and not all zeros.
fn instrument_token(value: Option<&Value>) -> Read<String> {
    let token = match value.map(view) {
        Some(Py::Int(Some(int), _)) => {
            let text = int.text().into_owned();
            if text.starts_with('-') || text == "0" {
                return invalid();
            }
            text
        }
        Some(Py::Str(s)) => s.to_owned(),
        _ => return invalid(),
    };
    kotakneo::to_kotakneo_token(&token)
        .map(str::to_owned)
        .map_err(|_| ReadError::Invalid)
}

/// The deepest level `_broker_fields` copies a value at.
const EVIDENCE_DEPTH: usize = 12;

/// Whether `_broker_fields` copies `value` at `depth`: `None`, `bool`, `int`,
/// UTF-8 `str`, finite `float`, and lists and `str`-keyed dicts of those, no
/// item (or key) deeper than [`EVIDENCE_DEPTH`].
fn detachable(value: &Value, depth: usize) -> bool {
    if depth > EVIDENCE_DEPTH {
        return false;
    }
    match view(value) {
        Py::None | Py::Bool(_) | Py::Int(..) | Py::Str(_) => true,
        Py::Float(f) => f.is_finite(),
        Py::List => value
            .as_array()
            .is_some_and(|items| items.iter().all(|item| detachable(item, depth + 1))),
        Py::Dict(Dict::Plain(map)) => map.values().all(|item| detachable(item, depth + 1)),
        Py::Dict(Dict::Items(items)) => items.iter().all(|pair| {
            matches!(pair.as_array().map(Vec::as_slice), Some([key, item])
                if matches!(view(key), Py::Str(_)) && detachable(item, depth + 1))
        }),
        Py::BadStr | Py::Foreign => false,
    }
}

/// `_broker_fields`: an exact copy of the listed fields that are present, in
/// that order.
fn broker_fields(d: Dict<'_>, names: &[&str]) -> Read<Value> {
    let mut fields = PyDict::new();
    for &name in names {
        if let Some(value) = d.get(name) {
            if !detachable(value, 0) {
                return invalid();
            }
            fields.set(name, value.clone());
        }
    }
    Ok(fields.into_value())
}

fn put_text(out: &mut PyDict, name: &str, value: Option<String>) {
    if let Some(value) = value {
        out.set(name, Value::String(value));
    }
}

fn put_number(out: &mut PyDict, name: &str, value: Option<Num>) {
    if let Some(value) = value {
        out.set(name, Value::String(value.text));
    }
}

fn whole_and_not_negative(number: &PyDecimal) -> bool {
    !number.is_negative() && number.is_integral()
}

/// The fields an order keeps as `broker_fields` evidence, in the order the
/// Python read kept them.
pub const ORDER_EVIDENCE_FIELDS: &[&str] = &[
    "nOrdNo",
    "exOrdId",
    "exchOrdId",
    "actId",
    "accountId",
    "usrId",
    "brkClnt",
    "GuiOrdId",
    "exSeg",
    "ordDtTm",
    "ordEntTm",
    "exCfmTm",
    "exchTmstp",
    "flDtTm",
    "flDt",
    "flTm",
    "exTm",
    "hsUpTm",
    "updRecvTm",
    "boeSec",
    "uSec",
    "ordGenTp",
    "qty",
    "fldQty",
    "prod",
    "prcTp",
    "tok",
];

/// Normalises a Neo order-report or order-history row. History rows carry
/// `exchTmstp` and `dclQty` where the report has `ordDtTm` and `dscQty`, so
/// each field falls back across both; true aliases must agree.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, aliases that disagree, a
/// quantity that is negative, fractional or filled past the order, or a
/// segment, side, order type or product Neo does not document.
pub fn from_kotakneo_order(value: &Value) -> ReadResult {
    let d = record(value)?;
    for names in [["vldt", "ordDur"], ["exOrdId", "exchOrdId"]] {
        let mut seen: Option<String> = None;
        for name in names {
            if let Some(observed) = text(d, &[name], false, true)? {
                match &seen {
                    Some(first) if *first != observed => return invalid(),
                    _ => seen = Some(observed),
                }
            }
        }
    }
    for name in ["exOrdId", "exchOrdId"] {
        if let Some(observed) = text(d, &[name], false, true)?
            && observed != "NA"
        {
            identifier(d, name)?;
        }
    }
    let mut disclosed: Option<PyDecimal> = None;
    for name in ["dscQty", "dclQty"] {
        if let Some(number) = number(d, &[name], false, true)? {
            if !whole_and_not_negative(&number.value) {
                return invalid();
            }
            match &disclosed {
                Some(first) if first.compare(&number.value) != Ordering::Equal => {
                    return invalid();
                }
                _ => disclosed = Some(number.value),
            }
        }
    }
    let side = required_text(d, &["trnsTp"])?.to_uppercase();
    let price_type = required_text(d, &["prcTp"])?.to_uppercase();
    let broker_product = required_text(d, &["prod"])?.to_uppercase();
    let action = kotakneo::from_kotakneo_side(&side).map_err(|_| ReadError::Invalid)?;
    let order_type =
        kotakneo::from_kotakneo_order_type(&price_type).map_err(|_| ReadError::Invalid)?;
    let product = product_code(&broker_product)?;
    let quantity = number(d, &["qty"], false, true)?;
    let filled = number(d, &["fldQty"], false, true)?;
    for number in [&quantity, &filled].into_iter().flatten() {
        if !whole_and_not_negative(&number.value) {
            return invalid();
        }
    }
    if let (Some(quantity), Some(filled)) = (&quantity, &filled)
        && filled.value.compare(&quantity.value) == Ordering::Greater
    {
        return invalid();
    }
    let mut order = PyDict::new();
    order.set("orderid", Value::String(identifier(d, "nOrdNo")?));
    let status = required_text(d, &["ordSt", "stat"])?;
    let state = attempt_state(&status);
    order.set("status", Value::String(status));
    order.set(
        "symbol",
        Value::String(required_text(d, &["trdSym", "sym"])?),
    );
    order.set("exchange", Value::from(exchange(d, &["exSeg"])?));
    order.set("action", Value::from(action.code()));
    order.set("pricetype", Value::from(order_type.code()));
    order.set("product", Value::from(product));
    order.set("broker_product", Value::String(broker_product.clone()));
    order.set("attempt_state", Value::from(state));
    match broker_product.as_str() {
        "BO" => order.set("variety", Value::from("bracket")),
        "CO" => order.set("variety", Value::from("cover")),
        _ => {}
    }
    if let Some(raw) = d.get("ordGenTp") {
        let Py::Str(raw) = view(raw) else {
            return invalid();
        };
        if raw != py_strip(raw) || !is_printable(raw) {
            return invalid();
        }
        let generation = raw.to_uppercase();
        if !["", "NA", "--", "AMO"].contains(&generation.as_str()) {
            return invalid();
        }
        let amo = generation == "AMO";
        order.set("amo", Value::Bool(amo));
        if !matches!(broker_product.as_str(), "BO" | "CO") {
            order.set("variety", Value::from(if amo { "amo" } else { "regular" }));
        }
    }
    let timestamp = text(d, &["ordDtTm", "exchTmstp", "flDtTm"], false, true)?;
    let validity = text(d, &["vldt", "ordDur"], false, true)?;
    let disclosed = number(d, &["dscQty", "dclQty"], false, true)?;
    let tag = text(d, &["GuiOrdId"], false, false)?;
    let account = text(d, &["actId", "accountId"], false, false)?;
    let segment = text(d, &["exSeg"], false, false)?;
    let created = text(d, &["ordDtTm"], false, false)?;
    let updated = text(d, &["flDtTm"], false, false)?;
    let exchange_time = text(d, &["exchTmstp"], false, false)?;
    put_text(&mut order, "timestamp", timestamp);
    put_text(&mut order, "validity", validity);
    put_number(&mut order, "disclosed_quantity", disclosed);
    put_text(&mut order, "tag", tag.clone());
    put_text(&mut order, "correlation_id", tag);
    put_text(&mut order, "broker_account_id", account);
    put_text(&mut order, "broker_exchange_segment", segment);
    put_text(&mut order, "created_at", created);
    put_text(&mut order, "updated_at", updated);
    put_text(&mut order, "exchange_time", exchange_time);
    if let Some(rejection) = text(d, &["rejRsn"], false, false)? {
        let shown = if rejection == "--" || rejection == "NA" {
            String::new()
        } else {
            rejection
        };
        order.set("rejection_reason", Value::String(shown));
    }
    if let Some(id) = text(d, &["exOrdId", "exchOrdId"], false, true)? {
        let shown = if id == "NA" { String::new() } else { id };
        order.set("exchange_order_id", Value::String(shown));
    }
    for (field, source) in [
        ("quantity", "qty"),
        ("filled_quantity", "fldQty"),
        ("price", "prc"),
        ("trigger_price", "trgPrc"),
        ("average_price", "avgPrc"),
    ] {
        let value = number(d, &[source], false, true)?;
        put_number(&mut order, field, value);
    }
    order.set("broker_fields", broker_fields(d, ORDER_EVIDENCE_FIELDS)?);
    Ok(order.into_value())
}

fn int_at_least(value: &Value, floor: i128) -> bool {
    match view(value) {
        Py::Int(Some(int), _) => match int.text().parse::<i128>() {
            Ok(number) => number >= floor,
            Err(_) => !int.text().starts_with('-'),
        },
        _ => false,
    }
}

fn int_is(value: &Value, wanted: i128) -> bool {
    matches!(view(value), Py::Int(Some(int), _) if int.text().parse::<i128>() == Ok(wanted))
}

/// `text.lower()` for a value that is UTF-8 text.
fn lower(value: Option<&Value>) -> Option<String> {
    match value.map(view) {
        Some(Py::Str(s)) => Some(s.to_lowercase()),
        _ => None,
    }
}

fn is_text(value: &Value) -> bool {
    matches!(view(value), Py::Str(_) | Py::BadStr)
}

/// `_raise_provider_error`'s check of one layer: whether it is malformed
/// (Python refuses it) or rejected (Python raises the provider's error).
fn layer_fails(layer: Dict<'_>) -> bool {
    let status = layer.get("status");
    let stat = layer.get("stat");
    if status.is_some_and(|value| !is_text(value)) || stat.is_some_and(|value| !is_text(value)) {
        return true;
    }
    if let Some(code) = layer.get("status_code")
        && !(int_at_least(code, 100) && !int_at_least(code, 600))
    {
        return true;
    }
    let status_ok = matches!(lower(status).as_deref(), Some("ok" | "success"));
    let stat_ok = lower(stat).as_deref() == Some("ok");
    if status.is_some() && stat.is_some() && status_ok != stat_ok {
        let evidence = [
            "Error",
            "Error Message",
            "error",
            "message",
            "errMsg",
            "emsg",
        ]
        .iter()
        .any(|key| layer.contains(key));
        if !evidence {
            return true;
        }
    }
    let error_code = layer.get("code");
    let text_code = match error_code.map(view) {
        Some(Py::Str(code)) => {
            (code.chars().count() == 3 && code.bytes().all(|b| b.is_ascii_digit()) && code >= "400")
                || code == "too_many_requests"
        }
        _ => false,
    };
    ["Error", "Error Message", "error"]
        .iter()
        .any(|key| layer.contains(key))
        || (status.is_some() && !status_ok)
        || (stat.is_some() && !stat_ok)
        || layer
            .get("stCode")
            .is_some_and(|code| int_at_least(code, 400))
        || error_code.is_some_and(|code| int_at_least(code, 400))
        || layer
            .get("status_code")
            .is_some_and(|code| int_at_least(code, 400))
        || text_code
}

/// Every dict layer reached through `data`, outermost first.
fn layers(value: &Value) -> Vec<Dict<'_>> {
    let mut out = Vec::new();
    let mut current = Some(value);
    while let Some(Py::Dict(dict)) = current.map(view) {
        out.push(dict);
        current = dict.get("data");
    }
    out
}

/// `validate_read_envelope`'s success and row checks for one envelope.
fn envelope_succeeds(envelope: Dict<'_>) -> Option<&Value> {
    let status_success = lower(envelope.get("status")).as_deref() == Some("success");
    let stat_ok = lower(envelope.get("stat")).as_deref() == Some("ok");
    if !(status_success || stat_ok) {
        let Some(Py::Dict(inner)) = envelope.get("data").map(view) else {
            return None;
        };
        let nested = lower(inner.get("status")).as_deref() == Some("success")
            || lower(inner.get("stat")).as_deref() == Some("ok");
        if !nested {
            return None;
        }
    }
    if let Some(code) = envelope.get("stCode")
        && !matches!(view(code), Py::None)
        && !(int_is(code, 200) || int_is(code, 1000))
    {
        return None;
    }
    let rows = envelope.get("data")?;
    let items = rows.as_array()?;
    items
        .iter()
        .all(|row| matches!(view(row), Py::Dict(_)))
        .then_some(rows)
}

/// Unwraps the order-history answer into its rows (`order_history_rows`):
/// `{"data": {"stat": "Ok", "stCode": 200, "data": [rows]}}`, or the inner
/// envelope alone. The rows are answered as given, OMS-newest first.
///
/// # Errors
///
/// [`ReadError::Invalid`] for an answer that is malformed, not a success, or
/// rejected at any layer, or a row that is not a `str`-keyed dict.
pub fn kotakneo_order_history_rows(value: &Value) -> ReadResult {
    let outer = record(value)?;
    if layers(value).into_iter().any(layer_fails) {
        return invalid();
    }
    let envelope = match outer.get("data").map(view) {
        Some(Py::Dict(inner)) if inner.text_keys() => inner,
        Some(Py::Dict(_)) => return invalid(),
        _ => outer,
    };
    let rows = envelope_succeeds(envelope).ok_or(ReadError::Invalid)?;
    for row in rows.as_array().into_iter().flatten() {
        record(row)?;
    }
    Ok(rows.clone())
}

/// `_response_account`: every `actId`/`usrId` given must be one identifier,
/// and the bound account when there is one.
fn account(d: Dict<'_>, expected: Option<&Value>) -> Read<Option<String>> {
    let mut values = Vec::new();
    for name in ["actId", "usrId"] {
        if d.contains(name) {
            values.push(identifier(d, name)?);
        }
    }
    let expected = match expected {
        Some(value) => match view(value) {
            Py::Str(s) if !s.is_empty() => Some(identifier_text(s.to_owned())?),
            _ => return invalid(),
        },
        None => None,
    };
    let Some(first) = values.first() else {
        return Ok(None);
    };
    if values.iter().any(|value| value != first) || expected.is_some_and(|bound| bound != *first) {
        return invalid();
    }
    Ok(Some(first.clone()))
}

/// The fields a trade keeps as `broker_fields` evidence, in the order the
/// Python read kept them.
pub const TRADE_EVIDENCE_FIELDS: &[&str] = &[
    "nOrdNo",
    "flId",
    "flLeg",
    "exOrdId",
    "exSeg",
    "trdSym",
    "sym",
    "trnsTp",
    "prod",
    "rptTp",
    "fldQty",
    "qty",
    "avgPrc",
    "flPrc",
    "tok",
    "actId",
    "usrId",
    "flDt",
    "flTm",
    "exTm",
    "flDtTm",
    "ordDtTm",
    "hsUpTm",
    "updRecvTm",
    "boeSec",
    "uSec",
    "lotSz",
    "brdLtQty",
    "multiplier",
    "genNum",
    "genDen",
    "prcNum",
    "prcDen",
    "precision",
    "it",
    "optTp",
    "exp",
    "expDt",
    "stkPrc",
    "prcTp",
    "ordDur",
    "ordGenTp",
    "GuiOrdId",
    "prc",
];

/// The fields of a same-order row kept with a resolved token.
const RESOLUTION_FIELDS: &[&str] = &["nOrdNo", "trdSym", "exSeg", "tok", "prod", "actId", "usrId"];

fn optional(value: &Value) -> Option<&Value> {
    (!matches!(view(value), Py::None)).then_some(value)
}

/// Normalises a Neo trade-report row (a fill), keeping its own fields as
/// `broker_fields` evidence. `order_evidence` (`None` for no join) is a list
/// of order rows: the one row for the same order must agree on segment,
/// symbol, product and account and resolves the instrument token.
/// `expected_account_id` (`None` when unbound) is the session's account.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or evidence, a quantity that is
/// negative, fractional or a zero fill, a negative price, an account or
/// instrument that disagrees, or a value Neo does not document.
pub fn from_kotakneo_trade(
    row: &Value,
    order_evidence: &Value,
    expected_account_id: &Value,
) -> ReadResult {
    let d = record(row)?;
    let expected = optional(expected_account_id);
    let account = account(d, expected)?;
    let side = required_text(d, &["trnsTp"])?.to_uppercase();
    let action = kotakneo::from_kotakneo_side(&side).map_err(|_| ReadError::Invalid)?;
    if d.contains("rptTp") && required_text(d, &["rptTp"])? != "fill" {
        return invalid();
    }
    for name in [
        "fldQty",
        "qty",
        "flLeg",
        "lotSz",
        "brdLtQty",
        "precision",
        "updRecvTm",
        "boeSec",
        "uSec",
    ] {
        if d.contains(name) {
            let number = required_number(d, &[name])?.value;
            if !whole_and_not_negative(&number) || (name == "fldQty" && number.is_zero()) {
                return invalid();
            }
        }
    }
    for name in [
        "avgPrc",
        "flPrc",
        "multiplier",
        "genNum",
        "genDen",
        "prcNum",
        "prcDen",
        "stkPrc",
    ] {
        if d.contains(name) && required_number(d, &[name])?.value.is_negative() {
            return invalid();
        }
    }
    let mut trade = PyDict::new();
    let order_id = identifier(d, "nOrdNo")?;
    trade.set("orderid", Value::String(order_id.clone()));
    let symbol = required_text(d, &["trdSym", "sym"])?;
    trade.set("symbol", Value::String(symbol.clone()));
    trade.set("exchange", Value::from(exchange(d, &["exSeg"])?));
    trade.set("action", Value::from(action.code()));
    trade.set(
        "quantity",
        Value::String(required_number(d, &["fldQty"])?.text),
    );
    trade.set(
        "price",
        Value::String(required_number(d, &["avgPrc", "flPrc"])?.text),
    );
    trade.set(
        "product",
        Value::from(product_code(&required_text(d, &["prod"])?)?),
    );
    trade.set(
        "timestamp",
        Value::String(required_text(d, &["flDtTm", "exTm"])?),
    );
    let segment = required_text(d, &["exSeg"])?;
    trade.set("broker_exchange_segment", Value::String(segment.clone()));
    let broker_product = required_text(d, &["prod"])?;
    trade.set("broker_product_type", Value::String(broker_product.clone()));
    for (target, source) in [("fill_id", "flId"), ("exchange_order_id", "exOrdId")] {
        if d.contains(source) {
            trade.set(target, Value::String(identifier(d, source)?));
        }
    }
    if d.contains("flLeg") {
        trade.set(
            "fill_leg",
            Value::String(required_number(d, &["flLeg"])?.text),
        );
    }
    if let Some(account) = &account {
        trade.set("broker_account_id", Value::String(account.clone()));
    }
    for (target, source) in [
        ("trade_date", "flDt"),
        ("fill_time", "flTm"),
        ("exchange_time", "exTm"),
        ("created_at", "ordDtTm"),
        ("updated_at", "hsUpTm"),
    ] {
        put_text(&mut trade, target, text(d, &[source], false, true)?);
    }
    if let Some(token) = d.get("tok")
        && !matches!(view(token), Py::Str(""))
    {
        trade.set(
            "instrument_id",
            Value::String(instrument_token(Some(token))?),
        );
    }
    trade.set("broker_fields", broker_fields(d, TRADE_EVIDENCE_FIELDS)?);
    if let Some(evidence) = optional(order_evidence) {
        let Some(items) = evidence.as_array() else {
            return invalid();
        };
        let mut matches = Vec::new();
        for item in items {
            let row = record(item)?;
            if identifier(row, "nOrdNo")? == order_id {
                matches.push(row);
            }
        }
        if matches.len() > 1 {
            return invalid();
        }
        if let Some(&row) = matches.first() {
            if required_text(row, &["exSeg"])? != segment
                || required_text(row, &["trdSym"])? != symbol
            {
                return invalid();
            }
            let join_account = expected
                .cloned()
                .or_else(|| account.clone().map(Value::String));
            let observed = self::account(row, join_account.as_ref())?;
            if observed.is_some() && join_account.is_none() {
                return invalid();
            }
            if let Some(product) = row.get("prod") {
                match view(product) {
                    Py::None => {}
                    Py::Str(s) if s.is_empty() || s == broker_product => {}
                    _ => return invalid(),
                }
            }
            let token = instrument_token(row.get("tok"))?;
            if trade
                .get("instrument_id")
                .is_some_and(|known| known.as_str() != Some(token.as_str()))
            {
                return invalid();
            }
            trade.set("instrument_id", Value::String(token));
            let mut resolution = PyDict::new();
            resolution.set("source", Value::from("same_order_report"));
            resolution.set("broker_fields", broker_fields(row, RESOLUTION_FIELDS)?);
            trade.set("instrument_resolution", resolution.into_value());
        }
    }
    Ok(trade.into_value())
}

fn decimal_op(result: Result<PyDecimal, Overflow>) -> Read<PyDecimal> {
    result.map_err(|_| ReadError::Overflow)
}

/// `_kotak_open_future`: a future, not an option or an equity line, by its
/// symbol, else by its exchange.
fn open_future(symbol: &str, exchange: &str) -> bool {
    let compact: String = py_strip(symbol)
        .to_uppercase()
        .chars()
        .filter(|&c| !is_py_space(c))
        .collect();
    if compact.chars().any(is_py_digit) && (compact.ends_with("CE") || compact.ends_with("PE")) {
        return false;
    }
    if compact.ends_with("FUT") {
        return true;
    }
    ["NFO", "BFO", "MCX", "CDS"].contains(&py_strip(exchange).to_uppercase().as_str())
}

/// Normalises a Neo position row. Neo reports carry-forward and day buy and
/// sell legs, so the net quantity, the averages and the realised P&L are
/// worked out here: an average is `amount / (quantity * unit)` with
/// `unit = multiplier * genNum / genDen * prcNum / prcDen`, shown to the
/// row's `precision`; P&L is `min(bought, sold) * (sell_avg - buy_avg) *
/// unit`, to two places. Quantities stay in units. Without every amount and
/// price factor the line has quantities only. An open future is marked
/// `mark_source` `fallback`: Neo has no settlement price, and its open-leg
/// average stands in.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row, a quantity that is negative
/// or fractional, an amount that is negative or has no quantity, a price
/// factor that is not positive, a precision outside 0 to 8, or a segment or
/// product Neo does not document.
pub fn from_kotakneo_position(value: &Value) -> ReadResult {
    let d = record(value)?;
    let mut legs = Vec::new();
    for name in ["cfBuyQty", "flBuyQty", "cfSellQty", "flSellQty"] {
        legs.push(required_number(d, &[name])?.value);
    }
    if legs.iter().any(|leg| !whole_and_not_negative(leg)) {
        return invalid();
    }
    let [cf_buy, day_buy, cf_sell, day_sell] = [&legs[0], &legs[1], &legs[2], &legs[3]];
    let buy_qty = decimal_op(cf_buy.add(day_buy))?;
    let sell_qty = decimal_op(cf_sell.add(day_sell))?;
    let net = decimal_op(buy_qty.sub(&sell_qty))?;
    let mut position = PyDict::new();
    let symbol = required_text(d, &["trdSym", "sym"])?;
    position.set("symbol", Value::String(symbol.clone()));
    let exchange = exchange(d, &["exSeg"])?;
    position.set("exchange", Value::from(exchange));
    position.set(
        "product",
        Value::from(product_code(&required_text(d, &["prod"])?)?),
    );
    for (field, number) in [
        ("quantity", &net),
        ("buy_quantity", &buy_qty),
        ("sell_quantity", &sell_qty),
        ("day_buy_quantity", day_buy),
        ("day_sell_quantity", day_sell),
        ("carry_forward_buy_quantity", cf_buy),
        ("carry_forward_sell_quantity", cf_sell),
    ] {
        position.set(field, Value::String(number.int_text()));
    }
    let mut amounts = Vec::new();
    for name in ["cfBuyAmt", "buyAmt", "cfSellAmt", "sellAmt"] {
        amounts.push(number(d, &[name], false, false)?);
    }
    let Some(amounts) = amounts
        .into_iter()
        .map(|amount| amount.map(|num| num.value))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(position.into_value());
    };
    for (quantity, amount) in [cf_buy, day_buy, cf_sell, day_sell]
        .into_iter()
        .zip(&amounts)
    {
        if amount.is_negative() || (quantity.is_zero() && !amount.is_zero()) {
            return invalid();
        }
    }
    let mut factors = Vec::new();
    for name in [
        "genNum",
        "genDen",
        "prcNum",
        "prcDen",
        "multiplier",
        "precision",
    ] {
        factors.push(number(d, &[name], false, false)?);
    }
    let Some(factors) = factors
        .into_iter()
        .map(|factor| factor.map(|num| num.value))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(position.into_value());
    };
    let [gen_num, gen_den, prc_num, prc_den, multiplier, precision] = [
        &factors[0],
        &factors[1],
        &factors[2],
        &factors[3],
        &factors[4],
        &factors[5],
    ];
    if [gen_num, gen_den, prc_num, prc_den, multiplier]
        .iter()
        .any(|factor| !factor.is_positive())
    {
        return invalid();
    }
    let places = match precision.int_text().parse::<u32>() {
        Ok(places) if precision.is_integral() && places <= 8 => places,
        _ => return invalid(),
    };
    let unit = decimal_op(multiplier.mul(gen_num))?;
    let unit = decimal_op(unit.div(gen_den))?;
    let unit = decimal_op(unit.mul(prc_num))?;
    let unit = decimal_op(unit.div(prc_den))?;
    if unit.is_zero() {
        return invalid();
    }
    let buy_amount = decimal_op(amounts[0].add(&amounts[1]))?;
    let sell_amount = decimal_op(amounts[2].add(&amounts[3]))?;
    if (buy_qty.is_zero() && !buy_amount.is_zero())
        || (sell_qty.is_zero() && !sell_amount.is_zero())
    {
        return invalid();
    }
    let average_of = |amount: &PyDecimal, quantity: &PyDecimal| -> Read<PyDecimal> {
        if quantity.is_zero() {
            return Ok(PyDecimal::zero(false, 0));
        }
        decimal_op(amount.div(&decimal_op(quantity.mul(&unit))?))
    };
    let buy_avg = average_of(&buy_amount, &buy_qty)?;
    let sell_avg = average_of(&sell_amount, &sell_qty)?;
    let average = match buy_qty.compare(&sell_qty) {
        Ordering::Greater => buy_avg.clone(),
        Ordering::Less => sell_avg.clone(),
        Ordering::Equal => PyDecimal::zero(false, 0),
    };
    let matched = if sell_qty.compare(&buy_qty) == Ordering::Less {
        &sell_qty
    } else {
        &buy_qty
    };
    let spread = decimal_op(sell_avg.sub(&buy_avg))?;
    let realised = decimal_op(decimal_op(matched.mul(&spread))?.mul(&unit))?;
    let realised = if realised.is_zero() {
        PyDecimal::zero(false, 0)
    } else {
        realised
    };
    position.set(
        "average_price",
        Value::String(average.to_fixed(Some(places))),
    );
    position.set("pnl", Value::String(realised.to_fixed(Some(2))));
    position.set("buy_avg", Value::String(buy_avg.to_fixed(Some(places))));
    position.set("sell_avg", Value::String(sell_avg.to_fixed(Some(places))));
    position.set("accounting_complete", Value::Bool(true));
    if !net.is_zero() && open_future(&symbol, exchange) {
        position.set("mark_source", Value::from("fallback"));
    }
    Ok(position.into_value())
}

/// Normalises a Neo holding row. The holdings answer spells its keys longer
/// than the order feed (`displaySymbol`, `averagePrice`, `closingPrice`);
/// `closingPrice` is the previous close and is kept only as `close_price`.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a malformed row or a segment Neo does not
/// document.
pub fn from_kotakneo_holding(value: &Value) -> ReadResult {
    let d = record(value)?;
    let mut holding = PyDict::new();
    holding.set(
        "symbol",
        Value::String(required_text(d, &["displaySymbol", "symbol", "trdSym"])?),
    );
    holding.set(
        "exchange",
        Value::from(exchange(d, &["exchangeSegment", "exSeg"])?),
    );
    holding.set(
        "quantity",
        Value::String(required_number(d, &["quantity", "sellableQuantity"])?.text),
    );
    let average = number(d, &["averagePrice", "avgPrc"], false, false)?;
    let close = number(d, &["closingPrice"], false, false)?;
    let pnl = number(d, &["unrealisedGainLoss", "pnl"], false, false)?;
    put_number(&mut holding, "average_price", average);
    put_number(&mut holding, "close_price", close);
    put_number(&mut holding, "pnl", pnl);
    Ok(holding.into_value())
}

/// A margin amount as Python's `exact_amount` writes it: fixed point with
/// trailing zeros dropped but at least two decimal places, never rounded.
fn exact_amount(number: &PyDecimal) -> String {
    let text = number.to_fixed(None);
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let fraction = fraction.trim_end_matches('0');
    format!("{whole}.{fraction:0<2}")
}

/// The margin fields kept as `broker_fields` evidence, in the order the
/// Python read kept them.
pub const MARGIN_EVIDENCE_FIELDS: &[&str] = &[
    "stat",
    "stCode",
    "ordMrgn",
    "reqdMrgn",
    "avlCash",
    "insufFund",
    "rmsVldtd",
    "totMrgnUsd",
    "mrgnUsd",
    "avlMrgn",
];

/// Normalises Neo's `margin_required` answer: `{"data": {"stat": "Ok",
/// "stCode": 200, "ordMrgn": ..., ...}}`.
///
/// # Errors
///
/// [`ReadError::Invalid`] for an answer that is malformed or not a success,
/// a negative amount, or an RMS flag other than `OK` or `NOT_OK`.
pub fn from_kotakneo_margin(value: &Value) -> ReadResult {
    let envelope = record(value)?;
    let data = record(envelope.get("data").unwrap_or(&Value::Null))?;
    let status = required_text(data, &["stat"])?;
    let code = data.get("stCode");
    if status.to_lowercase() != "ok" || !code.is_some_and(|code| int_is(code, 200)) {
        return invalid();
    }
    let mut amounts = Vec::new();
    for name in ["ordMrgn", "reqdMrgn", "avlCash", "insufFund"] {
        amounts.push(required_number(data, &[name])?.value);
    }
    if amounts.iter().any(PyDecimal::is_negative) {
        return invalid();
    }
    let rms = required_text(data, &["rmsVldtd"])?;
    if rms != "OK" && rms != "NOT_OK" {
        return invalid();
    }
    let mut result = PyDict::new();
    for (field, amount) in [
        ("required_margin", &amounts[0]),
        ("order_margin", &amounts[0]),
        ("provider_additional_margin", &amounts[1]),
        ("available_balance", &amounts[2]),
        ("insufficient_balance", &amounts[3]),
    ] {
        result.set(field, Value::String(exact_amount(amount)));
    }
    result.set("rms_validated", Value::String(rms));
    for (native, target) in [
        ("totMrgnUsd", "total_used_margin"),
        ("mrgnUsd", "used_margin"),
        ("avlMrgn", "available_margin"),
    ] {
        if data.contains(native) {
            let amount = required_number(data, &[native])?.value;
            if amount.is_negative() {
                return invalid();
            }
            result.set(target, Value::String(exact_amount(&amount)));
        }
    }
    result.set(
        "broker_fields",
        broker_fields(data, MARGIN_EVIDENCE_FIELDS)?,
    );
    Ok(result.into_value())
}
