"""Observe-only Rust shadow of the order safety check.

Live trading moves to the Rust safety rules only after the Rust check has
run beside the Python one on every order for a full expiry week with no
unexplained disagreement. This module is that shadow.

* **Live** (every ``SafetySystem.check_order`` call): just before the Python
  check runs, :meth:`SafetyShadow.before` takes what the check will read that
  lives inside the ``SafetySystem`` (the stored configuration, the kill
  switch, the selector's Layer 4 state, the clock and the holiday calendar).
  Just after, :meth:`SafetyShadow.after` hands the same order and portfolio
  numbers to ``flinttrade_native.safety_check_order`` and compares the two
  decisions.
* **Practice** runs no ``SafetySystem`` check: an order goes through Laya and
  the sandbox. :meth:`SafetyShadow.observe_practice` builds the inputs the
  Live check would read from the Practice book (positions, funds, P&L) and
  runs both the Python layers, on scratch copies with no durable state, and
  the Rust check. Neither answer is used.

The shadow never changes a decision. It never raises into the order path:
every step catches everything. The order thread only copies plain values
and puts one item on a bounded queue; the native call, the comparison and
the SQLite write run on one background thread. A full queue drops the item
and counts it as errored, so a gap in coverage is visible.

Each day keeps four counters per mode (checked, agreed, mismatched,
errored) so "a clean week" can be shown, and each disagreement or error is
kept as a record: the time in IST, the mode, a fingerprint of the order
(contract, side, quantity, price; the account selector only as a short
hash), both decisions, the inputs the Rust check read, and the error.
Records hold no tokens, keys or account numbers.
"""

from __future__ import annotations

import contextlib
import hashlib
import json
import logging
import math
import queue
import re
import sqlite3
import threading
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass, field
from datetime import date, datetime, timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from typing import Any

logger = logging.getLogger("flinttrade.engine.safety_shadow")

IST = timezone(timedelta(hours=5, minutes=30))
SHADOW_THREAD_NAME = "flinttrade-safety-shadow"
MODE_LIVE = "live"
MODE_PRACTICE = "practice"
_QUEUE_SIZE = 256
_KEEP_RECORDS = 2000
_TEXT_LIMIT = 200

# The Python layers word their refusals; the Rust layers give codes. These
# are the Python sentences' shapes, checked in order, with the code the Rust
# gives for each. A sentence not listed reads as ``unrecognised`` and so
# shows up as a disagreement until it is added here.
_PYTHON_CODES: tuple[tuple[str, re.Pattern[str], str], ...] = tuple(
    (layer, re.compile(pattern), code)
    for layer, pattern, code in (
        ("L5_KILL", r"^Kill switch active:", "kill_switch_active"),
        ("L4_PNL", r"^Current daily P&L is unavailable$", "daily_pnl_unavailable"),
        ("L4_PNL", r"^Durable daily-loss latch is unavailable", "daily_loss_latch_unavailable"),
        (
            "L4_PNL",
            r"^Opening risk capital or durable daily-loss state is unavailable$",
            "daily_loss_state_unavailable",
        ),
        ("L4_PNL", r"^Daily-loss hard stop active", "daily_loss_hard_stop_active"),
        ("L4_PNL", r"^Trading paused due to daily P&L limit", "daily_loss_pause_active"),
        ("L4_PNL", r"^Hard stop triggered:", "daily_loss_hard_stop"),
        ("L4_PNL", r"^Pause triggered:", "daily_loss_pause"),
        ("L1_ORDER", r"^Exchange .* is not tradeable$", "exchange_not_tradeable"),
        ("L1_ORDER", r"takes only limit orders now\.", "limit_orders_only"),
        ("L1_ORDER", r"Market closed\.$", "market_closed"),
        ("L1_ORDER", r"^Symbol is empty$", "symbol_empty"),
        ("L1_ORDER", r"^Quantity must be positive", "quantity_not_positive"),
        ("L1_ORDER", r"^Quantity -?\d+ exceeds", "quantity_above_limit"),
        ("L1_ORDER", r"^Second-leg quantity must be an integer$", "second_leg_not_integer"),
        ("L1_ORDER", r"^Second-leg quantity must be positive", "second_leg_not_positive"),
        ("L1_ORDER", r"^Second-leg quantity -?\d+ exceeds", "second_leg_above_limit"),
        ("L1_ORDER", r"^Validity .* is not one of", "validity_unknown"),
        ("L1_ORDER", r"^Price inf deviates", "price_unbounded"),
        ("L1_ORDER", r"^Price .* deviates", "price_outside_band"),
        ("L2_POSITION", r"^Already at max positions", "positions_at_limit"),
        ("L2_POSITION", r"^Margin usage", "margin_at_limit"),
        ("L3_PORTFOLIO", r"^Net delta", "net_delta_above_limit"),
        ("L3_PORTFOLIO", r"^Net vega", "net_vega_above_limit"),
    )
)


