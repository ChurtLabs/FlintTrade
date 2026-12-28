"""Record golden vectors for flinttrade-core's pre-trade order guards.

``flinttrade_core::safety`` grows the rules that decide whether an order may
go out besides the five layers: the per-second order cap per broker and
exchange (``flinttrade_gateway.rate_limiter``), a broker's published order
budget and modification cap (``flinttrade_core.order_rules.OrderBudget``),
the algo-tag guard (``flinttrade_engine.algo_tag_guard``), the overtrading
guard, the MTM circuit breaker's latch and the intraday block list
(``flinttrade_engine.safety``). This script drives the real Python on
made-up inputs and writes ``crates/core/tests/vectors/safety/``:

    order_rate.json    venues, the rate clamp and sequences of writes
    order_budget.json  budget windows and the modification cap, in sequences
    algo_tag.json      the one-second algo-order window and the algo id relay
    overtrading.json   cooldown, daily count, loss-streak pause and the hold
                       warning, in sequences on an IST clock
    mtm.json           the breach test, the selector rule and latch sequences
                       with a stand-in emergency journal
    intraday.json      the MIS block list

Monotonic clocks are recorded as the floats Python was given; Rust reads
their shortest text as an exact decimal. Every sentence Python printed is
recorded as printed. Where Python's float answer and the exact answer differ
the vector carries the register entry ``safety-exact-ratio`` and the exact
answer under ``rust``.

The recorder only reads Python and may be run again at any time::

    python scripts/record_core_vectors/safety_guards.py
"""

from __future__ import annotations

import asyncio
import json
import logging
from datetime import date, datetime, timedelta, timezone
from decimal import ROUND_HALF_EVEN, Decimal, localcontext
from pathlib import Path
from typing import Any

import flinttrade_engine.safety as safety_module
from flinttrade_core.order_rules import OrderBudget
from flinttrade_engine.algo_tag_guard import AlgoTagConfig, AlgoTagGuard
from flinttrade_engine.emergency_intents import EmergencyIntentConflict
from flinttrade_engine.safety import (
    IntradayAllowList,
    MTMCircuitBreaker,
    MTMCircuitBreakerConfig,
    OvertradingConfig,
    OvertradingGuard,
)
from flinttrade_gateway.rate_limiter import BrokerRateLimiter, cap_order_rate, order_venue

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "safety"
IST = timezone(timedelta(hours=5, minutes=30))
REGISTER = "safety-exact-ratio"


def write(name: str, value: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, indent=None, separators=(",", ":"), allow_nan=False)
    (OUT / name).write_text(text + "\n", encoding="utf-8")
    print(f"wrote {name}")


def raised(exc: BaseException) -> dict[str, Any]:
    return {"raises": type(exc).__name__, "message": str(exc)}


def ist(*parts: int) -> datetime:
    return datetime(*parts, tzinfo=IST)


# ---------------------------------------------------------------------------
# The per-second order cap
# ---------------------------------------------------------------------------


