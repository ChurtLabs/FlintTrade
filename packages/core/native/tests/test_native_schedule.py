"""Golden vectors for cron triggers, the cron gate and calendar payloads.

``crates/core/tests/vectors/schedule`` holds what the Python cron scheduler,
the cron manager, the market-calendar reader and APScheduler 3's own
``CronTrigger`` answered before the rules moved to Rust
(``scripts/record_core_vectors/schedule.py``).
``crates/core/tests/schedule_vectors.rs`` asks the Rust crate directly; this
file asks the Python entry points that now call it, so the wording the
scheduler adds in Python is checked too.
"""

from __future__ import annotations

import json
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any
from unittest.mock import MagicMock, patch

import pytest

pytest.importorskip("apscheduler")

from flinttrade_automation import cron_manager  # noqa: E402
from flinttrade_core import market_calendar  # noqa: E402
from flinttrade_core.cron_trigger import IST_ZONE, IstCronTrigger  # noqa: E402
from flinttrade_engine.scheduler import (  # noqa: E402
    CronScheduleConfig,
    CronStrategyScheduler,
    TimeScheduler,
)
from flinttrade_native import tagged  # noqa: E402

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "schedule"


def _load(name: str) -> Any:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


def _error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__, "message": str(exc)}


def _attempt(fn: Any) -> Any:
    try:
        return fn()
    except Exception as exc:  # noqa: BLE001 - an error is a recorded answer
        return _error(exc)


def _instant(at: datetime) -> str:
    return at.astimezone(IST_ZONE).isoformat()


def _payload(value: Any) -> Any:
    return tagged.decode(json.dumps(value), [])


def test_five_field_expressions() -> None:
    for case in _load("standard"):
        try:
            parts = CronStrategyScheduler._parse_cron_expr(case["expr"])
        except Exception as exc:  # noqa: BLE001
            assert _error(exc) == case["python"], case["expr"]
            continue
        try:
            CronStrategyScheduler._build_cron_trigger(parts)
            built: dict[str, Any] = {"ok": True}
        except Exception as exc:  # noqa: BLE001
            built = _error(exc)
        assert {"parts": parts, "trigger": built} == case["python"], case["expr"]


def test_cron_trigger_fields() -> None:
    for case in _load("fields"):
        try:
            answer = {"ok": True, "str": str(IstCronTrigger(**case["fields"]))}
        except Exception as exc:  # noqa: BLE001
            answer = _error(exc)
        assert answer == case["python"], case["fields"]


def test_next_fire_times() -> None:
    checked = 0
    for case in _load("fires"):
        trigger = IstCronTrigger(**case["fields"])
        for chain in case["chains"]:
            now = datetime.fromisoformat(chain["now"])
            previous = None
            fires = []
            for _ in chain["fires"]:
                fire = trigger.get_next_fire_time(previous, previous or now)
                fires.append(None if fire is None else _instant(fire))
                checked += 1
                if fire is None:
                    break
                assert fire.tzinfo is IST_ZONE
                previous = fire
            assert fires == chain["fires"], (case["fields"], chain["now"])
        for late in case["late"]:
            fire = trigger.get_next_fire_time(
                datetime.fromisoformat(late["previous"]), datetime.fromisoformat(late["now"])
            )
            assert (None if fire is None else _instant(fire)) == late["fire"], case["fields"]
    assert checked > 1000


def _time_scheduler(spec: dict[str, Any]) -> TimeScheduler:
    scheduler = TimeScheduler()
    if spec["payload"] is not None:
        scheduler.set_holidays(tagged.decode(spec["payload"], []), year="2026")
    for year, dates in spec["holidays"].items():
        scheduler._holidays[year] = list(dates)
    return scheduler


def _run_gate(scheduler: CronStrategyScheduler, exchange: str, symbol: str | None, at: datetime) -> dict[str, Any]:
    fired: list[bool] = []
    config = CronScheduleConfig(strategy_id="gate", cron_expr="* * * * *", exchange=exchange, symbol=symbol or "")
    gated = scheduler._make_gated_callback("gate", lambda: fired.append(True), config)
    with patch("flinttrade_engine.scheduler.datetime") as mock_dt:
        mock_dt.now.return_value = at
        gated()
    return {"fired": bool(fired), "reason": config.last_skipped_reason}


def _schedulers() -> dict[str, CronStrategyScheduler]:
    return {
        name: CronStrategyScheduler(time_scheduler=_time_scheduler(spec))
        for name, spec in _load("gate")["calendars"].items()
    }


def test_cron_gate() -> None:
    schedulers = _schedulers()
    cases = _load("gate")["cases"]
    assert len(cases) > 2000
    for case in cases:
        at = datetime.fromisoformat(case["at"])
        answer = _run_gate(schedulers[case["calendar"]], case["exchange"], case["symbol"], at)
        assert answer == case["python"], case


