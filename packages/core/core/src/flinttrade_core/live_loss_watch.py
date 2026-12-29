"""The daily-loss exit's watch over Live accounts.

The MTM circuit breaker closes an account when the day's loss reaches the
limit, but it only acts on the numbers it is given. This owner gives it them.
While a market is open, a worker measures the day of every account FlintTrade
has sent a Live order to, the same way L4 does, and hands a breach to
:meth:`SafetySystem.submit_daily_mtm`. The breaker then latches the account,
cancels its resting orders and closes its positions through the gated
emergency path.

* An account FlintTrade never sent a Live order to is not read or closed, so
  someone who only practises keeps what they hold at their broker.
* The limit is the one the user saved in ``order_limits.sqlite``: the lower of
  a share of the day's opening money and an amount in rupees. A limit of zero
  is off. While that file cannot be read, the last limit read still holds, and
  with none a losing day closes nothing.
* A day that cannot be measured closes nothing and is logged; it is measured
  again on the next round.
"""

from __future__ import annotations

import logging
import math
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from flask import Flask

from .l2_state import DailyLossState, gather_daily_loss_state, managed_safety_reads

logger = logging.getLogger("flinttrade.core.live_loss_watch")

CONFIG_KEY = "LIVE_LOSS_WATCH"
INTERVAL_SECONDS = 30.0
_READ_TIMEOUT_SECONDS = 60.0
#: The longest wait before an unfinished close is asked for again.
_MAX_RETRY_SECONDS = 600.0
#: One exchange for each session an Indian account can trade in.
_SESSIONS = ("NSE", "BSE", "NFO", "BFO", "CDS", "BCD", "MCX", "NCDEX", "NCO")


class LiveLossWatchError(Exception):
    """A round that could not measure an account, with a stable code."""


@dataclass(frozen=True)
class LossClose:
    """The loss that closes everything: a share of the day's money and rupees."""

    pct: float = 5.0
    rupees: float = 50_000.0

    def limit(self, opening_capital: float | None) -> float | None:
        """Return the day's limit as negative rupees, or ``None`` when it is off."""
        losses = [self.rupees] if self.rupees > 0 else []
        if self.pct > 0 and opening_capital:
            losses.append(opening_capital * self.pct / 100)
        return -min(losses) if losses else None


def read_loss_close(path: Path) -> LossClose:
    """Read the saved limit; the starting one when no limit was ever changed."""
    if not path.exists():
        return LossClose()
    from flinttrade_native import safety_order_limits

    limits = safety_order_limits(path)
    values = [float(limits.get(name) or 0) for name in ("loss_close_pct", "loss_close_rupees")]
    if not all(math.isfinite(value) and value >= 0 for value in values):
        raise ValueError("saved loss limit does not read")
    return LossClose(*values)