def record_order_rate() -> None:
    venues = [
        None,
        "",
        "   ",
        "NSE",
        "nse",
        " nfo ",
        "CDS",
        "BSE",
        "BFO",
        "bcd",
        "MCX",
        "NCDEX",
        "CRYPTO",
        "nse_index",
        "\x1cNSE\x1f",
        "\u00a0bfo",
    ]
    venue_cases = [{"exchange": e, "venue": order_venue(e)} for e in venues]
    rates = [10.0, 9.5, 0.5, 1.0, 10.000001, 11.0, 0.0, -1.0, 1e-9, 0.1, 3.0, 25.0]
    cap_cases = [{"rate": r, "capped": cap_order_rate(r)} for r in rates]

    sequences: list[dict[str, Any]] = []

    def sequence(name: str, limits: dict[str, float | None], steps: list[dict[str, Any]]) -> None:
        clock = [0.0]
        limiter = BrokerRateLimiter(
            {b: ({} if r is None else {"order": r}) for b, r in limits.items()},
            clock=lambda: clock[0],
        )
        recorded = []
        for step in steps:
            clock[0] = step["now"]
            out: dict[str, Any]
            if step["op"] == "admit":
                try:
                    limiter.admit_order(
                        step["broker"], exchange=step.get("exchange"), action=step.get("action", "place")
                    )
                    out = {"admitted": True}
                except Exception as exc:  # noqa: BLE001 - recorded
                    out = raised(exc)
            elif step["op"] == "override":
                limiter.apply_override(step["broker"], order=step["order"])
                out = {"limit": limiter.snapshot()[step["broker"]]["order"]}
            elif step["op"] == "clear":
                limiter.clear()
                out = {}
            else:
                raise AssertionError(step)
            recorded.append({**step, **out})
        sequences.append({"name": name, "limits": limits, "steps": recorded})

    def admits(broker: str, exchange: str | None, times: list[float], action: str = "place") -> list[dict[str, Any]]:
        return [{"op": "admit", "broker": broker, "exchange": exchange, "now": t, "action": action} for t in times]

    sequence("ten in a second then the eleventh refused", {"dhan": 10.0}, admits("dhan", "NSE", [0.0] * 11))
    sequence(
        "a token comes back after a tenth of a second",
        {"dhan": 10.0},
        admits("dhan", "NSE", [0.0] * 11) + admits("dhan", "NSE", [0.05, 0.1, 0.1]),
    )
    sequence(
        "NSE and BSE have their own budgets",
        {"dhan": 10.0},
        admits("dhan", "NSE", [0.0] * 10)
        + admits("dhan", "BSE", [0.0] * 10)
        + admits("dhan", "NFO", [0.0])
        + admits("dhan", "bcd", [0.0]),
    )
    sequence(
        "an unknown exchange spends from NSE and BSE",
        {"dhan": 10.0},
        admits("dhan", None, [0.0] * 3)
        + admits("dhan", "BSE", [0.0] * 7)
        + admits("dhan", "", [0.0])
        + admits("dhan", "NSE", [0.0] * 7)
        + admits("dhan", "  ", [0.0]),
    )
    sequence(
        "a broker with no limits gets ten",
        {},
        admits("kotakneo", "NSE", [1.0] * 11),
    )
    sequence(
        "a broker with only data limits gets ten",
        {"groww": None},
        admits("groww", "MCX", [2.0] * 11),
    )
    sequence(
        "a lower rate is kept",
        {"upstox": 2.0},
        admits("upstox", "NSE", [0.0, 0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0]),
    )
    sequence(
        "a fractional rate still allows one",
        {"zerodha": 0.5},
        admits("zerodha", "NSE", [0.0, 0.0, 1.0, 1.999, 2.0, 2.0, 3.9999999995]),
    )
    sequence(
        "a higher rate is clamped",
        {"dhan": 50.0},
        admits("dhan", "NSE", [0.0] * 11),
    )
    sequence(
        "zero and negative rates are clamped",
        {"a": 0.0, "b": -5.0},
        admits("a", "NSE", [0.0] * 11) + admits("b", "BSE", [0.0] * 11),
    )
    sequence(
        "the refusal names the action",
        {"dhan": 1.0},
        admits("dhan", "NSE", [0.0])
        + admits("dhan", "NSE", [0.0], "modify")
        + admits("dhan", "NSE", [0.0], "cancel")
        + admits("dhan", "NSE", [0.0], "amend"),
    )
    sequence(
        "float refill lands on a whole token",
        {"dhan": 10.0},
        admits("dhan", "NSE", [0.0] * 10)
        + admits("dhan", "NSE", [0.1, 0.2, 0.30000000000000004, 0.3, 0.7, 0.7, 0.7, 0.7, 0.7]),
    )
    sequence(
        "a clock that steps back drains tokens",
        {"dhan": 10.0},
        admits("dhan", "NSE", [5.0] * 5) + admits("dhan", "NSE", [4.0, 4.5, 4.6]),
    )
    sequence(
        "an override lowers the rate and keeps the spent credit",
        {"dhan": 10.0},
        admits("dhan", "NSE", [0.0] * 8)
        + [{"op": "override", "broker": "dhan", "order": 1.0, "now": 0.0}]
        + admits("dhan", "NSE", [0.0, 0.0, 0.5, 1.0, 1.0]),
    )
    sequence(
        "an override cannot raise or switch off the cap",
        {"dhan": 2.0},
        [{"op": "override", "broker": "dhan", "order": 100.0, "now": 0.0}]
        + admits("dhan", "NSE", [0.0] * 11)
        + [{"op": "override", "broker": "dhan", "order": 0.0, "now": 0.0}]
        + admits("dhan", "NSE", [0.0])
        + [{"op": "override", "broker": "new", "order": 3.0, "now": 0.0}]
        + admits("new", "NSE", [0.0] * 4),
    )
    sequence(
        "an override refills at the old rate first",
        {"dhan": 10.0},
        admits("dhan", "NSE", [0.0] * 10)
        + [{"op": "override", "broker": "dhan", "order": 5.0, "now": 0.5}]
        + admits("dhan", "NSE", [0.5] * 6),
    )
    sequence(
        "clear starts every bucket full",
        {"dhan": 10.0},
        admits("dhan", "NSE", [0.0] * 11) + [{"op": "clear", "now": 0.0}] + admits("dhan", "NSE", [0.0]),
    )
    write("order_rate.json", {"venues": venue_cases, "caps": cap_cases, "sequences": sequences})


# ---------------------------------------------------------------------------
# A broker's order budget and modification cap
# ---------------------------------------------------------------------------


