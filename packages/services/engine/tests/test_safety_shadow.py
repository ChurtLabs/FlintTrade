"""The observe-only Rust shadow of the order safety check.

The shadow must never change a decision or raise into the check, must record
an agreement for orders both sides decide alike, and must record a mismatch
or an error, with no account selector, when they do not.
"""

from __future__ import annotations

import json
import sqlite3
import threading
from datetime import datetime
from pathlib import Path
from typing import Any

import pytest

from flinttrade_core.models import Order
from flinttrade_engine import safety_shadow
from flinttrade_engine.safety import IST, SafetyConfig, SafetySystem
from flinttrade_engine.safety_shadow import (
    SafetyShadow,
    ShadowOutcome,
    ShadowStore,
    decisions_agree,
    python_code,
)

pytestmark = pytest.mark.unit

SELECTOR = "dhan:ACC-0001"
AT = datetime(2026, 12, 21, 11, 0, tzinfo=IST)


def _order(**fields: Any) -> Order:
    values = {
        "symbol": "SBIN",
        "action": "BUY",
        "exchange": "NSE",
        "quantity": "10",
        "price": "801",
        "pricetype": "LIMIT",
    }
    values.update(fields)
    return Order(**values)


def _inputs(**overrides: Any) -> dict[str, Any]:
    values: dict[str, Any] = {
        "selector": SELECTOR,
        "ltp": 800.0,
        "positions": [],
        "used_margin": 10_000.0,
        "total_balance": 100_000.0,
        "daily_pnl": 0.0,
        "starting_capital": 100_000.0,
        "at": AT,
    }
    values.update(overrides)
    return values


def _shadow(tmp_path: Path, **kwargs: Any) -> SafetyShadow:
    kwargs.setdefault("inline", True)
    kwargs.setdefault("clock", lambda: AT)
    return SafetyShadow(ShadowStore(tmp_path / "shadow.sqlite"), **kwargs)


def _systems(shadow: Any) -> tuple[SafetySystem, SafetySystem]:
    """A shadowed system and an unshadowed twin with the same configuration."""
    shadowed = SafetySystem(SafetyConfig(check_market_hours=True))
    plain = SafetySystem(SafetyConfig(check_market_hours=True))
    shadowed.bind_safety_shadow(shadow)
    return shadowed, plain


def _decided(results: list[Any]) -> list[tuple[str, bool, str]]:
    return [(result.layer, result.passed, result.reason) for result in results]


def _counts(shadow: SafetyShadow, mode: str = "live") -> dict[str, Any]:
    return shadow.summary()["modes"][mode]


# A spread of orders that stop at each layer, or pass, checked in sequence
# so the second loss meets the latched pause from the first.
_CASES: list[tuple[str, dict[str, Any], dict[str, Any]]] = [
    ("passes", {}, {}),
    ("price band", {}, {"ltp": 700.0}),
    ("empty symbol", {"symbol": " "}, {}),
    ("quantity limit", {"quantity": "60000"}, {}),
    ("validity", {"validity": "WEEK"}, {}),
    ("positions", {}, {"positions": [Order(symbol=f"S{i}", action="BUY", quantity="1") for i in range(5)]}),
    ("margin", {}, {"used_margin": 70_000.0}),
    ("delta", {}, {"net_delta": 900.0}),
    ("closed", {}, {"at": datetime(2026, 12, 20, 11, 0, tzinfo=IST)}),
    ("pause", {}, {"daily_pnl": -3_500.0}),
    ("paused", {}, {}),
]


def test_agreeing_orders_record_agreements_and_leave_every_decision_unchanged(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path)
    shadowed, plain = _systems(shadow)
    for name, order_fields, overrides in _CASES:
        order = _order(**order_fields)
        inputs = _inputs(**overrides)
        assert _decided(shadowed.check_order(order, **inputs)) == _decided(plain.check_order(order, **inputs)), name
    counts = _counts(shadow)
    assert counts["checked"] == len(_CASES)
    assert counts["agreed"] == len(_CASES), shadow.summary()["latest"]
    assert counts["mismatched"] == counts["errored"] == 0
    # Counted on the IST day of the instant checked ("closed" is a Sunday).
    assert counts["since"] == "2026-12-20"


def test_an_order_both_sides_cannot_read_is_an_agreement_and_still_raises(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path)
    shadowed, _plain = _systems(shadow)
    with pytest.raises(ValueError):
        shadowed.check_order(_order(quantity="10.5"), **_inputs())
    assert _counts(shadow)["agreed"] == 1


def test_a_kill_switch_latched_before_the_check_agrees(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path)
    shadowed, _plain = _systems(shadow)
    with shadowed.l5_kill._condition:  # noqa: SLF001 - latch without the emergency dispatch
        shadowed.l5_kill._active = True  # noqa: SLF001
        shadowed.l5_kill._reason = "manual stop"  # noqa: SLF001
    results = shadowed.check_order(_order(), **_inputs())
    assert results[-1].layer == "L5_KILL" and not results[-1].passed
    assert _counts(shadow)["agreed"] == 1


