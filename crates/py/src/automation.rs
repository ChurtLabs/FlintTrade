//! Bindings for `flinttrade-automation`: the cron manager's job table and run
//! ledger, the post-market job's trade-row reading, the report's figures and
//! the notification texts.
//!
//! Automation only notifies and logs; nothing here sends an order. A stored
//! trade row crosses as tagged JSON text (`flinttrade_native.tagged`); a
//! refusal raises the Python exception the job raised before.

use pyo3::exceptions::{PyAttributeError, PyOverflowError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString};

use flinttrade_automation::jobs::{self, ArgValue};
use flinttrade_automation::message::{self, NamedTrade, StrategyLine};
use flinttrade_automation::report::{self, Trade};
use flinttrade_automation::trade_row;
use flinttrade_core::journal::Raise;

fn raised(raise: Raise) -> PyErr {
    let code = raise.code();
    match raise {
        Raise::Type | Raise::ObjectText => PyTypeError::new_err(code),
        Raise::Value => PyValueError::new_err(code),
        Raise::Attribute => PyAttributeError::new_err(code),
        Raise::Overflow | Raise::Os => PyOverflowError::new_err(code),
    }
}

/// The text of `value` when it is a `str` (a subclass reads as its text).
fn text_of(value: &Bound<'_, PyAny>) -> Option<String> {
    value
        .cast::<PyString>()
        .ok()
        .and_then(|s| s.to_str().ok().map(str::to_owned))
}

/// A built-in job: `(name, description, trigger_type, trigger_args)`.
type PyDefaultJob = (String, String, String, Py<PyDict>);

/// The built-in jobs as `(name, description, trigger_type, trigger_args)`,
/// in order; `trigger_args` is a new dict each call.
#[pyfunction]
fn automation_default_jobs(py: Python<'_>) -> PyResult<Vec<PyDefaultJob>> {
    jobs::default_jobs()
        .into_iter()
        .map(|job| {
            let args = PyDict::new(py);
            for (key, value) in &job.trigger_args {
                match value {
                    ArgValue::Int(n) => args.set_item(key, n)?,
                    ArgValue::Text(t) => args.set_item(key, t)?,
                }
            }
            Ok((
                job.name.to_owned(),
                job.description.to_owned(),
                job.trigger_type.to_owned(),
                args.unbind(),
            ))
        })
        .collect()
}

/// The keys of `trigger_args` that go to the IST cron trigger, in order, or
/// None to leave the job to APScheduler's own trigger.
#[pyfunction]
fn automation_ist_cron_fields(trigger_args: &Bound<'_, PyDict>) -> PyResult<Option<Vec<String>>> {
    let zone = trigger_args.get_item("timezone")?;
    let timezone_is_ist = zone
        .as_ref()
        .and_then(text_of)
        .is_some_and(|zone| zone == jobs::IST_ZONE);
    let keys: Vec<Option<String>> = trigger_args
        .keys()
        .iter()
        .map(|key| text_of(&key))
        .collect();
    let borrowed: Vec<Option<&str>> = keys.iter().map(Option::as_deref).collect();
    Ok(jobs::ist_cron_fields(&borrowed, timezone_is_ist)
        .map(|fields| fields.into_iter().map(str::to_owned).collect()))
}

/// Whether a job with this status runs when its trigger fires.
#[pyfunction]
fn automation_may_run(status: &Bound<'_, PyAny>) -> bool {
    text_of(status).is_some_and(|status| jobs::may_run(&status))
}

/// What one run leaves on a job: `(run_count, error_count, keep_from,
/// duration_seconds)`, where the history keeps its entries from `keep_from`
/// once the run's entry is added.
#[pyfunction]
fn automation_record_run(
    run_count: i64,
    error_count: i64,
    history_len: usize,
    max_history: i64,
    succeeded: bool,
    duration: f64,
) -> PyResult<(i64, i64, usize, f64)> {
    let ledger = jobs::record_run(
        run_count,
        error_count,
        history_len,
        max_history,
        succeeded,
        duration,
    )
    .map_err(|_| PyOverflowError::new_err("job count past 64 bits"))?;
    Ok((
        ledger.run_count,
        ledger.error_count,
        ledger.keep_from,
        ledger.duration_seconds,
    ))
}

/// A stored trade row (tagged JSON) as `(symbol, exchange, action,
/// quantity_text, entry_price, exit_price, pnl, strategy)`.
#[pyfunction]
#[allow(clippy::type_complexity)]
fn automation_trade_row(
    row: &str,
) -> PyResult<(String, String, String, String, f64, f64, f64, String)> {
    let value: serde_json::Value = serde_json::from_str(row)
        .map_err(|e| PyValueError::new_err(format!("not tagged JSON: {e}")))?;
    let read = trade_row::read(&value).map_err(raised)?;
    Ok((
        read.symbol,
        read.exchange,
        read.action,
        read.quantity,
        read.entry_price,
        read.exit_price,
        read.pnl,
        read.strategy,
    ))
}

