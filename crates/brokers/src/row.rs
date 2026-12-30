//! Reading a broker's list answers, one row at a time.
//!
//! A row either reads whole or names the field that stopped it. A figure
//! that is absent or null is left out; one that is there but is not a number
//! stops the row.

use flinttrade_core::accounts::book::{Book, Unread};
use flinttrade_core::brokers::OrderStatus;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::{Map, Value};

use crate::number::parse_decimal;

/// The field a row could not be read for.
pub(crate) type Stopped = &'static str;

/// One row of an answer.
#[derive(Clone, Copy)]
pub(crate) struct Row<'a>(&'a Map<String, Value>);

impl<'a> Row<'a> {
    pub(crate) const fn new(row: &'a Map<String, Value>) -> Self {
        Self(row)
    }

    /// The row in `value`.
    pub(crate) fn of(value: &'a Value) -> Result<Self, Stopped> {
        value.as_object().map(Self::new).ok_or("row")
    }

    /// The object `name` in the row; `None` when it is absent or null.
    pub(crate) fn part(self, name: Stopped) -> Result<Option<Self>, Stopped> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Object(part)) => Ok(Some(Self(part))),
            Some(_) => Err(name),
        }
    }

    /// The objects in the list `name`; none when it is absent or null.
    pub(crate) fn parts(self, name: Stopped) -> Result<Vec<Self>, Stopped> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(parts)) => parts
                .iter()
                .map(|part| part.as_object().map(Self).ok_or(name))
                .collect(),
            Some(_) => Err(name),
        }
    }

    pub(crate) fn number(self, name: Stopped) -> Result<Option<Decimal>, Stopped> {
        self.figure(name).map_err(|()| name)
    }

    /// [`Self::number`] for a name that comes from the request.
    pub(crate) fn figure(self, name: &str) -> Result<Option<Decimal>, ()> {
        let text = match self.0.get(name) {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
            Some(Value::String(text)) => text.clone(),
            Some(_) => return Err(()),
        };
        parse_decimal(&text).map(Some).ok_or(())
    }

    /// The numbers in the list `name`, at least one.
    pub(crate) fn numbers(self, name: Stopped) -> Result<Vec<Decimal>, Stopped> {
        let list = self.0.get(name).and_then(Value::as_array).ok_or(name)?;
        let read = |value: &Value| match value {
            Value::Number(number) => parse_decimal(&number.to_string()).ok_or(name),
            _ => Err(name),
        };
        let numbers = list.iter().map(read).collect::<Result<Vec<_>, _>>()?;
        (!numbers.is_empty()).then_some(numbers).ok_or(name)
    }

    pub(crate) fn needed(self, name: Stopped) -> Result<Decimal, Stopped> {
        self.number(name)?.ok_or(name)
    }

    /// A figure that has to be a whole number.
    pub(crate) fn units(self, name: Stopped) -> Result<Option<i64>, Stopped> {
        self.number(name)?
            .map(|units| whole_units(units).ok_or(name))
            .transpose()
    }

    pub(crate) fn or_zero(self, name: Stopped) -> Result<Decimal, Stopped> {
        Ok(self.number(name)?.unwrap_or_default())
    }

    pub(crate) fn maybe(self, name: &str) -> Option<String> {
        self.0
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(ToOwned::to_owned)
    }

    /// A yes or no; no when it is absent or null.
    pub(crate) fn flag(self, name: Stopped) -> Result<bool, Stopped> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(is)) => Ok(*is),
            Some(_) => Err(name),
        }
    }

    /// An id, which a broker may write as text or as a whole number.
    pub(crate) fn id(self, name: Stopped) -> Result<String, Stopped> {
        match self.0.get(name) {
            Some(Value::Number(number)) if number.is_u64() => Ok(number.to_string()),
            _ => self.text(name),
        }
    }

    pub(crate) fn text(self, name: Stopped) -> Result<String, Stopped> {
        self.maybe(name).ok_or(name)
    }
}

/// `units` when it is a whole number.
pub(crate) fn whole_units(units: Decimal) -> Option<i64> {
    units.is_integer().then(|| units.to_i64()).flatten()
}

/// Whether an order in this status is over: what was left of it works no
/// more. One whose status is not known may still work.
pub(crate) const fn is_over(status: Option<OrderStatus>) -> bool {
    matches!(
        status,
        Some(
            OrderStatus::Complete
                | OrderStatus::Cancelled
                | OrderStatus::Rejected
                | OrderStatus::Expired
                | OrderStatus::Closed
        )
    )
}

/// The book `rows` make, each read by `read`.
pub(crate) fn book<T>(rows: &[Value], read: impl Fn(Row<'_>) -> Result<T, Stopped>) -> Book<T> {
    let mut book = Book {
        rows: Vec::new(),
        unread: Vec::new(),
    };
    for (index, row) in rows.iter().enumerate() {
        match row
            .as_object()
            .ok_or("row")
            .and_then(|row| read(Row::new(row)))
        {
            Ok(row) => book.rows.push(row),
            Err(field) => book.unread.push(Unread {
                row: Some(index),
                field,
            }),
        }
    }
    book
}
