//! The download watchlist (`flinttrade_historical.watchlist` and its routes):
//! the key a row is stored under, a route's reading of its request body and
//! the download plan over the enabled rows.
//!
//! The rows themselves live in `watchlist.db` (`flinttrade_store::watchlist`).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::brokers::reads::pyvalue::{Dict, Py, py_strip, truth, view};

/// The interval a row gets when none is given.
pub const DEFAULT_INTERVAL: &str = "1d";

/// A symbol or exchange as stored: Python's `str.upper()`.
#[must_use]
pub fn key_text(text: &str) -> String {
    text.to_uppercase()
}

/// What a watchlist route reads from its request body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The row named: symbol, exchange and (for an add) interval, each
    /// stripped of whitespace.
    Item {
        /// The symbol as sent, stripped.
        symbol: String,
        /// The exchange as sent, stripped.
        exchange: String,
        /// The interval as sent, stripped, or [`DEFAULT_INTERVAL`]; `None`
        /// for a removal, which reads none.
        interval: Option<String>,
    },
    /// A 400 answer with this message.
    Refused(&'static str),
    /// Python raised `AttributeError` with this message: the body is not an
    /// object, or a field is not text.
    Fault(String),
    /// A field holds text with an unpaired surrogate, which cannot be stored:
    /// Python raised `UnicodeEncodeError`.
    Unencodable,
}

/// The Python type name of a tagged value, as an `AttributeError` names it.
fn type_name(value: &Value) -> &'static str {
    match view(value) {
        Py::None => "NoneType",
        Py::Bool(_) => "bool",
        Py::Int(..) => "int",
        Py::Float(_) => "float",
        Py::Str(_) | Py::BadStr => "str",
        Py::List => "list",
        Py::Dict(_) => "dict",
        Py::Foreign => "object",
    }
}

enum Field {
    Text(String),
    Fault(String),
    Unencodable,
}

fn field(body: Dict<'_>, key: &str, default: &str) -> Field {
    match body.get(key) {
        None => Field::Text(py_strip(default).to_owned()),
        Some(value) => match view(value) {
            Py::Str(text) => Field::Text(py_strip(text).to_owned()),
            Py::BadStr => Field::Unencodable,
            _ => Field::Fault(format!(
                "'{}' object has no attribute 'strip'",
                type_name(value)
            )),
        },
    }
}

/// A watchlist route's reading of `body`, the request's JSON as
/// `request.get_json(silent=True)` gave it (tagged JSON; `null` when there was
/// none): a falsy body reads as `{}`, then `symbol`, `exchange` and, when
/// `with_interval`, `interval` are read and stripped in that order before
/// the symbol and the exchange are required.
#[must_use]
pub fn read_request(body: &Value, with_interval: bool) -> Request {
    let empty = serde_json::Map::new();
    let dict = if truth(body) {
        match view(body) {
            Py::Dict(dict) => dict,
            _ => {
                return Request::Fault(format!(
                    "'{}' object has no attribute 'get'",
                    type_name(body)
                ));
            }
        }
    } else {
        Dict::Plain(&empty)
    };
    let mut fields = vec![field(dict, "symbol", ""), field(dict, "exchange", "")];
    if with_interval {
        fields.push(field(dict, "interval", DEFAULT_INTERVAL));
    }
    let mut texts = Vec::with_capacity(fields.len());
    let mut unencodable = false;
    for item in fields {
        match item {
            Field::Text(text) => texts.push(text),
            Field::Fault(message) => return Request::Fault(message),
            Field::Unencodable => {
                unencodable = true;
                texts.push("?".to_owned());
            }
        }
    }
    if texts[0].is_empty() {
        return Request::Refused("symbol is required");
    }
    if texts[1].is_empty() {
        return Request::Refused("exchange is required");
    }
    if unencodable {
        return Request::Unencodable;
    }
    let interval = with_interval.then(|| texts.pop().unwrap_or_default());
    let exchange = texts.pop().unwrap_or_default();
    let symbol = texts.pop().unwrap_or_default();
    Request::Item {
        symbol,
        exchange,
        interval,
    }
}

/// A download over the enabled rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Each `(symbol, exchange)` once, sorted.
    pub symbols: Vec<(String, String)>,
    /// Each interval once, sorted.
    pub intervals: Vec<String>,
    /// Requests in all: symbols times intervals.
    pub total: usize,
}

/// The download plan over enabled rows `(symbol, exchange, interval)`.
#[must_use]
pub fn download_plan<S: AsRef<str>>(items: &[(S, S, S)]) -> Plan {
    let symbols: BTreeSet<(String, String)> = items
        .iter()
        .map(|(s, e, _)| (s.as_ref().to_owned(), e.as_ref().to_owned()))
        .collect();
    let intervals: BTreeSet<String> = items
        .iter()
        .map(|(_, _, i)| i.as_ref().to_owned())
        .collect();
    Plan {
        total: symbols.len() * intervals.len(),
        symbols: symbols.into_iter().collect(),
        intervals: intervals.into_iter().collect(),
    }
}
