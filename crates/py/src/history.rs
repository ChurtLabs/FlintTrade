//! Bindings for `flinttrade_core::history`: the historical-data maths.
//!
//! Dates cross as ISO text (`YYYY-MM-DD`, years 1 to 9999) and instants as
//! integer microseconds since the Unix epoch. Lists of expiries, bars and
//! timestamps answer by position, so Python hands back its own objects. The
//! normaliser and the aggregation read the caller's Python objects here,
//! with Python's own `bool()`, `float()`, `str()` and `repr()`; their faults
//! come back as codes and the caller words them.

use pyo3::exceptions::{PyOverflowError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};

use flinttrade_core::data::time::unix_micros;
use flinttrade_core::history::aggregate::{
    Num, SumOverflow, first_max, first_min, group_bars, py_sum,
};
use flinttrade_core::history::chunks::{self, ChunkFault};
use flinttrade_core::history::manifest::{
    self, Conflicts, Contributor, Mode, Policy, Priority, Session, Slot, SourceBar, Status, Stop,
};
use flinttrade_core::history::normalise::{self, Host, Item, Note, Options};
use flinttrade_core::history::{DateFault, expiry, intervals};
use time::{Date, Month};

use crate::data::{instant, interval, wall_time};

fn iso(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

/// An ISO date (`YYYY-MM-DD`) as Python's `date.isoformat()` writes it.
fn day(text: &str) -> PyResult<Date> {
    let bad = || PyValueError::new_err(format!("not an ISO date: {text:?}"));
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return Err(bad());
    }
    let number = |range: std::ops::Range<usize>| -> PyResult<u16> {
        let part = &text[range];
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        part.parse().map_err(|_| bad())
    };
    let (year, month, date) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let month = u8::try_from(month)
        .ok()
        .and_then(|m| Month::try_from(m).ok())
        .ok_or_else(bad)?;
    let date = Date::from_calendar_date(
        i32::from(year),
        month,
        u8::try_from(date).map_err(|_| bad())?,
    )
    .map_err(|_| bad())?;
    if year == 0 {
        return Err(bad());
    }
    Ok(date)
}

/// Python's `OverflowError` text for a date fault.
fn date_message(fault: DateFault) -> String {
    match fault {
        DateFault::OutOfRange => "date value out of range".to_owned(),
        DateFault::TooManyDays(days) => format!("days={days}; must have magnitude <= 999999999"),
    }
}

fn date_error(fault: DateFault) -> PyErr {
    PyOverflowError::new_err(date_message(fault))
}

fn chunk_error(fault: ChunkFault) -> PyErr {
    match fault {
        ChunkFault::NoDays => PyValueError::new_err("chunk_days must be at least 1"),
        ChunkFault::Date(fault) => date_error(fault),
    }
}

/// ISO date chunks.
type Chunks = Vec<(String, String)>;

/// Roll periods: `(position, start, end, roll)`.
type Periods = Vec<(usize, String, String, bool)>;

/// Six Python values, as the publication's tuples cross.
type Six<'py> = (
    Bound<'py, PyAny>,
    Bound<'py, PyAny>,
    Bound<'py, PyAny>,
    Bound<'py, PyAny>,
    Bound<'py, PyAny>,
    Bound<'py, PyAny>,
);

fn iso_pairs(chunks: Vec<(Date, Date)>) -> Chunks {
    chunks
        .into_iter()
        .map(|(start, end)| (iso(start), iso(end)))
        .collect()
}

// ---------------------------------------------------------------------------
// Intervals and the download plan
// ---------------------------------------------------------------------------

/// A broker's interval choices from its declared intraday minutes and
/// calendar codes.
#[pyfunction]
fn history_interval_choices(minutes: Vec<i64>, calendar: Vec<String>) -> Vec<String> {
    let calendar: Vec<&str> = calendar.iter().map(String::as_str).collect();
    intervals::interval_choices(&minutes, &calendar)
}

/// The intervals every list holds, in the first list's order.
#[pyfunction]
fn history_common_intervals(lists: Vec<Vec<String>>) -> Vec<String> {
    intervals::common_intervals(&lists)
}

/// The interval spelling a download sends (`1d` is `D`).
#[pyfunction]
fn history_canonical_interval(code: &str) -> String {
    intervals::canonical_interval(code).to_owned()
}

