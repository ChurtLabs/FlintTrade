//! Bindings for `flinttrade_core::session`: market sessions and the trading
//! calendar.
//!
//! Dates cross as ISO strings (`2026-12-07`), times as `HH:MM:SS`, and
//! instants as RFC 3339 strings with their offset (any offset is read as the
//! same moment in IST; instants come back in IST). A contract is
//! `(kind, expiry)`, where kind is `segment`, `unreadable`, `equity`,
//! `index`, `commodity_non_agri`, `commodity_agri` or `other`: what the
//! instrument module reads from the symbol. `pre_open` says the exchange
//! takes the contract in its F&O pre-open (the caller decides).
//! Exchanges are read the way today's Python reads each function's
//! argument: exactly, or trimmed and upper-cased.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime, Time};

use flinttrade_core::instrument::symbol::CommodityClass;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::schedule::GateSkip;
use flinttrade_core::session::{
    self as core, Calendar, Contract, DeploySegment, Instrument, SessionDecision, SpecialSession,
    Underlying, Venue,
};

type PyContract = (String, Option<String>);
/// `(reason, a, b)` for a skipped cron fire.
type PyGateSkip = (&'static str, Option<String>, Option<String>);
/// `(date, kind, open, close, exchanges, pre_open)`.
type PySpecial = (
    String,
    &'static str,
    String,
    String,
    Vec<&'static str>,
    Option<String>,
);
/// `(exchange, phase, order_entry, order_close, square_off, reason)`.
type PyDecision = (
    String,
    Option<&'static str>,
    &'static str,
    Option<String>,
    Option<String>,
    &'static str,
);

fn bad(what: &str, value: &str) -> PyErr {
    PyValueError::new_err(format!("invalid {what} {value:?}"))
}

fn parse_date(text: &str) -> PyResult<Date> {
    Date::parse(text, format_description!("[year]-[month]-[day]")).map_err(|_| bad("date", text))
}

fn format_date(on: Date) -> String {
    on.to_string()
}

fn parse_time(text: &str) -> PyResult<Time> {
    Time::parse(text, format_description!("[hour]:[minute]:[second]"))
        .or_else(|_| Time::parse(text, format_description!("[hour]:[minute]")))
        .map_err(|_| bad("time", text))
}

fn format_time(time: Time) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )
}

fn parse_instant(text: &str) -> PyResult<IstDateTime> {
    OffsetDateTime::parse(text, &Rfc3339)
        .map(IstDateTime::from_offset)
        .map_err(|_| bad("RFC 3339 instant", text))
}

fn format_instant(at: IstDateTime) -> String {
    at.as_offset()
        .format(&Rfc3339)
        .unwrap_or_else(|_| at.unix_millis().to_string())
}

fn exact_venue(code: &str) -> PyResult<Venue> {
    Venue::from_code(code).map_err(|_| bad("exchange", code))
}

fn contract(value: &PyContract) -> PyResult<Contract> {
    let expiry = value.1.as_deref().map(parse_date).transpose()?;
    let listed = |underlying| Contract::Listed { underlying, expiry };
    Ok(match value.0.as_str() {
        "segment" => Contract::Segment,
        "unreadable" => Contract::Unreadable,
        "equity" => listed(Underlying::Equity),
        "index" => listed(Underlying::Index),
        "commodity_non_agri" => listed(Underlying::Commodity(CommodityClass::NonAgri)),
        "commodity_agri" => listed(Underlying::Commodity(CommodityClass::Agri)),
        "other" => listed(Underlying::Other),
        other => return Err(bad("contract kind", other)),
    })
}

fn dates(values: Option<Vec<String>>) -> PyResult<Option<Vec<Date>>> {
    values
        .map(|values| values.iter().map(|v| parse_date(v)).collect())
        .transpose()
}

fn special(session: &SpecialSession) -> PySpecial {
    (
        format_date(session.date),
        session.kind.code(),
        format_time(session.open),
        format_time(session.close),
        session.venues.iter().map(|v| v.code()).collect(),
        session.pre_open.map(format_time),
    )
}

