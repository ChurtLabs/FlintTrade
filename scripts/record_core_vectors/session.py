"""Record golden vectors for flinttrade-core's market sessions.

Today's Python (``flinttrade_engine.market_hours`` and the scheduler's
calendar) answers a grid of exchanges, contracts and IST instants, and this
script writes the answers to ``crates/core/tests/vectors/session/*.json``,
compactly, so the files stay small enough to review.
The Rust tests replay them, and ``packages/core/native/tests/
test_native_session.py`` checks the Rust bindings against Python over them.

Run it again whenever the Python changes::

    uv run python scripts/record_core_vectors/session.py

The grid covers 3 Aug 2026 (closing auction and the 15:40 F&O close),
7 Dec 2026 (revised auction and the 15:45 F&O close), the Muhurat session on
8 Nov 2026, the 2025 Muhurat evening, an ordinary weekday before the
auction, the Friday before the revision, a Saturday, and a listed holiday on
which MCX keeps its evening session. Each published boundary is recorded one
minute either side, with the hours in between.

Encodings used in the files:

- an instant is the IST wall clock, ``YYYY-MM-DDTHH:MM:SS``;
- a time is ``HH:MM:SS``;
- a session decision is ``phase|order_entry|order_close|square_off|reason``,
  where the two instants are times on the decision's own date and an empty
  field means none.

Where Rust deliberately differs from today's Python (the owner's sign-off of
13 Dec 2026: the pre-open, the closing auction's market-order cut-off and
the runner's window on a weekday special session), a file also holds
``rust``: a list of ``{"register", "pointer", "value"}`` entries, each the
Rust answer at that JSON pointer of the file and the name of its register
row. The Rust answers come from a signed-off reference built here on top of
today's Python (``signed_off``), not from Rust.
"""

from __future__ import annotations

import json
import sys
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from dataclasses import replace
from datetime import date, datetime, time, timedelta
from pathlib import Path
from typing import Any

from flinttrade_core.symbol_utils import detect_instrument_type
from flinttrade_engine import market_hours as mh
from flinttrade_engine.scheduler import IST, TimeScheduler, _calendar_exchange

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "session"

EXCHANGES = [
    "NSE",
    "BSE",
    "NFO",
    "BFO",
    "CDS",
    "BCD",
    "MCX",
    "NCDEX",
    "NCO",
    "NSE_INDEX",
    "BSE_INDEX",
    "MCX_INDEX",
    "GLOBAL_INDEX",
    "DELTA",
]

DATES = [
    date(2025, 10, 20),  # Muhurat 2025, a Monday evening
    date(2026, 7, 31),  # ordinary Friday before the closing auction
    date(2026, 8, 3),  # closing auction starts, F&O closes 15:40
    date(2026, 11, 8),  # Muhurat 2026, a Sunday afternoon
    date(2026, 12, 4),  # last Friday before the revision
    date(2026, 12, 7),  # revised auction, F&O closes 15:45
    date(2026, 12, 12),  # Saturday
    date(2026, 12, 25),  # listed holiday; MCX keeps its evening session
]

#: Published boundaries, recorded one minute either side.
BOUNDARIES = [
    (0, 0),
    (9, 0),
    (9, 15),
    (10, 0),
    (12, 0),
    (14, 5),
    (14, 20),
    (15, 5),
    (15, 15),
    (15, 20),
    (15, 25),
    (15, 30),
    (15, 31),
    (15, 35),
    (15, 38),
    (15, 40),
    (15, 45),
    (15, 50),
    (16, 0),
    (16, 45),
    (17, 0),
    (18, 15),
    (19, 15),
    (19, 30),
    (23, 30),
    (23, 55),
]

#: Instants that fall between minutes.
SECONDS = [time(15, 29, 59), time(15, 30, 30), time(15, 37, 59), time(15, 44, 59), time(23, 59, 59)]