/// Whether an interval code is one the broker serves in intraday chunks.
#[pyfunction]
fn history_is_intraday(code: &str) -> bool {
    intervals::is_intraday(code)
}

/// `[(start, end), ...]` ISO chunks of at most `days` days over
/// `start..=end`. Raises `ValueError` for `days` under 1 and
/// `OverflowError` where Python's dates overflow.
#[pyfunction]
fn history_date_chunks(start: &str, end: &str, days: i64) -> PyResult<Chunks> {
    chunks::date_chunks(day(start)?, day(end)?, days)
        .map(iso_pairs)
        .map_err(chunk_error)
}

/// `(canonical interval, chunks)` for a download; chunks are `None` when
/// the start is after the end.
#[pyfunction]
fn history_download_plan(
    interval: &str,
    start: &str,
    end: &str,
    intraday_days: i64,
    daily_days: i64,
) -> PyResult<(String, Option<Chunks>)> {
    let plan = chunks::plan_download(interval, day(start)?, day(end)?, intraday_days, daily_days)
        .map_err(chunk_error)?;
    let chunks = (!plan.backwards).then(|| iso_pairs(plan.chunks));
    Ok((plan.interval, chunks))
}

/// Positions of the chunk bars to keep: the first per timestamp, by
/// timestamp.
#[pyfunction]
fn history_combine(timestamps: Vec<String>) -> Vec<usize> {
    chunks::combine(&timestamps)
}

// ---------------------------------------------------------------------------
// Expiries
// ---------------------------------------------------------------------------

/// An expiry's ISO date, or `None` when it does not read as one.
#[pyfunction]
fn history_read_expiry(text: &str) -> Option<String> {
    expiry::read_expiry(text).map(iso)
}

/// `[(position, ISO date), ...]` for the expiries that read, by date.
#[pyfunction]
fn history_dated_expiries(listed: Vec<String>) -> Vec<(usize, String)> {
    expiry::dated_expiries(&listed)
        .into_iter()
        .map(|(index, date)| (index, iso(date)))
        .collect()
}

/// The position of the first expiry on or after `reference` (ISO), if any.
#[pyfunction]
fn history_nearest_expiry(listed: Vec<String>, reference: &str) -> PyResult<Option<usize>> {
    Ok(expiry::nearest_expiry(&listed, day(reference)?))
}

/// Positions of the weekly expiries.
#[pyfunction]
fn history_weekly_expiries(listed: Vec<String>) -> Vec<usize> {
    expiry::weekly_expiries(&listed)
}

/// Positions of the monthly expiries.
#[pyfunction]
fn history_monthly_expiries(listed: Vec<String>) -> Vec<usize> {
    expiry::monthly_expiries(&listed)
}

/// The futures symbol for an underlying and expiry text
/// (`{UNDERLYING}FUT` when the expiry does not read).
#[pyfunction]
fn history_futures_symbol(underlying: &str, expiry_text: &str) -> String {
    expiry::futures_symbol(underlying, expiry::read_expiry(expiry_text))
}

/// The continuous-futures roll plan: `([(position, start, end, roll),
/// ...], overflow)`, where `overflow` is the `OverflowError` text that
/// stops the plan after those periods, or `None`.
#[pyfunction]
fn history_roll_plan(
    listed: Vec<String>,
    start: &str,
    end: &str,
) -> PyResult<(Periods, Option<String>)> {
    let (periods, fault) = expiry::roll_plan(&listed, day(start)?, day(end)?);
    let periods = periods
        .into_iter()
        .map(|p| (p.expiry, iso(p.start), iso(p.end), p.roll))
        .collect();
    Ok((periods, fault.map(date_message)))
}

// ---------------------------------------------------------------------------
// The normaliser
// ---------------------------------------------------------------------------

/// The standard field a provider's column name stands for (its alias, else
/// the name lower-cased).
#[pyfunction]
fn history_column_name(key: &str) -> String {
    normalise::column_name(key)
}

/// Python's object protocol for the normaliser.
struct PyHost<'py> {
    py: Python<'py>,
    instant: Bound<'py, PyAny>,
}

impl<'py> Host for PyHost<'py> {
    type Value = Bound<'py, PyAny>;
    type Error = PyErr;