def record_order_budget() -> None:
    sequences: list[dict[str, Any]] = []

    def sequence(name: str, steps: list[dict[str, Any]]) -> None:
        budget = OrderBudget()
        recorded = []
        for step in steps:
            on = date.fromisoformat(step.get("on", "2026-12-21"))
            if step["op"] == "run":
                # A long run of writes spaced evenly, every one admitted; the
                # stamps are start + i * step, which Rust works out exactly.
                for i in range(step["count"]):
                    found = budget.check_and_record(step["broker"], now=step["start"] + i * step["step"], on=on)
                    assert found is None, (step, i)
                out: dict[str, Any] = {}
            elif step["op"] == "check":
                found = budget.check_and_record(
                    step["broker"],
                    now=step["now"],
                    on=on,
                    modify_order_id=step.get("modify"),
                    broker_name=step.get("broker_name", ""),
                )
                out = {
                    "result": None
                    if found is None
                    else {
                        "level": found.level,
                        "source": found.source,
                        "rule_id": found.rule_id,
                        "message": found.message,
                    }
                }
            else:
                budget.record(step["broker"], now=step["now"], on=on)
                out = {}
            recorded.append({**step, **out})
        sequences.append({"name": name, "steps": recorded})

    def checks(broker: str, times: list[float], **extra: Any) -> list[dict[str, Any]]:
        return [{"op": "check", "broker": broker, "now": t, **extra} for t in times]

    sequence("ten a second, the eleventh refused", checks("dhan", [0.0] * 11))
    sequence("the refusal waits out the second", checks("dhan", [0.0] * 10 + [0.25, 0.999, 1.0]))
    sequence("a refused write is not counted", checks("dhan", [0.0] * 10 + [0.5] * 3 + [1.0] * 10 + [1.5]))

    def run(start: float, step: float, count: int) -> list[dict[str, Any]]:
        return [{"op": "run", "broker": "dhan", "start": start, "step": step, "count": count}]

    sequence("the minute window", run(0.0, 0.125, 250) + checks("dhan", [40.0, 59.5, 60.0, 60.0]))
    sequence("the hour window", run(0.0, 3.5, 1000) + checks("dhan", [3500.0, 3599.9, 3600.0, 3600.0]))
    sequence("the day window", run(0.0, 12.0, 7000) + checks("dhan", [84000.0, 86399.5, 86400.0]))
    sequence(
        "the broker key is stripped and lower-cased",
        checks(" DHAN ", [0.0] * 5) + checks("Dhan", [0.0] * 5) + checks("dhan", [0.0], broker_name="Dhan HQ"),
    )
    sequence("a broker without a budget is never refused", checks("kotakneo", [0.0] * 15) + checks("", [0.0] * 12))
    sequence("before the rows came into force", checks("dhan", [0.0] * 12, on="2026-03-31"))
    sequence(
        "the modification cap",
        checks("dhan", [float(i) for i in range(26)], modify="A1")
        + checks("dhan", [30.0], modify="B2")
        + checks("dhan", [31.0]),
    )
    sequence(
        "every broker stops at twenty-five changes",
        checks("upstox", [float(i) for i in range(26)], modify="A1")
        + checks("kotakneo", [float(i) for i in range(26)], modify="A1"),
    )
    sequence(
        "Upstox's minute window",
        [{"op": "run", "broker": "upstox", "start": 0.0, "step": 0.105, "count": 500}]
        + checks("upstox", [55.0, 59.9, 60.0]),
    )
    sequence(
        "Upstox's thirty-minute window",
        [{"op": "run", "broker": "upstox", "start": 0.0, "step": 0.75, "count": 2000}]
        + checks("upstox", [1500.0, 1799.5, 1800.0, 1800.0]),
    )
    sequence(
        "the modification cap counts each order",
        checks("dhan", [0.0, 1.0, 2.0], modify="X") + checks("dhan", [3.0, 4.0], modify="Y"),
    )
    sequence(
        "a modify refused by the window is not counted against the cap",
        checks("dhan", [0.0] * 10) + checks("dhan", [0.5], modify="Z") + checks("dhan", [2.0], modify="Z"),
    )
    sequence(
        "a recorded cancel counts but is never refused",
        [{"op": "record", "broker": "dhan", "now": 0.0} for _ in range(12)]
        + checks("dhan", [0.5, 1.0])
        + [{"op": "record", "broker": "kotakneo", "now": 1.0}],
    )
    sequence("float stamps near the edge", checks("dhan", [0.1 * i for i in range(10)] + [0.9999999999, 1.0, 1.1]))
    write("order_budget.json", {"sequences": sequences})


# ---------------------------------------------------------------------------
# The algo-tag guard
# ---------------------------------------------------------------------------


