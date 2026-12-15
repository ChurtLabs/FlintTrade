//! Bindings for `flinttrade_core::schedule` (cron triggers and the
//! maintenance jobs' schedules) and `flinttrade_core::session::payload`
//! (market-calendar answers).
//!
//! Instants cross as RFC 3339 text (any offset is the same moment; answers
//! come back in IST, to the microsecond), dates as ISO text and clock times
//! as `time.isoformat()` text. A market-calendar payload crosses as tagged
//! JSON (`flinttrade_native.tagged`), and normalised rows come back the same
//! way. A refused cron expression raises `ValueError` with APScheduler's text.

use pyo3::exceptions::{PyOverflowError, PyValueError};
use pyo3::prelude::*;
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, Time};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::schedule::{self as core, BUILTIN_JOBS, CronError, CronField, JobTrigger};
use flinttrade_core::session::payload::{self, PayloadError};

/// `(name, kind, hour, minute, weekdays_only, minutes)`.
type PyJob = (
    &'static str,
    &'static str,
    Option<u8>,
    Option<u8>,
    Option<bool>,
    Option<u32>,
);
/// `(exchange, start, end, symbols)`.
type PyCalendarSession = (String, String, String, Vec<String>);
/// `(date, closed, sessions)`.
type PyCalendarDay = (String, Vec<String>, Vec<PyCalendarSession>);

fn cron_error(error: &CronError) -> PyErr {
    PyValueError::new_err(error.message().to_owned())
}

fn payload_error(error: PayloadError) -> PyErr {
    match error {
        PayloadError::FloatOverflow | PayloadError::IntOverflow => {
            PyOverflowError::new_err(error.to_string())
        }
        PayloadError::IntText | PayloadError::Unreadable => {
            PyValueError::new_err(error.to_string())
        }
    }
}

fn parse_instant(text: &str) -> PyResult<IstDateTime> {
    OffsetDateTime::parse(text, &Rfc3339)
        .map(IstDateTime::from_offset)
        .map_err(|_| PyValueError::new_err(format!("invalid RFC 3339 instant {text:?}")))
}

/// Python's `time.isoformat()`.
fn clock(time: Time) -> String {
    let base = format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    );
    match time.microsecond() {
        0 => base,
        micros => format!("{base}.{micros:06}"),
    }
}

fn format_instant(at: IstDateTime) -> String {
    format!("{}T{}+05:30", at.date(), clock(at.time()))
}

fn parse_date(text: &str) -> PyResult<Date> {
    Date::parse(
        text,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| PyValueError::new_err(format!("invalid date {text:?}")))
}

fn read_payload(payload: &str) -> PyResult<Value> {
    serde_json::from_str(payload)
        .map_err(|_| PyValueError::new_err("market calendar payload is not tagged JSON"))
}

/// An APScheduler cron trigger in IST, built from its keyword fields
/// (`year`, `month`, `day`, `week`, `day_of_week`, `hour`, `minute`,
/// `second`), each as the text APScheduler's `str()` makes of it.
#[pyclass(frozen, name = "CronTrigger")]
struct PyCronTrigger {
    trigger: core::CronTrigger,
}

#[pymethods]
impl PyCronTrigger {
    #[new]
    fn new(fields: Vec<(String, String)>) -> PyResult<Self> {
        let mut given = Vec::with_capacity(fields.len());
        for (name, text) in &fields {
            let field = CronField::from_name(name)
                .ok_or_else(|| PyValueError::new_err(format!("unknown cron field {name:?}")))?;
            given.push((field, text.as_str()));
        }
        core::CronTrigger::new(&given)
            .map(|trigger| Self { trigger })
            .map_err(|error| cron_error(&error))
    }

    /// The next fire time after the previous fire (or from `now` without
    /// one), or None when there is none.
    #[pyo3(signature = (previous, now))]
    fn next_fire(&self, previous: Option<&str>, now: &str) -> PyResult<Option<String>> {
        let previous = previous.map(parse_instant).transpose()?;
        let now = parse_instant(now)?;
        Ok(self.trigger.next_fire(previous, now).map(format_instant))
    }

    /// The given fields, as APScheduler writes them back.
    fn fields(&self) -> Vec<(&'static str, String)> {
        self.trigger
            .given()
            .into_iter()
            .map(|(field, text)| (field.name(), text))
            .collect()
    }

    /// APScheduler's `str()` of the trigger.
    fn expression(&self) -> String {
        self.trigger.expression()
    }

