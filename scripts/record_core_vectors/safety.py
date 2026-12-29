"""Record golden vectors for flinttrade-core's order-safety layers.

``flinttrade_core::safety`` holds the decision rules of the engine's five
safety layers (``flinttrade_engine.safety``): the kill switch (L5), the daily
P&L limit (L4), the per-order checks (L1), the position limits (L2) and the
Greeks limits (L3), with no threads, clock, logging or storage. This script
drives the real Python classes on made-up inputs and writes
``crates/core/tests/vectors/safety/``:

    kill_switch.json  L5 step sequences: validate, activate, the broker-write
                      admission and reset, with a stand-in emergency journal
    daily_pnl.json    L4 step sequences against an in-memory state store that
                      can be made to fail: verdicts, latches and frozen capital
    order.json        L1 field checks, market hours with a holiday calendar,
                      market orders in limit-only entry, quantities, validity
                      and the price band around the LTP
    positions.json    L2 open-position count and margin, and the strict
                      reduction that passes either limit
    portfolio.json    L3 net delta and net vega
    config.json       SafetyConfig.from_mapping: accepted settings, or why not
    check_order.json  SafetySystem.check_order: the layers in order, stopping
                      at the first refusal

Every number Python prints in a refusal is recorded as Python printed it. The
Rust compares money exactly in decimals where Python divided floats; where
the float answer and the exact answer differ (a ratio that lands just under a
limit, or a ``.1f`` that rounds the other way) the vector carries the
register entry ``safety-exact-ratio`` and the exact answer under ``rust``.

The recorder only reads Python and may be run again at any time::

    PYTHONPATH=... python scripts/record_core_vectors/safety.py
"""

from __future__ import annotations

import json
import logging
import math
from collections.abc import Callable
from datetime import date, datetime, timedelta, timezone
from decimal import ROUND_HALF_EVEN, Context, Decimal, localcontext
from pathlib import Path
from typing import Any

import flinttrade_native

from flinttrade_core.models import Order, Position
from flinttrade_engine.daily_pnl_state import InMemoryDailyPnLStateStore
from flinttrade_engine.safety import (
    L5_EMERGENCY_POLICY,
    DailyPnLLimits,
    EmergencyDispatchResult,
    EmergencyVerbOutcome,
    KillSwitch,
    OrderValidation,
    PortfolioRisk,
    PositionLimits,
    SafetyConfig,
    SafetySystem,
)

MONDAY = datetime(2026, 12, 21, 11, 0, tzinfo=timezone(timedelta(hours=5, minutes=30)))
ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "safety"
IST = timezone(timedelta(hours=5, minutes=30))
REGISTER = "safety-exact-ratio"
_EXACT = Context(prec=60)


def write(name: str, value: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, indent=None, separators=(",", ":"), allow_nan=False)
    (OUT / name).write_text(text + "\n", encoding="utf-8")
    print(f"wrote {name}")


def ist(*parts: int) -> datetime:
    return datetime(*parts, tzinfo=IST)


def result(r: Any) -> dict[str, Any]:
    return {"passed": r.passed, "layer": r.layer, "reason": r.reason}


def raised(exc: BaseException) -> dict[str, Any]:
    return {"raises": type(exc).__name__, "message": str(exc)}


def as_float(value: Any) -> float | None:
    """Python's ``float(value)`` when it reads and is finite, else ``None``."""
    try:
        parsed = float(value)
    except TypeError, ValueError:
        return None
    return parsed if math.isfinite(parsed) else None


def exact(value: Any) -> Decimal | None:
    """The exact decimal Rust reads for a float or int (its shortest text)."""
    if isinstance(value, bool) or value is None:
        return None
    if isinstance(value, int):
        return Decimal(value)
    if isinstance(value, str):
        try:
            value = float(value)
        except ValueError:
            return None
    if not math.isfinite(value):
        return None
    return Decimal(repr(float(value)))


def one_place(value: Decimal) -> str:
    return str(value.quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN))


def ratio_pct(numerator: Decimal, denominator: Decimal) -> Decimal:
    with localcontext(_EXACT):
        return numerator * 100 / denominator


# ---------------------------------------------------------------------------
# L5: kill switch
# ---------------------------------------------------------------------------


class Episode:
    def __init__(self, selectors: tuple[str, ...] = ()) -> None:
        # One account's episode: only an episode on every account is taken over
        # before an admission asks (``KillSwitch._follow_journal_locked``).
        self.selector = "dhan:main"
        self.affected_selectors = selectors


class StandInJournal:
    """A durable emergency journal whose answers each step sets."""

    def __init__(self) -> None:
        self.blocking: set[str] = set()
        self.episode: Episode | None = None
        self.unavailable = False
        self.activate_fails = False
        self.deactivate_fails = False

    def _check(self) -> None:
        if self.unavailable:
            raise OSError("journal down")

    def blocking_sources(self, selector: str) -> set[str]:
        self._check()
        return set(self.blocking)

    def active_episodes(self, source: str) -> tuple[Episode, ...]:
        return () if self.episode is None or "l5" not in self.blocking else (self.episode,)

    def active_episode(self, *, source: str, selector: str) -> Episode | None:
        self._check()
        return self.episode

    def activate_episode(self, **_: Any) -> None:
        if self.activate_fails:
            raise OSError("journal down")
        self.episode = self.episode or Episode()
        self.blocking.add("l5")

    def deactivate_episode(self, *, expected: Episode) -> None:
        if self.deactivate_fails:
            raise OSError("journal down")
        self.episode = None
        self.blocking.discard("l5")


class DegradedDispatcher:
    """A dispatcher that only answers whether a process-local episode stands in."""

    def __init__(self, ready: bool) -> None:
        self.ready = ready

    def ensure_degraded_episode(self, **_: Any) -> bool:
        return self.ready


def complete_result() -> EmergencyDispatchResult:
    return EmergencyDispatchResult(
        policy=L5_EMERGENCY_POLICY,
        outcomes=tuple(EmergencyVerbOutcome(verb, succeeded=True) for verb in L5_EMERGENCY_POLICY.verbs),
    )


def kill_state(ks: KillSwitch) -> dict[str, Any]:
    return {
        "active": ks.is_active,
        "reason": ks.reason,
        "sequence": ks.activation_sequence,
        "validate": result(ks.validate()),
    }