fn special_from(value: &PySpecial2) -> PyResult<SpecialSession> {
    Ok(SpecialSession {
        date: parse_date(&value.0)?,
        kind: core::SpecialKind::Muhurat,
        open: parse_time(&value.1)?,
        close: parse_time(&value.2)?,
        venues: value
            .3
            .iter()
            .map(|c| exact_venue(c))
            .collect::<PyResult<_>>()?,
        pre_open: value.4.as_deref().map(parse_time).transpose()?,
    })
}

/// A supplied special session: `(date, open, close, exchanges, pre_open)`.
type PySpecial2 = (String, String, String, Vec<String>, Option<String>);

fn decision(exchange: String, decision: &SessionDecision) -> PyDecision {
    (
        exchange,
        decision.phase.map(core::CashPhase::code),
        decision.order_entry.code(),
        decision.order_close.map(format_instant),
        decision.square_off.map(format_instant),
        decision.reason.code(),
    )
}

fn unknown(exchange: String) -> PyDecision {
    decision(exchange, &SessionDecision::UNKNOWN_EXCHANGE)
}

struct Query {
    symbol: Option<String>,
    contract: Contract,
    expiry_calendar: Option<Vec<Date>>,
    risk_increasing: bool,
    pre_open: bool,
}

impl Query {
    fn new(
        symbol: Option<String>,
        contract_value: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
        risk_increasing: bool,
    ) -> PyResult<Self> {
        Self::with_pre_open(
            symbol,
            contract_value,
            expiry_calendar,
            risk_increasing,
            false,
        )
    }

    fn with_pre_open(
        symbol: Option<String>,
        contract_value: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
        risk_increasing: bool,
        pre_open: bool,
    ) -> PyResult<Self> {
        Ok(Self {
            symbol,
            contract: contract_value
                .as_ref()
                .map(contract)
                .transpose()?
                .unwrap_or(Contract::Segment),
            expiry_calendar: dates(expiry_calendar)?,
            risk_increasing,
            pre_open,
        })
    }

    fn instrument(&self) -> Instrument<'_> {
        Instrument {
            symbol: self.symbol.as_deref(),
            contract: self.contract,
            expiry_calendar: self.expiry_calendar.as_deref(),
            risk_increasing: self.risk_increasing,
            pre_open: self.pre_open,
        }
    }
}

/// `(open, close)` for an exchange (exact code) on a date, with no special
/// session. Raises `ValueError` for an unknown exchange.
#[pyfunction]
fn session_standard_hours(exchange: &str, on: &str) -> PyResult<(String, String)> {
    core::standard_hours(exact_venue(exchange)?, parse_date(on)?)
        .map(|(open, close)| (format_time(open), format_time(close)))
        .ok_or_else(|| bad("exchange", exchange))
}

/// `(open, close)` for an exchange (exact code) on a date, a built-in
/// special session included. Raises `ValueError` for an unknown exchange.
#[pyfunction]
fn session_market_hours(exchange: &str, on: &str) -> PyResult<(String, String)> {
    let specials = core::builtin_special_sessions();
    core::market_hours(&specials, exact_venue(exchange)?, parse_date(on)?)
        .map(|(open, close)| (format_time(open), format_time(close)))
        .ok_or_else(|| bad("exchange", exchange))
}

/// The built-in special session on a date for an exchange (exact code), or
/// the first on that date when `exchange` is None.
#[pyfunction]
#[pyo3(signature = (on, exchange=None))]
fn session_special(on: &str, exchange: Option<&str>) -> PyResult<Option<PySpecial>> {
    let specials = core::builtin_special_sessions();
    let on = parse_date(on)?;
    let found = match exchange {
        None => core::special_session(&specials, on, None),
        Some(code) => match Venue::from_code(code) {
            Ok(venue) => core::special_session(&specials, on, Some(venue)),
            Err(_) => specials
                .iter()
                .find(|s| s.date == on && s.venues.is_empty()),
        },
    };
    Ok(found.map(special))
}

/// Built-in special sessions on or after a date, by date, at most `limit`.
#[pyfunction]
fn session_upcoming(from: &str, limit: usize) -> PyResult<Vec<PySpecial>> {
    let specials = core::builtin_special_sessions();
    Ok(core::upcoming_sessions(&specials, parse_date(from)?, limit)
        .into_iter()
        .map(special)
        .collect())
}

/// The NSE cash phase code at minutes past IST midnight on a session date.
#[pyfunction]
fn session_nse_cash_phase(minutes: u32, on: &str) -> PyResult<&'static str> {
    Ok(core::nse_cash_phase(minutes, parse_date(on)?).code())
}