class LiveLossWatch:
    """The worker that measures each Live account's day."""

    def __init__(self, app: Flask, workspace: Path) -> None:
        self.app = app
        self.limits_path = Path(workspace) / "order_limits.sqlite"
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._loss_close: LossClose | None = None
        self._problems: dict[str, str] = {}
        # selector -> (closes asked for since the last calm round, when to ask again)
        self._asked: dict[str, tuple[int, float]] = {}

    # -- what one round needs ----------------------------------------------

    def _note(self, selector: str, problem: str) -> None:
        """Log a problem once, when it appears or changes."""
        if self._problems.get(selector) != problem:
            self._problems[selector] = problem
            logger.error("The daily-loss exit is not watching %s: %s", selector, problem)

    def _clear(self, selector: str) -> None:
        if self._problems.pop(selector, None) is not None:
            logger.info("The daily-loss exit is watching %s again", selector)

    def _saved_limit(self) -> LossClose | None:
        try:
            self._loss_close = read_loss_close(self.limits_path)
            self._clear("the saved limit")
        except Exception as exc:  # noqa: BLE001 - the last limit read still holds
            self._note("the saved limit", type(exc).__name__)
        return self._loss_close

    def _session_open(self, exchange: str, symbol: str | None = None) -> bool:
        """Whether a close could go through now. An unknown session counts as open.

        When no holiday calendar could be read, the usual weekday hours decide.
        """
        from flinttrade_engine.scheduler import TimeScheduler

        scheduler = self.app.config.get("TIME_SCHEDULER")
        if not callable(getattr(scheduler, "session_active", None)):
            return True
        try:
            if isinstance(scheduler, TimeScheduler) and scheduler.calendar_blocked():
                scheduler = TimeScheduler()
            return bool(scheduler.session_active(exchange, symbol=symbol, risk_increasing=False))
        except Exception:  # noqa: BLE001 - a missing calendar must not disarm the exit
            return True

    def _measure(self, adapter_id: str, account_id: str) -> DailyLossState:
        """Read one account's day through the managed read owner."""
        from flinttrade_engine.request_context import RequestContext

        app = self.app
        selector = f"{adapter_id}:{account_id}"

        def authority() -> RequestContext:
            if self._stop.is_set() or app.config.get("RUNTIME_ACCEPTING_REQUESTS") is not True:
                raise LiveLossWatchError("the engine is stopping")
            auth = app.config.get("AUTH_SERVICE")
            operator = str((auth.get_profile() if auth is not None else {}).get("username") or "").strip()
            if not operator:
                raise LiveLossWatchError("there is no operator profile")
            return RequestContext("live-loss-watch", "human", operator, "live", selector=selector)

        client = app.config.get("CLIENT")
        if client is None:
            raise LiveLossWatchError("the broker client is unavailable")
        with managed_safety_reads(app, adapter_id, account_id, authority):
            return client.run_sync(
                gather_daily_loss_state(app.config, adapter_id, account_id=account_id),
                timeout=_READ_TIMEOUT_SECONDS,
            )

    # -- one round ---------------------------------------------------------

    def run_once(self) -> list[str]:
        """Measure every Live account once; return the accounts a close was asked for."""
        app = self.app
        ledger = app.config.get("ORDER_LIFECYCLE_LEDGER")
        safety = app.config.get("SAFETY")
        if ledger is None or safety is None or app.config.get("RUNTIME_ACCEPTING_REQUESTS") is not True:
            return []
        accounts = ledger.live_selectors()
        if not accounts or not any(self._session_open(exchange) for exchange in _SESSIONS):
            return []
        saved = self._saved_limit()
        if saved is None:
            return []
        asked = []
        for adapter_id, account_id in accounts:
            if self._stop.is_set():
                break
            selector = f"{adapter_id}:{account_id}"
            try:
                state = self._measure(adapter_id, account_id)
            except Exception as exc:  # noqa: BLE001 - one account must not stop the others
                self._note(selector, f"{type(exc).__name__}: {exc}")
                continue
            self._clear(selector)
            if self._check(safety, saved, selector, state):
                asked.append(selector)
        return asked

    def _check(self, safety: Any, saved: LossClose, selector: str, state: DailyLossState) -> bool:
        limit = saved.limit(state.opening_capital)
        if limit is None or state.daily_pnl > limit:
            self._asked.pop(selector, None)
            return False
        latched = safety.mtm_circuit_breaker.is_triggered_for(selector)
        if latched and not state.open_positions and not state.resting_orders:
            self._asked.pop(selector, None)
            return False
        if state.open_positions and not any(self._session_open(*held) for held in state.open_positions):
            # The exchange would refuse every close; the next session's day starts fresh.
            return False
        times, not_before = self._asked.get(selector, (0, 0.0))
        if time.monotonic() < not_before:
            return False
        self._asked[selector] = (times + 1, time.monotonic() + min(INTERVAL_SECONDS * 2**times, _MAX_RETRY_SECONDS))
        adapter_id, account_id = selector.split(":", 1)
        return bool(
            safety.submit_daily_mtm(
                state.daily_pnl,
                adapter_id=adapter_id,
                account_id=account_id,
                daily_loss_limit=limit,
            )
        )

    # -- worker ------------------------------------------------------------

    def _loop(self) -> None:
        while not self._stop.wait(INTERVAL_SECONDS):
            try:
                self.run_once()
            except Exception:
                logger.exception("Daily-loss exit round failed")

    def start(self) -> None:
        """Start the worker once; a closed watch stays closed."""
        with self._lock:
            if self._stop.is_set() or self._thread is not None:
                return
            self._thread = threading.Thread(target=self._loop, name="live-loss-watch", daemon=True)
            self._thread.start()

    def close(self, timeout: float = 15.0) -> bool:
        """Stop the worker; ``False`` while a round is still running."""
        self._stop.set()
        thread = self._thread
        if thread is None:
            return True
        thread.join(timeout)
        return not thread.is_alive()


def install_live_loss_watch(app: Flask, workspace: Path) -> LiveLossWatch:
    """Install the owner. The entry point starts it once the breaker can act."""
    watch = LiveLossWatch(app, workspace)
    app.config[CONFIG_KEY] = watch
    return watch


def start_live_loss_watch(app: Flask) -> None:
    """Start the installed watch, after the emergency dispatcher is bound."""
    watch = app.config.get(CONFIG_KEY)
    if type(watch) is LiveLossWatch:
        watch.start()
