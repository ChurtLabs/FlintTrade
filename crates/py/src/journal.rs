//! Bindings for `flinttrade_core::journal` and `flinttrade_store::journal`:
//! the trade journal's rules and its database.
//!
//! The journal records trades and reads them back; nothing here sends an
//! order. Records that came from Python callers (tradebook rows, orders,
//! trades, positions) cross as tagged JSON text (`flinttrade_native.tagged`).
//! A refusal raises the Python exception the journal raised before
//! (`TypeError`, `ValueError`, ...); the messages the journal shows stay in
//! the Python service. Times cross as `(year, month, day, hour, minute,
//! second, microsecond, utc_offset_us | None)`.

use std::path::PathBuf;
use std::sync::Mutex;

use pyo3::exceptions::{PyAttributeError, PyOSError, PyOverflowError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PyFloat, PyInt, PyString, PyType};
use serde_json::{Map, Value, json};

use flinttrade_core::journal::{
    Raise, analytics, csv, entry, import, isotime, logger, money, notes, screenshot, stats, tags,
    tracker,
};
use flinttrade_store::journal::{
    self as store, EntryFilters, JournalDb, JournalError, Screenshot, SqlValue,
};

/// A time as it crosses: the wall clock and its UTC offset in microseconds.
type Parts = (i32, u8, u8, u8, u8, u8, u32, Option<i64>);

const fn parts(time: &isotime::PyDateTime) -> Parts {
    (
        time.year,
        time.month,
        time.day,
        time.hour,
        time.minute,
        time.second,
        time.microsecond,
        time.offset_us,
    )
}

const fn from_parts(p: Parts) -> isotime::PyDateTime {
    isotime::PyDateTime {
        year: p.0,
        month: p.1,
        day: p.2,
        hour: p.3,
        minute: p.4,
        second: p.5,
        microsecond: p.6,
        offset_us: p.7,
    }
}

/// The Python exception a journal read stands for.
fn raised(raise: Raise) -> PyErr {
    let code = raise.code();
    match raise {
        Raise::Type | Raise::ObjectText => PyTypeError::new_err(code),
        Raise::Value => PyValueError::new_err(code),
        Raise::Attribute => PyAttributeError::new_err(code),
        Raise::Overflow => PyOverflowError::new_err(code),
        Raise::Os => PyOSError::new_err(code),
    }
}

fn tagged(text: &str) -> PyResult<Value> {
    serde_json::from_str(text).map_err(|e| PyValueError::new_err(format!("not tagged JSON: {e}")))
}

fn tagged_list(text: &str) -> PyResult<Vec<Value>> {
    match tagged(text)? {
        Value::Array(items) => Ok(items),
        _ => Err(PyTypeError::new_err("a list")),
    }
}

/// A dict that crossed tagged: a JSON object, or a `dict` tag whose keys are
/// all text.
fn dict_of(value: &Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(map) if !map.contains_key("$py") => Some(map.clone()),
        Value::Object(map) if map.get("$py").and_then(Value::as_str) == Some("dict") => map
            .get("items")?
            .as_array()?
            .iter()
            .map(|pair| Some((pair.get(0)?.as_str()?.to_owned(), pair.get(1)?.clone())))
            .collect(),
        _ => None,
    }
}

/// A float as tagged JSON: a number, or a `float` tag when not finite.
fn float_value(value: f64) -> Value {
    if value.is_nan() {
        json!({"$py": "float", "value": "nan"})
    } else if value.is_infinite() {
        json!({"$py": "float", "value": if value > 0.0 { "inf" } else { "-inf" }})
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// Python's `str()` of an int, for the decimal text money reads.
fn int_text(value: &Bound<'_, PyAny>) -> PyResult<String> {
    if value.is_instance_of::<PyBool>() || !value.is_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err("an int"));
    }
    Ok(value.str()?.to_cow()?.into_owned())
}

