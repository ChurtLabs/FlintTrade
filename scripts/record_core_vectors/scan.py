"""Record golden vectors for flinttrade-core's screener scan conditions.

``flinttrade_core::scan`` holds what the declarative market scanner
(``flinttrade_screener.market_scanner``) computed in Python: the check a scan
condition gets when it is made, the scanner's own indicator figures (its RSI,
EMA, MACD, ATR and Bollinger width), how one condition reads the bars, how a
set of conditions combines into a match and a score, and how matched symbols
are rounded and ranked. This script runs today's Python on made-up inputs,
broken ones included, and writes::

    crates/core/tests/vectors/scan/conditions.json   bar series and cases
    crates/core/tests/vectors/scan/routes.json       HTTP exchanges with the
                                                     scanner routes

``conditions.json`` holds ``series`` (named bar lists, each with ``numeric``:
whether every bar reads as numbers with Python's ``float()``) and ``cases``,
one a line, each with ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": kind}`` for the exception it raised). Values are
``flinttrade_native.tagged`` JSON, so a ``nan`` or a 30-digit int crosses as
what it was; a tuple is written ``{"tuple": [...]}``. The kinds:

- ``check``: ``ScanCondition`` made from a dict: its value and label, or the
  validation message.
- ``calc``: one of ``_rsi``, ``_ema``, ``_macd``, ``_atr`` and
  ``_bollinger_width`` on given arrays.
- ``evaluate``: ``_evaluate_single`` on a series.
- ``combine``: ``MarketScanner.evaluate_conditions`` on a series.
- ``scan``: ``MarketScanner.scan`` over a custom universe whose fetcher answers
  each symbol from a series, an empty list or an exception; ``scan_time`` is
  replaced by a placeholder.

One deliberate difference has a Known-failures register row (docs/RUST.md),
and a case it touches holds the Rust answer as ``rust`` beside ``register``:

- ``scan-params-64-bit``: a condition's whole-number parameter outside the
  64-bit range makes the condition fail to evaluate (it does not match), where
  Python used the number as it was.

The routes file is a sequence of requests against the scanner blueprint, with
sample data and with a stand-in broker registry; the scan time is replaced by a
placeholder so the replay can compare the bodies byte for byte.

No vector may hold the text ``BANNED`` names (a three-digit run the project
keeps out of its files): generated prices and volumes are nudged off it, and a
case or exchange whose answer holds it is left out.

The screener now calls the Rust port, so this recorder must be run against the
Python bodies it was written for (git history before the cut-over)::

    uv run python scripts/record_core_vectors/scan.py
"""

from __future__ import annotations

import json
import math
import random
import re
import warnings
from pathlib import Path
from typing import Any

import numpy as np
from flinttrade_native import tagged

from flinttrade_screener import market_scanner as ms
from flinttrade_screener.market_scanner import MarketScanner, ScanCondition, ScanConfig

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "scan"

PARAMS64 = "scan-params-64-bit"
# A three-digit run the project keeps out of its files.
BANNED = str(3 * 305)
SCAN_TIME = "<scan_time>"

warnings.simplefilter("ignore")

CASES: list[dict[str, Any]] = []
SERIES: dict[str, dict[str, Any]] = {}
BARS: dict[str, list[Any]] = {}


# ---------------------------------------------------------------------------
# Values
# ---------------------------------------------------------------------------


def plain(value: Any) -> Any:
    """``value`` as JSON: a float that is not finite and an int outside 64 bits
    as ``flinttrade_native.tagged`` tags, a tuple as ``{"tuple": [...]}``, a dict
    as an object in its own key order."""
    if isinstance(value, (np.floating, np.integer, np.bool_)):
        value = value.item()
    if isinstance(value, np.ndarray):
        return [plain(item) for item in value.tolist()]
    if type(value) is tuple:
        return {"tuple": [plain(item) for item in value]}
    if isinstance(value, list):
        return [plain(item) for item in value]
    if isinstance(value, dict):
        assert all(type(k) is str for k in value), value
        return {k: plain(v) for k, v in value.items()}
    if type(value) is float and not math.isfinite(value):
        return {tagged.TAG: "float", "value": repr(value)}
    if type(value) is int and not (-(2**63) <= value < 2**63):
        return {tagged.TAG: "int", "value": str(value)}
    assert value is None or type(value) in (bool, int, float, str), type(value)
    return value


def clean(x: float, step: float = 0.01) -> float:
    """``x`` rounded to two places and moved off any text holding the banned digits."""
    x = round(x, 2)
    while BANNED in repr(x):
        x = round(x + step, 2)
    return x


def clean_int(v: int) -> int:
    while BANNED in str(v):
        v += 1
    return v


def bar(o: float, h: float, lo: float, c: float, v: int) -> dict[str, Any]:
    return {"open": clean(o), "high": clean(h), "low": clean(lo), "close": clean(c), "volume": clean_int(v)}


def add_series(name: str, bars: list[Any]) -> str:
    assert name not in SERIES, name
    numeric = True
    for b in bars:
        try:
            for key in ("close", "high", "low", "open"):
                float(b[key])
            float(b.get("volume", 0))
        except Exception:
            numeric = False
            break
    entry = {"numeric": numeric, "bars": plain(bars)}
    assert BANNED not in json.dumps(entry), name
    SERIES[name] = entry
    BARS[name] = bars
    return name


def record(case: dict[str, Any]) -> bool:
    if BANNED in json.dumps(case):
        return False
    CASES.append(case)
    return True


def error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__}


# ---------------------------------------------------------------------------
# Series
# ---------------------------------------------------------------------------


