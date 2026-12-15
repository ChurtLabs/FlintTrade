"""Record golden vectors for flinttrade-core's scheduling rules.

``flinttrade_core::schedule`` holds what the strategy cron scheduler
(``flinttrade_engine.scheduler.CronStrategyScheduler``) and the maintenance
cron manager (``flinttrade_automation.cron_manager``) decided in Python, and
``flinttrade_core::session::payload`` what ``flinttrade_core.market_calendar``
and ``TimeScheduler.set_holidays`` read from a broker's market-calendar
answer. This script runs today's Python, and APScheduler 3's own
``CronTrigger`` for the fire times, on made-up inputs, broken ones included,
and writes ``crates/core/tests/vectors/schedule/``:

    standard.json   five-field expressions: the APScheduler fields
                    ``_parse_cron_expr`` makes (Sunday-zero weekdays
                    translated) and whether ``CronTrigger`` takes them
    fields.json     CronTrigger keyword fields: accepted, or the error text
    fires.json      next fire times from ``CronTrigger.get_next_fire_time``
                    in Asia/Kolkata, as chains from several instants
    gate.json       the cron gate: fired or the skip reason, run through the
                    real gated callback with the clock patched
    gated.json      the first fire the gate lets through, from APScheduler's
                    fires and the same gate
    calendar.json   market-calendar payloads: authoritative or not, the
                    normalised rows, the holiday dates per exchange and the
                    calendar days ``TimeScheduler.set_holidays`` keeps
    jobs.json       the cron manager's built-in job triggers, its market-day
                    check and its fail-closed calendar year

Payloads are ``flinttrade_native.tagged`` JSON, so an int past 64 bits or a
dict with keys that are not text crosses as what it was. Instants are RFC 3339
with the IST offset.

The scheduler, the cron manager and the calendar normaliser now call the Rust
port, so this recorder must be run against the Python bodies it was written
for (commit 8ce6261 or the recorder's own commit, before the cut-over); the fire times come from APScheduler
and can be recorded again at any time::

    uv run python scripts/record_core_vectors/schedule.py
"""

from __future__ import annotations

import json
from collections.abc import Mapping
from datetime import UTC, date, datetime, timedelta, timezone
from pathlib import Path
from typing import Any
from unittest.mock import patch

import pytz
from apscheduler.triggers.cron import CronTrigger
from flinttrade_native import tagged

from flinttrade_automation import cron_manager
from flinttrade_core import market_calendar
from flinttrade_engine.scheduler import CronScheduleConfig, CronStrategyScheduler, TimeScheduler

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "schedule"
IST = timezone(timedelta(hours=5, minutes=30))
KOLKATA = pytz.timezone("Asia/Kolkata")


def write(name: str, value: Any) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, indent=None, separators=(",", ":"))
    (OUT / name).write_text(text + "\n", encoding="utf-8")
    print(f"wrote {name}")


def error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__, "message": str(exc)}


def instant(at: datetime) -> str:
    return at.astimezone(IST).isoformat()


def ist(*parts: int) -> datetime:
    return datetime(*parts, tzinfo=IST)


# ---------------------------------------------------------------------------
# Five-field expressions
# ---------------------------------------------------------------------------

STANDARD = [
    "30 9 * * 1-5",
    "* * * * *",
    "0 15 * * 1,2,3,4,5",
    "0 9 * * 0",
    "0 9 * * 7",
    "0 9 * * 1",
    "0 9 * * 0-6",
    "0 9 * * 1-7",
    "0 9 * * */2",
    "0 9 * * 0/2",
    "0 9 * * 1/3",
    "0 9 * * 5/1",
    "0 9 * * 7/2",
    "0 9 * * mon,3",
    "0 9 * * mon-fri",
    "0 9 * * MON-FRI",
    "0 9 * * sat,sun",
    "0 9 * * 8",
    "0 9 * * 5-1",
    "0 9 * * -1",
    "0 9 * * 1-",
    "0 9 * * 1/0",
    "0 9 * * 1/x",
    "0 9 * * */0",
    "0 9 * * 1,,2",
    "0 9 * * ,",
    "0 9 * * 0,7",
    "0 9 * * 6,0",
    "0 9 * * 5,6,0",
    "0 9 * * 1-3,5",
    "0 9 * * 2-4/1",
    "0 9 * * 1-5/2",
    "0 9 * * 0-7",
    "0 9 * * 3-3",
    "0 9 * * 07",
    "0 9 * * +1",
    "0 9 * * 1 ",
    "0 9 * * ٣",
    "0 9 * * 1-٣",
    "30 9 * *",
    "30 9 * * 1-5 extra",
    "",
    "   ",
    "  0 9 * * mon-fri  ",
    "0\t9\t*\t*\t1-5",
    "0 9 * * 1",
    "99 9 * * 1",
    "0 24 * * 1",
    "0 9 32 * *",
    "0 9 0 * *",
    "0 9 * 13 *",
    "0 9 * 0 *",
    "*/15 9-15 * * 1-5",
    "*/0 9 * * 1",
    "*/60 9 * * 1",
    "*/59 9 * * 1",
    "0-59/30 9 * * 1",
    "5-50/60 9 * * 1",
    "15 9 L * *",
    "15 9 last * *",
    "15 9 LAST * *",
    "15 9 lastly * *",
    "15 9 last-fri * *",
    "15 9 * jan-mar *",
    "15 9 * JAN,dec *",
    "15 9 * janx *",
    "15 9 * foo *",
    "15 9 1,15 * *",
    "15 9 29 2 *",
    "15 9 30 2 *",
    "15 9 31 4 *",
    "15 9 * * thu",
    "15 9 * * tue",
    "15 9 * * thur",
    "15 9 * * fri123",
    "15 9 * * mon-",
    "15 9 * * fri-mon",
    "15 9 * * sun-sat",
    "15 9 * * monday",
    "15 9 * * 1st",
    "0 9 1-7 * mon",
    "0 9 */7 * *",
    "0 0 * * *",
    "59 23 31 12 *",
    "0 12 29 2 *",
    "0,30 * * * *",
    "0 9 , * *",
    "0 9 1, * *",
    "0 9 ,1 * *",
    "1 , 1 * *",
]