def kill_sequence(name: str, steps: list[dict[str, Any]], *, drain_timeout: float = 15.0) -> dict[str, Any]:
    ks = KillSwitch(normal_write_drain_timeout=drain_timeout)
    journal: StandInJournal | None = None
    held: list[Any] = []
    recorded: list[dict[str, Any]] = []
    for step in steps:
        op = step["op"]
        outcome: dict[str, Any] = {}
        if op == "bind_journal":
            journal = StandInJournal()
            journal.blocking = set(step.get("blocking", ()))
            if step.get("episode"):
                journal.episode = Episode(tuple(step.get("selectors", ())))
            ks.bind_emergency_journal(journal)
        elif op == "journal":
            assert journal is not None
            for key in ("unavailable", "activate_fails", "deactivate_fails"):
                if key in step:
                    setattr(journal, key, step[key])
            if "blocking" in step:
                journal.blocking = set(step["blocking"])
            if "episode" in step:
                journal.episode = Episode(tuple(step.get("selectors", ()))) if step["episode"] else None
        elif op == "activate":
            dispatcher = None
            if "degraded_ready" in step:
                dispatcher = DegradedDispatcher(step["degraded_ready"])
            if step.get("dispatcher_bound_without_degraded"):
                dispatcher = object()
            try:
                res = ks.activate(step["reason"], emergency_dispatcher=dispatcher)
                outcome = {"complete": res.complete, "failure_codes": list(dict.fromkeys(res.failure_codes))}
            except Exception as exc:  # noqa: BLE001 - recorded
                outcome = raised(exc)
        elif op == "admit":
            cm = ks.broker_write_admission(step["emergency_reduction"], step.get("selector", ""))
            try:
                cm.__enter__()
                outcome = {"admitted": True}
                if step.get("hold"):
                    held.append(cm)
                else:
                    cm.__exit__(None, None, None)
            except Exception as exc:  # noqa: BLE001 - recorded
                outcome = raised(exc)
        elif op == "release":
            held.pop().__exit__(None, None, None)
        elif op == "complete_last":
            ks._last_emergency_result = complete_result()
        elif op == "reset":
            authorise: Callable[[frozenset[str]], bool] | None = None
            seen: list[list[str]] = []
            if "authorised" in step:
                answer = step["authorised"]

                def authorise(selectors: frozenset[str], answer: Any = answer, seen: list[list[str]] = seen) -> bool:
                    seen.append(sorted(selectors))
                    if answer == "error":
                        raise RuntimeError("principal store down")
                    return bool(answer)

            try:
                ks.reset(require_complete=step.get("require_complete", False), timeout=0, authorise_selectors=authorise)
                outcome = {"reset": True}
            except Exception as exc:  # noqa: BLE001 - recorded
                outcome = raised(exc)
            if seen:
                outcome["selectors"] = seen[0]
        else:
            raise ValueError(op)
        last = ks._last_emergency_result
        recorded.append(
            {
                **step,
                "outcome": outcome,
                "state": kill_state(ks),
                "last_complete": None if last is None else last.complete,
            }
        )
    while held:
        held.pop().__exit__(None, None, None)
    return {"name": name, "drain_timeout": drain_timeout, "steps": recorded}


def record_kill_switch() -> None:
    seqs = [
        kill_sequence(
            "fresh switch passes; activate latches with no dispatcher; reset clears",
            [
                {"op": "admit", "emergency_reduction": False},
                {"op": "activate", "reason": "manual stop"},
                {"op": "admit", "emergency_reduction": False},
                {"op": "admit", "emergency_reduction": True},
                {"op": "reset"},
                {"op": "admit", "emergency_reduction": False},
            ],
        ),
        kill_sequence(
            "second activation replaces the reason and counts",
            [
                {"op": "activate", "reason": "first"},
                {"op": "activate", "reason": "MTM breach on dhan:main"},
                {"op": "activate", "reason": ""},
                {"op": "reset"},
                {"op": "activate", "reason": "again"},
            ],
        ),
        kill_sequence(
            "reset that needs complete emergency work",
            [
                {"op": "reset", "require_complete": True},
                {"op": "activate", "reason": "flatten"},
                {"op": "reset", "require_complete": True},
                {"op": "complete_last"},
                {"op": "reset", "require_complete": True},
            ],
        ),
        kill_sequence(
            "reset while a normal write is in flight",
            [
                {"op": "admit", "emergency_reduction": False, "hold": True},
                {"op": "reset"},
                {"op": "release"},
                {"op": "reset"},
            ],
        ),
        kill_sequence(
            "activation with a normal write still in flight times out the drain",
            [
                {"op": "admit", "emergency_reduction": False, "hold": True},
                {"op": "activate", "reason": "drain"},
                {"op": "release"},
                {"op": "reset"},
            ],
            drain_timeout=0.0,
        ),
        kill_sequence(
            "reset authorisation: refused, unverifiable, granted",
            [
                {"op": "activate", "reason": "auth"},
                {"op": "reset", "authorised": False},
                {"op": "reset", "authorised": "error"},
                {"op": "reset", "authorised": True},
            ],
        ),
        kill_sequence(
            "durable journal restores the latch at bind",
            [
                {"op": "bind_journal", "blocking": ["l5"], "episode": True, "selectors": ["dhan:a", "groww:b"]},
                {"op": "admit", "emergency_reduction": False},
                {"op": "reset", "authorised": True},
                {"op": "admit", "emergency_reduction": False},
            ],
        ),
        kill_sequence(
            "journal blocking source latches at admission",
            [
                {"op": "bind_journal"},
                {"op": "admit", "emergency_reduction": False},
                {"op": "journal", "blocking": ["mtm"]},
                {"op": "admit", "emergency_reduction": False},
                {"op": "journal", "blocking": ["l5"], "episode": True},
                {"op": "admit", "emergency_reduction": False},
                {"op": "admit", "emergency_reduction": True},
                {"op": "reset"},
            ],
        ),
        kill_sequence(
            "journal unavailable refuses writes and reset",
            [
                {"op": "bind_journal"},
                {"op": "journal", "unavailable": True},
                {"op": "admit", "emergency_reduction": False},
                {"op": "admit", "emergency_reduction": True},
                {"op": "activate", "reason": "down"},
                {"op": "reset"},
                {"op": "journal", "unavailable": False},
                {"op": "reset"},
            ],
        ),
        kill_sequence(
            "journal episode missing while active",
            [
                {"op": "bind_journal"},
                {"op": "activate", "reason": "x"},
                {"op": "journal", "episode": False},
                {"op": "reset"},
                {"op": "journal", "episode": True},
                {"op": "journal", "deactivate_fails": True},
                {"op": "reset"},
                {"op": "journal", "deactivate_fails": False},
                {"op": "reset"},
                {"op": "reset"},
            ],
        ),
        kill_sequence(
            "journal fails at activation: degraded stand-in or closed",
            [
                {"op": "bind_journal"},
                {"op": "journal", "activate_fails": True},
                {"op": "activate", "reason": "no stand-in"},
                {"op": "activate", "reason": "stand-in refused", "degraded_ready": False},
                {"op": "activate", "reason": "stand-in ready", "degraded_ready": True},
                {"op": "activate", "reason": "no stand-in method", "dispatcher_bound_without_degraded": True},
            ],
        ),
        kill_sequence(
            "reset with nothing active and no journal is a no-op success",
            [
                {"op": "reset"},
                {"op": "reset", "require_complete": True, "authorised": True},
            ],
        ),
    ]
    write("kill_switch.json", {"sequences": seqs})


# ---------------------------------------------------------------------------
# L4: daily P&L
# ---------------------------------------------------------------------------


