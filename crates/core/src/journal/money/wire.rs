//! Money on the wire, read exactly on arrival.
//!
//! The Python engine sends rupees and prices as JSON numbers, which are
//! binary floats. A field marked `#[serde(with = "...::money::wire")]` reads
//! such a number through its shortest text (the digits Python prints for
//! it, as [`super::exact`] does), so the value a client holds is already an
//! exact [`Decimal`] and nothing downstream sees the float. Decimal text in
//! a JSON string (`"2450.05"`) and whole numbers are read too.
//!
//! A value that is not finite, or too large for a [`Decimal`], is a serde
//! error rather than a silent zero. Digits past a [`Decimal`]'s 28 places
//! (only a float far below a paisa has them) are rounded off.
//!
//! Writing is the other way round: an amount whose nearest float reads back
//! as the same decimal is written as a JSON number, as the engine sent it, so
//! an answer reads and writes back as the same JSON. Any other amount is
//! written as its decimal text in a string, which [`deserialize`] reads.
//!
//! Use [`option`] for an `Option<Decimal>` field; keep `#[serde(default)]`
//! on it so a missing field still reads as `None`.

use std::fmt;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::de::{self, Visitor};
use serde::{Deserializer, Serializer};

/// Reads an amount: a JSON number (through its shortest text) or decimal
/// text in a string.
///
/// # Errors
///
/// When the value is not a finite number that fits a [`Decimal`].
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
    deserializer.deserialize_any(AmountVisitor)
}

/// Writes an amount as a JSON number when its float reads back exactly,
/// else as decimal text.
///
/// # Errors
///
/// The serializer's own.
pub fn serialize<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
    let float = super::to_f64(*value);
    if float.is_finite() && super::exact(float) == Some(*value) {
        serializer.serialize_f64(float)
    } else {
        serializer.serialize_str(&value.to_string())
    }
}

/// Decimal text as an exact decimal: plain or scientific, rounded past 28
/// places; `None` when it is not a number or does not fit.
fn parse(text: &str) -> Option<Decimal> {
    let text = text.trim();
    if text.contains(['e', 'E']) {
        return Decimal::from_scientific(text).ok();
    }
    Decimal::from_str_exact(text)
        .or_else(|_| Decimal::from_str(text))
        .ok()
}

struct AmountVisitor;

impl<'de> Visitor<'de> for AmountVisitor {
    type Value = Decimal;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an amount: a finite number, or decimal text")
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Decimal, E> {
        Ok(Decimal::from(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Decimal, E> {
        Ok(Decimal::from(value))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Decimal, E> {
        if !value.is_finite() {
            return Err(E::invalid_value(de::Unexpected::Float(value), &self));
        }
        // Rust prints a float's shortest round-trip digits, never in
        // exponent form: the same digits as Python's repr.
        parse(&format!("{value}"))
            .ok_or_else(|| E::invalid_value(de::Unexpected::Float(value), &self))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Decimal, E> {
        parse(value).ok_or_else(|| E::invalid_value(de::Unexpected::Str(value), &self))
    }
}

/// The same, for an `Option<Decimal>`: `null` reads as `None`.
pub mod option {
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// An amount inside an option.
    struct Amount(Decimal);

    impl<'de> Deserialize<'de> for Amount {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            super::deserialize(deserializer).map(Amount)
        }
    }

    impl Serialize for Amount {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            super::serialize(&self.0, serializer)
        }
    }

    /// Reads `null` as `None`, else an amount as [`super::deserialize`] does.
    ///
    /// # Errors
    ///
    /// When the value is neither `null` nor an amount.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Decimal>, D::Error> {
        Ok(Option::<Amount>::deserialize(deserializer)?.map(|amount| amount.0))
    }

    /// Writes `None` as `null`, else as [`super::serialize`] does.
    ///
    /// # Errors
    ///
    /// The serializer's own.
    #[allow(clippy::ref_option)] // serde's `with` passes `&Option<T>`
    pub fn serialize<S: Serializer>(
        value: &Option<Decimal>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.map(Amount).serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Row {
        #[serde(with = "super")]
        price: Decimal,
        #[serde(default, with = "super::option")]
        fees: Option<Decimal>,
    }

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("decimal")
    }

    fn read(value: serde_json::Value) -> Result<Row, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn numbers_read_through_their_shortest_text() {
        let row = read(json!({"price": 0.1, "fees": 42.18})).expect("row");
        assert_eq!(row.price, d("0.1"));
        assert_eq!(row.fees, Some(d("42.18")));
        // From text too, so `float_roundtrip` parsing is what is checked.
        let text: Row = serde_json::from_str(r#"{"price": 1458.7500000000014}"#).expect("row");
        assert_eq!(text.price, d("1458.7500000000014"));
        assert_eq!(text.fees, None);
        let whole = read(json!({"price": 75, "fees": -3})).expect("row");
        assert_eq!((whole.price, whole.fees), (d("75"), Some(d("-3"))));
        let big = read(json!({"price": 1e20})).expect("row");
        assert_eq!(big.price, d("100000000000000000000"));
    }

    #[test]
    fn decimal_text_reads_too() {
        let row = read(json!({"price": "2450.05", "fees": "1.5e1"})).expect("row");
        assert_eq!(row.price, d("2450.05"));
        assert_eq!(row.fees, Some(d("15")));
    }

    #[test]
    fn what_is_not_an_amount_is_refused() {
        assert!(read(json!({"price": "NaN"})).is_err());
        assert!(read(json!({"price": "two"})).is_err());
        assert!(read(json!({"price": 1e300})).is_err());
        assert!(read(json!({"price": true})).is_err());
        assert!(read(json!({})).is_err(), "a required amount stays required");
        assert!(
            read(json!({"price": 1, "fees": null}))
                .expect("row")
                .fees
                .is_none()
        );
        // Past 28 places is rounded off, not refused.
        assert_eq!(
            read(json!({"price": 1e-30})).expect("row").price,
            Decimal::ZERO
        );
    }

    #[test]
    fn amounts_write_back_as_they_came() {
        for value in [
            json!({"price": 1_000_000.0, "fees": null}),
            json!({"price": 1458.7500000000014, "fees": 0.0}),
            json!({"price": -618.75, "fees": 26.09}),
        ] {
            let row = read(value.clone()).expect("row");
            assert_eq!(serde_json::to_value(&row).expect("write"), value);
        }
        // An amount no float holds exactly goes out as text, and reads back.
        let row = Row {
            price: d("0.1000000000000000000000000001"),
            fees: None,
        };
        let written = serde_json::to_value(&row).expect("write");
        assert_eq!(written["price"], json!("0.1000000000000000000000000001"));
        assert_eq!(read(written).expect("row"), row);
    }
}