#: The holiday calendar the scheduler is given: a full closure, a holiday on
#: which MCX trades its evening session, a settlement holiday, and a
#: Saturday currency session limited to some symbols (which closes every
#: other exchange that day).
CALENDAR_PAYLOAD = [
    {"date": "2026-10-02", "description": "Mahatma Gandhi Jayanti", "holiday_type": "TRADING_HOLIDAY"},
    {
        "date": "2026-12-25",
        "description": "Christmas",
        "holiday_type": "TRADING_HOLIDAY",
        "closed_exchanges": ["NSE", "BSE", "NFO", "BFO", "CDS", "BCD", "NCDEX", "NCO"],
        "open_exchanges": [{"exchange": "MCX", "start_time": "17:00", "end_time": "23:55"}],
    },
    {
        "date": "2026-12-12",
        "description": "Saturday currency session for USDINR only",
        "holiday_type": "SPECIAL_SESSION",
        "closed_exchanges": [],
        "open_exchanges": [{"exchange": "CDS", "start_time": "10:00", "end_time": "14:00", "symbols": ["USDINR"]}],
    },
    {"date": "2026-12-07", "description": "Settlement holiday", "holiday_type": "SETTLEMENT_HOLIDAY"},
]


# ---------------------------------------------------------------------------
# The owner's sign-off of 13 Dec 2026: where Rust deliberately differs
# ---------------------------------------------------------------------------

#: Register rows (docs/RUST.md) for the deliberate differences.
PRE_OPEN = "session (pre-open)"
CLOSING_AUCTION = "session (closing auction)"
WEEKDAY_SPECIAL = "session (weekday special session)"

#: NSE's revised pre-open applies from this date (NSE's FAQs on the
#: pre-open session for the cash and F&O segments, Q2).
PRE_OPEN_REVISION = date(2026, 9, 7)

_PYTHON_SESSION_DECISION = mh.session_decision
_PYTHON_NSE_CASH_PHASE = mh.nse_cash_phase


def signed_cash_phase(minutes_from_midnight: int, on: date) -> str:
    """The cash phase with the pre-open and the auction's reference minute.

    From 7 Sep 2026: pre-open order entry 09:00-09:10, matching 09:10-09:12,
    buffer 09:12-09:15. From 7 Dec 2026: the reference price 15:30-15:31
    (NSE's FAQ on CAS 2.0, Q12).
    """
    minute = minutes_from_midnight
    if on >= PRE_OPEN_REVISION and 9 * 60 <= minute < 9 * 60 + 15:
        if minute < 9 * 60 + 10:
            return "pre-open"
        return "pre-open-matching" if minute < 9 * 60 + 12 else "pre-open-buffer"
    if on >= mh._CAS_REVISION and minute == 15 * 60 + 30:
        return "cas-reference"
    return _PYTHON_NSE_CASH_PHASE(minute, on)


def _pre_open_entry(at: datetime) -> str | None:
    """Pre-open order entry: market orders to 09:05, limit orders to 09:08."""
    clock = at.time().replace(tzinfo=None)
    if at.date() < PRE_OPEN_REVISION or not time(9, 0) <= clock < time(9, 15):
        return None
    if clock < time(9, 5):
        return "pre_open"
    return "limit_only" if clock < time(9, 8) else "closed"