def python_code(layer: str, reason: str) -> str:
    """The Rust refusal code a Python refusal sentence stands for."""
    for pattern_layer, pattern, code in _PYTHON_CODES:
        if pattern_layer == layer and pattern.search(reason or ""):
            return code
    return "unrecognised"


def _text(value: Any) -> str:
    raw = getattr(value, "value", value)
    return "" if raw is None else str(raw)


def _optional_text(value: Any) -> str | None:
    return None if value is None else _text(value)


def _finite(value: Any) -> float | None:
    """A float the money wire can carry, or None when it is not a finite number."""
    if isinstance(value, bool):
        return None
    try:
        number = float(value)
    except TypeError, ValueError, OverflowError:
        return None
    return number if math.isfinite(number) else None


def _selector_hash(selector: str) -> str:
    return hashlib.sha256(str(selector).encode("utf-8", "replace")).hexdigest()[:12]


def _now_ist() -> datetime:
    return datetime.now(IST)


def _ist(at: datetime) -> datetime:
    return (at if at.tzinfo is not None else at.replace(tzinfo=IST)).astimezone(IST)


def _order_fields(order: Any) -> dict[str, Any]:
    """The order's fields as the Rust check reads them (the Order model's text)."""
    return {
        "exchange": _text(getattr(order, "exchange", "")),
        "symbol": _text(getattr(order, "symbol", "")),
        "action": _text(getattr(order, "action", "")),
        "product": _text(getattr(order, "product", "")),
        "pricetype": _text(getattr(order, "pricetype", "")),
        "quantity": _text(getattr(order, "quantity", "")),
        "price": _text(getattr(order, "price", "")),
        "quantity1": _optional_text(getattr(order, "quantity1", None)),
        "validity": _optional_text(getattr(order, "validity", None)),
    }


def _position_fields(positions: Iterable[Any] | None) -> list[dict[str, str]]:
    rows: list[dict[str, str]] = []
    for position in positions or []:
        rows.append(
            {
                "symbol": _text(getattr(position, "symbol", "")),
                "exchange": _text(getattr(position, "exchange", "")),
                "product": _text(getattr(position, "product", "")),
                "quantity": _text(getattr(position, "quantity", "0")),
            }
        )
    return rows


def _expiry_dates(expiry_calendar: Iterable[date | str] | None) -> list[str] | None:
    if expiry_calendar is None:
        return None
    from flinttrade_engine import sessions  # noqa: PLC0415

    return sessions.expiry_dates(list(expiry_calendar))


# ---------------------------------------------------------------------------
# Decisions
# ---------------------------------------------------------------------------