def record_algo_tag() -> None:
    sequences: list[dict[str, Any]] = []

    def sequence(name: str, configs: dict[str, tuple[str, int]], steps: list[dict[str, Any]]) -> None:
        clock = [0.0]
        guard = AlgoTagGuard({b: AlgoTagConfig(a, m) for b, (a, m) in configs.items()}, clock=lambda: clock[0])
        recorded = []
        for step in steps:
            clock[0] = step.get("now", clock[0])
            if step["op"] == "tag":
                try:
                    out: dict[str, Any] = {"algo_id": guard.tag_order(step["broker"], step["exchange"])}
                except Exception as exc:  # noqa: BLE001 - recorded
                    out = raised(exc)
            elif step["op"] == "usage":
                out = {"usage": guard.usage(step["broker"], step["exchange"])}
            else:
                out = {"algo_id": guard.algo_id_for(step["broker"])}
            recorded.append({**step, **out})
        sequences.append(
            {
                "name": name,
                "configs": {b: {"algo_id": a, "max_orders_per_sec": m} for b, (a, m) in configs.items()},
                "steps": recorded,
            }
        )

    def tags(broker: str, exchange: str, times: list[float]) -> list[dict[str, Any]]:
        return [{"op": "tag", "broker": broker, "exchange": exchange, "now": t} for t in times]

    cfg = {"dhan": ("ALGO-77", 3)}
    sequence("three a second then refused", cfg, tags("dhan", "NSE", [0.0, 0.0, 0.0, 0.0]))
    sequence(
        "the window is under one second",
        cfg,
        tags("dhan", "NSE", [0.0, 0.3, 0.6, 0.9999, 1.0, 1.0, 1.29, 1.3]),
    )
    sequence(
        "each exchange has its own window",
        cfg,
        tags("dhan", "NSE", [0.0] * 3) + tags("dhan", "BSE", [0.0] * 4) + tags("dhan", "nse", [0.0]),
    )
    sequence("an unconfigured broker is refused", cfg, tags("kotakneo", "NSE", [0.0]) + tags("DHAN", "NSE", [0.0]))
    sequence("a zero ceiling refuses every order", {"z": ("Z", 0)}, tags("z", "NSE", [0.0]))
    sequence("a negative ceiling refuses every order", {"z": ("Z", -2)}, tags("z", "NSE", [5.0]))
    sequence(
        "usage counts the current window",
        cfg,
        tags("dhan", "NSE", [0.0, 0.5])
        + [
            {"op": "usage", "broker": "dhan", "exchange": "NSE", "now": 0.7},
            {"op": "usage", "broker": "dhan", "exchange": "NSE", "now": 1.2},
            {"op": "usage", "broker": "dhan", "exchange": "NSE", "now": 1.5},
            {"op": "usage", "broker": "kotakneo", "exchange": "BSE", "now": 1.5},
        ],
    )
    sequence(
        "the algo id relay",
        {"dhan": ("ALGO-77", 10), "upstox": ("", 5)},
        [{"op": "id", "broker": "dhan"}, {"op": "id", "broker": "upstox"}, {"op": "id", "broker": "groww"}]
        + tags("upstox", "NFO", [0.0]),
    )
    sequence("float stamps near the edge", cfg, tags("dhan", "NSE", [0.1, 0.2, 0.3, 1.1, 1.2, 1.3000000000000003]))
    sequence("a clock that steps back", cfg, tags("dhan", "NSE", [5.0, 5.0, 5.0, 4.5, 3.9]))
    write("algo_tag.json", {"sequences": sequences})


# ---------------------------------------------------------------------------
# The overtrading guard
# ---------------------------------------------------------------------------


class _Now:
    value: datetime = ist(2026, 12, 21, 11, 0)


class _FrozenDatetime(datetime):
    @classmethod
    def now(cls, tz: Any = None) -> datetime:  # noqa: ARG003 - the guard asks for IST
        return _Now.value


def one_place(value: Decimal) -> str:
    return str(value.quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN))


