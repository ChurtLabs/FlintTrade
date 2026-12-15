//! Delta Exchange account reads: the order book, positions, fills and the
//! wallet balances, normalised exactly as the gateway's Python reads did.
//!
//! Each read takes one Delta record (funds take the wallet rows) as tagged
//! JSON (see [`super::reads`]) and answers the Python value the gateway's
//! read answered, as tagged JSON too: every dict is a
//! `{"$py": "dict", "items": [...]}` tag in the order Python wrote its keys.
//! Text fields are Python's `str()` of Delta's value (a list, dict or foreign
//! object left to Python as a `str_of` tag), with a default when the value
//! is false. Each row is also answered whole as `native`.
//!
//! Contract counts are exact: ASCII digits of any length up to the 4300
//! Python reads (a leading `-` only for a position's signed size), counted
//! as whole numbers. The side maps through [`super::delta`] (a refusal keeps
//! its code, as the gateway's `BrokerValueRefused` did) and so does the order
//! type, which reads `UNKNOWN` when refused. The status is the gateway's own
//! reading: `open`, `pending`, `cancelled` and `canceled` by name, and a
//! `closed` order complete when nothing is left unfilled.
//!
//! Nothing here talks to Delta or decides whether an order is sent.

use std::cmp::Ordering;

use serde_json::Value;

use super::delta;
use super::reads::PyDict;
pub use super::reads::ReadError;
use super::reads::pydecimal::{INT_TEXT_LIMIT, Parsed, PyDecimal, PyNat};
use super::reads::pyvalue::{Dict, Py, int_text_error, is_blank, py_str, truth, view};

/// A normalised answer as tagged JSON, or why the record could not be read.
pub type ReadResult = Result<Value, ReadError>;

/// Which Delta answer a read normalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaRead {
    /// An order row (`from_order`).
    Order,
    /// A position row (`from_position`).
    Position,
    /// A fill row (`from_fill`).
    Fill,
    /// The wallet rows (`funds_from_wallets`).
    Funds,
}

impl DeltaRead {
    /// Every read, in declaration order.
    pub const ALL: &'static [Self] = &[Self::Order, Self::Position, Self::Fill, Self::Funds];

    /// The stable code: `order`, `position`, `fill` or `funds`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Position => "position",
            Self::Fill => "fill",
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
            Self::Order => from_delta_order(value),
            Self::Position => from_delta_position(value),
            Self::Fill => from_delta_fill(value),
            Self::Funds => delta_funds_from_wallets(value),
        }
    }
}

type Read<T> = Result<T, ReadError>;

const fn invalid<T>() -> Read<T> {
    Err(ReadError::Invalid)
}

/// The row as a mapping. A mapping that is not a plain dict (a subclass or
/// another `Mapping`) is a foreign object here.
fn mapping(value: &Value) -> Read<Dict<'_>> {
    match view(value) {
        Py::Dict(dict) => Ok(dict),
        _ => invalid(),
    }
}

/// `str(row.get(key) or default)`.
fn str_or(d: Dict<'_>, key: &str, default: &str) -> Read<Value> {
    match d.get(key).filter(|value| truth(value)) {
        Some(value) => py_str(value),
        None => Ok(Value::from(default)),
    }
}

/// `row.get(key)`, `None` when absent.
fn get(d: Dict<'_>, key: &str) -> Value {
    d.get(key).cloned().unwrap_or(Value::Null)
}

/// `read_value(BROKER_ID, "from_side", row.get("side") or "")`: blank stays
/// blank, anything else maps through [`delta::from_delta_side`].
fn side(d: Dict<'_>) -> Read<Value> {
    let text = str_or(d, "side", "")?;
    match view(&text) {
        Py::Str(s) if is_blank(s) => Ok(Value::from("")),
        Py::Str(s) => delta::from_delta_side(s)
            .map(|side| Value::from(side.code()))
            .map_err(ReadError::Refused),
        // Python's `str()` of a list or dict is never `buy` or `sell`.
        Py::List | Py::Dict(_) | Py::Foreign => Err(ReadError::Refused(
            super::BrokerMapError::new(super::Broker::Delta, super::MapErrorKind::UnknownSide, ""),
        )),
        _ => invalid(),
    }
}

