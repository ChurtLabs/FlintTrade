"""The overtrading guard on the real place route, in Practice and in Live.

Practice runs one guard per Practice book after the decision model and
before the sandbox; Live runs one guard per account selector inside
``SafetySystem.check_order``. Both refuse a new entry with HTTP 403, a
stable ``code`` and the safety sentence, and neither ever blocks an exit.
"""

from __future__ import annotations

import secrets
from copy import deepcopy
from datetime import UTC, datetime, timedelta
from types import SimpleNamespace
from typing import Any
from unittest.mock import MagicMock, patch

import jwt
import pytest

from flinttrade_core.practice_overtrading import _reset_for_tests, practice_overtrading_guard

FUTURE = "NIFTY29DEC26FUT"
BUY = {
    "symbol": FUTURE,
    "exchange": "NFO",
    "action": "BUY",
    "quantity": 75,
    "lot_size": 75,
    "product": "MIS",
    "order_type": "MARKET",
    "price": "24012.50",
    "price_basis": "ltp",
}


@pytest.fixture(autouse=True)
def _fresh_guards():
    _reset_for_tests()
    yield
    _reset_for_tests()


# --- Practice -----------------------------------------------------------------


@pytest.fixture()
def app(monkeypatch, tmp_path, owned_flask_apps):
    monkeypatch.delenv("FLINTTRADE_API_KEY", raising=False)
    monkeypatch.setenv("FLINTTRADE_FRONTEND_DIST", str(tmp_path / "absent"))
    from flinttrade_core.app import create_flask_app
    from flinttrade_engine.laya import DecisionStatus, process_laya

    app = create_flask_app()
    app.config["TESTING"] = True
    process_laya().set_status(DecisionStatus.READY)
    state = SimpleNamespace(status="connected")
    monkeypatch.setitem(app.config, "REGISTRY", SimpleNamespace(list_exact_states=lambda: (state,)))
    for name in ("RATE_LIMITER", "LIMITER"):
        limiter = app.config.get(name)
        if limiter is not None:
            limiter.reset()
    clear = getattr(app.config.get("PRACTICE_ORDER_RATE_LIMITER"), "clear", None)
    if callable(clear):
        clear()
    return app


@pytest.fixture()
def sandbox(app, monkeypatch):
    from flinttrade_data.sandbox_engine import SandboxEngine

    engine = SandboxEngine(db_path=":memory:")
    # Room for two lots of the future at their full value.
    engine.adjust_capital(10_000_000)
    monkeypatch.setitem(app.config, "DATA_SANDBOX_ENGINE", engine)
    monkeypatch.setitem(app.config, "TICK_RECORDER", MagicMock())
    yield engine
    engine.close()


def _practice_session(app) -> str:
    from flinttrade_core.auth_routes import _create_token, _get_jwt_secret

    with app.app_context():
        token = _create_token("nav", mode="practice")
        secret = _get_jwt_secret()
    claims = jwt.decode(token, secret, algorithms=["HS256"])
    claims["mode"] = "practice"
    claims["jti"] = secrets.token_hex(16)
    claims["exp"] = datetime.now(UTC) + timedelta(hours=1)
    return jwt.encode(claims, secret, algorithm="HS256")


def _practice(app, body: dict[str, Any]):
    headers = {
        "Content-Type": "application/json",
        "Authorization": f"Bearer {_practice_session(app)}",
        "X-FlintTrade-Mode": "practice",
    }
    with patch("flinttrade_core.order_routes._dispatch_live_order") as live:
        response = app.test_client().post("/api/v1/orders/place", json=body, headers=headers)
    live.assert_not_called()
    return response


def _net(engine) -> int:
    return sum(int(row["net_qty"]) for row in engine.get_positions() if row["symbol"] == FUTURE)


def test_practice_refuses_a_second_entry_inside_the_cooldown(app, sandbox):
    first = _practice(app, BUY)
    assert first.status_code == 200, first.get_json()

    second = _practice(app, BUY)
    assert second.status_code == 403
    data = second.get_json()
    assert data["status"] == "error"
    assert data["code"] == "overtrading_cooldown"
    assert data["message"].startswith(f"Order blocked by safety system [OVERTRADE]: {FUTURE}: cooldown active")
    assert len(sandbox.get_trades()) == 1
    assert _net(sandbox) == 75


def test_practice_allows_the_entry_once_the_window_has_passed(app, sandbox):
    assert _practice(app, BUY).status_code == 200
    state = practice_overtrading_guard(sandbox)._symbol_state[FUTURE]
    state.last_order_at -= timedelta(seconds=61)

    again = _practice(app, BUY)
    assert again.status_code == 200, again.get_json()
    assert _net(sandbox) == 150


