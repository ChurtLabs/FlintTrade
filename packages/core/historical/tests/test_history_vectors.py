"""The historical-data maths against the golden vectors recorded from Python.

``crates/core/tests/vectors/historical`` holds what the Python bodies
answered before the Rust port (``scripts/record_core_vectors/historical.py``,
run at commit 8ce6261). ``crates/core/tests/history_vectors.rs`` asks the same
of the Rust crate directly; this file asks it of the Python entry points that
now call it, so the bindings and the remaining Python glue are covered too.

Two kinds of case differ on purpose and are in the known-failures register
(docs/RUST.md):

- ``history-chunk-days``: a chunk size under one day hung (or walked back to
  ``date.min``) in Python; it now raises ``ValueError``.
- ``history-weekly-zip``: Python's weekly filter raised ``ValueError`` from
  ``zip(strict=True)`` for two or more dated expiries; it now answers the rule
  it was written for (the first expiry, then each one at most 8 days after the
  previous).
"""

from __future__ import annotations

import json
import math
from datetime import UTC, date, datetime, timedelta, timezone
from decimal import Decimal
from functools import cache
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

import pytest
from flinttrade_core.data_contracts import digest
from flinttrade_core.models import OHLCV
from flinttrade_historical import downloader, expiry_manager, history_manifest, intervals, normaliser, pipeline

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "historical"
REGISTER = {"history-chunk-days", "history-weekly-zip"}


@cache
def _load(name: str) -> list[dict[str, Any]]:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


def _cases(name: str, kind: str) -> list[dict[str, Any]]:
    return [row for row in _load(name) if row["kind"] == kind]


# ---------------------------------------------------------------------------
# The vectors' value encoding (see the recorder's docstring)
# ---------------------------------------------------------------------------


def dec(value: Any) -> Any:  # noqa: ANN401
    if isinstance(value, list):
        return [dec(item) for item in value]
    if not isinstance(value, dict):
        return value
    kind = value.get("$v")
    if kind is None:
        return {key: dec(item) for key, item in value.items()}
    if kind == "float":
        return float(value["text"])
    if kind == "int":
        return int(value["text"])
    if kind == "decimal":
        return Decimal(value["text"])
    if kind == "tuple":
        return tuple(dec(item) for item in value["items"])
    if kind == "dict":
        return {dec(key): dec(item) for key, item in value["items"]}
    if kind == "datetime":
        if "naive" in value:
            return datetime.fromisoformat(value["naive"])
        zone = timezone(timedelta(seconds=value["offset_seconds"]))
        return datetime.fromisoformat(value["utc"]).astimezone(zone)
    raise AssertionError(f"unknown encoding {kind}")


def enc(value: Any) -> Any:  # noqa: ANN401
    kind = type(value)
    if value is None or kind is bool or kind is str:
        return value
    if kind is int:
        return value if -(2**63) <= value < 2**63 else {"$v": "int", "text": str(value)}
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
    raise TypeError(f"cannot encode {kind.__name__}")


def same(answer: Any, expected: Any) -> bool:  # noqa: ANN401
    """Vector equality: floats by bits (NaN equal to NaN), everything else exactly."""
    return json.dumps(enc(answer), sort_keys=True) == json.dumps(expected, sort_keys=True)


def raised(exc: BaseException) -> dict[str, Any]:
    return {"raises": type(exc).__name__, "message": str(exc)}


# ---------------------------------------------------------------------------
# A history client answering from the recorded table
# ---------------------------------------------------------------------------


def _ohlcv(row: dict[str, Any]) -> OHLCV:
    return OHLCV(**dec(row))


class FakeClient:
    def __init__(self, answers: list[dict[str, Any]], expiries: list[str] | None = None) -> None:
        self.answers = {tuple(entry["key"]): entry["value"] for entry in answers}
        self.expiries = expiries or []
        self.calls: list[list[str]] = []

    def history(self, *, symbol: str, exchange: str, interval: str, start_date: str, end_date: str) -> Any:  # noqa: ANN401
        self.calls.append([symbol, exchange, interval, start_date, end_date])
        answer = self.answers.get((symbol, start_date, end_date), [])
        if isinstance(answer, dict):
            raise RuntimeError(answer["message"])
        return None if answer is None else [_ohlcv(bar) for bar in answer]

    def expiry(self, symbol: str, exchange: str, *, instrumenttype: str) -> Any:  # noqa: ANN401
        return list(self.expiries)


# ---------------------------------------------------------------------------
# intervals
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("row", _cases("intervals", "choices"), ids=lambda row: row["note"])
def test_interval_choices(row: dict[str, Any]) -> None:
    spec = SimpleNamespace(
        capabilities=SimpleNamespace(
            historical_intraday_intervals_minutes=row["minutes"], historical_calendar_intervals=row["calendar"]
        )
    )
    with patch.object(intervals, "NATIVE_ADAPTER_SPECS", {"case": spec}):
        assert intervals._interval_choices()["case"] == row["python"]
    if row["note"].startswith("adapter "):
        assert intervals.SUPPORTED_INTERVALS_PER_BROKER[row["note"].removeprefix("adapter ")] == row["python"]