def signed_session_decision(
    exchange: str,
    at: datetime,
    symbol: str | None = None,
    expiry_calendar: Any = None,
    risk_increasing: bool = True,
    *,
    apply_special: bool = True,
) -> mh.SessionDecision:
    """Today's decision with the signed-off cash pre-open and auction.

    No F&O contract is marked as in the pre-open here, so F&O is unchanged.
    """
    decision = _PYTHON_SESSION_DECISION(
        exchange,
        at,
        symbol=symbol,
        expiry_calendar=expiry_calendar,
        risk_increasing=risk_increasing,
        apply_special=apply_special,
    )
    if decision.exchange not in {"NSE", "BSE"}:
        return decision
    instant = at.astimezone(IST)
    day = instant.date()
    clock = instant.time().replace(tzinfo=None)
    special = mh.is_special_session(day, exchange=decision.exchange) if apply_special else None
    if special is not None and day == date(2026, 11, 8):
        return decision
    phase = signed_cash_phase(clock.hour * 60 + clock.minute, day)
    entry, reason = decision.order_entry, decision.reason
    if special is None:
        pre_open = _pre_open_entry(instant)
        if pre_open is not None:
            entry, reason = pre_open, ("pre_open_closed" if pre_open == "closed" else "pre_open")
        elif day >= mh._CAS_REVISION and time(15, 36) <= clock < time(15, 38):
            entry = "limit_only"
    return replace(decision, phase=phase, order_entry=entry, reason=reason)


class SignedOffScheduler(TimeScheduler):
    """The scheduler with the runner's window following admission on a
    weekday special session: the session's own open and close."""

    def get_market_session(
        self,
        exchange: str,
        *,
        on: date | None = None,
        symbol: str | None = None,
        expiry_calendar: Any = None,
        risk_increasing: bool = True,
    ) -> tuple[time, time] | None:
        found = super().get_market_session(
            exchange, on=on, symbol=symbol, expiry_calendar=expiry_calendar, risk_increasing=risk_increasing
        )
        key = exchange.strip().upper()
        if found is None or on is None or on.weekday() >= 5:
            return found
        day = self._calendar_days.get(on)
        if day is not None and any(
            s.exchange == _calendar_exchange(key) and s.matches(symbol) for s in day.open_sessions
        ):
            return found
        special = mh.is_special_session(on, exchange=key)
        if special is None:
            return found
        close = found[1] if key in {"NFO", "BFO"} else special.close_time
        return special.open_time, close


def signed_market_open(exchange: str, at: datetime, **options: Any) -> bool:
    """Admission with pre-open and limit-only entry counted as open."""
    from flinttrade_engine.safety import is_market_open

    if is_market_open(exchange, at, **options):
        return True
    decision = mh.admit_session(exchange, at, **options)
    return decision.order_entry in {"pre_open", "limit_only"}


@contextmanager
def signed_off() -> Iterator[None]:
    """Today's Python answering as the signed-off rules do."""
    mh.session_decision = signed_session_decision
    mh.nse_cash_phase = signed_cash_phase
    try:
        yield
    finally:
        mh.session_decision = _PYTHON_SESSION_DECISION
        mh.nse_cash_phase = _PYTHON_NSE_CASH_PHASE


def _differences(python: Any, rust: Any, pointer: str = "") -> Iterator[tuple[str, Any]]:
    """JSON pointers where the signed-off answer differs, with its value."""
    if isinstance(python, dict) and isinstance(rust, dict) and python.keys() == rust.keys():
        for key in python:
            yield from _differences(python[key], rust[key], f"{pointer}/{key}")
    elif isinstance(python, list) and isinstance(rust, list) and len(python) == len(rust):
        for index, (left, right) in enumerate(zip(python, rust, strict=True)):
            yield from _differences(left, right, f"{pointer}/{index}")
    elif python != rust:
        yield pointer, rust


def with_rust(python: Any, rust: Any, register_of: Callable[[str], str]) -> Any:
    """``python`` with the signed-off answers that differ listed under ``rust``."""
    overrides = [
        {"register": register_of(pointer), "pointer": pointer, "value": value}
        for pointer, value in _differences(python, rust)
    ]
    if not overrides:
        return python
    assert isinstance(python, dict)
    return {**python, "rust": overrides}


def _weekday_special(day: date, exchange: str) -> bool:
    return day.weekday() < 5 and mh.is_special_session(day, exchange=exchange) is not None


