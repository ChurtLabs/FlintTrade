//! The bar normaliser: provider rows of any spelling to the standard bar.
//!
//! The rows are the host's values (Python objects, for the gateway), read
//! through [`Host`], which answers the few things the rules ask of a value:
//! its truth, its `float()`, its text, its `repr` and the instant it names.
//! The rules, their order and every decision are here.
//!
//! For each row, in order:
//!
//! 1. Keys take the standard names ([`column_name`]); a later key wins.
//! 2. The time is the first true value of `timestamp` and `date`. A row
//!    without one is dropped with [`Note::MissingTimestamp`]; one the host
//!    cannot read as an instant with [`Note::BadTimestamp`]. The bar is
//!    labelled with its IST wall clock, `YYYY-MM-DD HH:MM:SS`.
//! 3. For an intraday interval ([`is_intraday`]), with the cutoff on, a bar
//!    after 15:29:59 IST is dropped without a note.
//! 4. Prices are `float(value or 0)`, volume and open interest
//!    `int(float(value or 0))`. A `TypeError` or `ValueError` drops the row
//!    with [`Note::NonNumeric`]; an infinite volume or open interest stops
//!    the whole pass, as Python's `int()` does.
//! 5. With forward fill on, a zero close takes the previous kept close.
//! 6. The symbol and exchange are the caller's, when true, else the row's
//!    (as text; empty when absent).
//! 7. The bar check ([`check_bar`]) runs with the price sign of the
//!    instrument the exchange and symbol name, so a commodity future may
//!    price at or below zero. A failing bar gets [`Note::Invalid`] and is
//!    dropped, or kept when the caller keeps invalid bars. A number the
//!    check cannot read as a decimal stops the whole pass.
//!
//! Kept bars come out ordered by their label (equal labels in row order).

use std::collections::HashMap;
use std::str::FromStr;

use rust_decimal::Decimal;
use time::Time;

use super::intervals::is_intraday;
use crate::brokers::reads::pyvalue::float_repr;
use crate::codes::Exchange;
use crate::data::bar::{Bar, BarFault, check_bar};
use crate::data::time::from_unix_micros;
use crate::instrument::symbol::parse_symbol;
use crate::instrument::{PriceSign, SymbolStyle};

/// One item of a row: the key's text (`None` when the key is not text) and
/// the value.
pub type Item<V> = (Option<String>, V);

/// What the normaliser asks of the host's values.
pub trait Host {
    /// A value: a row, a field, a label.
    type Value: Clone;
    /// Whatever the host raises.
    type Error;

    /// A row's items in order: each key's text, or `None` for a key that is
    /// not text (Python lower-cases it, so it never names a field). An error
    /// for a row with no items, or a key Python cannot lower-case.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn items(&mut self, row: &Self::Value) -> Result<Vec<Item<Self::Value>>, Self::Error>;
    /// `bool(value)`.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn truth(&mut self, value: &Self::Value) -> Result<bool, Self::Error>;
    /// `float(value)`.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn float(&mut self, value: &Self::Value) -> Result<f64, Self::Error>;
    /// `str(value)` as a value; `None` stands for the default `""`.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn text(&mut self, value: Option<&Self::Value>) -> Result<Self::Value, Self::Error>;
    /// `str(value)` as text, as an f-string writes the row.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn display(&mut self, value: &Self::Value) -> Result<String, Self::Error>;
    /// `repr(value)`.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn repr(&mut self, value: &Self::Value) -> Result<String, Self::Error>;
    /// `value.strip().upper()`, for an exchange or symbol label.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn strip_upper(&mut self, value: &Self::Value) -> Result<String, Self::Error>;
    /// The instant a row's time names, in microseconds since the Unix epoch;
    /// `None` when it names none.
    ///
    /// # Errors
    ///
    /// What the host raises.
    fn instant(&mut self, value: &Self::Value) -> Result<Option<i64>, Self::Error>;
    /// `str(error)` when `error` is a `ValueError`, or with `type_errors`
    /// a `TypeError` too: the errors the normaliser notes and goes on.
    fn caught(&self, error: &Self::Error, type_errors: bool) -> Option<String>;
}

/// Where a pass stopped.
#[derive(Debug)]
pub enum Stop<E> {
    /// The host raised.
    Host(E),
    /// `OverflowError: cannot convert float infinity to integer`, for an
    /// infinite volume or open interest.
    InfiniteInt,
    /// `ValueError: not a decimal number`, for a number the bar check cannot
    /// read as a decimal (the float `1e300`, say).
    NotDecimal,
}

