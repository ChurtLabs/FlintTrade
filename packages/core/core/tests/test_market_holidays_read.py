"""The year's exchange holidays are read without a broker account."""

from __future__ import annotations

from datetime import datetime
from typing import Any
from zoneinfo import ZoneInfo

import httpx
import pytest

from flinttrade_core import broker_client
from flinttrade_core.broker_client import BrokerClient, normalise_holiday_dates
from flinttrade_core.exceptions import APIError

pytestmark = pytest.mark.unit

_YEAR = datetime.now(ZoneInfo("Asia/Kolkata")).year


def _answer(year: int = _YEAR) -> dict[str, Any]:
    closed = ["NFO", "CDS", "BSE", "BCD", "MCX", "NSE", "BFO"]
    row = {"description": "Republic Day", "holiday_type": "TRADING_HOLIDAY", "open_exchanges": []}
    return {"status": "success", "data": [{**row, "date": f"{year}-01-26", "closed_exchanges": closed}]}


def _serve(monkeypatch: pytest.MonkeyPatch, answers: list[httpx.Response]) -> list[httpx.Request]:
    seen: list[httpx.Request] = []

    def handle(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return answers.pop(0)

    real = httpx.AsyncClient
    monkeypatch.setattr(
        broker_client.httpx, "AsyncClient", lambda **kw: real(transport=httpx.MockTransport(handle), **kw)
    )
    return seen


async def test_reads_once_without_an_account(monkeypatch: pytest.MonkeyPatch) -> None:
    seen = _serve(monkeypatch, [httpx.Response(200, json=_answer())])
    client = BrokerClient()
    first = await client.holidays(year=str(_YEAR), allow_legacy_fallback=True)
    assert await client.holidays() is first
    assert normalise_holiday_dates(first, "NSE") == [f"{_YEAR}-01-26"]
    assert [str(request.url) for request in seen] == [broker_client.HOLIDAYS_URL]
    assert "authorization" not in seen[0].headers


@pytest.mark.parametrize(
    "answer",
    [
        httpx.Response(401, json={"status": "error"}),
        httpx.Response(200, text="<html>"),
        httpx.Response(200, json={"status": "success", "data": []}),
        httpx.Response(200, json=_answer(_YEAR - 1)),
    ],
)
async def test_a_bad_answer_is_refused_and_asked_again(
    monkeypatch: pytest.MonkeyPatch, answer: httpx.Response
) -> None:
    _serve(monkeypatch, [answer, httpx.Response(200, json=_answer())])
    client = BrokerClient()
    with pytest.raises(APIError):
        await client.holidays()
    assert await client.holidays() == _answer()


async def test_another_year_is_not_answered_with_this_one(monkeypatch: pytest.MonkeyPatch) -> None:
    seen = _serve(monkeypatch, [])
    with pytest.raises(APIError, match="current year only"):
        await BrokerClient().holidays(year=str(_YEAR + 1))
    assert seen == []