/// A quantity as money reads it: a float, or an int's decimal text.
fn amount_of(value: &Bound<'_, PyAny>) -> PyResult<money::Amount> {
    if value.is_instance_of::<PyFloat>() {
        Ok(money::Amount::of(value.extract()?))
    } else if value.is_instance_of::<PyBool>() {
        Ok(money::Amount::of_int(
            &u8::from(value.extract::<bool>()?).to_string(),
        ))
    } else {
        Ok(money::Amount::of_int(&int_text(value)?))
    }
}

// ---------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------

/// `BUY` or `SELL` for side text in any case, else `None`.
#[pyfunction]
fn journal_side(text: &str) -> Option<&'static str> {
    entry::side(text).map(|side| side.code())
}

/// Whether a whole quality score is from 1 to 5.
#[pyfunction]
fn journal_quality_ok(score: &Bound<'_, PyAny>) -> bool {
    score.extract::<i128>().is_ok_and(entry::quality_ok)
}

/// `(pnl, pnl_pct | None)` of an entry closed at `exit`: exact decimals on
/// each float's shortest text, Python's floats where they do not fit.
///
/// Raises `ValueError` for a side other than `BUY` or `SELL` and
/// `TypeError` for a quantity that is not an int or a float.
#[pyfunction]
fn journal_entry_pnl(
    side: &str,
    quantity: &Bound<'_, PyAny>,
    entry_price: f64,
    exit_price: f64,
) -> PyResult<(f64, Option<f64>)> {
    let side = entry::side(side).ok_or_else(|| PyValueError::new_err("side"))?;
    let quantity = amount_of(quantity)?;
    let pnl = entry::entry_pnl(side, quantity, entry_price, exit_price);
    Ok((pnl.pnl, pnl.pnl_pct))
}

/// Whether an update with these keys changes an input to the P&L.
#[pyfunction]
fn journal_update_clears_pnl(keys: Vec<String>) -> bool {
    entry::update_clears_pnl(keys.iter().map(String::as_str))
}

/// The stored `tags` column read back, as JSON text (the entry model checks
/// it is a list of text).
#[pyfunction]
#[pyo3(signature = (stored=None))]
fn journal_read_tags(stored: Option<&str>) -> String {
    tags::read_stored(stored).to_string()
}

/// The `tags` column for a list of tags: Python's `json.dumps(tags)`.
#[pyfunction]
fn journal_write_tags(tags: Vec<String>) -> String {
    tags::write_stored(&tags)
}

/// Python's `datetime.fromisoformat(text)`, or `None` where it raises.
#[pyfunction]
fn journal_fromisoformat(text: &str) -> Option<Parts> {
    isotime::fromisoformat(text).map(|t| parts(&t))
}

/// A stored time read back: ISO text, a naive time taken as IST; `None` for
/// text that does not read.
#[pyfunction]
#[pyo3(signature = (text=None))]
fn journal_stored_time(text: Option<&str>) -> Option<Parts> {
    isotime::fromisoformat(text?).map(|t| parts(&t.or_offset(isotime::IST_OFFSET_US)))
}

/// Python's `isoformat()` of a time.
#[pyfunction]
fn journal_isoformat(time: Parts) -> String {
    isotime::isoformat(&from_parts(time))
}

/// Python's `datetime.fromtimestamp(t, IST)` of an int or float.
///
/// Raises what Python raised: `ValueError`, `OverflowError` or `OSError`.
#[pyfunction]
fn journal_from_timestamp(timestamp: &Bound<'_, PyAny>) -> PyResult<Parts> {
    let read = if timestamp.is_instance_of::<PyFloat>() {
        isotime::from_timestamp_ist(isotime::Timestamp::Float(timestamp.extract()?))
    } else {
        let text = if timestamp.is_instance_of::<PyBool>() {
            u8::from(timestamp.extract::<bool>()?).to_string()
        } else {
            int_text(timestamp)?
        };
        isotime::from_timestamp_ist(isotime::Timestamp::Int(&text))
    };
    read.map(|t| parts(&t)).map_err(raised)
}