def record_standard() -> list[dict[str, Any]]:
    cases = []
    for expr in STANDARD:
        case: dict[str, Any] = {"expr": expr}
        try:
            parts = CronStrategyScheduler._parse_cron_expr(expr)
        except Exception as exc:  # noqa: BLE001 - recorded as the answer
            case["python"] = error(exc)
            cases.append(case)
            continue
        try:
            CronStrategyScheduler._build_cron_trigger(parts)
            built: dict[str, Any] = {"ok": True}
        except Exception as exc:  # noqa: BLE001
            built = error(exc)
        case["python"] = {"parts": parts, "trigger": built}
        cases.append(case)
    return cases


# ---------------------------------------------------------------------------
# CronTrigger keyword fields
# ---------------------------------------------------------------------------

FIELD_SETS: list[dict[str, Any]] = [
    {"hour": 9, "minute": 10, "day_of_week": "mon-fri"},
    {"hour": 15, "minute": 20, "day_of_week": "mon-fri"},
    {"hour": 23, "minute": 45, "day_of_week": "mon-fri"},
    {"hour": 0, "minute": 0},
    {"hour": 15, "minute": 45},
    {"hour": 23, "minute": 55},
    {"hour": 0, "minute": 30},
    {"hour": 0, "minute": 45},
    {"hour": 2, "minute": 0, "day_of_week": "mon-fri"},
    {"hour": 18, "minute": 30, "day_of_week": "mon-fri"},
    {"hour": 3, "minute": 0},
    {"hour": 16, "minute": 0},
    {"minute": 30, "hour": 9, "day": "*", "month": "*", "day_of_week": "0-4"},
    {"minute": "*", "hour": "*", "day": "*", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "*", "month": "*", "day_of_week": "6,0,1,2,3,4,5"},
    {"minute": "0", "hour": "9", "day": "*", "month": "*", "day_of_week": "6,1,3,5"},
    {"minute": "*/15", "hour": "9-15", "day": "*", "month": "*", "day_of_week": "0-4"},
    {"minute": "15", "hour": "15", "day": "last thu", "month": "*", "day_of_week": "*"},
    {"minute": "15", "hour": "15", "day": "last tue", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "1st mon", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "2nd fri", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "5th fri", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "3RD Wed", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "last", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "Last", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "lastx", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "last  fri", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "last 4", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "6th fri", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "1st fri,15", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "last,1", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "*", "month": "jan-mar", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "*", "month": "nov", "day_of_week": "sun"},
    {"minute": "0", "hour": "9", "day": "*", "month": "Dec,JAN", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "*", "month": "mar-jan", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "*", "month": "janu", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "*", "month": "*", "day_of_week": "sat-mon"},
    {"minute": "0", "hour": "9", "day": "*", "month": "*", "day_of_week": "fri123"},
    {"minute": "0", "hour": "9", "day": "*", "month": "*", "day_of_week": "Thu"},
    {"minute": "0", "hour": "9", "day": "1-7", "month": "*", "day_of_week": "0"},
    {"minute": "0", "hour": "9", "day": "*/7", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "29", "month": "2", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "30", "month": "2", "day_of_week": "*"},
    {"minute": "0", "hour": "9", "day": "31", "month": "*", "day_of_week": "*"},
    {"minute": "0", "hour": "0", "day": "1", "month": "1", "day_of_week": "*"},
    {"minute": "59", "hour": "23", "day": "31", "month": "12", "day_of_week": "*"},
    {"minute": "0,30", "hour": "*", "day": "*", "month": "*", "day_of_week": "*"},
    {"minute": "0 , 30", "hour": "9", "day": "*", "month": "*", "day_of_week": "*"},
    {"minute": " 5 ", "hour": "9", "day": "*", "month": "*", "day_of_week": "*"},
    {"minute": "10-50/7", "hour": "*/5", "day": "*", "month": "*", "day_of_week": "*"},
    {"minute": "45/10", "hour": "9", "day": "*", "month": "*", "day_of_week": "*"},
    {"second": "*/30", "minute": "*", "hour": "9"},
    {"second": "15"},
    {"minute": "5"},
    {"hour": "9"},
    {"day_of_week": "fri"},
    {"day": "15"},
    {"month": "6"},
    {"year": "2026-2027", "month": "12", "day": "31"},
    {"year": "2026"},
    {"year": "2025", "minute": "0"},
    {"year": "*/2", "month": "2", "day": "29", "hour": "12"},
    {"week": "1-10/2", "day_of_week": "mon", "hour": "9"},
    {"week": "53", "hour": "9"},
    {"week": "1"},
    {"hour": "9", "minute": "0", "week": "*", "day_of_week": "tue"},
    # Refused.
    {"minute": "99"},
    {"hour": "24"},
    {"day": "0"},
    {"day": "32"},
    {"month": "13"},
    {"month": "0"},
    {"day_of_week": "7"},
    {"day_of_week": "8"},
    {"minute": "*/0"},
    {"minute": "*/60"},
    {"minute": "*/59"},
    {"minute": "5-1"},
    {"minute": "1-5/5"},
    {"minute": "1-5/4"},
    {"minute": "x"},
    {"minute": ""},
    {"minute": "1,,2"},
    {"minute": "-1"},
    {"day_of_week": "funday"},
    {"day_of_week": "mon-funday"},
    {"day": "1st funday"},
    {"day": "7th mon"},
    {"month": "smarch"},
    {"year": "1969"},
    {"year": "10000"},
    {"week": "0"},
    {"week": "54"},
    {"second": "60"},
    {"minute": "٣"},
    {"minute": "1_0"},
    {"minute": "+5"},
    {"minute": "05"},
    {"minute": "5\n"},
]