def walk(seed: int, n: int, base: float = 1000.0, sd: float = 0.015, spikes: bool = True) -> list[dict[str, Any]]:
    rng = random.Random(seed)
    price = base
    avg_vol = rng.randint(100_000, 2_000_000)
    out = []
    for _ in range(n):
        close = max(10.0, price * (1 + rng.gauss(0.0002, sd)))
        open_p = price * (1 + rng.gauss(0, 0.005))
        high_p = max(open_p, close) * (1 + abs(rng.gauss(0, 0.005)))
        low_p = min(open_p, close) * (1 - abs(rng.gauss(0, 0.005)))
        mult = rng.choices([1.0, 2.5, 4.0], weights=[85, 12, 3])[0] if spikes else 1.0
        volume = int(avg_vol * mult * rng.uniform(0.7, 1.3))
        b = bar(open_p, high_p, low_p, close, volume)
        b["high"] = max(b["high"], b["open"], b["close"])
        b["low"] = min(b["low"], b["open"], b["close"])
        out.append(b)
        price = b["close"]
    return out


def trend(n: int, start: float, step: float, wobble: int = 5, volume: int = 100_000) -> list[dict[str, Any]]:
    out = []
    price = start
    for i in range(n):
        delta = step if i % wobble != 0 else -step / 8
        close = max(1.0, price + delta)
        out.append(bar(price, max(price, close) + 0.1, min(price, close) - 0.1, close, volume))
        price = out[-1]["close"]
    return out


def first_prefix(bars: list[dict[str, Any]], test: Any, start: int) -> int | None:
    """The first prefix length from ``start`` on whose last bar ``test`` holds."""
    for k in range(start, len(bars) + 1):
        try:
            if test(bars[:k]):
                return k
        except Exception:
            continue
    return None


def make_series() -> None:
    for seed in (11, 23, 37, 41, 58):
        add_series(f"walk_{seed}_260", walk(seed, 260, base=500.0 + seed * 37))
    add_series("walk_7_130", walk(7, 130, base=2400.0))
    add_series("walk_calm_200", walk(5, 200, base=800.0, sd=0.004, spikes=False))
    add_series("walk_wild_160", walk(13, 160, base=150.0, sd=0.05))
    add_series("down_50", trend(50, 100.0, -0.8))
    add_series("up_50", trend(50, 100.0, 0.8))
    add_series("down_30", trend(30, 200.0, -1.3))
    add_series("up_260", trend(260, 100.0, 0.6))
    add_series("flat_60", [bar(100.0, 100.5, 99.5, 100.0, 100_000) for _ in range(60)])
    add_series("flat_zero_volume_40", [bar(250.0, 251.0, 249.0, 250.0, 0) for _ in range(40)])
    add_series("one_bar", [bar(100.0, 101.0, 99.0, 100.5, 5000)])
    add_series("two_bars", [bar(100.0, 101.0, 99.0, 100.0, 5000), bar(103.0, 104.0, 102.5, 103.5, 9000)])
    add_series("two_bars_gap_down", [bar(100.0, 101.0, 99.0, 100.0, 5000), bar(97.0, 97.5, 96.0, 96.5, 9000)])
    add_series("three_bars", [bar(10.0, 11.0, 9.0, 10.5, 10), bar(10.5, 12.0, 10.0, 11.0, 20), bar(11.0, 11.5, 10.2, 10.4, 30)])

    # Volume spike on the last bar, and its opposite.
    base = [bar(100.0, 100.5, 99.5, 100.0, 100_000) for _ in range(29)]
    add_series("volume_spike_30", [*base, bar(100.0, 102.0, 99.0, 101.0, 500_000)])
    add_series("volume_dry_30", [*base, bar(100.0, 102.0, 99.0, 101.0, 50_000)])

    # Breakouts.
    w = walk(71, 80, base=600.0, sd=0.01)
    top = max(b["close"] for b in w[-61:])
    add_series("breakout_up_81", [*w, bar(w[-1]["close"], top * 1.04, w[-1]["close"] * 0.99, top * 1.03, 900_000)])
    low = min(b["close"] for b in w[-61:])
    add_series("breakout_down_81", [*w, bar(w[-1]["close"], w[-1]["close"] * 1.01, low * 0.96, low * 0.97, 900_000)])

    # Gaps.
    w = walk(83, 40, base=1200.0, sd=0.01)
    last = w[-1]["close"]
    add_series("gap_up_41", [*w, bar(last * 1.02, last * 1.035, last * 1.015, last * 1.03, 400_000)])
    add_series("gap_down_41", [*w, bar(last * 0.97, last * 0.975, last * 0.955, last * 0.96, 400_000)])
    add_series("gap_from_zero", [bar(0.0, 0.0, 0.0, 0.0, 10), bar(5.0, 6.0, 4.0, 5.5, 10)])

    # Volatility squeeze: wide swings then a long calm stretch.
    w = walk(91, 100, base=900.0, sd=0.03)
    calm = []
    price = w[-1]["close"]
    for i in range(70):
        c = price + (0.05 if i % 2 else -0.05)
        calm.append(bar(price, max(price, c) + 0.1, min(price, c) - 0.1, c, 200_000))
        price = calm[-1]["close"]
    add_series("squeeze_170", [*w, *calm])

    # ATR expansion: calm then very wide bars.
    w = walk(97, 60, base=400.0, sd=0.003, spikes=False)
    price = w[-1]["close"]
    wide = []
    for i in range(4):
        c = price * (1.03 if i % 2 == 0 else 0.97)
        wide.append(bar(price, max(price, c) * 1.02, min(price, c) * 0.98, c, 700_000))
        price = wide[-1]["close"]
    add_series("atr_wide_64", [*w, *wide])

    # Crossings found on prefixes of longer walks.
    def ema_up(bars: list[Any]) -> bool:
        closes = np.array([float(b["close"]) for b in bars])
        f, s = ms._ema(closes, 20), ms._ema(closes, 50)
        return bool(f[-2] <= s[-2] and f[-1] > s[-1])

    def ema_down(bars: list[Any]) -> bool:
        closes = np.array([float(b["close"]) for b in bars])
        f, s = ms._ema(closes, 20), ms._ema(closes, 50)
        return bool(f[-2] >= s[-2] and f[-1] < s[-1])

    def macd_up(bars: list[Any]) -> bool:
        m, s, mp, sp = ms._macd(np.array([float(b["close"]) for b in bars]))
        return mp <= sp and m > s and (m, s) != (0.0, 0.0)

    def macd_down(bars: list[Any]) -> bool:
        m, s, mp, sp = ms._macd(np.array([float(b["close"]) for b in bars]))
        return mp >= sp and m < s

    for name, test, seed in (
        ("ema_cross_up", ema_up, 101),
        ("ema_cross_down", ema_down, 103),
        ("macd_cross_up", macd_up, 107),
        ("macd_cross_down", macd_down, 109),
    ):
        long = walk(seed, 400, base=1500.0, sd=0.02)
        k = first_prefix(long, test, 60)
        assert k is not None, name
        add_series(f"{name}_{k}", long[:k])

    # Odd numbers.
    w = walk(131, 70, base=300.0)
    nan_mid = [dict(b) for b in w]
    nan_mid[40]["close"] = math.nan
    nan_mid[41]["high"] = math.nan
    add_series("nan_inside_70", nan_mid)
    nan_last = [dict(b) for b in w]
    nan_last[-1]["close"] = math.nan
    nan_last[-1]["volume"] = math.nan
    add_series("nan_last_70", nan_last)
    inf_bar = [dict(b) for b in w]
    inf_bar[55]["high"] = math.inf
    inf_bar[60]["close"] = math.inf
    add_series("inf_inside_70", inf_bar)
    neg = [dict(b) for b in w[:60]]
    for i, b in enumerate(neg):
        if i % 3 == 0:
            for key in ("open", "high", "low", "close"):
                b[key] = -b[key]
    add_series("negative_prices_60", neg)
    add_series("zero_closes_30", [bar(0.0, 0.0, 0.0, 0.0, 1000) for _ in range(30)])
    add_series("huge_prices_40", [bar(1e300 * (1 + i / 100), 1.5e300, 0.5e300, 1e300 * (1 - i / 200), 10) for i in range(40)])
    add_series("tiny_prices_40", [bar(1e-5 * (1 + i), 2e-4, 1e-6, 1e-5 * (1 + i % 7), 10) for i in range(40)])

    # Bars Python reads with float(): numeric text, ints, bools, a missing volume.
    mixed = []
    for i, b in enumerate(walk(149, 45, base=700.0)):
        m: dict[str, Any] = dict(b)
        if i % 4 == 0:
            m["close"] = str(m["close"])
        if i % 5 == 0:
            m["open"] = int(m["open"])
        if i % 7 == 0:
            del m["volume"]
        if i == 3:
            m["volume"] = True
        mixed.append(m)
    add_series("mixed_types_45", mixed)
    big_vol = walk(151, 30, base=500.0)
    big_vol[-1]["volume"] = 10**30
    add_series("big_volume_30", big_vol)

    # Bars Python cannot read.
    w = walk(157, 30, base=500.0)
    add_series("missing_close_30", [*w[:-1], {k: v for k, v in w[-1].items() if k != "close"}])
    add_series("text_close_30", [*w[:-1], {**w[-1], "close": "abc"}])
    add_series("none_high_30", [*w[:10], {**w[10], "high": None}, *w[11:]])
    add_series("list_bar_30", [*w[:-1], [1.0, 2.0, 0.5, 1.5, 100]])
    add_series("empty", [])