/// The journal's statistics. Each entry is `(pnl, restored, strategy,
/// entry_time_iso, setup_quality, execution_quality)`; the answer is the
/// `JournalStats` fields, breakdowns as dicts in Python's insertion order.
#[pyfunction]
#[allow(clippy::type_complexity)] // the tuple is the crossing shape
fn journal_stats<'py>(
    py: Python<'py>,
    entries: Vec<(
        Option<f64>,
        bool,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
    )>,
) -> PyResult<Bound<'py, PyDict>> {
    let entries: Vec<stats::StatsEntry> = entries
        .into_iter()
        .map(
            |(pnl, restored, strategy, entry_time, setup_quality, execution_quality)| {
                stats::StatsEntry {
                    pnl,
                    restored,
                    strategy,
                    entry_time,
                    setup_quality,
                    execution_quality,
                }
            },
        )
        .collect();
    let s = py.detach(|| stats::stats(&entries));
    let dict = PyDict::new(py);
    dict.set_item("total_entries", s.total_entries)?;
    dict.set_item("closed_entries", s.closed_entries)?;
    dict.set_item("win_count", s.win_count)?;
    dict.set_item("loss_count", s.loss_count)?;
    dict.set_item("win_rate", s.win_rate)?;
    dict.set_item("avg_pnl", s.avg_pnl)?;
    dict.set_item("total_pnl", s.total_pnl)?;
    dict.set_item("best_trade_pnl", s.best_trade_pnl)?;
    dict.set_item("worst_trade_pnl", s.worst_trade_pnl)?;
    dict.set_item("avg_setup_quality", s.avg_setup_quality)?;
    dict.set_item("avg_execution_quality", s.avg_execution_quality)?;
    for (name, rows) in [
        ("by_strategy", &s.by_strategy),
        ("by_day_of_week", &s.by_day_of_week),
    ] {
        let breakdown = PyDict::new(py);
        for (key, value) in rows {
            breakdown.set_item(key, value)?;
        }
        dict.set_item(name, breakdown)?;
    }
    Ok(dict)
}

/// The CSV export of entry rows (tagged JSON: a list of dicts as the store
/// writes them), as Python's `csv.DictWriter` wrote it.
#[pyfunction]
fn journal_csv(rows: &str) -> PyResult<String> {
    let rows = tagged_list(rows)?
        .iter()
        .map(|row| dict_of(row).ok_or_else(|| PyTypeError::new_err("a dict")))
        .collect::<PyResult<Vec<_>>>()?;
    csv::export(&rows).map_err(raised)
}

/// One broker tradebook row (tagged JSON) read for the import, with `now` the
/// current IST time: tagged JSON text of `{"skip": code}` (`not_object`,
/// `malformed`, `invalid`) or `{"symbol", "exchange", "side", "quantity",
/// "price", "entry_time", "day", "strategy"}`, the strategy being the row's
/// own value.
///
/// Raises what Python let through (`OverflowError`).
#[pyfunction]
fn journal_import_row(row: &str, now: Parts) -> PyResult<String> {
    let row = tagged(row)?;
    let read = import::read_row(&row, from_parts(now)).map_err(raised)?;
    let answer = match read {
        Err(skip) => json!({"skip": match skip {
            import::Skip::NotObject => "not_object",
            import::Skip::Malformed => "malformed",
            import::Skip::Invalid => "invalid",
        }}),
        Ok(row) => {
            let quantity = row.quantity.parse::<i64>().map_or_else(
                |_| json!({"$py": "int", "value": row.quantity}),
                Value::from,
            );
            json!({
                "symbol": row.symbol,
                "exchange": row.exchange,
                "side": row.side,
                "quantity": quantity,
                "price": float_value(row.price),
                "entry_time": row.entry_time.map(|t| {
                    let p = parts(&t);
                    json!([p.0, p.1, p.2, p.3, p.4, p.5, p.6, p.7])
                }),
                "day": row.day,
                "strategy": row.strategy,
            })
        }
    };
    Ok(answer.to_string())
}