/// `_price_type`: the FlintTrade order type for `order_type` and a true
/// `stop_order_type`, `UNKNOWN` when the mapping refuses them.
fn price_type(d: Dict<'_>) -> Read<&'static str> {
    let order_type = match d.get("order_type") {
        None => Value::from(""),
        Some(value) if matches!(view(value), Py::None) => Value::from(""),
        Some(value) => py_str(value)?,
    };
    let stop = match d.get("stop_order_type").filter(|value| truth(value)) {
        Some(value) => py_str(value)?,
        None => Value::from(""),
    };
    let (Some(order_type), Some(stop)) = (order_type.as_str(), stop.as_str()) else {
        return Ok("UNKNOWN");
    };
    Ok(delta::from_delta_order_type(order_type, stop).map_or("UNKNOWN", |kind| kind.code()))
}

/// `_status`: the gateway's own reading of Delta's `state`.
fn status(d: Dict<'_>) -> &'static str {
    match d.get("state").map(view) {
        Some(Py::Str("open")) => "OPEN",
        Some(Py::Str("pending")) => "PENDING",
        Some(Py::Str("cancelled" | "canceled")) => "CANCELLED",
        _ => "UNKNOWN",
    }
}

/// An exact contract count: a sign (`-` for a negative count) and its size.
struct Count {
    negative: bool,
    size: PyNat,
}

impl Count {
    /// `str(int)`.
    fn text(&self) -> String {
        if self.negative {
            format!("-{}", self.size.text())
        } else {
            self.size.text()
        }
    }

    fn is_zero(&self) -> bool {
        self.size.compare(&PyNat::zero()) == Ordering::Equal
    }
}

/// `contract_evidence`: an int or text of ASCII digits, a leading `-` only
/// when `signed`, and above zero when `positive`.
fn contract_evidence(raw: Option<&Value>, positive: bool, signed: bool) -> Read<Count> {
    let Some(raw) = raw else { return invalid() };
    let text = match view(raw) {
        Py::Int(Some(int), _) => int.text().into_owned(),
        Py::Int(None, tag) => return Err(int_text_error(tag)),
        Py::Str(s) => s.to_owned(),
        _ => return invalid(),
    };
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) if signed => (true, rest),
        _ => (false, text.as_str()),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return invalid();
    }
    // Python's int() of more digits than it writes raises ValueError.
    if digits.len() > INT_TEXT_LIMIT {
        return Err(ReadError::NewIntText(digits.len()));
    }
    let Parsed::Finite(number) = PyDecimal::parse(digits) else {
        return invalid();
    };
    let size = number.whole().ok_or(ReadError::Memory)?;
    let count = Count {
        negative: negative && size.compare(&PyNat::zero()) != Ordering::Equal,
        size,
    };
    if positive && (count.negative || count.is_zero()) {
        return invalid();
    }
    Ok(count)
}