def test_practice_never_blocks_an_exit_inside_the_cooldown(app, sandbox):
    assert _practice(app, BUY).status_code == 200

    exit_order = {**BUY, "action": "SELL", "price": "24020.00"}
    response = _practice(app, exit_order)
    assert response.status_code == 200, response.get_json()
    assert _net(sandbox) == 0
    # The exit was not counted as an entry.
    assert practice_overtrading_guard(sandbox)._symbol_state[FUTURE].daily_trade_count == 1


def test_practice_closing_fills_feed_the_loss_streak_and_a_pause_blocks_entries_not_exits(app, sandbox):
    assert _practice(app, BUY).status_code == 200
    guard = practice_overtrading_guard(sandbox)

    # Close half at a loss: the sandbox's closing fill feeds the guard.
    half = _practice(app, {**BUY, "action": "SELL", "quantity": 75, "price": "23900.00"})
    assert half.status_code == 200, half.get_json()
    assert guard.consecutive_losses == 1

    assert (
        _practice(
            app, {**BUY, "symbol": "BANKNIFTY29DEC26FUT", "lot_size": 30, "quantity": 30, "price": "52000.00"}
        ).status_code
        == 200
    )
    guard.record_trade_result("BANKNIFTY29DEC26FUT", -10.0)
    guard.record_trade_result("BANKNIFTY29DEC26FUT", -10.0)
    assert guard.is_paused

    refused = _practice(
        app, {**BUY, "symbol": "FINNIFTY29DEC26FUT", "lot_size": 65, "quantity": 65, "price": "23500.00"}
    )
    assert refused.status_code == 403
    assert refused.get_json()["code"] == "overtrading_paused"

    # The open BANKNIFTY position can still be closed during the pause.
    closed = _practice(
        app,
        {**BUY, "symbol": "BANKNIFTY29DEC26FUT", "lot_size": 30, "quantity": 30, "action": "SELL", "price": "52010.00"},
    )
    assert closed.status_code == 200, closed.get_json()


def test_a_practice_order_the_sandbox_rejects_gives_the_cooldown_back(app, sandbox):
    rejected = {"status": "REJECTED", "message": "Insufficient capital."}
    with patch.object(sandbox, "place_order", return_value=rejected):
        response = _practice(app, BUY)
    assert response.status_code == 400
    assert _practice(app, BUY).status_code == 200


def test_each_practice_book_has_its_own_guard(app, sandbox, monkeypatch):
    from flinttrade_data.sandbox_engine import SandboxEngine

    assert _practice(app, BUY).status_code == 200
    other = SandboxEngine(db_path=":memory:")
    other.adjust_capital(2_000_000)
    try:
        monkeypatch.setitem(app.config, "DATA_SANDBOX_ENGINE", other)
        assert _practice(app, BUY).status_code == 200
        assert practice_overtrading_guard(other) is not practice_overtrading_guard(sandbox)
    finally:
        other.close()


def test_a_practice_guard_fault_refuses_the_entry_and_sends_nothing(app, sandbox):
    from flinttrade_engine.safety import OvertradingGuard

    with patch.object(OvertradingGuard, "admit", side_effect=RuntimeError("boom")):
        response = _practice(app, BUY)
    assert response.status_code == 403
    assert response.get_json()["code"] == "overtrading_unavailable"
    assert sandbox.get_trades() == []


# --- Live -------------------------------------------------------------------------

_POSITION = {"symbol": "INFY", "exchange": "NSE", "product": "MIS", "net_qty": 10, "quantity": "10"}


class _BookSource:
    async def positions(self, _session) -> Any:
        return [deepcopy(_POSITION)]

    async def order_book(self, _session) -> Any:
        return []

    async def funds(self, _session) -> dict[str, str]:
        return {"used_margin": "0", "total_balance": "1000000", "opening_risk_capital": "1000000"}

    async def trade_book(self, _session) -> list[Any]:
        return []

    async def holdings(self, _session) -> list[Any]:
        return []

    async def quotes(self, _session, symbols: list[str]) -> list[dict[str, Any]]:
        return [
            {
                "exchange": name.split(":", 1)[0],
                "symbol": name.split(":", 1)[1],
                "ltp": 100,
                "prev_close": 100,
                "previous_close_trusted": True,
            }
            for name in symbols
        ]

    async def margin_calculator(self, _session, _orders: list[Any]) -> dict[str, str]:
        return {"required_margin": "100"}


class _DhanSDK:
    def __init__(self) -> None:
        self.writes: list[dict[str, Any]] = []

    def place_order(self, **fields: Any) -> dict[str, Any]:
        self.writes.append(deepcopy(fields))
        return {"status": "success", "data": {"orderId": f"test-place-{len(self.writes)}"}}