/// Whether an entry already in the journal (`(quantity_text, entry_price)`)
/// matches an imported row: the same quantity and a price within 0.001.
#[pyfunction]
fn journal_is_duplicate(existing: Vec<(String, f64)>, quantity: String, price: f64) -> bool {
    import::is_duplicate(&existing, &quantity, price)
}

// ---------------------------------------------------------------------------
// Daily notes and route arguments
// ---------------------------------------------------------------------------

/// Whether text is a real ASCII `YYYY-MM-DD` date.
#[pyfunction]
fn journal_valid_note_date(text: &str) -> bool {
    notes::valid_date(text)
}

/// Whether a note's content is within the 100,000-character limit.
#[pyfunction]
fn journal_note_fits(content: &str) -> bool {
    notes::content_fits(content)
}

/// `(word_count, preview)` of a note, as the listing shows it.
#[pyfunction]
fn journal_note_listing(content: &str) -> (usize, String) {
    (
        notes::word_count(content),
        notes::preview(content).to_owned(),
    )
}

/// A route's int query argument: `default` when absent, else Python's
/// `int(text)` held between `lo` and `hi`; `None` where `int()` refuses it.
#[pyfunction]
#[pyo3(signature = (raw, default, lo, hi))]
fn journal_query_int(raw: Option<&str>, default: i64, lo: i64, hi: i64) -> Option<i64> {
    notes::query_int(raw, default, lo, hi)
}

/// The `tags` query argument split: comma-separated, stripped, no empty ones.
#[pyfunction]
fn journal_query_tags(raw: &str) -> Vec<String> {
    notes::query_tags(raw)
}

/// Whether a flag query argument is on (`1`, `true`, `yes`).
#[pyfunction]
#[pyo3(signature = (raw=None))]
fn journal_query_flag(raw: Option<&str>) -> bool {
    notes::query_flag(raw)
}

// ---------------------------------------------------------------------------
// Screenshots
// ---------------------------------------------------------------------------

/// Whether a trade key is non-empty text of at most 300 characters.
#[pyfunction]
fn journal_screenshot_trade_key_ok(trade_key: &str) -> bool {
    screenshot::trade_key_ok(trade_key)
}

/// `(content_type, bytes)` of a screenshot data URL.
///
/// Raises `ValueError(code)`: `not_data_url`, `content_type`, `too_large`,
/// `base64` or `empty`.
#[pyfunction]
fn journal_decode_screenshot<'py>(
    py: Python<'py>,
    data_url: &str,
) -> PyResult<(String, Bound<'py, PyBytes>)> {
    let (content_type, bytes) = screenshot::decode_data_url(data_url)
        .map_err(|refusal| PyValueError::new_err(refusal.code()))?;
    Ok((content_type.to_owned(), PyBytes::new(py, &bytes)))
}

/// The image file's name for a screenshot: `<id>.<ext>`.
#[pyfunction]
fn journal_screenshot_file_name(id: &str, content_type: &str) -> String {
    format!("{id}.{}", screenshot::extension(content_type))
}

/// Standard base64 with padding.
#[pyfunction]
fn journal_base64(bytes: &[u8]) -> String {
    screenshot::encode(bytes)
}

/// `data:<content_type>;base64,<bytes>`.
#[pyfunction]
fn journal_screenshot_data_url(content_type: &str, bytes: &[u8]) -> String {
    screenshot::data_url(content_type, bytes)
}

/// The image file at `path`, or `None` when it cannot be read.
#[pyfunction]
fn journal_read_screenshot<'py>(py: Python<'py>, path: PathBuf) -> Option<Bound<'py, PyBytes>> {
    py.detach(|| store::read_screenshot_file(&path))
        .map(|bytes| PyBytes::new(py, &bytes))
}

/// Whether the image file at `path` exists.
#[pyfunction]
fn journal_screenshot_exists(path: PathBuf) -> bool {
    store::screenshot_file_exists(&path)
}

