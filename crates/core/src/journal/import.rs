//! Reading one broker tradebook row for the journal's import.

use serde::Serialize;
use serde_json::Value;

use super::isotime::{self, PyDateTime, Timestamp};
use super::{Raise, pytext};
use crate::brokers::reads::pyvalue::{Py, truth, view};

/// Why a tradebook row is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// The row is not a dict.
    NotObject,
    /// A quantity or price that does not read as a number.
    Malformed,
    /// No symbol, a zero quantity or a zero price.
    Invalid,
}

/// A tradebook row read for the journal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportRow {
    /// `str(row["symbol"])`.
    pub symbol: String,
    /// `str(row["exchange"])`, `NSE` when absent or empty.
    pub exchange: String,
    /// The side text, upper-cased (`action`, else `side`, else `BUY`); the
    /// entry model checks it is `BUY` or `SELL`.
    pub side: String,
    /// The whole quantity (`quantity`, else `qty`), as decimal text.
    pub quantity: String,
    /// The price (`price`, else `trade_price`).
    pub price: f64,
    /// The fill time (`timestamp`, else `time`, else `order_time`): epoch
    /// seconds in IST, or ISO text as written (naive stays naive); `now`
    /// where neither reads. `None` without one.
    pub entry_time: Option<PyDateTime>,
    /// The day duplicates are looked for on: the entry time's date, else
    /// today in IST.
    pub day: String,
    /// The strategy value (`strategy`, else `product`, else `""`), as the row
    /// holds it.
    pub strategy: Value,
    /// The `orderid` value, when the row has the key.
    pub orderid: Option<Value>,
}

/// `row.get(a) or row.get(b) or ...`: the first truthy value, if any.
fn first_truthy<'a>(
    row: crate::brokers::reads::pyvalue::Dict<'a>,
    keys: &[&str],
) -> Option<&'a Value> {
    keys.iter()
        .filter_map(|key| row.get(key))
        .find(|v| truth(v))
}

fn as_type_error(raise: Raise) -> Raise {
    if raise == Raise::ObjectText {
        Raise::Type
    } else {
        raise
    }
}

/// Reads one tradebook row as the journal's import did, with `now` the
/// current IST time.
///
/// # Errors
///
/// The exception Python let through: [`Raise::Overflow`] for an infinite
/// quantity, an int price past the float range or a timestamp past `time_t`.
pub fn read_row(row: &Value, now: PyDateTime) -> Result<Result<ImportRow, Skip>, Raise> {
    let Py::Dict(dict) = view(row) else {
        return Ok(Err(Skip::NotObject));
    };
    let read = || -> Result<(String, String, String, String, f64), Raise> {
        let text_or = |keys: &[&str], default: &str| -> Result<String, Raise> {
            first_truthy(dict, keys).map_or_else(|| Ok(default.to_owned()), pytext::text)
        };
        let symbol = text_or(&["symbol"], "")?;
        let exchange = text_or(&["exchange"], "NSE")?;
        let side = pytext::upper(&text_or(&["action", "side"], "BUY")?);
        let quantity = match first_truthy(dict, &["quantity", "qty"]) {
            Some(value) => pytext::int(value)?,
            None => "0".to_owned(),
        };
        let price = match first_truthy(dict, &["price", "trade_price"]) {
            Some(value) => pytext::float(value)?,
            None => 0.0,
        };
        Ok((symbol, exchange, side, quantity, price))
    };
    let (symbol, exchange, side, quantity, price) = match read().map_err(as_type_error) {
        Ok(fields) => fields,
        Err(Raise::Type | Raise::Value) => return Ok(Err(Skip::Malformed)),
        Err(other) => return Err(other),
    };

    let entry_time = match first_truthy(dict, &["timestamp", "time", "order_time"]) {
        None => None,
        Some(raw) => Some(read_time(raw, now)?),
    };

    #[allow(clippy::float_cmp)] // Python's `price == 0.0`
    let zero_price = price == 0.0;
    if symbol.is_empty() || pytext::int_is_zero(&quantity) || zero_price {
        return Ok(Err(Skip::Invalid));
    }
    let day = entry_time.unwrap_or(now).date_text();
    let strategy = first_truthy(dict, &["strategy", "product"])
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    Ok(Ok(ImportRow {
        symbol,
        exchange,
        side,
        quantity,
        price,
        entry_time,
        day,
        strategy,
        orderid: dict.get("orderid").cloned(),
    }))
}

fn read_time(raw: &Value, now: PyDateTime) -> Result<PyDateTime, Raise> {
    let stamp = match view(raw) {
        Py::Bool(b) => Some(isotime::from_timestamp_ist(Timestamp::Int(if b {
            "1"
        } else {
            "0"
        }))),
        Py::Int(..) => match pytext::int_value(raw) {
            Some(text) => Some(isotime::from_timestamp_ist(Timestamp::Int(&text))),
            None => Some(Err(Raise::Overflow)),
        },
        Py::Float(f) => Some(isotime::from_timestamp_ist(Timestamp::Float(f))),
        _ => None,
    };
    match stamp {
        Some(Ok(time)) => Ok(time),
        Some(Err(Raise::Value | Raise::Os)) => Ok(now),
        Some(Err(other)) => Err(other),
        None => Ok(pytext::text(raw)
            .ok()
            .and_then(|text| isotime::fromisoformat(&text))
            .unwrap_or(now)),
    }
}

/// Whether an entry already in the journal (its quantity as decimal text
/// and its entry price) matches an imported row: the same quantity and a
/// price within 0.001.
#[must_use]
pub fn is_duplicate(existing: &[(String, f64)], quantity: &str, price: f64) -> bool {
    existing
        .iter()
        .any(|(q, p)| q == quantity && (p - price).abs() < 0.001)
}
