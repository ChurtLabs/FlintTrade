"""The daily-loss exit's watch over Live accounts.

Run with:
    python -m pytest packages/core/core/tests/test_live_loss_watch.py -q --import-mode=importlib
"""

from __future__ import annotations

import json
import sqlite3
from datetime import date, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest
from flask import Flask
from flinttrade_engine.scheduler import TimeScheduler

from flinttrade_core import live_loss_watch as watch_module
from flinttrade_core.l2_state import DailyLossState, PortfolioSafetyStateError, gather_daily_loss_state
from flinttrade_core.live_loss_watch import LiveLossWatch, LossClose, read_loss_close

pytestmark = pytest.mark.unit

_HELD = (("NFO", "NIFTY30DEC2625000CE"),)


class _Safety:
    """Records what the breaker is asked, and latches as it does."""

    def __init__(self) -> None:
        self.asked: list[tuple[str, float, float]] = []
        self.latched: set[str] = set()
        self.mtm_circuit_breaker = SimpleNamespace(is_triggered_for=self.latched.__contains__)

    def submit_daily_mtm(
        self, daily_pnl: float, *, adapter_id: str, account_id: str, daily_loss_limit: float
    ) -> bool:
        selector = f"{adapter_id}:{account_id}"
        self.asked.append((selector, daily_pnl, daily_loss_limit))
        self.latched.add(selector)
        return True


def _state(pnl: float, *, opening: float | None = 2_000_000.0, held=_HELD, resting: bool = False) -> DailyLossState:
    return DailyLossState(pnl, opening, held, resting)


@pytest.fixture
def app() -> Flask:
    flask_app = Flask(__name__)
    flask_app.config.update(
        RUNTIME_ACCEPTING_REQUESTS=True,
        SAFETY=_Safety(),
        ORDER_LIFECYCLE_LEDGER=SimpleNamespace(live_selectors=lambda: [("dhan", "main")]),
        TIME_SCHEDULER=SimpleNamespace(session_active=lambda *_args, **_kwargs: True),
    )
    return flask_app


