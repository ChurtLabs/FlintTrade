//! Bindings for `flinttrade_core::data`: the market-data filters and the
//! time convention for bars and ticks.
//!
//! Instants cross as integer microseconds since the Unix epoch, durations as
//! integer microseconds, and prices as Python numbers, decimal strings or
//! `decimal.Decimal`. Every check returns `"ok"` or a stable fault code.

use std::str::FromStr;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyFloat};

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::bar::{Bar, BarFault, check_ascending, check_bar};
use flinttrade_core::data::fresh::{
    AgeFault, LIVE_MAX_AGE, MAX_CLOCK_SKEW, TICK_MAX_AGE, bar_max_age, check_age, check_bar_ready,
    check_live, check_tick,
};
use flinttrade_core::data::time::{
    BarInterval, TimeFault, bar_end, bar_open, from_unix_micros, instant_from_epoch, parse_instant,
    unix_micros,
};
use flinttrade_core::instrument::{InstrumentKind, PriceSign};
use flinttrade_core::ist::IstDateTime;
use time::{Duration, Time};

const OK: &str = "ok";

fn answer<E: Copy>(result: Result<(), E>, code: fn(E) -> &'static str) -> &'static str {
    result.err().map_or(OK, code)
}

pub(crate) fn instant(micros: i64) -> PyResult<IstDateTime> {
    from_unix_micros(micros).ok_or_else(|| PyValueError::new_err("instant out of range"))
}

fn optional_instant(micros: Option<i64>) -> PyResult<Option<IstDateTime>> {
    micros.map(instant).transpose()
}

pub(crate) fn interval(seconds: u32) -> PyResult<BarInterval> {
    BarInterval::from_seconds(seconds)
        .ok_or_else(|| PyValueError::new_err("interval must be 1 to 86400 seconds"))
}

fn micros(duration: Duration) -> i64 {
    i64::try_from(duration.whole_microseconds()).unwrap_or(i64::MAX)
}

/// A number from Python: `Ok(None)` when it is NaN or infinite.
fn number(value: &Bound<'_, PyAny>) -> PyResult<Option<Decimal>> {
    if value.is_instance_of::<PyBool>() {
        return Err(PyValueError::new_err("a number is required, not a bool"));
    }
    if let Ok(float) = value.cast::<PyFloat>()
        && !float.value().is_finite()
    {
        return Ok(None);
    }
    let text = value.str()?.to_cow()?.trim().to_owned();
    if matches!(
        text.to_ascii_lowercase().trim_start_matches(['+', '-']),
        "nan" | "snan" | "inf" | "infinity"
    ) {
        return Ok(None);
    }
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .map(Some)
        .map_err(|_| PyValueError::new_err("not a decimal number"))
}

fn optional_number(value: Option<&Bound<'_, PyAny>>) -> PyResult<Option<Option<Decimal>>> {
    value
        .filter(|value| !value.is_none())
        .map(number)
        .transpose()
}

/// The price sign for an instrument named by exchange and kind codes
/// (`"MCX"`, `"FUT"`); positive when neither is given.
fn price_sign(exchange: Option<&str>, kind: Option<&str>) -> PyResult<PriceSign> {
    match (exchange, kind) {
        (None, None) => Ok(PriceSign::Positive),
        (Some(exchange), Some(kind)) => {
            let exchange = Exchange::from_code(exchange)
                .map_err(|_| PyValueError::new_err("unknown exchange code"))?;
            let kind = InstrumentKind::from_code(kind)
                .map_err(|_| PyValueError::new_err("unknown instrument kind code"))?;
            Ok(PriceSign::of(exchange, kind))
        }
        _ => Err(PyValueError::new_err(
            "give both exchange and kind, or neither",
        )),
    }
}

/// Checks one bar's prices, volume and open interest: `"ok"` or a
/// `bar_fault` code.
///
/// Prices must be positive unless `exchange` and `kind` name a commodity
/// future (`"MCX"` and `"FUT"`, say), whose prices may be zero or below.
#[pyfunction]
#[pyo3(signature = (open, high, low, close, volume = None, oi = None, *, exchange = None, kind = None))]
#[allow(clippy::too_many_arguments)]
fn data_check_bar(
    open: &Bound<'_, PyAny>,
    high: &Bound<'_, PyAny>,
    low: &Bound<'_, PyAny>,
    close: &Bound<'_, PyAny>,
    volume: Option<&Bound<'_, PyAny>>,
    oi: Option<&Bound<'_, PyAny>>,
    exchange: Option<&str>,
    kind: Option<&str>,
) -> PyResult<&'static str> {
    let sign = price_sign(exchange, kind)?;
    let prices = [number(open)?, number(high)?, number(low)?, number(close)?];
    let (volume, oi) = (optional_number(volume)?, optional_number(oi)?);
    let [Some(open), Some(high), Some(low), Some(close)] = prices else {
        return Ok(BarFault::NotFinite.code());
    };
    if matches!(volume, Some(None)) || matches!(oi, Some(None)) {
        return Ok(BarFault::NotFinite.code());
    }
    let bar = Bar {
        open,
        high,
        low,
        close,
        volume: volume.flatten(),
        oi: oi.flatten(),
    };
    Ok(answer(check_bar(&bar, sign), BarFault::code))
}