def python_decision(results: list[Any] | None = None, raised: BaseException | None = None) -> dict[str, Any]:
    """The Python check's decision in the shape the comparison reads."""
    if raised is not None:
        from pydantic import ValidationError  # noqa: PLC0415

        input_error = isinstance(raised, (ValueError, ValidationError))
        return {
            "passed": False,
            "layers": [],
            "refusal": None,
            "input_error": input_error,
            "raised": type(raised).__name__,
        }
    layers = [_text(getattr(result, "layer", "")) for result in results or []]
    blocked = next((result for result in results or [] if not result.passed), None)
    refusal = None
    if blocked is not None:
        layer = _text(blocked.layer)
        reason = str(getattr(blocked, "reason", "") or "")
        refusal = {"layer": layer, "code": python_code(layer, reason), "reason": reason[:_TEXT_LIMIT]}
    return {"passed": blocked is None, "layers": layers, "refusal": refusal, "input_error": False}


def rust_decision(answer: Mapping[str, Any]) -> dict[str, Any]:
    """The native answer in the shape the comparison reads."""
    refusal = answer.get("refusal")
    return {
        "passed": bool(answer.get("passed")),
        "layers": [str(result.get("layer")) for result in answer.get("results") or []],
        "refusal": None if not refusal else {"layer": refusal.get("layer"), "code": refusal.get("code")},
        "input_error": answer.get("input_error"),
        "daily_effect": answer.get("daily_effect"),
    }


def decisions_agree(python: Mapping[str, Any], rust: Mapping[str, Any]) -> bool:
    """Whether the two checks decided the same: both could not read the
    order, or the same verdict, the same layers run and the same first
    refusal (layer and code)."""
    if python.get("input_error") or rust.get("input_error"):
        return bool(python.get("input_error")) and bool(rust.get("input_error"))
    if python.get("raised"):
        return False
    if bool(python.get("passed")) != bool(rust.get("passed")):
        return False
    if list(python.get("layers") or []) != list(rust.get("layers") or []):
        return False
    left = python.get("refusal") or {}
    right = rust.get("refusal") or {}
    return (left.get("layer"), left.get("code")) == (right.get("layer"), right.get("code"))


# ---------------------------------------------------------------------------
# Store
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class ShadowOutcome:
    """One shadowed order: ``agreed``, ``mismatched`` or ``errored``."""

    kind: str
    mode: str
    at: datetime
    order: Mapping[str, Any] = field(default_factory=dict)
    python: Mapping[str, Any] | None = None
    rust: Mapping[str, Any] | None = None
    inputs: Mapping[str, Any] | None = None
    error: str = ""


