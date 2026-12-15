"""Scan alerts' runner: the cron job that runs saved scans and notifies.

Everything external is a fake: the bars come from a fetcher built here (no
network, no broker), the calendar answers the market-hours gate as told, and
notifications land in a list (no desktop notification is raised). The alert
store is the real ``scan_alerts.db`` in a temporary directory, and each scan
runs through the real ``MarketScanner``.
"""

from __future__ import annotations

import json
import re
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any

import pytest

from flinttrade_automation import scan_alerts
from flinttrade_automation.cron_manager import CronManager
from flinttrade_automation.scan_alerts import IST, ScanAlertStore, make_scan_alert_job, now_ms, validate

OPEN = datetime(2026, 12, 15, 10, 30, 5, tzinfo=IST)  # a Tuesday, mid-session


def _bars(gap_pct: float, close: float = 1000.0) -> list[dict[str, Any]]:
    """Thirty flat daily bars; the last opens ``gap_pct`` above the close before it."""
    bars = [{"open": close, "high": close, "low": close, "close": close, "volume": 1000} for _ in range(29)]
    last_open = close * (1 + gap_pct / 100)
    last_close = last_open + 10
    bars.append({"open": last_open, "high": last_close, "low": last_open, "close": last_close, "volume": 1000})
    return bars


class Market:
    """A fake live market: which symbols gap up, and every fetch it served."""

    def __init__(self, gapping: set[str]) -> None:
        self.gapping = gapping
        self.fetches: list[tuple[str, str, str]] = []

    def fetch(self, symbol: str, exchange: str, timeframe: str) -> list[dict[str, Any]]:
        self.fetches.append((symbol, exchange, timeframe))
        return _bars(2.0 if symbol in self.gapping else 0.0)


class Calendar:
    """A fake session calendar: open unless told which exchanges are closed."""

    def __init__(self, closed: set[str] | None = None) -> None:
        self.closed = closed or set()
        self.asked: list[tuple[str, str]] = []

    def cron_gate(self, exchange: str, at: str) -> tuple[str, str | None, str | None] | None:
        self.asked.append((exchange, at))
        return ("outside_hours", "09:20:00", "15:30:00") if exchange in self.closed else None


class Clock:
    def __init__(self, at: datetime) -> None:
        self.at = at

    def __call__(self) -> datetime:
        return self.at

    def advance(self, minutes: int) -> None:
        self.at += timedelta(minutes=minutes)


def _definition(**fields: Any) -> tuple[str, bool]:
    body = {
        "name": "Gap up",
        "conditions": [{"indicator": "gap_up", "operator": "above", "value": 0.5}],
        "universe": "custom",
        "symbols": ["RELIANCE", "TCS", "INFY"],
        "every_minutes": 5,
        "cooldown_minutes": 60,
        **fields,
    }
    definition, enabled, errors = validate(body)
    assert definition is not None, errors
    return definition, bool(enabled)


@pytest.fixture()
def store(tmp_path: Path) -> ScanAlertStore:
    alerts = ScanAlertStore(tmp_path / "scan_alerts.db")
    yield alerts
    alerts.close()


def _job(store: ScanAlertStore, market: Market | None, calendar: Calendar, clock: Clock, sent: list):
    return make_scan_alert_job(
        lambda: store,
        lambda: market.fetch if market is not None else None,
        lambda: calendar,
        notify=lambda title, body: sent.append((title, body)),
        clock=clock,
    )


def test_new_matches_notify_once_then_wait_out_the_cooldown(store: ScanAlertStore) -> None:
    definition, _ = _definition()
    alert = store.create(definition, True, now_ms(OPEN))
    market, calendar, clock, sent = Market({"RELIANCE", "TCS"}), Calendar(), Clock(OPEN), []
    job = _job(store, market, calendar, clock, sent)

    assert job() == 1
    assert sent == [
        (
            "Scan alert: Gap up",
            "2 new matches at 10:30 IST: RELIANCE ₹1,030.00 (+3.00%), TCS ₹1,030.00 (+3.00%).",
        )
    ]
    assert {fetch[0] for fetch in market.fetches} == {"RELIANCE", "TCS", "INFY"}
    assert all(fetch[1:] == ("NSE", "1D") for fetch in market.fetches)
    stored = store.get(alert["id"])
    assert stored["last_run_ms"] == now_ms(OPEN)
    assert dict(store.notified(alert["id"])) == {"RELIANCE": now_ms(OPEN), "TCS": now_ms(OPEN)}

    # One minute on: not due, nothing fetched.
    fetched = len(market.fetches)
    clock.advance(1)
    assert job() == 0
    assert len(market.fetches) == fetched

    # Five minutes on: due; INFY starts to match, the others are cooling down.
    clock.advance(4)
    market.gapping.add("INFY")
    assert job() == 1
    assert sent[-1][1] == "1 new match at 10:35 IST: INFY ₹1,030.00 (+3.00%)."

    # Still matching ten minutes later: no notification, but the run counts.
    clock.advance(10)
    assert job() == 0
    assert len(sent) == 2
    assert store.get(alert["id"])["last_run_ms"] == now_ms(clock.at)

    # An hour after they notified, RELIANCE and TCS notify again.
    clock.at = OPEN + timedelta(minutes=60)
    assert job() == 1
    assert sent[-1][1].startswith("2 new matches at 11:30 IST: RELIANCE")


