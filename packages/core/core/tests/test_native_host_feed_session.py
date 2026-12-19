"""The engine host's private feed-session route, with no network.

``GET /api/v1/native/accounts/<adapter>/<account>/host-feed-session`` hands
the account's access token to ``flinttrade-host`` only: the host link secret
first (a plain 404 without it), then the desk's operator session through a
real ``BrokerRouter`` (the per-account ACL gate) to a stand-in adapter. The
host's own refusal of this path from any client is tested in
``crates/host/tests/prices.rs``.
"""

from __future__ import annotations

import logging
import time
from typing import Any

import pytest
from flask import Flask

from flinttrade_core.account_mutation_contracts import RegistrySessionUnavailable
from flinttrade_core.auth_routes import _create_token
from flinttrade_core.exceptions import SafetyBypassError
from flinttrade_core.native_account_routes import (
    HOST_LINK_ENV,
    HOST_LINK_HEADER,
    native_accounts_bp,
    take_host_link_secret,
)
from flinttrade_gateway.brokers._base import Session
from flinttrade_gateway.router import BrokerRouter

ROUTE = "/api/v1/native/accounts/{adapter}/{account}/host-feed-session"
ACCESS_TOKEN = "synthetic-access-token-for-the-host-only"
SECRET = "a" * 32 + "0123456789abcdef0123456789abcdef"
READ_SCOPES = ("admin.accounts.read",)


class _FeedAdapter:
    """Stands in for the Upstox adapter: it has a market feed."""

    broker_id = "upstox"

    def __init__(self) -> None:
        self.calls = 0

    async def market_feed_authorize(self, session: Any) -> str:  # pragma: no cover - never called
        self.calls += 1
        raise AssertionError("the route asks nothing of the broker")


class _Provider:
    """The ACL gate's shape: refuses unknown actors, then a signed-out account."""

    def __init__(self) -> None:
        self.signed_in = True
        self.expires_at = time.time() + 3600
        self.actors = ("nava",)
        self.calls: list[tuple[Any, str, str]] = []
        self.raises: Exception | None = None

    def __call__(self, request_ctx: Any, adapter_id: str, account_id: str) -> Session:
        self.calls.append((request_ctx, adapter_id, account_id))
        if self.raises is not None:
            raise self.raises
        if request_ctx.actor_id not in self.actors:
            raise SafetyBypassError("actor is not authorised for this account")
        if not self.signed_in:
            raise RegistrySessionUnavailable
        return Session(access_token=ACCESS_TOKEN, expires_at=self.expires_at, account_id=account_id,
                       adapter_id=adapter_id)


@pytest.fixture
def engine(backend_lease_proof):
    adapter = _FeedAdapter()
    provider = _Provider()
    app = Flask(__name__)
    app.register_blueprint(native_accounts_bp)
    app.config["BROKER_ROUTER"] = BrokerRouter(
        {"upstox": adapter, "dhan": object()}, provider, backend_lease_proof=backend_lease_proof
    )
    app.config["HOST_LINK_SECRET"] = SECRET
    return app, adapter, provider


def _get(
    app: Flask,
    adapter: str = "upstox",
    account: str = "main",
    *,
    token: str | None = None,
    link: str | None = SECRET,
):
    headers = {}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if link is not None:
        headers[HOST_LINK_HEADER] = link
    return app.test_client().get(ROUTE.format(adapter=adapter, account=account), headers=headers)


def _token(*, sub: str = "nava", scopes: tuple[str, ...] | None = READ_SCOPES) -> str:
    return _create_token(sub, scopes=scopes)


def _answer(response) -> dict[str, Any]:
    return {"body": response.get_json(), "status": response.status_code}


def test_the_host_gets_the_token_with_the_link_and_a_session(engine) -> None:
    app, adapter, provider = engine
    response = _get(app, token=_token())
    assert response.status_code == 200
    assert response.headers["Cache-Control"] == "no-store"
    body = response.get_json()
    assert body == {
        "status": "ok",
        "data": {"access_token": ACCESS_TOKEN, "expires_at": int(provider.expires_at)},
    }
    # Through the ACL gate as this operator, for this account; nothing asked of the broker.
    [(request_ctx, adapter_id, account_id)] = provider.calls
    assert (request_ctx.actor_id, request_ctx.actor_type, adapter_id, account_id) == (
        "nava", "human", "upstox", "main"
    )
    assert adapter.calls == 0