/// The cash phase code during the 8 Nov 2026 Muhurat session.
#[pyfunction]
fn session_muhurat_equity_phase(minutes: u32) -> &'static str {
    core::muhurat_equity_phase(minutes).code()
}

/// Closing-auction order entry: None, True (15:31–15:38) or False.
#[pyfunction]
fn session_cash_auction_order_entry(at: &str) -> PyResult<Option<bool>> {
    Ok(core::cash_auction_order_entry(parse_instant(at)?))
}

/// Closing-auction order entry code (`auction_entry`, `limit_only` or
/// `closed`), or None outside the auction.
#[pyfunction]
fn session_cash_auction_entry(at: &str) -> PyResult<Option<&'static str>> {
    Ok(core::cash_auction_entry(parse_instant(at)?).map(core::OrderEntry::code))
}

/// Pre-open order entry code (`pre_open`, `limit_only` or `closed`), or
/// None outside the pre-open.
#[pyfunction]
fn session_pre_open_order_entry(at: &str) -> PyResult<Option<&'static str>> {
    Ok(core::pre_open_order_entry(parse_instant(at)?).map(core::OrderEntry::code))
}

/// The close (`HH:MM:SS`) for one contract, or None when it stays shut.
/// The exchange is trimmed and upper-cased; an unknown one is shut.
#[pyfunction]
#[pyo3(signature = (exchange, on, contract, expiry_calendar=None, risk_increasing=true, apply_special=true))]
fn session_contract_close(
    exchange: &str,
    on: &str,
    contract: PyContract,
    expiry_calendar: Option<Vec<String>>,
    risk_increasing: bool,
    apply_special: bool,
) -> PyResult<Option<String>> {
    let query = Query::new(None, Some(contract), expiry_calendar, risk_increasing)?;
    let on = parse_date(on)?;
    let specials = core::builtin_special_sessions();
    Ok(Venue::parse(exchange)
        .and_then(|venue| {
            core::derivative_contract_close(
                &specials,
                venue,
                on,
                &query.instrument(),
                apply_special,
            )
        })
        .map(format_time))
}

/// What a canonical symbol reads as for the session rules: the contract
/// `(kind, expiry)` the other session functions take. None or a blank
/// symbol is the segment.
#[pyfunction]
#[pyo3(signature = (symbol=None))]
fn session_contract(symbol: Option<&str>) -> PyContract {
    contract_tuple(Contract::from_canonical_symbol(symbol))
}

fn contract_tuple(contract: Contract) -> PyContract {
    let kind = match contract {
        Contract::Segment => "segment",
        Contract::Unreadable => "unreadable",
        Contract::Listed { underlying, .. } => match underlying {
            Underlying::Equity => "equity",
            Underlying::Index => "index",
            Underlying::Commodity(CommodityClass::NonAgri) => "commodity_non_agri",
            Underlying::Commodity(CommodityClass::Agri) => "commodity_agri",
            Underlying::Other => "other",
        },
    };
    (kind.to_owned(), contract.symbol_expiry().map(format_date))
}

/// The expiry that decides an index contract's close, or None.
#[pyfunction]
#[pyo3(signature = (contract, expiry_calendar=None, risk_increasing=true))]
fn session_authoritative_expiry(
    contract: PyContract,
    expiry_calendar: Option<Vec<String>>,
    risk_increasing: bool,
) -> PyResult<Option<String>> {
    let query = Query::new(None, Some(contract), expiry_calendar, risk_increasing)?;
    Ok(core::authoritative_expiry(
        query.contract,
        query.expiry_calendar.as_deref(),
        risk_increasing,
    )
    .map(format_date))
}