def _forced(answer: dict[str, Any]) -> Any:
    def native() -> Any:
        return lambda _request, _calendar: answer

    return native


def test_a_forced_disagreement_records_a_mismatch_without_the_selector(tmp_path: Path) -> None:
    refused = {
        "passed": False,
        "results": [{"layer": "L5_KILL", "passed": False, "code": "kill_switch_active"}],
        "refusal": {"layer": "L5_KILL", "passed": False, "code": "kill_switch_active"},
        "input_error": None,
        "daily_effect": {"freeze": None, "latch": None},
    }
    shadow = _shadow(tmp_path, native=_forced(refused))
    shadowed, plain = _systems(shadow)
    assert _decided(shadowed.check_order(_order(), **_inputs())) == _decided(plain.check_order(_order(), **_inputs()))
    counts = _counts(shadow)
    assert (counts["checked"], counts["mismatched"], counts["agreed"]) == (1, 1, 0)
    [record] = shadow.summary()["latest"]
    assert record["kind"] == "mismatched"
    assert record["mode"] == "live"
    assert record["at"].endswith("+05:30")
    assert record["python"]["passed"] is True
    assert record["rust"]["refusal"]["code"] == "kill_switch_active"
    assert record["order"]["symbol"] == "SBIN"
    assert record["inputs"]["total_balance"] == 100_000.0
    with sqlite3.connect(tmp_path / "shadow.sqlite") as conn:
        stored = json.dumps(conn.execute("SELECT * FROM shadow_records").fetchall())
    assert "ACC-0001" not in stored and SELECTOR not in stored
    assert record["order"]["selector_hash"] and len(record["order"]["selector_hash"]) == 12


def _raising_native() -> Any:
    def check(_request: str, _calendar: Any) -> Any:
        raise RuntimeError("boom")

    return check


@pytest.mark.parametrize(
    ("native", "error"),
    [(lambda: None, "native_missing"), (_raising_native, "native_raised:RuntimeError")],
)
def test_a_missing_or_raising_native_check_is_an_error_and_changes_nothing(
    tmp_path: Path, native: Any, error: str
) -> None:
    shadow = _shadow(tmp_path, native=native)
    shadowed, plain = _systems(shadow)
    for name, order_fields, overrides in _CASES:
        order = _order(**order_fields)
        inputs = _inputs(**overrides)
        assert _decided(shadowed.check_order(order, **inputs)) == _decided(plain.check_order(order, **inputs)), name
    counts = _counts(shadow)
    assert counts["errored"] == len(_CASES)
    assert {record["error"] for record in shadow.summary()["latest"]} == {error}


