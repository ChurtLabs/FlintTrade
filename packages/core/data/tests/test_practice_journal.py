"""Practice fills as journal rows.

Run with:
    python -m pytest packages/core/data/tests/test_practice_journal.py -q --import-mode=importlib
"""

from __future__ import annotations

from typing import Any

import pytest

from flinttrade_data.practice_journal import in_ist_days, journal_rows
from flinttrade_data.sandbox_engine import SandboxEngine

pytestmark = pytest.mark.unit

_INFY = ("INFY", "NSE", "MIS")


def _fill(action: str, quantity: int, price: float, at: float = 1_760_000_000.0) -> dict[str, Any]:
    return {
        "order_id": "P-1",
        "symbol": "INFY",
        "exchange": "NSE",
        "product": "MIS",
        "action": action,
        "quantity": quantity,
        "price": price,
        "strategy": "",
        "traded_at": at,
        "charges": 1.5,
    }


@pytest.mark.parametrize(
    ("fills", "net", "results"),
    [
        ([("BUY", 10, 100), ("BUY", 10, 110), ("SELL", 20, 108)], 0, [None, None, 60.0]),
        ([("SELL", 10, 100), ("SELL", 10, 110), ("BUY", 5, 100)], -15, [None, None, 25.0]),
        # Through flat: the part that closes has a result, the rest opens at the fill's price.
        ([("BUY", 10, 100), ("SELL", 15, 90), ("BUY", 5, 80)], 0, [None, -100.0, 50.0]),
        ([("SELL", 10, 100), ("BUY", 15, 90), ("SELL", 5, 95)], 0, [None, 100.0, 25.0]),
    ],
)
def test_the_result_is_on_the_closing_fill(fills: list, net: int, results: list) -> None:
    rows = journal_rows([_fill(*fill) for fill in fills], {_INFY: net})
    assert [row["pnl"] for row in rows] == results


def test_no_result_is_made_up_when_the_fills_do_not_explain_the_position() -> None:
    rows = journal_rows([_fill("SELL", 5, 90), _fill("BUY", 2, 80)], {_INFY: 7})
    assert [(row["pnl"], row["entry_price"]) for row in rows] == [(None, None)] * 2


def test_a_day_is_an_ist_day() -> None:
    late = 1_760_034_600.0  # 9 October 2025, 18:30 UTC: 10 October 00:00 IST
    rows = journal_rows([_fill("BUY", 1, 100, late - 1), _fill("BUY", 1, 100, late)], {_INFY: 2})
    assert len(in_ist_days(rows, "2025-10-09", "2025-10-09")) == 1
    assert len(in_ist_days(rows, "2025-10-10", "2025-10-10")) == 1
    assert in_ist_days(rows, "2025-10-01", "2025-10-31", "momentum") == []


def test_results_add_up_to_the_accounts_own() -> None:
    engine = SandboxEngine(db_path=":memory:")
    try:
        for action, quantity, price in (("BUY", 10, 100.0), ("BUY", 6, 104.0), ("SELL", 12, 99.0), ("SELL", 4, 107.0)):
            engine.place_order("INFY", "NSE", action, quantity, price, price_source="ltp")
        rows = engine.journal_fills("2000-01-01", "2999-12-31")
        assert len(rows) == 4
        assert sum(row["pnl"] or 0 for row in rows) == pytest.approx(engine.get_pnl()["realised"])
    finally:
        engine.close()