    fn items(&mut self, row: &Self::Value) -> PyResult<Vec<Item<Self::Value>>> {
        let mut items = Vec::new();
        for item in row.call_method0("items")?.try_iter()? {
            let (key, value): (Bound<'py, PyAny>, Bound<'py, PyAny>) = item?.extract()?;
            let text = if key.is_instance_of::<PyString>() {
                key.extract::<String>().ok()
            } else {
                // Python lower-cases every key; one that is not text never
                // names a field, unless lower-casing it raises.
                key.call_method0("lower")?;
                None
            };
            items.push((text, value));
        }
        Ok(items)
    }

    fn truth(&mut self, value: &Self::Value) -> PyResult<bool> {
        value.is_truthy()
    }

    fn float(&mut self, value: &Self::Value) -> PyResult<f64> {
        self.py
            .get_type::<PyFloat>()
            .call1((value,))?
            .extract::<f64>()
    }

    fn text(&mut self, value: Option<&Self::Value>) -> PyResult<Self::Value> {
        match value {
            Some(value) => Ok(value.str()?.into_any()),
            None => Ok(PyString::new(self.py, "").into_any()),
        }
    }

    fn display(&mut self, value: &Self::Value) -> PyResult<String> {
        Ok(value.str()?.to_string())
    }

    fn repr(&mut self, value: &Self::Value) -> PyResult<String> {
        Ok(value.repr()?.to_string())
    }

    fn strip_upper(&mut self, value: &Self::Value) -> PyResult<String> {
        value
            .call_method0("strip")?
            .call_method0("upper")?
            .extract::<String>()
    }

    fn instant(&mut self, value: &Self::Value) -> PyResult<Option<i64>> {
        self.instant.call1((value,))?.extract()
    }

    fn caught(&self, error: &PyErr, type_errors: bool) -> Option<String> {
        let caught = error.is_instance_of::<PyValueError>(self.py)
            || (type_errors && error.is_instance_of::<PyTypeError>(self.py));
        caught.then(|| error.value(self.py).to_string())
    }
}

/// A whole float as a Python int.
fn whole<'py>(py: Python<'py>, value: f64) -> PyResult<Bound<'py, PyAny>> {
    PyFloat::new(py, value).call_method0("__int__")
}

type NormaliseAnswer<'py> = (Vec<Bound<'py, PyTuple>>, usize, Vec<Bound<'py, PyTuple>>);

/// Runs the normaliser over Python rows (any iterable of mappings).
///
/// `instant(value)` answers the microseconds a time names, or `None`.
/// Answers `(bars, dropped, notes)`: each bar
/// `(timestamp, open, high, low, close, volume, oi, symbol, exchange)`;
/// each note `("missing", row_text)`, `("bad_time", repr, reason or None)`,
/// `("non_numeric", timestamp, reason)` or `("invalid", timestamp,
/// fault_code, open, high, low, close, volume, oi)`. Raises what Python's
/// normaliser raised: the rows' own errors, `OverflowError` for an
/// infinite volume or open interest and `ValueError("not a decimal
/// number")` for a number the bar check cannot read.
#[pyfunction]
#[pyo3(signature = (rows, symbol, exchange, interval, cutoff, drop_invalid, forward_fill, instant))]
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn history_normalise<'py>(
    py: Python<'py>,
    rows: &Bound<'py, PyAny>,
    symbol: &Bound<'py, PyAny>,
    exchange: &Bound<'py, PyAny>,
    interval: &Bound<'py, PyAny>,
    cutoff: bool,
    drop_invalid: bool,
    forward_fill: bool,
    instant: Bound<'py, PyAny>,
) -> PyResult<NormaliseAnswer<'py>> {
    // `interval in {...}` hashes the interval first.
    interval.hash()?;
    let code = if interval.is_instance_of::<PyString>() {
        interval.extract::<String>().ok()
    } else {
        None
    };
    let options = Options::new(code.as_deref(), cutoff, drop_invalid, forward_fill);
    let mut host = PyHost { py, instant };
    let result = normalise::normalise(&mut host, rows.try_iter()?, symbol, exchange, options)
        .map_err(|stop| match stop {
            normalise::Stop::Host(error) => error,
            normalise::Stop::InfiniteInt => {
                PyOverflowError::new_err("cannot convert float infinity to integer")
            }
            normalise::Stop::NotDecimal => PyValueError::new_err("not a decimal number"),
        })?;
    let bars = result
        .bars
        .into_iter()
        .map(|bar| {
            PyTuple::new(
                py,
                [
                    bar.timestamp.into_pyobject(py)?.into_any(),
                    PyFloat::new(py, bar.open).into_any(),
                    PyFloat::new(py, bar.high).into_any(),
                    PyFloat::new(py, bar.low).into_any(),
                    PyFloat::new(py, bar.close).into_any(),
                    whole(py, bar.volume)?,
                    whole(py, bar.oi)?,
                    bar.symbol,
                    bar.exchange,
                ],
            )
        })
        .collect::<PyResult<Vec<_>>>()?;
    let notes = result
        .notes
        .into_iter()
        .map(|note| note_tuple(py, note))
        .collect::<PyResult<Vec<_>>>()?;
    Ok((bars, result.dropped, notes))
}