class FlakyStore(InMemoryDailyPnLStateStore):
    def __init__(self) -> None:
        super().__init__()
        self.fail_resolve = False
        self.fail_latch = False

    def resolve(self, **kwargs: Any) -> Any:
        if self.fail_resolve:
            raise OSError("store down")
        return super().resolve(**kwargs)

    def latch(self, **kwargs: Any) -> Any:
        if self.fail_latch:
            raise OSError("store down")
        return super().latch(**kwargs)


def l4_exact(
    limits: DailyPnLLimits, store: FlakyStore, step: dict[str, Any], at: datetime, faulted: bool
) -> dict[str, Any] | None:
    """The answer with the loss compared exactly; ``None`` when it is not a ratio case."""
    pnl = exact(step["daily_pnl"])
    if pnl is None or faulted or store.fail_resolve:
        return None
    selector = str(step["selector"]).strip()
    adapter, colon, account = selector.partition(":")
    if not (adapter and colon and account):
        return None
    state = store._states.get((selector, limits.session_key(at)))
    if state is None:
        capital = exact(step["starting_capital"])
        if capital is None or capital <= 0:
            return None
    else:
        capital = exact(state.opening_risk_capital)
        if state.killed or state.paused:
            return None
    assert capital is not None
    if pnl >= 0:
        return {"passed": True, "layer": "L4_PNL", "reason": ""}
    loss = ratio_pct(-pnl, capital)
    kill, pause = exact(limits.kill_pct), exact(limits.pause_pct)
    assert kill is not None and pause is not None
    if loss >= kill:
        text = f"Hard stop triggered: daily loss {one_place(loss)}% exceeds {limits.kill_pct}%"
    elif loss >= pause:
        text = f"Pause triggered: daily loss {one_place(loss)}% exceeds {limits.pause_pct}%"
    else:
        return {"passed": True, "layer": "L4_PNL", "reason": ""}
    return {"passed": False, "layer": "L4_PNL", "reason": text}


def pnl_sequence(name: str, steps: list[dict[str, Any]], *, pause: float = 3.0, kill: float = 15.0) -> dict[str, Any]:
    limits = DailyPnLLimits(pause, kill)
    store = FlakyStore()
    limits.bind_state_store(store)
    recorded: list[dict[str, Any]] = []
    for index, step in enumerate(steps):
        op = step.get("op", "validate")
        at_text = step.get("at", "2026-12-21T11:00:00+05:30")
        at = datetime.fromisoformat(at_text)
        entry: dict[str, Any] = {"op": op, "at": at_text}
        if op == "store":
            store.fail_resolve = step.get("fail_resolve", store.fail_resolve)
            store.fail_latch = step.get("fail_latch", store.fail_latch)
            entry.update({"fail_resolve": store.fail_resolve, "fail_latch": store.fail_latch})
        elif op == "validate":
            faulted = (step["selector"], limits.session_key(at)) in limits._persistence_faults
            expected = l4_exact(limits, store, step, at, faulted)
            r = result(limits.validate(step["daily_pnl"], step["starting_capital"], selector=step["selector"], at=at))
            entry.update(
                {
                    "selector": step["selector"],
                    "daily_pnl": as_float(step["daily_pnl"]),
                    "daily_pnl_raw": repr(step["daily_pnl"]),
                    "starting_capital": as_float(step["starting_capital"]),
                    "starting_capital_raw": repr(step["starting_capital"]),
                    "result": r,
                }
            )
            if expected is not None and expected != r:
                if index != len(steps) - 1:
                    raise SystemExit(f"{name}: a float-divergent step must be the last")
                entry["register"] = REGISTER
                entry["rust"] = expected
        elif op == "reset":
            try:
                limits.reset(step["selector"], at=at)
                entry["outcome"] = {"reset": True}
            except Exception as exc:  # noqa: BLE001 - recorded
                entry["outcome"] = raised(exc)
            entry["selector"] = step["selector"]
        elif op == "configure":
            existing = store._states.get((str(step["selector"]).strip(), limits.session_key(at)))
            try:
                limits.configure_opening_capital(step["selector"], step["capital"], at=at)
                entry["outcome"] = {"configured": True}
            except Exception as exc:  # noqa: BLE001 - recorded
                entry["outcome"] = raised(exc)
            entry.update({"selector": step["selector"], "capital": as_float(step["capital"])})
            new = exact(step["capital"])
            if existing is not None and new is not None and new > 0:
                old = exact(existing.opening_risk_capital)
                assert old is not None
                with localcontext(_EXACT):
                    same = abs(old - new) <= max(Decimal("1e-9") * max(abs(old), abs(new)), Decimal("0.01"))
                if same != ("configured" in entry["outcome"]):
                    entry["register"] = REGISTER
                    entry["rust"] = (
                        {"configured": True}
                        if same
                        else {
                            "raises": "DailyPnLStateError",
                            "message": "opening risk capital is already frozen for this session",
                        }
                    )
        else:
            raise ValueError(op)
        selector = str(step.get("selector", "")).strip()
        key = (selector, limits.session_key(at))
        state = store._states.get(key)
        entry["state"] = (
            None
            if state is None
            else {"capital": state.opening_risk_capital, "paused": state.paused, "killed": state.killed}
        )
        entry["faulted"] = (step.get("selector"), limits.session_key(at)) in limits._persistence_faults
        recorded.append(entry)
    return {"name": name, "pause_pct": limits.pause_pct, "kill_pct": limits.kill_pct, "steps": recorded}


def v(pnl: Any, capital: Any = 100_000.0, selector: str = "dhan:main", **extra: Any) -> dict[str, Any]:
    return {"op": "validate", "daily_pnl": pnl, "starting_capital": capital, "selector": selector, **extra}