def _grid_register(grid: dict[str, Any]) -> Callable[[str], str]:
    def register(pointer: str) -> str:
        _, _, row, column = pointer.split("/")
        d, t, e = grid["rows"][int(row)][:3]
        day = date.fromisoformat(grid["dates"][d])
        if int(column) >= 6 or _weekday_special(day, grid["exchanges"][e]):
            return WEEKDAY_SPECIAL
        return PRE_OPEN if time.fromisoformat(grid["times"][t]) < time(12, 0) else CLOSING_AUCTION

    return register


def _phase_register(pointer: str) -> str:
    return PRE_OPEN if int(pointer.rsplit("/", 1)[1]) < 12 * 60 else CLOSING_AUCTION


def _times() -> list[time]:
    grid = {time(h, 0) for h in range(24)}
    for hour, minute in BOUNDARIES:
        at = datetime.combine(date(2000, 1, 2), time(hour, minute))
        for delta in (-1, 0, 1):
            grid.add((at + timedelta(minutes=delta)).time())
    grid.update(SECONDS)
    return sorted(grid)


#: Instants for the per-contract grid: the opens and every derivatives close.
CONTRACT_TIMES = sorted(
    {
        time(9, 14),
        time(9, 15),
        time(12, 0),
        time(14, 19),
        time(14, 20),
        time(15, 4),
        time(15, 5),
        time(15, 6),
        time(15, 19),
        time(15, 20),
        time(15, 21),
        time(15, 29),
        time(15, 30),
        time(15, 31),
        time(15, 39),
        time(15, 40),
        time(15, 41),
        time(15, 44),
        time(15, 44, 59),
        time(15, 45),
        time(15, 46),
    }
)

#: Dates for the per-contract grids.
CONTRACT_DATES = [date(2026, 7, 31), date(2026, 8, 3), date(2026, 11, 8), date(2026, 12, 7), date(2026, 12, 25)]


def _iso(value: date | time | datetime | None) -> str | None:
    if value is None:
        return None
    if isinstance(value, datetime):
        assert value.utcoffset() == timedelta(hours=5, minutes=30), value
        return value.replace(tzinfo=None).isoformat()
    return value.isoformat()


def contract_of(symbol: str | None) -> dict[str, Any]:
    """What the session rules read from a symbol: underlying kind and expiry."""
    if symbol is None or not symbol.strip():
        return {"kind": "segment", "expiry": None}
    parsed = mh._contract_parts(symbol)
    if parsed is None:
        token = symbol.strip().upper()
        if " " not in token and token.replace("&", "").isalpha() and detect_instrument_type(token) == "equity":
            return {"kind": "equity", "expiry": None}
        return {"kind": "unreadable", "expiry": None}
    kind = detect_instrument_type(parsed[0])
    return {
        "kind": kind if kind in {"equity", "index"} else "other",
        "expiry": _iso(mh._symbol_expiry(symbol)),
    }


def _symbols(day: date) -> list[str | None]:
    token = day.strftime("%d%b%y").upper()
    after = (day + timedelta(days=1)).strftime("%d%b%y").upper()
    before = (day - timedelta(days=1)).strftime("%d%b%y").upper()
    return [
        None,
        "",
        f"NIFTY{token}24000CE",
        f"NIFTY{after}24000PE",
        f"NIFTY{before}FUT",
        f"SENSEX{token}80000CE",
        f"RELIANCE{token}2500CE",
        f"M&M{after}3000PE",
        "RELIANCE",
        "NIFTY",
        "NIFTYDEC26FUT",
        f"GOLD{token}FUT",
        "BAD SYMBOL",
        "NIFTY2612070000CE",
    ]


def _symbol_table() -> dict[str, Any]:
    symbols: list[str | None] = []
    for day in sorted(set(DATES + CONTRACT_DATES + [date(2026, 12, 8), date(2027, 1, 1)])):
        for symbol in _symbols(day):
            if symbol not in symbols:
                symbols.append(symbol)
    return {"symbols": symbols, "contracts": [contract_of(symbol) for symbol in symbols]}


SYMBOLS = _symbol_table()


