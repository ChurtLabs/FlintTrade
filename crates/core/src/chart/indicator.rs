//! Indicator series for the chart: the compute route's request and answer.
//!
//! The terminal posts its bars and the indicator names it wants
//! ([`ComputeRequest`]); the route answers one [`IndicatorOutput`] per name.
//! Each output is one value per bar, aligned by index with the request's
//! bars, with `null` ([`None`]) for a gap where the indicator has too little
//! history. A multi-line indicator answers named sub-series
//! ([`SeriesRole`]); [`IndicatorOutput::plots`] says how the chart draws
//! each one: a line, a histogram, a band edge or an on/off flag.
//!
//! Values are `f64`: they are statistics computed in floating point and
//! drawn, never traded.

use std::collections::BTreeMap;

use serde::de::{self, Deserializer};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use crate::chart::bar::IndicatorBar;
use crate::contract::{ContractError, Fault, fault_error};

/// The most bars the compute route takes in one request.
pub const MAX_BARS: usize = 2000;

/// What the terminal posts to the compute route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputeRequest {
    /// The bars, oldest first.
    pub bars: Vec<IndicatorBar>,
    /// Indicator names, such as `ema_20`, `macd` or `bollinger_bands_20`.
    pub indicators: Vec<String>,
}

/// The compute route's answer: one output per requested name.
pub type ComputeResponse = BTreeMap<String, IndicatorOutput>;

macro_rules! roles {
    ($( $(#[$vmeta:meta])* $variant:ident => $code:literal, $style:ident ),+ $(,)?) => {
        /// The name of one sub-series of a multi-line indicator.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum SeriesRole {
            $( $(#[$vmeta])* $variant ),+
        }

        impl SeriesRole {
            /// Every role, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code, as the compute route names the sub-series.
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

            /// How the chart draws this sub-series.
            #[must_use]
            pub const fn style(self) -> PlotStyle {
                match self { $(Self::$variant => PlotStyle::$style),+ }
            }
        }
    };
}

roles! {
    /// The main line (MACD, KST).
    Line => "line", Line,
    /// A signal line.
    Signal => "signal", Line,
    /// A histogram (MACD).
    Histogram => "histogram", Histogram,
    /// The upper edge of a band.
    Upper => "upper", BandUpper,
    /// The middle of a band.
    Middle => "middle", Line,
    /// The lower edge of a band.
    Lower => "lower", BandLower,
    /// Supertrend while the trend is up.
    Up => "up", Line,
    /// Supertrend while the trend is down.
    Down => "down", Line,
    /// Stochastic %K.
    K => "k", Line,
    /// Stochastic %D.
    D => "d", Line,
    /// Squeeze momentum, drawn as a histogram.
    Momentum => "momentum", Histogram,
    /// Whether the squeeze is on, one flag per bar.
    SqueezeOn => "squeeze_on", Flags,
    /// Vortex VI+.
    Plus => "plus", Line,
    /// Vortex VI-.
    Minus => "minus", Line,
    /// The Fisher transform line.
    Fisher => "fisher", Line,
    /// Chandelier exit for longs.
    Long => "long", Line,
    /// Chandelier exit for shorts.
    Short => "short", Line,
}

impl Serialize for SeriesRole {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for SeriesRole {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::from_code(&code).ok_or_else(|| fault_error(Fault::UnknownSeriesRole, code))
    }
}

/// How the chart draws a series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlotStyle {
    /// A line.
    #[serde(rename = "line")]
    Line,
    /// A histogram from zero.
    #[serde(rename = "histogram")]
    Histogram,
    /// The upper edge of a filled band.
    #[serde(rename = "band_upper")]
    BandUpper,
    /// The lower edge of a filled band.
    #[serde(rename = "band_lower")]
    BandLower,
    /// An on/off state per bar.
    #[serde(rename = "flags")]
    Flags,
}

impl PlotStyle {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Histogram => "histogram",
            Self::BandUpper => "band_upper",
            Self::BandLower => "band_lower",
            Self::Flags => "flags",
        }
    }
}

/// One sub-series of a multi-line indicator.
#[derive(Debug, Clone, PartialEq)]
pub enum SubSeries {
    /// Values with gaps.
    Values(Vec<Option<f64>>),
    /// One flag per bar.
    Flags(Vec<bool>),
}

impl SubSeries {
    /// How many bars it covers.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Values(values) => values.len(),
            Self::Flags(flags) => flags.len(),
        }
    }

    /// Whether it covers no bars.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What the route answers for one indicator name.
