"""The bindings give the recorded indicator numbers.

The Python indicator copies are gone; their numbers stay in the vectors under
crates/core/tests/vectors/indicators/ (recorded from them over a synthetic
series with gaps, flat runs and zero volume, five NIFTY-like five-minute
sessions, a ramp and a short series). This replays every case through
``flinttrade_native``, checks the one-bar-at-a-time states against the batch
numbers, and checks the pivot levels against the recorded screener levels.
Where the core follows the conventional definition instead (see the
Known-failures register in docs/RUST.md), the case records both numbers and
the test pins the difference.
"""

from __future__ import annotations

import json
import math
from pathlib import Path
from typing import Any

import flinttrade_native
import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "indicators"
TOLERANCE = 1e-9


def _load(name: str) -> list[dict[str, Any]]:
    return list(json.loads((VECTORS / name).read_text(encoding="utf-8"))["cases"])


SERIES: dict[str, dict[str, Any]] = {
    s["name"]: s for s in json.loads((VECTORS / "series.json").read_text(encoding="utf-8"))["series"]
}
CASES = [
    case
    for name in ("cases_synthetic.json", "cases_nifty.json", "cases_ramp.json", "cases_short.json")
    for case in _load(name)
]


def _floats(values: list[Any]) -> list[Any]:
    return [math.nan if v is None else v for v in values]


def _close(a: float, b: float, tolerance: float = TOLERANCE) -> bool:
    if math.isnan(a) or math.isnan(b):
        return math.isnan(a) and math.isnan(b)
    return abs(a - b) <= tolerance * max(1.0, abs(a), abs(b))


def _same(rust: list[Any], recorded: list[Any], tolerance: float = TOLERANCE) -> bool:
    recorded = _floats(recorded)
    if len(rust) != len(recorded):
        return False
    return all(
        r == p if isinstance(p, bool) else _close(float(r), float(p), tolerance)
        for r, p in zip(rust, recorded, strict=True)
    )


def _anchors(case: dict[str, Any], bars: dict[str, Any]) -> list[bool] | None:
    kind = case.get("anchors")
    if kind == "session":
        return list(flinttrade_native.session_anchors(bars["minute"]))
    if kind == "date":
        days = bars["day"]
        return [i > 0 and days[i] != days[i - 1] for i in range(len(days))]
    return None


def _rust(case: dict[str, Any], *, stream: bool = False) -> dict[str, list[Any]]:
    bars = SERIES[case["series"]]
    return dict(
        flinttrade_native.indicator(
            case["code"],
            bars["close"],
            high=bars["high"],
            low=bars["low"],
            volume=bars["volume"],
            anchors=_anchors(case, bars),
            stream=stream,
            **case["params"],
        )
    )


def _label(case: dict[str, Any]) -> str:
    return f"{case['code']}-{case['series']}-{json.dumps(case['params'], sort_keys=True)}"


def test_every_case_file_is_replayed() -> None:
    assert len(CASES) > 150
    assert {c["series"] for c in CASES} == {"synthetic", "nifty", "ramp", "short"}


@pytest.mark.parametrize("case", CASES, ids=_label)
def test_binding_gives_the_recorded_numbers(case: dict[str, Any]) -> None:
    if case.get("error"):
        with pytest.raises(ValueError):
            _rust(case)
        return
    rust = _rust(case)
    assert sorted(rust) == sorted(case["outputs"])
    for key, values in rust.items():
        assert _same(values, case["outputs"][key]), f"{_label(case)} {key}"
    if "upper_1" in case:
        upper = [v + s for v, s in zip(rust["vwap"], rust["sigma"], strict=True)]
        assert _same(upper, case["upper_1"])


@pytest.mark.parametrize("case", _load("errors.json"), ids=_label)
def test_binding_refuses_what_the_python_copies_refused(case: dict[str, Any]) -> None:
    with pytest.raises(ValueError):
        _rust(case)


def _ramp(code: str) -> dict[str, Any]:
    return next(c for c in _load("cases_ramp.json") if c["code"] == code and "python" in c)


def test_obv_leaves_an_unchanged_close_alone() -> None:
    """Register: the Python copy added the volume when the close was unchanged."""
    bars = SERIES["ramp"]
    case = _ramp("obv")
    rust = _rust(case)["values"]
    assert rust[-1] == rust[40] == sum(bars["volume"][1:40])
    assert case["python"]["values"][-1] == rust[-1] + 20 * 1000.0


def test_stoch_rsi_flat_window_is_mid_range() -> None:
    """Register: the Python copy gave 5000 (50 on a 0..1 scale, times 100)."""
    case = _ramp("stoch_rsi")
    assert _rust(case)["k"][-1] == 50.0
    assert case["python"]["k"][-1] == 5000.0