def record_overtrading() -> None:
    sequences: list[dict[str, Any]] = []
    real = safety_module.datetime

    def sequence(name: str, config: dict[str, Any], steps: list[dict[str, Any]]) -> None:
        guard = OvertradingGuard(OvertradingConfig(**config))
        recorded = []
        for step in steps:
            at = datetime.fromisoformat(step["at"]) if "at" in step else None
            if at is not None:
                _Now.value = at
            op = step["op"]
            out: dict[str, Any] = {}
            if op == "can_trade":
                ok, reason = guard.can_trade(step["symbol"], at=at)
                out = {"allowed": ok, "reason": reason}
            elif op == "record_order":
                guard.record_order(step["symbol"], at=at)
            elif op == "result":
                guard.record_trade_result(step["symbol"], pnl=step["pnl"])
            elif op == "hold":
                over, message = guard.check_hold_duration(step["symbol"], datetime.fromisoformat(step["opened"]), at=at)
                out = {"over": over, "message": message}
                if over:
                    hours = Decimal(int((at - datetime.fromisoformat(step["opened"])) / timedelta(microseconds=1)))
                    with localcontext() as ctx:
                        ctx.prec = 60
                        hours = hours / Decimal(3_600_000_000)
                    exact_text = one_place(hours)
                    float_text = f"{(at - datetime.fromisoformat(step['opened'])).total_seconds() / 3600.0:.1f}"
                    if exact_text != float_text:
                        out["register"] = REGISTER
                        out["rust"] = {"hours": exact_text}
            elif op == "reset_daily":
                guard.reset_daily()
            elif op == "paused":
                out = {"paused": guard.is_paused}
            else:
                raise AssertionError(step)
            out["losses"] = guard.consecutive_losses
            recorded.append({**step, **out})
        sequences.append({"name": name, "config": config, "steps": recorded})

    def iso(*parts: int) -> str:
        return ist(*parts).isoformat()

    sym = "NIFTY29DEC26FUT"
    safety_module.datetime = _FrozenDatetime
    try:
        sequence(
            "cooldown between orders for one symbol",
            {},
            [
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 0)},
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 0, 500000)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 59, 999999)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 1, 0)},
                {"op": "can_trade", "symbol": "BANKNIFTY29DEC26FUT", "at": iso(2026, 12, 21, 10, 0, 1)},
                {"op": "can_trade", "symbol": sym.lower(), "at": iso(2026, 12, 21, 10, 0, 1)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 9, 59, 30)},
            ],
        )
        sequence(
            "daily count per symbol",
            {"cooldown_seconds": 0, "daily_trade_limit_per_symbol": 3},
            [
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 1)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 2)},
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 2)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 3)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 23, 59, 59)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 22, 0, 0)},
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 22, 0, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 22, 0, 1)},
            ],
        )
        sequence(
            "the day turns on the IST date",
            {"cooldown_seconds": 0, "daily_trade_limit_per_symbol": 1},
            [
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 23, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 23, 59)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 22, 0, 30)},
            ],
        )
        sequence(
            "a zero daily limit is unlimited",
            {"cooldown_seconds": 0, "daily_trade_limit_per_symbol": 0},
            [{"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, i)} for i in range(12)]
            + [{"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 30)}],
        )
        sequence(
            "a negative daily limit is unlimited",
            {"cooldown_seconds": 0, "daily_trade_limit_per_symbol": -1},
            [
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 1)},
            ],
        )
        sequence(
            "reset_daily clears the counts but not the cooldown",
            {"cooldown_seconds": 60, "daily_trade_limit_per_symbol": 1},
            [
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 5)},
                {"op": "reset_daily"},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 5)},
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 5)},
                {"op": "reset_daily"},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 5, 30)},
            ],
        )
        sequence(
            "a loss streak pauses every symbol",
            {},
            [
                {"op": "result", "symbol": sym, "pnl": -800.0, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "result", "symbol": "X", "pnl": -0.01, "at": iso(2026, 12, 21, 10, 1)},
                {"op": "paused", "at": iso(2026, 12, 21, 10, 1)},
                {"op": "result", "symbol": sym, "pnl": -1.0, "at": iso(2026, 12, 21, 10, 2)},
                {"op": "paused", "at": iso(2026, 12, 21, 10, 2)},
                {"op": "can_trade", "symbol": "ANY", "at": iso(2026, 12, 21, 10, 2)},
                {"op": "can_trade", "symbol": "ANY", "at": iso(2026, 12, 21, 10, 6, 59, 999999)},
                {"op": "can_trade", "symbol": "ANY", "at": iso(2026, 12, 21, 10, 7)},
                {"op": "paused", "at": iso(2026, 12, 21, 10, 7)},
                {"op": "result", "symbol": sym, "pnl": -5.0, "at": iso(2026, 12, 21, 10, 8)},
                {"op": "can_trade", "symbol": "ANY", "at": iso(2026, 12, 21, 10, 8, 0, 1)},
                {"op": "result", "symbol": sym, "pnl": 0.0, "at": iso(2026, 12, 21, 10, 9)},
                {"op": "can_trade", "symbol": "ANY", "at": iso(2026, 12, 21, 10, 9)},
                {"op": "result", "symbol": sym, "pnl": -5.0, "at": iso(2026, 12, 21, 10, 14)},
            ],
        )
        sequence(
            "a pause hides the cooldown and the count",
            {"max_consecutive_losses": 1, "loss_pause_seconds": 30, "daily_trade_limit_per_symbol": 1},
            [
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "result", "symbol": sym, "pnl": -1.0, "at": iso(2026, 12, 21, 10, 0, 10)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 20)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 40)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 1, 1)},
            ],
        )
        sequence(
            "zero losses allowed pauses on the first loss",
            {"max_consecutive_losses": 0, "loss_pause_seconds": 0},
            [
                {"op": "result", "symbol": sym, "pnl": 10.0, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "paused", "at": iso(2026, 12, 21, 10, 0)},
                {"op": "result", "symbol": sym, "pnl": -10.0, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "paused", "at": iso(2026, 12, 21, 10, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0)},
            ],
        )
        sequence(
            "a tiny loss counts",
            {"max_consecutive_losses": 2},
            [
                {"op": "result", "symbol": sym, "pnl": -1e-12, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "result", "symbol": sym, "pnl": -0.0, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "result", "symbol": sym, "pnl": -1e-12, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "result", "symbol": sym, "pnl": -2e-12, "at": iso(2026, 12, 21, 10, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 1)},
            ],
        )
        opened = iso(2026, 12, 21, 9, 30)
        holds = [
            ("under the limit", iso(2026, 12, 21, 15, 0)),
            ("exactly the limit", iso(2026, 12, 21, 15, 30)),
            ("a microsecond over", iso(2026, 12, 21, 15, 30, 0, 1)),
            ("six and a quarter hours", iso(2026, 12, 21, 15, 45)),
            ("six point three five hours", iso(2026, 12, 21, 15, 51)),
            ("six point one five hours", iso(2026, 12, 21, 15, 39)),
            ("overnight", iso(2026, 12, 22, 9, 30)),
            ("opened in the future", iso(2026, 12, 21, 9, 0)),
        ]
        sequence(
            "the hold warning",
            {},
            [{"op": "hold", "symbol": sym, "opened": opened, "at": at, "case": c} for c, at in holds],
        )
        sequence(
            "a fractional hold limit",
            {"max_hold_hours": 0.1},
            [
                {"op": "hold", "symbol": "X", "opened": opened, "at": iso(2026, 12, 21, 9, 36)},
                {"op": "hold", "symbol": "X", "opened": opened, "at": iso(2026, 12, 21, 9, 36, 0, 1)},
                {"op": "hold", "symbol": "X", "opened": opened, "at": iso(2026, 12, 21, 9, 51)},
            ],
        )
        sequence(
            "a cooldown of a fraction of a second left",
            {"cooldown_seconds": 2},
            [
                {"op": "record_order", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 0)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 1, 1)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 0, 1)},
                {"op": "can_trade", "symbol": sym, "at": iso(2026, 12, 21, 10, 0, 2)},
            ],
        )
    finally:
        safety_module.datetime = real
    write("overtrading.json", {"sequences": sequences})