def trigger(fields: dict[str, Any]) -> CronTrigger:
    return CronTrigger(timezone=KOLKATA, **fields)


def record_fields() -> list[dict[str, Any]]:
    cases = []
    for fields in FIELD_SETS:
        case: dict[str, Any] = {"fields": {key: str(value) for key, value in fields.items()}}
        try:
            built = trigger(fields)
            case["python"] = {"ok": True, "str": str(built)}
        except Exception as exc:  # noqa: BLE001
            case["python"] = error(exc)
        cases.append(case)
    return cases


STARTS = [
    ist(2026, 1, 1, 0, 0),
    ist(2026, 2, 27, 15, 30, 0),
    ist(2026, 2, 28, 23, 59, 59, 500_000),
    ist(2026, 3, 3, 9, 9, 59, 999_999),
    ist(2026, 4, 13, 9, 30),
    ist(2026, 4, 18, 9, 30),
    ist(2026, 6, 30, 23, 59, 59),
    ist(2026, 11, 8, 14, 0),
    ist(2026, 12, 7, 15, 40),
    ist(2026, 12, 31, 23, 59, 59),
    ist(2027, 12, 31, 18, 31),
    ist(2028, 2, 28, 12, 0),
    ist(2028, 2, 29, 12, 0, 0, 1),
    datetime(2026, 12, 14, 22, 0, tzinfo=UTC),
]

CHAIN = 6


def record_fires() -> list[dict[str, Any]]:
    cases = []
    for fields in FIELD_SETS:
        try:
            built = trigger(fields)
        except Exception:  # noqa: BLE001 - refused triggers have no fires
            continue
        plain = {key: str(value) for key, value in fields.items()}
        chains = []
        for start in STARTS:
            now = start.astimezone(KOLKATA)
            fires: list[str | None] = []
            previous = None
            for _ in range(CHAIN):
                fire = built.get_next_fire_time(previous, previous or now)
                fires.append(None if fire is None else instant(fire))
                if fire is None:
                    break
                previous = fire
            chains.append({"now": instant(start), "fires": fires})
        # A late scheduler: previous fire long ago, now later.
        late = []
        for previous_at, now_at in [
            (ist(2026, 4, 13, 9, 10), ist(2026, 4, 15, 12, 0)),
            (ist(2026, 4, 13, 9, 10), ist(2026, 4, 13, 9, 10, 0, 1)),
            (ist(2026, 12, 31, 23, 59), ist(2026, 12, 31, 23, 58)),
        ]:
            fire = built.get_next_fire_time(previous_at.astimezone(KOLKATA), now_at.astimezone(KOLKATA))
            late.append(
                {
                    "previous": instant(previous_at),
                    "now": instant(now_at),
                    "fire": None if fire is None else instant(fire),
                }
            )
        cases.append({"fields": plain, "chains": chains, "late": late})
    return cases