# ---------------------------------------------------------------------------
# Cases
# ---------------------------------------------------------------------------


def check_cases() -> None:
    inputs: list[dict[str, Any]] = [
        {"indicator": "rsi", "operator": "below", "value": 30},
        {"indicator": "rsi", "operator": "above", "value": 70.5},
        {"indicator": "rsi", "operator": "between", "value": [40, 60]},
        {"indicator": "rsi", "operator": "between", "value": [60.25, 40]},
        {"indicator": "rsi", "operator": "between", "value": 50},
        {"indicator": "rsi", "operator": "between", "value": [1, 2, 3]},
        {"indicator": "rsi", "operator": "between", "value": [1]},
        {"indicator": "rsi", "operator": "above", "value": [1, 2]},
        {"indicator": "rsi", "operator": "sideways", "value": 1},
        {"indicator": "RSI", "operator": "above", "value": 1},
        {"indicator": "stochastic", "operator": "below", "value": 20},
        {"indicator": "stochastic", "operator": "between", "value": 20},
        {"indicator": "", "operator": "", "value": 0},
        {"indicator": "rsi", "operator": "Above", "value": 1},
        {"indicator": "ema_cross", "operator": "crosses_above", "value": 0},
        {"indicator": "macd_crossover", "operator": "crosses_below", "value": 0.0},
        {"indicator": "volume_spike", "operator": "above", "value": "2.5"},
        {"indicator": "volume_spike", "operator": "above", "value": True},
        {"indicator": "price_breakout", "operator": "above", "value": 0, "params": {"days": 20}},
        {"indicator": "bb_squeeze", "operator": "below", "value": [0.1, 0.2]},
        {"indicator": "gap_up", "operator": "between", "value": [0.5, 3]},
        {"indicator": "gap_down", "operator": "above", "value": -1.5},
        {"indicator": "atr_expansion", "operator": "above", "value": 1e-7},
        {"indicator": "near_support", "operator": "below", "value": 21950.5, "params": {"pct": 0.5}},
        {"indicator": "near_resistance", "operator": "between", "value": [22100, 1.5]},
        {"indicator": "rsi", "operator": "below", "value": 1e22},
        {"indicator": "rsi", "operator": "below", "value": 123456789.125},
        {"indicator": "rsi", "operator": "below", "value": "nan"},
        {"indicator": "rsi", "operator": "below", "value": "-inf"},
        {"indicator": "rsi", "operator": "between", "value": ["-inf", "inf"]},
        {"indicator": "rsi", "operator": "below", "value": None},
        {"indicator": "rsi", "operator": "below", "value": "abc"},
        {"indicator": "rsi", "operator": "below"},
        {"indicator": 5, "operator": "below", "value": 1},
        {"indicator": "rsi", "operator": None, "value": 1},
        {"indicator": "rsi", "operator": "below", "value": 1, "params": None},
        {"indicator": "rsi", "operator": "below", "value": 1, "params": [1]},
        {"indicator": "ema_cross", "operator": "between", "value": [-0.0, 0.0]},
        {"indicator": "rsi", "operator": "below", "value": 0.1},
        {"indicator": "rsi", "operator": "below", "value": 1e-5},
        {"indicator": "rsi", "operator": "between", "value": [1e16, 2.5e-7]},
    ]
    for item in inputs:
        try:
            cond = ScanCondition.model_validate(item)
        except Exception as exc:
            errs = getattr(exc, "errors", None)
            messages = [e["msg"] for e in errs()] if callable(errs) else [str(exc)]
            answer: Any = {"error": type(exc).__name__, "messages": messages}
        else:
            answer = {"value": plain(cond.value), "label": cond.label, "params": plain(cond.params)}
        record({"kind": "check", "note": "condition model", "input": plain(item), "python": answer})


