//! Shared rules for the JSON contracts in [`crate::chart`] and [`crate::link`].
//!
//! Those modules describe payloads that cross a boundary as JSON: the chart
//! data the backend serves and stores, and the link-bus contexts the terminal
//! passes between panels. Everything here is about reading and writing them
//! the same way on every side:
//!
//! - **Stable fault codes.** A payload that does not fit its contract fails
//!   closed with a [`Fault`] code, never with prose meant for a person.
//! - **Prices as JSON numbers.** Today's payloads carry prices as plain JSON
//!   numbers, so [`price`] reads them into [`Decimal`] through the shortest
//!   decimal text of the number (no binary float noise) and writes them back
//!   as numbers: an integer when the value is whole, as JavaScript does.
//! - **Times as Unix seconds.** Chart times are whole seconds since the Unix
//!   epoch, an instant that does not depend on any time zone. The chart shows
//!   them on the IST wall clock through [`crate::ist`]. They must fall in
//!   2000 to 2100, like the data module's epochs.

use std::str::FromStr;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::de::{self, DeserializeOwned};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ist::IstDateTime;

/// The first second a chart time may hold: 2000-01-01T00:00:00Z.
pub const MIN_TIME: i64 = 946_684_800;
/// One past the last second a chart time may hold: 2100-01-01T00:00:00Z.
pub const MAX_TIME: i64 = 4_102_444_800;