def _sym(symbol: str | None) -> int:
    return SYMBOLS["symbols"].index(symbol)


def _calendars(day: date) -> list[list[str] | None]:
    return [None, [day.isoformat()], [], ["not a date", (day + timedelta(days=7)).strftime("%d%b%y").upper()]]


def _parsed_calendar(raw: list[str] | None) -> list[str] | None:
    return None if raw is None else sorted(d.isoformat() for d in mh._calendar_dates(raw))


def _clock(value: datetime | None, on: date) -> str:
    if value is None:
        return ""
    assert value.date() == on, (value, on)
    return value.time().isoformat()


def _decision(decision: mh.SessionDecision, on: date) -> str:
    return "|".join(
        [
            decision.phase or "",
            decision.order_entry,
            _clock(decision.order_close, on),
            _clock(decision.square_off, on),
            decision.reason,
        ]
    )


def _scheduler() -> TimeScheduler:
    scheduler = TimeScheduler()
    scheduler.set_holidays(CALENDAR_PAYLOAD, year="2026")
    return scheduler


def calendar_record(scheduler: TimeScheduler) -> dict[str, Any]:
    """The scheduler's loaded calendar, in the form the Rust calendar takes."""
    days = []
    for day in sorted(scheduler._calendar_days):
        entry = scheduler._calendar_days[day]
        days.append(
            {
                "date": day.isoformat(),
                "closed": sorted(entry.closed_exchanges),
                "sessions": [
                    {
                        "exchange": session.exchange,
                        "start": _iso(session.start),
                        "end": _iso(session.end),
                        "symbols": list(session.symbols),
                    }
                    for session in entry.open_sessions
                ],
            }
        )
    holidays = sorted(d for dates in scheduler._holidays.values() for d in dates)
    return {"days": days, "holidays": holidays}


def _reference_next(
    scheduler: TimeScheduler, exchange: str, at: datetime, symbol: str | None
) -> tuple[str | None, str | None]:
    """Next session open after ``at``, and the next session close after it.

    An independent reference for the Rust ``next_open`` and ``next_close``,
    built only on ``get_market_session``. A session belongs to the day it
    opens, a close before its open is the next morning, and the search looks
    one day back and 30 days ahead.
    """
    schedule = scheduler.get_schedule(exchange)
    if schedule is None or schedule.is_24x7:
        return None, None
    next_open: datetime | None = None
    next_close: datetime | None = None
    for offset in range(-1, 31):
        day = at.date() + timedelta(days=offset)
        session = scheduler.get_market_session(exchange, on=day, symbol=symbol, risk_increasing=False)
        if session is None:
            continue
        opens = datetime.combine(day, session[0], tzinfo=IST)
        closes = datetime.combine(day, session[1], tzinfo=IST)
        if closes < opens:
            closes += timedelta(days=1)
        if next_open is None and opens > at:
            next_open = opens
        if next_close is None and closes > at:
            next_close = closes
        if next_open is not None and next_close is not None:
            break
    return _iso(next_open), _iso(next_close)


def _runner(scheduler: TimeScheduler, exchange: str, at: datetime, symbol: str | None) -> list[Any]:
    """session_active, time_to_square_off (seconds), should_square_off, next_open, next_close."""
    remaining = scheduler.time_to_square_off(exchange, at=at, symbol=symbol)
    next_open, next_close = _reference_next(scheduler, exchange, at, symbol)
    return [
        int(scheduler.session_active(exchange, at=at, symbol=symbol, risk_increasing=False)),
        None if remaining is None else int(remaining.total_seconds()),
        int(scheduler.should_square_off(exchange, at=at, symbol=symbol)),
        next_open,
        next_close,
    ]