@pytest.mark.parametrize("link", [None, "", "wrong", SECRET[:-1], SECRET + "x", SECRET.upper()])
def test_without_the_link_secret_the_route_does_not_exist(engine, link) -> None:
    app, _adapter, provider = engine
    response = _get(app, token=_token(), link=link)
    assert _answer(response) == {"body": {"status": "error", "message": "Not found"}, "status": 404}
    assert ACCESS_TOKEN not in response.get_data(as_text=True)
    assert provider.calls == []


def test_without_a_secret_configured_nothing_gets_through(engine) -> None:
    app, _adapter, provider = engine
    for configured in ("", None, "short"):
        app.config["HOST_LINK_SECRET"] = configured
        for link in (SECRET, "", "short"):
            assert _get(app, token=_token(), link=link).status_code == 404
    assert provider.calls == []


def test_needs_the_desks_session_with_the_read_scope(engine) -> None:
    app, _adapter, provider = engine
    missing = _get(app)
    assert missing.status_code == 401
    assert missing.headers["Cache-Control"] == "no-store"
    narrowed = _get(app, token=_token(scopes=("admin.services.read",)))
    assert _answer(narrowed) == {"body": {"error": "account_read_unauthorised"}, "status": 403}
    assert _get(app, token="not-a-token").status_code == 401
    assert provider.calls == []
    outsider = _get(app, token=_token(sub="someone-else"))
    assert _answer(outsider) == {"body": {"error": "account_read_unauthorised"}, "status": 403}
    assert ACCESS_TOKEN not in outsider.get_data(as_text=True)


def test_a_signed_out_or_expired_account_is_a_typed_refusal(engine) -> None:
    app, _adapter, provider = engine
    provider.signed_in = False
    signed_out = _get(app, token=_token())
    assert _answer(signed_out) == {"body": {"error": "account_read_unavailable"}, "status": 409}
    provider.signed_in = True
    provider.expires_at = time.time() - 1
    expired = _get(app, token=_token())
    assert _answer(expired) == {"body": {"error": "account_read_unavailable"}, "status": 409}
    assert ACCESS_TOKEN not in expired.get_data(as_text=True)


def test_refuses_another_broker_and_a_bad_selector(engine) -> None:
    app, _adapter, provider = engine
    assert _answer(_get(app, "dhan", "main", token=_token())) == {
        "body": {"error": "account_read_unsupported"},
        "status": 409,
    }
    assert _answer(_get(app, "upstox", "a" * 300, token=_token())) == {
        "body": {"error": "account_read_invalid"},
        "status": 400,
    }
    assert provider.calls == []


def test_the_token_never_reaches_a_log_or_an_error(engine, caplog) -> None:
    app, _adapter, provider = engine
    caplog.set_level(logging.DEBUG)
    assert _get(app, token=_token()).status_code == 200
    provider.raises = RuntimeError(f"vault said {ACCESS_TOKEN}")
    failed = _get(app, token=_token())
    assert _answer(failed) == {"body": {"error": "account_read_unavailable"}, "status": 409}
    assert ACCESS_TOKEN not in failed.get_data(as_text=True)
    for record in caplog.records:
        assert ACCESS_TOKEN not in record.getMessage()
        assert ACCESS_TOKEN not in str(record.args)
        assert record.exc_text is None or ACCESS_TOKEN not in record.exc_text


def test_the_secret_leaves_the_environment_when_taken(monkeypatch) -> None:
    monkeypatch.setenv(HOST_LINK_ENV, SECRET)
    assert take_host_link_secret() == SECRET
    assert take_host_link_secret() == ""
    monkeypatch.setenv(HOST_LINK_ENV, "too-short")
    assert take_host_link_secret() == ""


def test_unavailable_without_a_router(engine) -> None:
    app, _adapter, _provider = engine
    app.config["BROKER_ROUTER"] = None
    assert _answer(_get(app, token=_token())) == {"body": {"error": "account_read_unavailable"}, "status": 409}