/// Normalises a Delta order row (`from_order`): counts only as the row says
/// them, the filled count as size less unfilled, a `closed` order with
/// nothing unfilled complete, and the row whole as `native`.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a row that is not a dict, a malformed count or
/// one unfilled above the size; [`ReadError::Refused`] for a side the
/// mapping refuses; [`ReadError::IntText`] and [`ReadError::NewIntText`] for
/// a number too long for Python to write or read.
pub fn from_delta_order(value: &Value) -> ReadResult {
    let d = mapping(value)?;
    let mut order = PyDict::new();
    order.set("orderid", str_or(d, "id", "")?);
    order.set("symbol", str_or(d, "product_symbol", "")?);
    order.set("exchange", Value::from("CRYPTO"));
    order.set("product", Value::from("MARGIN"));
    order.set("action", side(d)?);
    order.set("price_type", Value::from(price_type(d)?));
    order.set("status", Value::from(status(d)));
    order.set("product_id", get(d, "product_id"));
    order.set("raw_status", get(d, "state"));
    order.set("quantity_unit", Value::from("contracts"));
    order.set("native", value.clone());
    let size = if d.contains("size") {
        Some(contract_evidence(d.get("size"), true, false)?)
    } else {
        None
    };
    let unfilled = if d.contains("unfilled_size") {
        Some(contract_evidence(d.get("unfilled_size"), false, false)?)
    } else {
        None
    };
    if let Some(size) = &size {
        order.set("quantity", Value::String(size.text()));
    }
    if let Some(unfilled) = &unfilled {
        order.set("remaining_quantity", Value::String(unfilled.text()));
    }
    if let (Some(size), Some(unfilled)) = (&size, &unfilled) {
        if unfilled.size.compare(&size.size) == Ordering::Greater {
            return invalid();
        }
        order.set(
            "filled_quantity",
            Value::String(size.size.sub(&unfilled.size).text()),
        );
        if matches!(d.get("state").map(view), Some(Py::Str("closed"))) && unfilled.is_zero() {
            order.set("status", Value::from("COMPLETE"));
        }
    }
    let attempt = match order.get("status").and_then(Value::as_str) {
        Some("OPEN") => "WORKING",
        Some("CANCELLED") => "CANCELLED",
        Some("COMPLETE") => "FILLED",
        _ => "UNKNOWN",
    };
    order.set("attempt_state", Value::from(attempt));
    for (field, source) in [
        ("price", "limit_price"),
        ("trigger_price", "stop_price"),
        ("average_price", "average_fill_price"),
    ] {
        let Some(raw) = d.get(source) else { continue };
        if matches!(view(raw), Py::None | Py::Str("")) {
            continue;
        }
        order.set(field, py_str(raw)?);
    }
    Ok(order.into_value())
}

/// Normalises a Delta position row (`from_position`): the signed size in
/// contracts, the margin mode as the product (`isolated` by default) and
/// the row whole as `native`.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a row that is not a dict or a malformed size;
/// [`ReadError::IntText`] and [`ReadError::NewIntText`] for a number too
/// long for Python to write or read.
pub fn from_delta_position(value: &Value) -> ReadResult {
    let d = mapping(value)?;
    let size = contract_evidence(Some(d.get("size").unwrap_or(&Value::Null)), false, true)?;
    let mut position = PyDict::new();
    position.set("symbol", str_or(d, "product_symbol", "")?);
    position.set("exchange", Value::from("CRYPTO"));
    position.set("product", str_or(d, "margin_mode", "isolated")?);
    position.set("quantity", Value::String(size.text()));
    position.set("average_price", str_or(d, "entry_price", "0")?);
    position.set("ltp", str_or(d, "mark_price", "0")?);
    position.set("pnl", str_or(d, "unrealized_pnl", "0")?);
    position.set("product_id", get(d, "product_id"));
    position.set("quantity_unit", Value::from("contracts"));
    position.set("native", value.clone());
    Ok(position.into_value())
}

/// Normalises a Delta fill row (`from_fill`): the size in contracts, the
/// fill type as the product and the row whole as `native`.
///
/// # Errors
///
/// [`ReadError::Invalid`] for a row that is not a dict or a malformed size;
/// [`ReadError::Refused`] for a side the mapping refuses.
pub fn from_delta_fill(value: &Value) -> ReadResult {
    let d = mapping(value)?;
    let size = contract_evidence(Some(d.get("size").unwrap_or(&Value::Null)), true, false)?;
    let mut fill = PyDict::new();
    fill.set("orderid", str_or(d, "order_id", "")?);
    fill.set("symbol", str_or(d, "product_symbol", "")?);
    fill.set("exchange", Value::from("CRYPTO"));
    fill.set("action", side(d)?);
    fill.set("quantity", Value::String(size.text()));
    fill.set("price", str_or(d, "price", "0")?);
    fill.set("product", str_or(d, "fill_type", "")?);
    fill.set("timestamp", str_or(d, "created_at", "")?);
    fill.set("fill_id", get(d, "id"));
    fill.set("quantity_unit", Value::from("contracts"));
    fill.set("native", value.clone());
    Ok(fill.into_value())
}