def record_grid(scheduler: TimeScheduler, is_market_open: Callable[..., bool] | None = None) -> dict[str, Any]:
    """Every exchange at every grid instant, with no contract.

    Row: [date, time, exchange, decision, admit, market_open, session_active,
    time_to_square_off, should_square_off, next_open, next_close], where date,
    time and exchange index the lists beside the rows.
    """
    if is_market_open is None:
        from flinttrade_engine.safety import is_market_open

    times = _times()
    rows = []
    for d, day in enumerate(DATES):
        for t, clock in enumerate(times):
            at = datetime.combine(day, clock, tzinfo=IST)
            for e, exchange in enumerate(EXCHANGES):
                rows.append(
                    [
                        d,
                        t,
                        e,
                        _decision(mh.session_decision(exchange, at), day),
                        _decision(mh.admit_session(exchange, at, market_calendar=scheduler), day),
                        int(is_market_open(exchange, at, market_calendar=scheduler)),
                        *_runner(scheduler, exchange, at, None),
                    ]
                )
    return {
        "dates": [d.isoformat() for d in DATES],
        "times": [t.isoformat() for t in times],
        "exchanges": EXCHANGES,
        "rows": rows,
    }


def record_contracts(scheduler: TimeScheduler) -> dict[str, Any]:
    """NFO and BFO per contract, with and without a one-day expiry calendar.

    Row: [date, time, exchange, symbol, calendar, risk_increasing, decision,
    admit, market_open, runner], where calendar 1 means the expiry calendar
    lists only that date, and runner is the five runner answers (as in the
    grid) recorded with no calendar for exits, or null.
    """
    from flinttrade_engine.safety import is_market_open

    rows = []
    exchanges = ["NFO", "BFO"]
    for d, day in enumerate(CONTRACT_DATES):
        for symbol in _symbols(day):
            for with_calendar in (0, 1):
                raw_calendar = [day.isoformat()] if with_calendar else None
                for risk in (True, False):
                    for e, exchange in enumerate(exchanges):
                        for t, clock in enumerate(CONTRACT_TIMES):
                            at = datetime.combine(day, clock, tzinfo=IST)
                            options = {"symbol": symbol, "expiry_calendar": raw_calendar, "risk_increasing": risk}
                            runner = (
                                _runner(scheduler, exchange, at, symbol)
                                if raw_calendar is None and risk is False
                                else None
                            )
                            rows.append(
                                [
                                    d,
                                    t,
                                    e,
                                    _sym(symbol),
                                    with_calendar,
                                    int(risk),
                                    _decision(mh.session_decision(exchange, at, **options), day),
                                    _decision(
                                        mh.admit_session(exchange, at, market_calendar=scheduler, **options), day
                                    ),
                                    int(is_market_open(exchange, at, market_calendar=scheduler, **options)),
                                    runner,
                                ]
                            )
    return {
        "dates": [d.isoformat() for d in CONTRACT_DATES],
        "times": [t.isoformat() for t in CONTRACT_TIMES],
        "exchanges": exchanges,
        "rows": rows,
    }


def record_contract_close() -> dict[str, Any]:
    """derivative_contract_close and authoritative_expiry.

    Row: [exchange, date, symbol, calendar, risk_increasing, apply_special,
    close, authoritative_expiry], where calendar indexes ``calendars`` (the
    parsed dates; null means none was supplied).
    """
    rows = []
    calendars: list[list[str] | None] = []
    for day in CONTRACT_DATES + [date(2026, 12, 8), date(2027, 1, 1)]:
        for exchange in ("NFO", "BFO", "nfo ", "NSE", "MCX", "XYZ"):
            for symbol in _symbols(day):
                for raw_calendar in _calendars(day):
                    parsed = _parsed_calendar(raw_calendar)
                    if parsed not in calendars:
                        calendars.append(parsed)
                    for risk in (True, False):
                        for apply_special in (True, False):
                            close = mh.derivative_contract_close(
                                exchange,
                                day,
                                symbol=symbol,
                                expiry_calendar=raw_calendar,
                                risk_increasing=risk,
                                apply_special=apply_special,
                            )
                            expiry = mh.authoritative_expiry(symbol, raw_calendar, risk_increasing=risk)
                            rows.append(
                                [
                                    exchange,
                                    day.isoformat(),
                                    _sym(symbol),
                                    calendars.index(parsed),
                                    int(risk),
                                    int(apply_special),
                                    _iso(close),
                                    _iso(expiry),
                                ]
                            )
    return {"calendars": calendars, "rows": rows}


