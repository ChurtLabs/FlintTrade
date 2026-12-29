//! A broker's market-calendar answer, read the way FlintTrade's Python read
//! it.
//!
//! The payload is a Python value as tagged JSON (see
//! `brokers::reads::pyvalue`): a list of dates or rows, a dict of lists by
//! exchange, or either wrapped in `{"status", "year", "data" | "holidays"}`
//! envelopes. A row names a date (`date`, `holiday_date` or
//! `trading_date`), a `holiday_type` (`TRADING_HOLIDAY`, `SPECIAL_SESSION`
//! or `SETTLEMENT_HOLIDAY`), the exchanges closed and the sessions open.
//!
//! - [`is_authoritative`]: whether the answer is whole and valid enough to
//!   replace the calendar the scheduler holds.
//! - [`normalise`]: one row per date, closures merged; a declared session
//!   that does not read is a closure of its exchange.
//! - [`holiday_dates`]: the dates an exchange does not trade at all.
//! - [`scheduler_days`]: what the strategy scheduler keeps of each row: the
//!   closed exchanges and the sessions, with times read as IST clock times
//!   (a number is a Unix time, in milliseconds from 1e11) and the index
//!   segments filed under their exchange.
//!
//! The Python side turns objects that JSON cannot carry into plain values
//! first: a tuple or set becomes a list, a mapping a dict, a container that
//! holds itself its `str()`, and any other object its `str()` text.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::Value;
use time::{Date, Duration, Month, OffsetDateTime, Time, Weekday};

use crate::brokers::reads::ReadError;
use crate::brokers::reads::pyvalue::{
    Dict, IntText, Py, TAG, float_repr, parse_float, py_float, py_strip, truth, view,
};
use crate::schedule::pytext::{parse_int, repr_str};

/// Where reading the payload raises in Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadError {
    /// `str()` of an int too long to write (`ValueError`).
    IntText,
    /// `float()` of an int past the float range (`OverflowError`).
    FloatOverflow,
    /// `int()` of an infinite float (`OverflowError`).
    IntOverflow,
    /// Text with an unpaired surrogate, which Rust cannot read; Python reads it.
    Unreadable,
}

impl fmt::Display for PayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::IntText => "Exceeds the limit (4300 digits) for integer string conversion",
            Self::FloatOverflow => "int too large to convert to float",
            Self::IntOverflow => "cannot convert float infinity to integer",
            Self::Unreadable => "market calendar text with an unpaired surrogate",
        })
    }
}

impl std::error::Error for PayloadError {}

/// A session a calendar row declares open, as the normaliser keeps it: the
/// exchange upper-cased, the start and end as they came, and the symbols.
#[derive(Debug, Clone)]
pub struct OpenSession {
    /// Exchange code, trimmed and upper-cased.
    pub exchange: String,
    /// `start_time` as given (tagged JSON).
    pub start: Value,
    /// `end_time` as given (tagged JSON).
    pub end: Value,
    /// `symbol`, trimmed and upper-cased, when given.
    pub symbol: Option<String>,
    /// `symbols`, trimmed, upper-cased, sorted and deduplicated, when any.
    pub symbols: Option<Vec<String>>,
}

impl PartialEq for OpenSession {
    fn eq(&self, other: &Self) -> bool {
        self.exchange == other.exchange
            && py_eq(&self.start, &other.start)
            && py_eq(&self.end, &other.end)
            && self.symbol == other.symbol
            && self.symbols == other.symbols
    }
}

impl OpenSession {
    /// The session as a tagged JSON dict, keys in the normaliser's order.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut items = vec![
            pair("exchange", Value::from(self.exchange.as_str())),
            pair("start_time", self.start.clone()),
            pair("end_time", self.end.clone()),
        ];
        if let Some(symbol) = &self.symbol {
            items.push(pair("symbol", Value::from(symbol.as_str())));
        }
        if let Some(symbols) = &self.symbols {
            items.push(pair("symbols", Value::from(symbols.clone())));
        }
        tagged_dict(items)
    }
}