@pytest.fixture
def watch(app: Flask, tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> LiveLossWatch:
    owner = LiveLossWatch(app, tmp_path)
    owner.day = _state(0.0)  # type: ignore[attr-defined]
    monkeypatch.setattr(owner, "_measure", lambda *_account: owner.day)
    return owner


def _save_limits(folder: Path, **limits: str) -> None:
    from flinttrade_native import safety_order_limits

    path = folder / "order_limits.sqlite"
    safety_order_limits(path)  # makes the tables
    with sqlite3.connect(path) as db:
        db.execute("INSERT INTO limits_changes (limits, changed_ms) VALUES (?, 1)", (json.dumps(limits),))


class TestTheLimit:
    @pytest.mark.parametrize(
        ("opening", "limit"),
        [(2_000_000.0, -50_000.0), (100_000.0, -5_000.0), (None, -50_000.0)],
    )
    def test_the_lower_of_the_share_and_the_rupees(self, opening: float | None, limit: float) -> None:
        assert LossClose().limit(opening) == limit

    def test_zero_switches_a_step_off(self) -> None:
        assert LossClose(0, 50_000).limit(100_000.0) == -50_000.0
        assert LossClose(5, 0).limit(100_000.0) == -5_000.0
        assert LossClose(0, 0).limit(100_000.0) is None

    def test_the_starting_limit_without_a_file_which_is_not_made(self, tmp_path: Path) -> None:
        path = tmp_path / "order_limits.sqlite"
        assert read_loss_close(path) == LossClose(5.0, 50_000.0)
        assert not path.exists()

    def test_the_saved_limit(self, tmp_path: Path) -> None:
        _save_limits(tmp_path, loss_close_pct="8", loss_close_rupees="20000")
        assert read_loss_close(tmp_path / "order_limits.sqlite") == LossClose(8.0, 20_000.0)

    def test_an_unreadable_file_closes_nothing(self, app: Flask, watch: LiveLossWatch, tmp_path: Path) -> None:
        (tmp_path / "order_limits.sqlite").write_text("not a database, and long enough to be read as one" * 40)
        watch.day = _state(-90_000.0)
        assert watch.run_once() == []
        assert app.config["SAFETY"].asked == []

    def test_the_last_limit_read_holds_while_the_file_is_unreadable(
        self, app: Flask, watch: LiveLossWatch, tmp_path: Path
    ) -> None:
        _save_limits(tmp_path, loss_close_rupees="20000")
        assert watch.run_once() == []
        (tmp_path / "order_limits.sqlite").write_text("broken" * 400)
        watch.day = _state(-20_000.0)
        assert watch.run_once() == ["dhan:main"]
        assert app.config["SAFETY"].asked == [("dhan:main", -20_000.0, -20_000.0)]


class TestARound:
    def test_a_breach_asks_the_breaker_to_close_that_account(self, app: Flask, watch: LiveLossWatch) -> None:
        watch.day = _state(-49_999.0)
        assert watch.run_once() == []
        watch.day = _state(-50_000.0)
        assert watch.run_once() == ["dhan:main"]
        assert app.config["SAFETY"].asked == [("dhan:main", -50_000.0, -50_000.0)]

    def test_an_account_never_used_live_is_not_even_read(
        self, app: Flask, watch: LiveLossWatch, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        app.config["ORDER_LIFECYCLE_LEDGER"] = SimpleNamespace(live_selectors=lambda: [])
        monkeypatch.setattr(watch, "_measure", lambda *_account: pytest.fail("read an account"))
        assert watch.run_once() == []

    def test_nothing_is_read_while_every_market_is_shut(
        self, app: Flask, watch: LiveLossWatch, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        app.config["TIME_SCHEDULER"] = SimpleNamespace(session_active=lambda *_args, **_kwargs: False)
        monkeypatch.setattr(watch, "_measure", lambda *_account: pytest.fail("read an account"))
        assert watch.run_once() == []

    def test_a_position_whose_market_is_shut_is_not_sent_to_be_refused(
        self, app: Flask, watch: LiveLossWatch
    ) -> None:
        app.config["TIME_SCHEDULER"] = SimpleNamespace(session_active=lambda exchange, **_kwargs: exchange == "MCX")
        watch.day = _state(-90_000.0)
        assert watch.run_once() == []

    def test_a_missing_calendar_does_not_disarm_the_exit(self, app: Flask, watch: LiveLossWatch) -> None:
        def no_calendar(*_args: object, **_kwargs: object) -> bool:
            raise RuntimeError("no calendar")

        app.config["TIME_SCHEDULER"] = SimpleNamespace(session_active=no_calendar)
        watch.day = _state(-90_000.0)
        assert watch.run_once() == ["dhan:main"]

    @pytest.mark.parametrize(("now", "watched"), [("2026-12-29T10:30", True), ("2026-12-27T10:30", False)])
    def test_the_usual_hours_decide_when_no_holiday_list_was_read(
        self, app: Flask, watch: LiveLossWatch, monkeypatch: pytest.MonkeyPatch, now: str, watched: bool
    ) -> None:
        """The app marks the whole year shut then, which must not switch the exit off."""
        moment = datetime.fromisoformat(f"{now}:00+05:30")
        monkeypatch.setattr(TimeScheduler, "now_ist", lambda _self: moment)
        scheduler = app.config["TIME_SCHEDULER"] = TimeScheduler()
        scheduler.set_holidays([(date(2026, 1, 1) + timedelta(days=n)).isoformat() for n in range(365)], year="2026")
        assert not scheduler.session_active("NFO")
        watch.day = _state(-60_000.0)
        assert watch.run_once() == (["dhan:main"] if watched else [])

    def test_an_unfinished_close_is_asked_again_with_longer_waits(
        self, app: Flask, watch: LiveLossWatch, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        now = 1_000.0
        monkeypatch.setattr(watch_module, "time", SimpleNamespace(monotonic=lambda: now))
        watch.day = _state(-90_000.0)
        asked_at = []
        for step in range(8):
            now = 1_000.0 + 30 * step
            if watch.run_once():
                asked_at.append(30 * step)
        assert asked_at == [0, 30, 90, 210]

    def test_a_finished_close_is_left_alone(self, app: Flask, watch: LiveLossWatch) -> None:
        watch.day = _state(-90_000.0)
        assert watch.run_once() == ["dhan:main"]
        watch.day = _state(-90_000.0, held=())
        assert watch.run_once() == []
        assert len(app.config["SAFETY"].asked) == 1

    def test_one_account_that_cannot_be_read_does_not_hide_another(
        self, app: Flask, watch: LiveLossWatch, monkeypatch: pytest.MonkeyPatch, caplog: pytest.LogCaptureFixture
    ) -> None:
        app.config["ORDER_LIFECYCLE_LEDGER"] = SimpleNamespace(
            live_selectors=lambda: [("dhan", "main"), ("kotakneo", "main")]
        )

        def measure(adapter_id: str, _account_id: str) -> DailyLossState:
            if adapter_id == "dhan":
                raise PortfolioSafetyStateError("Portfolio quote snapshot is unavailable")
            return _state(-90_000.0)

        monkeypatch.setattr(watch, "_measure", measure)
        assert watch.run_once() == ["kotakneo:main"]
        assert watch.run_once() == []
        assert caplog.text.count("not watching dhan:main") == 1

    def test_a_closed_watch_never_starts(self, watch: LiveLossWatch) -> None:
        assert watch.close() is True
        watch.start()
        assert watch._thread is None


@pytest.mark.asyncio
async def test_the_day_is_measured_without_greeks_or_funds() -> None:
    adapter = SimpleNamespace(
        positions=AsyncMock(
            return_value=[
                {
                    "symbol": "NIFTY30DEC2625000CE",
                    "exchange": "NFO",
                    "product": "NRML",
                    "quantity": 75,
                    "multiplier": 1,
                    "cross_currency": False,
                    "overnight_quantity": 75,
                    "day_buy_quantity": 0,
                    "day_sell_quantity": 0,
                }
            ]
        ),
        holdings=AsyncMock(return_value=[]),
        trade_book=AsyncMock(return_value=[]),
        order_book=AsyncMock(return_value=[]),
        funds=AsyncMock(side_effect=RuntimeError("funds down")),
        quotes=AsyncMock(
            return_value=[
                {
                    "symbol": "NIFTY30DEC2625000CE",
                    "exchange": "NFO",
                    "ltp": 100.0,
                    "prev_close": 900.0,
                    "previous_close_trusted": True,
                }
            ]
        ),
        portfolio_greeks=AsyncMock(side_effect=AssertionError("Greeks have no part in the day's loss")),
    )
    registry = SimpleNamespace(get_session_for=lambda _adapter_id, _account_id: object())

    state = await gather_daily_loss_state(
        {"NATIVE_ADAPTERS": {"dhan": adapter}, "REGISTRY": registry}, "dhan", account_id="main"
    )

    assert state.daily_pnl == pytest.approx(-60_000.0)
    assert state.opening_capital is None
    assert state.open_positions == (("NFO", "NIFTY30DEC2625000CE"),)
    assert state.resting_orders is False
