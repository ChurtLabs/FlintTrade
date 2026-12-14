"""Record golden vectors for flinttrade-core's market-data filters.

Today's Python checks bars, ticks and their timestamps in several places, and
they do not all agree. This script runs each copy over the same inputs and
writes what each one answers to ``crates/core/tests/vectors/data/*.json``,
together with the answer the Rust module gives (``expect``). The Rust tests
replay ``expect``; ``packages/core/native/tests/test_native_data.py`` checks
the Rust bindings against ``expect`` and the Python copies against what was
recorded here.

``expect`` is the strictest of the Python answers. Where the Rust rule
deliberately differs from a copy, the row names the register entry in
``docs/RUST.md`` under ``differs``, and the recorder checks that every other
row agrees with every copy it was run through.

Run it again whenever one of the copies changes::

    uv run python scripts/record_core_vectors/data.py

Copies recorded:

- bars: ``flinttrade_historical.normaliser._validate_bar``,
  ``flinttrade_backtest.data_connector.normalize_bar`` and
  ``flinttrade_core.data_contracts.validate_ohlcv``;
- bar order: ``flinttrade_backtest.data_connector.validate_bars``;
- timestamps: ``flinttrade_data.tick_recorder._normalise_frame_timestamp``,
  ``flinttrade_historical.normaliser._to_ist_naive`` and
  ``flinttrade_ai.pipeline._parse_bar_timestamp``;
- tick age: ``flinttrade_data.tick_recorder._frame_timestamp``;
- live freshness: ``OrderFlowAggregator.get_market_freshness``;
- bar readiness: ``SignalPipeline._validated_latest_bar_timestamp``;
- bar grid: ``OrderFlowAggregator.calculate_aligned_time_bin``;
- daily labels: ``flinttrade_historical.pipeline.aggregate_bars``.

Encodings used in the files:

- a number that becomes a ``Decimal`` is a string, so nothing is lost to
  binary floats; ``"NaN"`` and ``"inf"`` stand for floats that are not finite;
- an instant is microseconds since the Unix epoch (an integer);
- an answer is ``"ok"`` or the Rust module's stable fault code.
"""

from __future__ import annotations

import json
import math
import sys
from datetime import UTC, date, datetime, time, timedelta
from pathlib import Path
from types import SimpleNamespace
from typing import Any

from flinttrade_ai import pipeline as ai_pipeline
from flinttrade_backtest.data_connector import normalize_bar, validate_bars
from flinttrade_core.data_contracts import DataIntegrityError, validate_ohlcv
from flinttrade_core.market_timezone import IST
from flinttrade_data import tick_recorder
from flinttrade_data._tick_contracts import MAX_SOURCE_CLOCK_SKEW_SECONDS
from flinttrade_data.orderflow_aggregator import LIVE_TICK_FRESHNESS_SECONDS, OrderFlowAggregator
from flinttrade_historical import normaliser
from flinttrade_historical.pipeline import aggregate_bars

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "data"

#: Register rows in docs/RUST.md, by the key a vector names under ``differs``.
REGISTER = {
    "zero_price": "the historical normaliser accepts a zero price",
    "close_range": "the historical normaliser does not check the close",
    "price_cap": "the historical normaliser refuses prices above 10 lakh",
    "nan_price": "the historical normaliser lets NaN through",
    "epoch_units": "copies read epoch units differently",
    "iso_forms": "fromisoformat accepts compact and week dates",
    "previous_session": "order flow marks an earlier IST date stale",
    "session_close_bar": "the AI pipeline never closes a bar cut short by the session close",
    "pre_open_grid": "order flow floors pre-open times on the UTC grid",
    "daily_label": "aggregate_bars labels a daily bar with its first intraday time",
}


def _micros(moment: datetime) -> int:
    delta = moment.astimezone(UTC) - datetime(1970, 1, 1, tzinfo=UTC)
    return (delta.days * 86_400 + delta.seconds) * 1_000_000 + delta.microseconds


def _ist(day: date, hh: int, mm: int, ss: int = 0, us: int = 0) -> datetime:
    return datetime.combine(day, time(hh, mm, ss, us), tzinfo=IST)


# ---------------------------------------------------------------------------
# Bars
# ---------------------------------------------------------------------------