/// One date of a normalised market calendar.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarRow {
    /// ISO date.
    pub date: String,
    /// The first description given for the date.
    pub description: String,
    /// `TRADING_HOLIDAY`, `SPECIAL_SESSION`, `SETTLEMENT_HOLIDAY` or what the
    /// broker wrote, upper-cased.
    pub holiday_type: String,
    /// Exchanges closed; `*` is every exchange.
    pub closed: BTreeSet<String>,
    /// Sessions open, in the order first declared.
    pub open: Vec<OpenSession>,
}

impl CalendarRow {
    /// The row as a tagged JSON dict, keys in the normaliser's order.
    #[must_use]
    pub fn to_value(&self) -> Value {
        tagged_dict(vec![
            pair("date", Value::from(self.date.as_str())),
            pair("description", Value::from(self.description.as_str())),
            pair("holiday_type", Value::from(self.holiday_type.as_str())),
            pair(
                "closed_exchanges",
                Value::from(self.closed.iter().cloned().collect::<Vec<_>>()),
            ),
            pair(
                "open_exchanges",
                Value::from(
                    self.open
                        .iter()
                        .map(OpenSession::to_value)
                        .collect::<Vec<_>>(),
                ),
            ),
        ])
    }
}

/// A session the strategy scheduler keeps for a date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerSession {
    /// Exchange code, with `NSE_INDEX`, `BSE_INDEX` and `MCX_INDEX` filed
    /// under their exchange.
    pub exchange: String,
    /// Opening clock time, IST (to the microsecond).
    pub start: Time,
    /// Closing clock time, IST; earlier than `start` is the next morning.
    pub end: Time,
    /// Symbol prefixes it is limited to; empty is every symbol.
    pub symbols: Vec<String>,
}

/// What the strategy scheduler keeps of one calendar row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerDay {
    /// The date.
    pub date: Date,
    /// Exchanges closed (`*` is every exchange), aliases resolved.
    pub closed: BTreeSet<String>,
    /// Sessions open.
    pub sessions: Vec<SchedulerSession>,
}

fn pair(key: &str, value: Value) -> Value {
    Value::Array(vec![Value::from(key), value])
}

fn tagged_dict(items: Vec<Value>) -> Value {
    let mut map = serde_json::Map::new();
    map.insert(TAG.to_owned(), Value::from("dict"));
    map.insert("items".to_owned(), Value::Array(items));
    Value::Object(map)
}

fn from_read(error: ReadError) -> PayloadError {
    match error {
        ReadError::FloatOverflow(_) => PayloadError::FloatOverflow,
        _ => PayloadError::IntText,
    }
}

/// A dict's items, keys as Python values.
fn items(dict: Dict<'_>) -> Vec<(Value, &Value)> {
    match dict {
        Dict::Plain(map) => map
            .iter()
            .map(|(key, value)| {
                let key = match key.strip_prefix(TAG) {
                    Some(rest) if !rest.is_empty() && rest.bytes().all(|b| b == b'$') => {
                        key[..key.len() - 1].to_owned()
                    }
                    _ => key.clone(),
                };
                (Value::String(key), value)
            })
            .collect(),
        Dict::Items(pairs) => pairs
            .iter()
            .filter_map(|pair| match pair.as_array().map(Vec::as_slice) {
                Some([key, value]) => Some((key.clone(), value)),
                _ => None,
            })
            .collect(),
    }
}

/// Python's `str(value)`.
fn py_text(value: &Value) -> Result<String, PayloadError> {
    Ok(match view(value) {
        Py::None => "None".to_owned(),
        Py::Bool(true) => "True".to_owned(),
        Py::Bool(false) => "False".to_owned(),
        Py::Int(Some(int), _) => int.text().into_owned(),
        Py::Int(None, _) => return Err(PayloadError::IntText),
        Py::Float(f) => float_repr(f),
        Py::Str(text) => text.to_owned(),
        Py::BadStr | Py::Foreign => return Err(PayloadError::Unreadable),
        Py::List | Py::Dict(_) => py_repr(value)?,
    })
}

