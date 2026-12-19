"""The one-time Upstox feed address route, with no network.

``GET /api/v1/native/accounts/<adapter>/<account>/feed-authorize`` goes
through a real ``BrokerRouter`` (the per-account ACL gate and the data
throttle) to a stand-in adapter. The answers are the ones the desk replays in
``crates/view/tests/vectors/engine/feed_authorize*.json``.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from flask import Flask

from flinttrade_core.account_mutation_contracts import RegistrySessionUnavailable
from flinttrade_core.auth_routes import _create_token
from flinttrade_core.exceptions import SafetyBypassError
from flinttrade_core.native_account_routes import native_accounts_bp
from flinttrade_gateway.brokers._base import Session
from flinttrade_gateway.router import BrokerRouter

ROUTE = "/api/v1/native/accounts/{adapter}/{account}/feed-authorize"
ACCESS_TOKEN = "synthetic-access-token-never-sent"
VECTORS = Path(__file__).resolve().parents[4] / "crates" / "view" / "tests" / "vectors" / "engine"
ADDRESS = (
    "wss://feed.example.invalid/market-data-feeder/v3/feeds"
    "?requestId=synthetic-request&code=synthetic-one-time-code"
)
READ_SCOPES = ("admin.accounts.read",)


def _vector(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


class _FeedAdapter:
    """Stands in for the Upstox adapter's one feed verb."""

    broker_id = "upstox"

    def __init__(self) -> None:
        self.sessions: list[Any] = []

    async def market_feed_authorize(self, session: Any) -> str:
        self.sessions.append(session)
        return ADDRESS


class _Provider:
    """The ACL gate's shape: refuses unknown actors, then a signed-out account."""

    def __init__(self, *, signed_in: bool = True, actors: tuple[str, ...] = ("nava",)) -> None:
        self.signed_in = signed_in
        self.actors = actors
        self.calls: list[tuple[Any, str, str]] = []

    def __call__(self, request_ctx: Any, adapter_id: str, account_id: str) -> Session:
        self.calls.append((request_ctx, adapter_id, account_id))
        if request_ctx.actor_id not in self.actors:
            raise SafetyBypassError("actor is not authorised for this account")
        if not self.signed_in:
            raise RegistrySessionUnavailable
        return Session(access_token=ACCESS_TOKEN, expires_at=4_102_444_800.0, account_id=account_id,
                       adapter_id=adapter_id)


@pytest.fixture
def desk(backend_lease_proof):
    adapter = _FeedAdapter()
    provider = _Provider()
    app = Flask(__name__)
    app.register_blueprint(native_accounts_bp)
    app.config["BROKER_ROUTER"] = BrokerRouter(
        {"upstox": adapter, "dhan": object()}, provider, backend_lease_proof=backend_lease_proof
    )
    return app, adapter, provider


def _get(app: Flask, adapter: str = "upstox", account: str = "main", *, token: str | None = None):
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    return app.test_client().get(ROUTE.format(adapter=adapter, account=account), headers=headers)


def _token(*, sub: str = "nava", scopes: tuple[str, ...] | None = READ_SCOPES) -> str:
    return _create_token(sub, scopes=scopes)


def _answer(response) -> dict[str, Any]:
    return {"body": response.get_json(), "status": response.status_code}


def test_answers_only_the_one_time_address(desk) -> None:
    app, adapter, provider = desk
    response = _get(app, token=_token())
    assert _answer(response) == _vector("feed_authorize")
    assert response.headers["Cache-Control"] == "no-store"
    # The adapter got the account's session; the answer never carries its token.
    assert [session.access_token for session in adapter.sessions] == [ACCESS_TOKEN]
    assert ACCESS_TOKEN not in response.get_data(as_text=True)
    assert all(ACCESS_TOKEN not in value for value in response.headers.values())
    assert set(response.get_json()["data"]) == {"authorized_redirect_uri", "expires_hint_seconds"}
    # The read went through the ACL gate as this operator, for this account.
    [(request_ctx, adapter_id, account_id)] = provider.calls
    assert (request_ctx.actor_id, request_ctx.actor_type, adapter_id, account_id) == (
        "nava", "human", "upstox", "main"
    )
    assert request_ctx.selector == "upstox:main"


def test_refuses_another_broker(desk) -> None:
    app, adapter, provider = desk
    response = _get(app, "dhan", "main", token=_token())
    assert _answer(response) == _vector("feed_authorize_unsupported")
    assert provider.calls == [] and adapter.sessions == []


def test_refuses_a_signed_out_account(desk) -> None:
    app, adapter, provider = desk
    provider.signed_in = False
    response = _get(app, token=_token())
    assert _answer(response) == _vector("feed_authorize_signed_out")
    assert adapter.sessions == []
    assert response.headers["Cache-Control"] == "no-store"


def test_refuses_an_operator_the_account_does_not_list(desk) -> None:
    app, adapter, _provider = desk
    response = _get(app, token=_token(sub="someone-else"))
    assert _answer(response) == {"body": {"error": "account_read_unauthorised"}, "status": 403}
    assert adapter.sessions == []


def test_needs_a_session_with_the_read_scope(desk) -> None:
    app, adapter, provider = desk
    missing = _get(app)
    assert missing.status_code == 401
    assert missing.get_json()["status"] == "error"
    assert missing.headers["Cache-Control"] == "no-store"
    narrowed = _get(app, token=_token(scopes=("admin.services.read",)))
    assert _answer(narrowed) == {"body": {"error": "account_read_unauthorised"}, "status": 403}
    assert _get(app, token="not-a-token").status_code == 401
    assert provider.calls == [] and adapter.sessions == []


def test_refuses_a_bad_selector(desk) -> None:
    app, _adapter, provider = desk
    response = _get(app, "upstox", "a" * 300, token=_token())
    assert _answer(response) == {"body": {"error": "account_read_invalid"}, "status": 400}
    assert provider.calls == []


def test_never_echoes_a_broker_failure(desk) -> None:
    app, adapter, _provider = desk

    async def fails(session: Any) -> str:
        raise RuntimeError(f"upstream refused token {session.access_token}")

    adapter.market_feed_authorize = fails
    response = _get(app, token=_token())
    assert _answer(response) == _vector("feed_authorize_signed_out")
    assert ACCESS_TOKEN not in response.get_data(as_text=True)


def test_refuses_an_address_that_is_not_a_websocket(desk) -> None:
    app, adapter, _provider = desk

    async def plain(session: Any) -> str:
        return "https://feed.example.invalid/not-a-socket"

    adapter.market_feed_authorize = plain
    assert _answer(_get(app, token=_token())) == _vector("feed_authorize_signed_out")


def test_unavailable_without_a_router(desk) -> None:
    app, _adapter, _provider = desk
    app.config["BROKER_ROUTER"] = None
    assert _answer(_get(app, token=_token())) == _vector("feed_authorize_signed_out")