class ShadowStore:
    """Daily counters and the latest disagreements, in one SQLite file.

    The file is opened on the first write or read, so binding a store does
    no input or output.
    """

    def __init__(self, path: str | Path, *, keep_records: int = _KEEP_RECORDS) -> None:
        self._path = Path(path)
        self._keep = max(int(keep_records), 1)
        self._lock = threading.Lock()
        self._ready = False

    def _connect(self) -> sqlite3.Connection:
        conn = sqlite3.connect(str(self._path), timeout=5.0)
        conn.row_factory = sqlite3.Row
        if not self._ready:
            self._path.parent.mkdir(parents=True, exist_ok=True)
            conn.execute("PRAGMA journal_mode=WAL")
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS shadow_days (
                    day TEXT NOT NULL,
                    mode TEXT NOT NULL,
                    checked INTEGER NOT NULL DEFAULT 0,
                    agreed INTEGER NOT NULL DEFAULT 0,
                    mismatched INTEGER NOT NULL DEFAULT 0,
                    errored INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (day, mode)
                );
                CREATE TABLE IF NOT EXISTS shadow_records (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    at_ist TEXT NOT NULL,
                    day TEXT NOT NULL,
                    mode TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    order_json TEXT NOT NULL,
                    python_json TEXT,
                    rust_json TEXT,
                    inputs_json TEXT,
                    error TEXT NOT NULL DEFAULT ''
                );
                """
            )
            self._ready = True
        return conn

    def record(self, outcome: ShadowOutcome) -> None:
        """Count one outcome; keep a record of a disagreement or an error."""
        if outcome.kind not in {"agreed", "mismatched", "errored"}:
            raise ValueError("unknown shadow outcome")
        at = _ist(outcome.at)
        day = at.date().isoformat()
        with self._lock, contextlib.closing(self._connect()) as conn, conn:
            conn.execute(
                f"""
                INSERT INTO shadow_days (day, mode, checked, {outcome.kind}) VALUES (?, ?, 1, 1)
                ON CONFLICT (day, mode) DO UPDATE SET
                    checked = checked + 1, {outcome.kind} = {outcome.kind} + 1
                """,  # noqa: S608 - the column is one of three fixed names checked above
                (day, outcome.mode),
            )
            if outcome.kind == "agreed":
                return
            conn.execute(
                """
                INSERT INTO shadow_records
                    (at_ist, day, mode, kind, order_json, python_json, rust_json, inputs_json, error)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    at.isoformat(),
                    day,
                    outcome.mode,
                    outcome.kind,
                    json.dumps(dict(outcome.order), sort_keys=True, default=str),
                    None if outcome.python is None else json.dumps(outcome.python, sort_keys=True, default=str),
                    None if outcome.rust is None else json.dumps(outcome.rust, sort_keys=True, default=str),
                    None if outcome.inputs is None else json.dumps(outcome.inputs, sort_keys=True, default=str),
                    outcome.error[:_TEXT_LIMIT],
                ),
            )
            conn.execute(
                "DELETE FROM shadow_records WHERE id <= (SELECT MAX(id) FROM shadow_records) - ?",
                (self._keep,),
            )

    def summary(self, *, days: int = 14, latest: int = 20) -> dict[str, Any]:
        """Totals since the first shadowed order, the last ``days`` days and
        the latest ``latest`` disagreements and errors."""
        with self._lock, contextlib.closing(self._connect()) as conn:
            day_rows = conn.execute(
                "SELECT day, mode, checked, agreed, mismatched, errored FROM shadow_days ORDER BY day DESC, mode"
            ).fetchall()
            record_rows = conn.execute(
                """
                SELECT at_ist, mode, kind, order_json, python_json, rust_json, inputs_json, error
                FROM shadow_records ORDER BY id DESC LIMIT ?
                """,
                (max(int(latest), 0),),
            ).fetchall()

        def totals(rows: Iterable[sqlite3.Row]) -> dict[str, int]:
            out = {"checked": 0, "agreed": 0, "mismatched": 0, "errored": 0}
            for row in rows:
                for key in out:
                    out[key] += int(row[key])
            return out

        by_mode = {
            mode: {**totals(row for row in day_rows if row["mode"] == mode), "since": None}
            for mode in (MODE_LIVE, MODE_PRACTICE)
        }
        for mode, entry in by_mode.items():
            mode_days = [row["day"] for row in day_rows if row["mode"] == mode]
            entry["since"] = min(mode_days) if mode_days else None
        recent_days = sorted({row["day"] for row in day_rows}, reverse=True)[: max(int(days), 0)]
        return {
            "since": min((row["day"] for row in day_rows), default=None),
            "totals": totals(day_rows),
            "modes": by_mode,
            "days": [
                {
                    "day": day,
                    **{
                        mode: totals(row for row in day_rows if row["day"] == day and row["mode"] == mode)
                        for mode in (MODE_LIVE, MODE_PRACTICE)
                    },
                }
                for day in recent_days
            ],
            "latest": [
                {
                    "at": row["at_ist"],
                    "mode": row["mode"],
                    "kind": row["kind"],
                    "order": json.loads(row["order_json"]),
                    "python": None if row["python_json"] is None else json.loads(row["python_json"]),
                    "rust": None if row["rust_json"] is None else json.loads(row["rust_json"]),
                    "inputs": None if row["inputs_json"] is None else json.loads(row["inputs_json"]),
                    "error": row["error"],
                }
                for row in record_rows
            ],
        }


# ---------------------------------------------------------------------------
# The shadow
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class ShadowSnapshot:
    """What the Python check reads from inside the ``SafetySystem``, taken
    just before it runs."""

    at: datetime
    config: Mapping[str, Any]
    kill_active: bool
    kill_reason: str
    daily_state: Mapping[str, Any]
    daily_latch_faulted: bool
    calendar: Any


