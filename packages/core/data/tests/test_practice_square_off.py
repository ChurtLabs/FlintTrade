"""Practice closes open intraday (MIS) positions at the configured square-off time.

Run with:
    python -m pytest packages/core/data/tests/test_practice_square_off.py -q --import-mode=importlib
"""

from __future__ import annotations

from datetime import date, datetime, timedelta
from pathlib import Path
from unittest.mock import MagicMock

import pytest

from flinttrade_data import sandbox_engine as sandbox_mod
from flinttrade_data.practice_square_off import make_practice_square_off_check
from flinttrade_data.sandbox_engine import SQUARE_OFF_STRATEGY, SandboxEngine
from flinttrade_data.state_store import IST
from flinttrade_engine.scheduler import TimeScheduler

# A Monday; the equity and commodity times below are set on each book.
_DAY = date(2026, 12, 21)
_EQUITY_CUTOFF = "15:00"
_COMMODITY_CUTOFF = "23:00"


def _at(hour: int, minute: int, second: int = 0, day: date = _DAY) -> datetime:
    return datetime(day.year, day.month, day.day, hour, minute, second, tzinfo=IST)


def _always_trading(_exchange: str, _day: date) -> bool:
    return True


def _book(path: str = ":memory:") -> SandboxEngine:
    engine = SandboxEngine(db_path=path)
    engine.update_config(squareoff_time=_EQUITY_CUTOFF, mcx_squareoff_time=_COMMODITY_CUTOFF)
    return engine


def _mark(
    monkeypatch: pytest.MonkeyPatch, engine: SandboxEngine, exchange: str, symbol: str, ltp: float, at: datetime
) -> None:
    """Feed one live tick as if it arrived at ``at``."""
    with monkeypatch.context() as patch:
        patch.setattr(sandbox_mod.time, "time", lambda: at.timestamp())
        engine.process_tick(exchange, symbol, ltp)


def _net(engine: SandboxEngine, symbol: str, product: str = "MIS") -> int:
    for position in engine.get_all_positions():
        if position["symbol"] == symbol and position["product"] == product:
            return int(position["net_qty"])
    return 0


def _square_off_trades(engine: SandboxEngine) -> list[dict]:
    return [trade for trade in engine.get_trades() if trade["strategy"] == SQUARE_OFF_STRATEGY]


@pytest.mark.unit
class TestSquareOffTime:
    def test_closes_open_mis_at_the_live_price_once_the_time_passes(self, monkeypatch: pytest.MonkeyPatch) -> None:
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            engine.place_order("TCS", "NSE", "BUY", 5, 2_000.0)
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
            _mark(monkeypatch, engine, "NSE", "TCS", 1_990.0, _at(15, 0, 25))

            result = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 0, 30))

            assert {(fill["symbol"], fill["action"], fill["quantity"], fill["price"]) for fill in result["closed"]} == {
                ("INFY", "SELL", 10, 1_010.0),
                ("TCS", "SELL", 5, 1_990.0),
            }
            assert all(fill["reason"] == "square-off" for fill in result["closed"])
            assert result["needs_price"] == []
            assert _net(engine, "INFY") == 0
            assert _net(engine, "TCS") == 0
            trades = _square_off_trades(engine)
            assert len(trades) == 2
            orders = [order for order in engine.get_all_orders() if order["strategy"] == SQUARE_OFF_STRATEGY]
            assert {order["status"] for order in orders} == {"COMPLETE"}
            assert engine.get_pnl()["realised"] == pytest.approx(50.0)
        finally:
            engine.close()

    def test_nothing_closes_before_the_time(self, monkeypatch: pytest.MonkeyPatch) -> None:
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            engine.place_order("INFY", "NSE", "BUY", 1, 900.0, order_type="LIMIT")
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(14, 59, 30))

            result = engine.square_off_intraday(trading_day=_always_trading, now=_at(14, 59, 59))

            assert result == {"closed": [], "cancelled": [], "needs_price": [], "skipped": []}
            assert _net(engine, "INFY") == 10
            assert [order["status"] for order in engine.get_all_orders() if order["status"] == "PENDING"] == ["PENDING"]
        finally:
            engine.close()

    def test_a_changed_square_off_time_is_the_one_used(self, monkeypatch: pytest.MonkeyPatch) -> None:
        engine = _book()
        try:
            engine.update_config(squareoff_time="14:30")
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            _mark(monkeypatch, engine, "NSE", "INFY", 1_005.0, _at(14, 30, 5))

            result = engine.square_off_intraday(trading_day=_always_trading, now=_at(14, 30, 10))

            assert len(result["closed"]) == 1
            assert _net(engine, "INFY") == 0
        finally:
            engine.close()

    def test_commodity_positions_wait_for_the_commodity_time(self, monkeypatch: pytest.MonkeyPatch) -> None:
        engine = _book()
        try:
            engine.place_order("CRUDEOIL26JANFUT", "MCX", "BUY", 1, 6_000.0)
            _mark(monkeypatch, engine, "MCX", "CRUDEOIL26JANFUT", 6_010.0, _at(15, 30))

            early = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 30, 10))
            assert early["closed"] == []
            assert _net(engine, "CRUDEOIL26JANFUT") == 1

            _mark(monkeypatch, engine, "MCX", "CRUDEOIL26JANFUT", 6_020.0, _at(23, 0, 5))
            late = engine.square_off_intraday(trading_day=_always_trading, now=_at(23, 0, 10))
            assert [fill["price"] for fill in late["closed"]] == [6_020.0]
            assert _net(engine, "CRUDEOIL26JANFUT") == 0
        finally:
            engine.close()


