"""The Practice intraday square-off check that the cron manager runs.

A broker closes open intraday (MIS) positions at its square-off time. Practice
does the same: once a minute the cron manager runs this check, and the
Practice book closes every open MIS position at its live price once the IST
clock reaches the configured square-off time on a trading day
(:meth:`SandboxEngine.square_off_intraday`).

The check only ever acts on the Practice book, the paper ledger in its own
SQLite file. It holds no broker client and calls no order route, so it can
never place a Live order or touch a real broker. Anything else handed to it
as the book is refused.
"""

from __future__ import annotations

import logging
from collections.abc import Callable
from datetime import date, datetime
from typing import Any

from .sandbox_engine import SandboxEngine
from .state_store import IST

logger = logging.getLogger("flinttrade.data.practice_square_off")

TradingDay = Callable[[str, date], bool]


def make_practice_square_off_check(
    book: Callable[[], Any],
    trading_day: Callable[[], TradingDay | None],
    *,
    clock: Callable[[], datetime] | None = None,
) -> Callable[[], dict[str, list[Any]] | None]:
    """Create the zero-argument check the cron manager schedules.

    Args:
        book: Returns the Practice book (``SandboxEngine``), or ``None`` while
            it is unavailable. Read on every check, so a book wired later is
            picked up.
        trading_day: Returns the session calendar's ``(exchange, day) ->
            bool`` answer, or ``None`` while there is none. Without a calendar
            nothing is closed.
        clock: The current time; ``datetime.now(IST)`` by default.

    Returns:
        The check. It answers the book's square-off result, or ``None`` when
        it did nothing.
    """
    read_clock = clock or (lambda: datetime.now(IST))

    def practice_square_off_check() -> dict[str, list[Any]] | None:
        practice = book()
        if practice is None:
            return None
        if not isinstance(practice, SandboxEngine):
            # Only the Practice paper ledger is ever squared off here.
            logger.error("Practice square-off refused a book that is not the Practice ledger")
            return None
        calendar = trading_day()
        if calendar is None:
            logger.warning("Practice square-off skipped: no session calendar")
            return None
        return practice.square_off_intraday(trading_day=calendar, now=read_clock())

    return practice_square_off_check