# ---------------------------------------------------------------------------
# The cron gate
# ---------------------------------------------------------------------------

SPECIAL_PAYLOAD: dict[str, Any] = {
    "status": "success",
    "year": 2026,
    "data": [
        {
            "date": "2026-03-03",
            "description": "Holi",
            "holiday_type": "TRADING_HOLIDAY",
            "closed_exchanges": ["NSE", "BSE", "NFO", "BFO", "CDS", "BCD"],
            "open_exchanges": [{"exchange": "MCX", "start_time": "17:00", "end_time": "23:55"}],
        },
        {
            "date": "2026-04-13",
            "holiday_type": "SPECIAL_SESSION",
            "closed_exchanges": ["NSE"],
            "open_exchanges": [{"exchange": "NSE", "start_time": "18:00", "end_time": "19:00"}],
        },
        {
            "date": "2026-11-08",
            "holiday_type": "SPECIAL_SESSION",
            "closed_exchanges": ["NSE"],
            "open_exchanges": [{"exchange": "NSE", "start_time": "18:00", "end_time": "19:00"}],
        },
        {
            "date": "2026-12-12",
            "holiday_type": "SPECIAL_SESSION",
            "closed_exchanges": ["CDS"],
            "open_exchanges": [
                {"exchange": "CDS", "symbols": ["EURUSD"], "start_time": "18:00:30", "end_time": "19:00:45"}
            ],
        },
        {"date": "2026-12-25", "holiday_type": "TRADING_HOLIDAY"},
    ],
}

CALENDARS: dict[str, dict[str, Any]] = {
    "empty": {"payload": None, "holidays": {}},
    "listed": {"payload": None, "holidays": {"2026": ["2026-04-14", "2026-10-02", "2026-12-25"]}},
    "special": {"payload": SPECIAL_PAYLOAD, "holidays": {}},
}

GATE_EXCHANGES = ["NSE", "NFO", "MCX", "CDS", "DELTA", "GLOBAL_INDEX", "NSE_INDEX", "NCDEX", "XYZ", "nse", " NSE"]
GATE_SYMBOLS: list[str | None] = [None, "EURUSD29JUL26FUT", "NIFTY29DEC26FUT", "NIFTY15DEC2624000CE"]
GATE_TIMES = [
    (2026, 3, 3, 9, 30),
    (2026, 3, 3, 17, 30),
    (2026, 4, 13, 9, 30),
    (2026, 4, 13, 18, 30),
    (2026, 4, 14, 9, 15),
    (2026, 4, 14, 8, 0),
    (2026, 4, 14, 15, 30),
    (2026, 4, 14, 15, 30, 30),
    (2026, 4, 14, 16, 0),
    (2026, 4, 14, 21, 0),
    (2026, 4, 18, 12, 0),
    (2026, 4, 19, 12, 0),
    (2026, 11, 8, 14, 30),
    (2026, 11, 8, 18, 5),
    (2026, 12, 7, 15, 39, 59),
    (2026, 12, 7, 15, 40),
    (2026, 12, 12, 18, 1),
    (2026, 12, 15, 15, 30),
    (2026, 12, 15, 15, 44, 59, 999_999),
    (2026, 12, 25, 10, 0),
    (2026, 12, 25, 23, 59, 59),
    (2026, 12, 26, 0, 5),
]


def time_scheduler(name: str) -> TimeScheduler:
    spec = CALENDARS[name]
    scheduler = TimeScheduler()
    if spec["payload"] is not None:
        scheduler.set_holidays(spec["payload"], year="2026")
    for year, dates in spec["holidays"].items():
        scheduler._holidays[year] = list(dates)
    return scheduler


def run_gate(scheduler: CronStrategyScheduler, exchange: str, symbol: str | None, at: datetime) -> dict[str, Any]:
    fired: list[bool] = []
    config = CronScheduleConfig(strategy_id="gate", cron_expr="* * * * *", exchange=exchange, symbol=symbol or "")
    gated = scheduler._make_gated_callback("gate", lambda: fired.append(True), config)
    with patch("flinttrade_engine.scheduler.datetime") as mock_dt:
        mock_dt.now.return_value = at
        gated()
    return {"fired": bool(fired), "reason": config.last_skipped_reason}