# ---------------------------------------------------------------------------
# The MTM circuit breaker's latch
# ---------------------------------------------------------------------------


class MtmEpisode:
    def __init__(self, selector: str, session_key: str) -> None:
        self.selector = selector
        self.session_key = session_key


class MtmJournal:
    """A durable emergency journal whose answers each step sets."""

    def __init__(self, episodes: list[MtmEpisode]) -> None:
        self.episodes = list(episodes)
        self.unavailable = False
        self.conflict = False
        self.deactivate_fails = False
        self.activate_fails = False
        self.episode_session: str | None = None

    def active_episodes(self, source: str) -> tuple[MtmEpisode, ...]:
        if self.unavailable:
            raise OSError("journal down")
        return tuple(self.episodes) if source == "mtm" else ()

    def blocking_sources(self, selector: str) -> set[str]:
        if self.unavailable:
            raise OSError("journal down")
        return {"mtm"} if any(e.selector == selector for e in self.episodes) else set()

    def deactivate_episode(self, *, expected: MtmEpisode | None) -> None:
        if self.conflict:
            raise EmergencyIntentConflict("unsettled")
        if self.deactivate_fails:
            raise OSError("journal down")
        self.episodes = [e for e in self.episodes if e is not expected]

    def deactivate_episodes(self, *, expected: tuple[MtmEpisode, ...]) -> None:
        if self.deactivate_fails:
            raise OSError("journal down")
        self.episodes = [e for e in self.episodes if e not in expected]

    def activate_episode(self, *, source: str, selector: str, session_key: str, reason_hash: str) -> Any:
        if self.activate_fails:
            raise OSError("journal down")
        for e in self.episodes:
            if e.selector == selector:
                return e, False
        episode = MtmEpisode(selector, self.episode_session or session_key)
        self.episodes.append(episode)
        return episode, True


