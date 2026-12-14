"""The market-data filters as the Python callers use them.

The rules are flinttrade-core's (``flinttrade_native.data_*``): one bar
check, one staleness rule and one time convention. This module only converts
between Python values and the bindings' codes and epoch microseconds; it
holds no rule of its own. A check answers ``None`` when the data passes and
the rule's stable fault code otherwise. Display text stays with each caller.
"""

from __future__ import annotations

import math
from datetime import UTC, datetime
from decimal import Decimal
from typing import Any

import flinttrade_native

from flinttrade_core.market_timezone import IST

__all__ = [
    "IST",
    "LIVE_MAX_AGE_SECONDS",
    "MAX_CLOCK_SKEW_SECONDS",
    "TICK_MAX_AGE_SECONDS",
    "ascending_fault",
    "bar_end",
    "bar_fault",
    "bar_interval_seconds",
    "bar_open",
    "bar_ready_fault",
    "from_micros",
    "live_fault",
    "micros",
    "parse_instant",
    "price_instrument",
    "tick_fault",
]

_EPOCH = datetime(1970, 1, 1, tzinfo=UTC)

#: How far ahead of the reference an exchange time may be, in seconds.
MAX_CLOCK_SKEW_SECONDS = flinttrade_native.DATA_MAX_CLOCK_SKEW_US / 1_000_000
#: The oldest tick the recorder keeps, in seconds.
TICK_MAX_AGE_SECONDS = flinttrade_native.DATA_TICK_MAX_AGE_US / 1_000_000
#: The oldest data that still counts as live, in seconds.
LIVE_MAX_AGE_SECONDS = flinttrade_native.DATA_LIVE_MAX_AGE_US / 1_000_000


def _ok(code: str) -> str | None:
    return None if code == "ok" else code


def micros(moment: datetime) -> int:
    """Microseconds since the Unix epoch; a naive time is the IST wall clock."""
    aware = moment if moment.tzinfo is not None else moment.replace(tzinfo=IST)
    delta = aware.astimezone(UTC) - _EPOCH
    return (delta.days * 86_400 + delta.seconds) * 1_000_000 + delta.microseconds


def from_micros(value: int) -> datetime:
    """The IST instant for microseconds since the Unix epoch."""
    seconds, rest = divmod(value, 1_000_000)
    return datetime.fromtimestamp(seconds, tz=IST).replace(microsecond=rest)


def _number(value: Any) -> Any:  # noqa: ANN401
    """A price as the bindings take it: floats that are not finite as text."""
    if isinstance(value, float) and not math.isfinite(value):
        return str(value)
    return value


def price_instrument(exchange: str | None, symbol: str | None) -> tuple[str, str] | None:
    """The exchange and instrument kind codes the price-sign rule reads, if the symbol is a contract."""
    if not exchange or not symbol:
        return None
    try:
        kind = flinttrade_native.parse_symbol(exchange.strip().upper(), symbol.strip().upper(), "CANONICAL")[0]
    except ValueError:
        return None
    return exchange.strip().upper(), kind


def bar_fault(
    open_: Any,  # noqa: ANN401
    high: Any,  # noqa: ANN401
    low: Any,  # noqa: ANN401
    close: Any,  # noqa: ANN401
    volume: Any = None,  # noqa: ANN401
    oi: Any = None,  # noqa: ANN401
    *,
    exchange: str | None = None,
    symbol: str | None = None,
) -> str | None:
    """The bar check's fault code, or None for a sound bar.

    ``exchange`` and ``symbol`` name the instrument when they are known, so a
    commodity future may price at or below zero. A value that is not a number
    (a bool, or text that is not a decimal) raises ValueError.
    """
    instrument = price_instrument(exchange, symbol)
    options = {} if instrument is None else {"exchange": instrument[0], "kind": instrument[1]}
    values = [_number(v) for v in (open_, high, low, close, volume, oi)]
    return _ok(flinttrade_native.data_check_bar(*values, **options))


def ascending_fault(previous: datetime, current: datetime) -> str | None:
    """``not_ascending`` unless ``current`` opens strictly after ``previous``."""
    return _ok(flinttrade_native.data_check_ascending(micros(previous), micros(current)))


def parse_instant(value: Any) -> datetime | None:  # noqa: ANN401
    """The IST instant a broker or file value names, or None when it names none.

    Text without a zone is the IST wall clock; a number is an epoch read by
    its size; a naive ``datetime`` is the IST wall clock.
    """
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, datetime):
        return value.replace(tzinfo=IST) if value.tzinfo is None else value.astimezone(IST)
    if isinstance(value, (int, float, Decimal)):
        try:
            status, us = flinttrade_native.data_instant_from_epoch(value)
        except ValueError:  # a number the bindings cannot hold names no instant
            return None
    elif isinstance(value, str):
        status, us = flinttrade_native.data_parse_instant(value)
    else:
        isoformat = getattr(value, "isoformat", None)
        if isoformat is None:
            return None
        return parse_instant(isoformat())
    return None if status != "ok" or us is None else from_micros(us)


def tick_fault(exchange_time: datetime | None, received: datetime) -> str | None:
    """Whether a tick may be recorded: its exchange time against when it arrived."""
    exchange_us = None if exchange_time is None else micros(exchange_time)
    return _ok(flinttrade_native.data_check_tick(exchange_us, micros(received)))


def live_fault(newest: datetime | None, now: datetime) -> str | None:
    """Whether the newest observation still counts as live at ``now`` (by age alone)."""
    newest_us = None if newest is None else micros(newest)
    return _ok(flinttrade_native.data_check_live(newest_us, micros(now)))


def bar_interval_seconds(code: str) -> int:
    """Seconds in a bar interval code; ValueError for a code the rules do not know."""
    return flinttrade_native.data_bar_interval_seconds(code)


def bar_open(at: datetime, interval_seconds: int, session_open: str = "09:15") -> datetime:
    """The open of the bar ``at`` falls in, on the grid from the session open."""
    return from_micros(flinttrade_native.data_bar_open(micros(at), interval_seconds, session_open))


def bar_end(
    open_: datetime,
    interval_seconds: int,
    session_open: str = "09:15",
    session_close: datetime | None = None,
) -> datetime:
    """When a bar opened at ``open_`` ends, cut short by the session close."""
    close_us = None if session_close is None else micros(session_close)
    return from_micros(flinttrade_native.data_bar_end(micros(open_), interval_seconds, session_open, close_us))


def bar_ready_fault(open_: datetime, end: datetime, interval_seconds: int, now: datetime) -> str | None:
    """Whether a bar is complete and recent enough to act on at ``now``."""
    return _ok(flinttrade_native.data_check_bar_ready(micros(open_), micros(end), interval_seconds, micros(now)))