@pytest.mark.unit
class TestOnlyIntraday:
    def test_nrml_and_cnc_stay_open_and_only_resting_mis_orders_are_cancelled(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0, "MIS")
            engine.place_order("INFY", "NSE", "BUY", 4, 1_000.0, "CNC")
            engine.place_order("NIFTY26JANFUT", "NFO", "BUY", 1, 24_000.0, "NRML")
            resting_mis = engine.place_order("TCS", "NSE", "BUY", 1, 1_500.0, "MIS", order_type="LIMIT")
            resting_nrml = engine.place_order("NIFTY26JANFUT", "NFO", "BUY", 1, 23_000.0, "NRML", order_type="LIMIT")
            assert resting_mis["status"] == resting_nrml["status"] == "PENDING"
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
            _mark(monkeypatch, engine, "NFO", "NIFTY26JANFUT", 24_050.0, _at(15, 0, 20))

            result = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 0, 30))

            assert [(fill["symbol"], fill["product"]) for fill in result["closed"]] == [("INFY", "MIS")]
            assert result["cancelled"] == [resting_mis["order_id"]]
            assert _net(engine, "INFY", "MIS") == 0
            assert _net(engine, "INFY", "CNC") == 4
            assert _net(engine, "NIFTY26JANFUT", "NRML") == 1
            statuses = {order["order_id"]: order["status"] for order in engine.get_all_orders()}
            assert statuses[resting_mis["order_id"]] == "CANCELLED"
            assert statuses[resting_nrml["order_id"]] == "PENDING"
        finally:
            engine.close()


@pytest.mark.unit
class TestOncePerDay:
    def test_a_second_check_changes_nothing_and_a_later_mis_position_closes_on_the_next(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
            first = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 0, 30))
            assert len(first["closed"]) == 1
            trades_after_first = len(engine.get_trades())

            again = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 1, 30))
            assert again == {"closed": [], "cancelled": [], "needs_price": [], "skipped": []}
            assert len(engine.get_trades()) == trades_after_first
            assert len(_square_off_trades(engine)) == 1

            engine.place_order("SBIN", "NSE", "BUY", 3, 800.0)
            _mark(monkeypatch, engine, "NSE", "SBIN", 805.0, _at(15, 2, 10))
            later = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 2, 30))
            assert [fill["symbol"] for fill in later["closed"]] == ["SBIN"]
            assert _net(engine, "SBIN") == 0
            assert len(_square_off_trades(engine)) == 2
        finally:
            engine.close()

    def test_safe_across_a_restart(self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
        path = str(tmp_path / "state.sqlite")
        engine = _book(path)
        engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
        engine.place_order("TCS", "NSE", "BUY", 2, 2_000.0)
        _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
        first = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 0, 30))
        # TCS had no live price: it stays open and waits.
        assert [fill["symbol"] for fill in first["closed"]] == ["INFY"]
        assert first["needs_price"] == ["NSE:TCS"]
        engine.close()

        reopened = SandboxEngine(db_path=path)
        try:
            assert reopened.config.squareoff_time == _EQUITY_CUTOFF
            _mark(monkeypatch, reopened, "NSE", "TCS", 1_995.0, _at(15, 3, 0))
            after = reopened.square_off_intraday(trading_day=_always_trading, now=_at(15, 3, 10))
            assert [fill["symbol"] for fill in after["closed"]] == ["TCS"]
            assert len(_square_off_trades(reopened)) == 2

            repeat = reopened.square_off_intraday(trading_day=_always_trading, now=_at(15, 4, 0))
            assert repeat["closed"] == []
            assert len(_square_off_trades(reopened)) == 2
        finally:
            reopened.close()


