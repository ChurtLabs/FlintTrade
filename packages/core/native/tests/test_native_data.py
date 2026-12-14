"""The Rust market-data filters against today's Python copies.

The vectors in ``crates/core/tests/vectors/data`` were recorded by
``scripts/record_core_vectors/data.py`` from the Python copies of each check.
This test does two things over them:

- runs the recorder again and checks today's Python still answers exactly
  as recorded, so a change to a Python copy shows up here until the vectors
  are recorded again;
- asks the Rust bindings each question and checks they answer ``expect``,
  which equals the strictest Python answer except on rows that name a
  Known-failures register entry in ``docs/RUST.md`` under ``differs``.
"""

from __future__ import annotations

import importlib.util
import json
import math
from decimal import Decimal
from functools import cache
from pathlib import Path
from types import ModuleType
from typing import Any

import flinttrade_native
import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "data"
RECORDER = ROOT / "scripts" / "record_core_vectors" / "data.py"
NAMES = ["bars", "sequence", "instants", "ticks", "live", "bar_ready", "grid", "daily"]


@cache
def _load(name: str) -> list[dict[str, Any]]:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


@cache
def _recorder() -> ModuleType:
    spec = importlib.util.spec_from_file_location("record_core_vectors_data", RECORDER)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.mark.parametrize("name", NAMES)
def test_python_still_answers_as_recorded(name: str) -> None:
    recorded = _recorder().__dict__[f"record_{name}"]()
    assert json.loads(json.dumps(recorded)) == _load(name)


def _register() -> str:
    return (ROOT / "docs" / "RUST.md").read_text(encoding="utf-8")


@pytest.mark.parametrize("name", NAMES)
def test_differences_are_registered(name: str) -> None:
    register = _register()
    for row in _load(name):
        key = row.get("differs") or ""
        assert key == "" or f"`{key}`" in register, key


def _bar_value(text: str | None) -> float | str | None:
    if text is None:
        return None
    number = float(text)
    return number if not math.isfinite(number) else text


def test_bars() -> None:
    for row in _load("bars"):
        bar = row["bar"]
        values = {key: _bar_value(bar[key]) for key in ("open", "high", "low", "close", "volume", "oi")}
        assert flinttrade_native.data_check_bar(**values) == row["expect"], row["name"]
        # Floats, as the Python copies hold prices today, answer the same.
        floats = {key: None if bar[key] is None else float(bar[key]) for key in values}
        assert flinttrade_native.data_check_bar(**floats) == row["expect"], row["name"]
        if not row["differs"]:
            strict = "ok" if all(answer == "ok" for answer in row["python"].values()) else "reject"
            assert strict == ("ok" if row["expect"] == "ok" else "reject"), row["name"]


def test_bar_accepts_decimal_and_refuses_bool() -> None:
    assert flinttrade_native.data_check_bar(Decimal("1.05"), "1.10", 1, 1.05, volume=0) == "ok"
    with pytest.raises(ValueError, match="bool"):
        flinttrade_native.data_check_bar(True, 1, 1, 1)
    with pytest.raises(ValueError, match="decimal"):
        flinttrade_native.data_check_bar("one", 1, 1, 1)


def test_only_commodity_futures_may_price_at_or_below_zero() -> None:
    # MCX crude oil settled at -37.63 a barrel on 20 April 2020.
    crude = ("-10", "5", "-40", "-37.63")
    assert flinttrade_native.data_check_bar(*crude, exchange="MCX", kind="FUT") == "ok"
    assert flinttrade_native.data_check_bar(*crude, exchange="NCO", kind="FUT") == "ok"
    assert flinttrade_native.data_check_bar(0, 1, 0, 1, exchange="MCX", kind="FUT") == "ok"
    assert flinttrade_native.data_check_bar("-1", "-2", "-1", "-1", exchange="MCX", kind="FUT") == "high_below_low"
    assert flinttrade_native.data_check_bar(*crude) == "price_not_positive"
    for exchange, kind in [("MCX", "CE"), ("NFO", "FUT"), ("NSE", "EQ"), ("CDS", "FUT"), ("CRYPTO", "FUT")]:
        assert flinttrade_native.data_check_bar(*crude, exchange=exchange, kind=kind) == "price_not_positive"
    with pytest.raises(ValueError, match="both"):
        flinttrade_native.data_check_bar(*crude, exchange="MCX")
    with pytest.raises(ValueError, match="exchange"):
        flinttrade_native.data_check_bar(*crude, exchange="XYZ", kind="FUT")


def test_sequence() -> None:
    for row in _load("sequence"):
        assert flinttrade_native.data_check_ascending(row["previous"], row["current"]) == row["expect"], row["name"]
        assert row["python"] == row["expect"]


