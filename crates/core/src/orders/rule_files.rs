//! The rule and charge tables as files, so newer ones can be used without a
//! new version of the app.
//!
//! The app holds the tables it was built with. A caller that has fetched and
//! proved newer ones builds a [`RuleFiles`], which refuses a set this version
//! cannot use whole, and hands it over with [`RuleFiles::use_from_now`]
//! before the first table is read. After that nothing changes them, so one
//! order is never checked against two sets.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

use super::{OrderError, brokerage, charges, expiry, expiry_history, freeze, lots, rules};

macro_rules! files {
    ($($name:literal),+ $(,)?) => {
        /// The files of a set.
        pub const NAMES: &[&str] = &[$($name),+];

        /// A file as this version was built with it.
        #[must_use]
        pub fn built_in(name: &str) -> Option<&'static str> {
            match name {
                $($name => Some(include_str!(concat!("../../data/orders/", $name))),)+
                _ => None,
            }
        }
    };
}

files!(
    "broker_charges.json",
    "expiry_history.json",
    "expiry_weekdays.json",
    "freeze_quantities.json",
    "indian_charges.json",
    "lot_sizes.json",
    "order_rules.json",
);

const SET_NAME: &str = "set.json";
const SET_JSON: &str = include_str!("../../data/orders/set.json");

/// The number of the set this version was built with. Every published set has
/// a higher number than the one before it.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the embedded number did not parse.
pub fn built_in_number() -> Result<u32, OrderError> {
    #[derive(Deserialize)]
    struct Set {
        number: u32,
    }
    serde_json::from_str::<Set>(SET_JSON)
        .map(|set| set.number)
        .map_err(|error| OrderError::TableInvalid {
            table: SET_NAME,
            detail: error.to_string(),
        })
}

/// A set as it is published: one file with its number and every table's text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Published {
    /// The set's number.
    pub number: u32,
    /// The tables, by file name.
    pub files: BTreeMap<String, String>,
}

/// What tells one row of a table from the others. Not its dates or figures,
/// which are what a newer table changes.
const ROW: &[&str] = &[
    "id",
    "exchange",
    "segment",
    "component",
    "broker",
    "plan",
    "kind",
    "cycle",
];

static IN_USE: OnceLock<BTreeMap<&'static str, String>> = OnceLock::new();

/// The tables are already being read, so they stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyInUse;

/// A whole set of tables this version can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleFiles(BTreeMap<&'static str, String>);

impl RuleFiles {
    /// Checks a set of files, by name. Files this version does not read are
    /// left out.
    ///
    /// # Errors
    ///
    /// [`OrderError::TableInvalid`] if a file is missing, does not parse, or
    /// no longer has a row, message or name the built-in one has. A rule that
    /// ends is given an end date and stays.
    pub fn new(files: impl IntoIterator<Item = (String, String)>) -> Result<Self, OrderError> {
        let mut given: BTreeMap<String, String> = files.into_iter().collect();
        let mut set = BTreeMap::new();
        for name in NAMES {
            let invalid = |detail: String| OrderError::TableInvalid {
                table: name,
                detail,
            };
            let text = given
                .remove(*name)
                .ok_or_else(|| invalid("missing".to_owned()))?;
            parses(name, &text)?;
            let read = |text: &str| {
                serde_json::from_str::<Value>(text).map_err(|error| invalid(error.to_string()))
            };
            let (old, new) = (read(built_in(name).unwrap_or_default())?, read(&text)?);
            if old.get("version") != new.get("version") {
                return Err(invalid("another version of its format".to_owned()));
            }
            nothing_lost(&old, &new).map_err(|lost| invalid(format!("no longer has {lost}")))?;
            set.insert(*name, text);
        }
        Ok(Self(set))
    }

    /// Uses these tables for as long as the program runs.
    ///
    /// # Errors
    ///
    /// [`AlreadyInUse`] once any table has been read.
    pub fn use_from_now(self) -> Result<(), AlreadyInUse> {
        IN_USE.set(self.0).map_err(|_| AlreadyInUse)
    }
}

/// The table in use.
pub(super) fn text(name: &'static str) -> &'static str {
    IN_USE
        .get_or_init(BTreeMap::new)
        .get(name)
        .map(String::as_str)
        .or_else(|| built_in(name))
        .unwrap_or_default()
}

fn parses(name: &str, text: &str) -> Result<(), OrderError> {
    match name {
        "broker_charges.json" => brokerage::parse_table(text).map(drop),
        "expiry_history.json" => expiry_history::parse_table(text).map(drop),
        "expiry_weekdays.json" => expiry::parse_table(text).map(drop),
        "freeze_quantities.json" => freeze::parse_table(text).map(drop),
        "indian_charges.json" => charges::parse_table(text).map(drop),
        "lot_sizes.json" => lots::parse_table(text).map(drop),
        _ => rules::parse_table(text).map(drop),
    }
}

/// What `old` has and `new` does not, if anything.
fn nothing_lost(old: &Value, new: &Value) -> Result<(), String> {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            for (key, value) in old {
                let kept = new.get(key).ok_or_else(|| key.clone())?;
                nothing_lost(value, kept)?;
            }
            Ok(())
        }
        (Value::Array(old), Value::Array(new)) => {
            let kept: BTreeSet<String> = new.iter().map(row).collect();
            old.iter()
                .map(row)
                .find(|row| !kept.contains(row))
                .map_or(Ok(()), Err)
        }
        _ => Ok(()),
    }
}

fn row(value: &Value) -> String {
    ROW.iter()
        .filter_map(|key| value.get(key))
        .map(|part| {
            part.as_str()
                .map_or_else(|| part.to_string(), str::to_owned)
        })
        .collect::<Vec<_>>()
        .join(" ")
}