def record_mtm() -> None:
    limits = [-50_000.0, -30_000.0, 0.0, -0.01]
    pnls = [-49_999.99, -50_000.0, -50_000.01, 0.0, -0.01, 10.0, -30_000.0, -29_999.999999999996, -1e-9]
    breach = []
    for limit in limits:
        for pnl in pnls:
            breach.append({"limit": limit, "pnl": pnl, "breached": not (pnl > limit)})

    selectors = [
        "dhan:main",
        "dhan:",
        ":main",
        "dhan",
        " dhan:main",
        "dhan:main ",
        "dhan :main",
        "dhan:a:b",
        "\x1cdhan:main",
        "d:m",
        "",
    ]
    selector_cases = []
    for sel in selectors:
        try:
            out: dict[str, Any] = {"canonical": MTMCircuitBreaker._canonical_selector(sel)}
        except Exception as exc:  # noqa: BLE001 - recorded
            out = raised(exc)
        selector_cases.append({"selector": sel, **out})
    pairs = [
        ("dhan", "main"),
        ("dhan", " main"),
        ("", "main"),
        ("dhan", ""),
        ("dhan", "a:b"),
        ("a:b", "c"),
        (None, None),
        ("dhan", None),
    ]
    scope_cases = []
    for adapter, account in pairs:
        try:
            out = {"selector": safety_module._emergency_selector_scope(adapter, account)}
        except Exception as exc:  # noqa: BLE001 - recorded
            out = raised(exc)
        scope_cases.append({"adapter": adapter, "account": account, **out})

    sequences: list[dict[str, Any]] = []

    def sequence(name: str, steps: list[dict[str, Any]], *, limit: float = -50_000.0) -> None:
        session = ["2026-12-21"]
        cb = MTMCircuitBreaker(MTMCircuitBreakerConfig(daily_loss_limit=limit), session_key_provider=lambda: session[0])
        journal: MtmJournal | None = None
        held: list[Any] = []
        recorded = []
        for step in steps:
            session[0] = step.get("session", session[0])
            op = step["op"]
            out: dict[str, Any] = {}
            if op == "bind_journal":
                journal = MtmJournal([MtmEpisode(e["selector"], e["session"]) for e in step.get("episodes", [])])
                cb.bind_emergency_journal(journal)
            elif op == "journal":
                assert journal is not None
                for key in ("unavailable", "conflict", "deactivate_fails", "activate_fails", "episode_session"):
                    if key in step:
                        setattr(journal, key, step[key])
                if "episodes" in step:
                    journal.episodes = [MtmEpisode(e["selector"], e["session"]) for e in step["episodes"]]
            elif op == "check":
                try:
                    fired = asyncio.run(
                        cb.check_and_act(step["pnl"], adapter_id=step["adapter"], account_id=step["account"])
                    )
                    out = {"fired": fired}
                except Exception as exc:  # noqa: BLE001 - recorded
                    out = raised(exc)
            elif op == "admit":
                cm = cb.broker_write_admission(step["emergency"], step["selector"])
                try:
                    cm.__enter__()
                    out = {"admitted": True}
                    if step.get("hold"):
                        held.append(cm)
                    else:
                        cm.__exit__(None, None, None)
                except Exception as exc:  # noqa: BLE001 - recorded
                    out = raised(exc)
            elif op == "release":
                for cm in held:
                    cm.__exit__(None, None, None)
                held.clear()
            elif op == "dispatching":
                cb._dispatching_selectors[step["selector"]] = cb._reset_generation
            elif op == "dispatched":
                cb._dispatching_selectors.pop(step["selector"], None)
            elif op == "reset":
                try:
                    cb.reset_daily(timeout=0.0)
                    out = {"reset": True}
                except Exception as exc:  # noqa: BLE001 - recorded
                    out = raised(exc)
            else:
                raise AssertionError(step)
            out["triggered"] = cb.is_triggered
            out["latched"] = {s: cb._triggered_session_keys.get(s) for s in sorted(cb._triggered_selectors)}
            recorded.append({**step, **out})
        for cm in held:
            cm.__exit__(None, None, None)
        sequences.append({"name": name, "limit": limit, "steps": recorded})

    def check(pnl: float, adapter: str = "dhan", account: str = "main", **extra: Any) -> dict[str, Any]:
        return {"op": "check", "pnl": pnl, "adapter": adapter, "account": account, **extra}

    def admit(selector: str = "dhan:main", emergency: bool = False, **extra: Any) -> dict[str, Any]:
        return {"op": "admit", "selector": selector, "emergency": emergency, **extra}

    sequence(
        "a breach latches the account",
        [
            admit(),
            check(-49_999.99),
            admit(),
            check(-50_000.0),
            admit(),
            admit(emergency=True),
            admit("dhan:other"),
            check(10.0),
            admit(),
        ],
    )
    sequence(
        "the latch rolls over at the next session",
        [
            check(-60_000.0),
            admit(),
            admit(session="2026-12-22"),
            check(-60_000.0),
            admit(),
            admit(session="2026-12-21"),
        ],
    )
    sequence(
        "the latch holds while the account is busy",
        [
            check(-60_000.0),
            {"op": "dispatching", "selector": "dhan:main"},
            admit(session="2026-12-22"),
            check(-60_000.0),
            {"op": "dispatched", "selector": "dhan:main"},
            admit(),
            check(-1.0),
            admit(),
        ],
    )
    sequence(
        "a write in flight holds the roll over",
        [
            admit(hold=True),
            check(-60_000.0),
            admit(session="2026-12-22"),
            admit("dhan:other", hold=True),
            check(-1.0),
            {"op": "release"},
            admit(),
        ],
    )
    sequence(
        "a check outside the session rolls over first",
        [check(-60_000.0, session="2026-12-20"), check(-1.0, session="2026-12-21"), admit()],
    )
    sequence(
        "non-canonical selectors are refused",
        [
            admit(" dhan:main"),
            admit("dhan"),
            admit("dhan:main", emergency=True),
            admit(" x", emergency=True),
            check(-60_000.0, adapter=" dhan"),
            check(-60_000.0, account=""),
            admit("dhan:a:b"),
            check(-60_000.0, account="a:b"),
            admit("dhan:a:b"),
        ],
    )
    sequence(
        "reset clears every latch",
        [check(-60_000.0), check(-70_000.0, account="alt"), {"op": "reset"}, admit(), admit("dhan:alt")],
    )
    sequence(
        "reset refuses while a write is in flight",
        [admit(hold=True), check(-60_000.0), {"op": "reset"}, {"op": "release"}, {"op": "reset"}, admit()],
    )
    sequence(
        "a durable episode latches the account",
        [
            {"op": "bind_journal", "episodes": [{"selector": "dhan:main", "session": "2026-12-21"}]},
            admit(),
            admit("dhan:other"),
            {"op": "journal", "episodes": [{"selector": "dhan:other", "session": "2026-12-21"}]},
            admit("dhan:other"),
            admit(),
        ],
    )
    sequence(
        "a prior-session durable episode is let go at bind",
        [
            {
                "op": "bind_journal",
                "episodes": [
                    {"selector": "dhan:main", "session": "2026-12-20"},
                    {"selector": "dhan:alt", "session": "2026-12-21"},
                ],
            },
            admit(),
            admit("dhan:alt"),
        ],
    )
    sequence(
        "a conflicting episode keeps the latch",
        [
            {"op": "bind_journal"},
            check(-60_000.0),
            {"op": "journal", "conflict": True},
            admit(session="2026-12-22"),
            {"op": "journal", "conflict": False},
            admit(),
        ],
    )
    sequence(
        "an unreadable journal refuses the write",
        [
            {"op": "bind_journal"},
            {"op": "journal", "unavailable": True},
            admit(),
            admit(emergency=True),
            {"op": "journal", "unavailable": False},
            check(-60_000.0),
            {"op": "journal", "deactivate_fails": True},
            admit(session="2026-12-22"),
            check(-1.0),
        ],
    )
    sequence(
        "the episode's session is kept",
        [
            {"op": "bind_journal"},
            {"op": "journal", "episode_session": "2026-12-19"},
            check(-60_000.0),
            admit(),
            admit(session="2026-12-22"),
        ],
    )
    sequence(
        "a failed durable episode latches without a session",
        [
            {"op": "bind_journal"},
            {"op": "journal", "activate_fails": True},
            check(-60_000.0),
            admit(session="2026-12-22"),
            admit(session="2026-12-23"),
        ],
    )
    sequence(
        "a zero limit trips at zero",
        [check(0.01), check(0.0), admit()],
        limit=0.0,
    )
    write("mtm.json", {"breach": breach, "selectors": selector_cases, "scopes": scope_cases, "sequences": sequences})