/// Python's `repr(value)`.
fn py_repr(value: &Value) -> Result<String, PayloadError> {
    match view(value) {
        Py::Str(text) => Ok(repr_str(text)),
        Py::List => {
            let parts = value
                .as_array()
                .map(|list| list.iter().map(py_repr).collect::<Result<Vec<_>, _>>())
                .transpose()?
                .unwrap_or_default();
            Ok(format!("[{}]", parts.join(", ")))
        }
        Py::Dict(dict) => {
            let parts = items(dict)
                .into_iter()
                .map(|(key, item)| Ok(format!("{}: {}", py_repr(&key)?, py_repr(item)?)))
                .collect::<Result<Vec<_>, PayloadError>>()?;
            Ok(format!("{{{}}}", parts.join(", ")))
        }
        _ => py_text(value),
    }
}

/// `str(value).strip().upper()`.
fn code(value: &Value) -> Result<String, PayloadError> {
    Ok(py_strip(&py_text(value)?).to_uppercase())
}

/// Python's `int(value)`, `None` where it raises `ValueError` or `TypeError`.
fn py_int(value: &Value) -> Result<Option<i128>, PayloadError> {
    Ok(match view(value) {
        Py::Bool(b) => Some(i128::from(b)),
        Py::Int(Some(IntText::Small(small)), _) => Some(small),
        Py::Int(..) => Some(i128::MAX),
        Py::Float(f) if f.is_nan() => None,
        Py::Float(f) if f.is_infinite() => return Err(PayloadError::IntOverflow),
        // `as` truncates toward zero and saturates, as `int()` truncates.
        Py::Float(f) => Some(f.trunc() as i128),
        Py::Str(text) => parse_int(text),
        _ => None,
    })
}

/// Python's `==` between two start or end values.
fn py_eq(a: &Value, b: &Value) -> bool {
    let number = |value: &Value| match view(value) {
        Py::Int(Some(IntText::Small(small)), _) => Some(Number::Int(small)),
        Py::Int(Some(IntText::Big(text)), _) => Some(Number::Big(text.to_owned())),
        Py::Bool(flag) => Some(Number::Int(i128::from(flag))),
        Py::Float(f) => Some(Number::Float(f)),
        _ => None,
    };
    match (view(a), view(b)) {
        (Py::Str(x), Py::Str(y)) => x == y,
        _ => match (number(a), number(b)) {
            (Some(x), Some(y)) => x.equals(&y),
            _ => a == b,
        },
    }
}

enum Number {
    Int(i128),
    Big(String),
    Float(f64),
}

impl Number {
    fn integral_text(f: f64) -> Option<String> {
        (f.is_finite() && f.fract() == 0.0).then(|| format!("{f:.0}"))
    }

    fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Float(x), Self::Float(y)) => x == y,
            (Self::Int(x), Self::Int(y)) => x == y,
            (Self::Big(x), Self::Big(y)) => x == y,
            (Self::Int(int), Self::Float(f)) | (Self::Float(f), Self::Int(int)) => {
                Self::integral_text(*f).is_some_and(|text| text == int.to_string())
            }
            (Self::Big(big), Self::Float(f)) | (Self::Float(f), Self::Big(big)) => {
                Self::integral_text(*f).is_some_and(|text| &text == big)
            }
            (Self::Int(_), Self::Big(_)) | (Self::Big(_), Self::Int(_)) => false,
        }
    }
}