/// The admission answer before holidays, with the built-in special sessions:
/// `(exchange, phase, order_entry, order_close, square_off, reason)`.
#[pyfunction]
#[pyo3(signature = (exchange, at, symbol=None, contract=None, expiry_calendar=None, risk_increasing=true, apply_special=true, pre_open=false))]
#[allow(clippy::too_many_arguments)]
fn session_decision(
    exchange: &str,
    at: &str,
    symbol: Option<String>,
    contract: Option<PyContract>,
    expiry_calendar: Option<Vec<String>>,
    risk_increasing: bool,
    apply_special: bool,
    pre_open: bool,
) -> PyResult<PyDecision> {
    let name = exchange.trim().to_uppercase();
    let at = parse_instant(at)?;
    let query = Query::with_pre_open(symbol, contract, expiry_calendar, risk_increasing, pre_open)?;
    let Some(venue) = Venue::parse(exchange) else {
        return Ok(unknown(name));
    };
    let answer = core::session_decision(
        &Calendar::default(),
        venue,
        at,
        &query.instrument(),
        apply_special,
    );
    Ok(decision(name, &answer))
}

/// Supplied special sessions as `(date, open, close, exchanges, pre_open)`.
fn supplied(sessions: Option<Vec<PySpecial2>>) -> PyResult<Vec<SpecialSession>> {
    sessions
        .unwrap_or_default()
        .iter()
        .map(special_from)
        .collect()
}

/// `open`, `closed` or `absent` for a supplied special session.
#[pyfunction]
#[pyo3(signature = (at, sessions, exchange="NFO"))]
fn session_fo_state(
    at: &str,
    sessions: Option<Vec<PySpecial2>>,
    exchange: &str,
) -> PyResult<&'static str> {
    Ok(core::fo_session_state(
        parse_instant(at)?,
        &supplied(sessions)?,
        Venue::parse(exchange),
    )
    .code())
}

