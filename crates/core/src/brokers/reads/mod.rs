//! What the broker read ports share: Python values as tagged JSON, Python's
//! decimal arithmetic and text tests, and the read error.
//!
//! The gateway's account reads (`dhan_reads`, `kotakneo_reads`,
//! `upstox_reads`, `groww_reads`, `indmoney_reads`, `delta_reads`) normalise
//! Python objects, not JSON text, and must answer as the Python reads did for
//! every input, broken ones included. So a record crosses as a `serde_json`
//! value standing for a Python value. An object with the key `"$py"` is a tag:
//!
//! - `{"$py": "float", "value": "nan" | "inf" | "-inf"}`: a float that is not finite;
//! - `{"$py": "int", "value": "<digits>"}`: an int beyond 64 bits; without
//!   `value`, an int whose decimal text Python refuses to write;
//! - `{"$py": "str", ...}`: text holding an unpaired surrogate;
//! - `{"$py": "dict", "items": [[key, value], ...]}`: a dict with a key that
//!   is not text, or whose keys are not in sorted order, kept in its order;
//! - `{"$py": "foreign", ...}`: any other object, which no read looks inside.
//!
//! A real key spelt `$py` followed by any number of `$` crosses with one more
//! `$` (keys inside a `dict` tag's `items` cross as they are). Tags may carry
//! an `id` that the Python side uses to give back the very object; the reads
//! copy a tag they pass through unchanged. `flinttrade_native.tagged` writes
//! and reads this form.
//!
//! Numbers follow Python's `decimal.Decimal` in its default context (28
//! digits, half-even, an overflow raised), whose exponent range and text
//! forms are wider than `rust_decimal`'s.

pub(crate) mod pydecimal;
pub(crate) mod pyvalue;
pub(crate) mod unicode;

use serde_json::{Value, json};

use super::BrokerMapError;

/// Why a broker record could not be read.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadError {
    /// The answer is malformed (`broker_read_response_invalid`).
    Invalid,
    /// A broker value the mapping does not know; carries the mapping's code.
    Refused(BrokerMapError),
    /// A sum passed the decimal context's exponent range (`decimal_overflow`).
    Overflow,
    /// An int too long for Python to write as decimal text
    /// (`int_text_limit`); carries the int tag's `id`.
    IntText(Value),
    /// A whole number the read made that is too long for Python to write as
    /// decimal text (`int_text_limit`); carries its digit count.
    NewIntText(usize),
    /// Text with an unpaired surrogate that Python encodes as UTF-8
    /// (`utf8_text`); carries the str tag's `id`.
    Utf8(Value),
    /// An int too large for a float (`float_overflow`): `{"id": n}` for an int
    /// tag with an `id`, else `{"int": "<digits>"}`.
    FloatOverflow(Value),
    /// A whole number with more digits than a read builds (`memory_error`).
    Memory,
    /// A record without the `get` Python calls on it (`no_attribute`).
    NoAttribute,
    /// The broker's envelope says the call failed (`api_error`); the Python
    /// side writes its error text from the answer itself.
    ApiError,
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
            Self::IntText(_) | Self::NewIntText(_) => "int_text_limit",
            Self::Utf8(_) => "utf8_text",
            Self::FloatOverflow(_) => "float_overflow",
            Self::Memory => "memory_error",
            Self::NoAttribute => "no_attribute",
            Self::ApiError => "api_error",
            Self::Rejection { .. } => "dhan_api_rejection",
        }
    }
}

/// A Python dict built key by key, which keeps the order keys were first set
/// in, as a Python dict does. It answers as a `dict` tag.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PyDict(Vec<(String, Value)>);

impl PyDict {
    pub(crate) const fn new() -> Self {
        Self(Vec::new())
    }

    /// `d[key] = value`: a key already set keeps its place.
    pub(crate) fn set(&mut self, key: &str, value: Value) {
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find_map(|(name, value)| (name == key).then_some(value))
    }

    /// The dict as tagged JSON: `{"$py": "dict", "items": [[key, value], ...]}`.
    pub(crate) fn into_value(self) -> Value {
        let items: Vec<Value> = self
            .0
            .into_iter()
            .map(|(key, value)| json!([key, value]))
            .collect();
        json!({ "$py": "dict", "items": items })
    }
}