/// `date.fromisoformat(text)` (CPython 3.14's C parser).
fn date_fromisoformat(text: &str) -> Option<Date> {
    let bytes = text.as_bytes();
    if !matches!(bytes.len(), 7 | 8 | 10) {
        return None;
    }
    let year = digits(bytes, 0, 4)?;
    let separated = bytes.get(4) == Some(&b'-');
    let mut p = 4 + usize::from(separated);
    let date = if bytes.get(p) == Some(&b'W') {
        p += 1;
        let week = digits(bytes, p, 2)?;
        p += 2;
        let day = if p < bytes.len() {
            if separated {
                if bytes.get(p) != Some(&b'-') {
                    return None;
                }
                p += 1;
            }
            digits(bytes, p, 1)?
        } else {
            1
        };
        if !(1..=9999).contains(&year) {
            return None;
        }
        let weekday = match day {
            1 => Weekday::Monday,
            2 => Weekday::Tuesday,
            3 => Weekday::Wednesday,
            4 => Weekday::Thursday,
            5 => Weekday::Friday,
            6 => Weekday::Saturday,
            7 => Weekday::Sunday,
            _ => return None,
        };
        Date::from_iso_week_date(year, u8::try_from(week).ok()?, weekday).ok()?
    } else {
        let month = digits(bytes, p, 2)?;
        p += 2;
        if separated {
            if bytes.get(p) != Some(&b'-') {
                return None;
            }
            p += 1;
        }
        let day = digits(bytes, p, 2)?;
        Date::from_calendar_date(
            year,
            Month::try_from(u8::try_from(month).ok()?).ok()?,
            u8::try_from(day).ok()?,
        )
        .ok()?
    };
    (1..=9999).contains(&date.year()).then_some(date)
}

/// `count` ASCII digits at `at`.
fn digits(bytes: &[u8], at: usize, count: usize) -> Option<i32> {
    bytes
        .get(at..at + count)?
        .iter()
        .try_fold(0_i32, |value, &b| {
            b.is_ascii_digit().then(|| value * 10 + i32::from(b - b'0'))
        })
}

/// CPython's `parse_hh_mm_ss_ff`: `[h, m, s]`, microseconds, and whether
/// anything follows.
fn hh_mm_ss_ff(bytes: &[u8], start: usize, end: usize) -> Option<([i32; 3], i32, bool)> {
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut values = [0; 3];
    let mut p = start;
    let mut separated = true;
    for (i, value) in values.iter_mut().enumerate() {
        *value = digits(bytes, p, 2)?;
        p += 2;
        let c = at(p);
        p += 1;
        if i == 0 {
            separated = c == b':';
        }
        if p >= end {
            return Some((values, 0, c != 0));
        } else if separated && c == b':' {
            if i == 2 {
                return None;
            }
        } else if c == b'.' || c == b',' {
            if i < 2 {
                return None;
            }
            break;
        } else if !separated {
            p -= 1;
        } else {
            return None;
        }
    }
    let to_parse = end.saturating_sub(p).min(6);
    if to_parse == 0 {
        return None;
    }
    let mut micros = digits(bytes, p, to_parse)?;
    p += to_parse;
    for _ in to_parse..6 {
        micros *= 10;
    }
    while at(p).is_ascii_digit() {
        p += 1;
    }
    Some((values, micros, at(p) != 0))
}

/// `time.fromisoformat(text)` (CPython 3.14's C parser), the offset dropped.
fn time_fromisoformat(text: &str) -> Option<Time> {
    let bytes = text.strip_prefix('T').unwrap_or(text).as_bytes();
    let len = bytes.len();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut zone = 0;
    loop {
        if matches!(at(zone), b'Z' | b'+' | b'-') {
            break;
        }
        zone += 1;
        if zone >= len {
            break;
        }
    }
    let ([hour, minute, second], micros, more) = hh_mm_ss_ff(bytes, 0, zone)?;
    if zone >= len {
        if more {
            return None;
        }
    } else if at(zone) == b'Z' {
        if at(zone + 1) != 0 {
            return None;
        }
    } else {
        let ([h, m, s], us, more) = hh_mm_ss_ff(bytes, zone + 1, len)?;
        if more {
            return None;
        }
        let offset = i64::from(h * 3600 + m * 60 + s) * 1_000_000 + i64::from(us);
        if offset >= 86_400_000_000 {
            return None;
        }
    }
    let hour = if hour == 24 {
        if minute != 0 || second != 0 || micros != 0 {
            return None;
        }
        0
    } else {
        hour
    };
    Time::from_hms_micro(
        u8::try_from(hour).ok()?,
        u8::try_from(minute).ok()?,
        u8::try_from(second).ok()?,
        u32::try_from(micros).ok()?,
    )
    .ok()
}