fn as_dict(row: &Value) -> Option<Dict<'_>> {
    match view(row) {
        Py::Dict(d) => Some(d),
        _ => None,
    }
}

/// Projects the wallet rows (`funds_from_wallets`) without adding mixed
/// assets: the first USD, else USDT, else INR wallet, else the first
/// wallet; its balances as Python's `str()` of them (`"0"` when false), and
/// every dict row as `wallets`.
///
/// # Errors
///
/// [`ReadError::IntText`] for a balance Python cannot write as text.
pub fn delta_funds_from_wallets(value: &Value) -> ReadResult {
    let wallets: Vec<&Value> = match view(value) {
        Py::List => value
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| matches!(view(row), Py::Dict(_)))
            .collect(),
        _ => Vec::new(),
    };
    let chosen = ["USD", "USDT", "INR"]
        .iter()
        .find_map(|symbol| {
            wallets.iter().copied().find(|row| {
                as_dict(row)
                    .and_then(|d| d.get("asset_symbol"))
                    .is_some_and(|asset| matches!(view(asset), Py::Str(s) if s == *symbol))
            })
        })
        .or_else(|| wallets.first().copied())
        .and_then(as_dict);
    let field = |key: &str, default: &str| match chosen {
        Some(d) => str_or(d, key, default),
        None => Ok(Value::from(default)),
    };
    let mut funds = PyDict::new();
    funds.set("available_balance", field("available_balance", "0")?);
    funds.set("used_margin", field("blocked_margin", "0")?);
    funds.set("total_balance", field("balance", "0")?);
    funds.set("asset_symbol", field("asset_symbol", "")?);
    funds.set(
        "wallets",
        Value::Array(wallets.into_iter().cloned().collect()),
    );
    Ok(funds.into_value())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn count(raw: Value, positive: bool, signed: bool) -> Read<String> {
        contract_evidence(Some(&raw), positive, signed).map(|count| count.text())
    }

    #[test]
    fn counts_are_exact_digits() {
        assert_eq!(count(json!("007"), true, false), Ok("7".to_owned()));
        assert_eq!(count(json!("-0"), false, true), Ok("0".to_owned()));
        assert_eq!(count(json!("-12"), false, true), Ok("-12".to_owned()));
        assert_eq!(count(json!("-12"), false, false), Err(ReadError::Invalid));
        assert_eq!(count(json!("0"), true, false), Err(ReadError::Invalid));
        assert_eq!(count(json!("+1"), false, false), Err(ReadError::Invalid));
        assert_eq!(count(json!(true), false, false), Err(ReadError::Invalid));
        assert_eq!(count(json!(1.0), false, false), Err(ReadError::Invalid));
        assert_eq!(
            count(Value::String("9".repeat(4301)), false, false),
            Err(ReadError::NewIntText(4301))
        );
    }

    #[test]
    fn a_closed_order_with_nothing_unfilled_is_complete() {
        let row =
            json!({"id": 7, "state": "closed", "size": 3, "unfilled_size": "0", "side": "buy"});
        let answer = from_delta_order(&row).expect("an order");
        let items = answer["items"].as_array().expect("items");
        assert!(items.contains(&json!(["status", "COMPLETE"])));
        assert!(items.contains(&json!(["attempt_state", "FILLED"])));
        assert!(items.contains(&json!(["filled_quantity", "3"])));
    }
}