# ---------------------------------------------------------------------------
# The intraday block list
# ---------------------------------------------------------------------------


def record_intraday() -> None:
    cases = []

    def case(blocked: list[str], symbol: str, product: str) -> None:
        allow = IntradayAllowList(set(blocked))
        ok, reason = allow.is_allowed_intraday(symbol, "NSE", product)
        cases.append(
            {
                "blocked": blocked,
                "symbol": symbol,
                "product": product,
                "allowed": ok,
                "reason": reason,
                "is_blocked": allow.is_blocked(symbol),
                "len": len(allow),
            }
        )

    blocked = ["ZZZTEST", "smefoo", "Straße"]
    for symbol in ["SMEFOO", "smefoo", "ZZZTEST", "RELIANCE", "STRASSE", "straße", "", " SMEFOO"]:
        for product in ["MIS", "mis", "CNC", "NRML", "", " MIS"]:
            case(blocked, symbol, product)
    case([], "SMEFOO", "MIS")
    case(["a", "A"], "a", "MIS")

    edits = []
    allow = IntradayAllowList({"AAA"})
    for op, arg in [
        ("add", "bbb"),
        ("add", "BBB"),
        ("remove", "aaa"),
        ("remove", "ZZZ"),
        ("update", ["x", "Y", "y"]),
        ("add", "x"),
    ]:
        if op == "add":
            allow.add(arg)
        elif op == "remove":
            allow.remove(arg)
        else:
            allow.update_blocked(arg)
        edits.append({"op": op, "arg": arg, "blocked": sorted(allow.BLOCKED_SCRIPS)})
    write("intraday.json", {"initial": ["AAA"], "cases": cases, "edits": edits})


def main() -> None:
    logging.disable(logging.CRITICAL)
    record_order_rate()
    record_order_budget()
    record_algo_tag()
    record_overtrading()
    record_mtm()
    record_intraday()


if __name__ == "__main__":
    main()