fn note_tuple(py: Python<'_>, note: Note) -> PyResult<Bound<'_, PyTuple>> {
    let text = |value: &str| PyString::new(py, value).into_any();
    let items: Vec<Bound<'_, PyAny>> = match note {
        Note::MissingTimestamp { row } => vec![text("missing"), text(&row)],
        Note::BadTimestamp { repr, reason } => vec![
            text("bad_time"),
            text(&repr),
            reason.into_pyobject(py)?.into_any(),
        ],
        Note::NonNumeric { timestamp, reason } => {
            vec![text("non_numeric"), text(&timestamp), text(&reason)]
        }
        Note::Invalid {
            timestamp,
            fault,
            prices,
            volume,
            oi,
        } => {
            let mut items = vec![text("invalid"), text(&timestamp), text(fault.code())];
            items.extend(prices.iter().map(|p| PyFloat::new(py, *p).into_any()));
            items.push(whole(py, volume)?);
            items.push(whole(py, oi)?);
            items
        }
    };
    PyTuple::new(py, items)
}

// ---------------------------------------------------------------------------
// Aggregation
// ---------------------------------------------------------------------------

/// A Python value as a plain number for aggregation.
fn plain(value: &Bound<'_, PyAny>) -> PyResult<Num> {
    if value.is_instance_of::<PyBool>() {
        return Ok(Num::Int(i128::from(value.is_truthy()?)));
    }
    if value.is_instance_of::<PyInt>() {
        return value.extract::<i128>().map(Num::Int);
    }
    if value.is_instance_of::<PyFloat>() {
        return value.extract::<f64>().map(Num::Float);
    }
    Err(PyTypeError::new_err(format!(
        "aggregate_bars takes int or float prices and volumes, not {}",
        value.get_type().name()?
    )))
}

fn number<'py>(py: Python<'py>, value: Num) -> PyResult<Bound<'py, PyAny>> {
    Ok(match value {
        Num::Int(int) => int.into_pyobject(py)?.into_any(),
        Num::Float(float) => PyFloat::new(py, float).into_any(),
    })
}

fn sum_error(_: SumOverflow) -> PyErr {
    PyOverflowError::new_err("volume sum past 128 bits")
}

/// Merges bars into `interval_seconds` bars on the grid from
/// `session_open`, given each bar's time in microseconds. Answers
/// `[(open_us, merged), ...]` by open, each merged dict with the keys
/// `timestamp` (the group's first bar's, for the caller to relabel),
/// `symbol`, `exchange`, `open`, `high`, `low`, `close`, `volume` and `oi`.
/// Prices and volumes must be ints or floats (`TypeError` otherwise).
#[pyfunction]
fn history_aggregate<'py>(
    py: Python<'py>,
    bars: Vec<Bound<'py, PyAny>>,
    times_us: Vec<i64>,
    interval_seconds: u32,
    session_open: &str,
) -> PyResult<Vec<(i64, Bound<'py, PyDict>)>> {
    if bars.len() != times_us.len() {
        return Err(PyValueError::new_err("one time per bar"));
    }
    let interval = interval(interval_seconds)?;
    let session_open = wall_time(session_open)?;
    let times = times_us
        .iter()
        .map(|us| instant(*us))
        .collect::<PyResult<Vec<_>>>()?;
    let mut merged = Vec::new();
    for (open, members) in group_bars(&times, interval, session_open) {
        let group: Vec<&Bound<'py, PyAny>> = members.iter().map(|i| &bars[*i]).collect();
        let (first, last) = (group[0], group[group.len() - 1]);
        let row = PyDict::new(py);
        row.set_item("timestamp", first.get_item("timestamp")?)?;
        row.set_item("symbol", first.call_method1("get", ("symbol", ""))?)?;
        row.set_item("exchange", first.call_method1("get", ("exchange", ""))?)?;
        row.set_item("open", first.get_item("open")?)?;
        for (name, pick) in [
            ("high", first_max as fn(&[Num]) -> Option<usize>),
            ("low", first_min),
        ] {
            let values = group
                .iter()
                .map(|bar| bar.get_item(name))
                .collect::<PyResult<Vec<_>>>()?;
            let numbers = values.iter().map(plain).collect::<PyResult<Vec<_>>>()?;
            row.set_item(name, &values[pick(&numbers).unwrap_or(0)])?;
        }
        row.set_item("close", last.get_item("close")?)?;
        let mut volumes = Vec::new();
        for bar in &group {
            let volume = bar.call_method1("get", ("volume", 0))?;
            volumes.push(if volume.is_truthy()? {
                plain(&volume)?
            } else {
                Num::Int(0)
            });
        }
        row.set_item("volume", number(py, py_sum(&volumes).map_err(sum_error)?)?)?;
        let oi = last.call_method1("get", ("oi", 0))?;
        if oi.is_truthy()? {
            row.set_item("oi", oi)?;
        } else {
            row.set_item("oi", 0)?;
        }
        merged.push((unix_micros(open), row));
    }
    Ok(merged)
}

