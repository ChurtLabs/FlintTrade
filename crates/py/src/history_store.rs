//! Bindings for the history store: `flinttrade_store::watchlist` (the
//! download watchlist's SQLite file) and the pure logic around the DuckDB
//! stores that stay in Python (`flinttrade_core::history::{jobs, tracker,
//! contracts, cache, watchlist}`).
//!
//! Datetimes cross as Python `datetime` objects, read through their public
//! attributes. A request body crosses as tagged JSON text
//! (`flinttrade_native.tagged`). Each refusal raises the exception the
//! Python module raised before; threads, clocks, sleeps and the DuckDB files
//! stay with the caller.

use std::path::PathBuf;
use std::sync::Mutex;

use pyo3::exceptions::{
    PyAttributeError, PyIndexError, PyOverflowError, PyRuntimeError, PyTypeError,
};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyByteArray, PyBytes, PyFloat, PyInt, PyString};
use serde_json::Value;

use flinttrade_core::history::{cache, contracts, jobs, tracker, watchlist};
use flinttrade_core::journal::isotime::PyDateTime;
use flinttrade_store::journal::SqlValue;
use flinttrade_store::watchlist::{WatchlistDb, WatchlistError, WatchlistRow};

use crate::journal::sqlite_error;

/// The Python type name of `value`, as an `AttributeError` names it.
fn type_name(value: &Bound<'_, PyAny>) -> PyResult<String> {
    Ok(value.get_type().name()?.to_cow()?.into_owned())
}

/// The `AttributeError` Python raised calling the text method `method` on
/// a value that is not text.
fn require_text(value: &Bound<'_, PyAny>, method: &str) -> PyResult<()> {
    if value.is_instance_of::<PyString>() {
        return Ok(());
    }
    Err(PyAttributeError::new_err(format!(
        "'{}' object has no attribute '{method}'",
        type_name(value)?
    )))
}

/// `value`'s text, once a Python method called `method` on it.
fn text_for(value: &Bound<'_, PyAny>, method: &str) -> PyResult<String> {
    require_text(value, method)?;
    value.extract()
}

/// A watchlist key pair: Python upper-cased both, then `sqlite3` bound them
/// in turn (where text with an unpaired surrogate fails).
fn key_pair(symbol: &Bound<'_, PyAny>, exchange: &Bound<'_, PyAny>) -> PyResult<(String, String)> {
    require_text(symbol, "upper")?;
    require_text(exchange, "upper")?;
    Ok((symbol.extract()?, exchange.extract()?))
}

/// A Python `datetime` (or subclass) as the core reads it.
fn datetime_of(value: &Bound<'_, PyAny>) -> PyResult<PyDateTime> {
    let get = |name: &str| value.getattr(name);
    let offset = value.call_method0("utcoffset")?;
    let offset_us = if offset.is_none() {
        None
    } else {
        let days: i64 = offset.getattr("days")?.extract()?;
        let seconds: i64 = offset.getattr("seconds")?.extract()?;
        let micros: i64 = offset.getattr("microseconds")?.extract()?;
        Some((days * 86_400 + seconds) * 1_000_000 + micros)
    };
    Ok(PyDateTime {
        year: get("year")?.extract()?,
        month: get("month")?.extract()?,
        day: get("day")?.extract()?,
        hour: get("hour")?.extract()?,
        minute: get("minute")?.extract()?,
        second: get("second")?.extract()?,
        microsecond: get("microsecond")?.extract()?,
        offset_us,
    })
}

// ---------------------------------------------------------------------------
// The download watchlist
// ---------------------------------------------------------------------------