/// `(winning / total) * 100`, or 0.0 for no trades.
#[pyfunction]
fn automation_win_rate(winning: i64, total: i64) -> f64 {
    report::win_rate(winning, total)
}

/// The report's figures for trades given as their P&L and strategy labels
/// (None or empty for none): a dict of the counts, totals, `best` and
/// `worst` indexes and `breakdown`, a list of `(strategy, total_trades,
/// winning_trades, losing_trades, gross_pnl, net_pnl)`.
#[pyfunction]
fn automation_report(
    py: Python<'_>,
    pnls: Vec<f64>,
    strategies: Vec<Option<String>>,
) -> PyResult<Py<PyDict>> {
    if pnls.len() != strategies.len() {
        return Err(PyValueError::new_err("one strategy per P&L"));
    }
    let trades: Vec<Trade<'_>> = pnls
        .iter()
        .zip(&strategies)
        .map(|(pnl, strategy)| Trade {
            pnl: *pnl,
            strategy: strategy.as_deref(),
        })
        .collect();
    let figures = report::build(&trades);
    let dict = PyDict::new(py);
    dict.set_item("total_trades", figures.total_trades)?;
    dict.set_item("winning_trades", figures.winning_trades)?;
    dict.set_item("losing_trades", figures.losing_trades)?;
    dict.set_item("gross_pnl", figures.gross_pnl)?;
    dict.set_item("net_pnl", figures.net_pnl)?;
    dict.set_item("fees", figures.fees)?;
    dict.set_item("best", figures.best)?;
    dict.set_item("worst", figures.worst)?;
    let breakdown = PyList::empty(py);
    for s in figures.breakdown {
        breakdown.append((
            s.strategy,
            s.total_trades,
            s.winning_trades,
            s.losing_trades,
            s.gross_pnl,
            s.net_pnl,
        ))?;
    }
    dict.set_item("breakdown", breakdown)?;
    Ok(dict.unbind())
}

/// The post-market report's text.
#[pyfunction]
#[pyo3(signature = (report_date, total_trades, winning_trades, losing_trades, gross_pnl, net_pnl, best, worst, breakdown, analysis))]
#[allow(clippy::too_many_arguments)]
fn automation_report_text(
    report_date: &str,
    total_trades: i64,
    winning_trades: i64,
    losing_trades: i64,
    gross_pnl: f64,
    net_pnl: f64,
    best: Option<(String, f64)>,
    worst: Option<(String, f64)>,
    breakdown: Vec<(String, f64, i64, i64)>,
    analysis: &str,
) -> String {
    fn named(trade: Option<&(String, f64)>) -> Option<NamedTrade<'_>> {
        trade.map(|(symbol, pnl)| NamedTrade {
            symbol: symbol.as_str(),
            pnl: *pnl,
        })
    }
    message::daily_report(&message::DailyReport {
        report_date,
        total_trades,
        winning_trades,
        losing_trades,
        gross_pnl,
        net_pnl,
        best: named(best.as_ref()),
        worst: named(worst.as_ref()),
        breakdown: breakdown
            .iter()
            .map(
                |(strategy, net_pnl, total_trades, winning_trades)| StrategyLine {
                    strategy: strategy.as_str(),
                    net_pnl: *net_pnl,
                    total_trades: *total_trades,
                    winning_trades: *winning_trades,
                },
            )
            .collect(),
        analysis,
    })
}

/// The health check's failure text at `hour:minute` IST.
#[pyfunction]
fn automation_health_check_text(hour: u8, minute: u8, error: &str) -> String {
    message::health_check_failed(hour, minute, error)
}

/// The square-off warning.
#[pyfunction]
const fn automation_square_off_text() -> &'static str {
    message::SQUARE_OFF_WARNING
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(automation_default_jobs, module)?,
        wrap_pyfunction!(automation_ist_cron_fields, module)?,
        wrap_pyfunction!(automation_may_run, module)?,
        wrap_pyfunction!(automation_record_run, module)?,
        wrap_pyfunction!(automation_trade_row, module)?,
        wrap_pyfunction!(automation_win_rate, module)?,
        wrap_pyfunction!(automation_report, module)?,
        wrap_pyfunction!(automation_report_text, module)?,
        wrap_pyfunction!(automation_health_check_text, module)?,
        wrap_pyfunction!(automation_square_off_text, module)?,
    ] {
        module.add_function(function)?;
    }
    Ok(())
}
