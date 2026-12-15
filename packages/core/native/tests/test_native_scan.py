"""The scan-condition bindings answer as the golden vectors say.

``crates/core/tests/vectors/scan/conditions.json`` holds what the Python market
scanner answered before the cut-over. This test replays every case through the
``flinttrade_native.scan_*`` functions the screener now calls, the way it calls
them: bars read with ``float()`` into columns, a condition as ``(indicator,
operator, value, params)``, and labels written as the condition model writes
them. Answers compare type for type. A case that names the
``scan-params-64-bit`` register row compares with its ``rust`` answer.

The screener's own replay (model, routes and all) is
``packages/services/screener/tests/test_scan_vectors.py``; the Rust one is
``crates/core/tests/scan_vectors.rs``.
"""

from __future__ import annotations

import json
import math
from functools import cache
from pathlib import Path
from typing import Any

import flinttrade_native as native
import pytest
from flinttrade_native import _native, tagged

pytestmark = pytest.mark.unit

_VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "scan" / "conditions.json"
_FAULTS = {
    "Unknown indicator": "unknown_indicator",
    "Unknown operator": "unknown_operator",
    "requires value": "between_needs_pair",
}


@cache
def _file() -> dict[str, Any]:
    return json.loads(_VECTORS.read_text("utf-8"))


def _cases(kind: str) -> list[dict[str, Any]]:
    return [c for c in _file()["cases"] if c["kind"] == kind]


def _value(node: Any) -> Any:
    if isinstance(node, list):
        return [_value(item) for item in node]
    if isinstance(node, dict):
        if set(node) == {"tuple"}:
            return tuple(_value(item) for item in node["tuple"])
        if tagged.TAG in node:
            return tagged.decode(json.dumps(node), [])
        return {k: _value(v) for k, v in node.items()}
    return node


def _plain(value: Any) -> Any:
    if type(value) is tuple:
        return {"tuple": [_plain(item) for item in value]}
    if isinstance(value, list):
        return [_plain(item) for item in value]
    if isinstance(value, dict):
        return {k: _plain(v) for k, v in value.items()}
    if type(value) is float and not math.isfinite(value):
        return {tagged.TAG: "float", "value": repr(value)}
    return value


def _same(got: Any, want: Any) -> bool:
    return json.dumps(_plain(got), sort_keys=True) == json.dumps(want, sort_keys=True)


def _expected(case: dict[str, Any]) -> Any:
    return case["rust"] if "register" in case else case["python"]


def _error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__}


def _columns(bars: list[Any]) -> tuple[list[float], ...]:
    """The bars read the way the screener reads them."""
    closes = [float(c["close"]) for c in bars]
    highs = [float(c["high"]) for c in bars]
    lows = [float(c["low"]) for c in bars]
    opens = [float(c["open"]) for c in bars]
    volumes = [float(c.get("volume", 0)) for c in bars]
    return opens, highs, lows, closes, volumes


@cache
def _series(name: str) -> list[Any]:
    return _value(_file()["series"][name]["bars"])


def _wire(node: dict[str, Any]) -> tuple[Any, Any, Any, Any]:
    return node["indicator"], node["operator"], _value(node["value"]), _value(node["params"])


def _label(node: dict[str, Any]) -> str:
    """``ScanCondition.label``."""
    indicator, operator, value, _ = _wire(node)
    if operator == "between":
        lo, hi = value
        return f"{indicator} between {lo} and {hi}"
    return f"{indicator} {operator} {value}"


def _evaluate(conditions: list[dict[str, Any]], bars: list[Any]) -> list[Any]:
    """Each condition's answer, or the exception reading the bars raised."""
    if not bars:
        return [False] * len(conditions)
    columns = _columns(bars)
    return native.scan_evaluate([_wire(c) for c in conditions], *columns)


def test_every_binding_is_public() -> None:
    # The scan alerts' bindings (scan_alert_*) are covered by test_native_scan_alert.py.
    names = sorted(n for n in dir(_native) if n.startswith("scan_") and not n.startswith("scan_alert_"))
    assert len(names) == 10
    assert all(n in native.__all__ and getattr(native, n) is getattr(_native, n) for n in names)