/// Why a row was dropped or marked.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// No true `timestamp` or `date`; the row as text.
    MissingTimestamp {
        /// `str(row)`.
        row: String,
    },
    /// A time that names no instant.
    BadTimestamp {
        /// `repr` of the time.
        repr: String,
        /// The host's `ValueError` text, or `None` when the time simply
        /// named no instant.
        reason: Option<String>,
    },
    /// A field that is not a number.
    NonNumeric {
        /// The bar's label.
        timestamp: String,
        /// The `TypeError` or `ValueError` text.
        reason: String,
    },
    /// A bar the bar check refuses.
    Invalid {
        /// The bar's label.
        timestamp: String,
        /// The check's fault.
        fault: BarFault,
        /// Open, high, low and close.
        prices: [f64; 4],
        /// Volume (a whole number).
        volume: f64,
        /// Open interest (a whole number).
        oi: f64,
    },
}

/// One normalised bar.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalisedBar<V> {
    /// IST wall clock, `YYYY-MM-DD HH:MM:SS`.
    pub timestamp: String,
    /// Open price.
    pub open: f64,
    /// High price.
    pub high: f64,
    /// Low price.
    pub low: f64,
    /// Close price.
    pub close: f64,
    /// Volume, a whole number (Python's `int`, which may pass 64 bits).
    pub volume: f64,
    /// Open interest, a whole number.
    pub oi: f64,
    /// The symbol label.
    pub symbol: V,
    /// The exchange label.
    pub exchange: V,
}

/// A pass's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalised<V> {
    /// Kept bars, ordered by label.
    pub bars: Vec<NormalisedBar<V>>,
    /// Rows dropped.
    pub dropped: usize,
    /// Notes, in row order.
    pub notes: Vec<Note>,
}

/// How a pass runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Options {
    /// Drop intraday bars after 15:29:59 IST.
    pub cutoff: bool,
    /// Drop bars the check refuses (else keep them with a note).
    pub drop_invalid: bool,
    /// Give a zero close the previous kept close.
    pub forward_fill: bool,
    /// Whether the interval is intraday ([`is_intraday`]).
    pub intraday: bool,
}

impl Options {
    /// Options for an interval code (`None` for an interval that is not
    /// text, which is never intraday).
    #[must_use]
    pub fn new(
        interval: Option<&str>,
        cutoff: bool,
        drop_invalid: bool,
        forward_fill: bool,
    ) -> Self {
        Self {
            cutoff,
            drop_invalid,
            forward_fill,
            intraday: interval.is_some_and(is_intraday),
        }
    }
}

/// The standard field a provider's column name stands for: the known
/// aliases (`Timestamp`, `datetime`, `time`, `date`, `Date` and `DateTime`
/// for `timestamp`; `Open` to `Volume`; `OI`, `OpenInterest` and
/// `open_interest` for `oi`), else the name lower-cased.
#[must_use]
pub fn column_name(key: &str) -> String {
    match key {
        "Timestamp" | "datetime" | "time" | "date" | "Date" | "DateTime" => "timestamp".to_owned(),
        "Open" => "open".to_owned(),
        "High" => "high".to_owned(),
        "Low" => "low".to_owned(),
        "Close" => "close".to_owned(),
        "Volume" => "volume".to_owned(),
        "OI" | "OpenInterest" | "open_interest" => "oi".to_owned(),
        _ => key.to_lowercase(),
    }
}

/// The intraday cutoff: the last second a bar may open.
fn cutoff() -> Time {
    Time::from_hms(15, 29, 59).unwrap_or(Time::MIDNIGHT)
}

/// The price sign for the instrument an exchange and symbol name, both
/// stripped and upper-cased: positive unless the symbol reads as a contract
/// on that exchange whose prices may fall to zero or below.
#[must_use]
pub fn price_sign(exchange: &str, symbol: &str) -> PriceSign {
    Exchange::from_code(exchange)
        .ok()
        .and_then(|code| {
            parse_symbol(code, symbol, SymbolStyle::Canonical)
                .ok()
                .map(|parsed| PriceSign::of(code, parsed.kind))
        })
        .unwrap_or(PriceSign::Positive)
}

/// A number as the bar check's binding reads it: its Python text as a
/// decimal; `None` for a float that is not finite.
fn decimal_of_float(value: f64) -> Result<Option<Decimal>, ()> {
    if !value.is_finite() {
        return Ok(None);
    }
    decimal_text(&float_repr(value)).map(Some)
}