def record_daily_pnl() -> None:
    seqs = [
        pnl_sequence("profit and small loss pass", [v(2500.0), v(0.0), v(-0.0), v(-1000.0), v(-2999.99)]),
        pnl_sequence("pause exactly at 3%", [v(-3000.0), v(-10.0), v(5000.0)]),
        pnl_sequence("pause crossed, then reset", [v(-3100.5), {"op": "reset", "selector": "dhan:main"}, v(-100.0)]),
        pnl_sequence("hard stop exactly at 15%", [v(-15000.0), v(1000.0)]),
        pnl_sequence("hard stop crossed latches over pause", [v(-4000.0), v(-20000.0)]),
        pnl_sequence("killed then paused shows hard stop first", [v(-16000.0), v(-4000.0)]),
        pnl_sequence(
            "opening capital frozen at the first answer",
            [v(-1000.0, 10_000.0), v(-1000.0, 1_000_000.0), v(-2000.0, 1_000_000.0)],
        ),
        pnl_sequence(
            "selectors are separate",
            [v(-5000.0, selector="dhan:a"), v(-5000.0, 1_000_000.0, selector="groww:b"), v(-1.0, selector="dhan:a")],
        ),
        pnl_sequence(
            "a selector is read stripped for the store",
            [v(-3000.0, selector="  dhan:main "), v(-1.0, selector="dhan:main")],
        ),
        pnl_sequence(
            "each IST day has its own state",
            [
                v(-5000.0, at="2026-12-21T15:00:00+05:30"),
                v(-1.0, at="2026-12-21T18:29:59+00:00"),
                v(-1.0, at="2026-12-21T18:30:00+00:00"),
                v(-1.0, at="2026-12-22T00:10:00+05:30"),
            ],
        ),
        pnl_sequence(
            "unreadable P&L fails closed before anything else",
            [v(math.nan), v(math.inf), v(-math.inf), v(None), v("abc"), v("-100"), v(True)],
        ),
        pnl_sequence(
            "unreadable or non-positive opening capital",
            [v(-1.0, 0.0), v(-1.0, -5.0), v(-1.0, math.nan), v(-1.0, None), v(10.0, "abc"), v(-1.0, "50000")],
        ),
        pnl_sequence(
            "invalid selectors",
            [v(-1.0, selector=""), v(-1.0, selector="dhan"), v(-1.0, selector=":x"), v(-1.0, selector="dhan:")],
        ),
        pnl_sequence(
            "store unavailable",
            [{"op": "store", "fail_resolve": True}, v(-1.0), {"op": "store", "fail_resolve": False}, v(-1.0)],
        ),
        pnl_sequence(
            "a latch that cannot be persisted faults until reset",
            [
                v(-100.0),
                {"op": "store", "fail_latch": True},
                v(-3500.0),
                v(100.0),
                v(100.0, selector=" dhan:main"),
                {"op": "store", "fail_latch": False},
                {"op": "reset", "selector": "dhan:main"},
                v(100.0),
            ],
        ),
        pnl_sequence(
            "a hard stop that cannot be persisted faults",
            [{"op": "store", "fail_latch": True}, v(-50000.0), v(0.0)],
        ),
        pnl_sequence(
            "reset and configure",
            [
                {"op": "reset", "selector": "dhan:main"},
                {"op": "reset", "selector": "bad"},
                {"op": "configure", "selector": "dhan:main", "capital": 200_000.0},
                {"op": "configure", "selector": "dhan:main", "capital": 200_000.005},
                {"op": "configure", "selector": "dhan:main", "capital": 200_000.02},
                {"op": "configure", "selector": "dhan:main", "capital": 200_000.01},
                {"op": "configure", "selector": "dhan:main", "capital": 0.0},
                {"op": "configure", "selector": "x", "capital": 1.0},
                v(-6000.0, 1.0),
            ],
        ),
        pnl_sequence(
            "configure tolerance is relative too",
            [
                {"op": "configure", "selector": "dhan:big", "capital": 50_000_000.0},
                {"op": "configure", "selector": "dhan:big", "capital": 50_000_000.04},
                {"op": "configure", "selector": "dhan:big", "capital": 50_000_000.06},
            ],
        ),
        pnl_sequence("one decimal of the loss", [v(-3333.33), v(-1.0)], pause=3.3, kill=90.0),
        pnl_sequence("other limits", [v(-500.0, 10_000.0), v(-100.0, 10_000.0)], pause=5.0, kill=10.0),
        pnl_sequence("other limits, hard stop", [v(-1000.0, 10_000.0)], pause=5.0, kill=10.0),
        pnl_sequence("fractional limits", [v(-2.5, 100.0)], pause=2.5, kill=7.25),
        pnl_sequence("fractional hard stop", [v(-7.25, 100.0)], pause=2.5, kill=7.25),
        pnl_sequence("tiny capital", [v(-0.03, 1.0)]),
        pnl_sequence("float lands under the pause", [v(-57.0, 100.0)], pause=57.0, kill=90.0),
        pnl_sequence("float lands under the hard stop", [v(-57.0, 100.0)], pause=10.0, kill=57.0),
        pnl_sequence("float lands over: no difference", [v(-7.0, 100.0)], pause=7.0, kill=90.0),
    ]
    sessions = [
        {"at": at, "session": DailyPnLLimits.session_key(datetime.fromisoformat(at))}
        for at in (
            "2026-12-21T00:00:00+05:30",
            "2026-12-21T23:59:59+05:30",
            "2026-12-21T18:29:59+00:00",
            "2026-12-21T18:30:00+00:00",
            "2026-12-31T20:00:00-05:00",
        )
    ]
    write("daily_pnl.json", {"sequences": seqs, "session_keys": sessions})


# ---------------------------------------------------------------------------
# L1: order validation
# ---------------------------------------------------------------------------


class Scheduler:
    """What ``_market_calendar`` reads: a scheduler that has a session calendar."""

    def __init__(self, holidays: list[str]) -> None:
        self.holidays = holidays

    def session_calendar(self) -> Any:
        return flinttrade_native.SessionCalendar(holidays=self.holidays)


def order(**fields: Any) -> Order:
    base: dict[str, Any] = {
        "symbol": "RELIANCE",
        "action": "BUY",
        "exchange": "NSE",
        "product": "MIS",
        "pricetype": "LIMIT",
        "quantity": "10",
        "price": "2450.5",
    }
    base.update(fields)
    if base["exchange"] == "DELTA":
        return Order.model_construct(**base)
    return Order(**base)


def order_fields(o: Order) -> dict[str, Any]:
    return {
        "exchange": getattr(o.exchange, "value", o.exchange),
        "symbol": o.symbol,
        "pricetype": getattr(o.pricetype, "value", o.pricetype),
        "quantity": o.quantity,
        "price": o.price,
        "quantity1": o.quantity1,
        "validity": o.validity,
    }


def l1_exact(validator: OrderValidation, o: Order, ltp: Any, python: dict[str, Any]) -> dict[str, Any] | None:
    """The price band compared exactly, for a refusal or pass Python based on it."""
    if python.get("raises") or not (python["passed"] or python["reason"].startswith("Price ")):
        return None
    pricetype = getattr(o.pricetype, "value", o.pricetype)
    if pricetype not in ("LIMIT", "SL") or ltp is None or ltp <= 0:
        return None
    price, last = exact(o.price), exact(ltp)
    if price is None or last is None or price <= 0:
        return None
    deviation = ratio_pct(abs(price - last), last)
    limit = exact(validator.price_deviation_pct)
    assert limit is not None
    if deviation > limit:
        return {
            "passed": False,
            "layer": "L1_ORDER",
            "reason": f"Price {float(o.price)} deviates {one_place(deviation)}% from LTP {ltp} "
            f"(max {validator.price_deviation_pct}%)",
        }
    return {"passed": True, "layer": "L1_ORDER", "reason": ""}