def test_instants() -> None:
    for row in _load("instants"):
        text = row["input"]
        status, micros = flinttrade_native.data_parse_instant(text)
        if isinstance(row["expect"], int):
            assert (status, micros) == ("ok", row["expect"]), text
        else:
            assert (status, micros) == (row["expect"], None), text
        if row["kind"] == "epoch":
            for value in (text, float(text)):
                if isinstance(value, float) and math.isfinite(value) and abs(value) >= 1e15:
                    continue  # past 2^53 a float cannot hold every digit
                assert flinttrade_native.data_instant_from_epoch(value) == (status, micros), text
        if not row["differs"]:
            # Agrees with the tick recorder, the strictest copy.
            assert micros == row["python"]["recorder"], text


def test_ticks() -> None:
    for row in _load("ticks"):
        assert flinttrade_native.data_check_tick(row["exchange"], row["received"]) == row["expect"]
        assert row["python"] == row["expect"]


def test_live() -> None:
    for row in _load("live"):
        assert flinttrade_native.data_check_live(row["last"], row["now"]) == row["expect"]
        if not row["differs"]:
            assert row["python"] == row["expect"]


def test_bar_ready() -> None:
    for row in _load("bar_ready"):
        end = flinttrade_native.data_bar_end(row["open"], row["interval"], "09:15", row["session_close"])
        assert end == row["end"]
        answer = flinttrade_native.data_check_bar_ready(row["open"], end, row["interval"], row["now"])
        assert answer == row["expect"], row
        if not row["differs"]:
            assert row["python"] == row["expect"]


def test_grid() -> None:
    for row in _load("grid"):
        assert flinttrade_native.data_bar_open(row["at"], row["interval"], "09:15") == row["expect"], row
        if not row["differs"]:
            assert row["python"] == row["expect"]


def test_daily() -> None:
    for row in _load("daily"):
        assert flinttrade_native.data_bar_open(row["at"], 86_400, "09:15") == row["expect"], row


def test_limits_match_the_python_constants() -> None:
    from flinttrade_data import tick_recorder
    from flinttrade_data._tick_contracts import MAX_SOURCE_CLOCK_SKEW_SECONDS
    from flinttrade_data.orderflow_aggregator import LIVE_TICK_FRESHNESS_SECONDS

    assert flinttrade_native.DATA_MAX_CLOCK_SKEW_US == MAX_SOURCE_CLOCK_SKEW_SECONDS * 1_000_000
    assert flinttrade_native.DATA_TICK_MAX_AGE_US == tick_recorder._MAX_FRAME_TIMESTAMP_AGE_SECONDS * 1_000_000
    assert flinttrade_native.DATA_LIVE_MAX_AGE_US == LIVE_TICK_FRESHNESS_SECONDS * 1_000_000
    # The AI pipeline's bar window: two intervals and a minute, four days and a minute for daily bars.
    assert flinttrade_native.data_bar_max_age_us(300) == (2 * 300 + 60) * 1_000_000
    assert flinttrade_native.data_bar_max_age_us(86_400) == (4 * 86_400 + 60) * 1_000_000


def test_staleness_rule() -> None:
    event = 1_796_621_400_000_000
    assert flinttrade_native.data_check_age(event, event + 10_000_000, 10_000_000) == "ok"
    assert flinttrade_native.data_check_age(event, event + 10_000_001, 10_000_000) == "stale"
    assert flinttrade_native.data_check_age(event, event - 5_000_000, 0) == "ok"
    assert flinttrade_native.data_check_age(event, event - 5_000_001, 0) == "future"


@pytest.mark.parametrize(
    ("code", "seconds"),
    [("1m", 60), ("5m", 300), ("15m", 900), ("75m", 4_500), ("1h", 3_600), ("D", 86_400), ("1d", 86_400)],
)
def test_interval_codes(code: str, seconds: int) -> None:
    assert flinttrade_native.data_bar_interval_seconds(code) == seconds


@pytest.mark.parametrize("code", ["5M", "2d", "0m", "", "1w"])
def test_unknown_interval_codes(code: str) -> None:
    with pytest.raises(ValueError, match="unknown bar_interval"):
        flinttrade_native.data_bar_interval_seconds(code)


def test_codes() -> None:
    codes = dict(flinttrade_native.data_codes())
    assert codes == {
        "bar_fault": [
            "not_finite",
            "price_not_positive",
            "high_below_low",
            "open_outside_range",
            "close_outside_range",
            "volume_negative",
            "oi_negative",
        ],
        "series_fault": ["not_ascending"],
        "time_fault": ["unreadable", "out_of_range"],
        "age_fault": ["no_exchange_time", "future", "incomplete", "stale"],
    }
    answers = {row["expect"] for name in ("bars", "ticks", "live", "bar_ready") for row in _load(name)}
    assert answers - {"ok"} <= {code for values in codes.values() for code in values}