    fn __eq__(&self, other: &Self) -> bool {
        self.trigger == other.trigger
    }
}

/// The APScheduler fields of a five-field cron expression, weekdays
/// translated from Sunday-zero.
#[pyfunction]
fn schedule_parse_standard(expr: &str) -> PyResult<Vec<(&'static str, String)>> {
    core::parse_standard(expr)
        .map(|parts| {
            parts
                .into_iter()
                .map(|(field, text)| (field.name(), text))
                .collect()
        })
        .map_err(|error| cron_error(&error))
}

/// Standard cron's day-of-week field in APScheduler's numbering.
#[pyfunction]
fn schedule_translate_weekdays(expression: &str) -> PyResult<String> {
    core::translate_weekdays(expression).map_err(|error| cron_error(&error))
}

/// Whether the maintenance jobs skip the ISO date: a weekend or a listed
/// holiday.
#[pyfunction]
fn schedule_market_closed(on: &str, holidays: Vec<String>) -> PyResult<bool> {
    Ok(core::market_closed(
        parse_date(on)?,
        holidays.iter().map(String::as_str),
    ))
}

/// Every ISO date of the year, or None outside the years the cron manager
/// can fail closed for.
#[pyfunction]
fn schedule_fail_closed_year(year: i64) -> Option<Vec<String>> {
    let year = i32::try_from(year).ok()?;
    core::fail_closed_year(year).map(|days| days.iter().map(Date::to_string).collect())
}

/// The cron manager's built-in jobs and their triggers, in order.
#[pyfunction]
fn schedule_builtin_jobs() -> Vec<PyJob> {
    BUILTIN_JOBS
        .iter()
        .map(|(name, trigger)| match *trigger {
            JobTrigger::Cron {
                hour,
                minute,
                weekdays_only,
            } => (
                *name,
                "cron",
                Some(hour),
                Some(minute),
                Some(weekdays_only),
                None,
            ),
            JobTrigger::Interval { minutes } => {
                (*name, "interval", None, None, None, Some(minutes))
            }
        })
        .collect()
}

/// Whether the payload may replace the calendar held.
#[pyfunction]
#[pyo3(signature = (payload, expected_year=None))]
fn market_calendar_authoritative(payload: &str, expected_year: Option<i64>) -> PyResult<bool> {
    payload::is_authoritative(&read_payload(payload)?, expected_year).map_err(payload_error)
}

/// The normalised rows, as tagged JSON.
#[pyfunction]
fn market_calendar_rows(payload: &str) -> PyResult<String> {
    let rows = payload::normalise(&read_payload(payload)?).map_err(payload_error)?;
    Ok(Value::from(
        rows.iter()
            .map(payload::CalendarRow::to_value)
            .collect::<Vec<_>>(),
    )
    .to_string())
}

/// The ISO dates the exchange does not trade at all.
#[pyfunction]
fn market_calendar_holidays(payload: &str, exchange: &str) -> PyResult<Vec<String>> {
    payload::holiday_dates(&read_payload(payload)?, exchange).map_err(payload_error)
}

/// What the strategy scheduler keeps of each row: `(date, closed,
/// sessions)`, each session `(exchange, start, end, symbols)`.
#[pyfunction]
fn market_calendar_days(payload: &str) -> PyResult<Vec<PyCalendarDay>> {
    let rows = payload::normalise(&read_payload(payload)?).map_err(payload_error)?;
    let days = payload::scheduler_days(&rows).map_err(payload_error)?;
    Ok(days
        .into_iter()
        .map(|day| {
            (
                day.date.to_string(),
                day.closed.into_iter().collect(),
                day.sessions
                    .into_iter()
                    .map(|s| (s.exchange, clock(s.start), clock(s.end), s.symbols))
                    .collect(),
            )
        })
        .collect())
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PyCronTrigger>()?;
    for function in [
        wrap_pyfunction!(schedule_parse_standard, module)?,
        wrap_pyfunction!(schedule_translate_weekdays, module)?,
        wrap_pyfunction!(schedule_market_closed, module)?,
        wrap_pyfunction!(schedule_fail_closed_year, module)?,
        wrap_pyfunction!(schedule_builtin_jobs, module)?,
        wrap_pyfunction!(market_calendar_authoritative, module)?,
        wrap_pyfunction!(market_calendar_rows, module)?,
        wrap_pyfunction!(market_calendar_holidays, module)?,
        wrap_pyfunction!(market_calendar_days, module)?,
    ] {
        module.add_function(function)?;
    }
    Ok(())
}