/// `str(value).strip()[:10]` read by `date.fromisoformat`, as an ISO date.
fn read_date(value: Option<&Value>) -> Option<String> {
    let text = match value {
        Some(value) => py_text(value).ok()?,
        None => "None".to_owned(),
    };
    let head: String = py_strip(&text).chars().take(10).collect();
    date_fromisoformat(&head).map(|date| date.to_string())
}

/// The value an entry's date is read from.
fn entry_date(entry: &Value) -> Option<String> {
    match view(entry) {
        Py::Dict(dict) => read_date(
            ["date", "holiday_date", "trading_date"]
                .into_iter()
                .find_map(|key| dict.get(key).filter(|value| truth(value))),
        ),
        _ => read_date(Some(entry)),
    }
}

/// An entry and the key it sits under (none in a list).
type Entry<'a> = (&'a Value, Option<Value>);

/// The entries under the envelopes, each with its exchange (`*` for a list).
fn entries(payload: &Value, year: Option<i64>) -> Result<Option<Vec<Entry<'_>>>, PayloadError> {
    let mut payload = payload;
    while let Py::Dict(dict) = view(payload) {
        let inner = match (dict.get("data"), dict.get("holidays")) {
            (Some(data), _) => data,
            (None, Some(holidays)) => holidays,
            (None, None) => break,
        };
        let status = match dict.get("status") {
            Some(status) => py_text(status)?.to_lowercase(),
            None => "success".to_owned(),
        };
        if status != "success" && status != "ok" {
            return Ok(None);
        }
        if let Some(year) = year
            && let Some(given) = dict.get("year")
            && py_int(given)? != Some(i128::from(year))
        {
            return Ok(None);
        }
        payload = inner;
    }
    Ok(match view(payload) {
        Py::List => payload
            .as_array()
            .map(|list| list.iter().map(|entry| (entry, None)).collect()),
        Py::Dict(dict) => {
            let pairs = items(dict);
            if pairs
                .iter()
                .any(|(_, values)| !matches!(view(values), Py::List))
            {
                return Ok(None);
            }
            Some(
                pairs
                    .into_iter()
                    .flat_map(|(key, values)| {
                        values
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(move |entry| (entry, Some(key.clone())))
                    })
                    .collect(),
            )
        }
        _ => None,
    })
}

/// A start or end as the normaliser compares them: a number, or a clock
/// time in seconds.
#[derive(Clone, Copy, PartialEq)]
enum Moment {
    Number(f64),
    Clock(f64),
}

fn time_value(value: Option<&Value>) -> Result<Option<Moment>, PayloadError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if matches!(view(value), Py::None | Py::Bool(_)) {
        return Ok(None);
    }
    match py_float(value).map_err(from_read)? {
        Some((number, _)) => Ok(number.is_finite().then_some(Moment::Number(number))),
        None => Ok(py_text(value)
            .ok()
            .and_then(|text| time_fromisoformat(&text))
            .map(|clock| {
                let (h, m, s, us) = clock.as_hms_micro();
                let whole = u32::from(h) * 3600 + u32::from(m) * 60 + u32::from(s);
                Moment::Clock(f64::from(whole) + f64::from(us) / 1e6)
            })),
    }
}