def l1_case(
    cases: list[dict[str, Any]],
    name: str,
    o: Order,
    *,
    ltp: Any = None,
    at: datetime = MONDAY,
    holidays: tuple[str, ...] = (),
    expiry_calendar: tuple[date, ...] | None = None,
    risk_increasing: bool = True,
    price_deviation_pct: float = 5.0,
    qty_limits: dict[str, int] | None = None,
    check_market_hours: bool = True,
) -> None:
    validator = OrderValidation(price_deviation_pct, qty_limits, check_market_hours)
    try:
        python = result(
            validator.validate(
                o,
                ltp,
                at,
                expiry_calendar=expiry_calendar,
                risk_increasing=risk_increasing,
                market_calendar=Scheduler(list(holidays)),
            )
        )
    except Exception as exc:  # noqa: BLE001 - recorded
        python = raised(exc)
    entry: dict[str, Any] = {
        "name": name,
        "order": order_fields(o),
        "ltp": ltp,
        "at": at.isoformat(),
        "holidays": list(holidays),
        "expiry_calendar": None if expiry_calendar is None else [d.isoformat() for d in expiry_calendar],
        "risk_increasing": risk_increasing,
        "limits": {
            "price_deviation_pct": validator.price_deviation_pct,
            "qty_limits": validator.qty_limits,
            "check_market_hours": validator.check_market_hours,
        },
        "result": python,
    }
    expected = l1_exact(validator, o, ltp, python)
    if expected is not None and expected != python:
        entry["register"] = REGISTER
        entry["rust"] = expected
    cases.append(entry)


def record_order() -> None:
    cases: list[dict[str, Any]] = []
    # Exchanges.
    l1_case(cases, "cash limit order passes", order(), ltp=2450.0)
    l1_case(cases, "quote-only index segment", order(exchange="NSE_INDEX"))
    l1_case(cases, "commodity index segment", order(exchange="MCX_INDEX"))
    l1_case(cases, "crypto is not an order exchange", order(exchange="CRYPTO"))
    l1_case(
        cases,
        "delta takes orders around the clock",
        order(exchange="DELTA", symbol="BTCUSD"),
        at=ist(2026, 12, 26, 3, 0),
    )
    l1_case(
        cases,
        "NCDEX has a default quantity limit of its own",
        order(exchange="NCDEX", symbol="GUARSEED", quantity="5000"),
    )
    # Market hours.
    l1_case(cases, "MCX before the open", order(exchange="MCX", symbol="CRUDEOIL"), at=ist(2026, 12, 21, 8, 30))
    l1_case(cases, "MCX at the open", order(exchange="MCX", symbol="CRUDEOIL"), at=ist(2026, 12, 21, 9, 0))
    l1_case(cases, "MCX after the close", order(exchange="MCX", symbol="CRUDEOIL"), at=ist(2026, 12, 21, 23, 56))
    l1_case(cases, "CDS after the close", order(exchange="CDS", symbol="USDINR"), at=ist(2026, 12, 21, 17, 30))
    l1_case(cases, "BCD before the open", order(exchange="BCD", symbol="USDINR"), at=ist(2026, 12, 21, 7, 5))
    l1_case(cases, "NCO after the close", order(exchange="NCO", symbol="GUARSEED"), at=ist(2026, 12, 21, 23, 59))
    l1_case(cases, "cash on a Saturday", order(), at=ist(2026, 12, 26, 11, 0))
    l1_case(cases, "cash on a Sunday", order(), at=ist(2026, 12, 27, 11, 0))
    l1_case(
        cases, "cash on a holiday from the calendar", order(), at=ist(2026, 12, 25, 11, 0), holidays=("2026-12-25",)
    )
    l1_case(
        cases,
        "MCX on a holiday",
        order(exchange="MCX", symbol="GOLD"),
        at=ist(2026, 12, 25, 11, 0),
        holidays=("2026-12-25",),
    )
    l1_case(
        cases, "cash on another day than the holiday", order(), at=ist(2026, 12, 24, 11, 0), holidays=("2026-12-25",)
    )
    l1_case(cases, "hours not checked", order(), at=ist(2026, 12, 26, 3, 0), check_market_hours=False)
    l1_case(cases, "hours not checked, quote-only still refused", order(exchange="BSE_INDEX"), check_market_hours=False)
    l1_case(
        cases,
        "NFO future with its expiry",
        order(exchange="NFO", symbol="NIFTY29DEC26FUT", price="0", pricetype="MARKET"),
    )
    l1_case(
        cases, "NFO segment symbol with no expiry", order(exchange="NFO", symbol="NIFTY", pricetype="MARKET", price="0")
    )
    l1_case(
        cases,
        "NFO option confirmed by the calendar",
        order(exchange="NFO", symbol="NIFTY29DEC2624500CE", pricetype="MARKET", price="0"),
        expiry_calendar=(date(2026, 12, 29),),
    )
    l1_case(
        cases,
        "NFO option the calendar does not list",
        order(exchange="NFO", symbol="NIFTY29DEC2624500CE", pricetype="MARKET", price="0"),
        expiry_calendar=(date(2027, 1, 5),),
    )
    l1_case(
        cases,
        "NFO option the calendar does not list, exit",
        order(exchange="NFO", symbol="NIFTY29DEC2624500CE", pricetype="MARKET", price="0"),
        expiry_calendar=(date(2027, 1, 5),),
        risk_increasing=False,
    )
    # The Muhurat session (8 Nov 2026) words the special session's own hours.
    for hh, mm in ((13, 0), (14, 30), (16, 0)):
        l1_case(cases, f"cash on the Muhurat day at {hh:02d}:{mm:02d}", order(), at=ist(2026, 11, 8, hh, mm))
        l1_case(
            cases,
            f"NFO on the Muhurat day at {hh:02d}:{mm:02d}",
            order(exchange="NFO", symbol="NIFTY24NOV26FUT", price="0", pricetype="MARKET"),
            at=ist(2026, 11, 8, hh, mm),
        )
        l1_case(
            cases,
            f"MCX on the Muhurat day at {hh:02d}:{mm:02d}",
            order(exchange="MCX", symbol="GOLD"),
            at=ist(2026, 11, 8, hh, mm),
        )
    # Market orders in limit-only entry: the last minutes of the closing auction.
    for minute in (31, 35, 36, 37):
        for pricetype in ("MARKET", "SL-M", "LIMIT", "SL"):
            l1_case(
                cases,
                f"cash {pricetype} at 15:{minute}",
                order(
                    pricetype=pricetype,
                    price="0" if pricetype in ("MARKET", "SL-M") else "2450.5",
                    trigger_price="2440",
                ),
                at=ist(2026, 12, 21, 15, minute),
            )
    for hh, mm in ((9, 0), (9, 4), (9, 5), (9, 6), (9, 7)):
        for pricetype in ("MARKET", "LIMIT"):
            l1_case(
                cases,
                f"cash {pricetype} in the pre-open {hh:02d}:{mm:02d}",
                order(pricetype=pricetype, price="0" if pricetype == "MARKET" else "2450.5"),
                at=ist(2026, 12, 21, hh, mm),
            )
    # Symbol and quantities.
    l1_case(cases, "empty symbol", order(symbol=""))
    l1_case(cases, "blank symbol", order(symbol="  \t"))
    for qty in ("0", "-5", "-0", " 7 ", "+3", "1_000", "50000", "50001", "1e3", "10.0", "abc", ""):
        l1_case(cases, f"cash quantity {qty!r}", order(quantity=qty))
    l1_case(cases, "NFO quantity at its limit", order(exchange="NFO", symbol="NIFTY29DEC26FUT", quantity="5000"))
    l1_case(cases, "NFO quantity over its limit", order(exchange="NFO", symbol="NIFTY29DEC26FUT", quantity="5001"))
    l1_case(cases, "MCX quantity over its limit", order(exchange="MCX", symbol="GOLD", quantity="1001"))
    l1_case(cases, "DELTA falls back to 50000", order(exchange="DELTA", symbol="BTCUSD", quantity="50001"))
    l1_case(cases, "custom limits replace the table", order(quantity="101"), qty_limits={"NSE": 100})
    l1_case(
        cases, "custom limits without the exchange", order(exchange="BSE", quantity="60000"), qty_limits={"NSE": 100}
    )
    for q1 in ("5", "0", "-2", "x", "", "50001", " 8 ", "2.5"):
        l1_case(cases, f"second leg {q1!r}", order(quantity1=q1))
    l1_case(cases, "second leg over the custom limit", order(quantity="5", quantity1="11"), qty_limits={"NSE": 10})
    for validity in ("DAY", "ioc", "Gtc", "GTD", "eos", "FOK", "", "day "):
        l1_case(cases, f"validity {validity!r}", order(validity=validity))
    # Price band.
    for price, ltp in (
        ("2450.5", 2450.0),
        ("2572.5", 2450.0),
        ("2572.51", 2450.0),
        ("2327.5", 2450.0),
        ("2327.49", 2450.0),
        ("105", 100.0),
        ("105.0000001", 100.0),
        ("95", 100.0),
        ("94.9", 100.0),
        ("0", 100.0),
        ("-5", 100.0),
        ("200", 0.0),
        ("200", -1.0),
        ("200", None),
        ("inf", 100.0),
        ("nan", 100.0),
        ("-inf", 100.0),
        ("abc", 100.0),
        ("", 100.0),
        ("1.15", 1.0),
        ("110.25", 100.0),
        ("100.35", 100.0),
        ("0.0105", 0.01),
    ):
        l1_case(cases, f"limit {price!r} against LTP {ltp!r}", order(price=price), ltp=ltp)
    l1_case(cases, "stop-loss limit is banded", order(pricetype="SL", price="200", trigger_price="199"), ltp=100.0)
    l1_case(cases, "market order is not banded", order(pricetype="MARKET", price="200"), ltp=100.0)
    l1_case(cases, "unreadable price on a market order", order(pricetype="MARKET", price="abc"), ltp=100.0)
    l1_case(
        cases, "stop-loss market is not banded", order(pricetype="SL-M", price="200", trigger_price="199"), ltp=100.0
    )
    l1_case(cases, "a wider band", order(price="110"), ltp=100.0, price_deviation_pct=10.0)
    l1_case(cases, "a fractional band", order(price="102.6"), ltp=100.0, price_deviation_pct=2.5)
    l1_case(cases, "no band", order(price="100.01"), ltp=100.0, price_deviation_pct=0.0)
    l1_case(cases, "no band, at the LTP", order(price="100"), ltp=100.0, price_deviation_pct=0.0)
    l1_case(cases, "float lands over the band", order(price="107"), ltp=100.0, price_deviation_pct=7.0)
    l1_case(cases, "float lands under the band", order(price="157"), ltp=100.0, price_deviation_pct=57.0)
    # Order of checks.
    l1_case(cases, "closed market before an empty symbol", order(exchange="MCX", symbol=""), at=ist(2026, 12, 21, 8, 0))
    l1_case(cases, "empty symbol before a bad quantity", order(symbol="", quantity="abc"))
    l1_case(cases, "bad quantity before validity", order(quantity="0", validity="FOK"))
    l1_case(cases, "validity before price", order(validity="FOK", price="999"), ltp=100.0)
    l1_case(cases, "second leg before validity", order(quantity1="x", validity="FOK"))
    write("order.json", {"cases": cases})