// ---------------------------------------------------------------------------
// Order analytics, P&L tracker and trade logger
// ---------------------------------------------------------------------------

/// Every order-analytics answer for a list of orders (tagged JSON), as JSON
/// text: `{method: {"ok": value} | {"error": code}}`.
#[pyfunction]
fn journal_order_analytics(py: Python<'_>, orders: &str) -> PyResult<String> {
    let orders = tagged_list(orders)?;
    Ok(py.detach(|| analytics::analyse(&orders).to_json().to_string()))
}

/// One P&L snapshot of trades, positions (tagged JSON lists) and a
/// last-price map (tagged JSON): `(realized, unrealized, total,
/// trade_count)`.
#[pyfunction]
fn journal_tracker_snapshot(
    trades: &str,
    positions: &str,
    ltp: &str,
) -> PyResult<(f64, f64, f64, usize)> {
    let snapshot = tracker::snapshot(
        &tagged_list(trades)?,
        &tagged_list(positions)?,
        &tagged(ltp)?,
    )
    .map_err(raised)?;
    Ok((
        snapshot.realized,
        snapshot.unrealized,
        snapshot.total,
        snapshot.trade_count,
    ))
}

/// The tracker's summary over its snapshots, oldest first, as tagged JSON.
#[pyfunction]
fn journal_tracker_summary(snapshots: Vec<(f64, f64, f64, usize)>) -> String {
    let snapshots: Vec<tracker::Snapshot> = snapshots
        .into_iter()
        .map(
            |(realized, unrealized, total, trade_count)| tracker::Snapshot {
                realized,
                unrealized,
                total,
                trade_count,
            },
        )
        .collect();
    tracker::summary(&snapshots).to_string()
}

/// The trade logger's P&L of a closed trade.
///
/// Raises `TypeError` for a quantity that is not an int or a float.
#[pyfunction]
fn journal_trade_pnl(
    action: &str,
    quantity: &Bound<'_, PyAny>,
    entry_price: f64,
    exit_price: f64,
) -> PyResult<f64> {
    let quantity = amount_of(quantity)?;
    Ok(entry::trade_pnl(action, quantity, entry_price, exit_price))
}

/// The trade logger's slippage: `|price - expected|` for a fill with a
/// price above zero, else `None`.
#[pyfunction]
#[pyo3(signature = (price, expected=None))]
fn journal_slippage(price: f64, expected: Option<f64>) -> Option<f64> {
    logger::slippage(price, expected)
}

/// A day's summary of trades (tagged JSON list of `[pnl, fees]`):
/// `(total, winning, losing, gross_pnl, fees, net_pnl, max_drawdown)`.
///
/// Raises `TypeError` for a P&L or fee that is not a number.
#[pyfunction]
#[allow(clippy::type_complexity)] // the tuple is the crossing shape
fn journal_day_summary(trades: &str) -> PyResult<(usize, usize, usize, f64, f64, f64, f64)> {
    let trades = tagged_list(trades)?
        .into_iter()
        .map(|pair| match pair {
            Value::Array(mut items) if items.len() == 2 => {
                let fees = items.pop().unwrap_or(Value::Null);
                let pnl = items.pop().unwrap_or(Value::Null);
                Ok((pnl, fees))
            }
            _ => Err(PyTypeError::new_err("a [pnl, fees] pair")),
        })
        .collect::<PyResult<Vec<_>>>()?;
    let s = logger::day_summary(&trades).map_err(raised)?;
    Ok((
        s.total_trades,
        s.winning_trades,
        s.losing_trades,
        s.gross_pnl,
        s.fees,
        s.net_pnl,
        s.max_drawdown,
    ))
}

/// Winning trades as a percentage of all trades; 0 with none.
#[pyfunction]
fn journal_win_rate(total: usize, winning: usize) -> f64 {
    logger::win_rate(total, winning)
}

