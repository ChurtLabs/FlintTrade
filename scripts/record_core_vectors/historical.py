"""Record golden vectors for flinttrade-core's historical-data maths.

``flinttrade_core::history`` holds the pure part of the historical-data
package (``flinttrade_historical``): the interval choices and their
intersection (``intervals``), the download plan and the combining of chunk
results (``downloader``), expiry reading, the weekly and monthly expiries and
the continuous-futures roll plan (``expiry_manager``), the bar normaliser
(``normaliser``), bar aggregation (``pipeline.aggregate_bars``) and the
history publication's merge (``history_manifest.build_history``). This script
runs today's Python on made-up inputs, broken ones included, and writes
``crates/core/tests/vectors/historical/``:

    intervals.json   interval choices from adapter capabilities, and the
                     intervals several brokers share
    downloader.json  the canonical interval and chunk size, date chunks,
                     combined chunk results and whole downloads through a
                     fake client
    expiry.json      expiry reading, the nearest, weekly and monthly
                     expiries, futures symbols and continuous futures
                     through a fake client
    normalise.json   the normaliser on dict bars
    aggregate.json   ``aggregate_bars``
    manifest.json    ``build_history``, with each SHA-256 written as
                     ``"$digest"`` (the replay hashes the document again)

Values that JSON cannot hold are written as ``{"$v": kind, ...}``: a float
that is not finite (``float``), an int past 64 bits (``int``), a ``Decimal``
(``decimal``), a ``datetime`` (``datetime``: ``naive`` ISO text, or
``utc`` ISO text and ``offset_seconds`` for an aware one) and a dict with keys
that are not text (``dict``, a list of pairs) and a tuple (``tuple``). The Rust replay skips a case
that holds a ``decimal``, a ``datetime`` or such a dict; the Python replay
builds every value again. Outputs are written the same way.

No time written in these vectors falls on the default session open: bars
start a minute after it, aggregation cases name their own session open, and
the cases that use the default write their times as aware datetimes, kept in
UTC.

The historical package now calls the Rust port, so this recorder must be run
against the Python bodies it was written for (commit 8ce6261, before the
cut-over)::

    uv run python scripts/record_core_vectors/historical.py
"""

from __future__ import annotations

import json
import math
from datetime import UTC, date, datetime, timedelta, timezone
from decimal import Decimal
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from flinttrade_core.data_contracts import digest
from flinttrade_core.models import OHLCV
from flinttrade_historical import downloader, expiry_manager, history_manifest, intervals, normaliser, pipeline

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "historical"
IST = timezone(timedelta(hours=5, minutes=30))
INT_MIN, INT_END = -(2**63), 2**63


# ---------------------------------------------------------------------------
# Value encoding
# ---------------------------------------------------------------------------


def enc(value: Any) -> Any:  # noqa: ANN401
    """A Python value as vector JSON (see the module docstring)."""
    kind = type(value)
    if value is None or kind is bool or kind is str:
        return value
    if kind is int:
        return value if INT_MIN <= value < INT_END else {"$v": "int", "text": str(value)}
    if kind is float:
        if math.isfinite(value):
            return value
        return {"$v": "float", "text": "nan" if value != value else ("inf" if value > 0 else "-inf")}
    if kind is Decimal:
        return {"$v": "decimal", "text": str(value)}
    if kind is datetime:
        if value.tzinfo is None:
            return {"$v": "datetime", "naive": value.isoformat()}
        offset = value.utcoffset()
        assert offset is not None
        return {
            "$v": "datetime",
            "utc": value.astimezone(UTC).isoformat(),
            "offset_seconds": int(offset.total_seconds()),
        }
    if kind is list:
        return [enc(item) for item in value]
    if kind is tuple:
        return {"$v": "tuple", "items": [enc(item) for item in value]}
    if kind is dict:
        if all(type(key) is str and not key.startswith("$") for key in value):
            return {key: enc(item) for key, item in value.items()}
        return {"$v": "dict", "items": [[enc(key), enc(item)] for key, item in value.items()]}
    raise TypeError(f"cannot record {kind.__name__}")


def raised(exc: BaseException) -> dict[str, Any]:
    return {"raises": type(exc).__name__, "message": str(exc)}


def attempt(call: Any) -> Any:  # noqa: ANN401
    try:
        return call()
    except Exception as exc:  # noqa: BLE001
        return raised(exc)


