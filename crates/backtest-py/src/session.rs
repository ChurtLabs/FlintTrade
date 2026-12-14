//! The session tracker classes: `SessionConfig`, `SessionState` and
//! `SessionTracker`.

use flinttrade_backtest::session::{SessionConfig, SessionState, SessionTracker};
use pyo3::prelude::*;

/// Market session configuration.
///
/// Defaults to NSE equity hours. Continuous ends 15:15 on CAS names
/// (as of Aug 2026); `market_close_minutes` remains 15:30 for the CAS
/// book / non-CAS CTS close. Squareoff defaults to 15:25.
#[pyclass(name = "SessionConfig", get_all, set_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PySessionConfig {
    /// Market open in minutes from midnight (IST). NSE = 9*60+15 = 555.
    pub market_open_minutes: u32,
    /// Market close in minutes from midnight (IST). NSE cash book / non-CAS
    /// CTS = 15:30; green "open" UI must use [`nse_cash_phase_on`], not this flat close.
    pub market_close_minutes: u32,
    /// Pre-market start in minutes from midnight. NSE = 9*60 = 540.
    pub pre_market_start_minutes: u32,
    /// Post-market end in minutes from midnight. NSE post-close ends 16:00.
    pub post_market_end_minutes: u32,
    /// Minutes before close at which squareoff is triggered. Default = 5.
    pub squareoff_buffer_minutes: u32,
}

impl From<SessionConfig> for PySessionConfig {
    fn from(config: SessionConfig) -> Self {
        PySessionConfig {
            market_open_minutes: config.market_open_minutes,
            market_close_minutes: config.market_close_minutes,
            pre_market_start_minutes: config.pre_market_start_minutes,
            post_market_end_minutes: config.post_market_end_minutes,
            squareoff_buffer_minutes: config.squareoff_buffer_minutes,
        }
    }
}

impl From<PySessionConfig> for SessionConfig {
    fn from(config: PySessionConfig) -> Self {
        SessionConfig::new(
            config.market_open_minutes,
            config.market_close_minutes,
            config.pre_market_start_minutes,
            config.post_market_end_minutes,
            config.squareoff_buffer_minutes,
        )
    }
}

#[pymethods]
impl PySessionConfig {
    #[new]
    #[pyo3(signature = (
        market_open_minutes = 555,
        market_close_minutes = 930,
        pre_market_start_minutes = 540,
        post_market_end_minutes = 960,
        squareoff_buffer_minutes = 5
    ))]
    pub fn new(
        market_open_minutes: u32,
        market_close_minutes: u32,
        pre_market_start_minutes: u32,
        post_market_end_minutes: u32,
        squareoff_buffer_minutes: u32,
    ) -> Self {
        SessionConfig::new(
            market_open_minutes,
            market_close_minutes,
            pre_market_start_minutes,
            post_market_end_minutes,
            squareoff_buffer_minutes,
        )
        .into()
    }

    fn __repr__(&self) -> String {
        let open_h = self.market_open_minutes / 60;
        let open_m = self.market_open_minutes % 60;
        let close_h = self.market_close_minutes / 60;
        let close_m = self.market_close_minutes % 60;
        format!(
            "SessionConfig({:02}:{:02}–{:02}:{:02} IST)",
            open_h, open_m, close_h, close_m
        )
    }
}

/// Per-bar session state snapshot.
#[pyclass(name = "SessionState", get_all, from_py_object)]
#[derive(Clone, Debug, Default)]
pub struct PySessionState {
    /// True on the first bar of a new session.
    pub session_open: bool,
    /// True when market closes (last bar of a session).
    pub session_close: bool,
    /// True while within regular market hours.
    pub is_market_hours: bool,
    /// True during pre-market window.
    pub is_pre_market: bool,
    /// True during post-market window.
    pub is_post_market: bool,
    /// True on the first bar that crosses the squareoff threshold.
    pub squareoff_triggered: bool,
    /// Intraday high tracked since session open.
    pub session_high: f64,
    /// Intraday low tracked since session open.
    pub session_low: f64,
    /// First price of the session.
    pub session_open_price: f64,
}