/// `_session`: a declared session that reads, or `None`.
fn read_session(value: &Value) -> Result<Option<OpenSession>, PayloadError> {
    let Py::Dict(dict) = view(value) else {
        return Ok(None);
    };
    let exchange = match dict.get("exchange").filter(|v| truth(v)) {
        Some(exchange) => code(exchange)?,
        None => String::new(),
    };
    let start = time_value(dict.get("start_time"))?;
    let end = time_value(dict.get("end_time"))?;
    let (Some(start), Some(end)) = (start, end) else {
        return Ok(None);
    };
    if exchange.is_empty() {
        return Ok(None);
    }
    match (start, end) {
        (Moment::Clock(a), Moment::Clock(b)) if a == b => return Ok(None),
        (Moment::Number(a), Moment::Number(b)) if b <= a => return Ok(None),
        (Moment::Clock(_), Moment::Clock(_)) | (Moment::Number(_), Moment::Number(_)) => {}
        _ => return Ok(None),
    }
    let symbol = dict
        .get("symbol")
        .filter(|v| truth(v))
        .map(code)
        .transpose()?;
    let symbols = match dict.get("symbols") {
        Some(list @ Value::Array(items)) if matches!(view(list), Py::List) => {
            let mut set = BTreeSet::new();
            for item in items {
                let text = py_text(item)?;
                let stripped = py_strip(&text);
                if !stripped.is_empty() {
                    set.insert(stripped.to_uppercase());
                }
            }
            (!set.is_empty()).then(|| set.into_iter().collect())
        }
        _ => None,
    };
    Ok(Some(OpenSession {
        exchange,
        start: dict.get("start_time").cloned().unwrap_or(Value::Null),
        end: dict.get("end_time").cloned().unwrap_or(Value::Null),
        symbol,
        symbols,
    }))
}

/// Whether `payload` is nonempty, wholly valid calendar evidence (for
/// `expected_year`, when given) that may replace the calendar held.
///
/// A year's list may run into the year after: Upstox's ends with the next
/// New Year's Day. It is still the list of `expected_year` alone, and must
/// hold a date of it.
///
/// # Errors
///
/// Where Python raises reading the payload.
pub fn is_authoritative(payload: &Value, expected_year: Option<i64>) -> Result<bool, PayloadError> {
    let Some(entries) = entries(payload, expected_year)? else {
        return Ok(false);
    };
    if entries.is_empty() {
        return Ok(false);
    }
    let mut in_year = expected_year.is_none();
    for (entry, _) in entries {
        let Some(day) = entry_date(entry) else {
            return Ok(false);
        };
        if let Some(year) = expected_year {
            let listed = day[..4].parse::<i64>().ok();
            if listed == Some(year) {
                in_year = true;
            } else if listed != year.checked_add(1) {
                return Ok(false);
            }
        }
        if let Py::Dict(dict) = view(entry) {
            for key in ["closed_exchanges", "open_exchanges"] {
                if dict.get(key).is_some_and(|v| !matches!(view(v), Py::List)) {
                    return Ok(false);
                }
            }
            if let Some(Value::Array(sessions)) = dict.get("open_exchanges") {
                for session in sessions {
                    if read_session(session)?.is_none() {
                        return Ok(false);
                    }
                }
            }
        }
    }
    Ok(in_year)
}