#[derive(Debug, Clone, PartialEq)]
pub enum IndicatorOutput {
    /// One series of values with gaps.
    Values(Vec<Option<f64>>),
    /// Named sub-series.
    Lines(BTreeMap<SeriesRole, SubSeries>),
    /// The route could not compute it. The message is the route's diagnostic
    /// text, kept so the payload round-trips; [`Self::error_code`] gives the
    /// stable code.
    Error(String),
}

/// A stable code for an indicator the route could not compute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IndicatorErrorCode {
    /// The name is not one the route knows.
    #[serde(rename = "unknown_indicator")]
    UnknownIndicator,
    /// The name was not a string.
    #[serde(rename = "invalid_name")]
    InvalidName,
    /// The calculation failed.
    #[serde(rename = "calculation_failed")]
    CalculationFailed,
}

impl IndicatorErrorCode {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnknownIndicator => "unknown_indicator",
            Self::InvalidName => "invalid_name",
            Self::CalculationFailed => "calculation_failed",
        }
    }
}

/// One series ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Plot<'a> {
    /// Which sub-series, or `None` for a single-series indicator.
    pub role: Option<SeriesRole>,
    /// How to draw it.
    pub style: PlotStyle,
    /// The values.
    pub series: PlotSeries<'a>,
}

/// The values of a [`Plot`].
#[derive(Debug, Clone, PartialEq)]
pub enum PlotSeries<'a> {
    /// Values with gaps.
    Values(&'a [Option<f64>]),
    /// One flag per bar.
    Flags(&'a [bool]),
}

impl IndicatorOutput {
    /// The stable code when the route could not compute the indicator.
    ///
    /// Unrecognised diagnostics count as a failed calculation, so a new
    /// message never passes as data.
    #[must_use]
    pub fn error_code(&self) -> Option<IndicatorErrorCode> {
        let Self::Error(message) = self else {
            return None;
        };
        Some(if message.starts_with("unknown indicator") {
            IndicatorErrorCode::UnknownIndicator
        } else if message.starts_with("indicator name must be") {
            IndicatorErrorCode::InvalidName
        } else {
            IndicatorErrorCode::CalculationFailed
        })
    }

    /// How many bars it covers, or `None` for an error.
    #[must_use]
    pub fn bar_count(&self) -> Option<usize> {
        match self {
            Self::Values(values) => Some(values.len()),
            Self::Lines(lines) => Some(lines.values().map(SubSeries::len).max().unwrap_or(0)),
            Self::Error(_) => None,
        }
    }

    /// The series to draw, in role order. An error draws nothing.
    #[must_use]
    pub fn plots(&self) -> Vec<Plot<'_>> {
        match self {
            Self::Values(values) => vec![Plot {
                role: None,
                style: PlotStyle::Line,
                series: PlotSeries::Values(values),
            }],
            Self::Lines(lines) => lines
                .iter()
                .map(|(&role, sub)| Plot {
                    role: Some(role),
                    style: role.style(),
                    series: match sub {
                        SubSeries::Values(values) => PlotSeries::Values(values),
                        SubSeries::Flags(flags) => PlotSeries::Flags(flags),
                    },
                })
                .collect(),
            Self::Error(_) => Vec::new(),
        }
    }

    /// Checks the output covers `bars` bars, every sub-series alike, and
    /// every value is finite.
    ///
    /// # Errors
    ///
    /// [`Fault::SeriesLength`] or [`Fault::NumberOutOfRange`].
    pub fn validate(&self, bars: usize) -> Result<(), Fault> {
        let finite = |values: &[Option<f64>]| values.iter().flatten().all(|v| v.is_finite());
        match self {
            Self::Values(values) => {
                if values.len() != bars {
                    return Err(Fault::SeriesLength);
                }
                if !finite(values) {
                    return Err(Fault::NumberOutOfRange);
                }
            }
            Self::Lines(lines) => {
                for sub in lines.values() {
                    if sub.len() != bars {
                        return Err(Fault::SeriesLength);
                    }
                    if let SubSeries::Values(values) = sub
                        && !finite(values)
                    {
                        return Err(Fault::NumberOutOfRange);
                    }
                }
            }
            Self::Error(_) => {}
        }
        Ok(())
    }
}

/// Checks every output in a response covers the request's bars.
///
/// # Errors
///
/// The first fault, with the indicator's name.
pub fn validate_response(
    request: &ComputeRequest,
    response: &ComputeResponse,
) -> Result<(), ContractError> {
    if request.bars.len() > MAX_BARS {
        return Err(ContractError::new(Fault::SeriesLength, "bars"));
    }
    for (name, output) in response {
        output
            .validate(request.bars.len())
            .map_err(|fault| ContractError::new(fault, name.clone()))?;
    }
    Ok(())
}