/// Net P&L per trade; 0 with none.
#[pyfunction]
fn journal_average_per_trade(net: f64, total: usize) -> f64 {
    logger::average_per_trade(net, total)
}

// ---------------------------------------------------------------------------
// The journal database
// ---------------------------------------------------------------------------

pub(crate) fn sqlite_error(py: Python<'_>, class: &str, message: String) -> PyErr {
    match py
        .import("sqlite3")
        .and_then(|module| module.getattr(class))
        .and_then(|class| class.cast_into::<PyType>().map_err(PyErr::from))
    {
        Ok(class) => PyErr::from_type(class, message),
        Err(error) => error,
    }
}

/// The Python exception for a store failure: `sqlite3.IntegrityError` for a
/// constraint, `sqlite3.OperationalError` for any other SQLite failure,
/// `OSError` for the file system and `ValueError(code)` for a refused
/// screenshot or column.
fn store_error(py: Python<'_>, error: JournalError) -> PyErr {
    if error.is_constraint() {
        return sqlite_error(py, "IntegrityError", error.to_string());
    }
    match error {
        JournalError::Sqlite(e) => sqlite_error(py, "OperationalError", e.to_string()),
        JournalError::Io(e) => PyOSError::new_err(e.to_string()),
        JournalError::Column(name) => PyValueError::new_err(("column", name)),
        JournalError::Refused(refusal) => PyValueError::new_err(refusal.code()),
    }
}

fn sql_value(value: &Bound<'_, PyAny>) -> PyResult<SqlValue> {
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
    } else if value.is_instance_of::<PyBytes>() {
        Ok(SqlValue::Blob(value.extract()?))
    } else {
        Err(PyTypeError::new_err(format!(
            "type '{}' is not supported",
            value.get_type().name()?
        )))
    }
}

fn columns(row: &Bound<'_, PyAny>) -> PyResult<Vec<(String, SqlValue)>> {
    let mut out = Vec::new();
    for pair in row.try_iter()? {
        let (name, value): (String, Bound<'_, PyAny>) = pair?.extract()?;
        out.push((name, sql_value(&value)?));
    }
    Ok(out)
}

fn row_dict<'py>(py: Python<'py>, row: store::Row) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    for (name, value) in row {
        match value {
            SqlValue::Null => dict.set_item(name, py.None())?,
            SqlValue::Integer(i) => dict.set_item(name, i)?,
            SqlValue::Real(f) => dict.set_item(name, f)?,
            SqlValue::Text(t) => dict.set_item(name, t)?,
            SqlValue::Blob(b) => dict.set_item(name, PyBytes::new(py, &b))?,
        }
    }
    Ok(dict)
}

fn screenshot_dict<'py>(py: Python<'py>, record: &Screenshot) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("id", &record.id)?;
    dict.set_item("trade_key", &record.trade_key)?;
    dict.set_item("content_sha256", &record.content_sha256)?;
    dict.set_item("content_type", &record.content_type)?;
    dict.set_item("size", record.size)?;
    dict.set_item("created_at", &record.created_at)?;
    Ok(dict)
}

/// The trade journal's SQLite database (`journal.sqlite`): entries, tags, the
/// full-text index, daily notes and screenshot rows. Every call releases
/// the GIL while SQLite works; calls on one store take turns.
#[pyclass(module = "flinttrade_native._native")]
struct JournalStore {
    db: Mutex<Option<JournalDb>>,
}