def _special(session: mh.SpecialTradingSession) -> dict[str, Any]:
    return {
        "date": session.session_date.isoformat(),
        "name": session.name,
        "open": _iso(session.open_time),
        "close": _iso(session.close_time),
        "exchanges": list(session.exchanges),
        "pre_open": _iso(session.pre_open_time),
    }


def record_hours(scheduler: TimeScheduler) -> dict[str, Any]:
    standard, market, sessions, upcoming, market_session = [], [], [], [], []
    days = DATES + [date(2026, 8, 2), date(2026, 12, 6), date(2026, 10, 2), date(2027, 10, 29)]
    for day in days:
        for exchange in EXCHANGES + ["nse", "XYZ"]:
            for fn, out in ((mh.get_standard_hours, standard), (mh.get_market_hours, market)):
                try:
                    hours = [_iso(h) for h in fn(exchange, day)]
                except ValueError:
                    hours = None
                out.append([exchange, day.isoformat(), hours])
            for symbol in (
                None,
                "USDINR29DEC26FUT",
                "EURUSD29DEC26FUT",
                f"NIFTY{day.strftime('%d%b%y').upper()}24000CE",
            ):
                for risk in (True, False):
                    found = scheduler.get_market_session(exchange, on=day, symbol=symbol, risk_increasing=risk)
                    market_session.append(
                        {
                            "exchange": exchange,
                            "date": day.isoformat(),
                            "symbol": symbol,
                            "contract": contract_of(symbol),
                            "risk_increasing": risk,
                            "session": None if found is None else [_iso(found[0]), _iso(found[1])],
                            "trading_day": scheduler.is_trading_day(exchange, on=day, symbol=symbol),
                        }
                    )
        for exchange in [None, *EXCHANGES, "nse"]:
            found = mh.is_special_session(day, exchange)
            sessions.append([day.isoformat(), exchange, None if found is None else _special(found)])
    for start in (date(2025, 1, 1), date(2025, 10, 21), date(2026, 11, 8), date(2026, 11, 9), date(2028, 1, 1)):
        for limit in (0, 1, 3, 10):
            upcoming.append(
                {
                    "from": start.isoformat(),
                    "limit": limit,
                    "sessions": [_special(s) for s in mh.list_upcoming_sessions(start, limit)],
                }
            )
    return {
        "builtin": [_special(s) for s in mh.SPECIAL_SESSIONS],
        "standard_hours": standard,
        "market_hours": market,
        "special_session": sessions,
        "upcoming": upcoming,
        "market_session": market_session,
    }


def record_phases() -> dict[str, Any]:
    """Phases per minute from midnight, and auction entry at grid instants."""
    cash = {}
    for day in (date(2026, 8, 3), date(2026, 12, 6), date(2026, 12, 7), date(2027, 3, 1)):
        cash[day.isoformat()] = [mh.nse_cash_phase(minute, day) for minute in range(24 * 60)]
    muhurat = [mh.muhurat_equity_phase(minute) for minute in range(24 * 60)]
    auction = []
    for day in (date(2026, 12, 6), date(2026, 12, 7)):
        for clock in _times():
            at = datetime.combine(day, clock, tzinfo=IST)
            auction.append([_iso(at), mh.cash_auction_order_entry(at)])
    return {"cash": cash, "muhurat": muhurat, "auction": auction}