/// The calendar's rows, one per date in date order, closures merged.
///
/// A row with no structure (a bare date) closes the exchange it is listed
/// under, or every exchange. A structured row that closes nothing closes
/// every exchange, unless it is a settlement holiday. A declared session
/// that does not read closes its exchange.
///
/// # Errors
///
/// Where Python raises reading the payload.
pub fn normalise(payload: &Value) -> Result<Vec<CalendarRow>, PayloadError> {
    let mut dates: BTreeMap<String, CalendarRow> = BTreeMap::new();
    for (entry, exchange) in entries(payload, None)?.unwrap_or_default() {
        let Some(day) = entry_date(entry) else {
            continue;
        };
        let dict = match view(entry) {
            Py::Dict(dict) => Some(dict),
            _ => None,
        };
        let get = |key: &str| dict.and_then(|dict| dict.get(key));
        let kind = match get("holiday_type").filter(|v| truth(v)) {
            Some(kind) => code(kind)?,
            None => "TRADING_HOLIDAY".to_owned(),
        };
        let structured = ["closed_exchanges", "open_exchanges", "holiday_type"]
            .into_iter()
            .any(|key| get(key).is_some());
        let mut closed = BTreeSet::new();
        if structured {
            if let Some(Value::Array(values)) =
                get("closed_exchanges").filter(|v| matches!(view(v), Py::List))
            {
                for value in values {
                    let text = py_text(value)?;
                    let stripped = py_strip(&text);
                    if !stripped.is_empty() {
                        closed.insert(stripped.to_uppercase());
                    }
                }
            }
        } else {
            closed.insert(match &exchange {
                Some(key) => code(key)?,
                None => "*".to_owned(),
            });
        }
        let mut openings = Vec::new();
        if let Some(Value::Array(candidates)) =
            get("open_exchanges").filter(|v| matches!(view(v), Py::List))
        {
            for candidate in candidates {
                if let Some(session) = read_session(candidate)? {
                    openings.push(session);
                } else if let Py::Dict(session) = view(candidate)
                    && let Some(exchange) = session.get("exchange").filter(|v| truth(v))
                {
                    closed.insert(code(exchange)?);
                }
            }
        }
        if structured && closed.is_empty() && kind != "SETTLEMENT_HOLIDAY" {
            closed.insert("*".to_owned());
        }
        let description = get("description").filter(|v| truth(v)).map(py_text);
        let row = dates.entry(day.clone()).or_insert_with(|| CalendarRow {
            date: day,
            description: String::new(),
            holiday_type: kind.clone(),
            closed: BTreeSet::new(),
            open: Vec::new(),
        });
        if row.description.is_empty() {
            row.description = description.transpose()?.unwrap_or_default();
        }
        if kind == "SPECIAL_SESSION" || row.holiday_type == "SETTLEMENT_HOLIDAY" {
            row.holiday_type = kind;
        }
        row.closed.extend(closed);
        for session in openings {
            if !row.open.contains(&session) {
                row.open.push(session);
            }
        }
    }
    Ok(dates.into_values().collect())
}

/// An exchange code as the calendar files it: trimmed, upper-cased, and the
/// index segments under their exchange.
#[must_use]
pub fn calendar_exchange(exchange: &str) -> String {
    let code = py_strip(exchange).to_uppercase();
    match code.as_str() {
        "NSE_INDEX" => "NSE".to_owned(),
        "BSE_INDEX" => "BSE".to_owned(),
        "MCX_INDEX" => "MCX".to_owned(),
        _ => code,
    }
}

/// The dates `exchange` (Python's `str(exchange or "NSE")`) does not trade at
/// all: closed for it or for every exchange, with no session of its own.
///
/// # Errors
///
/// Where Python raises reading the payload.
pub fn holiday_dates(payload: &Value, exchange: &str) -> Result<Vec<String>, PayloadError> {
    let name = calendar_exchange(exchange);
    Ok(normalise(payload)?
        .into_iter()
        .filter(|row| {
            (row.closed.contains("*") || row.closed.contains(&name))
                && !row.open.iter().any(|session| session.exchange == name)
        })
        .map(|row| row.date)
        .collect())
}

/// A start or end as an IST clock time: a number is a Unix time (in
/// milliseconds from 1e11 up), text a number or an ISO time.
fn calendar_time(value: &Value) -> Result<Option<Time>, PayloadError> {
    match view(value) {
        Py::Int(..) | Py::Float(_) => {
            let epoch = py_float(value)
                .map_err(from_read)?
                .map_or(f64::NAN, |(f, _)| f);
            Ok(epoch_clock(epoch))
        }
        Py::Str(text) => {
            let text = py_strip(text);
            if text.is_empty() {
                return Ok(None);
            }
            Ok(match parse_float(text) {
                Some(number) => epoch_clock(number),
                None => time_fromisoformat(text),
            })
        }
        _ => Ok(None),
    }
}