// ---------------------------------------------------------------------------
// The history publication
// ---------------------------------------------------------------------------

/// A slot crosses as `(True, value)` or `(False, error_number)`.
fn slot<'py, T>(
    value: &Bound<'py, PyAny>,
    read: impl FnOnce(&Bound<'py, PyAny>) -> PyResult<T>,
) -> PyResult<Slot<T>> {
    let (ok, inner): (bool, Bound<'py, PyAny>) = value.extract()?;
    if ok {
        read(&inner).map(Ok)
    } else {
        Ok(Err(inner.extract()?))
    }
}

fn optional_text(value: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
    value.extract()
}

fn list<'py>(value: &Bound<'py, PyAny>) -> PyResult<Vec<Bound<'py, PyAny>>> {
    Ok(value.cast::<PyList>()?.iter().collect())
}

fn read_policy(policy: &Bound<'_, PyAny>) -> PyResult<Policy> {
    let (mode, identical, conflicts, revision, priority, sessions): Six<'_> = policy.extract()?;
    Ok(Policy {
        mode: slot(&mode, |v| {
            Ok(match optional_text(v)?.as_deref() {
                Some("single") => Some(Mode::Single),
                Some("priority_fill_gaps") => Some(Mode::PriorityFillGaps),
                _ => None,
            })
        })?,
        identical_only: slot(&identical, |v| v.extract())?,
        conflicts: slot(&conflicts, |v| {
            Ok(match optional_text(v)?.as_deref() {
                Some("reject") => Some(Conflicts::Reject),
                Some("prefer_priority") => Some(Conflicts::PreferPriority),
                _ => None,
            })
        })?,
        revision: slot(&revision, |_| Ok(()))?,
        priority: slot(&priority, |v| {
            let (items, distinct): (Option<Vec<Option<String>>>, Bound<'_, PyAny>) = v.extract()?;
            Ok(Priority {
                items,
                distinct: slot(&distinct, |d| d.extract())?,
            })
        })?,
        sessions: slot(&sessions, |v| {
            if v.is_none() {
                return Ok(None);
            }
            list(v)?
                .iter()
                .map(|session| {
                    let (start, end): (Bound<'_, PyAny>, Bound<'_, PyAny>) = session.extract()?;
                    Ok(Session {
                        start: slot(&start, |s| s.extract())?,
                        end: slot(&end, |e| e.extract())?,
                    })
                })
                .collect::<PyResult<Vec<_>>>()
                .map(Some)
        })?,
    })
}

type BarTuple = (
    String,
    i64,
    [f64; 4],
    Option<f64>,
    Option<f64>,
    Option<(String, i64)>,
);

fn read_contributor(value: &Bound<'_, PyAny>) -> PyResult<Contributor> {
    let (source, identity, retrieved, revision, status, bars): Six<'_> = value.extract()?;
    Ok(Contributor {
        source: slot(&source, |v| v.extract())?,
        same_identity: slot(&identity, |v| v.extract())?,
        retrieved: slot(&retrieved, |v| v.extract())?,
        revision: slot(&revision, |_| Ok(()))?,
        status: slot(&status, |v| {
            Ok(optional_text(v)?.as_deref().and_then(Status::from_code))
        })?,
        bars: slot(&bars, |v| {
            list(v)?
                .iter()
                .map(|bar| {
                    slot(bar, |b| {
                        let (timestamp, at, prices, volume, oi, published): BarTuple =
                            b.extract()?;
                        Ok(SourceBar {
                            timestamp,
                            at,
                            prices,
                            volume,
                            oi,
                            published,
                        })
                    })
                })
                .collect()
        })?,
    })
}

type Pair = (usize, usize);
type PublishAnswer = (
    Vec<(Vec<usize>, usize, &'static str)>,
    Vec<usize>,
    Vec<Pair>,
    Vec<(String, Pair, Pair)>,
    usize,
    Vec<String>,
    &'static str,
);

/// Merges a history publication. `interval_seconds` is the validated
/// identity's; `policy` and `contributors` are the caller's validated
/// parts, each slot `(True, value)` or `(False, error_number)`:
///
/// - policy: `(mode, identical_only, conflicts, revision, (items or None,
///   distinct), sessions or None)`, sessions as `(start_us, end_us)`;
/// - contributors: a list of `(source_id, same_identity, retrieved_us,
///   revision, status, bars)`, each bar `(timestamp, at_us, (open, high,
///   low, close), volume, oi, (published_at, published_us) or None)`.
///
/// Answers `("ok", (partitions, order, chosen, conflicts, expected,
/// missing, status))`, `("refused", code)` or `("raised", error_number)`.
#[pyfunction]
fn history_publish<'py>(
    py: Python<'py>,
    interval_seconds: &Bound<'py, PyAny>,
    policy: &Bound<'py, PyAny>,
    contributors: &Bound<'py, PyAny>,
) -> PyResult<(&'static str, Bound<'py, PyAny>)> {
    // An interval past 64 bits is past every session's length.
    let interval = interval_seconds.extract::<i64>().unwrap_or(i64::MAX);
    let policy = read_policy(policy)?;
    let contributors = slot(contributors, |v| {
        list(v)?.iter().map(read_contributor).collect()
    })?;
    match manifest::publish(interval, &policy, &contributors) {
        Ok(publication) => {
            let answer: PublishAnswer = (
                publication
                    .partitions
                    .into_iter()
                    .map(|p| (p.bars, p.duplicates, p.status.code()))
                    .collect(),
                publication.order,
                publication.chosen,
                publication
                    .conflicts
                    .into_iter()
                    .map(|c| (c.timestamp, c.selected, c.other))
                    .collect(),
                publication.expected,
                publication.missing,
                publication.status.code(),
            );
            Ok(("ok", answer.into_pyobject(py)?.into_any()))
        }
        Err(Stop::Refused(refusal)) => {
            Ok(("refused", refusal.code().into_pyobject(py)?.into_any()))
        }
        Err(Stop::Raised(id)) => Ok(("raised", id.into_pyobject(py)?.into_any())),
    }
}

pub fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(history_interval_choices, module)?)?;
    module.add_function(wrap_pyfunction!(history_common_intervals, module)?)?;
    module.add_function(wrap_pyfunction!(history_canonical_interval, module)?)?;
    module.add_function(wrap_pyfunction!(history_is_intraday, module)?)?;
    module.add_function(wrap_pyfunction!(history_date_chunks, module)?)?;
    module.add_function(wrap_pyfunction!(history_download_plan, module)?)?;
    module.add_function(wrap_pyfunction!(history_combine, module)?)?;
    module.add_function(wrap_pyfunction!(history_read_expiry, module)?)?;
    module.add_function(wrap_pyfunction!(history_dated_expiries, module)?)?;
    module.add_function(wrap_pyfunction!(history_nearest_expiry, module)?)?;
    module.add_function(wrap_pyfunction!(history_weekly_expiries, module)?)?;
    module.add_function(wrap_pyfunction!(history_monthly_expiries, module)?)?;
    module.add_function(wrap_pyfunction!(history_futures_symbol, module)?)?;
    module.add_function(wrap_pyfunction!(history_roll_plan, module)?)?;
    module.add_function(wrap_pyfunction!(history_column_name, module)?)?;
    module.add_function(wrap_pyfunction!(history_normalise, module)?)?;
    module.add_function(wrap_pyfunction!(history_aggregate, module)?)?;
    module.add_function(wrap_pyfunction!(history_publish, module)?)?;
    Ok(())
}