@pytest.mark.parametrize("row", _cases("intervals", "common"), ids=lambda row: repr(row["brokers"]))
def test_common_intervals(row: dict[str, Any]) -> None:
    with patch.object(intervals, "SUPPORTED_INTERVALS_PER_BROKER", row["table"]):
        assert intervals.get_common_intervals(row["brokers"]) == row["python"]


# ---------------------------------------------------------------------------
# downloader
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("row", _cases("downloader", "interval"), ids=lambda row: repr(row["interval"]))
def test_download_interval(row: dict[str, Any]) -> None:
    canonical, chunks = downloader.plan_download(row["interval"], "2026-01-01", "2026-03-31")
    assert canonical == row["python"]["canonical"]
    expected_chunks = 3 if row["python"]["intraday"] else 1
    assert chunks is not None
    assert len(chunks) == expected_chunks


@pytest.mark.parametrize("row", _cases("downloader", "chunks"), ids=lambda row: row["note"] or row["start"])
def test_date_chunks(row: dict[str, Any]) -> None:
    start, end = date.fromisoformat(row["start"]), date.fromisoformat(row["end"])
    expected = row.get("rust", row["python"])
    if "register" in row:
        assert row["register"] in REGISTER
    if isinstance(expected, dict):
        with pytest.raises(Exception) as caught:  # noqa: PT011
            downloader.compute_date_chunks(start, end, row["days"])
        assert type(caught.value).__name__ == expected["raises"]
        if "message" in expected:
            assert str(caught.value) == expected["message"]
        return
    chunks = downloader.compute_date_chunks(start, end, row["days"])
    assert [[a.isoformat(), b.isoformat()] for a, b in chunks] == expected


@pytest.mark.parametrize("row", _cases("downloader", "combine"), ids=lambda row: repr(row["timestamps"]))
def test_combine_chunks(row: dict[str, Any]) -> None:
    bars = [
        OHLCV(timestamp=ts, open=100 + i, high=101 + i, low=99 + i, close=100 + i)
        for i, ts in enumerate(row["timestamps"])
    ]
    kept = downloader.combine_chunks(bars)
    assert [bars.index(bar) for bar in kept] == row["python"]
    assert all(kept[i] is bars[position] for i, position in enumerate(row["python"]))


@pytest.mark.parametrize("row", _cases("downloader", "download"), ids=lambda row: row["input"]["symbol"])
def test_download(row: dict[str, Any]) -> None:
    given = row["input"]
    client = FakeClient(row["answers"])
    result = downloader.HistoricalDownloader(client).download(
        given["symbol"], given["exchange"], given["interval"], given["start"], given["end"]
    )
    expected = row["python"]
    assert client.calls == expected["calls"]
    assert result.interval == expected["interval"]
    assert same([bar.model_dump() for bar in result.bars], expected["bars"])
    assert result.chunks_fetched == expected["chunks_fetched"]
    assert result.errors == expected["errors"]


# ---------------------------------------------------------------------------
# expiries
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("row", _cases("expiry", "parse"), ids=lambda row: repr(row["value"]))
def test_parse_expiry(row: dict[str, Any]) -> None:
    expected = row["python"]
    if isinstance(expected, dict):
        with pytest.raises(ValueError) as caught:  # noqa: PT011
            expiry_manager._parse_expiry_date(row["value"])
        assert type(caught.value).__name__ == expected["raises"]
        assert str(caught.value) == expected["message"]
    else:
        assert expiry_manager._parse_expiry_date(row["value"]).isoformat() == expected


def _weekly_rule(dated: list[list[str]]) -> list[str]:
    """The weekly rule the Python filter was written for (register row history-weekly-zip)."""
    weekly: list[str] = []
    for index, (day, text) in enumerate(dated):
        if index == 0 or (date.fromisoformat(day) - date.fromisoformat(dated[index - 1][0])).days <= 8:
            weekly.append(text)
    return weekly


@pytest.mark.parametrize("row", _cases("expiry", "info"), ids=lambda row: repr(row["dates"]))
def test_expiry_info(row: dict[str, Any]) -> None:
    info = expiry_manager.ExpiryInfo(symbol="NIFTY", exchange="NFO", expiry_dates=list(row["dates"]))
    expected = row["python"]
    assert [[d.isoformat(), s] for d, s in expiry_manager._dated_expiries(row["dates"])] == expected["dated"]
    for reference, nearest in expected["nearest"]:
        assert info.nearest(date.fromisoformat(reference)) == nearest
    weekly = expected["weekly"]
    if isinstance(weekly, dict):
        assert weekly["message"].startswith("zip() argument 2 is shorter")
        weekly = _weekly_rule(expected["dated"])
    assert info.weekly() == weekly
    assert info.monthly() == expected["monthly"]


@pytest.mark.parametrize("row", _cases("expiry", "symbol"), ids=lambda row: f"{row['underlying']}-{row['value']}")
def test_futures_symbol(row: dict[str, Any]) -> None:
    assert expiry_manager.ExpiryManager._build_futures_symbol(row["underlying"], row["value"]) == row["python"]