def write(name: str, rows: list[dict[str, Any]]) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(rows, indent=None, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    (OUT / f"{name}.json").write_text(text + "\n", encoding="utf-8")
    print(f"{name}: {len(rows)} cases")


# ---------------------------------------------------------------------------
# intervals
# ---------------------------------------------------------------------------


def record_intervals() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for broker, values in sorted(intervals.SUPPORTED_INTERVALS_PER_BROKER.items()):
        spec = intervals.NATIVE_ADAPTER_SPECS[broker].capabilities
        rows.append(
            {
                "kind": "choices",
                "note": f"adapter {broker}",
                "minutes": list(spec.historical_intraday_intervals_minutes),
                "calendar": list(spec.historical_calendar_intervals),
                "python": values,
            }
        )
    made_up = [
        ([], []),
        ([1], ["D"]),
        ([60, 1, 60, 30, 120, 90], ["1D", "1W", "1M"]),
        ([240, 3, 5, 3], ["1d", "1D", "W"]),
        ([0, -60, -30, 59, 61, 1440], ["Day", "1d"]),
        ([60], ["1h", "D"]),
        ([2, 10, 25, 45, 180, 375], []),
    ]
    for minutes, calendar in made_up:
        spec = SimpleNamespace(
            capabilities=SimpleNamespace(
                historical_intraday_intervals_minutes=minutes, historical_calendar_intervals=calendar
            )
        )
        with patch.object(intervals, "NATIVE_ADAPTER_SPECS", {"made_up": spec}):
            value = intervals._interval_choices()["made_up"]
        rows.append({"kind": "choices", "note": "made up", "minutes": minutes, "calendar": calendar, "python": value})
    table = {
        "a": ["1m", "5m", "15m", "1h", "d"],
        "b": ["5m", "1m", "1h", "w"],
        "c": ["15m", "5m", "d", "1m"],
        "empty": [],
    }
    for brokers in [
        [],
        ["a"],
        ["a", "b"],
        ["b", "a"],
        ["a", "b", "c"],
        ["c", "a"],
        ["a", "empty"],
        ["empty", "a"],
        ["a", "unknown"],
        ["a", "a"],
        [" A ", "b"],
    ]:
        with patch.object(intervals, "SUPPORTED_INTERVALS_PER_BROKER", table):
            value = intervals.get_common_intervals(brokers)
        rows.append({"kind": "common", "table": table, "brokers": brokers, "python": value})
    return rows


# ---------------------------------------------------------------------------
# downloader
# ---------------------------------------------------------------------------


class FakeClient:
    """Answers history requests from a table and records every call."""

    def __init__(self, answers: dict[tuple[str, str, str], Any]) -> None:
        self.answers = answers
        self.calls: list[list[str]] = []

    def history(self, *, symbol: str, exchange: str, interval: str, start_date: str, end_date: str) -> Any:  # noqa: ANN401
        self.calls.append([symbol, exchange, interval, start_date, end_date])
        answer = self.answers.get((symbol, start_date, end_date), [])
        if isinstance(answer, Exception):
            raise answer
        return answer

    def expiry(self, symbol: str, exchange: str, *, instrumenttype: str) -> Any:  # noqa: ANN401
        return self.answers.get(("expiry", symbol, instrumenttype), [])


def ohlcv(ts: str, close: float = 100.0, volume: int = 10) -> OHLCV:
    return OHLCV(timestamp=ts, open=close, high=close + 1, low=close - 1, close=close, volume=volume)


def bar_json(bar: OHLCV) -> dict[str, Any]:
    return enc(bar.model_dump())


def record_downloader() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    codes = [
        "1m",
        "2m",
        "3m",
        "5m",
        "10m",
        "15m",
        "30m",
        "1h",
        "1d",
        "D",
        "1W",
        "1M",
        "d",
        "1H",
        "4h",
        "60m",
        "1w",
        "",
        " 5m",
        "W",
        "M",
        "1D",
        "weird",
    ]
    for code in codes:
        canonical = downloader._INTERVAL_MAP.get(code, code)
        rows.append(
            {
                "kind": "interval",
                "interval": code,
                "python": {"canonical": canonical, "intraday": canonical in downloader._INTRADAY_INTERVALS},
            }
        )

    def chunks(start: date, end: date, days: int, note: str = "") -> None:
        try:
            value: Any = [[a.isoformat(), b.isoformat()] for a, b in downloader.compute_date_chunks(start, end, days)]
        except Exception as exc:  # noqa: BLE001
            value = raised(exc)
        rows.append(
            {
                "kind": "chunks",
                "note": note,
                "start": start.isoformat(),
                "end": end.isoformat(),
                "days": days,
                "python": value,
            }
        )

    chunks(date(2026, 1, 1), date(2026, 1, 15), 30)
    chunks(date(2026, 1, 1), date(2026, 1, 30), 30, "exactly one chunk")
    chunks(date(2026, 1, 1), date(2026, 1, 31), 30, "one day over")
    chunks(date(2026, 1, 1), date(2026, 2, 15), 30)
    chunks(date(2025, 1, 1), date(2025, 12, 31), 30)
    chunks(date(2025, 1, 1), date(2025, 12, 31), 365)
    chunks(date(2024, 1, 1), date(2024, 12, 31), 365, "leap year")
    chunks(date(2024, 2, 20), date(2024, 3, 10), 7, "across a leap day")
    chunks(date(2026, 3, 16), date(2026, 3, 16), 30, "one day")
    chunks(date(2026, 3, 16), date(2026, 3, 18), 1, "one-day chunks")
    chunks(date(2026, 3, 18), date(2026, 3, 16), 30, "start after end")
    chunks(date(2000, 1, 1), date(2026, 12, 31), 999_999_999, "largest timedelta")
    chunks(date(2026, 1, 1), date(2026, 1, 2), 1_000_000_000, "timedelta past its range")
    chunks(date(9999, 12, 1), date(9999, 12, 31), 10, "ends on date.max")
    chunks(date(9999, 12, 1), date(9999, 12, 30), 10, "ends the day before date.max")
    chunks(date(9999, 12, 20), date(9999, 12, 30), 30, "chunk end past date.max")
    chunks(date(1, 1, 6), date(1, 1, 9), -1, "negative chunk walks back to date.min")
    chunks(date(1, 1, 1), date(1, 1, 3), 2, "from date.min")
    # A chunk size of zero never ends in Python (the cursor never moves), so
    # it cannot be recorded; Rust refuses it (register row history-chunk-days).
    rows.append(
        {
            "kind": "chunks",
            "note": "zero never ends in Python",
            "start": "2026-01-01",
            "end": "2026-01-02",
            "days": 0,
            "python": {"hangs": True},
            "rust": {"raises": "ValueError"},
            "register": "history-chunk-days",
        }
    )
    rows.append(
        {
            "kind": "chunks",
            "note": "negative walks back in Python",
            "start": "2026-01-01",
            "end": "2026-01-02",
            "days": -1,
            "python": {"hangs": True},
            "rust": {"raises": "ValueError"},
            "register": "history-chunk-days",
        }
    )
    for row in rows:
        if row.get("kind") == "chunks" and row["days"] == -1 and row["start"] == "0001-01-06":
            row["rust"] = {"raises": "ValueError"}
            row["register"] = "history-chunk-days"

    combine_cases = [
        [],
        ["2026-01-01 09:16:00"],
        ["2026-01-02", "2026-01-01", "2026-01-02", "2026-01-03", "2026-01-01"],
        ["b", "a", "c", "a", "b"],
        ["2026-01-01 10:00:00", "2026-01-01 09:59:00", "2026-01-01 10:00:00"],
        ["", "z", "", "Z", "é", "e"],
        ["2026-01-01T09:16:00+05:30", "2026-01-01 09:16:00", "2026-01-01T03:46:00Z"],
    ]
    for stamps in combine_cases:
        bars = [ohlcv(ts, close=100 + i) for i, ts in enumerate(stamps)]
        seen: set[str] = set()
        unique = []
        for i, bar in enumerate(bars):
            if bar.timestamp not in seen:
                seen.add(bar.timestamp)
                unique.append((i, bar))
        unique.sort(key=lambda item: item[1].timestamp)
        rows.append({"kind": "combine", "timestamps": stamps, "python": [i for i, _ in unique]})

    downloads = [
        (
            "RELIANCE",
            "NSE",
            "5m",
            "2026-01-01",
            "2026-02-15",
            {
                ("RELIANCE", "2026-01-01", "2026-01-30"): [ohlcv("2026-01-02 09:16:00"), ohlcv("2026-01-01 09:16:00")],
                ("RELIANCE", "2026-01-31", "2026-02-15"): [
                    ohlcv("2026-01-30 09:16:00"),
                    ohlcv("2026-01-02 09:16:00", 5),
                ],
            },
        ),
        (
            "NIFTY",
            "NSE_INDEX",
            "1d",
            "2025-01-01",
            "2026-03-01",
            {
                ("NIFTY", "2025-01-01", "2026-01-01"): RuntimeError("broker down"),
                ("NIFTY", "2026-01-02", "2026-03-01"): [ohlcv("2026-01-05 00:00:00")],
            },
        ),
        ("X", "NSE", "D", "2026-03-02", "2026-03-01", {}),
        ("X", "NSE", "weird", "2026-03-01", "2026-03-01", {("X", "2026-03-01", "2026-03-01"): None}),
    ]
    for symbol, exchange, interval, start, end, answers in downloads:
        client = FakeClient(answers)
        result = downloader.HistoricalDownloader(client).download(symbol, exchange, interval, start, end)
        rows.append(
            {
                "kind": "download",
                "input": {"symbol": symbol, "exchange": exchange, "interval": interval, "start": start, "end": end},
                "answers": [
                    {
                        "key": list(key),
                        "value": raised(value)
                        if isinstance(value, Exception)
                        else None
                        if value is None
                        else [bar_json(bar) for bar in value],
                    }
                    for key, value in answers.items()
                ],
                "python": {
                    "calls": client.calls,
                    "interval": result.interval,
                    "bars": [bar_json(bar) for bar in result.bars],
                    "chunks_fetched": result.chunks_fetched,
                    "errors": result.errors,
                },
            }
        )
    return rows


# ---------------------------------------------------------------------------
# expiry_manager
# ---------------------------------------------------------------------------


def record_expiry() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    texts = [
        "260326",
        "251231",
        "2026-03-26",
        "20260326",
        "2026-W13-4",
        "26-MAR-26",
        "26-mar-26",
        "2-APR-26",
        "02-Apr-26",
        " 26-MAR-26 ",
        "31-FEB-26",
        "26MAR26",
        "",
        "   ",
        "abc",
        "26-MAR-2026",
        "26-MAR-6",
        "1-JAN-69",
        "1-JAN-68",
        "31-DEC-99",
        "00-JAN-26",
        "32-JAN-26",
        "3-SEPT-26",
        "29-FEB-24",
        "29-FEB-25",
        "260230",
        "991231",
        "690101",
        "680101",
        "1٣-MAR-26",
        "26-MAR-٢٦",
        " 26-MAR-26",
        "26–MAR–26",
        "26-MAR-26x",
        "x26-MAR-26",
        "  260326\n",
        "2026-13-01",
        "9999-12-31",
        "0001-01-01",
    ]
    for value in texts:
        try:
            answer: Any = expiry_manager._parse_expiry_date(value).isoformat()
        except Exception as exc:  # noqa: BLE001
            answer = raised(exc)
        rows.append({"kind": "parse", "value": value, "python": answer})

    lists = [
        [],
        ["260326"],
        ["260326", "260402"],
        ["26-MAR-26", "02-APR-26", "09-APR-26", "30-APR-26", "28-MAY-26"],
        ["260430", "260402", "bad", "260409", "260416", "260423", "260528", "260625", "260924"],
        ["2026-01-29", "260129", "29-JAN-26", "2026-02-26"],
        ["260105", "260114", "260122", "260130"],
        ["251230", "260106", "260113", "251223"],
        ["bad", "worse"],
    ]
    refs = [date(2026, 1, 1), date(2026, 4, 9), date(2026, 4, 10), date(2030, 1, 1), date(2025, 12, 30)]
    for dates in lists:
        info = expiry_manager.ExpiryInfo(symbol="NIFTY", exchange="NFO", expiry_dates=list(dates))
        rows.append(
            {
                "kind": "info",
                "dates": dates,
                "python": {
                    "dated": [[d.isoformat(), s] for d, s in expiry_manager._dated_expiries(dates)],
                    "nearest": [[ref.isoformat(), info.nearest(ref)] for ref in refs],
                    "weekly": attempt(info.weekly),
                    "monthly": info.monthly(),
                },
            }
        )

    for underlying, value in [
        ("NIFTY", "260326"),
        ("BANKNIFTY", "261231"),
        ("CRUDEOIL", "260115"),
        ("NIFTY", "26-MAR-26"),
        ("NIFTY", "2026-09-29"),
        ("NIFTY", "bad"),
        ("", "260326"),
        ("SENSEX", "000101"),
        ("X", "0001-01-01"),
        ("X", "9999-12-31"),
    ]:
        rows.append(
            {
                "kind": "symbol",
                "underlying": underlying,
                "value": value,
                "python": expiry_manager.ExpiryManager._build_futures_symbol(underlying, value),
            }
        )

    continuous = [
        (
            "NIFTY",
            "1d",
            "2026-01-01",
            "2026-04-30",
            ["260127", "260224", "260331", "260428", "260526"],
            {
                ("NIFTY26JANFUT", "2026-01-01", "2026-01-27"): [
                    ohlcv("2026-01-02 00:00:00"),
                    ohlcv("2026-01-27 00:00:00"),
                ],
                ("NIFTY26FEBFUT", "2026-01-28", "2026-02-24"): [
                    ohlcv("2026-01-28 00:00:00"),
                    ohlcv("2026-02-02 00:00:00"),
                ],
                ("NIFTY26MARFUT", "2026-02-25", "2026-03-31"): RuntimeError("gap"),
                ("NIFTY26APRFUT", "2026-04-01", "2026-04-28"): [ohlcv("2026-04-01 00:00:00")],
            },
        ),
        (
            "NIFTY",
            "1d",
            "2026-03-10",
            "2026-03-20",
            ["26-MAR-26", "02-APR-26", "26-FEB-26", "29-JAN-26", "31-DEC-25", "bad"],
            {},
        ),
        (
            "BANKNIFTY",
            "5m",
            "2026-02-01",
            "2026-02-10",
            ["260224"],
            {
                ("BANKNIFTY26FEBFUT", "2026-02-01", "2026-02-10"): [ohlcv("2026-02-02 09:16:00")],
            },
        ),
        ("NIFTY", "1d", "2026-06-01", "2026-06-30", ["260127"], {}),
        ("NIFTY", "1d", "2026-06-01", "2026-06-30", [], {}),
        ("NIFTY", "1d", "2026-01-01", "2026-01-31", ["260115", "260115", "260129", "260226"], {}),
        ("NIFTY", "1d", "2026-01-20", "2026-01-10", ["260127"], {}),
        ("NIFTY", "1d", "0001-01-10", "0001-03-01", ["0001-02-01"], {}),
    ]
    for underlying, interval, start, end, expiries, answers in continuous:
        client = FakeClient({**answers, ("expiry", underlying, "futures"): expiries})
        manager = expiry_manager.ExpiryManager(client)
        try:
            bars = manager.build_continuous_futures(underlying, "NFO", interval, start, end)
            answer: Any = {"calls": client.calls, "bars": [enc(vars(bar)) for bar in bars]}
        except Exception as exc:  # noqa: BLE001
            answer = {"calls": client.calls, **raised(exc)}
        rows.append(
            {
                "kind": "continuous",
                "input": {
                    "underlying": underlying,
                    "interval": interval,
                    "start": start,
                    "end": end,
                    "expiries": expiries,
                },
                "answers": [
                    {
                        "key": list(key),
                        "value": raised(value) if isinstance(value, Exception) else [bar_json(bar) for bar in value],
                    }
                    for key, value in answers.items()
                ],
                "python": answer,
            }
        )
    return rows


# ---------------------------------------------------------------------------
# normaliser
# ---------------------------------------------------------------------------


def nbar(bar: normaliser.NormalisedBar) -> dict[str, Any]:
    return enc(vars(bar))


def record_normalise() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []

    def case(
        note: str,
        bars: list[Any],
        *,
        symbol: str = "",
        exchange: str = "",
        interval: str = "",
        cutoff: bool = True,
        drop: bool = True,
        fill: bool = False,
    ) -> None:
        result = normaliser.normalise(
            bars,
            symbol=symbol,
            exchange=exchange,
            interval=interval,
            apply_intraday_cutoff=cutoff,
            drop_invalid=drop,
            forward_fill=fill,
        )
        rows.append(
            {
                "kind": "normalise",
                "note": note,
                "options": {
                    "symbol": symbol,
                    "exchange": exchange,
                    "interval": interval,
                    "cutoff": cutoff,
                    "drop_invalid": drop,
                    "forward_fill": fill,
                },
                "bars": enc(bars),
                "python": {
                    "bars": [nbar(b) for b in result.bars],
                    "dropped": result.dropped,
                    "warnings": result.warnings,
                    "error": result.error,
                },
            }
        )

    def b(ts: Any, o: Any = 100, h: Any = 101, lo: Any = 99, c: Any = 100.5, v: Any = 1000, **extra: Any) -> dict:  # noqa: ANN401
        return {"timestamp": ts, "open": o, "high": h, "low": lo, "close": c, "volume": v, **extra}

    case("empty", [])
    case("one bar", [b("2026-03-16 09:16:00")], symbol="RELIANCE", exchange="NSE", interval="5m")
    case("sorted oldest first", [b("2026-03-16 10:00:00"), b("2026-03-16 09:16:00"), b("2026-03-15 09:16:00")])
    case("duplicates are kept", [b("2026-03-16 09:16:00"), b("2026-03-16 09:16:00", c=100.25)])
    case(
        "column aliases",
        [
            {"Timestamp": "2026-03-16 09:20:00", "Open": 1, "High": 2, "Low": 0.5, "Close": 1.5, "Volume": 10, "OI": 7},
            {"datetime": "2026-03-16 09:21:00", "Open": 1, "High": 2, "Low": 1, "Close": 1, "OpenInterest": 3},
            {"DATE": "2026-03-16", "OPEN": 3, "HIGH": 4, "LOW": 2, "CLOSE": 3, "VOLUME": 5, "open_interest": 9},
            {"time": "2026-03-16 09:22:00", "date": "2026-03-17", "open": 1, "high": 1, "low": 1, "close": 1},
            {"Date": 1773632820, "o": 5, "open": 2, "high": 2, "low": 2, "close": 2},
        ],
    )
    case(
        "later key wins",
        [{"timestamp": "2026-03-16 09:30:00", "Open": 5, "open": 2, "high": 3, "low": 1, "close": 2, "Close": 2.5}],
    )
    case(
        "missing timestamp",
        [{"open": 1, "high": 1, "low": 1, "close": 1}, b(""), b(None), b(0), b("2026-03-16 09:17:00")],
    )
    case(
        "bad timestamps",
        [
            b("not a time"),
            b("2026-02-30 09:17:00"),
            b(True),
            b([1, 2]),
            b(1.5e30),
            b("1999-12-31 23:59:59"),
            b("2100-01-01 00:00:00"),
            b(float("nan")),
            b(float("inf")),
            b("2026-03-16 09:17:00"),
        ],
    )
    case(
        "epochs",
        [
            b(1773632820),
            b(1773632820000),
            b(1773632820000000),
            b(1773632820000000000),
            b(1773632820.5),
            b("1773632820"),
            b(4102444800),
            b(946684800),
        ],
        interval="1d",
    )
    case(
        "iso forms",
        [
            b("2026-03-16T03:47:00Z"),
            b("2026-03-16T09:18:00+05:30"),
            b("2026-03-16T04:00:00+00:00"),
            b("2026-03-16 09:19:30.999"),
            b("2026-03-16"),
            b("2026-03-16T23:59:59-05:00"),
        ],
    )
    case(
        "intraday cutoff",
        [
            b("2026-03-16 15:29:59"),
            b("2026-03-16 15:30:00"),
            b("2026-03-16 23:00:00"),
            b("2026-03-16 00:00:00"),
            b("2026-03-16"),
        ],
        interval="5m",
    )
    case("cutoff only intraday", [b("2026-03-16 15:30:00"), b("2026-03-16 20:00:00")], interval="1d")
    case("cutoff off", [b("2026-03-16 15:30:00")], interval="1m", cutoff=False)
    for code in ["1m", "2m", "3m", "10m", "15m", "30m", "1h", "D", "1H", "60m", "4h", ""]:
        case(f"cutoff with interval {code!r}", [b("2026-03-16 15:45:00")], interval=code)
    case(
        "numeric text",
        [
            b("2026-03-16 09:17:00", "100", " 101.5 ", "1_00", "1e2", "1_000.0"),
            b("2026-03-16 09:18:00", "１００", "101", "99", "100", "١٠"),
        ],
    )
    case(
        "non-numeric",
        [
            b("2026-03-16 09:17:00", "abc"),
            b("2026-03-16 09:18:00", h=[1]),
            b("2026-03-16 09:19:00", v="1e3x"),
            b("2026-03-16 09:20:00", v=float("nan")),
            b("2026-03-16 09:21:00", oi="x"),
            b("2026-03-16 09:22:00", v={"a": 1}),
            b("2026-03-16 09:23:00", lo="_1"),
        ],
    )
    case(
        "falsy numbers are zero",
        [
            b("2026-03-16 09:17:00", "", 1, 0, 1),
            b("2026-03-16 09:18:00", None, 1, 0, 0.5),
            b("2026-03-16 09:19:00", 0, 0, 0, 0, None),
        ],
    )
    case("bools are numbers", [b("2026-03-16 09:17:00", True, True, True, True, True)])
    case(
        "volume truncates",
        [
            b("2026-03-16 09:17:00", v=10.9),
            b("2026-03-16 09:18:00", v=-0.5),
            b("2026-03-16 09:19:00", v="12.999"),
            b("2026-03-16 09:20:00", v=1e20),
        ],
    )
    case("volume past a decimal", [b("2026-03-16 09:17:00", v=1e30)])
    case("volume infinite", [b("2026-03-16 09:17:00", v=float("inf"))])
    case("price past a decimal", [b("2026-03-16 09:17:00", 1e300, 1e300, 1e300, 1e300)])
    case("tiny price", [b("2026-03-16 09:17:00", 1e-30, 1e-30, 1e-30, 1e-30)])
    case("big int", [b("2026-03-16 09:17:00", 2**70, 2**70, 2**70, 2**70)])
    case("int past float", [b("2026-03-16 09:17:00", 10**400)])
    case(
        "invalid dropped",
        [
            b("2026-03-16 09:17:00", 0, 1, 0, 1),
            b("2026-03-16 09:18:00", 5, 4, 3, 4),
            b("2026-03-16 09:19:00", 5, 6, 3, 7),
            b("2026-03-16 09:20:00", 2, 6, 3, 4),
            b("2026-03-16 09:21:00", v=-1),
            b("2026-03-16 09:22:00", oi=-1),
            b("2026-03-16 09:23:00", float("nan"), 1, 1, 1),
            b("2026-03-16 09:24:00", -1, 1, -2, 0),
        ],
    )
    case("invalid kept", [b("2026-03-16 09:17:00", 0, 1, 0, 1), b("2026-03-16 09:18:00", 5, 4, 3, 4)], drop=False)
    case(
        "commodity future below zero",
        [b("2020-04-20 20:00:00", -10, 5, -40, -37)],
        symbol="CRUDEOIL20APRFUT",
        exchange="MCX",
    )
    case(
        "commodity option below zero",
        [b("2020-04-20 20:00:00", -10, 5, -40, -37)],
        symbol="CRUDEOIL20APR100CE",
        exchange="MCX",
    )
    case(
        "symbol from the bars",
        [
            b("2020-04-20 20:00:00", -10, 5, -40, -37, symbol="CRUDEOIL20APRFUT", exchange="MCX"),
            b("2026-03-16 09:17:00", symbol=5, exchange=None),
        ],
    )
    case(
        "padded lower-case instrument",
        [b("2020-04-20 20:00:00", -10, 5, -40, -37)],
        symbol=" crudeoil20aprfut ",
        exchange=" mcx ",
    )
    case(
        "forward fill",
        [
            b("2026-03-16 09:17:00", 0, 0, 0, 0),
            b("2026-03-16 09:18:00"),
            b("2026-03-16 09:19:00", 100, 101, 99, 0),
            b("2026-03-16 09:20:00", c=None),
            b("2026-03-16 09:21:00", 100, 101, 99, "0"),
        ],
        fill=True,
    )
    case(
        "forward fill after a drop",
        [
            b("2026-03-16 09:18:00", 100, 101, 99, 100.25),
            b("2026-03-16 09:19:00", 5, 4, 3, 4),
            b("2026-03-16 09:20:00", c=0),
        ],
        fill=True,
    )
    case("forward fill off", [b("2026-03-16 09:18:00"), b("2026-03-16 09:19:00", 100, 101, 99, 0)])
    case(
        "forward fill kept invalid",
        [b("2026-03-16 09:18:00", 5, 4, 3, 4), b("2026-03-16 09:19:00", c=0)],
        fill=True,
        drop=False,
    )
    case("float text forms", [b("2026-03-16 09:17:00", 100.1, 100.30000000000001, 99.99999999999999, 1e-5)])
    case("key not text", [{1: "x", "timestamp": "2026-03-16 09:17:00", "open": 1, "high": 1, "low": 1, "close": 1}])
    case("row not a dict", [b("2026-03-16 09:17:00"), ["timestamp", 1]])
    case(
        "datetimes",
        [
            b(datetime(2026, 3, 16, 9, 17)),
            b(datetime(2026, 3, 16, 3, 48, tzinfo=UTC)),
            b(datetime(1990, 1, 1, 9, 17)),
            b(datetime(2026, 3, 16, 9, 19, 30, 999999)),
        ],
    )
    case(
        "decimals",
        [
            b("2026-03-16 09:17:00", Decimal("100.10"), Decimal(101), Decimal(99), Decimal("100.5"), Decimal("12.7")),
            b(Decimal(1773632820), Decimal("NaN")),
            b("2026-03-16 09:18:00", Decimal("sNaN")),
        ],
    )
    return rows


# ---------------------------------------------------------------------------
# aggregate_bars
# ---------------------------------------------------------------------------


def record_aggregate() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []

    def case(note: str, bars: list[dict[str, Any]], interval: str, session_open: str | None = "09:16") -> None:
        kwargs = {} if session_open is None else {"session_open": session_open}
        try:
            answer: Any = enc(pipeline.aggregate_bars(bars, interval, **kwargs))
        except Exception as exc:  # noqa: BLE001
            answer = raised(exc)
        rows.append(
            {
                "kind": "aggregate",
                "note": note,
                "bars": enc(bars),
                "interval": interval,
                "session_open": session_open,
                "python": answer,
            }
        )

    def minute_bars(day: str, start_minute: int, count: int, step: int = 1, **extra: Any) -> list[dict[str, Any]]:  # noqa: ANN401
        bars = []
        for i in range(count):
            minute = start_minute + i * step
            ts = f"{day} {9 + minute // 60:02d}:{minute % 60:02d}:00"
            bars.append(
                {
                    "timestamp": ts,
                    "symbol": "RELIANCE",
                    "exchange": "NSE",
                    "open": 100 + i,
                    "high": 105 + i,
                    "low": 95 + i,
                    "close": 102 + i,
                    "volume": 1003 + i,
                    "oi": i,
                    **extra,
                }
            )
        return bars

    case("empty", [], "5m")
    case("empty with a bad interval", [], "7x")
    case("five into one", minute_bars("2026-03-16", 16, 5), "5m")
    case("ten minutes from the open", minute_bars("2026-03-16", 16, 10), "5m")
    case("a day of minutes into each interval", minute_bars("2026-03-16", 16, 375), "15m")
    for code in ["1m", "2m", "3m", "5m", "10m", "30m", "1h", "D", "1d"]:
        case(f"interval {code}", minute_bars("2026-03-16", 16, 90, 3), code)
    case("unknown interval", minute_bars("2026-03-16", 16, 3), "7x")
    case("upper case interval", minute_bars("2026-03-16", 16, 3), "5M")
    case("two days", minute_bars("2026-03-16", 16, 20, 30) + minute_bars("2026-03-17", 16, 5, 7), "1d")
    case("out of order", list(reversed(minute_bars("2026-03-16", 16, 12))), "5m")
    case("gaps", minute_bars("2026-03-16", 16, 3) + minute_bars("2026-03-16", 46, 2), "5m")
    case("repeated times keep input order", minute_bars("2026-03-16", 16, 3) + minute_bars("2026-03-16", 16, 3), "5m")
    case("before the open", minute_bars("2026-03-16", 2, 12), "5m")
    case("session open on the hour", minute_bars("2026-03-16", 0, 12), "5m", "09:00")
    case("session open on the hour, quarter hours", minute_bars("2026-03-16", 16, 40), "15m", "09:01")
    case("session open with seconds", minute_bars("2026-03-16", 0, 12), "15m", "09:07:30")
    case(
        "hourly across midnight",
        [
            {"timestamp": "2026-03-16 23:30:00", "open": 1, "high": 2, "low": 0.5, "close": 1.5, "volume": 1},
            {"timestamp": "2026-03-17 00:10:00", "open": 2, "high": 3, "low": 1.5, "close": 2.5, "volume": 2},
        ],
        "1h",
    )
    case(
        "mixed time forms",
        [
            {"timestamp": "2026-03-16T03:47:00Z", "open": 1, "high": 2, "low": 0.5, "close": 1.5, "volume": 1},
            {"timestamp": 1773633000, "open": 2, "high": 3, "low": 1.5, "close": 2.5, "volume": 2},
            {"timestamp": "2026-03-16 09:18:00", "open": 2, "high": 3, "low": 1.5, "close": 2.5, "volume": 2},
        ],
        "5m",
    )
    case(
        "unreadable time",
        minute_bars("2026-03-16", 16, 2) + [{"timestamp": "never", "open": 1, "high": 1, "low": 1, "close": 1}],
        "5m",
    )
    case(
        "missing volume and oi",
        [
            {"timestamp": "2026-03-16 09:16:00", "open": 1, "high": 2, "low": 1, "close": 2},
            {
                "timestamp": "2026-03-16 09:17:00",
                "open": 1,
                "high": 3,
                "low": 0.5,
                "close": 2,
                "volume": None,
                "oi": None,
            },
        ],
        "5m",
    )
    case(
        "float volumes",
        [
            {"timestamp": f"2026-03-16 09:{16 + i}:00", "open": 1.0, "high": 1.1, "low": 0.9, "close": 1.0, "volume": v}
            for i, v in enumerate([0.1, 0.2, 0.3, 1e16, 1.0, -1e16])
        ],
        "1h",
    )
    case(
        "float then int volumes",
        [
            {"timestamp": f"2026-03-16 09:{16 + i}:00", "open": 1, "high": 1, "low": 1, "close": 1, "volume": v}
            for i, v in enumerate([0.5, 2, 3.25, 2**62, 1])
        ],
        "1h",
    )
    case(
        "int volumes past 64 bits",
        [
            {"timestamp": f"2026-03-16 09:{16 + i}:00", "open": 1, "high": 1, "low": 1, "close": 1, "volume": v}
            for i, v in enumerate([2**62, 2**62, 2**62, 7])
        ],
        "1h",
    )
    case(
        "ties keep the first",
        [
            {"timestamp": "2026-03-16 09:16:00", "open": 1, "high": 2, "low": 1, "close": 1, "volume": 1, "oi": 3},
            {"timestamp": "2026-03-16 09:17:00", "open": 1, "high": 2.0, "low": 1.0, "close": 1, "volume": 1, "oi": 0},
        ],
        "5m",
    )
    case(
        "nan prices",
        [
            {"timestamp": "2026-03-16 09:16:00", "open": 1, "high": float("nan"), "low": 1, "close": 1, "volume": 1},
            {"timestamp": "2026-03-16 09:17:00", "open": 1, "high": 3, "low": float("nan"), "close": 1, "volume": 1},
            {"timestamp": "2026-03-16 09:18:00", "open": 1, "high": 2, "low": 0.5, "close": 1, "volume": 1},
        ],
        "5m",
    )
    case(
        "int against float",
        [
            {"timestamp": "2026-03-16 09:16:00", "open": 1, "high": 2**53 + 1, "low": 2**53 + 1, "close": 1},
            {"timestamp": "2026-03-16 09:17:00", "open": 1, "high": float(2**53), "low": float(2**53), "close": 1},
        ],
        "5m",
    )
    case(
        "naive datetimes",
        [
            {"timestamp": datetime(2026, 3, 16, 9, 16 + i), "open": 1, "high": 1, "low": 1, "close": 1, "volume": 1}
            for i in range(6)
        ],
        "5m",
    )
    case(
        "aware datetimes, default open",
        [
            {
                "timestamp": datetime(2026, 3, 16, 3, 46 + i, tzinfo=UTC),
                "open": 1,
                "high": 1 + i,
                "low": 1,
                "close": 1,
                "volume": 1,
            }
            for i in range(12)
        ],
        "5m",
        None,
    )
    case(
        "aware datetimes, default open, hourly",
        [
            {
                "timestamp": datetime(2026, 3, 16, 3, 46, tzinfo=UTC) + timedelta(minutes=11 * i),
                "open": 1 + i,
                "high": 2 + i,
                "low": 1,
                "close": 1.5,
                "volume": i,
                "oi": i,
            }
            for i in range(60)
        ],
        "1h",
        None,
    )
    case(
        "aware datetimes, default open, daily",
        [
            {
                "timestamp": datetime(2026, 3, 16, 4, 0, tzinfo=UTC) + timedelta(hours=5 * i),
                "open": 1,
                "high": 2,
                "low": 1,
                "close": 1.5,
                "volume": 1,
            }
            for i in range(10)
        ],
        "D",
        None,
    )
    case(
        "aware datetimes in another zone",
        [
            {
                "timestamp": datetime(2026, 3, 16, 3, 46 + i, tzinfo=timezone(timedelta(hours=-5))),
                "open": 1,
                "high": 1,
                "low": 1,
                "close": 1,
                "volume": 1,
            }
            for i in range(6)
        ],
        "5m",
        None,
    )
    return rows


# ---------------------------------------------------------------------------
# history_manifest
# ---------------------------------------------------------------------------


def manifest_input() -> tuple[dict, dict, dict, list[dict]]:
    identity = {
        "instrument_id": "test-equity",
        "venue": "NSE",
        "asset_class": "equity",
        "currency": "INR",
        "quantity_unit": "shares",
        "price_unit": "currency_per_share",
        "multiplier": "1",
        "interval_seconds": 60,
        "adjustment": "raw",
        "calendar_id": "test-session",
        "calendar_revision": "1",
    }
    scope = {
        "principal_id": "operator-test",
        "environment": "research",
        "account_id": None,
        "run_id": "run",
        "generation": 1,
    }
    policy = {
        "mode": "priority_fill_gaps",
        "priority": ["first", "second"],
        "duplicates": "identical_only",
        "conflicts": "prefer_priority",
        "revision": "policy-1",
        "sessions": [{"start": "2026-01-05T04:00:00+00:00", "end": "2026-01-05T04:03:00+00:00"}],
    }
    contributors = [contributor("first", [mbar(0), mbar(0), mbar(1)]), contributor("second", [mbar(0, 101), mbar(2)])]
    return identity, scope, policy, contributors


def mbar(minute: int, close: float = 100, **extra: Any) -> dict[str, Any]:  # noqa: ANN401
    return {
        "timestamp": f"2026-01-05T04:{minute:02d}:00+00:00",
        "open": 100,
        "high": 102,
        "low": 99,
        "close": close,
        "volume": 0.5,
        "oi": None,
        "published_at": None,
        **extra,
    }


def contributor(name: str, bars: list[dict[str, Any]], **extra: Any) -> dict[str, Any]:  # noqa: ANN401
    base_identity = {
        "instrument_id": "test-equity",
        "venue": "NSE",
        "asset_class": "equity",
        "currency": "INR",
        "quantity_unit": "shares",
        "price_unit": "currency_per_share",
        "multiplier": "1",
        "interval_seconds": 60,
        "adjustment": "raw",
        "calendar_id": "test-session",
        "calendar_revision": "1",
    }
    return {
        "source": {
            "connection_id": name,
            "provider": "inert",
            "environment": "research",
            "account_id": None,
            "auth_generation": 1,
            "configuration_generation": 1,
        },
        "identity": base_identity,
        "revision": "1",
        "status": "available",
        "retrieved_at": "2026-01-05T05:00:00+00:00",
        "bars": bars,
        **extra,
    }


def hide_digests(document: dict[str, Any]) -> dict[str, Any]:
    """The document with each SHA-256 replaced by ``"$digest"``.

    A digest is the canonical JSON's hash of what the document already holds
    (the snapshot of the rest, a conflict's two bars), so the replay checks
    them by hashing again; written out, a hash could hold any digits.
    """
    rest = {key: value for key, value in document.items() if key != "snapshot_id"}
    assert document["snapshot_id"] == digest(rest)
    chosen = {bar["timestamp"]: bar for bar in document["bars"]}
    for conflict in document["conflicts"]:
        assert conflict["selected_hash"] == digest(chosen[conflict["timestamp"]])
        conflict["selected_hash"] = conflict["other_hash"] = "$digest"
    return {**rest, "snapshot_id": "$digest"}


def record_manifest() -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []

    def case(note: str, change: Any) -> None:  # noqa: ANN401
        identity, scope, policy, contributors = manifest_input()
        change(identity, scope, policy, contributors)
        inputs = {"identity": identity, "scope": scope, "policy": policy, "contributors": contributors}
        try:
            answer: Any = hide_digests(
                history_manifest.build_history(identity=identity, scope=scope, policy=policy, contributors=contributors)
            )
        except Exception as exc:  # noqa: BLE001
            answer = raised(exc)
        rows.append({"kind": "manifest", "note": note, "input": enc(inputs), "python": enc(answer)})

    def set_(path: list[Any], value: Any) -> Any:  # noqa: ANN401
        def change(identity: dict, scope: dict, policy: dict, contributors: list) -> None:
            target: Any = {"identity": identity, "scope": scope, "policy": policy, "contributors": contributors}
            for key in path[:-1]:
                target = target[key]
            if value is _DELETE:
                del target[path[-1]]
            else:
                target[path[-1]] = value

        return change

    def nothing(*_: Any) -> None:  # noqa: ANN401
        return None

    case("the merge", nothing)
    case("reject conflicts", set_(["policy", "conflicts"], "reject"))
    case("single source", lambda i, s, p, c: (p.update(mode="single", priority=["first"]), c.pop()))
    case("single with two sources", set_(["policy", "mode"], "single"))
    case("unknown mode", set_(["policy", "mode"], "merge"))
    case("no mode", set_(["policy", "mode"], _DELETE))
    case("duplicates policy", set_(["policy", "duplicates"], "last"))
    case("conflicts policy", set_(["policy", "conflicts"], None))
    case("revision blank", set_(["policy", "revision"], ""))
    case("revision padded", set_(["policy", "revision"], " r"))
    case("priority empty", set_(["policy", "priority"], []))
    case("priority not a list", set_(["policy", "priority"], ("first", "second")))
    case("priority repeated", set_(["policy", "priority"], ["first", "first"]))
    case("priority int and bool", set_(["policy", "priority"], [1, True]))
    case("priority unhashable", set_(["policy", "priority"], [["first"], "second"]))
    case("priority with a stranger", set_(["policy", "priority"], ["first", "second", "third"]))
    case("priority missing a source", set_(["policy", "priority"], ["first"]))
    case("priority reversed", set_(["policy", "priority"], ["second", "first"]))
    case("sessions empty", set_(["policy", "sessions"], []))
    case("sessions missing", set_(["policy", "sessions"], _DELETE))
    case(
        "session misaligned",
        set_(["policy", "sessions"], [{"start": "2026-01-05T04:00:00+00:00", "end": "2026-01-05T04:02:30+00:00"}]),
    )
    case(
        "session fraction of a second",
        set_(["policy", "sessions"], [{"start": "2026-01-05T04:00:00+00:00", "end": "2026-01-05T04:03:00.5+00:00"}]),
    )
    case(
        "session backwards",
        set_(["policy", "sessions"], [{"start": "2026-01-05T04:03:00+00:00", "end": "2026-01-05T04:00:00+00:00"}]),
    )
    case(
        "session empty",
        set_(["policy", "sessions"], [{"start": "2026-01-05T04:00:00+00:00", "end": "2026-01-05T04:00:00+00:00"}]),
    )
    case(
        "sessions overlap",
        set_(
            ["policy", "sessions"],
            [
                {"start": "2026-01-05T04:00:00+00:00", "end": "2026-01-05T04:03:00+00:00"},
                {"start": "2026-01-05T04:02:00+00:00", "end": "2026-01-05T04:04:00+00:00"},
            ],
        ),
    )
    case(
        "two sessions and gaps",
        set_(
            ["policy", "sessions"],
            [
                {"start": "2026-01-05T09:47:00+05:30", "end": "2026-01-05T09:49:00+05:30"},
                {"start": "2026-01-05T04:02:00+00:00", "end": "2026-01-05T04:05:00+00:00"},
            ],
        ),
    )
    case(
        "session with microseconds",
        lambda i, s, p, c: (
            p.update(
                sessions=[{"start": "2026-01-05T04:00:00.250000+00:00", "end": "2026-01-05T04:03:00.250000+00:00"}]
            ),
            c.__setitem__(slice(None), [contributor("first", []), contributor("second", [])]),
        ),
    )
    case(
        "session naive", set_(["policy", "sessions"], [{"start": "2026-01-05T04:00:00", "end": "2026-01-05T04:03:00"}])
    )
    case("session start missing", set_(["policy", "sessions"], [{"end": "2026-01-05T04:03:00+00:00"}]))
    case(
        "session later is bad",
        set_(
            ["policy", "sessions"],
            [{"start": "2026-01-05T04:00:00+00:00", "end": "2026-01-05T04:02:30+00:00"}, {"start": 5, "end": 6}],
        ),
    )
    case(
        "session past the bound",
        lambda i, s, p, c: p.update(
            sessions=[{"start": "2026-01-01T00:00:00+00:00", "end": "2028-01-01T00:00:00+00:00"}]
        ),
    )
    case(
        "hourly interval",
        lambda i, s, p, c: (
            i.update(interval_seconds=3600),
            [x["identity"].update(interval_seconds=3600) for x in c],
            p.update(sessions=[{"start": "2026-01-05T03:30:00+00:00", "end": "2026-01-05T06:30:00+00:00"}]),
            c.__setitem__(
                slice(None),
                [
                    contributor("first", [mbar(30) | {"timestamp": "2026-01-05T04:30:00+00:00"}]),
                    contributor("second", []),
                ],
            ),
        ),
    )
    case("bar off the grid", set_(["contributors", 0, "bars"], [mbar(0) | {"timestamp": "2026-01-05T04:00:30+00:00"}]))
    case("bar outside the session", set_(["contributors", 0, "bars"], [mbar(5)]))
    case("bar in IST", set_(["contributors", 1, "bars"], [mbar(0) | {"timestamp": "2026-01-05 09:32:00"}]))
    case("bar after retrieval", set_(["contributors", 0, "retrieved_at"], "2026-01-05T04:00:30+00:00"))
    case(
        "published after retrieval",
        set_(["contributors", 0, "bars"], [mbar(0, published_at="2026-01-05T06:00:00+00:00")]),
    )
    case(
        "published before retrieval",
        set_(["contributors", 0, "bars"], [mbar(0, published_at="2026-01-05T10:00:00+05:30")]),
    )
    case("conflicting duplicate", set_(["contributors", 0, "bars"], [mbar(0), mbar(0, 101)]))
    case(
        "minus zero duplicate",
        set_(["contributors", 0, "bars"], [mbar(0, close=0.0) | {"low": -1}, mbar(0, close=-0.0) | {"low": -1}]),
    )
    case("int and float duplicate", set_(["contributors", 0, "bars"], [mbar(0), mbar(0) | {"open": 100.0}]))
    case("volume differs", set_(["contributors", 1, "bars"], [mbar(0) | {"volume": None}]))
    case("unavailable with bars", set_(["contributors", 1, "status"], "unavailable"))
    case("unavailable without bars", lambda i, s, p, c: c[1].update(status="unavailable", bars=[]))
    case("partial source", set_(["contributors", 1, "status"], "partial"))
    case("unknown status", set_(["contributors", 1, "status"], "fine"))
    case("everything missing", lambda i, s, p, c: [x.update(bars=[]) for x in c])
    case("one missing", set_(["contributors", 1, "bars"], [mbar(0, 101)]))
    case("duplicate contributor", lambda i, s, p, c: c.append(contributor("first", [])))
    case("contributor missing", lambda i, s, p, c: c.pop())
    case("contributor not planned", lambda i, s, p, c: c.append(contributor("third", [])))
    case("identity differs", set_(["contributors", 1, "identity", "currency"], "USD"))
    case("identity bad", set_(["identity", "interval_seconds"], 0))
    case("scope bad", set_(["scope", "generation"], -1))
    case("source bad", set_(["contributors", 1, "source", "provider"], ""))
    case("source revision bad", set_(["contributors", 1, "revision"], 5))
    case("retrieved naive", set_(["contributors", 1, "retrieved_at"], "2026-01-05T05:00:00"))
    case("bar bad", set_(["contributors", 1, "bars"], [mbar(0) | {"high": 1}]))
    case("bar price text", set_(["contributors", 1, "bars"], [mbar(0) | {"open": "100"}]))
    case("bars missing", set_(["contributors", 1, "bars"], _DELETE))
    case(
        "first fails late, second early",
        lambda i, s, p, c: (c[0].update(bars=[mbar(1), mbar(9)]), c[1]["source"].update(provider="")),
    )
    case(
        "conflict then bad bar",
        lambda i, s, p, c: (p.update(conflicts="reject"), c[1].update(bars=[mbar(0, 101), mbar(0) | {"high": 1}])),
    )
    case(
        "conflicts in order",
        lambda i, s, p, c: c.__setitem__(
            slice(None),
            [
                contributor("first", [mbar(2, 100), mbar(0, 100)]),
                contributor("second", [mbar(2, 101), mbar(1), mbar(0, 102)]),
            ],
        ),
    )
    case(
        "three sources",
        lambda i, s, p, c: (
            p.update(priority=["third", "first", "second"]),
            c.append(contributor("third", [mbar(1, 103), mbar(1, 103)], status="partial")),
        ),
    )
    return rows


_DELETE = object()
#: The session open's clock time and its digits, built from parts so this
#: file never writes them either.
FORBIDDEN = ("".join(["9", "15"]), "".join(["09:1", "5"]))


def main() -> None:
    write("intervals", record_intervals())
    write("downloader", record_downloader())
    write("expiry", record_expiry())
    write("normalise", record_normalise())
    write("aggregate", record_aggregate())
    write("manifest", record_manifest())
    for path in OUT.glob("*.json"):
        text = path.read_text(encoding="utf-8")
        if any(digits in text for digits in FORBIDDEN):
            raise SystemExit(f"{path.name} holds the digits 9, 1 and 5 in a row; change the case")


if __name__ == "__main__":
    main()