def record_gate() -> dict[str, Any]:
    cases = []
    for name in CALENDARS:
        scheduler = CronStrategyScheduler(time_scheduler=time_scheduler(name))
        for exchange in GATE_EXCHANGES:
            for symbol in GATE_SYMBOLS:
                for parts in GATE_TIMES:
                    at = ist(*parts)
                    cases.append(
                        {
                            "calendar": name,
                            "exchange": exchange,
                            "symbol": symbol,
                            "at": instant(at),
                            "python": run_gate(scheduler, exchange, symbol, at),
                        }
                    )
    calendars = {
        name: {
            "payload": tagged.encode(spec["payload"])[0] if spec["payload"] is not None else None,
            "holidays": spec["holidays"],
        }
        for name, spec in CALENDARS.items()
    }
    return {"calendars": calendars, "cases": cases}


GATED = [
    ("30 9 * * 1-5", "NSE", None),
    ("0 * * * *", "NSE", None),
    ("*/30 * * * *", "MCX", None),
    ("5 18 * * *", "NSE", None),
    ("0 18 * * *", "CDS", "EURUSD29JUL26FUT"),
    ("1 18 * * *", "CDS", "EURUSD29JUL26FUT"),
    ("45 15 * * *", "NFO", "NIFTY29DEC26FUT"),
    ("45 15 * * *", "NFO", "NIFTY15DEC2624000CE"),
    ("0 9 * * 0", "NSE", None),
    ("0 12 * * 6", "DELTA", None),
    ("0 3 * * *", "NSE", None),
    ("0 9 * * *", "XYZ", None),
]
GATED_STARTS = [
    ist(2026, 3, 2, 16, 0),
    ist(2026, 4, 10, 15, 31),
    ist(2026, 11, 6, 12, 0),
    ist(2026, 12, 11, 20, 0),
    ist(2026, 12, 14, 23, 0),
    ist(2026, 12, 24, 15, 0),
]
GATED_LIMIT = 500


def record_gated() -> list[dict[str, Any]]:
    cases = []
    for name in ("empty", "special"):
        scheduler = CronStrategyScheduler(time_scheduler=time_scheduler(name))
        for expr, exchange, symbol in GATED:
            built = trigger(CronStrategyScheduler._parse_cron_expr(expr))
            for start in GATED_STARTS:
                previous = None
                now = start.astimezone(KOLKATA)
                found = None
                for _ in range(GATED_LIMIT):
                    fire = built.get_next_fire_time(previous, previous or now)
                    if fire is None:
                        break
                    if run_gate(scheduler, exchange, symbol, fire.astimezone(IST))["fired"]:
                        found = instant(fire)
                        break
                    previous = fire
                cases.append(
                    {
                        "calendar": name,
                        "expr": expr,
                        "exchange": exchange,
                        "symbol": symbol,
                        "now": instant(start),
                        "limit": GATED_LIMIT,
                        "python": found,
                    }
                )
    return cases


# ---------------------------------------------------------------------------
# Market-calendar payloads
# ---------------------------------------------------------------------------


def session(exchange: Any, start: Any, end: Any, **extra: Any) -> dict[str, Any]:
    return {"exchange": exchange, "start_time": start, "end_time": end, **extra}


def entry(day: Any, kind: Any = None, closed: Any = ..., opened: Any = ..., **extra: Any) -> dict[str, Any]:
    row: dict[str, Any] = {"date": day}
    if kind is not None:
        row["holiday_type"] = kind
    if closed is not ...:
        row["closed_exchanges"] = closed
    if opened is not ...:
        row["open_exchanges"] = opened
    row.update(extra)
    return row


def envelope(data: Any, year: Any = 2026, status: Any = "success") -> dict[str, Any]:
    return {"status": status, "year": year, "data": data}


cyclic: dict[str, Any] = {"status": "success"}
cyclic["data"] = cyclic

MS = 1_772_537_400_000  # 2026-03-03 17:00 IST in milliseconds
MS_END = 1_772_562_300_000  # 2026-03-03 23:55 IST

