"""The overtrading guard for Practice: one guard per Practice book.

Live runs the guard inside ``SafetySystem.check_order``, one guard per
account selector. Practice never enters SafetySystem, so the Practice place
route runs the same guard here, after the decision model and before the
sandbox, with one guard per ``SandboxEngine`` (one Practice account).

The guard is fed every closing fill of its book through
``SandboxEngine.add_trade_result_listener``, so the loss streak counts
Practice trades from every source (orders, resting fills, exits, the MIS
square-off and expiry settlement).

Guard state is kept in memory. A restart starts every cooldown, count and
pause afresh.
"""

from __future__ import annotations

import logging
import threading
import weakref
from typing import Any

from flinttrade_engine.safety import OvertradingGuard

logger = logging.getLogger("flinttrade.core.practice_overtrading")

OVERTRADE_LAYER = "OVERTRADE"
UNAVAILABLE_CODE = "overtrading_unavailable"
UNAVAILABLE_REASON = "Overtrading guard unavailable; no order was sent"

_guards: weakref.WeakKeyDictionary[Any, OvertradingGuard] = weakref.WeakKeyDictionary()
_guards_lock = threading.Lock()


def practice_overtrading_guard(sandbox: Any) -> OvertradingGuard:
    """Return the one guard for this Practice book, wiring its fill feed once."""
    with _guards_lock:
        guard = _guards.get(sandbox)
        if guard is None:
            guard = OvertradingGuard()
            add_listener = getattr(sandbox, "add_trade_result_listener", None)
            if callable(add_listener):
                add_listener(guard.record_trade_result)
            _guards[sandbox] = guard
        return guard


def refusal_message(reason: str) -> str:
    """The same sentence a Live overtrading refusal carries."""
    return f"Order blocked by safety system [{OVERTRADE_LAYER}]: {reason}"


def admit_practice_entry(sandbox: Any, symbol: str) -> tuple[bool, str, str]:
    """Check and record one Practice entry. Never raises.

    Returns ``(allowed, code, message)``. A guard fault refuses the entry
    with ``overtrading_unavailable``.
    """
    try:
        allowed, code, reason = practice_overtrading_guard(sandbox).admit(symbol)
    except Exception:  # noqa: BLE001 - the guard never raises into the order path
        logger.exception("Practice overtrading guard failed; the entry is refused")
        return False, UNAVAILABLE_CODE, refusal_message(UNAVAILABLE_REASON)
    if allowed:
        return True, "", ""
    return False, code, refusal_message(reason)


def release_practice_entry(sandbox: Any, symbol: str) -> None:
    """Give back an admitted entry the sandbox did not place. Never raises."""
    try:
        practice_overtrading_guard(sandbox).release(symbol)
    except Exception:  # noqa: BLE001 - must never break the order path
        logger.exception("Practice overtrading release failed")


def _reset_for_tests() -> None:
    with _guards_lock:
        _guards.clear()
