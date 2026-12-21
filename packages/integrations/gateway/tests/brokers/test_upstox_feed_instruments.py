"""UpstoxAdapter.feed_instruments: the keys the desk's live prices need, from
stand-in SDK answers (no network)."""

from __future__ import annotations

from datetime import date
from typing import Any

import pytest

from flinttrade_core.exceptions import BrokerError
from flinttrade_gateway.brokers.upstox import UpstoxAdapter

pytestmark = pytest.mark.unit

_OK = {"status": "success"}
INDEX = "NSE_INDEX|Nifty 50"
TODAY = date(2026, 12, 21)


def _option(
    key: str, strike: float, kind: str, expiry: str, underlying: str = INDEX, lot_size: Any = 75
) -> dict[str, Any]:
    return {
        "lot_size": lot_size,
        "instrument_key": key,
        "trading_symbol": f"NIFTY {int(strike)} {kind}",
        "segment": "NSE_FO",
        "instrument_type": kind,
        "expiry": expiry,
        "strike_price": strike,
        "underlying_key": underlying,
    }


def _future(key: str, expiry: str, underlying: str = INDEX, lot_size: Any = 65) -> dict[str, Any]:
    return {
        "lot_size": lot_size,
        "instrument_key": key,
        "trading_symbol": f"NIFTY FUT {expiry}",
        "segment": "NSE_FO",
        "instrument_type": "FUT",
        "expiry": expiry,
        "underlying_key": underlying,
    }


class _Client:
    def __init__(self, options: list[dict[str, Any]], futures: list[dict[str, Any]]) -> None:
        self.options = options
        self.futures = futures
        self.calls: list[tuple[Any, ...]] = []

    def option_contracts(self, instrument_key: str, expiry_date: str | None = None) -> dict[str, Any]:
        self.calls.append(("option_contracts", instrument_key, expiry_date))
        return {**_OK, "data": self.options}

    def search_instruments(self, query: str, *, page_number: int = 1, records: int = 30, **filters: str):
        self.calls.append(("search", query, page_number, records, tuple(sorted(filters.items()))))
        rows = self.futures
        return {
            **_OK,
            "data": rows,
            "meta_data": {
                "page": {
                    "page_number": 1,
                    "records": 30,
                    "total_records": len(rows),
                    "total_pages": 1 if rows else 0,
                }
            },
        }


def _adapter(client: _Client) -> UpstoxAdapter:
    return UpstoxAdapter(
        client_factory=lambda _session: client,
        instrument_resolver=lambda _symbol, _exchange: INDEX,
    )


async def _read(client: _Client) -> dict[str, Any]:
    adapter = _adapter(client)
    session = await adapter.login({"client_id": "C1", "access_token": "TOK"})
    return await adapter.feed_instruments(session, "nifty", today=TODAY)


def _options() -> list[dict[str, Any]]:
    return [
        # An expiry already past, the nearest one and a later one.
        _option("NSE_FO|40000", 26000.0, "CE", "2026-12-15"),
        _option("NSE_FO|50113", 26000.0, "PE", "2026-12-22"),
        _option("NSE_FO|50110", 25950.0, "CE", "2026-12-22"),
        _option("NSE_FO|50112", 26000.0, "CE", "2026-12-22"),
        _option("NSE_FO|50111", 25950.0, "PE", "2026-12-22"),
        _option("NSE_FO|60000", 26000.0, "CE", "2026-12-29"),
    ]


def _futures() -> list[dict[str, Any]]:
    return [
        _future("NSE_FO|49229", "2026-12-29"),
        _future("NSE_FO|49230", "2027-01-26"),
        _future("NSE_FO|40001", "2026-11-24"),
        # Another index's future that the search also finds.
        _future("NSE_FO|35001", "2026-12-24", underlying="NSE_INDEX|Nifty Bank"),
    ]


async def test_reads_the_index_the_nearest_future_and_the_nearest_options() -> None:
    client = _Client(_options(), _futures())
    book = await _read(client)
    assert book == {
        "underlying": "NIFTY",
        "index": {"instrument_key": INDEX},
        "future": {"instrument_key": "NSE_FO|49229", "expiry": "2026-12-29", "lot_size": 65},
        "options": {
            "expiry": "2026-12-22",
            "lot_size": 75,
            "contracts": [
                {"strike": "25950", "kind": "CE", "instrument_key": "NSE_FO|50110"},
                {"strike": "25950", "kind": "PE", "instrument_key": "NSE_FO|50111"},
                {"strike": "26000", "kind": "CE", "instrument_key": "NSE_FO|50112"},
                {"strike": "26000", "kind": "PE", "instrument_key": "NSE_FO|50113"},
            ],
        },
    }
    assert client.calls == [
        ("option_contracts", INDEX, None),
        (
            "search",
            "NIFTY",
            1,
            30,
            (("exchanges", "NSE"), ("instrument_types", "FUT"), ("segments", "FO")),
        ),
    ]


async def test_on_expiry_day_that_day_still_counts() -> None:
    client = _Client(
        [_option("NSE_FO|1", 26000.0, "CE", "2026-12-21")],
        [_future("NSE_FO|2", "2026-12-21")],
    )
    book = await _read(client)
    assert book["options"]["expiry"] == "2026-12-21"
    assert book["future"]["expiry"] == "2026-12-21"


@pytest.mark.parametrize(
    ("options", "futures"),
    [
        # No option contract on or after today.
        ([_option("NSE_FO|1", 26000.0, "CE", "2026-12-15")], _futures()),
        # Options naming two indices.
        (
            [_option("NSE_FO|1", 26000.0, "CE", "2026-12-22"),
             _option("NSE_FO|2", 26000.0, "PE", "2026-12-22", underlying="NSE_INDEX|Nifty Bank")],
            _futures(),
        ),
        # Two keys at one strike.
        (
            [_option("NSE_FO|1", 26000.0, "CE", "2026-12-22"),
             _option("NSE_FO|2", 26000.0, "CE", "2026-12-22")],
            _futures(),
        ),
        # No future of this index.
        (_options(), [_future("NSE_FO|35001", "2026-12-24", underlying="NSE_INDEX|Nifty Bank")]),
        # Two futures for one expiry.
        (_options(), [_future("NSE_FO|3", "2026-12-29"), _future("NSE_FO|4", "2026-12-29")]),
        # Two lot sizes on the nearest option expiry.
        (
            [_option("NSE_FO|1", 26000.0, "CE", "2026-12-22"),
             _option("NSE_FO|2", 26000.0, "PE", "2026-12-22", lot_size=65)],
            _futures(),
        ),
        # An option or the future with no lot size, a zero or a flag.
        ([_option("NSE_FO|1", 26000.0, "CE", "2026-12-22", lot_size=None)], _futures()),
        ([_option("NSE_FO|1", 26000.0, "CE", "2026-12-22", lot_size=0)], _futures()),
        (_options(), [_future("NSE_FO|49229", "2026-12-29", lot_size=None)]),
        (_options(), [_future("NSE_FO|49229", "2026-12-29", lot_size=True)]),
    ],
)
async def test_refuses_what_it_cannot_read_unambiguously(options, futures) -> None:
    with pytest.raises(BrokerError):
        await _read(_Client(options, futures))
