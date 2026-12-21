"""The sandbox tells its listeners about every fill that closes quantity.

The Practice overtrading guard listens here for its loss streak.
"""

from __future__ import annotations

import pytest

from flinttrade_data.sandbox_engine import SandboxEngine


@pytest.fixture
def engine() -> SandboxEngine:
    return SandboxEngine(db_path=":memory:")


@pytest.mark.unit
def test_only_closing_fills_are_reported_with_their_gross_realised_pnl(engine: SandboxEngine) -> None:
    seen: list[tuple[str, float]] = []
    engine.add_trade_result_listener(lambda symbol, pnl: seen.append((symbol, pnl)))

    engine.place_order("INFY", "NSE", "BUY", 10, 100.0)
    assert seen == []
    engine.place_order("INFY", "NSE", "SELL", 4, 98.0)
    engine.place_order("INFY", "NSE", "SELL", 6, 103.0)
    assert seen == [("INFY", pytest.approx(-8.0)), ("INFY", pytest.approx(18.0))]

    # A position closed at its own price is a breakeven result, not a loss.
    engine.place_order("TCS", "NSE", "BUY", 2, 50.0)
    engine.place_order("TCS", "NSE", "SELL", 2, 50.0)
    assert seen[-1] == ("TCS", pytest.approx(0.0))


@pytest.mark.unit
def test_a_listener_is_added_once_and_its_error_never_breaks_the_fill(engine: SandboxEngine) -> None:
    calls: list[str] = []

    def broken(symbol: str, _pnl: float) -> None:
        calls.append(symbol)
        raise RuntimeError("listener fault")

    engine.add_trade_result_listener(broken)
    engine.add_trade_result_listener(broken)
    engine.place_order("INFY", "NSE", "BUY", 1, 100.0)
    result = engine.place_order("INFY", "NSE", "SELL", 1, 99.0)
    assert result["status"] == "COMPLETE"
    assert calls == ["INFY"]
    assert sum(int(row["net_qty"]) for row in engine.get_positions()) == 0
