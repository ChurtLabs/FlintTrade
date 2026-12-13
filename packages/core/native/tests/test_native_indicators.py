"""The Rust indicators give today's Python indicators' numbers.

Runs each indicator both ways over the recorded bar series (synthetic with
gaps, flat runs and zero volume; NIFTY-like five-minute sessions), checks the
one-bar-at-a-time states against the Python streaming classes, and checks the
pivot levels against the screener's calculator. Where the Rust port follows
the conventional definition instead (see the Known-failures register in
docs/RUST.md), the test pins that difference.
"""

from __future__ import annotations

import importlib.util
import json
import math
from pathlib import Path
from types import ModuleType
from typing import Any

import flinttrade_native
import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "indicators"
TOLERANCE = 1e-9


def _recorder() -> ModuleType:
    """The vector recorder: it holds the mapping from each code to today's
    Python function and its keyword arguments."""
    path = ROOT / "scripts" / "record_core_vectors" / "indicators.py"
    spec = importlib.util.spec_from_file_location("record_indicator_vectors", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


REC = _recorder()
SERIES: dict[str, dict[str, Any]] = {
    s["name"]: s for s in json.loads((VECTORS / "series.json").read_text(encoding="utf-8"))["series"]
}


def _close(a: float, b: float, tolerance: float = TOLERANCE) -> bool:
    if math.isnan(a) or math.isnan(b):
        return math.isnan(a) and math.isnan(b)
    return abs(a - b) <= tolerance * max(1.0, abs(a), abs(b))


def _same(rust: list[Any], python: list[Any], tolerance: float = TOLERANCE) -> bool:
    if len(rust) != len(python):
        return False
    return all(
        r == p if isinstance(p, bool) else _close(float(r), float(p), tolerance)
        for r, p in zip(rust, python, strict=True)
    )


def _rust(code: str, bars: dict[str, Any], params: dict[str, float], **extra: Any) -> dict[str, list[Any]]:
    return dict(
        flinttrade_native.indicator(
            code,
            bars["close"],
            high=bars["high"],
            low=bars["low"],
            volume=bars["volume"],
            **extra,
            **params,
        )
    )


CASES = [
    (code, name, params)
    for name in ("synthetic", "nifty", "short")
    for code in REC.SPECS
    for params in (REC.PARAMS[code] if name != "short" else [{}])
]


@pytest.mark.parametrize(("code", "name", "params"), CASES, ids=lambda x: str(x))
def test_rust_matches_todays_python(code: str, name: str, params: dict[str, float]) -> None:
    bars = SERIES[name]
    try:
        python = REC._run(code, bars, params)
    except ValueError:
        with pytest.raises(ValueError):
            _rust(code, bars, params)
        return
    rust = _rust(code, bars, params)
    assert list(rust) == list(python)
    if code in REC.CONVENTIONAL:
        expected = REC._case(code, name, bars, params)["outputs"]
        for key in rust:
            assert _same(rust[key], expected[key]), f"{code} {key} (conventional)"
        return
    for key in rust:
        assert _same(rust[key], python[key]), f"{code} {key}"


def test_session_vwap_matches_todays_python() -> None:
    bars = SERIES["nifty"]
    anchors = flinttrade_native.session_anchors(bars["minute"])
    assert sum(anchors) == 5
    rust = _rust("vwap", bars, {}, anchors=anchors)["values"]
    assert _same(rust, REC._session_vwap(bars)["outputs"]["values"])


@pytest.mark.parametrize("name", ["synthetic", "nifty"])
def test_vwap_bands_match_todays_python(name: str) -> None:
    bars = SERIES[name]
    case = REC._vwap_bands(name, bars)
    days = bars.get("day")
    anchors = [i > 0 and days[i] != days[i - 1] for i in range(len(days))] if days else None
    rust = _rust("vwap_bands", bars, {}, anchors=anchors)
    assert _same(rust["vwap"], case["outputs"]["vwap"])
    assert _same(rust["sigma"], case["outputs"]["sigma"])
    upper = [v + s for v, s in zip(rust["vwap"], rust["sigma"], strict=True)]
    assert _same(upper, case["upper_1"])


@pytest.mark.parametrize("gamma", [0.2, 0.5, 0.8])
def test_laguerre_rsi_matches_the_backtest_helper(gamma: float) -> None:
    from flinttrade_backtest.strategies._indicators import laguerre_rsi

    bars = SERIES["nifty"]
    rust = flinttrade_native.indicator("laguerre_rsi", bars["close"], gamma=gamma)["values"]
    assert _same(rust, laguerre_rsi(list(bars["close"]), gamma))


def test_obv_leaves_an_unchanged_close_alone() -> None:
    """Register: today's Python adds the volume when the close is unchanged."""
    bars = SERIES["ramp"]
    rust = _rust("obv", bars, {})["values"]
    assert rust[-1] == rust[40] == sum(bars["volume"][1:40])
    python = REC._run("obv", bars, {})["values"]
    assert python[-1] == rust[-1] + 20 * 1000.0


def test_stoch_rsi_flat_window_is_mid_range() -> None:
    """Register: today's Python gives 5000 (50 on a 0..1 scale, times 100)."""
    bars = SERIES["ramp"]
    rust = _rust("stoch_rsi", bars, {})["k"]
    assert rust[-1] == 50.0
    assert REC._run("stoch_rsi", bars, {})["k"][-1] == 5000.0


# --------------------------------------------------- one bar at a time


def _streams() -> list[tuple[str, Any, Any, Any]]:
    from flinttrade_indicators import streaming as s

    return [
        ("ema", s.StreamingEMA(20), flinttrade_native.EmaState(20), "c"),
        ("sma", s.StreamingSMA(20), flinttrade_native.SmaState(20), "c"),
        ("rsi", s.StreamingRSI(14), flinttrade_native.RsiState(14), "c"),
        ("atr", s.StreamingATR(14), flinttrade_native.AtrState(14), "hlc"),
        ("macd", s.StreamingMACD(12, 26, 9), flinttrade_native.MacdState(12, 26, 9), "c"),
        ("bollinger", s.StreamingBollingerBands(20, 2.0), flinttrade_native.BollingerState(20, 2.0), "c"),
    ]


def _as_list(value: Any) -> list[float]:
    values = value if isinstance(value, tuple) else (value,)
    return [math.nan if v is None else float(v) for v in values]


@pytest.mark.parametrize("name", ["synthetic", "nifty"])
def test_states_match_the_python_streaming_classes(name: str) -> None:
    bars = SERIES[name]
    for label, python, rust, inputs in _streams():
        for i in range(len(bars["close"])):
            args = (bars["close"][i],) if inputs == "c" else (bars["high"][i], bars["low"][i], bars["close"][i])
            # The Python SMA keeps a running sum; the Rust one sums the window.
            assert _same(_as_list(rust.update(*args)), _as_list(python.update(*args)), 1e-9), f"{label} bar {i}"
        rust.reset()
        assert _as_list(rust.update(*args))[0] is not None


def test_vwap_state_matches_the_python_streaming_class() -> None:
    from flinttrade_indicators.streaming import StreamingVWAP

    bars = SERIES["nifty"]
    anchors = flinttrade_native.session_anchors(bars["minute"])
    python, rust = StreamingVWAP(), flinttrade_native.VwapState()
    for i, anchor in enumerate(anchors):
        args = (bars["high"][i], bars["low"][i], bars["close"][i], bars["volume"][i])
        assert _same(_as_list(rust.update(*args, anchor=anchor)), _as_list(python.update(*args, anchor=anchor)))


@pytest.mark.parametrize("code", flinttrade_native.indicator_codes()[1])
def test_stream_equals_batch_through_the_binding(code: str) -> None:
    bars = SERIES["nifty"]
    batch = _rust(code, bars, {})
    stream = _rust(code, bars, {}, stream=True)
    assert batch.keys() == stream.keys()
    for key in batch:
        assert _same(batch[key], stream[key], 0.0)


# --------------------------------------------------------------- pivots


def test_pivot_levels_match_the_screener() -> None:
    from flinttrade_screener.pivot_calculator import PivotCalculator, PivotMethod

    bars = SERIES["nifty"]
    for i in (0, 74, 150, 374):
        high, low, close, open_ = bars["high"][i], bars["low"][i], bars["close"][i], bars["open"][i]
        for method in PivotMethod:
            python = PivotCalculator.calculate(high, low, close, open_, method).to_dict()
            rust = flinttrade_native.pivot_levels(high, low, close, open_, method.value)
            assert rust["method"] == python["method"]
            for key in ("pivot", "r1", "r2", "r3", "r4", "s1", "s2", "s3", "s4"):
                if python[key] is None:
                    assert rust[key] is None
                else:
                    # The screener rounds to two places; the core leaves it to the caller.
                    assert abs(rust[key] - python[key]) <= 0.005 + 1e-9, (method, key)


# --------------------------------------------------------------- refusals


@pytest.mark.parametrize(
    ("call", "code"),
    [
        (lambda: flinttrade_native.indicator("sma", [1.0, 2.0], period=0), "bad_period"),
        (lambda: flinttrade_native.indicator("rsi", [1.0, 2.0], period=14), "too_short"),
        (lambda: flinttrade_native.indicator("atr", [1.0, 2.0], high=[1.0], low=[1.0, 2.0]), "length_mismatch"),
        (lambda: flinttrade_native.indicator("no_such_indicator", [1.0]), "bad_parameter"),
        (lambda: flinttrade_native.indicator("sma", [1.0], perid=3), "bad_parameter"),
        (lambda: flinttrade_native.indicator("sma", [1.0], period=2.5), "bad_parameter"),
        (lambda: flinttrade_native.indicator("macd", [1.0] * 50, fast=26, slow=12), "bad_parameter"),
        (lambda: flinttrade_native.indicator("rsi", [1.0] * 5, stream=True, period=0), "bad_period"),
        (lambda: flinttrade_native.pivot_levels(1.0, 2.0, 1.5), "bad_parameter"),
        (lambda: flinttrade_native.pivot_levels(2.0, 1.0, 1.5, method="floor"), "bad_parameter"),
        (lambda: flinttrade_native.EmaState(0), "bad_period"),
        (lambda: flinttrade_native.MacdState(26, 12, 9), "bad_parameter"),
    ],
)
def test_refusals_raise_value_error_with_the_code(call: Any, code: str) -> None:
    with pytest.raises(ValueError) as caught:
        call()
    assert caught.value.args == (code,)


def test_indicator_codes_cover_the_route() -> None:
    """Every indicator the compute route offers today has a Rust code."""
    import re

    from flinttrade_core import indicators_routes

    all_codes, stream_codes = flinttrade_native.indicator_codes()
    assert set(stream_codes) <= set(all_codes)
    source = Path(indicators_routes.__file__).read_text(encoding="utf-8")
    offered = set(re.findall(r'key(?:\.startswith\(| == )"([a-z0-9_]+)"', source))
    assert len(offered) > 40
    assert offered <= set(all_codes), offered - set(all_codes)