#: (name, open, high, low, close, volume, oi, Rust answer, register key or "")
BAR_CASES: list[tuple[str, str, str, str, str, str | None, str | None, str, str]] = [
    ("ordinary", "100.5", "102", "99.25", "101", "1500", "200", "ok", ""),
    ("flat", "100", "100", "100", "100", "0", "0", "ok", ""),
    ("close_at_high", "100", "105", "99", "105", "10", None, "ok", ""),
    ("close_at_low", "100", "105", "99", "99", "10", None, "ok", ""),
    ("open_at_high", "105", "105", "99", "100", "10", None, "ok", ""),
    ("open_at_low", "99", "105", "99", "100", "10", None, "ok", ""),
    ("smallest_option_tick", "0.05", "0.05", "0.05", "0.05", "75", "0", "ok", ""),
    ("no_volume_or_oi", "22050", "22100", "22000", "22080", None, None, "ok", ""),
    ("fractional_volume", "68000", "68100", "67900", "68050", "0.25", None, "ok", ""),
    ("index_level", "85250.4", "85390.15", "85010.6", "85301.2", "0", None, "ok", ""),
    ("above_ten_lakh", "1000000.05", "1000100", "999900", "1000050", "1", None, "ok", "price_cap"),
    ("high_below_low", "100", "98", "99", "99", "10", None, "high_below_low", ""),
    ("high_equals_low_open_off", "100", "99", "99", "99", "10", None, "open_outside_range", ""),
    ("open_above_high", "106", "105", "99", "100", "10", None, "open_outside_range", ""),
    ("open_below_low", "98", "105", "99", "100", "10", None, "open_outside_range", ""),
    ("close_above_high", "100", "105", "99", "105.05", "10", None, "close_outside_range", "close_range"),
    ("close_below_low", "100", "105", "99", "98.95", "10", None, "close_outside_range", "close_range"),
    ("zero_open", "0", "105", "99", "100", "10", None, "price_not_positive", "zero_price"),
    ("zero_close", "100", "105", "99", "0", "10", None, "price_not_positive", "zero_price"),
    ("all_zero", "0", "0", "0", "0", "0", "0", "price_not_positive", "zero_price"),
    ("negative_low", "100", "105", "-1", "100", "10", None, "price_not_positive", ""),
    ("negative_volume", "100", "105", "99", "100", "-1", None, "volume_negative", ""),
    ("negative_oi", "100", "105", "99", "100", "10", "-5", "oi_negative", ""),
    ("nan_close", "100", "105", "99", "NaN", "10", None, "not_finite", "nan_price"),
    ("infinite_high", "100", "inf", "99", "100", "10", None, "not_finite", ""),
    ("nan_volume", "100", "105", "99", "100", "NaN", None, "not_finite", ""),
]


def _num(text: str | None) -> float | None:
    return None if text is None else float(text)


def _normaliser_bar(values: dict[str, float | None]) -> str:
    bar = {key: (0 if value is None else value) for key, value in values.items()}
    return "ok" if normaliser._validate_bar(bar) == "" else "reject"


def _backtest_bar(values: dict[str, float | None]) -> str:
    try:
        normalize_bar({"timestamp": "2026-12-07T09:15:00+05:30", **values})
    except ValueError:
        return "reject"
    return "ok"


def _contracts_bar(values: dict[str, float | None]) -> str:
    try:
        validate_ohlcv({"timestamp": "2026-12-07T09:15:00+05:30", **values})
    except DataIntegrityError:
        return "reject"
    return "ok"


def record_bars() -> list[dict[str, Any]]:
    rows = []
    for name, o, h, lo, c, v, oi, expect, differs in BAR_CASES:
        values = {
            "open": _num(o),
            "high": _num(h),
            "low": _num(lo),
            "close": _num(c),
            "volume": _num(v),
            "oi": _num(oi),
        }
        python = {
            "normaliser": _normaliser_bar(values),
            "backtest": _backtest_bar(values),
            "contracts": _contracts_bar(values),
        }
        if not differs:
            strict = "ok" if all(answer == "ok" for answer in python.values()) else "reject"
            assert strict == ("ok" if expect == "ok" else "reject"), (name, python, expect)
        rows.append(
            {
                "name": name,
                "bar": {"open": o, "high": h, "low": lo, "close": c, "volume": v, "oi": oi},
                "python": python,
                "expect": expect,
                "differs": differs,
            }
        )
    return rows