def calc_answer(fn: str, args: dict[str, Any]) -> Any:
    try:
        if fn == "rsi":
            return plain(ms._rsi(np.array(args["closes"], dtype=float), period=args["period"]))
        if fn == "ema":
            return plain(ms._ema(np.array(args["values"], dtype=float), args["period"]))
        if fn == "macd":
            return plain(ms._macd(np.array(args["closes"], dtype=float), args["fast"], args["slow"], args["signal"]))
        if fn == "atr":
            return plain(ms._atr(
                np.array(args["highs"], dtype=float), np.array(args["lows"], dtype=float),
                np.array(args["closes"], dtype=float), args["period"],
            ))
        if fn == "bollinger_width":
            return plain(ms._bollinger_width(np.array(args["closes"], dtype=float), args["period"]))
    except Exception as exc:
        return error(exc)
    raise AssertionError(fn)


def column(name: str, key: str) -> list[float]:
    return [float(b[key]) for b in BARS[name]]


def calc_cases() -> None:
    arrays: dict[str, list[float]] = {
        "ramp": [100.0 + i for i in range(40)],
        "fall": [200.0 - 1.5 * i for i in range(40)],
        "flat": [50.0] * 30,
        "short3": [1.0, 2.0, 1.5],
        "one": [7.0],
        "zigzag": [100.0 + (3.0 if i % 2 else -2.0) * (i % 7) for i in range(60)],
        "nan_mid": [100.0, 101.0, math.nan, 102.0, 101.5, 103.0, 104.0, 102.0, 101.0, 105.0, 106.0, 104.5, 107.0, 108.0, 107.5, 109.0, 110.0],
        "inf_mid": [10.0, 11.0, 12.0, math.inf, 13.0, 12.5, 14.0, 13.0, 15.0, 16.0, 15.5, 17.0, 18.0, 17.0, 19.0, 20.0],
        "neg": [-5.0, -3.0, -4.0, 2.0, 1.0, -1.0, 0.0, 3.0, -2.0, 4.0, 5.0, -6.0, 7.0, 1.0, 0.5, -0.5],
        "zeros": [0.0] * 25,
        "mean_zero": [1.0, -1.0] * 12,
        "tiny": [1e-300 * (i + 1) for i in range(20)],
    }
    for name in ("walk_11_260", "walk_wild_160", "flat_60", "nan_inside_70", "inf_inside_70", "huge_prices_40"):
        arrays[name] = column(name, "close")
    periods = [14, 2, 1, 0, -1, -2, -5, 39, 40, 41, 500, -500]

    def emit(fn: str, args: dict[str, Any], note: str) -> None:
        record({"kind": "calc", "note": note, "input": {"fn": fn, **plain(args)}, "python": calc_answer(fn, args)})

    for name, values in arrays.items():
        for p in periods:
            emit("rsi", {"closes": values, "period": p}, f"rsi on {name}")
            emit("ema", {"values": values, "period": p}, f"ema on {name}")
            emit("bollinger_width", {"closes": values, "period": p}, f"bollinger width on {name}")
    for name, values in arrays.items():
        for fast, slow, signal in ((12, 26, 9), (3, 6, 2), (5, 5, 1), (2, 3, 0), (1, 2, -1), (0, 0, 0), (26, 12, 9), (2, 4, 30)):
            emit("macd", {"closes": values, "fast": fast, "slow": slow, "signal": signal}, f"macd on {name}")
    for name in ("walk_23_260", "walk_wild_160", "atr_wide_64", "nan_inside_70", "inf_inside_70", "three_bars",
                 "one_bar", "negative_prices_60", "huge_prices_40"):
        for p in (14, 1, 0, -1, -3, 63, 64, 300, -300):
            emit("atr", {"highs": column(name, "high"), "lows": column(name, "low"),
                         "closes": column(name, "close"), "period": p}, f"atr on {name}")


