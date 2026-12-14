"""Weekly and monthly expiry days for Nifty and Sensex.

Nifty weeklies fall on Tuesday and Sensex weeklies on Thursday. The monthly
contract is the last of that same weekday. A holiday moves the expiry to the
previous trading day. The table and the date maths are in the Rust core
(``flinttrade_core::orders::expiry``); this module converts its ISO dates.
"""

from __future__ import annotations

from calendar import day_name
from collections.abc import Collection
from datetime import date

import flinttrade_native._native as native

# NSE derivatives expire on Tuesday and BSE derivatives on Thursday. Monday
# is 0, matching datetime.date.weekday.
EXPIRY_WEEKDAY_BY_EXCHANGE: dict[str, int] = dict(native.expiry_weekdays())
NIFTY_WEEKLY_WEEKDAY = EXPIRY_WEEKDAY_BY_EXCHANGE["NFO"]
SENSEX_WEEKLY_WEEKDAY = EXPIRY_WEEKDAY_BY_EXCHANGE["BFO"]

HOLIDAY_EXPIRY_NOTE = (
    "If the expiry day is a trading holiday, expiry moves to the previous trading day"
)


def weekday_name(weekday: int) -> str:
    """English name of a weekday, Monday through Sunday."""
    if weekday not in range(7):
        raise ValueError(f"weekday must be 0..6, got {weekday}")
    return day_name[weekday]


def previous_trading_day(day: date, holidays: Collection[date] = ()) -> date:
    """Return day, or the previous weekday that is not a holiday."""
    found = native.expiry_previous_trading_day(day.isoformat(), [closed.isoformat() for closed in holidays])
    return date.fromisoformat(found)


def last_weekday_of_month(year: int, month: int, weekday: int) -> date:
    """Return the last given weekday (Monday is 0) of a calendar month."""
    if weekday not in range(7):
        raise ValueError(f"weekday must be 0..6, got {weekday}")
    return date.fromisoformat(native.expiry_last_weekday(year, month, weekday))


def contract_expiry_date(expiry: str, exchange: str) -> date | None:
    """Return the expiry date of an option or future contract code.

    ``expiry`` is ``DDMMMYY`` (a dated weekly or monthly contract) or
    ``MMMYY`` (a monthly contract). A monthly code is the last expiry weekday
    of that month on its exchange, before any holiday move: a holiday only
    moves expiry earlier, so the date returned is never before the real one.
    ``None`` when the code or the exchange is not one of these.
    """
    found = native.contract_expiry_date(str(expiry or ""), str(exchange or "").strip().upper())
    return None if found is None else date.fromisoformat(found)