fn values_from(items: Vec<serde_json::Value>, at: &str) -> Result<Vec<Option<f64>>, String> {
    items
        .into_iter()
        .map(|item| match item {
            serde_json::Value::Null => Ok(None),
            serde_json::Value::Number(number) => number
                .as_f64()
                .filter(|v| v.is_finite())
                .map(Some)
                .ok_or_else(|| at.to_owned()),
            _ => Err(at.to_owned()),
        })
        .collect()
}

fn sub_series_from(items: Vec<serde_json::Value>, at: &str) -> Result<SubSeries, String> {
    if !items.is_empty() && items.iter().all(serde_json::Value::is_boolean) {
        return Ok(SubSeries::Flags(
            items
                .iter()
                .filter_map(serde_json::Value::as_bool)
                .collect(),
        ));
    }
    values_from(items, at).map(SubSeries::Values)
}

impl<'de> Deserialize<'de> for IndicatorOutput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde_json::Value;
        let shape = |at: String| fault_error::<D::Error>(Fault::InvalidShape, at);
        match Value::deserialize(deserializer)? {
            Value::Array(items) => values_from(items, "values")
                .map(Self::Values)
                .map_err(shape),
            Value::Object(map) => {
                if map.len() == 1
                    && let Some(Value::String(message)) = map.get("error")
                {
                    return Ok(Self::Error(message.clone()));
                }
                let mut lines = BTreeMap::new();
                for (key, value) in map {
                    let role = SeriesRole::from_code(&key)
                        .ok_or_else(|| fault_error::<D::Error>(Fault::UnknownSeriesRole, &key))?;
                    let Value::Array(items) = value else {
                        return Err(shape(key));
                    };
                    lines.insert(role, sub_series_from(items, &key).map_err(shape)?);
                }
                Ok(Self::Lines(lines))
            }
            other => Err(de::Error::invalid_type(
                de::Unexpected::Other(match other {
                    Value::Null => "null",
                    Value::Bool(_) => "a boolean",
                    Value::Number(_) => "a number",
                    _ => "a string",
                }),
                &"an array or an object",
            )),
        }
    }
}

impl Serialize for SubSeries {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Values(values) => values.serialize(serializer),
            Self::Flags(flags) => flags.serialize(serializer),
        }
    }
}

impl Serialize for IndicatorOutput {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Values(values) => values.serialize(serializer),
            Self::Lines(lines) => {
                // By code, as the route's JSON sorts its keys.
                let mut entries: Vec<_> = lines.iter().collect();
                entries.sort_by_key(|(role, _)| role.code());
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (role, sub) in entries {
                    map.serialize_entry(role.code(), sub)?;
                }
                map.end()
            }
            Self::Error(message) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("error", message)?;
                map.end()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{parse, to_json};

    #[test]
    fn roles_round_trip_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for &role in SeriesRole::ALL {
            assert!(seen.insert(role.code()));
            assert_eq!(SeriesRole::from_code(role.code()), Some(role));
        }
    }

    #[test]
    fn outputs_round_trip() {
        let text = r#"{"a":[null,1.5,2.0],"b":{"histogram":[null,0.25],"line":[1.0,2.0]},"c":{"momentum":[1.0],"squeeze_on":[true]},"d":{"error":"unknown indicator: 'x'"}}"#;
        let response: ComputeResponse = parse(text).unwrap();
        assert_eq!(to_json(&response), text);
        assert_eq!(
            response["d"].error_code(),
            Some(IndicatorErrorCode::UnknownIndicator)
        );
        let plots = response["c"].plots();
        assert_eq!(plots[0].style, PlotStyle::Histogram);
        assert_eq!(plots[1].style, PlotStyle::Flags);
    }

    #[test]
    fn unknown_roles_fail_closed() {
        let err = parse::<ComputeResponse>(r#"{"a":{"wobble":[1.0]}}"#).unwrap_err();
        assert_eq!(err.fault, Fault::UnknownSeriesRole);
        let err = parse::<ComputeResponse>(r#"{"a":[1.0,"x"]}"#).unwrap_err();
        assert_eq!(err.fault, Fault::InvalidShape);
    }

    #[test]
    fn lengths_must_match_the_bars() {
        let output: IndicatorOutput = parse(r#"{"upper":[1.0,2.0],"lower":[1.0]}"#).unwrap();
        assert_eq!(output.validate(2), Err(Fault::SeriesLength));
        let output: IndicatorOutput = parse("[null,1.0]").unwrap();
        assert_eq!(output.validate(2), Ok(()));
    }
}