# --------------------------------------------------- one bar at a time


def _states() -> list[tuple[str, Any, str, list[str]]]:
    return [
        ("ema", flinttrade_native.EmaState(20), "c", ["values"]),
        ("sma", flinttrade_native.SmaState(20), "c", ["values"]),
        ("rsi", flinttrade_native.RsiState(14), "c", ["values"]),
        ("atr", flinttrade_native.AtrState(14), "hlc", ["values"]),
        ("macd", flinttrade_native.MacdState(12, 26, 9), "c", ["line", "signal", "histogram"]),
        ("bollinger_bands", flinttrade_native.BollingerState(20, 2.0), "c", ["upper", "middle", "lower"]),
    ]


def _as_list(value: Any) -> list[float]:
    values = value if isinstance(value, tuple) else (value,)
    return [math.nan if v is None else float(v) for v in values]


@pytest.mark.parametrize("name", ["synthetic", "nifty"])
def test_states_match_the_batch_numbers(name: str) -> None:
    bars = SERIES[name]
    for code, state, inputs, keys in _states():
        case = {"code": code, "series": name, "params": {}}
        batch = _rust(case)
        first: list[float] = []
        for i in range(len(bars["close"])):
            args = (bars["close"][i],) if inputs == "c" else (bars["high"][i], bars["low"][i], bars["close"][i])
            got = _as_list(state.update(*args))
            first = first or got
            want = [float(batch[k][i]) for k in keys]
            assert all(_close(g, w) for g, w in zip(got, want, strict=True)), f"{code} bar {i}"
        # After a reset the state starts its warm-up again.
        state.reset()
        again = _as_list(
            state.update(bars["close"][0])
            if inputs == "c"
            else state.update(bars["high"][0], bars["low"][0], bars["close"][0])
        )
        assert all(_close(a, b) for a, b in zip(again, first, strict=True)), code


def test_vwap_state_matches_the_recorded_session_vwap() -> None:
    case = next(c for c in _load("cases_nifty.json") if c["code"] == "vwap" and c.get("anchors") == "session")
    bars = SERIES["nifty"]
    anchors = flinttrade_native.session_anchors(bars["minute"])
    assert sum(anchors) == 5
    state = flinttrade_native.VwapState()
    got = [
        state.update(bars["high"][i], bars["low"][i], bars["close"][i], bars["volume"][i], anchor=anchor)
        for i, anchor in enumerate(anchors)
    ]
    assert _same(_floats(got), case["outputs"]["values"])


@pytest.mark.parametrize("code", flinttrade_native.indicator_codes()[1])
def test_stream_equals_batch_through_the_binding(code: str) -> None:
    case = {"code": code, "series": "nifty", "params": {}}
    batch = _rust(case)
    stream = _rust(case, stream=True)
    assert batch.keys() == stream.keys()
    for key in batch:
        assert _same(batch[key], stream[key], 0.0)


# --------------------------------------------------------------- pivots


@pytest.mark.parametrize("case", _load("pivots.json"), ids=lambda c: f"{c['method']}-{c['close']}")
def test_pivot_levels_give_the_recorded_levels(case: dict[str, Any]) -> None:
    rust = flinttrade_native.pivot_levels(case["high"], case["low"], case["close"], case["open"], case["method"])
    assert rust["method"] == case["method"]
    for key in ("pivot", "r1", "r2", "r3", "r4", "s1", "s2", "s3", "s4"):
        want = case["levels"].get(key)
        if want is None:
            assert rust[key] is None, key
            continue
        assert _close(rust[key], want), key
        # The screener rounds to two places; the core leaves it to the caller.
        assert abs(rust[key] - case["rounded"][key]) <= 0.005 + 1e-9, key


def test_the_screener_rounds_the_core_levels() -> None:
    from flinttrade_screener.pivot_calculator import PivotCalculator, PivotMethod

    for case in _load("pivots.json"):
        got = PivotCalculator.calculate(
            case["high"], case["low"], case["close"], case["open"], PivotMethod(case["method"])
        ).to_dict()
        for key in ("pivot", "r1", "r2", "r3", "r4", "s1", "s2", "s3", "s4"):
            assert got[key] == case["rounded"].get(key), (case["method"], key)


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
    """Every indicator name the compute route offers has a core code."""
    from flinttrade_core.indicators_routes import ROUTE_NAMES

    all_codes, stream_codes = flinttrade_native.indicator_codes()
    assert set(stream_codes) <= set(all_codes)
    offered = {row[2] for row in ROUTE_NAMES}
    assert len(offered) > 40
    assert offered <= set(all_codes), offered - set(all_codes)