/// `datetime.fromtimestamp(epoch, IST).time()`, `None` out of range.
fn epoch_clock(epoch: f64) -> Option<Time> {
    if !epoch.is_finite() {
        return None;
    }
    let epoch = if epoch.abs() >= 100_000_000_000.0 {
        epoch / 1000.0
    } else {
        epoch
    };
    let mut seconds = epoch.trunc();
    let mut micros = (epoch.fract() * 1e6).round_ties_even();
    if micros >= 1e6 {
        micros -= 1e6;
        seconds += 1.0;
    } else if micros < 0.0 {
        micros += 1e6;
        seconds -= 1.0;
    }
    // Outside the i64 range CPython raises before converting.
    #[allow(clippy::cast_precision_loss)]
    if !(seconds >= i64::MIN as f64 && seconds < i64::MAX as f64) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let utc = OffsetDateTime::from_unix_timestamp(seconds as i64).ok()?;
    let ist = utc.checked_add(Duration::minutes(330))?;
    if utc.year() < 1 || !(1..=9999).contains(&ist.year()) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let micros = micros as u32;
    Time::from_hms_micro(ist.hour(), ist.minute(), ist.second(), micros).ok()
}

/// What the strategy scheduler keeps of each row of a normalised calendar.
///
/// A session whose start or end does not read as a clock time, that ends
/// when it starts, or that runs past midnight for longer than 12 hours,
/// closes its exchange instead.
///
/// # Errors
///
/// Where Python raises reading a start or end.
pub fn scheduler_days(rows: &[CalendarRow]) -> Result<Vec<SchedulerDay>, PayloadError> {
    let mut days = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(date) = date_fromisoformat(&row.date) else {
            continue;
        };
        let mut closed: BTreeSet<String> =
            row.closed.iter().map(|c| calendar_exchange(c)).collect();
        let mut sessions: Vec<SchedulerSession> = Vec::new();
        for raw in &row.open {
            let exchange = calendar_exchange(&raw.exchange);
            let start = calendar_time(&raw.start)?;
            let end = calendar_time(&raw.end)?;
            let (Some(start), Some(end)) = (start, end) else {
                if !exchange.is_empty() {
                    closed.insert(exchange);
                }
                continue;
            };
            let overnight = end < start && Duration::DAY - (start - end) > Duration::hours(12);
            if end == start || overnight {
                if !exchange.is_empty() {
                    closed.insert(exchange);
                }
                continue;
            }
            let mut symbols = BTreeSet::new();
            symbols.insert(py_strip(raw.symbol.as_deref().unwrap_or_default()).to_uppercase());
            for symbol in raw.symbols.iter().flatten() {
                symbols.insert(py_strip(symbol).to_uppercase());
            }
            symbols.remove("");
            let session = SchedulerSession {
                exchange,
                start,
                end,
                symbols: symbols.into_iter().collect(),
            };
            if !session.exchange.is_empty() && !sessions.contains(&session) {
                sessions.push(session);
            }
        }
        days.push(SchedulerDay {
            date,
            closed,
            sessions,
        });
    }
    Ok(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_read_as_python_reads_them() {
        for (text, iso) in [
            ("2026-01-01", Some("2026-01-01")),
            ("20260101xx", Some("2026-01-01")),
            ("2026W011", Some("2025-12-29")),
            ("2026-W53", Some("2026-12-28")),
            ("2027-W53", None),
            ("2026-1-01x", None),
            ("0000-01-01", None),
        ] {
            assert_eq!(
                date_fromisoformat(text).map(|d| d.to_string()).as_deref(),
                iso,
                "{text}"
            );
        }
    }

    #[test]
    fn iso_times_read_as_python_reads_them() {
        for (text, ok) in [
            ("09:15", true),
            ("0930", true),
            ("09", true),
            ("T0930", true),
            ("09:15:30,5", true),
            ("09:15:30+05:30:15.5", true),
            ("24:00", true),
            ("09:15:30.", false),
            ("09:15:30z", false),
            ("09:15:30 ", false),
            ("24:00:01", false),
            ("09:15:30+24:00", false),
            ("09:1", false),
        ] {
            assert_eq!(time_fromisoformat(text).is_some(), ok, "{text}");
        }
    }
}