def test_nothing_runs_outside_market_hours(store: ScanAlertStore) -> None:
    definition, _ = _definition(exchange="BSE")
    alert = store.create(definition, True, now_ms(OPEN))
    market, calendar, sent = Market({"RELIANCE"}), Calendar(closed={"BSE"}), []
    assert _job(store, market, calendar, Clock(OPEN), sent)() == 0
    assert calendar.asked == [("BSE", OPEN.isoformat())]
    assert market.fetches == [] and sent == []
    assert store.get(alert["id"])["last_run_ms"] is None


def test_nothing_runs_without_a_broker(store: ScanAlertStore) -> None:
    definition, _ = _definition()
    alert = store.create(definition, True, now_ms(OPEN))
    sent: list = []
    assert _job(store, None, Calendar(), Clock(OPEN), sent)() == 0
    assert sent == []
    assert store.get(alert["id"])["last_run_ms"] is None


def test_alerts_are_off_until_switched_on(store: ScanAlertStore) -> None:
    definition, enabled = _definition()
    assert enabled is False
    alert = store.create(definition, enabled, now_ms(OPEN))
    market, sent = Market({"RELIANCE"}), []
    job = _job(store, market, Calendar(), Clock(OPEN), sent)
    assert job() == 0
    assert market.fetches == []
    store.set_enabled(alert["id"], True, now_ms(OPEN))
    assert job() == 1


def test_one_failing_alert_does_not_stop_the_others(
    store: ScanAlertStore, monkeypatch: pytest.MonkeyPatch, caplog: pytest.LogCaptureFixture
) -> None:
    first, _ = _definition(name="Broken")
    second, _ = _definition(name="Working")
    store.create(first, True, now_ms(OPEN))
    working = store.create(second, True, now_ms(OPEN))
    real_scan = scan_alerts._scan

    def scan(alert: dict[str, Any], fetcher: Any) -> list[Any]:
        if alert["name"] == "Broken":
            raise RuntimeError("scanner exploded")
        return real_scan(alert, fetcher)

    monkeypatch.setattr(scan_alerts, "_scan", scan)
    sent: list = []
    assert _job(store, Market({"TCS"}), Calendar(), Clock(OPEN), sent)() == 1
    assert [title for title, _ in sent] == ["Scan alert: Working"]
    assert "Scan alert 1 (Broken) failed" in caplog.text
    assert store.get(working["id"])["last_run_ms"] == now_ms(OPEN)


def test_an_unconnected_store_or_no_alerts_is_quiet(tmp_path: Path) -> None:
    sent: list = []
    job = make_scan_alert_job(
        lambda: None, lambda: pytest.fail("no fetch"), lambda: pytest.fail("no gate"), notify=lambda *a: sent.append(a)
    )
    assert job() == 0
    alerts = ScanAlertStore(tmp_path / "scan_alerts.db")
    try:
        job = make_scan_alert_job(
            lambda: alerts, lambda: pytest.fail("no fetch"), lambda: pytest.fail("no gate"), notify=lambda *a: sent.append(a)
        )
        assert job() == 0
    finally:
        alerts.close()
    assert sent == []


def test_the_cron_manager_runs_the_job_every_minute(store: ScanAlertStore) -> None:
    cron = CronManager()
    cron.register_builtin_jobs()
    job = cron._jobs[scan_alerts.JOB_NAME]  # noqa: SLF001
    assert job.trigger_type == "interval"
    assert job.trigger_args == {"minutes": 1}
    assert "never places orders" in job.description
    # Wired after registration, as the app does: the job picks it up at fire time.
    definition, _ = _definition()
    store.create(definition, True, now_ms(datetime.now(IST)))
    market = Market({"RELIANCE"})
    cron.scan_alert_store = store
    cron.scan_alert_fetcher = lambda: market.fetch
    cron.scan_alert_calendar = lambda: Calendar(closed={"NSE"})
    assert job.handler() == 0  # gated: NSE closed
    assert market.fetches == []


def test_the_default_gate_uses_the_loaded_holidays() -> None:
    cron = CronManager()
    cron.holidays.add("2026-12-15")
    calendar = cron._scan_alert_calendar()  # noqa: SLF001
    assert calendar.cron_gate("NSE", OPEN.isoformat()) == ("holiday", "2026-12-15", None)
    assert CronManager()._scan_alert_calendar().cron_gate("NSE", OPEN.isoformat()) is None  # noqa: SLF001


def test_scan_alerts_never_touch_an_order_path() -> None:
    """The runner and its routes only read bars and notify."""
    package = Path(scan_alerts.__file__).parent
    for name in ("scan_alerts.py", "scan_alert_routes.py"):
        source = (package / name).read_text(encoding="utf-8")
        for word in ("place_order", "modify_order", "cancel_order", "submit_order", "order_router", "safety"):
            assert word not in source, f"{name} mentions {word}"
    assert re.search(r"get_history|registry", (package / "scan_alerts.py").read_text(encoding="utf-8")) is None


def test_validation_errors_are_sentences() -> None:
    definition, enabled, errors = validate({"name": "", "conditions": [], "universe": "nifty500"})
    assert definition is None and enabled is None
    assert errors == [
        "Give the alert a name.",
        "Add at least one condition.",
        "Unknown universe 'nifty500'. Choose one of: all_fno, custom, nifty200, nifty50, niftybank.",
    ]
    assert validate({"name": "x", "conditions": [], "every_minutes": float("nan")})[2] == [
        "Every number in the alert must be finite."
    ]
    assert validate([1, 2])[2] == ["The alert must be a JSON object."]
    stored = json.loads(_definition()[0])
    assert stored["symbols"] == ["RELIANCE", "TCS", "INFY"]
