"""Validate exchange closures and special sessions from calendar provider data.

The rules are ``flinttrade_core::session::payload`` in Rust. This module
hands a payload across as tagged JSON (``flinttrade_native.tagged``) after
``_plain`` has turned it into plain data, and keeps the import paths and
signatures callers use.
"""

from __future__ import annotations

from collections.abc import Mapping
from typing import Any

import flinttrade_native
from flinttrade_native import tagged

_SCALARS = (str, int, float, bool, type(None))
# Deeper than this, a container crosses as its ``str()``; Rust's JSON reader
# stops at 128 levels.
_MAX_PLAIN_DEPTH = 100


def _plain_key(key: Any) -> Any:
    if type(key) in _SCALARS:
        return key
    for kind in (bool, str, int, float):
        if isinstance(key, kind):
            return kind(key)
    return str(key)


def _plain(value: Any, depth: int = 0, active: frozenset[int] = frozenset()) -> Any:
    """The payload as plain data: the calendar reads only text, numbers and containers.

    A tuple or set becomes a list and a mapping a dict; a container that
    holds itself, or sits too deep, becomes its ``str()``, and so does any
    other object. Keys that are not plain values become their ``str()``.
    """
    if type(value) in _SCALARS:
        return value
    for kind in (bool, str, int, float):
        if isinstance(value, kind):
            return kind(value)
    if id(value) in active or depth > _MAX_PLAIN_DEPTH or not isinstance(value, (Mapping, list, tuple, set)):
        try:
            return str(value)
        except Exception:  # noqa: BLE001 - an object whose str() raises reads as no text
            return ""
    inner = active | {id(value)}
    if isinstance(value, Mapping):
        return {_plain_key(key): _plain(item, depth + 1, inner) for key, item in value.items()}
    return [_plain(item, depth + 1, inner) for item in value]


def _encode(payload: Any) -> tuple[str, list[Any]]:
    return tagged.encode(_plain(payload))


def is_authoritative_market_calendar(payload: Any, *, expected_year: int | None = None) -> bool:
    """Require nonempty, wholly valid calendar evidence before replacing live state."""
    text, _ = _encode(payload)
    return flinttrade_native.market_calendar_authoritative(text, expected_year)


def normalise_market_calendar(payload: Any) -> list[dict[str, Any]]:
    """Merge closures by date; malformed declared openings remain closed."""
    text, objects = _encode(payload)
    return tagged.decode(flinttrade_native.market_calendar_rows(text), objects)


def normalise_holiday_dates(payload: Any, exchange: str = "NSE") -> list[str]:
    """List full trading closures for the chosen exchange, respecting special sessions."""
    text, _ = _encode(payload)
    return flinttrade_native.market_calendar_holidays(text, str(exchange or "NSE"))


def market_calendar_days(payload: Any) -> list[tuple[str, list[str], list[tuple[str, str, str, list[str]]]]]:
    """Each calendar date as the strategy scheduler keeps it.

    ``(date, closed exchanges, sessions)``, a session being ``(exchange,
    start, end, symbols)`` with ISO clock times. A declared opening that
    cannot run (no readable times, equal times, or overnight for more than
    twelve hours) closes its exchange instead.
    """
    text, _ = _encode(payload)
    return flinttrade_native.market_calendar_days(text)