def evaluate_answer(cond: ScanCondition, bars: list[Any]) -> Any:
    try:
        return bool(ms._evaluate_single(cond, bars))
    except Exception as exc:
        return error(exc)


VALUES: dict[str, list[Any]] = {
    "rsi": [30.0, 50.0, 70.0, (40.0, 60.0), (0.0, 100.0)],
    "macd_crossover": [0.0, (0.0, 1.0)],
    "volume_spike": [2.0, 0.5, 1.0, (0.5, 3.0), (1.0, 1.0)],
    "ema_cross": [0.0, (0.0, 1.0)],
    "price_breakout": [0.0, (0.0, 1.0)],
    "bb_squeeze": [0.05, 0.0, 1.0, (0.1, 0.2)],
    "gap_up": [0.5, 0.0, -100.0, (0.5, 5.0), (-1.0, 1.0)],
    "gap_down": [0.5, 0.0, -100.0, (0.5, 5.0), (-1.0, 1.0)],
    "atr_expansion": [1.5, 1.0, 0.5, (1.0, 2.0)],
    "near_support": [100.0, 0.0, 1000.0, (100.0, 2.0), (0.0, 1.0)],
    "near_resistance": [100.0, -50.0, 1250.0, (100.0, 50.0)],
}

PARAMS: dict[str, list[dict[str, Any]]] = {
    "rsi": [{}, {"period": 2}, {"period": 0}, {"period": -1}, {"period": -3}, {"period": 49}, {"period": "7"},
            {"period": 7.9}, {"period": True}, {"period": None}, {"period": "x"}, {"period": math.nan},
            {"period": 10**20}, {"period": -(10**20)}],
    "macd_crossover": [{}, {"fast": 3, "slow": 6, "signal": 2}, {"fast": 26, "slow": 12}, {"signal": 0},
                       {"signal": -1}, {"fast": -1}, {"slow": "26", "fast": " 12 "}, {"signal": 10**19}],
    "volume_spike": [{}, {"avg_period": 5}, {"avg_period": 0}, {"avg_period": -1}, {"avg_period": -4},
                     {"avg_period": 29}, {"avg_period": 1.5}, {"avg_period": "abc"}, {"avg_period": 2**64}],
    "ema_cross": [{}, {"fast": 5, "slow": 10}, {"fast": 50, "slow": 20}, {"fast": 0}, {"fast": -1},
                  {"fast": -2, "slow": 3}, {"slow": -40}, {"fast": [5]}, {"slow": 10**25}],
    "price_breakout": [{}, {"days": 20}, {"days": 1}, {"days": 0}, {"days": -1}, {"days": -2}, {"days": 79},
                       {"days": 80}, {"days": "20"}, {"days": 10**30}],
    "bb_squeeze": [{}, {"period": 10, "squeeze_window": 60}, {"squeeze_window": 0}, {"squeeze_window": -5},
                   {"period": 0}, {"period": 1}, {"period": -3}, {"period": 500}, {"squeeze_window": 1000},
                   {"period": 10**21}],
    "gap_up": [{}],
    "gap_down": [{}],
    "atr_expansion": [{}, {"period": 5, "avg_period": 10}, {"period": 0}, {"avg_period": 0}, {"period": -1},
                      {"period": -2, "avg_period": 3}, {"avg_period": -10}, {"period": 2, "avg_period": 1000},
                      {"period": -3000, "avg_period": 3000}, {"avg_period": 10**40}],
    "near_support": [{}, {"pct": 5}, {"pct": 0.0}, {"pct": "2.5"}, {"pct": None}, {"pct": "inf"}, {"pct": 10**400}],
    "near_resistance": [{}, {"pct": 50}, {"pct": -1}, {"pct": "nan"}],
}

OPERATORS = ["above", "below", "crosses_above", "crosses_below", "between"]

EVAL_SERIES: dict[str, list[str]] = {
    "common": [
        "walk_11_260", "walk_37_260", "walk_calm_200", "walk_wild_160", "walk_7_130", "down_50", "up_50",
        "flat_60", "one_bar", "two_bars", "three_bars", "nan_inside_70", "nan_last_70", "inf_inside_70",
        "negative_prices_60", "zero_closes_30", "huge_prices_40", "tiny_prices_40", "mixed_types_45",
    ],
    "broken": ["missing_close_30", "text_close_30", "none_high_30", "list_bar_30", "empty"],
    "rsi": ["down_30", "up_260"],
    "macd_crossover": ["macd_cross_up", "macd_cross_down"],
    "volume_spike": ["volume_spike_30", "volume_dry_30", "flat_zero_volume_40", "big_volume_30"],
    "ema_cross": ["ema_cross_up", "ema_cross_down", "up_260"],
    "price_breakout": ["breakout_up_81", "breakout_down_81", "up_260"],
    "bb_squeeze": ["squeeze_170", "walk_23_260"],
    "gap_up": ["gap_up_41", "gap_down_41", "two_bars_gap_down", "gap_from_zero"],
    "gap_down": ["gap_up_41", "gap_down_41", "two_bars_gap_down", "gap_from_zero"],
    "atr_expansion": ["atr_wide_64", "walk_41_260"],
    "near_support": ["two_bars"],
    "near_resistance": ["two_bars"],
}


def series_named(prefix: str) -> str:
    if prefix in SERIES:
        return prefix
    matches = [name for name in SERIES if name.startswith(prefix + "_")]
    assert len(matches) == 1, (prefix, matches)
    return matches[0]


