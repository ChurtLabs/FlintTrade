//! Bindings for scan alerts: `flinttrade_automation::scan_alert` (the
//! definition's checks, when an alert is due, which matches are new, the
//! notification's text) and `flinttrade_store::scan_alerts` (the database),
//! bound as `ScanAlertStore`.
//!
//! An alert's definition crosses as JSON text. Times are milliseconds since
//! the Unix epoch, read from the clock by the caller. A scan alert only
//! notifies: nothing here places, changes or cancels an order.

use std::path::PathBuf;
use std::sync::Mutex;

use pyo3::exceptions::{PyOSError, PyValueError};
use pyo3::prelude::*;

use flinttrade_automation::scan_alert::{self, AlertSpec, MatchLine, Notified};
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::scan_alerts::{ScanAlertDb, ScanAlertError, StoredAlert};

use crate::journal::sqlite_error;

/// Reads an alert from its JSON text. Answers `(definition, enabled,
/// errors)`: the definition as JSON text and whether the request set
/// `enabled` (None when it did not), or None, None and every problem found.
#[pyfunction]
fn scan_alert_validate(
    body: &str,
    universes: Vec<String>,
) -> PyResult<(Option<String>, Option<bool>, Vec<String>)> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return Ok((
            None,
            None,
            vec!["The alert must be a JSON object.".to_owned()],
        ));
    };
    let universes: Vec<&str> = universes.iter().map(String::as_str).collect();
    match scan_alert::validate(&value, &universes) {
        Ok(draft) => Ok((
            Some(definition_text(&draft.spec)?),
            draft.enabled,
            Vec::new(),
        )),
        Err(errors) => Ok((None, None, errors)),
    }
}

fn definition_text(spec: &AlertSpec) -> PyResult<String> {
    serde_json::to_string(spec).map_err(|e| PyValueError::new_err(e.to_string()))
}

fn spec_of(definition: &str) -> PyResult<AlertSpec> {
    serde_json::from_str(definition)
        .map_err(|e| PyValueError::new_err(format!("not a scan alert definition: {e}")))
}

/// The job: `(name, description, interval_minutes)`.
#[pyfunction]
const fn scan_alert_job() -> (&'static str, &'static str, u32) {
    (
        scan_alert::JOB_NAME,
        scan_alert::JOB_DESCRIPTION,
        scan_alert::JOB_INTERVAL_MINUTES,
    )
}

/// Whether an alert that runs every `every_minutes` and last ran at
/// `last_run_ms` (None if never) runs at `now_ms`.
#[pyfunction]
#[pyo3(signature = (every_minutes, last_run_ms, now_ms))]
fn scan_alert_is_due(every_minutes: u32, last_run_ms: Option<i64>, now_ms: i64) -> bool {
    scan_alert::is_due(every_minutes, last_run_ms, now_ms)
}

/// The positions in `matched` of the symbols that are new: never notified,
/// or last notified (`previous`, `(symbol, at_ms)` pairs) at least
/// `cooldown_minutes` before `now_ms`. Each symbol once, in order.
#[pyfunction]
fn scan_alert_new_matches(
    matched: Vec<String>,
    previous: Vec<(String, i64)>,
    cooldown_minutes: u32,
    now_ms: i64,
) -> Vec<usize> {
    let matched: Vec<&str> = matched.iter().map(String::as_str).collect();
    let previous: Vec<Notified<'_>> = previous
        .iter()
        .map(|(symbol, at_ms)| Notified {
            symbol,
            at_ms: *at_ms,
        })
        .collect();
    scan_alert::new_matches(&matched, &previous, cooldown_minutes, now_ms)
}

/// The notification for an alert named `name` whose new matches are
/// `(symbol, ltp, change_pct)` at `now_ms`: `(title, body)`.
#[pyfunction]
fn scan_alert_text(
    name: &str,
    matches: Vec<(String, f64, f64)>,
    now_ms: i64,
) -> PyResult<(String, String)> {
    let at = IstDateTime::from_unix_millis(now_ms)
        .ok_or_else(|| PyValueError::new_err("time out of range"))?;
    let lines: Vec<MatchLine<'_>> = matches
        .iter()
        .map(|(symbol, ltp, change_pct)| MatchLine {
            symbol,
            ltp: *ltp,
            change_pct: *change_pct,
        })
        .collect();
    Ok((scan_alert::title(name), scan_alert::body(&lines, at)))
}