def test_codes() -> None:
    indicators, operators = native.scan_codes()
    assert len(indicators) == 11 and len(set(indicators)) == 11
    assert sorted(operators) == ["above", "below", "between", "crosses_above", "crosses_below"]


def test_checks() -> None:
    seen = 0
    for case in _cases("check"):
        python = case["python"]
        if "error" in python:
            faults = [code for text, code in _FAULTS.items() if text in python["messages"][0]]
            if not faults:
                continue  # pydantic refused a field before the condition check
            want: str | None = faults[0]
            value = _value(case["input"].get("value"))
        else:
            want = None
            value = _value(python["value"])
        is_pair = isinstance(value, (tuple, list)) and len(value) == 2
        assert native.scan_check(case["input"]["indicator"], case["input"]["operator"], is_pair) == want, case
        seen += 1
    assert seen > 25


def _figure(fn: str, a: dict[str, Any]) -> Any:
    try:
        if fn == "rsi":
            return native.scan_rsi(a["closes"], a["period"])
        if fn == "ema":
            return native.scan_ema(a["values"], a["period"])
        if fn == "macd":
            return native.scan_macd(a["closes"], a["fast"], a["slow"], a["signal"])
        if fn == "atr":
            return native.scan_atr(a["highs"], a["lows"], a["closes"], a["period"])
        if fn == "bollinger_width":
            return native.scan_bollinger_width(a["closes"], a["period"])
    except Exception as exc:
        return _error(exc)
    raise AssertionError(fn)


def test_figures() -> None:
    for case in _cases("calc"):
        args = _value(case["input"])
        got = _figure(args.pop("fn"), args)
        assert _same(got, case["python"]), (case["note"], case["input"]["fn"], got)


def test_evaluations() -> None:
    for case in _cases("evaluate"):
        try:
            (got,) = _evaluate([case["input"]["condition"]], _series(case["input"]["series"]))
        except Exception as exc:
            got = exc
        answer = _error(got) if isinstance(got, BaseException) else got
        assert answer == _expected(case) and type(answer) is type(_expected(case)), (case, answer)


def _combine(conditions: list[dict[str, Any]], bars: list[Any]) -> list[Any]:
    if not conditions:
        return [False, [], 0.0]
    try:
        outcomes = _evaluate(conditions, bars)
    except Exception:
        outcomes = [False] * len(conditions)
    held = [False if isinstance(o, BaseException) else o for o in outcomes]
    matched, positions, score = native.scan_combine(held)
    return [matched, [_label(conditions[i]) for i in positions], score]


def test_combinations() -> None:
    for case in _cases("combine"):
        got = _combine(case["input"]["conditions"], _series(case["input"]["series"]))
        assert _same(got, _expected(case)), (case, got)


def test_scans() -> None:
    for case in _cases("scan"):
        config = case["input"]["config"]
        hits = []
        for symbol in config["custom_symbols"]:
            source = case["input"]["symbols"][symbol]
            if source == "raise":
                continue
            bars = _series(source)
            if not bars:
                continue
            matched, labels, score = _combine(config["conditions"], bars)
            if not matched:
                continue
            last = float(bars[-1]["close"])
            before = float(bars[-2]["close"]) if len(bars) >= 2 else None
            hits.append((symbol, last, before, score, labels))
        got = [
            {
                "symbol": hits[i][0],
                "exchange": "NSE",
                "ltp": ltp,
                "change_pct": change,
                "matched_conditions": hits[i][4],
                "score": score,
                "scan_time": "<scan_time>",
            }
            for i, ltp, change, score in native.scan_rank([h[:4] for h in hits])
        ]
        assert _same(got, case["python"]), (case["note"], got)


def test_rank_reads_unpaired_surrogates() -> None:
    order = native.scan_rank([("\udc80", 1.0, None, 1.0), ("Z", 1.0, None, 1.0), ("퟿", 1.0, None, 1.0)])
    assert [i for i, *_ in order] == sorted(range(3), key=lambda i: ["\udc80", "Z", "퟿"][i])


def test_params_past_64_bits_overflow() -> None:
    (got,) = native.scan_evaluate([("rsi", "below", 60.0, {"period": 2**64})], [1.0], [1.0], [1.0], [1.0], [1.0])
    assert isinstance(got, OverflowError)