PAYLOADS: list[Any] = [
    ["2026-01-26", "2026-08-15"],
    {"holidays": ["2026-01-26"]},
    {"data": {"holidays": ["2026-03-04"]}},
    {"data": {"MCX": ["2026-10-20"], "nse": ["2026-10-21"]}},
    {"NSE": [{"date": "2026-04-14"}], "BSE": [{"holiday_date": "2026-04-14"}]},
    {"holidays": [{"holiday_date": "2026-12-25T00:00:00+05:30"}]},
    {"status": "success", "holidays": ["not-a-date", "2026-02-30", {"message": "closed"}]},
    {"status": "error", "year": 2026, "data": []},
    {"status": "OK", "year": "2026", "data": ["2026-01-26"]},
    {"status": "Success", "year": 2026.0, "data": ["2026-01-26"]},
    {"status": None, "data": ["2026-01-26"]},
    {"year": "twenty", "data": ["2026-01-26"]},
    {"year": None, "data": ["2026-01-26"]},
    {"year": True, "data": ["2026-01-26"]},
    {"year": "2026.5", "data": ["2026-01-26"]},
    {"year": 2026.5, "data": ["2026-01-26"]},
    {"year": " 2026 ", "data": ["2026-01-26"]},
    envelope([]),
    envelope({}),
    {"holidays": []},
    envelope("not-a-calendar"),
    envelope([entry("not-a-date", "TRADING_HOLIDAY")]),
    envelope([entry("2026-01-26", "TRADING_HOLIDAY", closed="NSE")]),
    envelope([entry("2026-01-26", "TRADING_HOLIDAY", opened="NSE")]),
    envelope(["2025-01-26"]),
    envelope([entry("2025-01-26", "TRADING_HOLIDAY")]),
    envelope(["2026-01-26", "2025-12-31"], year=None),
    envelope([entry("2026-01-26", "SPECIAL_SESSION", closed=[], opened=[session("NSE", "bad", MS_END)])]),
    envelope([entry("2026-01-26", "SPECIAL_SESSION", closed=[], opened=[session("NSE", MS_END, MS)])]),
    envelope([entry("2026-11-08", "SPECIAL_SESSION", closed=["NSE"], opened=[session("NSE", "18:00", "19:00")])]),
    envelope([entry("2026-04-17", "SPECIAL_SESSION", closed=["MCX"], opened=[session("MCX", "18:00", "00:15")])]),
    envelope([entry("2026-04-17", "SPECIAL_SESSION", closed=["MCX"], opened=[session("MCX", "10:00", "23:00")])]),
    envelope([entry("2026-04-17", "SPECIAL_SESSION", closed=["MCX"], opened=[session("MCX", "23:00", "10:00")])]),
    envelope(
        [entry("2026-04-17", "SPECIAL_SESSION", closed=["MCX"], opened=[session("MCX", "23:00", "11:00:00.000001")])]
    ),
    envelope([entry("2026-04-17", "SPECIAL_SESSION", closed=["MCX"], opened=[session("MCX", "10:00", "10:00")])]),
    envelope(
        [entry("2026-04-17", "SPECIAL_SESSION", closed=["MCX"], opened=[session("MCX", "10:00:00.5", "10:00:00.7")])]
    ),
    envelope(
        [
            entry(
                "2026-03-03",
                "TRADING_HOLIDAY",
                closed=["NSE"],
                opened=[session("MCX", "not-a-time", "23:55")],
            )
        ]
    ),
    envelope([entry("2026-01-26", "TRADING_HOLIDAY", closed=[], opened=[])]),
    envelope([entry("2026-01-26", "trading_holiday", closed=[" nse ", "", "  "], opened=[])]),
    envelope([entry("2026-01-26", "SETTLEMENT_HOLIDAY", closed=[], opened=[])]),
    envelope([entry("2026-01-26", " settlement_holiday ")]),
    envelope([entry("2026-01-26", None, description="Republic Day")]),
    envelope([entry("2026-01-26", None, closed=[])]),
    envelope([entry("2026-01-26", "")]),
    envelope([entry("2026-01-26", None, holiday_type=None, closed=["NSE"])]),
    {
        "status": "success",
        "year": 2026,
        "timezone": "Asia/Kolkata",
        "data": [
            {
                "date": "2026-03-03",
                "description": "Holi",
                "holiday_type": "TRADING_HOLIDAY",
                "closed_exchanges": ["NSE", "BSE", "NFO", "BFO", "CDS", "BCD"],
                "open_exchanges": [session("MCX", MS, MS_END)],
            },
            {
                "date": "2026-03-31",
                "description": "Settlement only",
                "holiday_type": "SETTLEMENT_HOLIDAY",
                "closed_exchanges": [],
                "open_exchanges": [],
            },
        ],
    },
    SPECIAL_PAYLOAD,
    envelope(
        [
            entry("2026-11-08", "SETTLEMENT_HOLIDAY", description="first"),
            entry("2026-11-08", "SPECIAL_SESSION", closed=["NSE"], opened=[session("NSE", "18:00", "19:00")]),
            entry(
                "2026-11-08",
                "TRADING_HOLIDAY",
                closed=["BSE"],
                opened=[session("NSE", "18:00", "19:00")],
                description="third",
            ),
            entry("2026-11-08", "SETTLEMENT_HOLIDAY", description="fourth"),
        ]
    ),
    envelope(
        [
            entry("2026-12-07", "SETTLEMENT_HOLIDAY"),
            entry("2026-12-07", "TRADING_HOLIDAY", closed=["NSE"]),
            entry("2026-12-08", "TRADING_HOLIDAY", closed=["NSE"]),
            entry("2026-12-08", "SETTLEMENT_HOLIDAY"),
        ]
    ),
    envelope(
        [
            entry(
                "2026-12-12",
                "SPECIAL_SESSION",
                closed=["CDS"],
                opened=[
                    session("cds", "18:00", "19:00", symbols=["eurusd", " gbpusd ", "", "EURUSD"]),
                    session("CDS", "18:00", "19:00", symbol=" usdinr ", symbols=("JPY",)),
                    session("CDS", "18:00", "19:00", symbols="EURUSD"),
                    session("CDS", "18:00", "19:00", symbol=0),
                    session("", "18:00", "19:00"),
                    session(None, "18:00", "19:00"),
                    session("BSE", "18:00", None),
                    session("BSE", True, False),
                    session("BSE", 1.5, 2),
                    session("BSE", "1.5", "2"),
                    session("BSE", "nan", "2"),
                    session("BSE", "inf", "2"),
                    session("BSE", "18:00", 19),
                    session("NSE_INDEX", "09:15", "15:30"),
                    session("MCX_INDEX", "09:15", "15:30"),
                    "not-a-session",
                    {"exchange": "NFO"},
                ],
            )
        ]
    ),
    envelope(
        [
            entry(
                "2026-12-13",
                "SPECIAL_SESSION",
                closed=["NSE"],
                opened=[
                    session("NSE", "T18:00", "19:00Z"),
                    session("NSE", "1800", "190000.25"),
                    session("NSE", "18:00:00+05:30", "19:00:00-01:00"),
                    session("NSE", "18", "19"),
                    session("NSE", " 18:00", "19:00"),
                    session("NSE", "24:00", "19:00"),
                    session("NSE", "18:00,5", "19:00"),
                    session("NSE", "1_800", "1_900"),
                    session("NSE", " 1800 ", "1900"),
                    session("NSE", "1e3", "2e3"),
                    session("NSE", "١٨٠٠", "١٩٠٠"),
                    session("NSE", 1_772_537_400, 1_772_562_300),
                    session("NSE", -5, 5),
                    session("NSE", 1e300, 1e301),
                    session("NSE", 10**30, 10**31),
                ],
            )
        ]
    ),
    envelope([{"date": "2026-01-26", "closed_exchanges": ["NSE", 7, None, True, 1.5]}]),
    envelope([{"date": 20260126}, {"date": "20260127"}, {"date": "2026-W05-3"}, {"trading_date": "2026-01-29"}]),
    envelope([{"date": "", "holiday_date": "2026-01-30"}, {"date": None, "trading_date": "2026-01-31"}, {"date": 0}]),
    envelope([{"date": "  2026-02-01  "}, {"date": " 2026-02-02"}, {"date": "2026-02-03junk"}, {"date": "2026-02-0"}]),
    envelope([{"date": ["2026-02-04"]}, {"date": {"d": 1}}, {"date": 2026.0204}, {"date": True}]),
    envelope(["2026-02-05", 20260206, None, ["2026-02-07"], {"date": "2026-02-08"}, "2026-02-09T10:00"]),
    envelope({"NSE": ["2026-03-01"], "BSE": "2026-03-02"}),
    envelope({"NSE": ["2026-03-01"], 5: ["2026-03-02"]}),
    envelope({"NSE": [entry("2026-03-01", "TRADING_HOLIDAY")], "MCX": ["2026-03-01"]}),
    envelope({"NSE": ({"date": "2026-03-04"},)}),
    {"data": {"data": {"holidays": {"NSE": ["2026-03-05"]}}}},
    {"holidays": {"status": "error", "data": ["2026-03-06"]}},
    {"data": None},
    {"data": 5},
    cyclic,
    "2026-01-26",
    None,
    5,
    [],
    ("2026-01-26",),
    {"2026-01-26"},
    envelope(
        [entry("2026-01-26", "SPECIAL_SESSION", closed=[], opened=[session("NSE", "09:00", "10:00")]), "2026-01-26"]
    ),
    envelope(
        [entry("2026-01-26", "SPECIAL_SESSION", closed=["NSE"], opened=[session("NSE", "09:00", "10:00")])], year=2027
    ),
    envelope(
        [
            entry(
                "2026-05-01",
                "TRADING_HOLIDAY",
                closed=["NSE"],
                opened=[session("MCX", "17:00", "23:55"), session("MCX", "17:00", "23:55")],
            )
        ]
    ),
]

