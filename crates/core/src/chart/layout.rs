//! Saved chart state: the view a chart reopens at, and the preferences the
//! backend stores per user.
//!
//! - [`ViewState`] is what the terminal saves when a chart moves: the
//!   instrument, the interval and the bars in view. Its storage key carries
//!   the format version (`flinttrade:chart:view-state:v1`).
//! - [`Preferences`] is what `/api/v1/chart` answers: a theme, named
//!   indicator sets and named layouts. The backend stores their contents as
//!   JSON objects it does not read, so they stay opaque here too.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::codes::Exchange;
use crate::contract::{ContractError, Fault, fault_error};

/// The storage key the terminal keeps [`ViewState`] under.
pub const VIEW_STATE_STORAGE_KEY: &str = "flinttrade:chart:view-state:v1";

/// The bars in view, as fractional bar indices.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalRange {
    /// The first bar index in view.
    pub from: f64,
    /// The last bar index in view.
    pub to: f64,
}

/// Where a chart reopens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewState {
    /// Symbol.
    pub symbol: String,
    /// Exchange code.
    #[serde(deserialize_with = "exchange")]
    pub exchange: Exchange,
    /// Interval code, such as `5m` or `D`.
    pub interval: String,
    /// The bars in view, when the user had moved the chart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_logical_range: Option<LogicalRange>,
    /// When it was saved, in Unix milliseconds; 0 when unknown.
    #[serde(default)]
    pub updated_at: i64,
}

fn exchange<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Exchange, D::Error> {
    let code = String::deserialize(deserializer)?;
    Exchange::from_code(&code).map_err(|_| fault_error(Fault::UnknownExchange, code))
}

impl ViewState {
    /// Checks the symbol and interval are not blank and the range runs
    /// forwards.
    ///
    /// # Errors
    ///
    /// [`Fault::EmptyId`] or [`Fault::RangeOrder`].
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.symbol.trim().is_empty() {
            return Err(ContractError::new(Fault::EmptyId, "symbol"));
        }
        if self.interval.trim().is_empty() {
            return Err(ContractError::new(Fault::EmptyId, "interval"));
        }
        if let Some(range) = self.visible_logical_range
            && !(range.from.is_finite() && range.to.is_finite() && range.to > range.from)
        {
            return Err(ContractError::new(Fault::RangeOrder, "visibleLogicalRange"));
        }
        Ok(())
    }
}

/// A user's saved chart preferences, as `/api/v1/chart` answers them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preferences {
    /// The storage namespace.
    pub user_id: String,
    /// The chart theme, opaque.
    pub theme: Map<String, Value>,
    /// Named indicator sets, each a list of opaque indicator configs.
    pub indicator_sets: BTreeMap<String, Vec<Map<String, Value>>>,
    /// Named layouts, opaque.
    pub layouts: BTreeMap<String, Map<String, Value>>,
    /// The `default` layout, or an empty object.
    pub layout: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{parse, to_json};

    #[test]
    fn a_view_state_round_trips() {
        let text = r#"{"symbol":"NIFTY","exchange":"NSE_INDEX","interval":"5m","visibleLogicalRange":{"from":10.5,"to":120.0},"updatedAt":1765600000000}"#;
        let view: ViewState = parse(text).unwrap();
        assert_eq!(to_json(&view), text);
        assert!(view.validate().is_ok());
    }

    #[test]
    fn unknown_exchanges_and_backward_ranges_fail_closed() {
        let err =
            parse::<ViewState>(r#"{"symbol":"X","exchange":"LSE","interval":"5m"}"#).unwrap_err();
        assert_eq!(err.fault, Fault::UnknownExchange);
        let view: ViewState = parse(
            r#"{"symbol":"X","exchange":"NSE","interval":"5m","visibleLogicalRange":{"from":5,"to":5}}"#,
        )
        .unwrap();
        assert_eq!(view.validate().unwrap_err().fault, Fault::RangeOrder);
    }
}