macro_rules! faults {
    ($( $(#[$vmeta:meta])* $variant:ident => $code:literal ),+ $(,)?) => {
        /// Why a payload does not fit its contract, as a stable code.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Fault {
            $( $(#[$vmeta])* #[serde(rename = $code)] $variant ),+
        }

        impl Fault {
            /// Every fault, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code for this fault.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            /// Parses a code exactly as [`Self::code`] writes it.
            #[must_use]
            pub fn from_code(code: &str) -> Option<Self> {
                match code {
                    $($code => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

faults! {
    /// The text is not JSON.
    InvalidJson => "invalid_json",
    /// A field is missing or has the wrong JSON type.
    InvalidShape => "invalid_shape",
    /// A price or quantity is outside what a decimal can hold.
    NumberOutOfRange => "number_out_of_range",
    /// A time is not whole Unix seconds in 2000 to 2100.
    TimeOutOfRange => "time_out_of_range",
    /// Times that must ascend do not.
    TimesNotAscending => "times_not_ascending",
    /// A bar's high and low do not contain its open and close.
    BarRange => "bar_range",
    /// The drawing kind is not one FlintTrade knows.
    UnknownDrawingKind => "unknown_drawing_kind",
    /// The saved-drawing format version is not one this build reads.
    UnsupportedVersion => "unsupported_version",
    /// A colour is not `#rrggbb` hex.
    InvalidColour => "invalid_colour",
    /// A line width is not 1 to 4.
    InvalidLineWidth => "invalid_line_width",
    /// A line style code is unknown.
    UnknownLineStyle => "unknown_line_style",
    /// An identifier is empty.
    EmptyId => "empty_id",
    /// A drawing has the wrong number of anchor points.
    PointCount => "point_count",
    /// A position drawing's entry does not sit between its target and stop.
    PositionOrder => "position_order",
    /// A visible range does not run forwards.
    RangeOrder => "range_order",
    /// An indicator sub-series name is unknown.
    UnknownSeriesRole => "unknown_series_role",
    /// An indicator's sub-series have different lengths.
    SeriesLength => "series_length",
    /// The exchange code is unknown.
    UnknownExchange => "unknown_exchange",
    /// The link channel is unknown.
    UnknownChannel => "unknown_channel",
    /// The link context type is unknown.
    UnknownContextType => "unknown_context_type",
    /// The link intent is unknown.
    UnknownIntent => "unknown_intent",
    /// An instrument context has no usable ticker or exchange.
    NoInstrument => "no_instrument",
}

/// Declares a code enum for a contract field: an unknown code fails closed
/// with the given [`Fault`].
macro_rules! contract_codes {
    (
        $(#[$meta:meta])*
        $name:ident, $fault:ident {
            $( $(#[$vmeta:meta])* $variant:ident => $code:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $( $(#[$vmeta])* $variant ),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code for this value.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            /// Parses a code exactly as [`Self::code`] writes it.
            #[must_use]
            pub fn from_code(code: &str) -> Option<Self> {
                match code {
                    $($code => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.code())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let code = <String as serde::Deserialize>::deserialize(deserializer)?;
                Self::from_code(&code).ok_or_else(|| {
                    $crate::contract::fault_error($crate::contract::Fault::$fault, code)
                })
            }
        }
    };
}

/// A payload that does not fit its contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractError {
    /// The stable code.
    pub fault: Fault,
    /// Where in the payload, for logs: a JSON path such as `drawings[2].p1`.
    pub at: String,
}

impl ContractError {
    /// A fault at `at`.
    #[must_use]
    pub fn new(fault: Fault, at: impl Into<String>) -> Self {
        Self {
            fault,
            at: at.into(),
        }
    }
}

impl std::error::Error for ContractError {}

impl std::fmt::Display for ContractError {
    // A diagnostic for logs and errors, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at {}", self.fault.code(), self.at)
    }
}

/// A serde error that carries a fault code, so [`parse`] can recover it.
pub(crate) fn fault_error<E: de::Error>(fault: Fault, detail: impl std::fmt::Display) -> E {
    E::custom(format_args!("{}: {detail}", fault.code()))
}

fn fault_of(error: &serde_json::Error) -> Fault {
    match error.classify() {
        serde_json::error::Category::Syntax | serde_json::error::Category::Eof => {
            Fault::InvalidJson
        }
        _ => {
            let text = error.to_string();
            text.split_once(':')
                .and_then(|(code, _)| Fault::from_code(code))
                .unwrap_or(Fault::InvalidShape)
        }
    }
}

/// Converts a serde error into a [`ContractError`] that keeps its fault code.
#[must_use]
pub fn from_serde(error: &serde_json::Error) -> ContractError {
    let at = if error.line() == 0 {
        String::new()
    } else {
        format!("line {} column {}", error.line(), error.column())
    };
    ContractError::new(fault_of(error), at)
}

/// Reads a contract from JSON text.
///
/// # Errors
///
/// A [`ContractError`] with the fault code when the text does not fit.
pub fn parse<T: DeserializeOwned>(text: &str) -> Result<T, ContractError> {
    serde_json::from_str(text).map_err(|error| from_serde(&error))
}

/// Reads a contract from a JSON value.
///
/// # Errors
///
/// A [`ContractError`] with the fault code when the value does not fit.
pub fn from_value<T: DeserializeOwned>(value: serde_json::Value) -> Result<T, ContractError> {
    serde_json::from_value(value).map_err(|error| from_serde(&error))
}

/// Writes a contract as compact JSON text.
#[must_use]
pub fn to_json<T: Serialize>(value: &T) -> String {
    // Every contract type serialises to a JSON object, array or scalar
    // without maps keyed by non-strings, so this cannot fail.
    serde_json::to_string(value).unwrap_or_default()
}

/// Reads a JSON number as a decimal, through its shortest decimal text.
///
/// # Errors
///
/// [`Fault::NumberOutOfRange`] when the number is not finite or does not fit
/// a [`Decimal`].
pub fn decimal_from_f64(value: f64) -> Result<Decimal, Fault> {
    if !value.is_finite() {
        return Err(Fault::NumberOutOfRange);
    }
    // `{}` prints the shortest text that reads back as the same f64, with
    // no exponent, so 0.1 stays 0.1.
    let text = format!("{value}");
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .map_err(|_| Fault::NumberOutOfRange)
}

/// Whether `seconds` is a chart time this crate accepts.
#[must_use]
pub const fn time_in_range(seconds: i64) -> bool {
    seconds >= MIN_TIME && seconds < MAX_TIME
}

/// A chart time as an IST moment.
#[must_use]
pub fn time_to_ist(seconds: i64) -> Option<IstDateTime> {
    seconds
        .checked_mul(1000)
        .and_then(IstDateTime::from_unix_millis)
}

/// Serde for a [`Decimal`] carried as a JSON number.
pub mod price {
    use super::{
        Decimal, Deserializer, Serializer, ToPrimitive, de, decimal_from_f64, fault_error,
    };

    /// Writes the decimal as a JSON number: an integer when it is whole.
    ///
    /// # Errors
    ///
    /// Only the serializer's own errors.
    pub fn serialize<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
        if value.is_integer()
            && let Some(whole) = value.to_i64()
        {
            return serializer.serialize_i64(whole);
        }
        serializer.serialize_f64(value.to_f64().unwrap_or(f64::NAN))
    }

    /// Reads a JSON number into a decimal.
    ///
    /// # Errors
    ///
    /// When the value is not a number or does not fit a decimal.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
        deserializer.deserialize_any(Visitor)
    }

    struct Visitor;

    impl de::Visitor<'_> for Visitor {
        type Value = Decimal;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON number")
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Decimal, E> {
            Ok(Decimal::from(v))
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Decimal, E> {
            Ok(Decimal::from(v))
        }

        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Decimal, E> {
            decimal_from_f64(v).map_err(|fault| fault_error(fault, v))
        }
    }
}

/// Serde for an optional [`Decimal`] carried as a JSON number or `null`.
pub mod price_opt {
    use super::{Decimal, Deserialize, Deserializer, Serializer, price};

    /// Writes `null` for `None`, otherwise a number.
    ///
    /// # Errors
    ///
    /// Only the serializer's own errors.
    pub fn serialize<S: Serializer>(
        value: &Option<Decimal>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => price::serialize(value, serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Reads `null` as `None`, otherwise a number.
    ///
    /// # Errors
    ///
    /// When the value is neither `null` nor a number that fits.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Decimal>, D::Error> {
        #[derive(Deserialize)]
        struct Wrap(#[serde(with = "price")] Decimal);
        Ok(Option::<Wrap>::deserialize(deserializer)?.map(|Wrap(value)| value))
    }
}

/// Serde for a field that may be absent, `null` or a number.
///
/// Use with `#[serde(default, skip_serializing_if = "Option::is_none")]`:
/// `None` is an absent field, `Some(None)` is `null`.
pub mod price_nullable {
    use super::{Decimal, Deserializer, Serializer, price_opt};

    /// Writes `null` or a number; an absent field is skipped by the caller.
    ///
    /// # Errors
    ///
    /// Only the serializer's own errors.
    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(
        value: &Option<Option<Decimal>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        price_opt::serialize(&value.flatten(), serializer)
    }

    /// Reads a present field: `null` or a number.
    ///
    /// # Errors
    ///
    /// When the value is neither `null` nor a number that fits.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<Decimal>>, D::Error> {
        price_opt::deserialize(deserializer).map(Some)
    }
}

/// Serde for a chart time: whole Unix seconds, as a JSON integer.
pub mod seconds {
    use super::{Deserialize, Deserializer, Fault, Serializer, fault_error};

    /// Writes the seconds as a JSON integer.
    ///
    /// # Errors
    ///
    /// Only the serializer's own errors.
    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(value: &i64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(*value)
    }

    /// Reads a JSON integer as seconds.
    ///
    /// # Errors
    ///
    /// [`Fault::TimeOutOfRange`] for anything that is not a whole number of
    /// seconds, such as a fraction, text or a business-day object.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        value
            .as_i64()
            .ok_or_else(|| fault_error(Fault::TimeOutOfRange, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fault_codes_round_trip_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for &fault in Fault::ALL {
            assert!(seen.insert(fault.code()));
            assert_eq!(Fault::from_code(fault.code()), Some(fault));
        }
    }

    #[test]
    fn decimals_read_through_their_shortest_text() {
        assert_eq!(
            decimal_from_f64(0.1).unwrap(),
            Decimal::from_str("0.1").unwrap()
        );
        assert_eq!(
            decimal_from_f64(24_014.78).unwrap(),
            Decimal::from_str("24014.78").unwrap()
        );
        assert_eq!(decimal_from_f64(f64::NAN), Err(Fault::NumberOutOfRange));
        assert_eq!(decimal_from_f64(1e300), Err(Fault::NumberOutOfRange));
    }

    #[test]
    fn whole_prices_write_as_integers() {
        #[derive(Serialize, Deserialize)]
        struct P(#[serde(with = "price")] Decimal);
        let whole: P = parse("24000.0").unwrap();
        assert_eq!(to_json(&whole), "24000");
        let part: P = parse("24014.78").unwrap();
        assert_eq!(to_json(&part), "24014.78");
        assert_eq!(
            parse::<P>("\"1\"").err().unwrap().fault,
            Fault::InvalidShape
        );
        assert_eq!(
            parse::<P>("1e300").err().unwrap().fault,
            Fault::NumberOutOfRange
        );
        assert_eq!(parse::<P>("1x").err().unwrap().fault, Fault::InvalidJson);
    }

    #[test]
    fn times_are_whole_seconds() {
        #[derive(Deserialize)]
        struct T(#[serde(with = "seconds")] i64);
        assert_eq!(parse::<T>("1711900000").unwrap().0, 1_711_900_000);
        for bad in ["1711900000.5", "\"2026-01-01\"", "{\"year\":2026}"] {
            assert_eq!(parse::<T>(bad).err().unwrap().fault, Fault::TimeOutOfRange);
        }
        assert!(time_in_range(1_711_900_000));
        assert!(!time_in_range(1_711_900_000_000));
        let ist = time_to_ist(1_711_900_000).unwrap();
        assert_eq!(ist.unix_millis(), 1_711_900_000_000);
    }
}