@pytest.fixture
def live_stack(backend_lease_factory, owned_flask_apps, monkeypatch):
    from flinttrade_core import order_routes
    from flinttrade_core.app import create_flask_app
    from flinttrade_engine.reduce_only import reset_reduce_only_for_tests
    from flinttrade_engine.safety import SafetyConfig, SafetyGate, SafetySystem
    from flinttrade_gateway.brokers._base import Session
    from flinttrade_gateway.brokers.dhan import DhanAdapter
    from flinttrade_gateway.router import BrokerRouter

    reset_reduce_only_for_tests()
    # The decision model is not under test here: it allows every entry.
    monkeypatch.setattr(order_routes, "_laya_place_response", lambda *_a, **_k: None)
    safety = SafetySystem(SafetyConfig(check_market_hours=False))
    app = create_flask_app(safety=safety, safety_config_ready=True, backend_lease_proof=backend_lease_factory())
    app.config["TESTING"] = True
    sdk = _DhanSDK()
    adapter = DhanAdapter(
        client_factory=lambda _session: sdk,
        security_resolver=lambda _symbol, _exchange: "test-security",
    )
    session = Session("synthetic", 4102444800.0, "route-account", "dhan")

    def session_for(_ctx: Any, broker: str, account: str) -> Session:
        assert (broker, account) == ("dhan", "route-account")
        return session

    router = BrokerRouter(
        {"dhan": adapter},
        session_for,
        consume_gate=SafetyGate().consume,
        backend_lease_proof=backend_lease_factory(),
    )
    app.config["BROKER_ROUTER"] = router
    app.config["NATIVE_ADAPTERS"] = {"dhan": _BookSource()}
    app.config["REGISTRY"] = SimpleNamespace(get_session_for=lambda broker, account: session_for(None, broker, account))
    try:
        yield app, sdk, router, safety
    finally:
        try:
            router.revoke_and_drain(timeout=0.0)
        finally:
            owned_flask_apps.close()
            reset_reduce_only_for_tests()


def _live(app, action: str, quantity: int):
    from flinttrade_core.auth_routes import _create_token

    headers = {"Authorization": f"Bearer {_create_token('operator', mode='live', live_mode_unlocked=True)}"}
    return app.test_client().post(
        "/api/v1/orders/place",
        json={
            "broker": "dhan",
            "account_id": "route-account",
            "symbol": "INFY",
            "exchange": "NSE",
            "action": action,
            "quantity": quantity,
            "price": 100,
            "product": "MIS",
            "order_type": "LIMIT",
        },
        headers=headers,
    )


@pytest.mark.integration
def test_live_refuses_a_second_entry_inside_the_cooldown_and_sends_nothing(live_stack):
    app, sdk, _router, _safety = live_stack
    first = _live(app, "BUY", 5)
    assert first.status_code == 200, first.get_json()
    assert len(sdk.writes) == 1

    second = _live(app, "BUY", 5)
    assert second.status_code == 403, second.get_json()
    data = second.get_json()
    assert data["code"] == "overtrading_cooldown"
    assert data["message"].startswith("Order blocked by safety system [OVERTRADE]: INFY: cooldown active")
    assert len(sdk.writes) == 1


@pytest.mark.integration
def test_live_never_blocks_an_exit_inside_the_cooldown(live_stack):
    app, sdk, _router, _safety = live_stack
    assert _live(app, "BUY", 5).status_code == 200

    exit_response = _live(app, "SELL", 4)  # the broker shows 10 long
    assert exit_response.status_code == 200, exit_response.get_json()
    assert len(sdk.writes) == 2


@pytest.mark.integration
def test_live_gives_the_cooldown_back_when_the_router_refuses_before_the_broker(live_stack, monkeypatch):
    app, sdk, router, _safety = live_stack

    async def refuse(*_args: Any, **_kwargs: Any) -> Any:
        raise RuntimeError("refused before the adapter")

    with monkeypatch.context() as patched:
        patched.setattr(router, "place_order", refuse)
        refused = _live(app, "BUY", 5)
    assert refused.status_code >= 400
    assert sdk.writes == []

    allowed = _live(app, "BUY", 5)
    assert allowed.status_code == 200, allowed.get_json()
    assert len(sdk.writes) == 1


@pytest.mark.integration
def test_live_and_practice_use_separate_guards(live_stack):
    _app, _sdk, _router, safety = live_stack
    assert safety.overtrading_guard("dhan:route-account") is safety.overtrading_guard("dhan:route-account")
    assert safety.overtrading_guard("dhan:route-account") is not safety.overtrading_guard("dhan:other")
