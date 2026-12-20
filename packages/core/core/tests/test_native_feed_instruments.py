"""The Upstox instrument keys route for the desk's live prices, with no network.

``GET /api/v1/native/accounts/<adapter>/<account>/feed-instruments`` goes
through a real ``BrokerRouter`` (the per-account ACL gate and the data
throttle) to a stand-in adapter. The answers are the ones the desk replays in
``crates/view/tests/vectors/engine/feed_instruments*.json``.
"""

from __future__ import annotations

import json
from datetime import date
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

ROUTE = "/api/v1/native/accounts/{adapter}/{account}/feed-instruments"
ACCESS_TOKEN = "synthetic-access-token-never-sent"
VECTORS = Path(__file__).resolve().parents[4] / "crates" / "view" / "tests" / "vectors" / "engine"
READ_SCOPES = ("admin.accounts.read",)


def _vector(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


def _book() -> dict[str, Any]:
    return json.loads(json.dumps(_vector("feed_instruments")["body"]["data"]))


class _KeysAdapter:
    """Stands in for the Upstox adapter's one instrument-keys verb."""

    broker_id = "upstox"

    def __init__(self) -> None:
        self.calls: list[tuple[Any, str, date]] = []
        self.answer: Any = _book()

    async def feed_instruments(self, session: Any, underlying: str, *, today: date) -> Any:
        self.calls.append((session, underlying, today))
        return self.answer


class _Provider:
    def __init__(self, *, signed_in: bool = True) -> None:
        self.signed_in = signed_in
        self.calls: list[tuple[Any, str, str]] = []

    def __call__(self, request_ctx: Any, adapter_id: str, account_id: str) -> Session:
        self.calls.append((request_ctx, adapter_id, account_id))
        if request_ctx.actor_id != "nava":
            raise SafetyBypassError("actor is not authorised for this account")
        if not self.signed_in:
            raise RegistrySessionUnavailable
        return Session(access_token=ACCESS_TOKEN, expires_at=4_102_444_800.0, account_id=account_id,
                       adapter_id=adapter_id)


@pytest.fixture
def desk(backend_lease_proof):
    adapter = _KeysAdapter()
    provider = _Provider()
    app = Flask(__name__)
    app.register_blueprint(native_accounts_bp)
    app.config["BROKER_ROUTER"] = BrokerRouter(
        {"upstox": adapter, "dhan": object()}, provider, backend_lease_proof=backend_lease_proof
    )
    return app, adapter, provider


def _get(app: Flask, adapter: str = "upstox", account: str = "main", *, token: str | None = None,
         query: str = ""):
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    return app.test_client().get(ROUTE.format(adapter=adapter, account=account) + query, headers=headers)


def _token(*, sub: str = "nava", scopes: tuple[str, ...] | None = READ_SCOPES) -> str:
    return _create_token(sub, scopes=scopes)


def _answer(response) -> dict[str, Any]:
    return {"body": response.get_json(), "status": response.status_code}


def test_answers_the_keys_for_the_index(desk) -> None:
    app, adapter, provider = desk
    response = _get(app, token=_token())
    assert _answer(response) == _vector("feed_instruments")
    assert response.headers["Cache-Control"] == "no-store"
    assert ACCESS_TOKEN not in response.get_data(as_text=True)
    [(session, underlying, today)] = adapter.calls
    assert (session.access_token, underlying) == (ACCESS_TOKEN, "NIFTY")
    assert isinstance(today, date)
    [(request_ctx, adapter_id, account_id)] = provider.calls
    assert (request_ctx.actor_id, adapter_id, account_id) == ("nava", "upstox", "main")
    # NIFTY is the default; naming it gives the same answer.
    assert _answer(_get(app, token=_token(), query="?underlying=nifty")) == _vector("feed_instruments")


def test_refuses_another_underlying_before_any_session(desk) -> None:
    app, adapter, provider = desk
    response = _get(app, token=_token(), query="?underlying=BANKNIFTY")
    assert _answer(response) == _vector("feed_instruments_invalid")
    assert provider.calls == [] and adapter.calls == []


def test_refuses_another_broker_and_a_signed_out_account(desk) -> None:
    app, adapter, provider = desk
    assert _answer(_get(app, "dhan", token=_token())) == _vector("feed_read_unsupported")
    provider.signed_in = False
    assert _answer(_get(app, token=_token())) == _vector("feed_read_unavailable")
    assert adapter.calls == []


def test_needs_the_read_scope_and_the_accounts_acl(desk) -> None:
    app, adapter, _provider = desk
    assert _get(app).status_code == 401
    narrowed = _get(app, token=_token(scopes=("admin.services.read",)))
    assert _answer(narrowed) == {"body": {"error": "account_read_unauthorised"}, "status": 403}
    other = _get(app, token=_token(sub="someone-else"))
    assert _answer(other) == {"body": {"error": "account_read_unauthorised"}, "status": 403}
    assert adapter.calls == []


def test_never_echoes_a_broker_failure(desk) -> None:
    app, adapter, _provider = desk

    async def fails(session: Any, underlying: str, *, today: date) -> Any:
        raise RuntimeError(f"upstream refused token {session.access_token}")

    adapter.feed_instruments = fails
    response = _get(app, token=_token())
    assert _answer(response) == _vector("feed_read_unavailable")
    assert ACCESS_TOKEN not in response.get_data(as_text=True)


@pytest.mark.parametrize(
    "spoil",
    [
        lambda book: book.update(underlying="BANKNIFTY"),
        lambda book: book["index"].update(instrument_key="NSE_EQ|INE002A01018"),
        lambda book: book["future"].update(instrument_key="NSE_FO|"),
        lambda book: book["future"].update(expiry="soon"),
        lambda book: book["options"].update(contracts=[]),
        lambda book: book["options"]["contracts"][0].update(strike="25950.5"),
        lambda book: book["options"]["contracts"][0].update(kind="FUT"),
        lambda book: book["options"]["contracts"][0].update(instrument_key="NSE_FO|1|2"),
        lambda book: book["options"].pop("expiry"),
        lambda book: book["future"].pop("lot_size"),
        lambda book: book["future"].update(lot_size=0),
        lambda book: book["future"].update(lot_size=True),
        lambda book: book["future"].update(lot_size="65"),
        lambda book: book["options"].update(lot_size=65.0),
        lambda book: book["options"].update(lot_size=-65),
        lambda book: book["options"].pop("lot_size"),
    ],
)
def test_an_answer_out_of_shape_is_unavailable(desk, spoil) -> None:
    app, adapter, _provider = desk
    book = _book()
    spoil(book)
    adapter.answer = book
    assert _answer(_get(app, token=_token())) == _vector("feed_read_unavailable")


def test_extra_fields_from_the_adapter_never_leave(desk) -> None:
    app, adapter, _provider = desk
    book = _book()
    book["session"] = ACCESS_TOKEN
    book["options"]["contracts"][0]["lot_size"] = 75
    adapter.answer = book
    response = _get(app, token=_token())
    assert _answer(response) == _vector("feed_instruments")
    assert ACCESS_TOKEN not in response.get_data(as_text=True)
