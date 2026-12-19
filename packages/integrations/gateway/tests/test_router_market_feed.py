"""BrokerRouter's market-feed reads: the ACL gate first, then the adapter."""

from __future__ import annotations

from datetime import datetime, timezone
from typing import Any

import pytest

from flinttrade_core.exceptions import SafetyBypassError, UnsupportedCapabilityError
from flinttrade_engine.request_context import RequestContext
from flinttrade_gateway.brokers._base import Session
from flinttrade_gateway.router import BrokerRouter

pytestmark = pytest.mark.unit

ADDRESS = "wss://feed.example.invalid/market-data-feeder/v3/feeds?code=synthetic"


def _request_ctx(actor_id: str = "user-1") -> RequestContext:
    return RequestContext(jti="jti-1", actor_type="human", actor_id=actor_id, mode="practice")


class _Adapter:
    broker_id = "upstox"

    def __init__(self) -> None:
        self.sessions: list[Any] = []

    async def market_feed_authorize(self, session: Any) -> str:
        self.sessions.append(session)
        return ADDRESS


def _provider(request_ctx: RequestContext, adapter_id: str, account_id: str) -> Session:
    if request_ctx.actor_id != "user-1":
        raise SafetyBypassError("actor is not authorised")
    return Session(
        access_token="tok",
        expires_at=datetime.now(tz=timezone.utc).timestamp() + 3600,
        account_id=account_id,
        adapter_id=adapter_id,
    )


async def test_hands_the_session_over_only_through_the_acl_gate(*, backend_lease_factory) -> None:
    adapter = _Adapter()
    router = BrokerRouter({"upstox": adapter}, _provider, backend_lease_proof=backend_lease_factory())
    session = await router.market_feed_session(_request_ctx(), adapter_id="upstox", account_id="main")
    assert (session.access_token, session.adapter_id, session.account_id) == ("tok", "upstox", "main")
    # Nothing is asked of the broker.
    assert adapter.sessions == []

    with pytest.raises(SafetyBypassError):
        await router.market_feed_session(_request_ctx("other"), adapter_id="upstox", account_id="main")


async def test_an_adapter_without_a_feed_is_refused_before_any_session(*, backend_lease_factory) -> None:
    looked_up: list[str] = []

    def provider(request_ctx: RequestContext, adapter_id: str, account_id: str) -> Session:
        looked_up.append(adapter_id)
        return _provider(request_ctx, adapter_id, account_id)

    class _Bare:
        broker_id = "dhan"

    router = BrokerRouter({"dhan": _Bare()}, provider, backend_lease_proof=backend_lease_factory())
    with pytest.raises(UnsupportedCapabilityError):
        await router.market_feed_session(_request_ctx(), adapter_id="dhan", account_id="main")
    with pytest.raises(UnsupportedCapabilityError):
        await router.market_feed_session(_request_ctx(), adapter_id="nobody", account_id="main")
    assert looked_up == []


async def test_reads_the_feed_instruments_through_the_acl_gate(*, backend_lease_factory) -> None:
    from datetime import date

    calls: list[tuple[Any, str, date]] = []

    class _Keys(_Adapter):
        async def feed_instruments(self, session: Any, underlying: str, *, today: date) -> dict:
            calls.append((session, underlying, today))
            return {"underlying": underlying}

    router = BrokerRouter({"upstox": _Keys()}, _provider, backend_lease_proof=backend_lease_factory())
    today = date(2026, 12, 21)
    book = await router.market_feed_instruments(
        _request_ctx(), adapter_id="upstox", account_id="main", underlying="NIFTY", today=today
    )
    assert book == {"underlying": "NIFTY"}
    assert [(s.account_id, u, t) for s, u, t in calls] == [("main", "NIFTY", today)]
    with pytest.raises(SafetyBypassError):
        await router.market_feed_instruments(
            _request_ctx("other"), adapter_id="upstox", account_id="main", underlying="NIFTY", today=today
        )
    assert len(calls) == 1

    class _Bare:
        broker_id = "dhan"

    bare = BrokerRouter({"dhan": _Bare()}, _provider, backend_lease_proof=backend_lease_factory())
    with pytest.raises(UnsupportedCapabilityError):
        await bare.market_feed_instruments(
            _request_ctx(), adapter_id="dhan", account_id="main", underlying="NIFTY", today=today
        )
