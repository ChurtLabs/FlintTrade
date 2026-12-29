"""flinttrade_native.safety_check_order: the Rust order check the engine's
safety shadow runs beside SafetySystem.check_order."""

from __future__ import annotations

import json
from typing import Any

import pytest

import flinttrade_native

pytestmark = pytest.mark.unit

CONFIG = {
    "price_deviation_pct": 5.0,
    "qty_limits": {"NSE": 50000, "NFO": 1800},
    "max_positions": 5,
    "max_margin_pct": 60.0,
    "max_net_delta": 500.0,
    "max_net_vega": 10000.0,
    "pnl_pause_pct": 3.0,
    "pnl_kill_pct": 15.0,
    "check_market_hours": True,
}


def _request(**overrides: Any) -> str:
    request: dict[str, Any] = {
        "config": CONFIG,
        "kill": {"active": False, "reason": ""},
        "order": {
            "exchange": "NSE",
            "symbol": "SBIN",
            "action": "BUY",
            "product": "MIS",
            "pricetype": "LIMIT",
            "quantity": "10",
            "price": "801",
            "quantity1": None,
            "validity": None,
        },
        "selector": "dhan:main",
        "ltp": 800.0,
        "positions": [],
        "used_margin": 0.0,
        "total_balance": 100000.0,
        "net_delta": 0.0,
        "net_vega": 0.0,
        "daily_pnl": 0.0,
        "starting_capital": 100000.0,
        "daily_state": {"kind": "missing"},
        "daily_latch_faulted": False,
        "at": "2026-12-21T11:00:00+05:30",
        "expiry_calendar": None,
    }
    request.update(overrides)
    return json.dumps(request)


def test_a_passing_order_answers_every_layer_and_the_capital_to_freeze() -> None:
    answer = flinttrade_native.safety_check_order(_request(), flinttrade_native.SessionCalendar())
    assert answer["passed"] is True
    assert [r["layer"] for r in answer["results"]] == ["L5_KILL", "L4_PNL", "L1_ORDER", "L2_POSITION", "L3_PORTFOLIO"]
    assert answer["refusal"] is None
    assert answer["daily_effect"] == {"freeze": "100000", "latch": None}


def test_refusals_come_back_as_codes() -> None:
    closed = flinttrade_native.safety_check_order(_request(at="2026-12-20T11:00:00+05:30"))
    assert closed["refusal"] == {"layer": "L1_ORDER", "passed": False, "code": "market_closed"}
    holiday = flinttrade_native.SessionCalendar(holidays=["2026-12-21"])
    assert flinttrade_native.safety_check_order(_request(), holiday)["refusal"]["code"] == "market_closed"
    paused = flinttrade_native.safety_check_order(
        _request(daily_state={"kind": "present", "opening_risk_capital": 100000.0, "paused": True, "killed": False})
    )
    assert paused["refusal"]["code"] == "daily_loss_pause_active"
    assert paused["daily_effect"] == {"freeze": None, "latch": None}


def test_an_unreadable_quantity_is_an_input_error() -> None:
    order = json.loads(_request())["order"] | {"quantity": "1.5"}
    answer = flinttrade_native.safety_check_order(_request(order=order))
    assert (answer["passed"], answer["input_error"]) == (False, "quantity_not_integer")


@pytest.mark.parametrize(
    ("request_text", "code"),
    [
        ("{}", "malformed_request"),
        (_request(config={}), "config_refused"),
        (_request(at="11:00"), "invalid_instant"),
        (_request(expiry_calendar=["21-12-2026"]), "invalid_expiry_date"),
    ],
)
def test_unreadable_requests_raise_value_error_with_a_code(request_text: str, code: str) -> None:
    with pytest.raises(ValueError) as raised:
        flinttrade_native.safety_check_order(request_text)
    assert raised.value.args == (code,)


@pytest.mark.unit
def test_order_limits_reads_the_saved_limits_and_refuses_a_broken_file(tmp_path) -> None:
    path = tmp_path / "order_limits.sqlite"
    assert flinttrade_native.safety_order_limits(path)["loss_close_rupees"] == "50000"
    path.write_text("not a database" * 200)
    with pytest.raises(OSError):
        flinttrade_native.safety_order_limits(path)