/// `(stage, open, pre_open, equity_cutoff, fo_pre_open_cutoff, fo_normal_cutoff)`.
type PyAmoNote = (&'static str, i32, i32, i32, i32, i32);

/// After-market order cut-offs before a supplied Muhurat session, in
/// minutes past midnight: `(stage, open, pre_open, equity_cutoff,
/// fo_pre_open_cutoff, fo_normal_cutoff)`, or None.
#[pyfunction]
#[pyo3(signature = (at, sessions, exchange="NFO"))]
fn session_muhurat_amo_note(
    at: &str,
    sessions: Option<Vec<PySpecial2>>,
    exchange: &str,
) -> PyResult<Option<PyAmoNote>> {
    Ok(core::muhurat_amo_note(
        parse_instant(at)?,
        &supplied(sessions)?,
        Venue::parse(exchange),
    )
    .map(|note| {
        (
            note.stage.code(),
            note.open,
            note.pre_open,
            note.equity_cutoff,
            note.fo_pre_open_cutoff,
            note.fo_normal_cutoff,
        )
    }))
}

/// Whether the Muhurat funds note applies.
#[pyfunction]
#[pyo3(signature = (at, sessions, exchange="NFO"))]
fn session_muhurat_funds_note(
    at: &str,
    sessions: Option<Vec<PySpecial2>>,
    exchange: &str,
) -> PyResult<bool> {
    Ok(core::muhurat_funds_note_applies(
        parse_instant(at)?,
        &supplied(sessions)?,
        Venue::parse(exchange),
    ))
}

/// Whether a deploy is frozen for these exchanges (exact codes; anything
/// else counts as equity; None or empty means equity).
#[pyfunction]
#[pyo3(signature = (exchanges, at))]
fn session_deploy_frozen(exchanges: Option<Vec<String>>, at: &str) -> PyResult<bool> {
    let segments: Vec<DeploySegment> = exchanges
        .unwrap_or_default()
        .iter()
        .map(|code| Venue::from_code(code).map_or(DeploySegment::Equity, Venue::deploy_segment))
        .collect();
    Ok(core::is_deploy_frozen(&segments, parse_instant(at)?))
}

/// One calendar day: `(date, closed, sessions)`, where closed lists exchange
/// codes or `*` for every exchange, and each session is
/// `(exchange, start, end, symbols)`.
type PyDay = (
    String,
    Vec<String>,
    Vec<(String, String, String, Vec<String>)>,
);

/// An exchange calendar: holidays and calendar sessions, with the built-in
/// special sessions. Unknown exchange codes in it are ignored.
#[pyclass(frozen)]
pub(crate) struct SessionCalendar {
    calendar: Calendar,
}

impl SessionCalendar {
    /// The calendar itself, for the other bindings that read one.
    pub(crate) const fn calendar(&self) -> &Calendar {
        &self.calendar
    }

    fn ask<T>(
        &self,
        exchange: &str,
        query: &Query,
        answer: impl FnOnce(&Calendar, Venue, &Instrument<'_>) -> T,
    ) -> Option<T> {
        Venue::parse(exchange).map(|venue| answer(&self.calendar, venue, &query.instrument()))
    }
}

#[pymethods]
impl SessionCalendar {
    #[new]
    #[pyo3(signature = (days=Vec::new(), holidays=Vec::new()))]
    fn new(days: Vec<PyDay>, holidays: Vec<String>) -> PyResult<Self> {
        let mut calendar = Calendar::default();
        for (on, closed, sessions) in days {
            let on = parse_date(&on)?;
            calendar.note_day(on);
            for code in closed {
                if code == "*" {
                    calendar.close_all(on);
                } else if let Ok(venue) = Venue::from_code(&code) {
                    calendar.close(on, venue);
                }
            }
            for (code, start, end, symbols) in sessions {
                if let Ok(venue) = Venue::from_code(&code) {
                    let symbols: Vec<&str> = symbols.iter().map(String::as_str).collect();
                    calendar.open_session(
                        on,
                        venue,
                        parse_time(&start)?,
                        parse_time(&end)?,
                        &symbols,
                    );
                }
            }
        }
        for on in holidays {
            calendar.add_holiday(parse_date(&on)?);
        }
        Ok(Self { calendar })
    }

    /// `(open, close)` for the exchange on a date, or None.
    #[pyo3(signature = (exchange, on, symbol=None, contract=None, expiry_calendar=None, risk_increasing=true))]
    fn market_session(
        &self,
        exchange: &str,
        on: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
        risk_increasing: bool,
    ) -> PyResult<Option<(String, String)>> {
        let on = parse_date(on)?;
        let query = Query::new(symbol, contract, expiry_calendar, risk_increasing)?;
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                calendar.market_session(venue, on, instrument)
            })
            .flatten()
            .map(|(open, close)| (format_time(open), format_time(close))))
    }

    /// The admission answer with weekends and holidays.
    #[pyo3(signature = (exchange, at, symbol=None, contract=None, expiry_calendar=None, risk_increasing=true, pre_open=false))]
    #[allow(clippy::too_many_arguments)]
    fn admit(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
        risk_increasing: bool,
        pre_open: bool,
    ) -> PyResult<PyDecision> {
        let at = parse_instant(at)?;
        let query =
            Query::with_pre_open(symbol, contract, expiry_calendar, risk_increasing, pre_open)?;
        let name = exchange.trim().to_uppercase();
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                core::admit_session(calendar, venue, at, instrument)
            })
            .map_or_else(
                || unknown(name.clone()),
                |answer| decision(name.clone(), &answer),
            ))
    }

    /// Whether a new order is accepted. The exchange code must be exact,
    /// except that any spelling of DELTA is open.
    #[pyo3(signature = (exchange, at, symbol=None, contract=None, expiry_calendar=None, risk_increasing=true, pre_open=false))]
    #[allow(clippy::too_many_arguments)]
    fn is_market_open(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
        risk_increasing: bool,
        pre_open: bool,
    ) -> PyResult<bool> {
        let at = parse_instant(at)?;
        let query =
            Query::with_pre_open(symbol, contract, expiry_calendar, risk_increasing, pre_open)?;
        if Venue::parse(exchange) == Some(Venue::Delta) {
            return Ok(true);
        }
        let Ok(venue) = Venue::from_code(exchange) else {
            return Ok(false);
        };
        Ok(core::is_market_open(
            &self.calendar,
            venue,
            at,
            &query.instrument(),
        ))
    }

    /// Whether the runner's session is running (read with the given intent).
    #[pyo3(signature = (exchange, at, symbol=None, contract=None, expiry_calendar=None, risk_increasing=true))]
    fn session_active(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
        risk_increasing: bool,
    ) -> PyResult<bool> {
        let at = parse_instant(at)?;
        let query = Query::new(symbol, contract, expiry_calendar, risk_increasing)?;
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                calendar.session_active(venue, at, instrument)
            })
            .unwrap_or(false))
    }

    /// The market-hours gate on a strategy's cron fire: None when it runs,
    /// else `(reason, a, b)`: `("unknown_exchange", None, None)`,
    /// `("weekend", date, None)`, `("holiday", date, None)` or
    /// `("outside_hours", open, close)`.
    #[pyo3(signature = (exchange, at, symbol=None))]
    fn cron_gate(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<&str>,
    ) -> PyResult<Option<PyGateSkip>> {
        let at = parse_instant(at)?;
        Ok(
            match flinttrade_core::schedule::gate(&self.calendar, exchange, symbol, at) {
                Ok(()) => None,
                Err(skip) => Some(match skip {
                    GateSkip::UnknownExchange => (skip.code(), None, None),
                    GateSkip::Weekend { date } | GateSkip::Holiday { date } => {
                        (skip.code(), Some(format_date(date)), None)
                    }
                    GateSkip::OutsideHours { open, close } => (
                        skip.code(),
                        Some(format_time(open)),
                        Some(format_time(close)),
                    ),
                }),
            },
        )
    }

    /// Whole seconds until the intraday square-off, or None.
    #[pyo3(signature = (exchange, at, symbol=None, contract=None))]
    fn time_to_square_off(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
    ) -> PyResult<Option<i64>> {
        let at = parse_instant(at)?;
        let query = Query::new(symbol, contract, None, false)?;
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                calendar.time_to_square_off(venue, at, instrument.symbol, instrument.contract)
            })
            .flatten()
            .map(|left| left.whole_seconds()))
    }

    /// Whether the intraday square-off is due.
    #[pyo3(signature = (exchange, at, symbol=None, contract=None, expiry_calendar=None))]
    fn should_square_off(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
        expiry_calendar: Option<Vec<String>>,
    ) -> PyResult<bool> {
        let at = parse_instant(at)?;
        let query = Query::new(symbol, contract, expiry_calendar, false)?;
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                calendar.should_square_off(venue, at, instrument)
            })
            .unwrap_or(false))
    }

    /// The next session open after the instant, or None.
    #[pyo3(signature = (exchange, at, symbol=None, contract=None))]
    fn next_open(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
    ) -> PyResult<Option<String>> {
        let at = parse_instant(at)?;
        let query = Query::new(symbol, contract, None, false)?;
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                calendar.next_open(venue, at, instrument)
            })
            .flatten()
            .map(format_instant))
    }

    /// The next session close after the instant, or None.
    #[pyo3(signature = (exchange, at, symbol=None, contract=None))]
    fn next_close(
        &self,
        exchange: &str,
        at: &str,
        symbol: Option<String>,
        contract: Option<PyContract>,
    ) -> PyResult<Option<String>> {
        let at = parse_instant(at)?;
        let query = Query::new(symbol, contract, None, false)?;
        Ok(self
            .ask(exchange, &query, |calendar, venue, instrument| {
                calendar.next_close(venue, at, instrument)
            })
            .flatten()
            .map(format_instant))
    }
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<SessionCalendar>()?;
    module.add_function(wrap_pyfunction!(session_standard_hours, module)?)?;
    module.add_function(wrap_pyfunction!(session_market_hours, module)?)?;
    module.add_function(wrap_pyfunction!(session_special, module)?)?;
    module.add_function(wrap_pyfunction!(session_upcoming, module)?)?;
    module.add_function(wrap_pyfunction!(session_nse_cash_phase, module)?)?;
    module.add_function(wrap_pyfunction!(session_muhurat_equity_phase, module)?)?;
    module.add_function(wrap_pyfunction!(session_cash_auction_order_entry, module)?)?;
    module.add_function(wrap_pyfunction!(session_cash_auction_entry, module)?)?;
    module.add_function(wrap_pyfunction!(session_pre_open_order_entry, module)?)?;
    module.add_function(wrap_pyfunction!(session_contract_close, module)?)?;
    module.add_function(wrap_pyfunction!(session_contract, module)?)?;
    module.add_function(wrap_pyfunction!(session_authoritative_expiry, module)?)?;
    module.add_function(wrap_pyfunction!(session_decision, module)?)?;
    module.add_function(wrap_pyfunction!(session_fo_state, module)?)?;
    module.add_function(wrap_pyfunction!(session_muhurat_amo_note, module)?)?;
    module.add_function(wrap_pyfunction!(session_muhurat_funds_note, module)?)?;
    module.add_function(wrap_pyfunction!(session_deploy_frozen, module)?)?;
    Ok(())
}