impl JournalStore {
    fn with<T: Send>(
        &self,
        py: Python<'_>,
        work: impl FnOnce(&mut JournalDb) -> Result<T, JournalError> + Send,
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
impl JournalStore {
    /// Opens the journal at `path` (`":memory:"` for one in memory). A DuckDB
    /// file from before the SQLite move is moved aside first.
    #[new]
    fn new(py: Python<'_>, path: PathBuf) -> PyResult<Self> {
        let db = py
            .detach(|| JournalDb::open(&path))
            .map_err(|error| store_error(py, error))?;
        Ok(Self {
            db: Mutex::new(Some(db)),
        })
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

    /// Creates the tables, indexes, full-text index and triggers.
    fn initialise(&self, py: Python<'_>) -> PyResult<()> {
        self.with(py, |db| db.initialise())
    }

    /// Adds an entry from `(column, value)` pairs and indexes its tags.
    fn add_entry(&self, py: Python<'_>, row: &Bound<'_, PyAny>, tags: Vec<String>) -> PyResult<()> {
        let row = columns(row)?;
        let tags = tags::indexed(&tags);
        self.with(py, move |db| db.add_entry(&row, &tags))
    }

    /// The entry row with `id` as a dict, or `None`.
    fn get_entry<'py>(&self, py: Python<'py>, id: String) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.with(py, move |db| db.get_entry(&id))?
            .map(|row| row_dict(py, row))
            .transpose()
    }

    /// Entry rows matching the filters, newest first.
    #[pyo3(signature = (start_date=None, end_date=None, symbol=None, strategy=None, tags=Vec::new(), side=None, limit=500, offset=0))]
    #[allow(clippy::too_many_arguments)] // JournalFilters' fields
    fn list_entries<'py>(
        &self,
        py: Python<'py>,
        start_date: Option<String>,
        end_date: Option<String>,
        symbol: Option<String>,
        strategy: Option<String>,
        tags: Vec<String>,
        side: Option<String>,
        limit: i64,
        offset: i64,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let filters = EntryFilters {
            start_date,
            end_date,
            symbol,
            strategy,
            tags,
            side,
            limit,
            offset,
        };
        self.with(py, move |db| db.list_entries(&filters))?
            .into_iter()
            .map(|row| row_dict(py, row))
            .collect()
    }

    /// Sets `(column, value)` pairs on entry `id` and re-indexes its tags.
    fn update_entry(
        &self,
        py: Python<'_>,
        id: String,
        columns_to_set: &Bound<'_, PyAny>,
        tags: Vec<String>,
    ) -> PyResult<()> {
        let set = columns(columns_to_set)?;
        let tags = tags::indexed(&tags);
        self.with(py, move |db| db.update_entry(&id, &set, &tags))
    }

    /// Deletes entry `id` and its tags; `False` when there was none.
    fn delete_entry(&self, py: Python<'_>, id: String) -> PyResult<bool> {
        self.with(py, move |db| db.delete_entry(&id))
    }