/// A value bound as the watchlist's third parameter, as `sqlite3` binds it.
fn interval_value(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<SqlValue> {
    if value.is_none() {
        Ok(SqlValue::Null)
    } else if value.is_instance_of::<PyBool>() {
        Ok(SqlValue::Integer(i64::from(value.extract::<bool>()?)))
    } else if value.is_instance_of::<PyInt>() {
        value.extract::<i64>().map(SqlValue::Integer).map_err(|_| {
            PyOverflowError::new_err("Python int too large to convert to SQLite INTEGER")
        })
    } else if value.is_instance_of::<PyFloat>() {
        Ok(SqlValue::Real(value.extract()?))
    } else if value.is_instance_of::<PyString>() {
        Ok(SqlValue::Text(value.extract()?))
    } else if value.is_instance_of::<PyBytes>() || value.is_instance_of::<PyByteArray>() {
        Ok(SqlValue::Blob(value.extract()?))
    } else {
        Err(sqlite_error(
            py,
            "ProgrammingError",
            format!(
                "Error binding parameter 3: type '{}' is not supported",
                type_name(value)?
            ),
        ))
    }
}

/// A watchlist row as it crosses: `(symbol, exchange, interval, enabled)`.
type Row = (Py<PyAny>, Py<PyAny>, Py<PyAny>, bool);

fn sql_to_py(py: Python<'_>, value: SqlValue) -> Py<PyAny> {
    match value {
        SqlValue::Null => py.None(),
        SqlValue::Integer(i) => match i.into_pyobject(py) {
            Ok(value) => value.into_any().unbind(),
            Err(never) => match never {},
        },
        SqlValue::Real(f) => PyFloat::new(py, f).into_any().unbind(),
        SqlValue::Text(t) => PyString::new(py, &t).into_any().unbind(),
        SqlValue::Blob(b) => PyBytes::new(py, &b).into_any().unbind(),
    }
}

fn watchlist_error(py: Python<'_>, error: WatchlistError) -> PyErr {
    if error.is_constraint() {
        return sqlite_error(py, "IntegrityError", error.to_string());
    }
    match error {
        WatchlistError::Sqlite(e) => sqlite_error(py, "OperationalError", e.to_string()),
        WatchlistError::Io(e) => PyErr::from(e),
    }
}

/// The download watchlist's SQLite database (`watchlist.db`). Every call
/// releases the GIL while SQLite works; calls on one store take turns.
#[pyclass(module = "flinttrade_native._native")]
struct WatchlistStore {
    db: Mutex<Option<WatchlistDb>>,
}

impl WatchlistStore {
    fn with<T: Send>(
        &self,
        py: Python<'_>,
        work: impl FnOnce(&WatchlistDb) -> Result<T, WatchlistError> + Send,
    ) -> PyResult<T> {
        let answer = py.detach(|| {
            let guard = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_ref().map(work)
        });
        match answer {
            None => Err(sqlite_error(
                py,
                "ProgrammingError",
                "Cannot operate on a closed database.".to_owned(),
            )),
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(watchlist_error(py, error)),
        }
    }

    fn rows(py: Python<'_>, rows: Vec<WatchlistRow>) -> Vec<Row> {
        rows.into_iter()
            .map(|row| {
                (
                    sql_to_py(py, row.symbol),
                    sql_to_py(py, row.exchange),
                    sql_to_py(py, row.interval),
                    row.enabled,
                )
            })
            .collect()
    }
}

#[pymethods]
impl WatchlistStore {
    /// Opens the watchlist at `path`, making its directory and table. A
    /// DuckDB file from before the SQLite move is moved aside first.
    #[new]
    fn new(py: Python<'_>, path: PathBuf) -> PyResult<Self> {
        let db = py
            .detach(|| WatchlistDb::open(&path))
            .map_err(|error| watchlist_error(py, error))?;
        Ok(Self {
            db: Mutex::new(Some(db)),
        })
    }

    /// Adds a row or re-enables it with a new interval; answers the symbol
    /// and exchange as stored (upper case).
    fn add(
        &self,
        py: Python<'_>,
        symbol: &Bound<'_, PyAny>,
        exchange: &Bound<'_, PyAny>,
        interval: &Bound<'_, PyAny>,
    ) -> PyResult<(String, String)> {
        let (symbol, exchange) = key_pair(symbol, exchange)?;
        let interval = interval_value(py, interval)?;
        let stored = (watchlist::key_text(&symbol), watchlist::key_text(&exchange));
        self.with(py, |db| db.add(&symbol, &exchange, &interval))?;
        Ok(stored)
    }

    /// Removes a row; a row not there is no error.
    fn remove(
        &self,
        py: Python<'_>,
        symbol: &Bound<'_, PyAny>,
        exchange: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let (symbol, exchange) = key_pair(symbol, exchange)?;
        self.with(py, |db| db.remove(&symbol, &exchange))
    }

    /// Enables or disables a row by `enabled`'s truth.
    fn toggle(
        &self,
        py: Python<'_>,
        symbol: &Bound<'_, PyAny>,
        exchange: &Bound<'_, PyAny>,
        enabled: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        // Python read the flag's truth first, then upper-cased the key.
        let enabled = enabled.is_truthy()?;
        let (symbol, exchange) = key_pair(symbol, exchange)?;
        self.with(py, |db| db.toggle(&symbol, &exchange, enabled))
    }

    /// Every row as `(symbol, exchange, interval, enabled)`.
    fn list_items(&self, py: Python<'_>) -> PyResult<Vec<Row>> {
        let rows = self.with(py, WatchlistDb::list)?;
        Ok(Self::rows(py, rows))
    }

    /// The enabled rows as `(symbol, exchange, interval, True)`.
    fn enabled_items(&self, py: Python<'_>) -> PyResult<Vec<Row>> {
        let rows = self.with(py, WatchlistDb::enabled)?;
        Ok(Self::rows(py, rows))
    }

    /// Closes the database; later calls raise `sqlite3.ProgrammingError`.
    fn close(&self, py: Python<'_>) {
        py.detach(|| {
            self.db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        });
    }
}

/// What a watchlist route reads from its body (tagged JSON):
/// `("item", symbol, exchange, interval | None)`, `("refused", message)`,
/// `("fault", message)` for Python's `AttributeError`, or
/// `("unencodable", None)` for text with an unpaired surrogate.
#[pyfunction]
fn watchlist_request(py: Python<'_>, body: &str, with_interval: bool) -> PyResult<Vec<Py<PyAny>>> {
    let body: Value = serde_json::from_str(body)
        .map_err(|e| PyTypeError::new_err(format!("not tagged JSON: {e}")))?;
    let text = |t: &str| PyString::new(py, t).into_any().unbind();
    Ok(match watchlist::read_request(&body, with_interval) {
        watchlist::Request::Item {
            symbol,
            exchange,
            interval,
        } => vec![
            text("item"),
            text(&symbol),
            text(&exchange),
            interval.map_or_else(|| py.None(), |i| text(&i)),
        ],
        watchlist::Request::Refused(message) => vec![text("refused"), text(message)],
        watchlist::Request::Fault(message) => vec![text("fault"), text(&message)],
        watchlist::Request::Unencodable => vec![text("unencodable"), py.None()],
    })
}

/// The download plan over the enabled rows `(symbol, exchange, interval)`:
/// the distinct `(symbol, exchange)` pairs and intervals, sorted, and their
/// product's size.
#[pyfunction]
fn watchlist_download_plan(
    items: Vec<(String, String, String)>,
) -> (Vec<(String, String)>, Vec<String>, usize) {
    let plan = watchlist::download_plan(&items);
    (plan.symbols, plan.intervals, plan.total)
}

/// The HTTP status a download request answers for its new job.
#[pyfunction]
#[pyo3(signature = (status, error=None))]
fn historify_start_status(status: &str, error: Option<&str>) -> u16 {
    jobs::start_status(status, error)
}

// ---------------------------------------------------------------------------
// Download jobs
// ---------------------------------------------------------------------------

/// The id of the job numbered `counter`.
#[pyfunction]
fn historify_job_id(counter: i64) -> String {
    jobs::job_id(counter)
}

/// A job's progress in percent, to one place.
#[pyfunction]
fn historify_progress_pct(completed: i64, total: i64) -> f64 {
    jobs::progress_pct(completed, total)
}

/// A progress report: `(total | None, eta, eta_seconds | None, recheck)`
/// where `eta` is `"keep"`, `"seconds"` or `"zero_rate"`.
#[pyfunction]
#[pyo3(signature = (started_at, now, completed, total, recheck_every))]
fn historify_tick(
    started_at: Option<f64>,
    now: f64,
    completed: i64,
    total: i64,
    recheck_every: i64,
) -> (Option<i64>, &'static str, Option<f64>, bool) {
    let tick = jobs::tick(started_at, now, completed, total, recheck_every);
    let (eta, seconds) = match tick.eta {
        jobs::Eta::Keep => ("keep", None),
        jobs::Eta::Seconds(s) => ("seconds", Some(s)),
        jobs::Eta::ZeroRate => ("zero_rate", None),
    };
    (tick.total, eta, seconds, tick.recheck)
}

/// The disk check over free bytes: `(ok, free_mb)`.
#[pyfunction]
fn historify_disk_check(free_bytes: i64, min_free_mb: f64) -> (bool, f64) {
    jobs::disk_check(free_bytes, min_free_mb)
}

/// A new job from its disk check: `(status, free_disk_mb, message)`.
#[pyfunction]
fn historify_admit(ok: bool, free_mb: f64, min_free_mb: f64) -> (&'static str, f64, String) {
    match jobs::admit(ok, free_mb, min_free_mb) {
        jobs::Admission::Refused {
            free_disk_mb,
            message,
        } => (jobs::REFUSED, free_disk_mb, message),
        jobs::Admission::Queued { free_disk_mb } => {
            (jobs::QUEUED, free_disk_mb, "Queued".to_owned())
        }
    }
}

/// A job stopped mid-run for disk space: `(free_disk_mb, message)`.
#[pyfunction]
fn historify_abort(free_mb: f64, min_free_mb: f64) -> (f64, String) {
    (
        jobs::free_disk_mb(free_mb),
        jobs::abort_message(free_mb, min_free_mb),
    )
}

/// How many jobs are in each state, in the states' order.
#[pyfunction]
fn historify_state_counts(statuses: Vec<String>) -> Vec<(&'static str, usize)> {
    jobs::state_counts(&statuses)
}

// ---------------------------------------------------------------------------
// The expiry tracker
// ---------------------------------------------------------------------------

/// `normalise_expiry`: the ISO date, or the cleaned text.
#[pyfunction]
fn expiry_tracker_normalise(expiry: &Bound<'_, PyAny>) -> PyResult<String> {
    Ok(tracker::normalise(&text_for(expiry, "strip")?))
}

/// `_expiry_aliases`: every spelling the expiry is stored under.
#[pyfunction]
fn expiry_tracker_aliases(expiry: &Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    Ok(tracker::aliases(&text_for(expiry, "strip")?))
}

/// The snapshot rate limiter's window; the caller holds the lock, reads the
/// clock and sleeps.
#[pyclass(module = "flinttrade_native._native")]
struct SnapshotRateWindow {
    window: Mutex<tracker::RateWindow>,
}

#[pymethods]
impl SnapshotRateWindow {
    #[new]
    fn new(per_second: i64, per_day: i64, now: f64) -> Self {
        Self {
            window: Mutex::new(tracker::RateWindow::new(per_second, per_day, now)),
        }
    }

    /// Asks for a call at `now`: seconds to sleep first, or `None`.
    fn admit(&self, now: f64) -> PyResult<Option<f64>> {
        let mut window = self
            .window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        window.admit(now).map_err(|refusal| match refusal {
            tracker::RateRefusal::DailyLimit(_) => PyRuntimeError::new_err(refusal.message()),
            tracker::RateRefusal::NoWindow => PyIndexError::new_err(refusal.message()),
        })
    }

    /// Records a call made at `at`.
    fn record(&self, at: f64) {
        self.window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record(at);
    }

    /// Calls since the daily count last reset.
    #[getter]
    fn requests_today(&self) -> i64 {
        self.window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .requests_today()
    }
}

// ---------------------------------------------------------------------------
// Master contract status
// ---------------------------------------------------------------------------

/// `checksum_for_symbols` over any iterable of text.
#[pyfunction]
fn contracts_checksum(symbols: &Bound<'_, PyAny>) -> PyResult<String> {
    let mut texts = Vec::new();
    for (i, item) in symbols.try_iter()?.enumerate() {
        let item = item?;
        if !item.is_instance_of::<PyString>() {
            return Err(PyTypeError::new_err(format!(
                "sequence item {i}: expected str instance, {} found",
                type_name(&item)?
            )));
        }
        texts.push(item);
    }
    let texts = texts
        .iter()
        .map(|item| item.extract::<String>())
        .collect::<PyResult<Vec<_>>>()?;
    Ok(contracts::checksum(&texts))
}

/// Whether a sync at `last` (ISO text, or anything else for unreadable) is
/// stale at `now` (an aware `datetime`).
#[pyfunction]
fn contracts_is_stale(
    last: &Bound<'_, PyAny>,
    now: &Bound<'_, PyAny>,
    max_age_hours: f64,
) -> PyResult<bool> {
    let now = datetime_of(now)?;
    let last = last.extract::<String>().ok();
    Ok(contracts::is_stale(last.as_deref(), &now, max_age_hours))
}

// ---------------------------------------------------------------------------
// The OHLCV cache
// ---------------------------------------------------------------------------

/// Whether `interval` takes the intraday TTL.
#[pyfunction]
fn ohlcv_cache_is_intraday(interval: &Bound<'_, PyAny>) -> bool {
    interval
        .extract::<String>()
        .is_ok_and(|text| cache::is_intraday(&text))
}

/// Whether a series fetched at `last_fetch` is fresh at `now` for `ttl`
/// seconds.
#[pyfunction]
#[pyo3(signature = (last_fetch, now, ttl))]
fn ohlcv_cache_is_fresh(
    last_fetch: Option<&Bound<'_, PyAny>>,
    now: &Bound<'_, PyAny>,
    ttl: f64,
) -> PyResult<bool> {
    let last = last_fetch.map(datetime_of).transpose()?;
    let now = datetime_of(now)?;
    cache::is_fresh(last.as_ref(), &now, ttl).map_err(|cache::MixedTimes| {
        PyTypeError::new_err("can't subtract offset-naive and offset-aware datetimes")
    })
}

/// Where an incremental fetch starts after the newest cached bar `head`.
#[pyfunction]
#[pyo3(signature = (head, start, end))]
fn ohlcv_cache_fetch_start(
    head: Option<&Bound<'_, PyAny>>,
    start: &str,
    end: &str,
) -> PyResult<String> {
    let head = head.map(datetime_of).transpose()?;
    cache::fetch_start(head.as_ref(), start, end)
        .map_err(|cache::PastLastDay| PyOverflowError::new_err("date value out of range"))
}

pub fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<WatchlistStore>()?;
    module.add_function(wrap_pyfunction!(watchlist_request, module)?)?;
    module.add_function(wrap_pyfunction!(watchlist_download_plan, module)?)?;
    module.add_function(wrap_pyfunction!(historify_start_status, module)?)?;
    module.add_function(wrap_pyfunction!(historify_job_id, module)?)?;
    module.add_function(wrap_pyfunction!(historify_progress_pct, module)?)?;
    module.add_function(wrap_pyfunction!(historify_tick, module)?)?;
    module.add_function(wrap_pyfunction!(historify_disk_check, module)?)?;
    module.add_function(wrap_pyfunction!(historify_admit, module)?)?;
    module.add_function(wrap_pyfunction!(historify_abort, module)?)?;
    module.add_function(wrap_pyfunction!(historify_state_counts, module)?)?;
    module.add_function(wrap_pyfunction!(expiry_tracker_normalise, module)?)?;
    module.add_function(wrap_pyfunction!(expiry_tracker_aliases, module)?)?;
    module.add_class::<SnapshotRateWindow>()?;
    module.add_function(wrap_pyfunction!(contracts_checksum, module)?)?;
    module.add_function(wrap_pyfunction!(contracts_is_stale, module)?)?;
    module.add_function(wrap_pyfunction!(ohlcv_cache_is_intraday, module)?)?;
    module.add_function(wrap_pyfunction!(ohlcv_cache_is_fresh, module)?)?;
    module.add_function(wrap_pyfunction!(ohlcv_cache_fetch_start, module)?)?;
    Ok(())
}