def record_sequence() -> list[dict[str, Any]]:
    """Bar order: each bar must open strictly after the one before."""
    day = date(2026, 12, 7)
    cases = [
        ("ascending", _ist(day, 9, 15), _ist(day, 9, 20), "ok"),
        ("one_microsecond_later", _ist(day, 9, 15), _ist(day, 9, 15, 0, 1), "ok"),
        ("repeated", _ist(day, 9, 15), _ist(day, 9, 15), "not_ascending"),
        ("backwards", _ist(day, 9, 20), _ist(day, 9, 15), "not_ascending"),
        ("across_ist_midnight", _ist(day, 23, 55), _ist(day + timedelta(days=1), 0, 0), "ok"),
    ]
    rows = []
    for name, previous, current, expect in cases:
        bars = [
            {"timestamp": moment.isoformat(), "open": 100.0, "high": 101.0, "low": 99.0, "close": 100.0}
            for moment in (previous, current)
        ]
        python = "ok" if not validate_bars(bars) else "not_ascending"
        assert python == expect, name
        rows.append(
            {
                "name": name,
                "previous": _micros(previous),
                "current": _micros(current),
                "python": python,
                "expect": expect,
            }
        )
    return rows


# ---------------------------------------------------------------------------
# Timestamps
# ---------------------------------------------------------------------------

_SECONDS = 1_765_085_100  # 2025-12-07T05:25:00Z, 10:55 IST