EXCHANGES: list[Any] = ["NSE", "BSE", "MCX", "CDS", "NSE_INDEX", "BSE_INDEX", "MCX_INDEX", "nse ", "", None, "XYZ"]
YEARS: list[int | None] = [None, 2026, 2025]


def scheduler_days(payload: Any, year: str | None) -> Any:
    scheduler = TimeScheduler()
    with patch.object(TimeScheduler, "now_ist", return_value=ist(2026, 6, 1, 12, 0)):
        try:
            values = scheduler.set_holidays(payload, year=year)
        except Exception as exc:  # noqa: BLE001
            return error(exc)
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


def attempt(fn: Any) -> Any:
    try:
        return fn()
    except Exception as exc:  # noqa: BLE001
        return error(exc)


_SCALARS = (str, int, float, bool, type(None))
_MAX_PLAIN_DEPTH = 100


def _plain_key(key: Any) -> Any:
    if type(key) in _SCALARS:
        return key
    for kind in (bool, str, int, float):
        if isinstance(key, kind):
            return kind(key)
    return str(key)


def plain(value: Any, depth: int = 0, active: frozenset[int] = frozenset()) -> Any:
    """The payload as ``flinttrade_core.market_calendar`` hands it to Rust.

    A tuple or set becomes a list and a mapping a dict; a container that
    holds itself, or sits too deep, becomes its ``str()``, and so does any
    other object. Keys that are not plain values become their ``str()``.
    """
    if type(value) in _SCALARS:
        return value
    for kind in (bool, str, int, float):
        if isinstance(value, kind):
            return kind(value)
    if id(value) in active or depth > _MAX_PLAIN_DEPTH or not isinstance(value, (Mapping, list, tuple, set)):
        try:
            return str(value)
        except Exception:  # noqa: BLE001 - an object whose str() raises reads as no text
            return ""
    inner = active | {id(value)}
    if isinstance(value, Mapping):
        return {_plain_key(key): plain(item, depth + 1, inner) for key, item in value.items()}
    return [plain(item, depth + 1, inner) for item in value]