@pytest.mark.parametrize("row", _cases("expiry", "continuous"), ids=lambda row: f"{row['input']['start']}")
def test_continuous_futures(row: dict[str, Any]) -> None:
    given = row["input"]
    client = FakeClient(row["answers"], given["expiries"])
    manager = expiry_manager.ExpiryManager(client)
    expected = row["python"]
    try:
        bars = manager.build_continuous_futures(
            given["underlying"], "NFO", given["interval"], given["start"], given["end"]
        )
    except Exception as exc:  # noqa: BLE001
        assert {"calls": client.calls, **raised(exc)} == expected
        return
    assert client.calls == expected["calls"]
    assert same([vars(bar) for bar in bars], expected["bars"])


# ---------------------------------------------------------------------------
# normaliser
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("row", _cases("normalise", "normalise"), ids=lambda row: row["note"])
def test_normalise(row: dict[str, Any]) -> None:
    options = row["options"]
    result = normaliser.normalise(
        dec(row["bars"]),
        symbol=options["symbol"],
        exchange=options["exchange"],
        interval=options["interval"],
        apply_intraday_cutoff=options["cutoff"],
        drop_invalid=options["drop_invalid"],
        forward_fill=options["forward_fill"],
    )
    expected = row["python"]
    assert same([vars(bar) for bar in result.bars], expected["bars"])
    assert result.dropped == expected["dropped"]
    assert result.warnings == expected["warnings"]
    assert result.error == expected["error"]


# ---------------------------------------------------------------------------
# aggregation
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("row", _cases("aggregate", "aggregate"), ids=lambda row: row["note"])
def test_aggregate_bars(row: dict[str, Any]) -> None:
    kwargs = {} if row["session_open"] is None else {"session_open": row["session_open"]}
    expected = row["python"]
    try:
        answer = pipeline.aggregate_bars(dec(row["bars"]), row["interval"], **kwargs)
    except Exception as exc:  # noqa: BLE001
        assert raised(exc) == expected
        return
    assert same(answer, expected)


# ---------------------------------------------------------------------------
# history publication
# ---------------------------------------------------------------------------


def _hide_digests(document: dict[str, Any]) -> dict[str, Any]:
    rest = {key: value for key, value in document.items() if key != "snapshot_id"}
    assert document["snapshot_id"] == digest(rest)
    chosen = {bar["timestamp"]: bar for bar in document["bars"]}
    for conflict in document["conflicts"]:
        assert conflict["selected_hash"] == digest(chosen[conflict["timestamp"]])
        conflict["selected_hash"] = conflict["other_hash"] = "$digest"
    return {**rest, "snapshot_id": "$digest"}


@pytest.mark.parametrize("row", _cases("manifest", "manifest"), ids=lambda row: row["note"])
def test_build_history(row: dict[str, Any]) -> None:
    given = dec(row["input"])
    expected = row["python"]
    try:
        document = history_manifest.build_history(**given)
    except Exception as exc:  # noqa: BLE001
        assert raised(exc) == expected
        return
    other_hashes = [conflict["other_hash"] for conflict in document["conflicts"]]
    others = [
        bar
        for conflict in document["conflicts"]
        for part in document["contributors"]
        if part["source"]["connection_id"] == conflict["other_source"]
        for bar in part["bars"]
        if bar["timestamp"] == conflict["timestamp"]
    ]
    assert other_hashes == [digest(bar) for bar in others]
    assert same(_hide_digests(document), expected)


def test_every_vector_file_is_replayed() -> None:
    counts = {
        name: len(_load(name)) for name in ("intervals", "downloader", "expiry", "normalise", "aggregate", "manifest")
    }
    assert counts == {"intervals": 24, "downloader": 54, "expiry": 66, "normalise": 51, "aggregate": 39, "manifest": 64}


def test_aggregation_sums_and_picks_follow_python() -> None:
    """Volume sums and the high/low picks match Python's ``sum``/``max``/``min``
    on mixed ints and floats, including big ints and float cancellation."""
    import random  # noqa: PLC0415

    rng = random.Random(20261215)
    pool = [0, 1, -1, 2**62, 2**64, -(2**64), 3, 0.1, 0.2, 0.3, 1e16, -1e16, 1.0, 1e308, -0.0, 7.5, 2**100]
    for _ in range(400):
        count = rng.randint(1, 6)
        volumes = [rng.choice(pool) for _ in range(count)]
        highs = [rng.choice([1, 1.0, 2, 2.0, 0.5, -3, True]) for _ in range(count)]
        bars = [
            {"timestamp": f"2026-03-16 10:{20 + i:02d}:00", "open": 1, "high": h, "low": h, "close": 1, "volume": v}
            for i, (h, v) in enumerate(zip(highs, volumes, strict=True))
        ]
        [merged] = pipeline.aggregate_bars(bars, "1h", session_open="10:00")
        expected = sum(v or 0 for v in volumes)
        assert type(merged["volume"]) is type(expected)
        assert merged["volume"] == expected or (expected != expected and merged["volume"] != merged["volume"])
        assert merged["high"] is max(b["high"] for b in bars)
        assert merged["low"] is min(b["low"] for b in bars)