impl From<SessionState> for PySessionState {
    fn from(state: SessionState) -> Self {
        PySessionState {
            session_open: state.session_open,
            session_close: state.session_close,
            is_market_hours: state.is_market_hours,
            is_pre_market: state.is_pre_market,
            is_post_market: state.is_post_market,
            squareoff_triggered: state.squareoff_triggered,
            session_high: state.session_high,
            session_low: state.session_low,
            session_open_price: state.session_open_price,
        }
    }
}

#[pymethods]
impl PySessionState {
    fn __repr__(&self) -> String {
        format!(
            "SessionState(market={}, pre={}, post={}, sq={}, high={:.2}, low={:.2})",
            self.is_market_hours,
            self.is_pre_market,
            self.is_post_market,
            self.squareoff_triggered,
            self.session_high,
            self.session_low,
        )
    }
}

/// Stateful session tracker for Indian market hours.
///
/// Feed each bar's timestamp and OHLC through `update()`. The returned
/// `SessionState` reflects whether the bar falls within market hours,
/// pre-market, post-market, or triggers squareoff.
///
/// All timestamps are Unix epoch **nanoseconds**.
///
/// # Example
/// ```
/// use flinttrade_backtest::session::{SessionConfig, SessionTracker};
///
/// let mut tracker = SessionTracker::new(SessionConfig::nse_equity());
/// // 2024-01-15 09:15:00 IST = 2024-01-15 03:45:00 UTC = 1705290300 seconds since epoch
/// let ts_ns = 1705290300_i64 * 1_000_000_000;
/// let state = tracker.update(0, ts_ns, 19500.0, 19520.0, 19490.0, 19510.0, None, None);
/// assert!(state.is_market_hours);
/// assert!(state.session_open);
/// ```
#[pyclass(name = "SessionTracker")]
#[derive(Debug)]
pub struct PySessionTracker(SessionTracker);

#[pymethods]
impl PySessionTracker {
    #[new]
    pub fn new(config: PySessionConfig) -> Self {
        Self(SessionTracker::new(config.into()))
    }

    /// Process one bar and return the current `SessionState`.
    ///
    /// Args:
    ///     idx: Bar index (for bookkeeping; not used internally).
    ///     timestamp_ns: Unix nanosecond timestamp of the bar.
    ///     open/high/low/close: OHLC prices used for session high/low tracking.
    ///     prev_timestamp_ns: Preceding bar's timestamp (optional).
    ///     next_timestamp_ns: Following bar's timestamp (optional, used to
    ///                        detect session end on the last intraday bar).
    #[allow(
        clippy::too_many_arguments,
        reason = "preserve the established Python bar-update API"
    )]
    #[pyo3(signature = (idx, timestamp_ns, open, high, low, close, prev_timestamp_ns=None, next_timestamp_ns=None))]
    pub fn update(
        &mut self,
        idx: usize,
        timestamp_ns: i64,
        open: f64,
        high: f64,
        low: f64,
        close: f64,
        prev_timestamp_ns: Option<i64>,
        next_timestamp_ns: Option<i64>,
    ) -> PySessionState {
        self.0
            .update(
                idx,
                timestamp_ns,
                open,
                high,
                low,
                close,
                prev_timestamp_ns,
                next_timestamp_ns,
            )
            .into()
    }

    /// Whether currently inside a session.
    pub fn in_session(&self) -> bool {
        self.0.in_session()
    }

    /// Current session high (0.0 if no session started).
    pub fn session_high(&self) -> f64 {
        self.0.session_high()
    }

    /// Current session low (0.0 if no session started).
    pub fn session_low(&self) -> f64 {
        self.0.session_low()
    }

    /// First price of the current session.
    pub fn session_open_price(&self) -> f64 {
        self.0.session_open_price()
    }
}