/// Whether a bar opening at `current_us` may follow one opening at
/// `previous_us`: `"ok"` or `"not_ascending"`.
#[pyfunction]
fn data_check_ascending(previous_us: i64, current_us: i64) -> PyResult<&'static str> {
    Ok(answer(
        check_ascending(instant(previous_us)?, instant(current_us)?),
        |fault| fault.code(),
    ))
}

fn read(result: Result<IstDateTime, TimeFault>) -> (&'static str, Option<i64>) {
    match result {
        Ok(moment) => (OK, Some(unix_micros(moment))),
        Err(fault) => (fault.code(), None),
    }
}

/// Reads a timestamp written as text: `("ok", micros)` or
/// `(time_fault code, None)`.
#[pyfunction]
fn data_parse_instant(text: &str) -> (&'static str, Option<i64>) {
    read(parse_instant(text))
}

/// Reads an epoch number in any unit: `("ok", micros)` or
/// `(time_fault code, None)`.
#[pyfunction]
fn data_instant_from_epoch(epoch: &Bound<'_, PyAny>) -> PyResult<(&'static str, Option<i64>)> {
    Ok(match number(epoch)? {
        Some(epoch) => read(instant_from_epoch(epoch)),
        None => (TimeFault::Unreadable.code(), None),
    })
}

/// The length in seconds of an interval code such as `5m`, `1h` or `D`.
///
/// Raises `ValueError` for an unknown code.
#[pyfunction]
fn data_bar_interval_seconds(code: &str) -> PyResult<u32> {
    BarInterval::from_code(code)
        .map(BarInterval::seconds)
        .map_err(|error| {
            PyValueError::new_err(format!("unknown {} code {:?}", error.kind, error.value))
        })
}

pub(crate) fn wall_time(text: &str) -> PyResult<Time> {
    let mut parts = text.split(':').map(str::parse::<u8>);
    let mut next = || parts.next().transpose().ok().flatten();
    let (hour, minute, second) = (next(), next(), next().unwrap_or(0));
    hour.zip(minute)
        .and_then(|(hour, minute)| Time::from_hms(hour, minute, second).ok())
        .ok_or_else(|| PyValueError::new_err("session times are HH:MM or HH:MM:SS"))
}

/// The open (micros) of the bar that `at_us` falls in, on the grid that
/// starts at `session_open` (`HH:MM` IST).
#[pyfunction]
fn data_bar_open(at_us: i64, interval_seconds: u32, session_open: &str) -> PyResult<i64> {
    let open = bar_open(
        instant(at_us)?,
        interval(interval_seconds)?,
        wall_time(session_open)?,
    );
    Ok(unix_micros(open))
}