# ---------------------------------------------------------------------------
# L2: position limits
# ---------------------------------------------------------------------------


def pos(symbol: str, quantity: str, exchange: str = "NSE", product: str = "MIS") -> Position:
    return Position(symbol=symbol, exchange=exchange, product=product, quantity=quantity)


def position_fields(p: Position) -> dict[str, Any]:
    return {"symbol": p.symbol, "exchange": p.exchange, "product": p.product, "quantity": p.quantity}


def full_order_fields(o: Order) -> dict[str, Any]:
    return {
        **order_fields(o),
        "action": getattr(o.action, "value", o.action),
        "product": getattr(o.product, "value", o.product),
    }


def l2_exact(limits: PositionLimits, python: dict[str, Any], used: Any, total: Any, reduction: bool) -> Any:
    if not (python["passed"] or python["reason"].startswith("Margin usage")) or reduction:
        return None
    u, t = exact(used), exact(total)
    if u is None or t is None or t <= 0:
        return None
    margin = ratio_pct(u, t)
    limit = exact(limits.max_margin_pct)
    assert limit is not None
    if margin >= limit:
        return {
            "passed": False,
            "layer": "L2_POSITION",
            "reason": f"Margin usage {one_place(margin)}% exceeds limit of {limits.max_margin_pct}%",
        }
    return {"passed": True, "layer": "L2_POSITION", "reason": ""}