def record_muhurat() -> dict[str, Any]:
    """Muhurat order notes for supplied sessions.

    Row: [sessions, exchange, at, state, note, funds_note], where note
    indexes ``notes`` (null for none).
    """
    supplied = [s for s in mh.SPECIAL_SESSIONS if s.session_date == date(2026, 11, 8)]
    no_pre_open = [mh.SpecialTradingSession(date(2026, 11, 8), "Muhurat Trading 2026", time(18, 15), time(19, 15))]
    session_sets = {"builtin": supplied, "no_pre_open": no_pre_open, "empty": [], "none": None}
    minutes = sorted(
        set(range(12 * 60, 20 * 60 + 1, 15))
        | set(range(13 * 60 + 55, 14 * 60 + 25))
        | set(range(17 * 60 + 50, 18 * 60 + 20))
        | {15 * 60 + m for m in (29, 30, 31, 39, 40, 41)}
        | {19 * 60 + m for m in (14, 15, 16)}
    )
    notes: list[str] = []
    rows = []
    for label, sessions in session_sets.items():
        for exchange in ("NFO", "NSE", "MCX", "NCDEX", "nfo"):
            for day in (date(2026, 11, 8), date(2026, 11, 9)):
                for minute in minutes:
                    at = datetime.combine(day, time(minute // 60, minute % 60), tzinfo=IST)
                    note = mh.muhurat_amo_note(at, sessions, exchange)
                    if note is not None and note not in notes:
                        notes.append(note)
                    rows.append(
                        [
                            label,
                            exchange,
                            _iso(at),
                            mh.fo_session_state(at, sessions, exchange),
                            None if note is None else notes.index(note),
                            int(mh.muhurat_funds_note(at, sessions, exchange) is not None),
                        ]
                    )
    return {
        "sessions": {label: [_special(s) for s in (value or [])] for label, value in session_sets.items()},
        "notes": notes,
        "rows": rows,
    }


def record_deploy(scheduler: TimeScheduler) -> list[list[Any]]:
    """Row: [exchanges, at, frozen]; null exchanges means the default."""
    rows = []
    groups = [None, ["NSE"], ["NFO", "MCX"], ["CDS"], ["MCX"], ["mcx"], ["DELTA"], ["XYZ"], ["NCDEX", "NCO"], []]
    for clock in _times():
        at = datetime.combine(date(2026, 12, 7), clock, tzinfo=IST)
        for group in groups:
            rows.append([group, _iso(at), int(scheduler.is_deploy_frozen(group, at=at))])
    return rows


def _write(name: str, payload: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / f"{name}.json"
    text = json.dumps(payload, separators=(",", ":"))
    path.write_text(text + "\n", encoding="utf-8")
    print(f"{path.relative_to(ROOT)}: {len(text) // 1024} KiB", file=sys.stderr)


def _signed_scheduler() -> SignedOffScheduler:
    scheduler = SignedOffScheduler()
    scheduler.set_holidays(CALENDAR_PAYLOAD, year="2026")
    return scheduler


def main() -> None:
    scheduler = _scheduler()
    signed = _signed_scheduler()
    calendar = calendar_record(scheduler)
    _write("calendar", {"payload": CALENDAR_PAYLOAD, "calendar": calendar, **SYMBOLS})
    hours = record_hours(scheduler)
    phases = record_phases()
    grid = record_grid(scheduler)
    contracts = record_contracts(scheduler)
    with signed_off():
        signed_hours = record_hours(signed)
        signed_phases = record_phases()
        signed_grid = record_grid(signed, signed_market_open)
        signed_contracts = record_contracts(signed)
    _write("hours", with_rust(hours, signed_hours, lambda _pointer: WEEKDAY_SPECIAL))
    _write("phases", with_rust(phases, signed_phases, _phase_register))
    _write("contract_close", record_contract_close())
    _write("grid", with_rust(grid, signed_grid, _grid_register(grid)))
    assert signed_contracts == contracts, "no signed-off change reaches the contract grid"
    _write("contracts", contracts)
    _write("muhurat", record_muhurat())
    _write("deploy", record_deploy(scheduler))


if __name__ == "__main__":
    main()
