//! Candle series as the chart draws them.
//!
//! Two shapes cross the wire today, the same candle with a different name
//! for its time:
//!
//! - [`Bar`] (`timestamp`): the history the terminal draws (`OHLCVBar`) and
//!   the futures candles the OI profile serves (`FuturesOHLCV`, which adds
//!   `oi`).
//! - [`IndicatorBar`] (`time`): the bars the terminal posts to the indicator
//!   compute route, and the sample candles the analysis routes build.
//!
//! Times are whole Unix seconds (see [`crate::contract`]). The chart labels
//! a bar by its open.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::contract::{ContractError, Fault, price, price_opt, seconds, time_in_range};

/// One candle, timed by `timestamp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bar {
    /// The bar's open, in Unix seconds.
    #[serde(with = "seconds")]
    pub timestamp: i64,
    /// Open price.
    #[serde(with = "price")]
    pub open: Decimal,
    /// High price.
    #[serde(with = "price")]
    pub high: Decimal,
    /// Low price.
    #[serde(with = "price")]
    pub low: Decimal,
    /// Close price.
    #[serde(with = "price")]
    pub close: Decimal,
    /// Volume traded, when the source gives it.
    #[serde(default, with = "price_opt", skip_serializing_if = "Option::is_none")]
    pub volume: Option<Decimal>,
    /// Open interest at the bar, for derivatives.
    #[serde(default, with = "price_opt", skip_serializing_if = "Option::is_none")]
    pub oi: Option<Decimal>,
}

/// One candle, timed by `time`, as the indicator compute route takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndicatorBar {
    /// The bar's open, in Unix seconds.
    #[serde(with = "seconds")]
    pub time: i64,
    /// Open price.
    #[serde(with = "price")]
    pub open: Decimal,
    /// High price.
    #[serde(with = "price")]
    pub high: Decimal,
    /// Low price.
    #[serde(with = "price")]
    pub low: Decimal,
    /// Close price.
    #[serde(with = "price")]
    pub close: Decimal,
    /// Volume traded; the route reads a missing volume as zero.
    #[serde(default, with = "price_opt", skip_serializing_if = "Option::is_none")]
    pub volume: Option<Decimal>,
}

impl From<&Bar> for IndicatorBar {
    fn from(bar: &Bar) -> Self {
        Self {
            time: bar.timestamp,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume: bar.volume,
        }
    }
}

/// Checks one candle: a time in range, and a high and low that contain the
/// open and close.
///
/// # Errors
///
/// [`Fault::TimeOutOfRange`] or [`Fault::BarRange`].
pub fn check_bar(
    time: i64,
    open: Decimal,
    high: Decimal,
    low: Decimal,
    close: Decimal,
) -> Result<(), Fault> {
    if !time_in_range(time) {
        return Err(Fault::TimeOutOfRange);
    }
    if low > high || open < low || open > high || close < low || close > high {
        return Err(Fault::BarRange);
    }
    Ok(())
}

/// Checks a series the chart will draw: every bar sound and the times
/// strictly ascending, as the chart's time scale needs.
///
/// # Errors
///
/// The first fault, with the bar's index.
pub fn validate_series(bars: &[Bar]) -> Result<(), ContractError> {
    let mut previous: Option<i64> = None;
    for (index, bar) in bars.iter().enumerate() {
        check_bar(bar.timestamp, bar.open, bar.high, bar.low, bar.close)
            .map_err(|fault| ContractError::new(fault, format!("[{index}]")))?;
        if previous.is_some_and(|before| bar.timestamp <= before) {
            return Err(ContractError::new(
                Fault::TimesNotAscending,
                format!("[{index}]"),
            ));
        }
        previous = Some(bar.timestamp);
    }
    Ok(())
}

/// Checks a series bound for the indicator compute route the same way.
///
/// # Errors
///
/// The first fault, with the bar's index.
pub fn validate_indicator_bars(bars: &[IndicatorBar]) -> Result<(), ContractError> {
    let mut previous: Option<i64> = None;
    for (index, bar) in bars.iter().enumerate() {
        check_bar(bar.time, bar.open, bar.high, bar.low, bar.close)
            .map_err(|fault| ContractError::new(fault, format!("[{index}]")))?;
        if previous.is_some_and(|before| bar.time <= before) {
            return Err(ContractError::new(
                Fault::TimesNotAscending,
                format!("[{index}]"),
            ));
        }
        previous = Some(bar.time);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{parse, to_json};

    #[test]
    fn a_futures_candle_round_trips() {
        let text = r#"{"timestamp":1711900300,"open":24000,"high":24017.73,"low":23997.04,"close":24014.78,"volume":10500,"oi":0}"#;
        let bar: Bar = parse(text).unwrap();
        assert_eq!(to_json(&bar), text);
    }

    #[test]
    fn series_must_ascend_and_contain_open_and_close() {
        let bar = |t: i64, high: i64| Bar {
            timestamp: t,
            open: Decimal::from(100),
            high: Decimal::from(high),
            low: Decimal::from(99),
            close: Decimal::from(100),
            volume: None,
            oi: None,
        };
        assert!(validate_series(&[bar(1_711_900_000, 101), bar(1_711_900_300, 101)]).is_ok());
        let err = validate_series(&[bar(1_711_900_300, 101), bar(1_711_900_300, 101)]).unwrap_err();
        assert_eq!(err.fault, Fault::TimesNotAscending);
        let err = validate_series(&[bar(1_711_900_000, 99)]).unwrap_err();
        assert_eq!(err.fault, Fault::BarRange);
        let err = validate_series(&[bar(17, 101)]).unwrap_err();
        assert_eq!(err.fault, Fault::TimeOutOfRange);
    }
}