def record_positions() -> None:
    cases: list[dict[str, Any]] = []

    def case(
        name: str,
        positions: list[Position],
        used: Any = 0.0,
        total: Any = 0.0,
        o: Order | None = None,
        *,
        max_positions: int = 5,
        max_margin_pct: float = 60.0,
    ) -> None:
        limits = PositionLimits(max_positions, max_margin_pct)
        python = result(limits.validate(positions, used, total, order=o))
        active = [p for p in positions if PositionLimits._qty(p.quantity) != 0]
        reduction = PositionLimits._is_strict_reduction(o, active)
        entry: dict[str, Any] = {
            "name": name,
            "limits": {"max_positions": limits.max_positions, "max_margin_pct": limits.max_margin_pct},
            "positions": [position_fields(p) for p in positions],
            "used_margin": used,
            "total_balance": total,
            "order": None if o is None else full_order_fields(o),
            "strict_reduction": PositionLimits._is_strict_reduction(o, positions),
            "result": python,
        }
        if python["passed"] or python["reason"].startswith("Margin usage"):
            expected = l2_exact(limits, python, used, total, reduction)
            if expected is not None and expected != python:
                entry["register"] = REGISTER
                entry["rust"] = expected
        cases.append(entry)

    five = [pos(f"S{i}", "10") for i in range(5)]
    four = five[:4]
    case("no positions", [])
    case("four open", four)
    case("five open: at the limit", five)
    case("six open", [*five, pos("S5", "-3")])
    case("zero quantities are not open", [*four, pos("Z1", "0"), pos("Z2", "0.0"), pos("Z3", "-0")])
    case(
        "unreadable quantities are not open",
        [*four, pos("U1", "abc"), pos("U2", "inf"), pos("U3", "nan"), pos("U4", "")],
    )
    case("fractional quantities truncate", [*four, pos("F1", "0.9"), pos("F2", "-0.5"), pos("F3", "1.5")])
    case("at the limit, selling part of a long passes", five, o=order(symbol="S0", action="SELL", quantity="4"))
    case("at the limit, selling all of a long passes", five, o=order(symbol="S0", action="SELL", quantity="10"))
    case("at the limit, selling more than the long", five, o=order(symbol="S0", action="SELL", quantity="11"))
    case("at the limit, buying more of a long", five, o=order(symbol="S0", action="BUY", quantity="1"))
    case("at the limit, a new symbol", five, o=order(symbol="NEW", action="SELL", quantity="1"))
    case(
        "at the limit, buying back a short",
        [*four, pos("SH", "-20")],
        o=order(symbol="SH", action="BUY", quantity="20"),
    )
    case(
        "at the limit, another product does not reduce",
        five,
        o=order(symbol="S0", action="SELL", quantity="1", product="NRML"),
    )
    case(
        "at the limit, another exchange does not reduce",
        five,
        o=order(symbol="S0", action="SELL", quantity="1", exchange="BSE"),
    )
    case(
        "codes compare stripped and upper-cased",
        [*four, pos(" s0 ", "10", exchange="nse ", product=" mis")],
        o=order(symbol="S0", action="SELL", quantity="3"),
    )
    case(
        "net over several rows of one contract",
        [*four, pos("NET", "10"), pos("NET", "-4")],
        o=order(symbol="NET", action="SELL", quantity="6"),
    )
    case(
        "net over several rows, more than the net",
        [*four, pos("NET", "10"), pos("NET", "-4")],
        o=order(symbol="NET", action="SELL", quantity="7"),
    )
    case(
        "an order quantity that does not read",
        five,
        o=order(symbol="S0", action="SELL", quantity="x"),
    )
    case("margin under the limit", [], 50_000.0, 100_000.0)
    case("margin exactly at the limit", [], 60_000.0, 100_000.0)
    case("margin over the limit", [], 75_123.45, 100_000.0)
    case("margin with no balance is not checked", [], 90_000.0, 0.0)
    case("margin with a negative balance is not checked", [], 90_000.0, -1.0)
    case("negative margin", [], -10.0, 100.0)
    case(
        "margin at the limit, a reduction passes",
        four,
        70_000.0,
        100_000.0,
        order(symbol="S1", action="SELL", quantity="10"),
    )
    case("margin at the limit, an increase", four, 70_000.0, 100_000.0, order(symbol="S1", action="BUY", quantity="10"))
    case("no positions allowed", [], max_positions=0)
    case("no margin allowed", [], 0.0, 100.0, max_margin_pct=0.0)
    case("a fractional margin limit", [], 33.33, 100.0, max_margin_pct=33.33)
    case("float lands under the margin limit", [], 57.0, 100.0, max_margin_pct=57.0)
    case("float lands over: no difference", [], 7.0, 100.0, max_margin_pct=7.0)
    case("margin of a third", [], 1.0, 3.0, max_margin_pct=33.0)
    case("custom position limit", [pos("A", "1"), pos("B", "1")], max_positions=2)
    write("positions.json", {"cases": cases})


# ---------------------------------------------------------------------------
# L3: Greeks limits
# ---------------------------------------------------------------------------


def record_portfolio() -> None:
    cases: list[dict[str, Any]] = []
    for delta, vega, max_delta, max_vega in (
        (0.0, 0.0, 500.0, 10_000.0),
        (500.0, 0.0, 500.0, 10_000.0),
        (-500.0, 0.0, 500.0, 10_000.0),
        (500.04, 0.0, 500.0, 10_000.0),
        (-512.36, 0.0, 500.0, 10_000.0),
        (0.0, 10_000.0, 500.0, 10_000.0),
        (0.0, 10_000.01, 500.0, 10_000.0),
        (0.0, -25_000.55, 500.0, 10_000.0),
        (600.0, 20_000.0, 500.0, 10_000.0),
        (0.04, 0.0, 0.0, 0.0),
        (-0.04, 0.0, 0.0, 0.0),
        (0.0, 0.05, 0.0, 0.0),
        (0.25, 0.0, 0.0, 0.0),
        (0.35, 0.0, 0.0, 10.0),
        (123.45, 1.0, 100.5, 10.0),
        (99.0, 12.75, 100.5, 10.0),
        (1e6, 0.0, 500.0, 10_000.0),
    ):
        risk = PortfolioRisk(max_delta, max_vega)
        cases.append(
            {
                "net_delta": delta,
                "net_vega": vega,
                "limits": {"max_net_delta": max_delta, "max_net_vega": max_vega},
                "result": result(risk.validate(delta, vega)),
            }
        )
    risk = PortfolioRisk()
    nan_case = result(risk.validate(math.nan, math.nan))
    write(
        "portfolio.json",
        {
            "cases": cases,
            "nan_passes": nan_case["passed"],
            "defaults": {"max_net_delta": risk.max_net_delta, "max_net_vega": risk.max_net_vega},
        },
    )


# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------


def record_config() -> None:
    base = SafetyConfig().to_mapping()
    cases: list[dict[str, Any]] = []

    def case(name: str, changes: dict[str, Any], *, drop: tuple[str, ...] = ()) -> None:
        mapping = {**base, **changes}
        for key in drop:
            mapping.pop(key, None)
        try:
            outcome: dict[str, Any] = {"config": SafetyConfig.from_mapping(mapping).to_mapping()}
        except ValueError as exc:
            outcome = raised(exc)
        cases.append({"name": name, "mapping": mapping, "outcome": outcome})

    case("defaults", {})
    case("missing one", {}, drop=("max_positions",))
    case("missing two", {}, drop=("pnl_kill_pct", "check_market_hours"))
    case("unknown one", {"max_orders": 3})
    case("missing and unknown", {"extra": 1, "another": 2}, drop=("qty_limits",))
    case("ints read as floats", {"price_deviation_pct": 7, "max_net_delta": 250, "pnl_pause_pct": 2, "pnl_kill_pct": 9})
    case("price band as text", {"price_deviation_pct": "5"})
    case("price band as a boolean", {"price_deviation_pct": True})
    case("price band as null", {"price_deviation_pct": None})
    case("price band negative", {"price_deviation_pct": -0.5})
    case("price band zero", {"price_deviation_pct": 0})
    case("price band 100", {"price_deviation_pct": 100})
    case("price band over 100", {"price_deviation_pct": 100.5})
    case("max positions as a float", {"max_positions": 5.0})
    case("max positions as a boolean", {"max_positions": True})
    case("max positions negative", {"max_positions": -1})
    case("max positions zero", {"max_positions": 0})
    case("margin over 100", {"max_margin_pct": 101})
    case("margin as text", {"max_margin_pct": "60"})
    case("delta negative", {"max_net_delta": -1.0})
    case("vega zero", {"max_net_vega": 0})
    case("vega huge", {"max_net_vega": 1e300})
    case("pause zero", {"pnl_pause_pct": 0})
    case("hard stop equal to pause", {"pnl_pause_pct": 5.0, "pnl_kill_pct": 5.0})
    case("hard stop under pause", {"pnl_pause_pct": 5.0, "pnl_kill_pct": 4.0})
    case("pause negative", {"pnl_pause_pct": -1.0})
    case("market hours as a number", {"check_market_hours": 1})
    case("market hours off", {"check_market_hours": False})
    case("quantity limits empty", {"qty_limits": {}})
    case("quantity limits a list", {"qty_limits": [["NSE", 10]]})
    case("quantity limits normalised", {"qty_limits": {" nse ": 10, "mcx": 5}})
    case("quantity limit for a blank exchange", {"qty_limits": {"  ": 10}})
    case("quantity limit zero", {"qty_limits": {"NSE": 0}})
    case("quantity limit as a float", {"qty_limits": {"NSE": 10.0}})
    case("quantity limit as a boolean", {"qty_limits": {"NSE": True}})
    case("quantity limit negative after a good one", {"qty_limits": {"NSE": 10, "bse": -1}})
    case("first failure wins", {"price_deviation_pct": 200, "max_positions": -1})
    write("config.json", {"cases": cases})


