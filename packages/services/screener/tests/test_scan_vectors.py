"""Replays the scan-condition vectors through the screener's own entry points.

``crates/core/tests/vectors/scan/conditions.json`` holds what the Python market
scanner answered before the Rust cut-over (``scripts/record_core_vectors/scan.py``):
the condition model's check, the indicator figures, single conditions,
combinations and whole scans over named bar series. ``routes.json`` holds the
scanner routes' exchanges. The scanner now runs on ``flinttrade_core::scan``,
and every case must answer the same, type for type (``1`` is not ``1.0``,
``-0.0`` is not ``0.0``), except where a case names a Known-failures register
row (``scan-params-64-bit``): there the ``rust`` answer is expected. Route
bodies must match byte for byte, with the scan time masked as recorded.

The bindings' own replay is ``packages/core/native/tests/test_native_scan.py``
and the Rust one ``crates/core/tests/scan_vectors.rs``.
"""

from __future__ import annotations

import json
import math
import re
from functools import cache
from pathlib import Path
from typing import Any

import numpy as np
import pytest
from flask import Flask
from flinttrade_native import tagged

from flinttrade_screener import market_scanner as ms
from flinttrade_screener.market_scanner import MarketScanner, ScanCondition, ScanConfig

pytestmark = pytest.mark.unit

_DIR = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "scan"
_SCAN_TIME = "<scan_time>"

# Cases per kind, so a recorder change that drops some shows up here.
_COUNTS = {"check": 41, "calc": 844, "evaluate": 10003, "combine": 120, "scan": 8}


@cache
def _file() -> dict[str, Any]:
    return json.loads((_DIR / "conditions.json").read_text("utf-8"))


def _cases(kind: str) -> list[dict[str, Any]]:
    return [c for c in _file()["cases"] if c["kind"] == kind]


def _value(node: Any) -> Any:
    """A vector's JSON as the Python value it was: tags decoded, tuples back."""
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
    """``value`` as the recorder wrote it."""
    if isinstance(value, (np.floating, np.integer, np.bool_)):
        value = value.item()
    if isinstance(value, np.ndarray):
        return [_plain(item) for item in value.tolist()]
    if type(value) is tuple:
        return {"tuple": [_plain(item) for item in value]}
    if isinstance(value, list):
        return [_plain(item) for item in value]
    if isinstance(value, dict):
        return {k: _plain(v) for k, v in value.items()}
    if type(value) is float and not math.isfinite(value):
        return {tagged.TAG: "float", "value": repr(value)}
    if type(value) is int and not (-(2**63) <= value < 2**63):
        return {tagged.TAG: "int", "value": str(value)}
    return value


def _same(got: Any, want: Any) -> bool:
    return json.dumps(_plain(got), sort_keys=True) == json.dumps(want, sort_keys=True)


def _expected(case: dict[str, Any]) -> Any:
    if "register" in case:
        assert case["register"] == "scan-params-64-bit"
        return case["rust"]
    return case["python"]


def _bars(name: str) -> list[Any]:
    return _value(_file()["series"][name]["bars"])


def _error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__}


def _condition(node: dict[str, Any]) -> ScanCondition:
    fields = {
        "indicator": node["indicator"],
        "operator": node["operator"],
        "value": _value(node["value"]),
        "params": _value(node["params"]),
    }
    if fields["operator"] == "between" and type(fields["value"]) is not tuple:
        return ScanCondition.model_construct(**fields)
    return ScanCondition(**fields)


@pytest.mark.parametrize(("kind", "count"), sorted(_COUNTS.items()))
def test_vector_counts(kind: str, count: int) -> None:
    assert len(_cases(kind)) == count


def test_checks() -> None:
    for case in _cases("check"):
        try:
            cond = ScanCondition.model_validate(_value(case["input"]))
        except Exception as exc:
            errs = getattr(exc, "errors", None)
            messages = [e["msg"] for e in errs()] if callable(errs) else [str(exc)]
            got: Any = {"error": type(exc).__name__, "messages": messages}
            assert got == case["python"], case
        else:
            want = case["python"]
            assert _same(cond.value, want["value"]), case
            assert cond.label == want["label"], case
            assert _same(cond.params, want["params"]), case