def big_param(params: dict[str, Any]) -> bool:
    """Whether a whole-number parameter (every one but ``pct``) is outside 64 bits."""
    return any(type(v) is int and not (-(2**63) <= v < 2**63) for k, v in params.items() if k != "pct")


PARAM_SERIES = ["walk_11_260", "walk_wild_160", "down_50", "two_bars", "nan_inside_70", "mixed_types_45",
                "missing_close_30"]
PARAM_ALL_SERIES = ["walk_11_260", "walk_wild_160", "down_50", "two_bars"]


def evaluate_one(cond: ScanCondition, name: str, note: str) -> None:
    case = {
        "kind": "evaluate",
        "note": note,
        "input": {"condition": condition_json(cond), "series": name},
        "python": evaluate_answer(cond, BARS[name]),
    }
    # Python read a too-large number as it was; Rust refuses it when it reads
    # it. Bars Python could not read fail before any parameter is read.
    if big_param(cond.params) and param_reached(cond, BARS[name]):
        case["rust"] = {"error": "OverflowError"}
        case["register"] = PARAMS64
    record(case)


def make_condition(indicator: str, op: str, value: Any, params: dict[str, Any]) -> ScanCondition:
    if op == "between" and type(value) is not tuple:
        # Only a condition made without validation gets here.
        return ScanCondition.model_construct(indicator=indicator, operator=op, value=value, params=params)
    return ScanCondition(indicator=indicator, operator=op, value=value, params=params)


def evaluate_cases() -> None:
    for indicator, values in VALUES.items():
        names = [series_named(s) for s in EVAL_SERIES["common"] + EVAL_SERIES[indicator]]
        extra = [series_named(s) for s in EVAL_SERIES[indicator]]
        for op in OPERATORS:
            for value in values:
                cond = make_condition(indicator, op, value, {})
                for name in names:
                    evaluate_one(cond, name, f"{indicator} {op}")
            cond = make_condition(indicator, op, values[0], {})
            for name in EVAL_SERIES["broken"]:
                evaluate_one(cond, name, f"{indicator} {op} on bars Python cannot read")
            for params in PARAMS[indicator][1:]:
                for i, value in enumerate(values[:2]):
                    cond = make_condition(indicator, op, value, params)
                    for name in (PARAM_SERIES + extra) if i == 0 else PARAM_ALL_SERIES:
                        evaluate_one(cond, name, f"{indicator} {op} with parameters")
    # Levels near the last close of real series.
    for name in ("walk_11_260", "walk_58_260", "two_bars", "nan_last_70"):
        last = float(BARS[name][-1]["close"])
        for indicator in ("near_support", "near_resistance"):
            for op in OPERATORS:
                for level, pct in ((last * 1.004, 0.5), (last * 0.98, 1.0), (last * 0.98, 3.0), (last, 0.0)):
                    for value in (level, (level, pct)):
                        if op == "between" and type(value) is not tuple:
                            continue
                        cond = ScanCondition(indicator=indicator, operator=op, value=value, params={"pct": pct})
                        record({
                            "kind": "evaluate",
                            "note": f"{indicator} {op} near the last close",
                            "input": {"condition": condition_json(cond), "series": name},
                            "python": evaluate_answer(cond, BARS[name]),
                        })


class _Probe(dict):
    """A params dict that notes whether a key holding a too-large int was read."""

    def __init__(self, data: dict[str, Any]) -> None:
        super().__init__(data)
        self.reached = False

    def get(self, key: Any, default: Any = None) -> Any:
        value = super().get(key, default)
        if key != "pct" and type(value) is int and not (-(2**63) <= value < 2**63):
            self.reached = True
        return value


def param_reached(cond: ScanCondition, bars: list[Any]) -> bool:
    probe = _Probe(cond.params)
    shadow = ScanCondition.model_construct(
        indicator=cond.indicator, operator=cond.operator, value=cond.value, params=probe,
    )
    try:
        ms._evaluate_single(shadow, bars)
    except Exception:
        pass
    return probe.reached


def condition_json(cond: ScanCondition) -> dict[str, Any]:
    return {
        "indicator": cond.indicator,
        "operator": cond.operator,
        "value": plain(cond.value),
        "params": plain(dict(cond.params)),
    }


def combine_cases() -> None:
    sets: list[list[dict[str, Any]]] = [
        [],
        [{"indicator": "rsi", "operator": "below", "value": 30}],
        [{"indicator": "rsi", "operator": "above", "value": 50},
         {"indicator": "volume_spike", "operator": "above", "value": 1.5},
         {"indicator": "ema_cross", "operator": "above", "value": 0}],
        [{"indicator": "rsi", "operator": "between", "value": [0, 100]},
         {"indicator": "rsi", "operator": "between", "value": [0, 100]}],
        [{"indicator": "gap_up", "operator": "above", "value": 0.5},
         {"indicator": "volume_spike", "operator": "above", "value": 1.5},
         {"indicator": "rsi", "operator": "crosses_above", "value": 1}],
        [{"indicator": "atr_expansion", "operator": "above", "value": 1.5},
         {"indicator": "bb_squeeze", "operator": "below", "value": 0.05},
         {"indicator": "price_breakout", "operator": "above", "value": 0, "params": {"days": 20}},
         {"indicator": "macd_crossover", "operator": "below", "value": 0}],
        [{"indicator": "rsi", "operator": "below", "value": 101, "params": {"period": "x"}},
         {"indicator": "rsi", "operator": "below", "value": 101}],
        [{"indicator": "ema_cross", "operator": "above", "value": 0, "params": {"fast": -1}},
         {"indicator": "near_support", "operator": "between", "value": [100, 100000]},
         {"indicator": "rsi", "operator": "below", "value": 101, "params": {"period": 10**20}}],
    ]
    names = ["walk_11_260", "walk_23_260", "up_260", "down_50", "volume_spike_30", "gap_up_41", "atr_wide_64",
             "squeeze_170", "breakout_up_81", "one_bar", "two_bars", "nan_last_70", "mixed_types_45",
             "missing_close_30", "empty"]
    scanner = MarketScanner()
    for conds in sets:
        models = [ScanCondition.model_validate(c) for c in conds]
        for name in names:
            all_matched, labels, score = scanner.evaluate_conditions(BARS[name], models)
            case: dict[str, Any] = {
                "kind": "combine",
                "note": f"{len(models)} conditions",
                "input": {"conditions": [condition_json(m) for m in models], "series": name},
                "python": [all_matched, labels, plain(score)],
            }
            big = [i for i, m in enumerate(models) if big_param(m.params) and param_reached(m, BARS[name])]
            if big:
                matched = [m for i, m in enumerate(models)
                           if i not in big and _matches(m, BARS[name])]
                labels_r = [m.label for m in matched]
                case["rust"] = [len(labels_r) == len(models), labels_r, plain(len(labels_r) / len(models))]
                case["register"] = PARAMS64
            record(case)