/// A whole float's Python `int` text as a decimal.
fn decimal_of_int(value: f64) -> Result<Decimal, ()> {
    // Past 2^127 the text has 39 digits or more, beyond any decimal.
    if value.abs() >= 2f64.powi(127) {
        return Err(());
    }
    #[allow(clippy::cast_possible_truncation)]
    let whole = value as i128;
    decimal_text(&whole.to_string())
}

fn decimal_text(text: &str) -> Result<Decimal, ()> {
    Decimal::from_str(text)
        .or_else(|_| Decimal::from_scientific(text))
        .map_err(|_| ())
}

/// The bar check on a normalised bar: its fault, if any.
///
/// # Errors
///
/// [`Stop::NotDecimal`] for a number the check cannot read as a decimal.
pub fn bar_fault<E>(
    prices: [f64; 4],
    volume: f64,
    oi: f64,
    sign: PriceSign,
) -> Result<Option<BarFault>, Stop<E>> {
    let mut decimals = [None; 4];
    for (slot, price) in decimals.iter_mut().zip(prices) {
        *slot = decimal_of_float(price).map_err(|()| Stop::NotDecimal)?;
    }
    let volume = decimal_of_int(volume).map_err(|()| Stop::NotDecimal)?;
    let oi = decimal_of_int(oi).map_err(|()| Stop::NotDecimal)?;
    let [Some(open), Some(high), Some(low), Some(close)] = decimals else {
        return Ok(Some(BarFault::NotFinite));
    };
    let bar = Bar {
        open,
        high,
        low,
        close,
        volume: Some(volume),
        oi: Some(oi),
    };
    Ok(check_bar(&bar, sign).err())
}

/// IST wall clock text for an instant, to the second.
fn ist_label(micros: i64) -> Option<String> {
    let moment = from_unix_micros(micros)?;
    let (date, time) = (moment.date(), moment.time());
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.year(),
        u8::from(date.month()),
        date.day(),
        time.hour(),
        time.minute(),
        time.second()
    ))
}

/// One field's `float(value or 0)`; a caught error is a note.
enum Field {
    Number(f64),
    Caught(String),
}

fn float_field<H: Host>(host: &mut H, value: Option<&H::Value>) -> Result<Field, Stop<H::Error>> {
    let Some(value) = value else {
        return Ok(Field::Number(0.0));
    };
    let caught = |host: &H, error: H::Error| match host.caught(&error, true) {
        Some(reason) => Ok(Field::Caught(reason)),
        None => Err(Stop::Host(error)),
    };
    match host.truth(value) {
        Ok(false) => Ok(Field::Number(0.0)),
        Ok(true) => match host.float(value) {
            Ok(number) => Ok(Field::Number(number)),
            Err(error) => caught(host, error),
        },
        Err(error) => caught(host, error),
    }
}

/// `int(float)`: truncated; NaN is a caught `ValueError`, infinity stops.
fn int_field<E>(field: Field) -> Result<Field, Stop<E>> {
    match field {
        Field::Number(number) if number.is_nan() => Ok(Field::Caught(
            "cannot convert float NaN to integer".to_owned(),
        )),
        Field::Number(number) if number.is_infinite() => Err(Stop::InfiniteInt),
        Field::Number(number) => Ok(Field::Number(number.trunc() + 0.0)),
        caught @ Field::Caught(_) => Ok(caught),
    }
}

/// The numeric fields in order, or the first caught error's text.
fn numbers<H: Host>(
    host: &mut H,
    mapped: &HashMap<String, H::Value>,
) -> Result<Result<[f64; 6], String>, Stop<H::Error>> {
    let mut out = [0.0; 6];
    for (index, name) in ["open", "high", "low", "close", "volume", "oi"]
        .iter()
        .enumerate()
    {
        let mut field = float_field(host, mapped.get(*name))?;
        if index >= 4 {
            field = int_field(field)?;
        }
        match field {
            Field::Number(number) => out[index] = number,
            Field::Caught(reason) => return Ok(Err(reason)),
        }
    }
    Ok(Ok(out))
}

/// A label: the caller's when true, else the row's field as text.
fn label<H: Host>(
    host: &mut H,
    given: &H::Value,
    mapped: &HashMap<String, H::Value>,
    name: &str,
) -> Result<H::Value, H::Error> {
    if host.truth(given)? {
        Ok(given.clone())
    } else {
        host.text(mapped.get(name))
    }
}