def _figure(fn: str, args: dict[str, Any]) -> Any:
    arr = lambda key: np.array(args[key], dtype=float)  # noqa: E731
    try:
        if fn == "rsi":
            return ms._rsi(arr("closes"), period=args["period"])
        if fn == "ema":
            return ms._ema(arr("values"), args["period"])
        if fn == "macd":
            return ms._macd(arr("closes"), args["fast"], args["slow"], args["signal"])
        if fn == "atr":
            return ms._atr(arr("highs"), arr("lows"), arr("closes"), args["period"])
        if fn == "bollinger_width":
            return ms._bollinger_width(arr("closes"), args["period"])
    except Exception as exc:
        return _error(exc)
    raise AssertionError(fn)


def test_figures() -> None:
    for case in _cases("calc"):
        args = _value(case["input"])
        got = _figure(args.pop("fn"), args)
        if isinstance(got, dict):
            assert got == case["python"], case
        else:
            assert _same(got, case["python"]), (case["note"], case["input"]["fn"], got, case["python"])


def test_evaluations() -> None:
    bars = {name: _bars(name) for name in _file()["series"]}
    for case in _cases("evaluate"):
        cond = _condition(case["input"]["condition"])
        try:
            got: Any = ms._evaluate_single(cond, bars[case["input"]["series"]])
        except Exception as exc:
            got = _error(exc)
        assert got == _expected(case) and type(got) is type(_expected(case)), (case, got)


def test_combinations() -> None:
    scanner = MarketScanner()
    for case in _cases("combine"):
        conds = [_condition(c) for c in case["input"]["conditions"]]
        got = list(scanner.evaluate_conditions(_bars(case["input"]["series"]), conds))
        assert _same(got, _expected(case)), (case, got)


def test_scans() -> None:
    for case in _cases("scan"):
        config = ScanConfig.model_validate(_value(case["input"]["config"]))
        symbols = case["input"]["symbols"]

        def fetch(symbol: str, exchange: str, timeframe: str, symbols: dict[str, str] = symbols) -> list[Any]:
            if symbols[symbol] == "raise":
                raise RuntimeError("broker unavailable")
            return _bars(symbols[symbol])

        try:
            got: Any = [
                {**_plain(r.model_dump(mode="python", exclude={"scan_time"})), "scan_time": _SCAN_TIME}
                for r in MarketScanner().scan(config, data_fetcher=fetch)
            ]
        except Exception as exc:
            got = _error(exc)
        assert _same(got, case["python"]), (case["note"], got)


class _Registry:
    """The stand-in broker registry the recorder used."""

    _SOURCES = {"TCS": "walk_11_260", "INFY": "up_260", "SBIN": "down_50", "ITC": "volume_spike_30"}

    def __init__(self, shape: str, account: str | None = "acct-1") -> None:
        self.shape = shape
        self.account = account

    def is_connected(self) -> bool:
        return True

    def get_primary_account_id(self) -> str | None:
        return self.account

    def get_history(self, account_id: str, params: dict[str, Any]) -> Any:
        if self.shape == "raise":
            raise RuntimeError("history down")
        bars = _bars(self._SOURCES.get(params["symbol"], "two_bars"))
        if self.shape == "dicts":
            return {"data": [{**b, "timestamp": i} for i, b in enumerate(bars)]}
        if self.shape == "arrays":
            return {"candles": [[i, b["open"], b["high"], b["low"], b["close"], b["volume"]] for i, b in enumerate(bars)]}
        if self.shape == "nested":
            return {"data": {"candles": [[b["open"], b["high"], b["low"], b["close"], b["volume"]] for b in bars]}}
        return "nonsense"


def _exchanges() -> list[dict[str, Any]]:
    return json.loads((_DIR / "routes.json").read_text("utf-8"))["exchanges"]


@pytest.mark.parametrize("index", range(len(_exchanges())))
def test_route_exchange(index: int) -> None:
    from flinttrade_screener.scanner_routes import scanner_bp

    ex = _exchanges()[index]
    app = Flask(__name__)
    if ex["registry"] == "no-account":
        app.config["REGISTRY"] = _Registry("dicts", account=None)
    elif ex["registry"] is not None:
        app.config["REGISTRY"] = _Registry(ex["registry"])
    app.register_blueprint(scanner_bp)
    client = app.test_client()
    body = ex["body"]
    if body is None:
        resp = client.open(ex["path"], method=ex["method"])
    elif isinstance(body, str):
        resp = client.open(ex["path"], method=ex["method"], data=body, content_type="application/json")
    else:
        resp = client.open(ex["path"], method=ex["method"], json=body)
    text = re.sub(r'"scan_time":"[^"]*"', f'"scan_time":"{_SCAN_TIME}"', resp.get_data(as_text=True))
    assert resp.status_code == ex["status"]
    assert text == ex["response"]
