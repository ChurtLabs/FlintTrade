"""The desk's Practice orders on the one shared place route.

The desk sends a Practice order to ``POST /api/v1/orders/place``, the route
Live orders use too; the route decides by the session's signed mode claim.
These tests send the exact body and headers the desk sends
(``apps/desk/core/src/practice_order.rs``): the session as a bearer token,
``X-FlintTrade-Mode: practice``, no API key, prices as exact decimal text.

- A Practice session places it in the sandbox, as Practice.
- A Live session is refused before anything is sent, because the desk's
  mode header says Practice and the signed claim says Live.
- A mode claim that cannot be read (missing, not text, unknown) is refused
  and nothing reaches the sandbox or a broker.
"""

from __future__ import annotations

import secrets
from datetime import UTC, datetime, timedelta
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import jwt
import pytest

pytestmark = pytest.mark.usefixtures("owned_flask_apps")

# What the desk sends for one lot of the nearest future and of a call, as
# `practice_order::tests::bodies_are_what_the_engine_reads` pins on the
# desk's side.
DESK_FUTURE = {
    "symbol": "NIFTY29DEC26FUT",
    "exchange": "NFO",
    "action": "BUY",
    "quantity": 75,
    "lot_size": 75,
    "product": "MIS",
    "order_type": "MARKET",
    "price": "24012.50",
    "price_basis": "ltp",
    "instrument": "NFO:49229",
}
DESK_CALL = {
    "symbol": "NIFTY22DEC2624000CE",
    "exchange": "NFO",
    "action": "BUY",
    "quantity": 75,
    "lot_size": 75,
    "product": "MIS",
    "order_type": "LIMIT",
    "price": "112.35",
    "instrument": "NFO:50110",
}


@pytest.fixture()
def app(monkeypatch, tmp_path):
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
    # One lot of the future at its full value, with room to spare.
    engine.adjust_capital(2_000_000)
    monkeypatch.setitem(app.config, "DATA_SANDBOX_ENGINE", engine)
    monkeypatch.setitem(app.config, "TICK_RECORDER", MagicMock())
    yield engine
    engine.close()


def _desk_headers(token: str) -> dict[str, str]:
    return {
        "Content-Type": "application/json",
        "Authorization": f"Bearer {token}",
        "X-FlintTrade-Mode": "practice",
    }


def _session(app, mode: object = "practice", *, unlocked: bool = False, drop_mode: bool = False) -> str:
    """A signed session token whose mode claim is exactly ``mode``."""
    from flinttrade_core.auth_routes import _create_token, _get_jwt_secret

    with app.app_context():
        token = _create_token("nav", mode="practice", live_mode_unlocked=unlocked)
        secret = _get_jwt_secret()
    claims = jwt.decode(token, secret, algorithms=["HS256"])
    if drop_mode:
        claims.pop("mode")
    else:
        claims["mode"] = mode
    claims["jti"] = secrets.token_hex(16)
    claims["exp"] = datetime.now(UTC) + timedelta(hours=1)
    return jwt.encode(claims, secret, algorithm="HS256")


def _book(engine) -> tuple:
    return (engine.get_orders(), engine.get_trades(), engine.get_positions())


def test_a_desk_future_order_is_placed_as_practice(app, sandbox):
    with patch("flinttrade_core.order_routes._dispatch_live_order") as live:
        resp = app.test_client().post("/api/v1/orders/place", json=DESK_FUTURE, headers=_desk_headers(_session(app)))

    assert resp.status_code == 200, resp.get_json()
    data = resp.get_json()
    assert data["status"] == "COMPLETE"
    live.assert_not_called()
    [trade] = sandbox.get_trades()
    assert trade["symbol"] == "NIFTY29DEC26FUT"
    assert trade["exchange"] == "NFO"
    assert int(trade["quantity"]) == 75
    assert float(trade["price"]) == 24012.5
    [position] = sandbox.get_positions()
    assert int(position["net_qty"]) == 75


def test_a_desk_option_order_rests_in_practice_at_its_limit(app, sandbox):
    with patch("flinttrade_core.order_routes._dispatch_live_order") as live:
        resp = app.test_client().post("/api/v1/orders/place", json=DESK_CALL, headers=_desk_headers(_session(app)))

    assert resp.status_code == 200, resp.get_json()
    assert resp.get_json()["status"] == "PENDING"
    live.assert_not_called()
    [order] = sandbox.get_orders()
    assert order["symbol"] == "NIFTY22DEC2624000CE"
    assert order["order_type"] == "LIMIT"
    assert float(order["price"]) == 112.35
    app.config["TICK_RECORDER"].add_symbols.assert_called_once_with(
        [{"exchange": "NFO", "symbol": "NIFTY22DEC2624000CE"}], mode="ltp"
    )


def test_a_desk_note_reaches_the_decision_model(app, sandbox):
    from flinttrade_engine.laya import process_laya

    laya = process_laya()
    note = "Breakout above the day's high on volume."
    with patch.object(laya, "admit", wraps=laya.admit) as admit:
        resp = app.test_client().post(
            "/api/v1/orders/place", json={**DESK_CALL, "note": note}, headers=_desk_headers(_session(app))
        )

    assert resp.status_code == 200, resp.get_json()
    [call] = admit.call_args_list
    assert note in repr(call)


def test_a_quantity_that_is_not_whole_lots_is_refused_and_not_placed(app, sandbox):
    resp = app.test_client().post(
        "/api/v1/orders/place", json={**DESK_FUTURE, "quantity": 80}, headers=_desk_headers(_session(app))
    )
    assert resp.status_code == 400
    assert _book(sandbox) == ([], [], [])


@pytest.mark.parametrize("unlocked", [False, True])
def test_a_desk_order_on_a_live_session_is_refused_before_anything_is_sent(app, sandbox, unlocked):
    with patch("flinttrade_core.order_routes._dispatch_live_order") as live:
        resp = app.test_client().post(
            "/api/v1/orders/place", json=DESK_FUTURE, headers=_desk_headers(_session(app, "live", unlocked=unlocked))
        )

    assert resp.status_code == 403
    assert "mode" in resp.get_json()["message"].lower()
    live.assert_not_called()
    assert _book(sandbox) == ([], [], [])


@pytest.mark.parametrize(
    ("claim", "status"),
    [
        (None, 401),
        ("", 401),
        (["practice"], 400),
        ({"mode": "practice"}, 400),
        (1, 400),
        (True, 400),
        ("Practice", 400),
        ("paper", 400),
        ("live ", 400),
    ],
)
def test_an_unreadable_mode_sends_nothing(app, sandbox, claim, status):
    token = _session(app, drop_mode=True) if claim is None else _session(app, claim)
    with patch("flinttrade_core.order_routes._dispatch_live_order") as live:
        headers = _desk_headers(token)
        # Without the desk's own header too, so the claim alone decides.
        for sent in (headers, {k: v for k, v in headers.items() if k != "X-FlintTrade-Mode"}):
            resp = app.test_client().post("/api/v1/orders/place", json=DESK_FUTURE, headers=sent)
            assert resp.status_code in {status, 403}, (claim, resp.get_json())
            assert resp.get_json()["status"] == "error"

    live.assert_not_called()
    assert _book(sandbox) == ([], [], [])


def test_without_a_session_nothing_is_sent(app, sandbox):
    resp = app.test_client().post(
        "/api/v1/orders/place",
        json=DESK_FUTURE,
        headers={"Content-Type": "application/json", "X-FlintTrade-Mode": "practice"},
    )
    assert resp.status_code == 401
    assert _book(sandbox) == ([], [], [])