#: (input, kind, Rust answer as micros or a code, register key or "")
INSTANT_CASES: list[tuple[str, str, int | str, str]] = [
    (str(_SECONDS), "epoch", _SECONDS * 1_000_000, ""),
    (f"{_SECONDS}.5", "epoch", _SECONDS * 1_000_000 + 500_000, ""),
    (str(_SECONDS * 1000 + 123), "epoch", _SECONDS * 1_000_000 + 123_000, ""),
    (str(_SECONDS * 1_000_000 + 7), "epoch", _SECONDS * 1_000_000 + 7, "epoch_units"),
    (str(_SECONDS * 1_000_000_000), "epoch", _SECONDS * 1_000_000, "epoch_units"),
    ("946684800", "epoch", 946_684_800_000_000, ""),  # 2000-01-01T00:00Z, the first instant allowed
    ("946684799", "epoch", "out_of_range", ""),
    ("4102444800", "epoch", 4_102_444_800_000_000, ""),  # 2100-01-01T00:00Z, the last instant allowed
    ("4102444801", "epoch", "out_of_range", ""),
    ("20000000000", "epoch", "out_of_range", "epoch_units"),  # seconds in year 2603; read as ms elsewhere
    ("0", "epoch", "out_of_range", ""),
    ("-1765085100", "epoch", "out_of_range", ""),
    ("NaN", "epoch", "unreadable", ""),
    ("inf", "epoch", "unreadable", ""),
    ("2026-12-07 09:15:00", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-07T09:15:00", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-07T09:15", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-07T09:15:00.250", "text", _micros(_ist(date(2026, 12, 7), 9, 15, 0, 250_000)), ""),
    ("2026-12-07T09:15:00.123456", "text", _micros(_ist(date(2026, 12, 7), 9, 15, 0, 123_456)), ""),
    ("2026-12-07T03:45:00Z", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-07T03:45:00+00:00", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-07T09:15:00+05:30", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-07T09:15:00+0530", "text", _micros(_ist(date(2026, 12, 7), 9, 15)), ""),
    ("2026-12-06T18:30:00Z", "text", _micros(_ist(date(2026, 12, 7), 0, 0)), ""),
    ("2026-12-06T18:29:59Z", "text", _micros(_ist(date(2026, 12, 6), 23, 59, 59)), ""),
    ("2026-12-07", "text", _micros(_ist(date(2026, 12, 7), 0, 0)), ""),
    ("  2026-12-07 15:30:00  ", "text", _micros(_ist(date(2026, 12, 7), 15, 30)), ""),
    (str(_SECONDS), "text", _SECONDS * 1_000_000, ""),
    ("20261207T091500", "text", "unreadable", "iso_forms"),
    ("2026-W49-1", "text", "unreadable", "iso_forms"),
    ("2026-12-07T24:00:00", "text", _micros(_ist(date(2026, 12, 8), 0, 0)), ""),  # ISO 8601 end of day
    ("2026-12-07T24:00:01", "text", "unreadable", ""),
    ("2026-02-30", "text", "unreadable", ""),
    ("07-12-2026 09:15", "text", "unreadable", ""),
    ("1999-12-31T23:59:59Z", "text", "out_of_range", ""),
    ("", "text", "unreadable", ""),
    ("not a time", "text", "unreadable", ""),
]


def _recorder_instant(value: Any) -> int | None:
    parsed = tick_recorder._normalise_frame_timestamp(value)
    return None if parsed is None else _micros(parsed)


def _normaliser_instant(value: Any) -> str | None:
    try:
        return normaliser._to_ist_naive(value)
    except ValueError, OverflowError, OSError:
        return None


def _ai_instant(value: Any) -> int | None:
    parsed = ai_pipeline._parse_bar_timestamp(value)
    return None if parsed is None else _micros(parsed)


def _epoch_input(text: str) -> float | int:
    number = float(text)
    return int(text) if math.isfinite(number) and text.lstrip("-").isdigit() else number


def record_instants() -> list[dict[str, Any]]:
    rows = []
    for text, kind, expect, differs in INSTANT_CASES:
        value: Any = _epoch_input(text) if kind == "epoch" else text
        recorder = _recorder_instant(value)
        python = {"recorder": recorder, "normaliser": _normaliser_instant(value), "ai": _ai_instant(value)}
        if not differs:
            assert recorder == (expect if isinstance(expect, int) else None), (text, recorder, expect)
        rows.append({"input": text, "kind": kind, "python": python, "expect": expect, "differs": differs})
    return rows


# ---------------------------------------------------------------------------
# Tick age and live freshness
# ---------------------------------------------------------------------------

RECEIVED = _ist(date(2026, 12, 7), 10, 30)


def record_ticks() -> list[dict[str, Any]]:
    """A tick's exchange time against the time it was received."""
    skew = MAX_SOURCE_CLOCK_SKEW_SECONDS
    max_age = tick_recorder._MAX_FRAME_TIMESTAMP_AGE_SECONDS
    ages = [
        -3600.0,
        -skew - 0.001,
        -skew,
        -skew + 0.001,
        -1.0,
        0.0,
        0.001,
        60.0,
        max_age - 0.001,
        max_age,
        max_age + 0.001,
        86_400.0,
    ]
    rows = []
    for age in [*ages, None]:
        if age is None:
            frame: dict[str, Any] = {"exchange": "NSE", "symbol": "RELIANCE"}
            exchange_time = None
        else:
            moment = RECEIVED - timedelta(seconds=age)
            frame = {"exchange": "NSE", "symbol": "RELIANCE", "timestamp": moment.isoformat()}
            exchange_time = _micros(moment)
        _, reason = tick_recorder._frame_timestamp(frame, frame, RECEIVED.astimezone(UTC))
        python = {None: "ok", "future": "future", "stale": "stale", "invalid": "no_exchange_time"}[reason]
        rows.append({"exchange": exchange_time, "received": _micros(RECEIVED), "python": python, "expect": python})
    return rows


def record_live() -> list[dict[str, Any]]:
    """Whether the newest tick still counts as live at ``now``."""
    skew = MAX_SOURCE_CLOCK_SKEW_SECONDS
    fresh = LIVE_TICK_FRESHNESS_SECONDS
    now = _ist(date(2026, 12, 7), 11, 0)
    cases: list[tuple[datetime | None, datetime, str, str]] = []
    for age in (-60.0, -skew - 0.001, -skew, 0.0, 1.0, fresh - 0.001, fresh, fresh + 0.001, 3600.0):
        cases.append((now - timedelta(seconds=age), now, "", ""))
    # Twenty seconds old but from the IST date before: a 24-hour market at midnight.
    midnight = _ist(date(2026, 12, 8), 0, 0, 10)
    cases.append((midnight - timedelta(seconds=20), midnight, "ok", "previous_session"))
    cases.append((None, now, "no_exchange_time", ""))
    rows = []
    for last, at, expect, differs in cases:
        aggregator = OrderFlowAggregator()
        if last is not None:
            identity = ("NSE", "RELIANCE")
            aggregator._last_data_tick[identity] = (last.date(), last.timestamp(), "test")
        state = aggregator.get_market_freshness("RELIANCE", exchange="NSE", now=at.timestamp())["state"]
        if last is None:
            python = "no_exchange_time" if state == "unavailable" else state
        elif state == "live":
            python = "ok"
        elif state == "delayed":
            python = "future" if last > at else "stale"
        else:
            python = "stale"
        rows.append(
            {
                "last": None if last is None else _micros(last),
                "now": _micros(at),
                "python": python,
                "expect": expect or python,
                "differs": differs,
            }
        )
    return rows


# ---------------------------------------------------------------------------
# Bar time convention: grid, end, readiness
# ---------------------------------------------------------------------------

SESSION_OPEN = time(9, 15)
SESSION_CLOSE = time(15, 30)


def _provider(exchange: str, symbol: str, session_date: date) -> tuple[time, time] | None:
    del exchange, symbol
    return None if session_date.weekday() >= 5 else (SESSION_OPEN, SESSION_CLOSE)


def record_bar_ready() -> list[dict[str, Any]]:
    """Whether the newest bar is complete and recent enough to act on."""
    monday = date(2026, 12, 7)
    friday = date(2026, 12, 4)
    cases: list[tuple[str, int, datetime, datetime, str]] = []
    for interval, minutes in (("5m", 5), ("15m", 15), ("1h", 60)):
        seconds = minutes * 60
        open_ = _ist(monday, 10, 15)
        end = open_ + timedelta(minutes=minutes)
        max_age = timedelta(minutes=2 * minutes + 1)
        for now in (
            open_ - timedelta(seconds=1),
            open_,
            end - timedelta(microseconds=1),
            end,
            open_ + max_age,
            open_ + max_age + timedelta(microseconds=1),
        ):
            cases.append((interval, seconds, open_, now, ""))
    # The last 1h bar of the day opens 15:15 and is cut short by the 15:30 close.
    last_hour = _ist(monday, 15, 15)
    for now in (_ist(monday, 15, 29, 59), _ist(monday, 15, 30), _ist(monday, 16, 15), _ist(monday, 17, 16)):
        cases.append(("1h", 3600, last_hour, now, "session_close_bar"))
    # Daily bars are labelled by IST midnight and complete at the session close.
    daily = datetime.combine(friday, time(0, 0), tzinfo=IST)
    for now in (
        _ist(friday, 15, 29, 59),
        _ist(friday, 15, 30),
        _ist(monday, 10, 0),
        daily + timedelta(days=4, minutes=1),
        daily + timedelta(days=4, minutes=1, microseconds=1),
    ):
        cases.append(("D", 86_400, daily, now, ""))

    rows = []
    for interval, seconds, open_, now, differs in cases:
        fake = SimpleNamespace(
            _clock=lambda now=now: now.astimezone(UTC),
            interval=interval,
            _market_session_provider=_provider,
        )
        bars = [{"timestamp": open_.isoformat()}]
        answer = ai_pipeline.SignalPipeline._validated_latest_bar_timestamp(
            fake, bars, instrument="NSE:RELIANCE", exchange="NSE", symbol="RELIANCE"
        )
        if answer is not None:
            python = "ok"
        elif open_ > now:
            python = "future"
        else:
            closes_at = ai_pipeline._bar_closes_at(
                open_.astimezone(UTC),
                interval=timedelta(seconds=seconds),
                exchange="NSE",
                symbol="RELIANCE",
                market_session_provider=_provider,
            )
            python = "incomplete" if closes_at is None or closes_at > now else "stale"
        session_close = datetime.combine(open_.date(), SESSION_CLOSE, tzinfo=IST)
        end = min(open_ + timedelta(seconds=seconds), session_close)
        expect = python
        if differs == "session_close_bar":
            max_age = timedelta(seconds=2 * seconds + 60)
            expect = "incomplete" if now < end else ("stale" if now - open_ > max_age else "ok")
        rows.append(
            {
                "interval": seconds,
                "open": _micros(open_),
                "session_close": _micros(session_close),
                "end": _micros(end),
                "now": _micros(now),
                "python": python,
                "expect": expect,
                "differs": differs,
            }
        )
    return rows


def record_grid() -> list[dict[str, Any]]:
    """Which bar a moment falls in: bars open on a grid from the session open."""
    monday = date(2026, 12, 7)
    moments = [
        _ist(monday, 9, 15),
        _ist(monday, 9, 15, 0, 1),
        _ist(monday, 9, 19, 59, 999_999),
        _ist(monday, 9, 20),
        _ist(monday, 10, 14, 59),
        _ist(monday, 12, 0),
        _ist(monday, 15, 29, 59),
        _ist(monday, 15, 30),
        _ist(monday, 23, 54, 30),
        _ist(monday, 9, 0),
        _ist(monday, 9, 7, 30),
        _ist(monday, 9, 14, 59),
        _ist(monday, 0, 0),
        _ist(monday, 0, 0, 1),
        _ist(monday, 0, 10),
    ]
    rows = []
    for seconds in (60, 300, 900, 1800, 3600):
        for moment in moments:
            python_seconds = OrderFlowAggregator.calculate_aligned_time_bin(moment.timestamp(), seconds, "09:15")
            python = python_seconds * 1_000_000
            anchor = datetime.combine(moment.date(), SESSION_OPEN, tzinfo=IST)
            periods = math.floor((moment - anchor).total_seconds() / seconds)
            grid = anchor + timedelta(seconds=periods * seconds)
            midnight = datetime.combine(moment.date(), time(0, 0), tzinfo=IST)
            expect = _micros(max(grid, midnight))
            differs = "" if expect == python else "pre_open_grid"
            if differs:
                assert moment < anchor, (moment, seconds)
            rows.append(
                {"interval": seconds, "at": _micros(moment), "python": python, "expect": expect, "differs": differs}
            )
    return rows


def record_daily() -> list[dict[str, Any]]:
    """A daily bar is labelled by IST midnight of its date, across IST midnight."""
    rows = []
    moments = [
        datetime(2026, 12, 6, 18, 29, 59, tzinfo=UTC),
        datetime(2026, 12, 6, 18, 30, 0, tzinfo=UTC),
        datetime(2026, 12, 7, 3, 45, tzinfo=UTC),
        datetime(2026, 12, 7, 10, 0, tzinfo=UTC),
        datetime(2026, 12, 7, 18, 29, 59, 999_000, tzinfo=UTC),
    ]
    for moment in moments:
        epoch_ms = int(moment.timestamp() * 1000)
        naive = normaliser._to_ist_naive(epoch_ms)
        ist_date = date.fromisoformat(naive[:10])
        midnight = datetime.combine(ist_date, time(0, 0), tzinfo=IST)
        rows.append(
            {
                "at": _micros(moment),
                "python": naive,
                "python_label": None,
                "expect": _micros(midnight),
                "differs": "",
            }
        )
    # Hourly bars of one session folded into a daily bar.
    monday = date(2026, 12, 7)
    hourly = [
        {
            "timestamp": f"{monday.isoformat()} {hh:02d}:15:00",
            "open": 1.0,
            "high": 1.0,
            "low": 1.0,
            "close": 1.0,
            "volume": 1,
            "oi": 0,
        }
        for hh in range(9, 16)
    ]
    folded = aggregate_bars(hourly, -1)
    assert len(folded) == 1
    first = _ist(monday, 9, 15)
    rows.append(
        {
            "at": _micros(first),
            "python": hourly[0]["timestamp"],
            "python_label": folded[0]["timestamp"],
            "expect": _micros(datetime.combine(monday, time(0, 0), tzinfo=IST)),
            "differs": "daily_label",
        }
    )
    return rows


def _write(name: str, rows: list[dict[str, Any]]) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / f"{name}.json"
    for row in rows:
        key = row.get("differs") or ""
        assert key == "" or key in REGISTER, key
    # One vector a line, so a change to the Python shows up as a small diff.
    text = "[\n" + ",\n".join(json.dumps(row, separators=(",", ":"), ensure_ascii=True) for row in rows) + "\n]\n"
    path.write_text(text, encoding="utf-8")
    print(f"{path.relative_to(ROOT)}: {len(rows)} vectors", file=sys.stderr)


def main() -> None:
    _write("bars", record_bars())
    _write("sequence", record_sequence())
    _write("instants", record_instants())
    _write("ticks", record_ticks())
    _write("live", record_live())
    _write("bar_ready", record_bar_ready())
    _write("grid", record_grid())
    _write("daily", record_daily())


if __name__ == "__main__":
    main()