/// The end (micros) of the bar that opened at `open_us`.
#[pyfunction]
#[pyo3(signature = (open_us, interval_seconds, session_open, session_close_us = None))]
fn data_bar_end(
    open_us: i64,
    interval_seconds: u32,
    session_open: &str,
    session_close_us: Option<i64>,
) -> PyResult<i64> {
    let end = bar_end(
        instant(open_us)?,
        interval(interval_seconds)?,
        wall_time(session_open)?,
        optional_instant(session_close_us)?,
    );
    Ok(unix_micros(end))
}

/// The staleness rule: `"ok"`, `"future"` or `"stale"`.
#[pyfunction]
fn data_check_age(event_us: i64, reference_us: i64, max_age_us: i64) -> PyResult<&'static str> {
    let result = check_age(
        instant(event_us)?,
        instant(reference_us)?,
        Duration::microseconds(max_age_us),
    );
    Ok(answer(result, AgeFault::code))
}

/// Whether a tick may be recorded: `"ok"` or an `age_fault` code.
#[pyfunction]
#[pyo3(signature = (exchange_us, received_us))]
fn data_check_tick(exchange_us: Option<i64>, received_us: i64) -> PyResult<&'static str> {
    let result = check_tick(optional_instant(exchange_us)?, instant(received_us)?);
    Ok(answer(result, AgeFault::code))
}

/// Whether data counts as live at `now_us`: `"ok"` or an `age_fault` code.
#[pyfunction]
#[pyo3(signature = (newest_us, now_us))]
fn data_check_live(newest_us: Option<i64>, now_us: i64) -> PyResult<&'static str> {
    let result = check_live(optional_instant(newest_us)?, instant(now_us)?);
    Ok(answer(result, AgeFault::code))
}

/// Whether a bar can be used at `now_us`: `"ok"` or an `age_fault` code.
#[pyfunction]
fn data_check_bar_ready(
    open_us: i64,
    end_us: i64,
    interval_seconds: u32,
    now_us: i64,
) -> PyResult<&'static str> {
    let result = check_bar_ready(
        instant(open_us)?,
        instant(end_us)?,
        interval(interval_seconds)?,
        instant(now_us)?,
    );
    Ok(answer(result, AgeFault::code))
}

/// The oldest a bar may be, in microseconds from its open.
#[pyfunction]
fn data_bar_max_age_us(interval_seconds: u32) -> PyResult<i64> {
    Ok(micros(bar_max_age(interval(interval_seconds)?)))
}

/// Every fault code of the data filters, by kind.
#[pyfunction]
fn data_codes() -> Vec<(&'static str, Vec<&'static str>)> {
    flinttrade_core::data::fault_codes()
}

pub fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("DATA_MAX_CLOCK_SKEW_US", micros(MAX_CLOCK_SKEW))?;
    module.add("DATA_TICK_MAX_AGE_US", micros(TICK_MAX_AGE))?;
    module.add("DATA_LIVE_MAX_AGE_US", micros(LIVE_MAX_AGE))?;
    module.add_function(wrap_pyfunction!(data_check_bar, module)?)?;
    module.add_function(wrap_pyfunction!(data_check_ascending, module)?)?;
    module.add_function(wrap_pyfunction!(data_parse_instant, module)?)?;
    module.add_function(wrap_pyfunction!(data_instant_from_epoch, module)?)?;
    module.add_function(wrap_pyfunction!(data_bar_interval_seconds, module)?)?;
    module.add_function(wrap_pyfunction!(data_bar_open, module)?)?;
    module.add_function(wrap_pyfunction!(data_bar_end, module)?)?;
    module.add_function(wrap_pyfunction!(data_check_age, module)?)?;
    module.add_function(wrap_pyfunction!(data_check_tick, module)?)?;
    module.add_function(wrap_pyfunction!(data_check_live, module)?)?;
    module.add_function(wrap_pyfunction!(data_check_bar_ready, module)?)?;
    module.add_function(wrap_pyfunction!(data_bar_max_age_us, module)?)?;
    module.add_function(wrap_pyfunction!(data_codes, module)?)?;
    Ok(())
}