def test_the_real_module_missing_is_recorded(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    import flinttrade_native

    monkeypatch.delattr(flinttrade_native, "safety_check_order")
    shadow = _shadow(tmp_path)
    shadowed, plain = _systems(shadow)
    assert _decided(shadowed.check_order(_order(), **_inputs())) == _decided(plain.check_order(_order(), **_inputs()))
    assert shadow.summary()["latest"][0]["error"] == "native_missing"


class _BrokenShadow:
    def before(self, *_args: Any, **_kwargs: Any) -> Any:
        return object()

    def after(self, *_args: Any, **_kwargs: Any) -> None:
        raise RuntimeError("shadow broke")


class _BrokenSnapshot:
    def before(self, *_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("shadow broke")


@pytest.mark.parametrize("broken", [_BrokenShadow(), _BrokenSnapshot()])
def test_a_broken_shadow_never_reaches_the_order_path(broken: Any) -> None:
    shadowed, _plain = _systems(broken)
    with pytest.raises(ValueError):
        shadowed.check_order(_order(quantity="abc"), **_inputs())
    shadowed, plain = _systems(broken)
    for name, order_fields, overrides in _CASES:
        order = _order(**order_fields)
        inputs = _inputs(**overrides)
        assert _decided(shadowed.check_order(order, **inputs)) == _decided(plain.check_order(order, **inputs)), name


def test_a_snapshot_that_fails_is_counted_as_an_error(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path)
    shadowed, plain = _systems(shadow)
    shadowed.snapshot_config = None  # type: ignore[method-assign]
    assert _decided(shadowed.check_order(_order(), **_inputs())) == _decided(plain.check_order(_order(), **_inputs()))
    [record] = shadow.summary()["latest"]
    assert record["error"] == "snapshot_failed:TypeError"


def test_the_background_thread_stores_and_a_full_queue_is_counted(tmp_path: Path) -> None:
    gate = threading.Event()

    def slow() -> Any:
        def check(request: str, calendar: Any) -> Any:
            gate.wait(5)
            import flinttrade_native

            return flinttrade_native.safety_check_order(request, calendar)

        return check

    shadow = _shadow(tmp_path, inline=False, queue_size=1, native=slow)
    shadowed, _plain = _systems(shadow)
    try:
        for _ in range(4):
            shadowed.check_order(_order(), **_inputs())
        gate.set()
        shadow.drain()
        # One more, so the drops are written with it.
        shadowed.check_order(_order(), **_inputs())
        shadow.drain()
        counts = _counts(shadow)
        assert counts["checked"] == 5
        assert counts["agreed"] + counts["errored"] == 5
        assert counts["errored"] >= 2
        assert {r["error"] for r in shadow.summary()["latest"]} == {"shadow_queue_full"}
    finally:
        gate.set()
        shadow.close()


def test_practice_orders_are_compared_on_scratch_layers(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path)
    live = SafetySystem(SafetyConfig(check_market_hours=True))
    funds = {"starting_capital": 100_000.0, "used_margin": 5_000.0, "available_balance": 95_000.0}
    positions = [{"symbol": "INFY", "exchange": "NSE", "product": "MIS", "net_qty": 5}]
    for pnl, order in [
        ({"total": 0.0}, _order(pricetype="MARKET", price="0")),
        ({"total": -4_000.0}, _order(pricetype="MARKET", price="0")),
        ({"total": -20_000.0}, _order(pricetype="MARKET", price="0")),
        ({"total": 0.0}, _order(quantity="0", pricetype="MARKET", price="0")),
        ({}, _order(pricetype="MARKET", price="0")),
    ]:
        shadow.observe_practice(
            order=order, selector="sandbox:practice", positions=positions, funds=funds, pnl=pnl, safety=live
        )
    counts = _counts(shadow, "practice")
    assert counts["checked"] == 5
    assert counts["agreed"] == 5, shadow.summary()["latest"]
    # The scratch Layer 4 left the live system's store alone.
    assert live.l4_pnl.state("sandbox:practice", at=AT) is None
    assert _counts(shadow, "live")["checked"] == 0


def test_every_rust_refusal_code_has_a_python_sentence() -> None:
    codes = {code for _layer, _pattern, code in safety_shadow._PYTHON_CODES}  # noqa: SLF001
    assert codes == {
        "kill_switch_active",
        "daily_pnl_unavailable",
        "daily_loss_latch_unavailable",
        "daily_loss_state_unavailable",
        "daily_loss_hard_stop_active",
        "daily_loss_pause_active",
        "daily_loss_hard_stop",
        "daily_loss_pause",
        "exchange_not_tradeable",
        "market_closed",
        "limit_orders_only",
        "symbol_empty",
        "quantity_not_positive",
        "quantity_above_limit",
        "second_leg_not_integer",
        "second_leg_not_positive",
        "second_leg_above_limit",
        "validity_unknown",
        "price_outside_band",
        "price_unbounded",
        "positions_at_limit",
        "margin_at_limit",
        "net_delta_above_limit",
        "net_vega_above_limit",
    }
    assert python_code("L1_ORDER", "Second-leg quantity 9 exceeds NFO limit of 5") == "second_leg_above_limit"
    assert python_code("L1_ORDER", "Quantity 9 exceeds NFO limit of 5") == "quantity_above_limit"
    assert python_code("L1_ORDER", "Price inf deviates inf% from LTP 10.0 (max 5.0%)") == "price_unbounded"
    assert python_code("L1_ORDER", "something new") == "unrecognised"


def test_decisions_compare_verdict_layers_and_first_refusal() -> None:
    passed = {"passed": True, "layers": ["L5_KILL"], "refusal": None, "input_error": False}
    assert decisions_agree(passed, {**passed, "input_error": None})
    assert not decisions_agree(passed, {**passed, "layers": []})
    refused = {"passed": False, "layers": ["L5_KILL"], "refusal": {"layer": "L5_KILL", "code": "a"}}
    assert not decisions_agree(refused, {**refused, "refusal": {"layer": "L5_KILL", "code": "b"}})
    assert decisions_agree({"input_error": True}, {"input_error": "quantity_not_integer"})
    assert not decisions_agree({"input_error": True}, passed)
    assert not decisions_agree({"raised": "OSError", "passed": False}, {"passed": False})


def test_the_store_keeps_daily_counters_and_bounds_its_records(tmp_path: Path) -> None:
    store = ShadowStore(tmp_path / "s.sqlite", keep_records=3)
    for minute in range(5):
        store.record(ShadowOutcome("mismatched", "practice", AT.replace(minute=minute), {"symbol": "X"}))
    store.record(ShadowOutcome("agreed", "practice", AT))
    data = store.summary(latest=10)
    assert data["modes"]["practice"]["checked"] == 6
    assert data["modes"]["practice"]["mismatched"] == 5
    assert len(data["latest"]) == 3
    assert data["latest"][0]["at"].startswith("2026-12-21T11:04")
    with pytest.raises(ValueError):
        store.record(ShadowOutcome("other", "live", AT))