@pytest.mark.unit
class TestTradingDays:
    def test_holiday_and_weekend_are_skipped_by_the_session_calendar(self, monkeypatch: pytest.MonkeyPatch) -> None:
        calendar = TimeScheduler()
        calendar.set_holidays(
            {
                "status": "success",
                "year": 2026,
                "timezone": "Asia/Kolkata",
                "data": [
                    {
                        "date": "2026-12-25",
                        "description": "Christmas",
                        "holiday_type": "TRADING_HOLIDAY",
                        "closed_exchanges": ["NSE", "BSE", "NFO", "BFO", "MCX"],
                        "open_exchanges": [],
                    }
                ],
            },
            year="2026",
        )
        holiday = date(2026, 12, 25)
        sunday = date(2026, 12, 27)
        assert calendar.is_trading_day("NSE", on=_DAY)
        assert not calendar.is_trading_day("NSE", on=holiday)
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            for day in (holiday, sunday):
                at = _at(15, 0, 30, day=day)
                _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, at - timedelta(seconds=5))
                result = engine.square_off_intraday(trading_day=calendar.is_trading_day, now=at)
                assert result["closed"] == []
                assert result["skipped"] == ["NSE"]
                assert _net(engine, "INFY") == 10

            at = _at(15, 0, 30, day=date(2026, 12, 28))
            _mark(monkeypatch, engine, "NSE", "INFY", 1_012.0, at - timedelta(seconds=5))
            result = engine.square_off_intraday(trading_day=calendar.is_trading_day, now=at)
            assert [fill["price"] for fill in result["closed"]] == [1_012.0]
        finally:
            engine.close()

    def test_an_unreadable_calendar_closes_nothing(self, monkeypatch: pytest.MonkeyPatch) -> None:
        def broken(_exchange: str, _day: date) -> bool:
            raise RuntimeError("calendar unavailable")

        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
            result = engine.square_off_intraday(trading_day=broken, now=_at(15, 0, 30))
            assert result["closed"] == []
            assert result["skipped"] == ["NSE"]
            assert _net(engine, "INFY") == 10
        finally:
            engine.close()


@pytest.mark.unit
class TestLivePriceOnly:
    def test_no_price_means_no_close_until_a_live_tick_arrives(self, monkeypatch: pytest.MonkeyPatch) -> None:
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)

            unpriced = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 0, 30))
            assert unpriced["closed"] == []
            assert unpriced["needs_price"] == ["NSE:INFY"]
            assert _net(engine, "INFY") == 10

            # A mark from long before is not a live price.
            _mark(monkeypatch, engine, "NSE", "INFY", 1_050.0, _at(13, 0))
            stale = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 1, 0))
            assert stale["closed"] == []
            assert stale["needs_price"] == ["NSE:INFY"]
            assert _net(engine, "INFY") == 10

            _mark(monkeypatch, engine, "NSE", "INFY", 1_008.0, _at(15, 1, 50))
            priced = engine.square_off_intraday(trading_day=_always_trading, now=_at(15, 2, 0))
            assert [fill["price"] for fill in priced["closed"]] == [1_008.0]
            assert priced["needs_price"] == []
            assert _net(engine, "INFY") == 0
        finally:
            engine.close()


@pytest.mark.unit
class TestCheck:
    def test_the_check_closes_through_the_practice_book(self, monkeypatch: pytest.MonkeyPatch) -> None:
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
            check = make_practice_square_off_check(
                lambda: engine, lambda: _always_trading, clock=lambda: _at(15, 0, 30)
            )
            result = check()
            assert result is not None
            assert len(result["closed"]) == 1
            assert _net(engine, "INFY") == 0
        finally:
            engine.close()

    def test_never_acts_on_anything_but_the_practice_book(self) -> None:
        live_book = MagicMock()
        check = make_practice_square_off_check(lambda: live_book, lambda: _always_trading, clock=lambda: _at(15, 0, 30))
        assert check() is None
        live_book.square_off_intraday.assert_not_called()
        live_book.square_off_all.assert_not_called()
        live_book.place_order.assert_not_called()
        assert live_book.method_calls == []

    def test_no_book_or_no_calendar_does_nothing(self, monkeypatch: pytest.MonkeyPatch) -> None:
        assert make_practice_square_off_check(lambda: None, lambda: _always_trading)() is None
        engine = _book()
        try:
            engine.place_order("INFY", "NSE", "BUY", 10, 1_000.0)
            _mark(monkeypatch, engine, "NSE", "INFY", 1_010.0, _at(15, 0, 20))
            check = make_practice_square_off_check(lambda: engine, lambda: None, clock=lambda: _at(15, 0, 30))
            assert check() is None
            assert _net(engine, "INFY") == 10
        finally:
            engine.close()

    def test_the_check_holds_no_broker_or_order_route(self) -> None:
        from flinttrade_data import practice_square_off

        source = Path(practice_square_off.__file__).read_text(encoding="utf-8")
        for forbidden in ("broker", "order_routes", "gateway", "place_order"):
            assert f"import {forbidden}" not in source
            assert f".{forbidden}" not in source