/// Runs the normaliser over `rows` (see the module notes).
///
/// `symbol` and `exchange` are the caller's labels (the host's empty text
/// when none). `rows` yields each row or the error iterating raised.
///
/// # Errors
///
/// The first [`Stop`]: a host error the rules do not catch, an infinite
/// volume or open interest, or a number the bar check cannot read.
pub fn normalise<H, I>(
    host: &mut H,
    rows: I,
    symbol: &H::Value,
    exchange: &H::Value,
    options: Options,
) -> Result<Normalised<H::Value>, Stop<H::Error>>
where
    H: Host,
    I: IntoIterator<Item = Result<H::Value, H::Error>>,
{
    let mut bars: Vec<NormalisedBar<H::Value>> = Vec::new();
    let mut notes = Vec::new();
    let mut dropped = 0;
    let mut previous_close: Option<f64> = None;
    for row in rows {
        let row = row.map_err(Stop::Host)?;
        let mut mapped: HashMap<String, H::Value> = HashMap::new();
        for (key, value) in host.items(&row).map_err(Stop::Host)? {
            if let Some(key) = key {
                mapped.insert(column_name(&key), value);
            }
        }
        let mut time = None;
        for name in ["timestamp", "date"] {
            if let Some(value) = mapped.get(name)
                && host.truth(value).map_err(Stop::Host)?
            {
                time = Some(value.clone());
                break;
            }
        }
        let Some(time) = time else {
            dropped += 1;
            notes.push(Note::MissingTimestamp {
                row: host.display(&row).map_err(Stop::Host)?,
            });
            continue;
        };
        let reason = match host.instant(&time) {
            Ok(Some(micros)) => match ist_label(micros) {
                Some(label) => Ok(label),
                None => Err(None),
            },
            Ok(None) => Err(None),
            Err(error) => match host.caught(&error, false) {
                Some(reason) => Err(Some(reason)),
                None => return Err(Stop::Host(error)),
            },
        };
        let timestamp = match reason {
            Ok(label) => label,
            Err(reason) => {
                dropped += 1;
                notes.push(Note::BadTimestamp {
                    repr: host.repr(&time).map_err(Stop::Host)?,
                    reason,
                });
                continue;
            }
        };
        if options.cutoff && options.intraday && timestamp_time(&timestamp) > cutoff() {
            dropped += 1;
            continue;
        }
        let [open, high, low, mut close, volume, oi] = match numbers(host, &mapped)? {
            Ok(values) => values,
            Err(reason) => {
                dropped += 1;
                notes.push(Note::NonNumeric { timestamp, reason });
                continue;
            }
        };
        if close == 0.0
            && options.forward_fill
            && let Some(previous) = previous_close
        {
            close = previous;
        }
        let bar_symbol = label(host, symbol, &mapped, "symbol").map_err(Stop::Host)?;
        let bar_exchange = label(host, exchange, &mapped, "exchange").map_err(Stop::Host)?;
        let sign = if host.truth(&bar_exchange).map_err(Stop::Host)?
            && host.truth(&bar_symbol).map_err(Stop::Host)?
        {
            let exchange_code = host.strip_upper(&bar_exchange).map_err(Stop::Host)?;
            let symbol_code = host.strip_upper(&bar_symbol).map_err(Stop::Host)?;
            price_sign(&exchange_code, &symbol_code)
        } else {
            PriceSign::Positive
        };
        let prices = [open, high, low, close];
        if let Some(fault) = bar_fault(prices, volume, oi, sign)? {
            notes.push(Note::Invalid {
                timestamp: timestamp.clone(),
                fault,
                prices,
                volume,
                oi,
            });
            if options.drop_invalid {
                dropped += 1;
                continue;
            }
        }
        previous_close = Some(close);
        bars.push(NormalisedBar {
            timestamp,
            open,
            high,
            low,
            close,
            volume,
            oi,
            symbol: bar_symbol,
            exchange: bar_exchange,
        });
    }
    bars.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    Ok(Normalised {
        bars,
        dropped,
        notes,
    })
}

/// The time of a label this module wrote.
fn timestamp_time(label: &str) -> Time {
    let part = |range: std::ops::Range<usize>| {
        label
            .get(range)
            .and_then(|text| text.parse::<u8>().ok())
            .unwrap_or(0)
    };
    Time::from_hms(part(11..13), part(14..16), part(17..19)).unwrap_or(Time::MIDNIGHT)
}
