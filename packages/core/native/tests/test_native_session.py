"""The Rust session rules answer exactly as today's Python market hours.

The inputs come from the golden vectors in ``crates/core/tests/vectors/session``
(recorded by ``scripts/record_core_vectors/session.py``). Each one is asked of
both ``flinttrade_engine.market_hours`` (with the scheduler's calendar) and
the Rust bindings, live, and the answers must match.
"""

from __future__ import annotations

import json
from datetime import date, datetime, time, timedelta
from functools import cache
from pathlib import Path
from typing import Any

import flinttrade_native
import pytest
from flinttrade_core.symbol_utils import detect_instrument_type
from flinttrade_engine import market_hours as mh
from flinttrade_engine.safety import is_market_open
from flinttrade_engine.scheduler import IST, TimeScheduler

pytestmark = pytest.mark.unit

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "session"


@cache
def _load(name: str) -> Any:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


def _contract(symbol: str | None) -> tuple[str, str | None]:
    """What the session rules read from a symbol (the instrument module's job)."""
    if symbol is None or not symbol.strip():
        return ("segment", None)
    parsed = mh._contract_parts(symbol)
    if parsed is None:
        token = symbol.strip().upper()
        if " " not in token and token.replace("&", "").isalpha() and detect_instrument_type(token) == "equity":
            return ("equity", None)
        return ("unreadable", None)
    kind = detect_instrument_type(parsed[0])
    expiry = mh._symbol_expiry(symbol)
    return (kind if kind in {"equity", "index"} else "other", None if expiry is None else expiry.isoformat())


def _at(text: str) -> datetime:
    return datetime.fromisoformat(text).replace(tzinfo=IST)


def _iso(value: datetime | None) -> str | None:
    return None if value is None else value.isoformat()


def _decision(decision: mh.SessionDecision) -> tuple[Any, ...]:
    return (
        decision.exchange,
        decision.phase,
        decision.order_entry,
        _iso(decision.order_close),
        _iso(decision.square_off),
        decision.reason,
    )


@cache
def _scheduler() -> TimeScheduler:
    scheduler = TimeScheduler()
    scheduler.set_holidays(_load("calendar")["payload"], year="2026")
    return scheduler


@cache
def _native_calendar() -> flinttrade_native.SessionCalendar:
    """The scheduler's loaded calendar, handed to Rust."""
    scheduler = _scheduler()
    days = [
        (
            day.isoformat(),
            sorted(entry.closed_exchanges),
            [(s.exchange, s.start.isoformat(), s.end.isoformat(), list(s.symbols)) for s in entry.open_sessions],
        )
        for day, entry in sorted(scheduler._calendar_days.items())
    ]
    holidays = sorted(d for dates in scheduler._holidays.values() for d in dates)
    return flinttrade_native.SessionCalendar(days, holidays)


def _special(session: mh.SpecialTradingSession | None) -> tuple[Any, ...] | None:
    if session is None:
        return None
    assert session.name.startswith("Muhurat Trading")
    return (
        session.session_date.isoformat(),
        "muhurat",
        session.open_time.isoformat(),
        session.close_time.isoformat(),
        list(session.exchanges),
        None if session.pre_open_time is None else session.pre_open_time.isoformat(),
    )


def _hours(fn, exchange: str, day: date) -> tuple[str, str] | None:
    try:
        return tuple(value.isoformat() for value in fn(exchange, day))  # type: ignore[return-value]
    except ValueError:
        return None


def test_standard_and_market_hours() -> None:
    def native(fn, exchange: str, day: str) -> tuple[str, str] | None:
        try:
            return fn(exchange, day)
        except ValueError:
            return None

    for exchange, day, _hours_recorded in _load("hours")["standard_hours"]:
        on = date.fromisoformat(day)
        assert native(flinttrade_native.session_standard_hours, exchange, day) == _hours(
            mh.get_standard_hours, exchange, on
        )
        assert native(flinttrade_native.session_market_hours, exchange, day) == _hours(
            mh.get_market_hours, exchange, on
        )


def test_special_sessions() -> None:
    for day, exchange, _ in _load("hours")["special_session"]:
        expected = _special(mh.is_special_session(date.fromisoformat(day), exchange))
        assert flinttrade_native.session_special(day, exchange) == expected
    for row in _load("hours")["upcoming"]:
        expected = [_special(s) for s in mh.list_upcoming_sessions(date.fromisoformat(row["from"]), row["limit"])]
        assert flinttrade_native.session_upcoming(row["from"], row["limit"]) == expected


def test_market_sessions_and_trading_days() -> None:
    scheduler = _scheduler()
    calendar = _native_calendar()
    for row in _load("hours")["market_session"]:
        on = date.fromisoformat(row["date"])
        options = {"symbol": row["symbol"], "risk_increasing": row["risk_increasing"]}
        found = scheduler.get_market_session(row["exchange"], on=on, **options)
        expected = None if found is None else (found[0].isoformat(), found[1].isoformat())
        native = calendar.market_session(row["exchange"], row["date"], contract=_contract(row["symbol"]), **options)
        assert native == expected, row