def _matches(cond: ScanCondition, bars: list[Any]) -> bool:
    try:
        return bool(ms._evaluate_single(cond, bars))
    except Exception:
        return False


def scan_cases() -> None:
    rsi_all = {"indicator": "rsi", "operator": "between", "value": [0, 100]}
    configs: list[tuple[str, dict[str, Any], dict[str, Any]]] = [
        ("everything matches", {"conditions": [rsi_all]},
         {"TCS": "walk_11_260", "INFY": "walk_23_260", "SBIN": "two_bars", "ITC": "one_bar",
          "HDFCBANK": "nan_last_70", "LT": "zero_closes_30", "M&M": "huge_prices_40"}),
        ("some symbols fail to fetch", {"conditions": [rsi_all]},
         {"TCS": "walk_37_260", "INFY": "raise", "SBIN": "empty", "WIPRO": "missing_close_30", "ITC": "down_50"}),
        ("bullish momentum", {"conditions": [
            {"indicator": "ema_cross", "operator": "above", "value": 0},
            {"indicator": "rsi", "operator": "above", "value": 50},
            {"indicator": "volume_spike", "operator": "above", "value": 1.5}]},
         {"A1": "up_260", "B2": "walk_11_260", "C3": "walk_23_260", "D4": "walk_37_260", "E5": "walk_41_260",
          "F6": "walk_58_260", "G7": "walk_7_130"}),
        ("oversold", {"conditions": [{"indicator": "rsi", "operator": "below", "value": 30}]},
         {"ZEE": "down_50", "ABB": "down_30", "ACC": "up_50", "DLF": "flat_60", "ITC": "walk_wild_160"}),
        ("duplicates and odd symbols", {"conditions": [rsi_all]},
         {"ÉTOILE": "two_bars", "a": "two_bars", "B": "one_bar", "Z": "three_bars", "": "walk_11_260",
          "zz": "two_bars_gap_down", "Ω": "gap_from_zero"}),
        ("no conditions", {"conditions": []}, {"TCS": "walk_11_260"}),
        ("a symbol listed twice", {"conditions": [rsi_all], "custom_symbols": ["TCS", "ABB", "TCS"]},
         {"TCS": "two_bars", "ABB": "one_bar"}),
        ("gap and volume", {"conditions": [
            {"indicator": "gap_up", "operator": "above", "value": 0.5},
            {"indicator": "volume_spike", "operator": "above", "value": 1.5}]},
         {"GAP": "gap_up_41", "DOWN": "gap_down_41", "TWO": "two_bars"}),
    ]
    for note, extra, universe in configs:
        config = ScanConfig.model_validate({
            "name": note, "universe": "custom", "custom_symbols": list(universe), "timeframe": "1D", **extra,
        })
        assert set(config.custom_symbols) <= set(universe)

        def fetch(symbol: str, exchange: str, timeframe: str, universe: dict[str, str] = universe) -> list[Any]:
            source = universe[symbol]
            if source == "raise":
                raise RuntimeError("broker unavailable")
            return BARS[source]

        try:
            results = MarketScanner().scan(config, data_fetcher=fetch)
            answer: Any = [
                {**plain(r.model_dump(mode="python", exclude={"scan_time"})), "scan_time": SCAN_TIME}
                for r in results
            ]
        except Exception as exc:
            answer = error(exc)
        record({
            "kind": "scan",
            "note": note,
            "input": {"config": plain(config.model_dump(mode="python")), "symbols": universe},
            "python": answer,
        })


# ---------------------------------------------------------------------------
# Routes
# ---------------------------------------------------------------------------


class _Registry:
    def __init__(self, shape: str, account: str | None = "acct-1") -> None:
        self.shape = shape
        self.account = account
        self.calls: list[Any] = []

    def is_connected(self) -> bool:
        return True

    def get_primary_account_id(self) -> str | None:
        return self.account

    def get_history(self, account_id: str, params: dict[str, Any]) -> Any:
        symbol = params["symbol"]
        if self.shape == "raise":
            raise RuntimeError("history down")
        source = {"TCS": "walk_11_260", "INFY": "up_260", "SBIN": "down_50", "ITC": "volume_spike_30"}.get(symbol, "two_bars")
        bars = BARS[source]
        if self.shape == "dicts":
            return {"data": [{**b, "timestamp": i} for i, b in enumerate(bars)]}
        if self.shape == "arrays":
            return {"candles": [[i, b["open"], b["high"], b["low"], b["close"], b["volume"]] for i, b in enumerate(bars)]}
        if self.shape == "nested":
            return {"data": {"candles": [[b["open"], b["high"], b["low"], b["close"], b["volume"]] for b in bars]}}
        return "nonsense"


