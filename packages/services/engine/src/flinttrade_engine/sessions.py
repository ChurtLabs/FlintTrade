"""Market sessions for the Python callers, answered by ``flinttrade_native``.

The rules (standard and special-session hours, the NSE cash phases, the
pre-open and closing auction, the dated F&O and NCO closes, order admission
and the strategy runner's window) live in ``flinttrade_core::session``. This
module only converts between Python dates, times and datetimes and the
bindings' ISO strings, and reads the holiday calendar the caller loaded.

Codes from Rust stay codes: an ``order_entry`` is ``open``, ``pre_open``,
``auction_entry``, ``limit_only`` or ``closed``; a ``reason`` and a ``phase``
are stable tokens. Callers word them.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
from datetime import date, datetime, time, timedelta, timezone
from typing import Any

import flinttrade_native

IST = timezone(timedelta(hours=5, minutes=30))

#: Order-entry codes under which a market order is not taken (limit orders only).
LIMIT_ONLY = "limit_only"

Contract = tuple[str, str | None]


@dataclass(frozen=True)
class SessionDecision:
    """The admission answer for one exchange at one instant.

    ``order_close`` is the first instant orders are no longer taken in the
    ordinary way; ``square_off`` is the runner's intraday square-off.
    """

    exchange: str
    phase: str | None
    order_entry: str
    order_close: datetime | None
    square_off: datetime | None
    reason: str


@dataclass(frozen=True)
class SpecialSession:
    """A built-in special session (Muhurat) for one or more exchanges."""

    session_date: date
    kind: str
    open_time: time
    close_time: time
    exchanges: tuple[str, ...]
    pre_open_time: time | None


def instant(at: datetime) -> str:
    """An instant as the bindings take it; a naive value is the IST wall clock."""
    if at.tzinfo is None or at.utcoffset() is None:
        at = at.replace(tzinfo=IST)
    return at.isoformat()


def _datetime(text: str | None) -> datetime | None:
    return None if text is None else datetime.fromisoformat(text)


def _time(text: str) -> time:
    return time.fromisoformat(text)


def _day(on: date) -> str:
    return (on.date() if isinstance(on, datetime) else on).isoformat()


def expiry_dates(expiry_calendar: Sequence[date | str] | None) -> list[str] | None:
    """An expiry calendar as ISO dates; entries that do not read as a date are left out."""
    if expiry_calendar is None:
        return None
    listed: list[str] = []
    for item in expiry_calendar:
        if isinstance(item, date):
            listed.append(_day(item))
            continue
        try:
            listed.append(flinttrade_native.parse_expiry(str(item)))
        except ValueError:
            continue
    return listed


def contract(symbol: str | None) -> Contract:
    """What a canonical symbol reads as for the session rules."""
    return flinttrade_native.session_contract(symbol)


def symbol_expiry_context(symbol: str | None) -> tuple[str, ...] | None:
    """The expiry written on a contract symbol, as a one-date calendar, or None."""
    expiry = contract(symbol)[1]
    return None if expiry is None else (expiry,)


def _decision(answer: tuple[Any, ...]) -> SessionDecision:
    exchange, phase, order_entry, order_close, square_off, reason = answer
    return SessionDecision(exchange, phase, order_entry, _datetime(order_close), _datetime(square_off), reason)


def session_calendar(market_calendar: Any = None) -> flinttrade_native.SessionCalendar:
    """The loaded holiday calendar: the given scheduler's, the app's, or an empty one."""
    if market_calendar is None:
        from flinttrade_engine.safety import _market_calendar  # noqa: PLC0415

        market_calendar = _market_calendar(None)
    if market_calendar is None:
        return flinttrade_native.SessionCalendar()
    return market_calendar.session_calendar()


def session_decision(
    exchange: str,
    at: datetime,
    symbol: str | None = None,
    expiry_calendar: Sequence[date | str] | None = None,
    risk_increasing: bool = True,
    *,
    apply_special: bool = True,
    pre_open: bool = False,
) -> SessionDecision:
    """The admission answer before weekends and holidays."""
    return _decision(
        flinttrade_native.session_decision(
            exchange,
            instant(at),
            symbol,
            contract(symbol),
            expiry_dates(expiry_calendar),
            risk_increasing,
            apply_special,
            pre_open,
        )
    )


def admit_session(
    exchange: str,
    at: datetime,
    symbol: str | None = None,
    expiry_calendar: Sequence[date | str] | None = None,
    risk_increasing: bool = True,
    *,
    market_calendar: Any = None,
    pre_open: bool = False,
) -> SessionDecision:
    """The admission answer with weekends and the loaded holiday calendar."""
    calendar = session_calendar(market_calendar)
    return _decision(
        calendar.admit(
            exchange,
            instant(at),
            symbol,
            contract(symbol),
            expiry_dates(expiry_calendar),
            risk_increasing,
            pre_open,
        )
    )


def accepts_order(
    exchange: str,
    at: datetime,
    symbol: str | None = None,
    expiry_calendar: Sequence[date | str] | None = None,
    risk_increasing: bool = True,
    *,
    market_calendar: Any = None,
    pre_open: bool = False,
) -> bool:
    """Whether the exchange (exact code) takes a new order at ``at``."""
    calendar = session_calendar(market_calendar)
    return calendar.is_market_open(
        exchange,
        instant(at),
        symbol,
        contract(symbol),
        expiry_dates(expiry_calendar),
        risk_increasing,
        pre_open,
    )


def contract_close(
    exchange: str,
    on: date,
    *,
    symbol: str | None = None,
    expiry_calendar: Sequence[date | str] | None = None,
    risk_increasing: bool = True,
    apply_special: bool = True,
) -> time | None:
    """The close for one contract on a date, or None when it stays shut."""
    close = flinttrade_native.session_contract_close(
        exchange,
        _day(on),
        contract(symbol),
        expiry_dates(expiry_calendar),
        risk_increasing,
        apply_special,
    )
    return None if close is None else _time(close)


def _special(row: tuple[Any, ...] | None) -> SpecialSession | None:
    if row is None:
        return None
    on, kind, open_t, close_t, exchanges, pre_open = row
    return SpecialSession(
        date.fromisoformat(on),
        kind,
        _time(open_t),
        _time(close_t),
        tuple(exchanges),
        None if pre_open is None else _time(pre_open),
    )


def special_session(on: date, exchange: str | None = None) -> SpecialSession | None:
    """The built-in special session on a date for an exchange, if any."""
    return _special(flinttrade_native.session_special(_day(on), exchange))


def upcoming_sessions(from_date: date, limit: int = 10) -> list[SpecialSession]:
    """Built-in special sessions on or after a date, by date."""
    return [s for s in map(_special, flinttrade_native.session_upcoming(_day(from_date), limit)) if s]


def standard_hours(exchange: str, on: date) -> tuple[time, time]:
    """(open, close) for an exchange code on a date. Raises ValueError for an unknown one."""
    open_t, close_t = flinttrade_native.session_standard_hours(exchange, _day(on))
    return _time(open_t), _time(close_t)


def market_hours(exchange: str, on: date) -> tuple[time, time]:
    """(open, close) with a built-in special session. Raises ValueError for an unknown exchange."""
    open_t, close_t = flinttrade_native.session_market_hours(exchange, _day(on))
    return _time(open_t), _time(close_t)


def session_exchanges() -> list[str]:
    """Exchange codes the session rules publish hours for, sorted."""
    codes = dict(flinttrade_native.codes())["exchange"]
    known = []
    for code in codes:
        try:
            flinttrade_native.session_standard_hours(code, "2026-01-01")
        except ValueError:
            continue
        known.append(code)
    return sorted(known)


__all__ = [
    "IST",
    "LIMIT_ONLY",
    "Contract",
    "SessionDecision",
    "SpecialSession",
    "accepts_order",
    "admit_session",
    "contract",
    "contract_close",
    "expiry_dates",
    "instant",
    "market_hours",
    "session_calendar",
    "session_decision",
    "session_exchanges",
    "special_session",
    "standard_hours",
    "symbol_expiry_context",
    "upcoming_sessions",
]