def _native_check() -> Callable[..., Any] | None:
    try:
        import flinttrade_native  # noqa: PLC0415
    except Exception:  # noqa: BLE001 - a missing module is recorded, never raised
        return None
    check = getattr(flinttrade_native, "safety_check_order", None)
    return check if callable(check) else None


class _QuietInShadowThread(logging.Filter):
    """Drops the safety layers' log lines from the scratch Practice check,
    which would otherwise read like a real pause or hard stop."""

    def filter(self, record: logging.LogRecord) -> bool:
        return record.threadName != SHADOW_THREAD_NAME


_QUIET = _QuietInShadowThread()


class _FrozenKill:
    """L5 for the scratch Practice check: the live switch's answer, read once."""

    def __init__(self, result: Any) -> None:
        self._result = result

    def validate(self) -> Any:
        return self._result


class SafetyShadow:
    """Runs the Rust check beside the Python one and records the comparison.

    ``inline=True`` runs each comparison on the caller's thread (for tests).
    """

    def __init__(
        self,
        store: ShadowStore,
        *,
        inline: bool = False,
        queue_size: int = _QUEUE_SIZE,
        native: Callable[[], Callable[..., Any] | None] = _native_check,
        clock: Callable[[], datetime] = _now_ist,
    ) -> None:
        self._store = store
        self._inline = inline
        self._native = native
        self._clock = clock
        self._queue: queue.Queue[Callable[[], None] | None] = queue.Queue(maxsize=max(int(queue_size), 1))
        self._thread: threading.Thread | None = None
        self._thread_lock = threading.Lock()
        self._dropped = 0
        self._dropped_lock = threading.Lock()

    @property
    def store(self) -> ShadowStore:
        return self._store

    # -- order thread ---------------------------------------------------

    def before(
        self,
        safety: Any,
        *,
        selector: str,
        at: datetime | None = None,
        market_calendar: Any = None,
    ) -> ShadowSnapshot | None:
        """Read what the Python check is about to read. Never raises."""
        try:
            from flinttrade_engine import sessions  # noqa: PLC0415

            moment = _ist(at) if at is not None else self._clock()
            l4 = safety.l4_pnl
            session_key = l4.session_key(moment)
            with l4._persistence_fault_lock:  # noqa: SLF001 - read-only look at the same flag the check reads
                faulted = (selector, session_key) in l4._persistence_faults  # noqa: SLF001
            try:
                state = l4.state(selector, at=moment)
            except Exception:  # noqa: BLE001 - the check would refuse the same way
                daily: dict[str, Any] = {"kind": "unavailable"}
            else:
                daily = (
                    {"kind": "missing"}
                    if state is None
                    else {
                        "kind": "present",
                        "opening_risk_capital": float(state.opening_risk_capital),
                        "paused": bool(state.paused),
                        "killed": bool(state.killed),
                    }
                )
            return ShadowSnapshot(
                at=moment,
                config=safety.snapshot_config().to_mapping(),
                kill_active=bool(safety.l5_kill.is_active),
                kill_reason=str(safety.l5_kill.reason or ""),
                daily_state=daily,
                daily_latch_faulted=faulted,
                calendar=sessions.session_calendar(market_calendar),
            )
        except Exception as exc:  # noqa: BLE001 - observe-only
            self._submit_error(MODE_LIVE, f"snapshot_failed:{type(exc).__name__}")
            return None

    def after(
        self,
        snapshot: ShadowSnapshot | None,
        order: Any,
        *,
        selector: str,
        ltp: Any = None,
        positions: Iterable[Any] | None = None,
        used_margin: Any = 0.0,
        total_balance: Any = 0.0,
        net_delta: Any = 0.0,
        net_vega: Any = 0.0,
        daily_pnl: Any = 0.0,
        starting_capital: Any = 0.0,
        expiry_calendar: Iterable[date | str] | None = None,
        results: list[Any] | None = None,
        raised: BaseException | None = None,
    ) -> None:
        """Queue the comparison of one Live check. Never raises."""
        if snapshot is None:
            return
        try:
            python = python_decision(results, raised)
            request = self._request(
                snapshot,
                order,
                selector=selector,
                ltp=ltp,
                positions=positions,
                used_margin=used_margin,
                total_balance=total_balance,
                net_delta=net_delta,
                net_vega=net_vega,
                daily_pnl=daily_pnl,
                starting_capital=starting_capital,
                expiry_calendar=expiry_calendar,
            )
            fingerprint = self._fingerprint(request)
            calendar = snapshot.calendar
            self._submit(lambda: self._compare(MODE_LIVE, snapshot.at, fingerprint, python, request, calendar))
        except Exception as exc:  # noqa: BLE001 - observe-only
            self._submit_error(MODE_LIVE, f"request_failed:{type(exc).__name__}")

    def observe_practice(
        self,
        *,
        order: Any,
        selector: str,
        positions: Any,
        funds: Any,
        pnl: Any,
        safety: Any = None,
        market_calendar: Any = None,
    ) -> None:
        """Queue what the Live check would decide for one Practice order,
        from the Practice book, by the Python layers and by the Rust check.
        Never raises."""
        try:
            from flinttrade_core.l2_state import normalise_l2_state  # noqa: PLC0415
            from flinttrade_engine import sessions  # noqa: PLC0415
            from flinttrade_engine.safety import KillSwitch, SafetyConfig  # noqa: PLC0415

            moment = self._clock()
            l2_positions, used_margin, total_balance = normalise_l2_state(positions, funds)
            if safety is not None:
                config = safety.snapshot_config()
                kill = safety.l5_kill
            else:
                config = SafetyConfig()
                kill = KillSwitch()
            kill_result = kill.validate()
            snapshot = ShadowSnapshot(
                at=moment,
                config=config.to_mapping(),
                kill_active=not kill_result.passed,
                kill_reason=str(kill.reason or ""),
                # Practice keeps no durable Layer 4 state: the day's capital
                # is frozen from the book on each check, on both sides.
                daily_state={"kind": "missing"},
                daily_latch_faulted=False,
                calendar=sessions.session_calendar(market_calendar),
            )
            pnl_map = pnl if isinstance(pnl, Mapping) else {}
            funds_map = funds if isinstance(funds, Mapping) else {}
            daily_pnl = pnl_map.get("total")
            starting_capital = funds_map.get("starting_capital")
            ltp = None
            from flinttrade_engine.sessions import symbol_expiry_context  # noqa: PLC0415

            expiry_calendar = symbol_expiry_context(getattr(order, "symbol", None))
            request = self._request(
                snapshot,
                order,
                selector=selector,
                ltp=ltp,
                positions=l2_positions,
                used_margin=used_margin,
                total_balance=total_balance,
                net_delta=0.0,
                net_vega=0.0,
                daily_pnl=daily_pnl,
                starting_capital=starting_capital,
                expiry_calendar=expiry_calendar,
            )
            fingerprint = self._fingerprint(request)
            inputs = SimpleNamespace(
                order=order,
                selector=selector,
                positions=list(l2_positions),
                used_margin=used_margin,
                total_balance=total_balance,
                daily_pnl=daily_pnl,
                starting_capital=starting_capital,
                expiry_calendar=expiry_calendar,
                market_calendar=market_calendar,
            )

            def run() -> None:
                python = self._python_reference(config, kill_result, inputs, moment)
                self._compare(MODE_PRACTICE, moment, fingerprint, python, request, snapshot.calendar)

            self._submit(run)
        except Exception as exc:  # noqa: BLE001 - observe-only
            self._submit_error(MODE_PRACTICE, f"request_failed:{type(exc).__name__}")

    def summary(self, **kwargs: Any) -> dict[str, Any]:
        """The store's summary, with the items dropped since the last write."""
        with self._dropped_lock:
            pending = self._dropped
        data = self._store.summary(**kwargs)
        data["dropped_pending"] = pending
        return data

    # -- helpers ----------------------------------------------------------

    @staticmethod
    def _request(
        snapshot: ShadowSnapshot,
        order: Any,
        *,
        selector: str,
        ltp: Any,
        positions: Iterable[Any] | None,
        used_margin: Any,
        total_balance: Any,
        net_delta: Any,
        net_vega: Any,
        daily_pnl: Any,
        starting_capital: Any,
        expiry_calendar: Iterable[date | str] | None,
    ) -> dict[str, Any]:
        used = _finite(used_margin)
        total = _finite(total_balance)
        delta = _finite(net_delta)
        vega = _finite(net_vega)
        if used is None or total is None or delta is None or vega is None:
            raise ValueError("portfolio inputs are not finite numbers")
        return {
            "config": dict(snapshot.config),
            "kill": {"active": snapshot.kill_active, "reason": snapshot.kill_reason},
            "order": _order_fields(order),
            "selector": str(selector),
            "ltp": None if ltp is None else _finite(ltp),
            "positions": _position_fields(positions),
            "used_margin": used,
            "total_balance": total,
            "net_delta": delta,
            "net_vega": vega,
            "daily_pnl": _finite(daily_pnl),
            "starting_capital": _finite(starting_capital),
            "daily_state": dict(snapshot.daily_state),
            "daily_latch_faulted": snapshot.daily_latch_faulted,
            "at": snapshot.at.isoformat(),
            "expiry_calendar": _expiry_dates(expiry_calendar),
        }

    @staticmethod
    def _fingerprint(request: Mapping[str, Any]) -> dict[str, Any]:
        order = request.get("order") or {}
        return {
            "exchange": order.get("exchange"),
            "symbol": order.get("symbol"),
            "action": order.get("action"),
            "product": order.get("product"),
            "pricetype": order.get("pricetype"),
            "quantity": order.get("quantity"),
            "price": order.get("price"),
            "validity": order.get("validity"),
            "selector_hash": _selector_hash(str(request.get("selector") or "")),
        }

    @staticmethod
    def _inputs_summary(request: Mapping[str, Any]) -> dict[str, Any]:
        return {
            key: request.get(key)
            for key in (
                "ltp",
                "used_margin",
                "total_balance",
                "net_delta",
                "net_vega",
                "daily_pnl",
                "starting_capital",
                "daily_state",
                "daily_latch_faulted",
                "at",
                "expiry_calendar",
            )
        } | {"open_positions": len(request.get("positions") or []), "kill_active": request["kill"]["active"]}

    @staticmethod
    def _python_reference(config: Any, kill_result: Any, inputs: Any, at: datetime) -> dict[str, Any]:
        """The Python layers' decision on scratch copies: the same sequence
        as ``SafetySystem.check_order``, with a fresh in-memory Layer 4 store
        and the live kill switch's answer read once. Nothing durable is
        touched."""
        from flinttrade_engine.safety import (  # noqa: PLC0415
            DailyPnLLimits,
            OrderValidation,
            PortfolioRisk,
            PositionLimits,
            SafetySystem,
        )

        scratch = SimpleNamespace(
            l5_kill=_FrozenKill(kill_result),
            l4_pnl=DailyPnLLimits(config.pnl_pause_pct, config.pnl_kill_pct),
            l1_order=OrderValidation(config.price_deviation_pct, dict(config.qty_limits), config.check_market_hours),
            l2_position=PositionLimits(config.max_positions, config.max_margin_pct),
            l3_portfolio=PortfolioRisk(config.max_net_delta, config.max_net_vega),
        )
        try:
            results = SafetySystem._check_order_locked(  # noqa: SLF001 - the real sequence, on scratch layers
                scratch,  # type: ignore[arg-type]
                inputs.order,
                selector=inputs.selector,
                ltp=None,
                positions=inputs.positions,
                used_margin=inputs.used_margin,
                total_balance=inputs.total_balance,
                net_delta=0.0,
                net_vega=0.0,
                daily_pnl=_finite(inputs.daily_pnl) if _finite(inputs.daily_pnl) is not None else math.nan,
                starting_capital=(
                    _finite(inputs.starting_capital) if _finite(inputs.starting_capital) is not None else math.nan
                ),
                at=at,
                expiry_calendar=inputs.expiry_calendar,
                market_calendar=inputs.market_calendar,
            )
        except Exception as exc:  # noqa: BLE001 - the decision records what raised
            return python_decision(raised=exc)
        return python_decision(results)

    def _compare(
        self,
        mode: str,
        at: datetime,
        fingerprint: Mapping[str, Any],
        python: Mapping[str, Any],
        request: Mapping[str, Any],
        calendar: Any,
    ) -> None:
        inputs = self._inputs_summary(request)
        check = self._native()
        if check is None:
            self._record(ShadowOutcome("errored", mode, at, fingerprint, python, None, inputs, "native_missing"))
            return
        try:
            answer = check(json.dumps(request, allow_nan=False), calendar)
        except Exception as exc:  # noqa: BLE001 - the error is the record
            code = exc.args[0] if isinstance(exc, ValueError) and exc.args else type(exc).__name__
            self._record(ShadowOutcome("errored", mode, at, fingerprint, python, None, inputs, f"native_raised:{code}"))
            return
        rust = rust_decision(answer)
        kind = "agreed" if decisions_agree(python, rust) else "mismatched"
        self._record(ShadowOutcome(kind, mode, at, fingerprint, python, rust, inputs))

    def _record(self, outcome: ShadowOutcome) -> None:
        try:
            with self._dropped_lock:
                dropped, self._dropped = self._dropped, 0
            for _ in range(dropped):
                self._store.record(ShadowOutcome("errored", outcome.mode, outcome.at, error="shadow_queue_full"))
            self._store.record(outcome)
        except Exception:  # noqa: BLE001 - observe-only
            logger.warning("Safety shadow could not store an outcome", exc_info=True)

    def _submit_error(self, mode: str, error: str) -> None:
        try:
            at = self._clock()
            self._submit(lambda: self._record(ShadowOutcome("errored", mode, at, error=error)))
        except Exception:  # noqa: BLE001 - observe-only
            logger.debug("Safety shadow could not queue an error", exc_info=True)

    def _submit(self, job: Callable[[], None]) -> None:
        if self._inline:
            self._run(job)
            return
        self._ensure_thread()
        try:
            self._queue.put_nowait(job)
        except queue.Full:
            with self._dropped_lock:
                self._dropped += 1

    def _ensure_thread(self) -> None:
        if self._thread is not None and self._thread.is_alive():
            return
        with self._thread_lock:
            if self._thread is not None and self._thread.is_alive():
                return
            safety_logger = logging.getLogger("flinttrade.engine.safety")
            if _QUIET not in safety_logger.filters:
                safety_logger.addFilter(_QUIET)
            self._thread = threading.Thread(target=self._worker, name=SHADOW_THREAD_NAME, daemon=True)
            self._thread.start()

    def _worker(self) -> None:
        while True:
            job = self._queue.get()
            try:
                if job is None:
                    return
                self._run(job)
            finally:
                self._queue.task_done()

    @staticmethod
    def _run(job: Callable[[], None]) -> None:
        try:
            job()
        except Exception:  # noqa: BLE001 - observe-only
            logger.warning("Safety shadow comparison failed", exc_info=True)

    def drain(self) -> None:
        """Wait until every queued comparison is stored (tests and shutdown)."""
        if self._thread is not None:
            self._queue.join()

    def close(self) -> None:
        """Stop the background thread once the queue is empty."""
        thread = self._thread
        if thread is None:
            return
        with contextlib.suppress(Exception):
            self._queue.put(None, timeout=1.0)
            thread.join(timeout=5.0)