def route_cases() -> list[dict[str, Any]]:
    from flask import Flask

    from flinttrade_screener.scanner_routes import scanner_bp

    exchanges: list[dict[str, Any]] = []
    custom = {"universe": "custom", "custom_symbols": ["TCS", "INFY", "SBIN", "ITC", "WIPRO"]}
    requests: list[tuple[str, str, Any, str | None]] = [
        ("GET", "/v1/scanner/prebuilt", None, None),
        ("POST", "/v1/scanner/run", {"prebuilt": "nope"}, None),
        ("POST", "/v1/scanner/run", {}, None),
        ("POST", "/v1/scanner/run", "not json", None),
        ("POST", "/v1/scanner/run", {"config": {"name": "x"}}, None),
        ("POST", "/v1/scanner/run", {"config": {"name": "bad", "conditions": [
            {"indicator": "nope", "operator": "above", "value": 1}]}}, None),
        ("POST", "/v1/scanner/run", {"config": {"name": "custom empty", "conditions": [], "universe": "custom"}}, None),
        ("POST", "/v1/scanner/custom", None, None),
        ("POST", "/v1/scanner/custom", {"name": "c1", "conditions": [
            {"indicator": "rsi", "operator": "between", "value": [20, 80]},
            {"indicator": "gap_up", "operator": "above", "value": 1}], "universe": "niftybank"}, None),
        ("POST", "/v1/scanner/custom", {"name": "c2", "conditions": [
            {"indicator": "rsi", "operator": "between", "value": 20}]}, None),
        ("POST", "/v1/scanner/custom", {"name": "c3", "conditions": [], "universe": "custom"}, None),
        ("POST", "/v1/scanner/custom", {"name": "c4", "conditions": [], "universe": "nowhere"}, None),
    ]
    for key in ms.PREBUILT_SCANS:
        requests.append(("POST", "/v1/scanner/run", {"prebuilt": key}, None))
    for conds in (
        [{"indicator": "rsi", "operator": "between", "value": [0, 100]}],
        [{"indicator": "rsi", "operator": "above", "value": 50}, {"indicator": "volume_spike", "operator": "above", "value": 1.2}],
        [{"indicator": "near_support", "operator": "between", "value": [1000, 100000]}],
    ):
        body = {"config": {"name": "inline", "conditions": conds, **custom}}
        for registry in (None, "dicts", "arrays", "nested", "raise", "nonsense", "no-account"):
            requests.append(("POST", "/v1/scanner/run", body, registry))
    requests.append(("POST", "/v1/scanner/run", {"config": {"name": "fifty", "conditions": [
        {"indicator": "rsi", "operator": "between", "value": [0, 100]}], "universe": "nifty50"}}, None))
    requests.append(("POST", "/v1/scanner/run", {"config": {"name": "bank", "conditions": [
        {"indicator": "rsi", "operator": "between", "value": [0, 100]}], "universe": "niftybank"}}, None))
    requests.append(("POST", "/v1/scanner/run", {"config": {"name": "unknown universe", "conditions": [
        {"indicator": "rsi", "operator": "between", "value": [0, 100]}], "universe": "mars"}}, None))

    for method, path, body, registry in requests:
        app = Flask(__name__)
        if registry == "no-account":
            app.config["REGISTRY"] = _Registry("dicts", account=None)
        elif registry is not None:
            app.config["REGISTRY"] = _Registry(registry)
        app.register_blueprint(scanner_bp)
        client = app.test_client()
        if body is None:
            resp = client.open(path, method=method)
        elif isinstance(body, str):
            resp = client.open(path, method=method, data=body, content_type="application/json")
        else:
            resp = client.open(path, method=method, json=body)
        text = resp.get_data(as_text=True)
        text = re.sub(r'"scan_time":"[^"]*"', f'"scan_time":"{SCAN_TIME}"', text)
        exchange = {
            "method": method, "path": path, "body": body, "registry": registry,
            "status": resp.status_code, "response": text,
        }
        if BANNED in json.dumps(exchange):
            print("left out (banned digits):", method, path, json.dumps(body)[:80], registry)
            continue
        exchanges.append(exchange)
    return exchanges


def main() -> None:
    make_series()
    check_cases()
    calc_cases()
    evaluate_cases()
    combine_cases()
    scan_cases()
    routes = route_cases()
    OUT.mkdir(parents=True, exist_ok=True)
    with (OUT / "conditions.json").open("w", encoding="utf-8") as fh:
        fh.write('{\n"series": {\n')
        fh.write(",\n".join(f"{json.dumps(k)}: {json.dumps(v)}" for k, v in SERIES.items()))
        fh.write('\n},\n"cases": [\n')
        fh.write(",\n".join(json.dumps(c, ensure_ascii=False) for c in CASES))
        fh.write("\n]\n}\n")
    with (OUT / "routes.json").open("w", encoding="utf-8") as fh:
        fh.write('{"exchanges": [\n')
        fh.write(",\n".join(json.dumps(e, ensure_ascii=False) for e in routes))
        fh.write("\n]}\n")
    kinds: dict[str, int] = {}
    for c in CASES:
        kinds[c["kind"]] = kinds.get(c["kind"], 0) + 1
    print("cases", len(CASES), kinds, "registered", sum(1 for c in CASES if "register" in c), "routes", len(routes))


if __name__ == "__main__":
    main()