fn store_error(py: Python<'_>, error: ScanAlertError) -> PyErr {
    match error {
        ScanAlertError::Sqlite(e) => sqlite_error(py, "OperationalError", e.to_string()),
        ScanAlertError::Io(e) => PyOSError::new_err(e.to_string()),
        other @ (ScanAlertError::Definition { .. } | ScanAlertError::Newer(_)) => {
            PyValueError::new_err(other.to_string())
        }
    }
}

fn alert_text(alert: &StoredAlert) -> PyResult<String> {
    serde_json::to_string(alert).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// The scan alerts' database (`scan_alerts.db`). Each alert comes back as
/// JSON text: its id, `enabled`, `last_run_ms`, `created_ms`, `updated_ms`
/// and its definition's fields.
#[pyclass(frozen)]
struct ScanAlertStore {
    db: Mutex<Option<ScanAlertDb>>,
}

impl ScanAlertStore {
    fn with<T: Send>(
        &self,
        py: Python<'_>,
        work: impl FnOnce(&mut ScanAlertDb) -> Result<T, ScanAlertError> + Send,
    ) -> PyResult<T> {
        let answer = py.detach(|| {
            let mut guard = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_mut().map(work)
        });
        match answer {
            None => Err(sqlite_error(
                py,
                "ProgrammingError",
                "Cannot operate on a closed database.".to_owned(),
            )),
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(store_error(py, error)),
        }
    }
}

#[pymethods]
impl ScanAlertStore {
    /// Opens the database at `path`, making its directory and tables.
    #[new]
    fn new(py: Python<'_>, path: PathBuf) -> PyResult<Self> {
        let db = py
            .detach(|| ScanAlertDb::open(&path))
            .map_err(|error| store_error(py, error))?;
        Ok(Self {
            db: Mutex::new(Some(db)),
        })
    }

    /// Adds an alert from its definition (from `scan_alert_validate`);
    /// answers its id.
    fn create(
        &self,
        py: Python<'_>,
        definition: &str,
        enabled: bool,
        now_ms: i64,
    ) -> PyResult<i64> {
        let spec = spec_of(definition)?;
        self.with(py, |db| db.create(&spec, enabled, now_ms))
    }

    /// The alert with this id as JSON text, or None.
    fn get(&self, py: Python<'_>, id: i64) -> PyResult<Option<String>> {
        self.with(py, |db| db.get(id))?
            .as_ref()
            .map(alert_text)
            .transpose()
    }

    /// Every alert, oldest first, each as JSON text.
    fn list(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        self.with(py, |db| db.list())?
            .iter()
            .map(alert_text)
            .collect()
    }

    /// The alerts that are switched on, oldest first, each as JSON text.
    fn enabled(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        self.with(py, |db| db.enabled())?
            .iter()
            .map(alert_text)
            .collect()
    }

    /// Replaces an alert's definition, and its switch when `enabled` is not
    /// None; answers whether it exists.
    #[pyo3(signature = (id, definition, enabled, now_ms))]
    fn update(
        &self,
        py: Python<'_>,
        id: i64,
        definition: &str,
        enabled: Option<bool>,
        now_ms: i64,
    ) -> PyResult<bool> {
        let spec = spec_of(definition)?;
        self.with(py, |db| db.update(id, &spec, enabled, now_ms))
    }

    /// Switches an alert on or off; answers whether it exists.
    fn set_enabled(&self, py: Python<'_>, id: i64, enabled: bool, now_ms: i64) -> PyResult<bool> {
        self.with(py, |db| db.set_enabled(id, enabled, now_ms))
    }

    /// Deletes an alert and its notification times; answers whether it
    /// existed.
    fn delete(&self, py: Python<'_>, id: i64) -> PyResult<bool> {
        self.with(py, |db| db.delete(id))
    }

    /// When each symbol last notified for an alert: `(symbol, at_ms)` pairs.
    fn notified(&self, py: Python<'_>, id: i64) -> PyResult<Vec<(String, i64)>> {
        self.with(py, |db| db.notified(id))
    }

    /// Records a run at `now_ms` that notified `symbols`; answers whether the
    /// alert exists.
    fn record_run(
        &self,
        py: Python<'_>,
        id: i64,
        now_ms: i64,
        symbols: Vec<String>,
    ) -> PyResult<bool> {
        self.with(py, |db| db.record_run(id, now_ms, &symbols))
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

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(scan_alert_validate, module)?,
        wrap_pyfunction!(scan_alert_job, module)?,
        wrap_pyfunction!(scan_alert_is_due, module)?,
        wrap_pyfunction!(scan_alert_new_matches, module)?,
        wrap_pyfunction!(scan_alert_text, module)?,
    ] {
        module.add_function(function)?;
    }
    module.add_class::<ScanAlertStore>()?;
    Ok(())
}