def test_phases() -> None:
    for day in ("2026-08-03", "2026-12-06", "2026-12-07", "2027-03-01"):
        on = date.fromisoformat(day)
        for minute in range(24 * 60):
            assert flinttrade_native.session_nse_cash_phase(minute, day) == mh.nse_cash_phase(minute, on)
    for minute in range(24 * 60):
        assert flinttrade_native.session_muhurat_equity_phase(minute) == mh.muhurat_equity_phase(minute)
    for at, _ in _load("phases")["auction"]:
        instant = _at(at)
        assert flinttrade_native.session_cash_auction_order_entry(instant.isoformat()) == (
            mh.cash_auction_order_entry(instant)
        )


def test_contract_closes() -> None:
    vectors = _load("contract_close")
    symbols = _load("calendar")["symbols"]
    for exchange, day, symbol_index, calendar_index, risk, apply_special, _close, _expiry in vectors["rows"]:
        symbol = symbols[symbol_index]
        calendar = vectors["calendars"][calendar_index]
        on = date.fromisoformat(day)
        expected = mh.derivative_contract_close(
            exchange,
            on,
            symbol=symbol,
            expiry_calendar=calendar,
            risk_increasing=bool(risk),
            apply_special=bool(apply_special),
        )
        native = flinttrade_native.session_contract_close(
            exchange, day, _contract(symbol), calendar, bool(risk), bool(apply_special)
        )
        assert native == (None if expected is None else expected.isoformat()), (exchange, day, symbol, calendar)
        expiry = mh.authoritative_expiry(symbol, calendar, risk_increasing=bool(risk))
        assert flinttrade_native.session_authoritative_expiry(_contract(symbol), calendar, bool(risk)) == (
            None if expiry is None else expiry.isoformat()
        )


def _check_runner(exchange: str, at: datetime, symbol: str | None) -> None:
    scheduler = _scheduler()
    calendar = _native_calendar()
    text = at.isoformat()
    contract = _contract(symbol)
    assert calendar.session_active(exchange, text, symbol, contract, None, False) == scheduler.session_active(
        exchange, at=at, symbol=symbol, risk_increasing=False
    )
    remaining = scheduler.time_to_square_off(exchange, at=at, symbol=symbol)
    assert calendar.time_to_square_off(exchange, text, symbol, contract) == (
        None if remaining is None else int(remaining.total_seconds())
    )
    assert calendar.should_square_off(exchange, text, symbol, contract) == scheduler.should_square_off(
        exchange, at=at, symbol=symbol
    )


def test_grid() -> None:
    grid = _load("grid")
    calendar = _native_calendar()
    scheduler = _scheduler()
    for row in grid["rows"]:
        day, clock = grid["dates"][row[0]], grid["times"][row[1]]
        exchange = grid["exchanges"][row[2]]
        at = datetime.combine(date.fromisoformat(day), time.fromisoformat(clock), tzinfo=IST)
        text = at.isoformat()
        assert flinttrade_native.session_decision(exchange, text) == _decision(mh.session_decision(exchange, at))
        assert calendar.admit(exchange, text) == _decision(mh.admit_session(exchange, at, market_calendar=scheduler))
        assert calendar.is_market_open(exchange, text) == is_market_open(exchange, at, market_calendar=scheduler)
        _check_runner(exchange, at, None)


def test_contract_grid() -> None:
    vectors = _load("contracts")
    symbols = _load("calendar")["symbols"]
    calendar = _native_calendar()
    scheduler = _scheduler()
    for row in vectors["rows"]:
        day = date.fromisoformat(vectors["dates"][row[0]])
        at = datetime.combine(day, time.fromisoformat(vectors["times"][row[1]]), tzinfo=IST)
        exchange = vectors["exchanges"][row[2]]
        symbol = symbols[row[3]]
        expiry_calendar = [day.isoformat()] if row[4] else None
        options = {"symbol": symbol, "expiry_calendar": expiry_calendar, "risk_increasing": bool(row[5])}
        native = (at.isoformat(), symbol, _contract(symbol), expiry_calendar, bool(row[5]))
        assert flinttrade_native.session_decision(exchange, *native) == _decision(
            mh.session_decision(exchange, at, **options)
        ), row
        assert calendar.admit(exchange, *native) == _decision(
            mh.admit_session(exchange, at, market_calendar=scheduler, **options)
        ), row
        assert calendar.is_market_open(exchange, *native) == is_market_open(
            exchange, at, market_calendar=scheduler, **options
        ), row
        if row[9] is not None:
            _check_runner(exchange, at, symbol)