def test_first_fire_the_gate_lets_through() -> None:
    schedulers = _schedulers()
    for case in _load("gated"):
        scheduler = schedulers[case["calendar"]]
        trigger = CronStrategyScheduler._build_cron_trigger(CronStrategyScheduler._parse_cron_expr(case["expr"]))
        now = datetime.fromisoformat(case["now"])
        previous = None
        found = None
        for _ in range(case["limit"]):
            fire = trigger.get_next_fire_time(previous, previous or now)
            if fire is None:
                break
            if _run_gate(scheduler, case["exchange"], case["symbol"], fire)["fired"]:
                found = _instant(fire)
                break
            previous = fire
        assert found == case["python"], case


def _scheduler_days(payload: Any, year: str | None) -> Any:
    scheduler = TimeScheduler()
    with patch.object(TimeScheduler, "now_ist", return_value=datetime(2026, 6, 1, 12, 0, tzinfo=IST_ZONE)):
        try:
            values = scheduler.set_holidays(payload, year=year)
        except Exception as exc:  # noqa: BLE001
            return _error(exc)
    days = [
        {
            "date": day.isoformat(),
            "closed": sorted(entry.closed_exchanges),
            "sessions": [
                [s.exchange, s.start.isoformat(), s.end.isoformat(), list(s.symbols)] for s in entry.open_sessions
            ],
        }
        for day, entry in sorted(scheduler._calendar_days.items())
    ]
    return {"values": values, "days": days, "holidays": scheduler._holidays}


def test_market_calendar_payloads() -> None:
    for case in _load("calendar"):
        payload = _payload(case["payload"])
        for year, expected in case["authoritative"].items():
            answer = _attempt(
                lambda payload=payload, year=year: market_calendar.is_authoritative_market_calendar(
                    payload, expected_year=None if year == "None" else int(year)
                )
            )
            assert answer == expected, (case["payload"], year)
        rows = _attempt(lambda payload=payload: market_calendar.normalise_market_calendar(payload))
        if isinstance(rows, list):
            rows = json.loads(tagged.encode(rows)[0])
        assert rows == case["rows"], case["payload"]
        for exchange, expected in case["holidays"]:
            answer = _attempt(
                lambda payload=payload, exchange=exchange: market_calendar.normalise_holiday_dates(
                    payload, exchange=exchange
                )
            )
            assert answer == expected, (case["payload"], exchange)
        for year, expected in case["scheduler"].items():
            answer = _scheduler_days(payload, None if year == "None" else year)
            assert json.loads(json.dumps(answer)) == expected, (case["payload"], year)


def test_cron_manager_jobs() -> None:
    vectors = _load("jobs")
    builtin = {
        name: {"trigger_type": spec["trigger_type"], "trigger_args": spec["trigger_args"]}
        for name, spec in cron_manager.DEFAULT_JOBS.items()
    }
    assert builtin == vectors["builtin"]
    assert list(builtin) == list(vectors["builtin"])
    for case in vectors["market_holiday"]:
        on = datetime.fromisoformat(case["date"])
        holidays = None if case["holidays"] is None else set(case["holidays"])
        with patch("flinttrade_automation.cron_manager.datetime") as mock_dt:
            mock_dt.now.return_value = datetime(on.year, on.month, on.day, 10, 0, tzinfo=IST_ZONE)
            assert cron_manager._is_market_holiday(holidays) is case["python"], case
    for case in vectors["fail_closed_year"]:
        try:
            values = sorted(cron_manager.CronManager().fail_closed_calendar_year(case["year"]))
            answer: dict[str, Any] = {"count": len(values), "first": values[0], "last": values[-1]}
        except Exception as exc:  # noqa: BLE001
            answer = _error(exc)
        assert answer == case["python"], case


def test_cron_manager_runs_ist_cron_jobs_on_the_core_trigger() -> None:
    from apscheduler.triggers.cron import CronTrigger  # noqa: PLC0415

    manager = cron_manager.CronManager()
    manager._scheduler = MagicMock()
    manager.register_defaults(dict.fromkeys(cron_manager.DEFAULT_JOBS, lambda: None))
    manager.register("custom", handler=lambda: None, trigger_args={"hour": 9, "jitter": 30, "timezone": "Asia/Kolkata"})
    manager.start()

    calls = {call.kwargs["id"]: call for call in manager._scheduler.add_job.call_args_list}
    now = datetime(2026, 12, 12, 8, 0, tzinfo=IST_ZONE)
    for name, spec in cron_manager.DEFAULT_JOBS.items():
        call = calls[name]
        if spec["trigger_type"] == "interval":
            assert call.args[1] == "interval"
            assert call.kwargs["minutes"] == spec["trigger_args"]["minutes"]
            continue
        trigger = call.args[1]
        assert isinstance(trigger, IstCronTrigger), name
        python = CronTrigger(**spec["trigger_args"])
        fire = None
        for _ in range(5):
            fire = trigger.get_next_fire_time(fire, fire or now)
            assert fire == python.get_next_fire_time(fire - timedelta(microseconds=1), fire), name
    # Jitter is APScheduler's own; such a job keeps APScheduler's trigger.
    assert calls["custom"].args[1] == "cron"
    assert calls["custom"].kwargs["jitter"] == 30