def record_calendar() -> list[dict[str, Any]]:
    cases = []
    for payload in PAYLOADS:
        text, _ = tagged.encode(plain(payload))
        rows = attempt(lambda payload=payload: market_calendar.normalise_market_calendar(payload))
        if isinstance(rows, list):
            rows = json.loads(tagged.encode(rows)[0])
        cases.append(
            {
                "payload": json.loads(text),
                "authoritative": {
                    str(year): attempt(
                        lambda payload=payload, year=year: market_calendar.is_authoritative_market_calendar(
                            payload, expected_year=year
                        )
                    )
                    for year in YEARS
                },
                "rows": rows,
                "holidays": [
                    [
                        exchange,
                        attempt(
                            lambda payload=payload, exchange=exchange: market_calendar.normalise_holiday_dates(
                                payload, exchange=exchange
                            )
                        ),
                    ]
                    for exchange in EXCHANGES
                ],
                "scheduler": {str(year): scheduler_days(payload, year) for year in (None, "2026", "2027")},
            }
        )
    return cases


# ---------------------------------------------------------------------------
# The cron manager
# ---------------------------------------------------------------------------


def record_jobs() -> dict[str, Any]:
    builtin = {
        name: {"trigger_type": spec["trigger_type"], "trigger_args": spec["trigger_args"]}
        for name, spec in cron_manager.DEFAULT_JOBS.items()
    }
    holiday_cases = []
    days = [date(2026, 3, 13) + timedelta(days=offset) for offset in range(10)] + [date(2026, 12, 25)]
    holiday_sets: list[Any] = [None, set(), {"2026-03-16"}, {"2026-12-25", "2026-03-20"}, {"2026-3-16"}, {"2026-03-14"}]
    for day in days:
        for holidays in holiday_sets:
            with patch("flinttrade_automation.cron_manager.datetime") as mock_dt:
                mock_dt.now.return_value = datetime(day.year, day.month, day.day, 10, 0, tzinfo=IST)
                answer = cron_manager._is_market_holiday(holidays)
            holiday_cases.append(
                {"date": day.isoformat(), "holidays": None if holidays is None else sorted(holidays), "python": answer}
            )
    years = []
    for year in (2019, 2020, 2024, 2026, 2050, 2051):
        manager = cron_manager.CronManager()
        try:
            values = sorted(manager.fail_closed_calendar_year(year))
            years.append({"year": year, "python": {"count": len(values), "first": values[0], "last": values[-1]}})
        except Exception as exc:  # noqa: BLE001
            years.append({"year": year, "python": error(exc)})
    return {"builtin": builtin, "market_holiday": holiday_cases, "fail_closed_year": years}


def main() -> None:
    write("standard.json", record_standard())
    write("fields.json", record_fields())
    write("fires.json", record_fires())
    write("gate.json", record_gate())
    write("gated.json", record_gated())
    write("calendar.json", record_calendar())
    write("jobs.json", record_jobs())


if __name__ == "__main__":
    main()