def _next_reference(exchange: str, at: datetime) -> tuple[str | None, str | None]:
    """Next open and close after ``at`` from the scheduler's own sessions."""
    scheduler = _scheduler()
    schedule = scheduler.get_schedule(exchange)
    if schedule is None or schedule.is_24x7:
        return None, None
    opens_after = closes_after = None
    for offset in range(-1, 31):
        day = at.date() + timedelta(days=offset)
        session = scheduler.get_market_session(exchange, on=day, risk_increasing=False)
        if session is None:
            continue
        opens = datetime.combine(day, session[0], tzinfo=IST)
        closes = datetime.combine(day, session[1], tzinfo=IST)
        if closes < opens:
            closes += timedelta(days=1)
        opens_after = opens_after or (opens if opens > at else None)
        closes_after = closes_after or (closes if closes > at else None)
    return _iso(opens_after), _iso(closes_after)


def test_next_open_and_close() -> None:
    grid = _load("grid")
    calendar = _native_calendar()
    for row in grid["rows"][::7]:
        day, clock = grid["dates"][row[0]], grid["times"][row[1]]
        exchange = grid["exchanges"][row[2]]
        at = datetime.combine(date.fromisoformat(day), time.fromisoformat(clock), tzinfo=IST)
        expected = _next_reference(exchange, at)
        assert (calendar.next_open(exchange, at.isoformat()), calendar.next_close(exchange, at.isoformat())) == (
            expected
        ), (exchange, at)


def _word_note(note: tuple[str, int, int, int, int, int] | None) -> str | None:
    """Today's Python words the note like this; the UI will own the wording."""
    if note is None:
        return None
    stage, open_min, pre_open, equity, fo_pre, fo_normal = (note[0], *(mh._hhmm(m) for m in note[1:]))
    return {
        "collecting": (
            "F&O after-market orders for the Muhurat session are collected until "
            f"{fo_pre} IST, 3 minutes before pre-open, and until {fo_normal} IST, "
            f"4 minutes before the {open_min} normal open. Equity after-market orders are "
            f"collected until {equity} IST, 2 minutes before the {pre_open} equity pre-open."
        ),
        "fo_pre_open_closed": (
            "F&O after-market orders for Muhurat pre-open have closed. Orders for the "
            f"{open_min} normal open are collected until {fo_normal} IST. Equity "
            f"after-market orders are collected until {equity} IST."
        ),
        "equity_closed": (
            "Equity after-market orders for the Muhurat session have closed. F&O after-market "
            f"orders for the {open_min} normal open are collected until {fo_normal} IST."
        ),
        "closed": f"After-market orders for the Muhurat session have closed. F&O opens at {open_min} IST.",
    }[stage]


def test_muhurat_notes() -> None:
    vectors = _load("muhurat")
    supplied = [s for s in mh.SPECIAL_SESSIONS if s.session_date == date(2026, 11, 8)]
    no_pre_open = [mh.SpecialTradingSession(date(2026, 11, 8), "Muhurat Trading 2026", time(18, 15), time(19, 15))]
    sets = {"builtin": supplied, "no_pre_open": no_pre_open, "empty": [], "none": None}
    for label, exchange, at_text, _state, _note, _funds in vectors["rows"]:
        sessions = sets[label]
        native_sessions = (
            None
            if sessions is None
            else [
                (
                    s.session_date.isoformat(),
                    s.open_time.isoformat(),
                    s.close_time.isoformat(),
                    list(s.exchanges),
                    None if s.pre_open_time is None else s.pre_open_time.isoformat(),
                )
                for s in sessions
            ]
        )
        at = _at(at_text)
        text = at.isoformat()
        assert flinttrade_native.session_fo_state(text, native_sessions, exchange) == mh.fo_session_state(
            at, sessions, exchange
        )
        assert _word_note(flinttrade_native.session_muhurat_amo_note(text, native_sessions, exchange)) == (
            mh.muhurat_amo_note(at, sessions, exchange)
        )
        assert flinttrade_native.session_muhurat_funds_note(text, native_sessions, exchange) == (
            mh.muhurat_funds_note(at, sessions, exchange) is not None
        )


def test_deploy_freeze() -> None:
    scheduler = _scheduler()
    for exchanges, at_text, _frozen in _load("deploy"):
        at = _at(at_text)
        assert flinttrade_native.session_deploy_frozen(exchanges, at.isoformat()) == scheduler.is_deploy_frozen(
            exchanges, at=at
        )


def test_instants_in_other_offsets_are_read_as_the_same_moment() -> None:
    utc = "2026-12-07T10:00:00+00:00"  # 15:30 IST
    assert flinttrade_native.session_decision("NSE", utc)[5] == "auction_closed"
    with pytest.raises(ValueError, match="instant"):
        flinttrade_native.session_decision("NSE", "2026-12-07T15:30:00")
