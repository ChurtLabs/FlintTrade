"""The safety shadow's read route and its Practice hook.

``GET /api/v1/safety/shadow`` reads the observe-only shadow's counters for an
operator session holding ``admin.observability.read``. A Practice place hands
the order to the shadow after Laya admits it; the shadow never changes the
answer, even when it breaks.
"""

from __future__ import annotations

from datetime import datetime, timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest
from flask import Flask

from flinttrade_core.auth_routes import _create_token
from flinttrade_core.operations_routes import operations_bp
from flinttrade_core.order_routes import orders_bp
from flinttrade_core.rate_limiter import RateLimiter
from flinttrade_data.sandbox_engine import SandboxEngine
from flinttrade_engine.laya import DecisionStatus, process_laya
from flinttrade_engine.safety import SafetyConfig, SafetySystem
from flinttrade_engine.safety_shadow import SafetyShadow, ShadowOutcome, ShadowStore

pytestmark = pytest.mark.unit

IST = timezone(timedelta(hours=5, minutes=30))
AT = datetime(2026, 12, 21, 11, 0, tzinfo=IST)


def _bearer(**kwargs: Any) -> dict[str, str]:
    return {"Authorization": "Bearer " + _create_token("operator-1", **kwargs)}


def _shadow(tmp_path: Path) -> SafetyShadow:
    return SafetyShadow(ShadowStore(tmp_path / "shadow.sqlite"), inline=True, clock=lambda: AT)


def _route_app(shadow: SafetyShadow | None) -> Flask:
    app = Flask(__name__)
    app.config["TESTING"] = True
    app.config["SAFETY_SHADOW"] = shadow
    app.register_blueprint(operations_bp)
    return app


def test_the_route_needs_an_operator_session_with_the_read_scope(tmp_path: Path) -> None:
    client = _route_app(_shadow(tmp_path)).test_client()
    assert client.get("/api/v1/safety/shadow").status_code == 401
    narrow = client.get("/api/v1/safety/shadow", headers=_bearer(scopes=("admin.services.read",)))
    assert narrow.status_code == 403
    allowed = client.get("/api/v1/safety/shadow", headers=_bearer(scopes=("admin.observability.read",)))
    assert allowed.status_code == 200
    assert allowed.get_json()["data"]["totals"] == {"checked": 0, "agreed": 0, "mismatched": 0, "errored": 0}


def test_the_route_reads_counts_and_the_latest_records(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path)
    shadow.store.record(ShadowOutcome("agreed", "practice", AT))
    shadow.store.record(ShadowOutcome("mismatched", "practice", AT, {"symbol": "SBIN"}, error=""))
    client = _route_app(shadow).test_client()
    response = client.get("/api/v1/safety/shadow?latest=1&days=7", headers=_bearer())
    assert response.status_code == 200
    data = response.get_json()["data"]
    assert data["since"] == "2026-12-21"
    assert data["modes"]["practice"]["checked"] == 2
    assert data["modes"]["practice"]["mismatched"] == 1
    assert [record["order"]["symbol"] for record in data["latest"]] == ["SBIN"]
    assert client.get("/api/v1/safety/shadow?latest=500", headers=_bearer()).status_code == 400
    assert client.get("/api/v1/safety/shadow?days=x", headers=_bearer()).status_code == 400


def test_the_route_says_when_no_shadow_is_bound() -> None:
    client = _route_app(None).test_client()
    assert client.get("/api/v1/safety/shadow", headers=_bearer()).status_code == 503


# --- Practice ---------------------------------------------------------------

_BODY = {
    "symbol": "NIFTY",
    "exchange": "NSE",
    "action": "BUY",
    "quantity": 1,
    "price": 100.0,
    "price_basis": "ltp",
    "product": "MIS",
    "order_type": "MARKET",
}


@pytest.fixture(autouse=True)
def _laya_ready() -> None:
    process_laya().set_status(DecisionStatus.READY)


def _practice_app(tmp_path: Path, shadow: Any) -> Flask:
    app = Flask(__name__)
    app.config["TESTING"] = True
    app.config["DATA_SANDBOX_ENGINE"] = SandboxEngine(
        db_path=str(tmp_path / "sandbox.sqlite3"), initial_capital=100_000.0
    )
    app.config["RATE_LIMITER"] = RateLimiter(global_rate=100, per_user_rate=10)
    app.config["TICK_RECORDER"] = None
    app.config["REGISTRY"] = SimpleNamespace(list_exact_states=lambda: (SimpleNamespace(status="connected"),))
    app.config["SAFETY"] = SafetySystem(SafetyConfig(check_market_hours=False))
    app.config["SAFETY_SHADOW"] = shadow
    app.register_blueprint(orders_bp)
    return app


def _place(app: Flask) -> tuple[int, dict[str, Any]]:
    headers = {
        "Authorization": "Bearer " + _create_token("practice-op", mode="practice"),
        "Content-Type": "application/json",
    }
    response = app.test_client().post("/api/v1/orders/place", json=_BODY, headers=headers)
    body = response.get_json()
    return response.status_code, {key: body.get(key) for key in ("status", "symbol", "action", "quantity")}


class _BrokenShadow:
    def observe_practice(self, **_kwargs: Any) -> None:
        raise RuntimeError("shadow broke")


def test_a_practice_place_is_shadowed_and_its_answer_is_unchanged(tmp_path: Path) -> None:
    shadow = _shadow(tmp_path / "a")
    shadowed = _place(_practice_app(tmp_path / "a", shadow))
    plain = _place(_practice_app(tmp_path / "b", None))
    broken = _place(_practice_app(tmp_path / "c", _BrokenShadow()))
    assert shadowed == plain == broken
    assert shadowed[0] == 200
    counts = shadow.summary()["modes"]["practice"]
    assert counts["checked"] == 1
    assert counts["agreed"] == 1, shadow.summary()["latest"]