    /// Full-text search, most relevant first; never raises for the query.
    #[pyo3(signature = (query, limit=100, offset=0))]
    fn search<'py>(
        &self,
        py: Python<'py>,
        query: String,
        limit: i64,
        offset: i64,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        self.with(py, move |db| db.search(&query, limit, offset))?
            .into_iter()
            .map(|row| row_dict(py, row))
            .collect()
    }

    /// `(date, content, updated_at)` of the note for `date`, or `None`.
    fn daily_note(
        &self,
        py: Python<'_>,
        date: String,
    ) -> PyResult<Option<(String, String, String)>> {
        Ok(self
            .with(py, move |db| db.daily_note(&date))?
            .map(|note| (note.date, note.content, note.updated_at)))
    }

    /// Saves the note and answers its `updated_at`; empty content deletes it
    /// and answers `None`.
    fn upsert_daily_note(
        &self,
        py: Python<'_>,
        date: String,
        content: String,
    ) -> PyResult<Option<String>> {
        self.with(py, move |db| db.upsert_daily_note(&date, &content))
    }

    /// `(date, updated_at, word_count, preview)` per note, newest day first.
    fn list_daily_notes(&self, py: Python<'_>) -> PyResult<Vec<(String, String, usize, String)>> {
        Ok(self
            .with(py, |db| db.list_daily_notes())?
            .into_iter()
            .map(|n| (n.date, n.updated_at, n.word_count, n.preview))
            .collect())
    }

    /// Attaches a screenshot, writing its file to `dir`: `(row, bytes,
    /// created)`. Raises `ValueError(code)` for a refused trade key or data
    /// URL.
    fn add_screenshot<'py>(
        &self,
        py: Python<'py>,
        dir: PathBuf,
        trade_key: String,
        data_url: String,
    ) -> PyResult<(Bound<'py, PyDict>, Bound<'py, PyBytes>, bool)> {
        let (record, bytes, created) =
            self.with(py, move |db| db.add_screenshot(&dir, &trade_key, &data_url))?;
        Ok((
            screenshot_dict(py, &record)?,
            PyBytes::new(py, &bytes),
            created,
        ))
    }

    /// Every screenshot row, newest first.
    fn screenshots<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        self.with(py, |db| db.screenshots())?
            .iter()
            .map(|record| screenshot_dict(py, record))
            .collect()
    }

    /// The screenshot row `id`, or `None`.
    fn screenshot<'py>(&self, py: Python<'py>, id: String) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.with(py, move |db| db.screenshot(&id))?
            .as_ref()
            .map(|record| screenshot_dict(py, record))
            .transpose()
    }

    /// Deletes screenshot `id` and its file in `dir`; `False` when there was
    /// none.
    fn delete_screenshot(&self, py: Python<'_>, dir: PathBuf, id: String) -> PyResult<bool> {
        self.with(py, move |db| db.delete_screenshot(&dir, &id))
    }

    /// The database file's path, `None` in memory.
    #[getter]
    fn path(&self, py: Python<'_>) -> PyResult<Option<String>> {
        self.with(py, |db| {
            Ok(db
                .connection()
                .path()
                .filter(|p| !p.is_empty())
                .map(str::to_owned))
        })
    }
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(journal_side, module)?,
        wrap_pyfunction!(journal_quality_ok, module)?,
        wrap_pyfunction!(journal_entry_pnl, module)?,
        wrap_pyfunction!(journal_update_clears_pnl, module)?,
        wrap_pyfunction!(journal_read_tags, module)?,
        wrap_pyfunction!(journal_write_tags, module)?,
        wrap_pyfunction!(journal_fromisoformat, module)?,
        wrap_pyfunction!(journal_stored_time, module)?,
        wrap_pyfunction!(journal_isoformat, module)?,
        wrap_pyfunction!(journal_from_timestamp, module)?,
        wrap_pyfunction!(journal_stats, module)?,
        wrap_pyfunction!(journal_csv, module)?,
        wrap_pyfunction!(journal_import_row, module)?,
        wrap_pyfunction!(journal_is_duplicate, module)?,
        wrap_pyfunction!(journal_valid_note_date, module)?,
        wrap_pyfunction!(journal_note_fits, module)?,
        wrap_pyfunction!(journal_note_listing, module)?,
        wrap_pyfunction!(journal_query_int, module)?,
        wrap_pyfunction!(journal_query_tags, module)?,
        wrap_pyfunction!(journal_query_flag, module)?,
        wrap_pyfunction!(journal_screenshot_trade_key_ok, module)?,
        wrap_pyfunction!(journal_decode_screenshot, module)?,
        wrap_pyfunction!(journal_screenshot_file_name, module)?,
        wrap_pyfunction!(journal_base64, module)?,
        wrap_pyfunction!(journal_screenshot_data_url, module)?,
        wrap_pyfunction!(journal_read_screenshot, module)?,
        wrap_pyfunction!(journal_screenshot_exists, module)?,
        wrap_pyfunction!(journal_order_analytics, module)?,
        wrap_pyfunction!(journal_tracker_snapshot, module)?,
        wrap_pyfunction!(journal_tracker_summary, module)?,
        wrap_pyfunction!(journal_trade_pnl, module)?,
        wrap_pyfunction!(journal_slippage, module)?,
        wrap_pyfunction!(journal_day_summary, module)?,
        wrap_pyfunction!(journal_win_rate, module)?,
        wrap_pyfunction!(journal_average_per_trade, module)?,
    ] {
        module.add_function(function)?;
    }
    module.add_class::<JournalStore>()
}