# ---------------------------------------------------------------------------
# The composite check
# ---------------------------------------------------------------------------


def record_check_order() -> None:
    cases: list[dict[str, Any]] = []

    def case(
        name: str,
        o: Order,
        *,
        kill: str | None = None,
        ltp: Any = None,
        positions: list[Position] | None = None,
        used: float = 0.0,
        total: float = 0.0,
        delta: float = 0.0,
        vega: float = 0.0,
        pnl: Any = 0.0,
        capital: Any = 100_000.0,
        at: datetime = MONDAY,
        expiry_calendar: tuple[date, ...] | None = None,
        config: dict[str, Any] | None = None,
    ) -> None:
        mapping = {**SafetyConfig().to_mapping(), **(config or {})}
        system = SafetySystem(SafetyConfig.from_mapping(mapping))
        if kill is not None:
            system.l5_kill.activate(kill)
        try:
            python: Any = [
                result(r)
                for r in system.check_order(
                    o,
                    selector="dhan:main",
                    ltp=ltp,
                    positions=positions,
                    used_margin=used,
                    total_balance=total,
                    net_delta=delta,
                    net_vega=vega,
                    daily_pnl=pnl,
                    starting_capital=capital,
                    at=at,
                    expiry_calendar=expiry_calendar,
                    market_calendar=Scheduler([]),
                )
            ]
        except Exception as exc:  # noqa: BLE001 - recorded
            python = raised(exc)
        state = system.l4_pnl.state("dhan:main", at=at)
        cases.append(
            {
                "name": name,
                "config": mapping,
                "kill": kill,
                "order": full_order_fields(o),
                "ltp": ltp,
                "positions": [position_fields(p) for p in positions or []],
                "used_margin": used,
                "total_balance": total,
                "net_delta": delta,
                "net_vega": vega,
                "daily_pnl": as_float(pnl),
                "starting_capital": as_float(capital),
                "at": at.isoformat(),
                "expiry_calendar": None if expiry_calendar is None else [d.isoformat() for d in expiry_calendar],
                "results": python,
                "l4_state": None
                if state is None
                else {"capital": state.opening_risk_capital, "paused": state.paused, "killed": state.killed},
            }
        )

    five = [pos(f"S{i}", "10") for i in range(5)]
    option = "NIFTY29DEC2624500CE"
    case("every layer passes", order(), ltp=2450.0, total=100_000.0, used=10_000.0)
    case("kill switch stops at L5", order(), kill="manual stop")
    case("kill switch with an empty reason", order(), kill="")
    case("daily pause stops at L4", order(), pnl=-3500.0)
    case("daily hard stop stops at L4", order(), pnl=-20_000.0)
    case("daily P&L unavailable", order(), pnl=math.nan)
    case("opening capital unavailable", order(), capital=0.0)
    held = [pos("RELIANCE", "100")]
    closing = order(symbol="RELIANCE", action="SELL", quantity="100")
    case("daily pause, an exit passes and the pause latches", closing, pnl=-3500.0, positions=held)
    case("daily hard stop, an exit passes and the stop latches", closing, pnl=-20_000.0, positions=held)
    case("daily P&L unavailable, an exit passes", closing, pnl=math.nan, positions=held)
    case(
        "daily pause, selling more than is held stops at L4",
        order(symbol="RELIANCE", action="SELL", quantity="101"),
        pnl=-3500.0,
        positions=held,
    )
    case("L1 refuses the exchange", order(exchange="NSE_INDEX"))
    case("L1 refuses the band", order(price="2700"), ltp=2450.0)
    case("L1 raises on the quantity", order(quantity="ten"))
    case("L1 market closed", order(exchange="MCX", symbol="GOLD"), at=ist(2026, 12, 21, 7, 0))
    case("L2 at max positions", order(), positions=five)
    case("L2 at max positions, a reduction passes", order(symbol="S2", action="SELL", quantity="5"), positions=five)
    case("L2 margin", order(), used=65_000.0, total=100_000.0)
    case("L3 delta", order(), delta=-750.0)
    case("L3 vega", order(), vega=10_500.0)
    case("L3 delta, an exit passes", closing, delta=-750.0, positions=held)
    case("L3 vega, an exit passes", closing, vega=10_500.0, positions=held)
    case(
        "an exit is not blocked by an unconfirmed expiry",
        order(
            exchange="NFO", symbol=option, action="SELL", pricetype="MARKET", price="0", quantity="75", product="NRML"
        ),
        positions=[pos(option, "150", exchange="NFO", product="NRML")],
        expiry_calendar=(date(2027, 1, 5),),
    )
    case(
        "an increase is blocked by an unconfirmed expiry",
        order(
            exchange="NFO", symbol=option, action="BUY", pricetype="MARKET", price="0", quantity="75", product="NRML"
        ),
        positions=[pos(option, "150", exchange="NFO", product="NRML")],
        expiry_calendar=(date(2027, 1, 5),),
    )
    case("custom limits", order(quantity="200"), config={"qty_limits": {"NSE": 100}})
    case("market hours off", order(), at=ist(2026, 12, 27, 11, 0), config={"check_market_hours": False})
    case("L4 refuses before L1 would", order(exchange="CRYPTO"), pnl=-5000.0)
    case("L5 refuses before L4 would", order(), kill="stop", pnl=-50_000.0)
    write("check_order.json", {"cases": cases})


def main() -> None:
    logging.disable(logging.CRITICAL)
    record_kill_switch()
    record_daily_pnl()
    record_order()
    record_positions()
    record_portfolio()
    record_config()
    record_check_order()


if __name__ == "__main__":
    main()
