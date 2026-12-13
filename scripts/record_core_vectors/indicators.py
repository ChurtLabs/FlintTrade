"""Record test vectors for the technical indicators in flinttrade-core.

Run from the repository root:

    uv run python scripts/record_core_vectors/indicators.py

It builds three fixed bar series (a synthetic one with gaps, flat runs and
zero volume; a NIFTY-like five-minute series over five sessions; a short
rising-then-flat ramp), runs today's Python indicators over them and writes
the results to crates/core/tests/vectors/indicators/. NaN is written as null.

An independent reference, TA-Lib, is recorded separately into talib.json. It
is never a FlintTrade dependency; install it in a throwaway virtualenv outside
the repository and run, from the repository root:

    /tmp/taref/bin/python scripts/record_core_vectors/indicators.py --talib

Where the Rust port follows the conventional definition rather than today's
Python (see the Known-failures register in docs/RUST.md), the case carries
both: "outputs" is what Rust must produce and "python" is what Python does.
"""

from __future__ import annotations

import json
import math
import random
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "indicators"


def _clean(value: Any) -> Any:
    if isinstance(value, float):
        return None if math.isnan(value) else value
    if isinstance(value, dict):
        return {k: _clean(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_clean(v) for v in value]
    return value


def _write(name: str, payload: dict[str, Any]) -> None:
    """One top-level key per line block, one case per line, so diffs stay small."""
    OUT.mkdir(parents=True, exist_ok=True)
    lines = ["{"]
    keys = list(payload)
    for k_index, key in enumerate(keys):
        value = _clean(payload[key])
        tail = "," if k_index < len(keys) - 1 else ""
        if isinstance(value, list):
            lines.append(f"  {json.dumps(key)}: [")
            for i, item in enumerate(value):
                comma = "," if i < len(value) - 1 else ""
                lines.append(f"    {json.dumps(item, allow_nan=False)}{comma}")
            lines.append(f"  ]{tail}")
        else:
            lines.append(f"  {json.dumps(key)}: {json.dumps(value, allow_nan=False)}{tail}")
    lines.append("}")
    (OUT / name).write_text("\n".join(lines) + "\n", encoding="utf-8")


# ---------------------------------------------------------------- the series


def _tick(price: float, tick: float) -> float:
    return round(round(price / tick) * tick, 2)


def _synthetic() -> dict[str, Any]:
    """300 bars: random walk with two gaps, a flat run (high == low), a run of
    equal closes with a range, and zero volume at the start and in the middle."""
    rng = random.Random(20260315)
    n = 300
    o, h, lo, c, v = [], [], [], [], []
    close = 100.0
    for i in range(n):
        open_ = close
        if i in (60, 180):
            open_ = close * (1.04 if i == 60 else 0.95)
        if 100 <= i < 116:
            price = _tick(close, 0.01)
            o.append(price)
            h.append(price)
            lo.append(price)
            c.append(price)
            v.append(float(rng.randint(500, 1500)))
            continue
        if 130 <= i < 136:
            # equal closes, but the bar still has a range
            o.append(_tick(close, 0.01))
            h.append(_tick(close + 0.4, 0.01))
            lo.append(_tick(close - 0.3, 0.01))
            c.append(_tick(close, 0.01))
            v.append(float(rng.randint(500, 1500)))
            continue
        close = open_ * (1.0 + rng.gauss(0.0003, 0.012))
        top = max(open_, close) * (1.0 + abs(rng.gauss(0.0, 0.004)))
        bottom = min(open_, close) * (1.0 - abs(rng.gauss(0.0, 0.004)))
        o.append(_tick(open_, 0.01))
        c.append(_tick(close, 0.01))
        h.append(max(_tick(top, 0.01), o[-1], c[-1]))
        lo.append(min(_tick(bottom, 0.01), o[-1], c[-1]))
        close = c[-1]
        zero = i < 3 or 150 <= i < 156
        v.append(0.0 if zero else float(rng.randint(200, 5000)))
    return {"open": o, "high": h, "low": lo, "close": c, "volume": v}


def _nifty() -> dict[str, Any]:
    """Five sessions of five-minute bars, 09:15 to 15:25 IST, tick 0.05."""
    rng = random.Random(22500)
    dates = ["2026-03-02", "2026-03-03", "2026-03-04", "2026-03-05", "2026-03-06"]
    o, h, lo, c, v, minute, day, stamps = [], [], [], [], [], [], [], []
    close = 22450.0
    for d_index, date in enumerate(dates):
        for bar in range(75):
            m = 9 * 60 + 15 + 5 * bar
            open_ = close * (1.0 + rng.gauss(0.0, 0.004)) if bar == 0 else close
            close = open_ * (1.0 + rng.gauss(0.00002, 0.0011))
            top = max(open_, close) * (1.0 + abs(rng.gauss(0.0, 0.0006)))
            bottom = min(open_, close) * (1.0 - abs(rng.gauss(0.0, 0.0006)))
            o.append(_tick(open_, 0.05))
            c.append(_tick(close, 0.05))
            h.append(max(_tick(top, 0.05), o[-1], c[-1]))
            lo.append(min(_tick(bottom, 0.05), o[-1], c[-1]))
            close = c[-1]
            base = 180_000 if bar in (0, 74) else 60_000
            vol = 0.0 if (d_index == 2 and bar == 40) else float(rng.randint(base // 2, base * 2))
            v.append(vol)
            minute.append(m)
            day.append(d_index)
            stamps.append(f"{date} {m // 60:02d}:{m % 60:02d}:00")
    return {
        "open": o,
        "high": h,
        "low": lo,
        "close": c,
        "volume": v,
        "minute": minute,
        "day": day,
        "timestamps": stamps,
    }


def _ramp() -> dict[str, Any]:
    """40 rising bars then 20 flat ones: RSI is exactly 100 throughout, so the
    stochastic RSI window is flat."""
    close = [100.0 + i for i in range(40)] + [139.0] * 20
    return {
        "open": close,
        "high": [x + 0.5 for x in close],
        "low": [x - 0.5 for x in close],
        "close": close,
        "volume": [1000.0] * len(close),
    }


def series() -> dict[str, dict[str, Any]]:
    synthetic = _synthetic()
    # Five bars: too short for most defaults, so it records which indicators
    # refuse and which return all-NaN.
    short = {k: v[:5] for k, v in synthetic.items()}
    return {"synthetic": synthetic, "nifty": _nifty(), "ramp": _ramp(), "short": short}


# ----------------------------------------------------------- today's Python

# code -> (inputs, Python function, output names). The inputs are letters:
# h(igh), l(ow), c(lose), v(olume).
# Rust parameter names are those of flinttrade_core::indicators::catalogue.
SPECS: dict[str, tuple[str, str, list[str]]] = {
    "sma": ("c", "sma", ["values"]),
    "ema": ("c", "ema", ["values"]),
    "rma": ("c", "trend._rma", ["values"]),
    "wma": ("c", "wma", ["values"]),
    "dema": ("c", "dema", ["values"]),
    "tema": ("c", "tema", ["values"]),
    "hull": ("c", "hull", ["values"]),
    "trima": ("c", "trima", ["values"]),
    "alma": ("c", "alma", ["values"]),
    "kama": ("c", "kama", ["values"]),
    "t3": ("c", "t3", ["values"]),
    "mcginley_dynamic": ("c", "mcginley_dynamic", ["values"]),
    "vwma": ("cv", "vwma", ["values"]),
    "moving_average_envelopes": ("c", "moving_average_envelopes", ["upper", "middle", "lower"]),
    "rsi": ("c", "rsi", ["values"]),
    "macd": ("c", "macd", ["line", "signal", "histogram"]),
    "stochastic": ("hlc", "stochastic", ["k", "d"]),
    "stoch_rsi": ("c", "stoch_rsi", ["k", "d"]),
    "williams_r": ("hlc", "williams_r", ["values"]),
    "cci": ("hlc", "cci", ["values"]),
    "roc": ("c", "roc", ["values"]),
    "mom": ("c", "mom", ["values"]),
    "trix": ("c", "trix", ["values"]),
    "linreg": ("c", "linreg", ["values"]),
    "awesome_oscillator": ("hl", "awesome_oscillator", ["values"]),
    "squeeze_momentum": ("hlc", "squeeze_momentum", ["momentum", "squeeze_on"]),
    "fisher_transform": ("hl", "fisher_transform", ["fisher", "signal"]),
    "kst": ("c", "kst", ["line", "signal"]),
    "coppock_curve": ("c", "coppock_curve", ["values"]),
    "vortex": ("hlc", "vortex", ["plus", "minus"]),
    "chop": ("hlc", "chop", ["values"]),
    "atr": ("hlc", "atr", ["values"]),
    "bollinger_bands": ("c", "bollinger_bands", ["upper", "middle", "lower"]),
    "keltner_channels": ("hlc", "keltner_channels", ["upper", "middle", "lower"]),
    "donchian_channels": ("hl", "donchian_channels", ["upper", "middle", "lower"]),
    "chandelier_exit": ("hlc", "chandelier_exit", ["long", "short"]),
    "starc_bands": ("hlc", "starc_bands", ["upper", "middle", "lower"]),
    "historical_volatility": ("c", "historical_volatility", ["values"]),
    "adx": ("hlc", "adx", ["values"]),
    "dmi": ("hlc", "dmi", ["plus", "minus"]),
    "supertrend": ("hlc", "supertrend", ["values", "uptrend"]),
    "parabolic_sar": ("hl", "parabolic_sar", ["values", "uptrend"]),
    "ichimoku": ("hlc", "ichimoku", ["tenkan", "kijun", "senkou_a", "senkou_b", "chikou"]),
    "obv": ("cv", "obv", ["values"]),
    "ad": ("hlcv", "ad", ["values"]),
    "pvt": ("cv", "pvt", ["values"]),
    "mfi": ("hlcv", "mfi", ["values"]),
    "cmf": ("hlcv", "cmf", ["values"]),
    "vwap": ("hlcv", "vwap", ["values"]),
}

# Parameter sets per code; {} is the defaults.
PARAMS: dict[str, list[dict[str, float]]] = {
    "sma": [{"period": 20}, {"period": 1}, {"period": 7}],
    "ema": [{"period": 20}, {"period": 1}, {"period": 9}],
    "rma": [{"period": 14}],
    "wma": [{"period": 20}, {"period": 5}],
    "dema": [{"period": 20}, {"period": 9}],
    "tema": [{"period": 20}, {"period": 9}],
    "hull": [{"period": 20}, {"period": 9}],
    "trima": [{}, {"period": 7}],
    "alma": [{}, {"period": 21, "offset": 0.9, "sigma": 5.0}],
    "kama": [{}],
    "t3": [{}],
    "mcginley_dynamic": [{}],
    "vwma": [{}, {"period": 5}],
    "moving_average_envelopes": [{}, {"period": 10, "pct": 1.5, "ema": 1}],
    "rsi": [{}, {"period": 2}, {"period": 21}],
    "macd": [{}, {"fast": 5, "slow": 13, "signal": 4}],
    "stochastic": [{}, {"k_period": 5, "d_period": 1}],
    "stoch_rsi": [{}],
    "williams_r": [{}],
    "cci": [{}],
    "roc": [{}],
    "mom": [{}],
    "trix": [{}],
    "linreg": [{}],
    "awesome_oscillator": [{}],
    "squeeze_momentum": [{}],
    "fisher_transform": [{}],
    "kst": [{}],
    "coppock_curve": [{}],
    "vortex": [{}],
    "chop": [{}],
    "atr": [{}, {"period": 1}, {"period": 5}],
    "bollinger_bands": [{}, {"period": 10, "std_dev": 1.5}],
    "keltner_channels": [{}],
    "donchian_channels": [{}],
    "chandelier_exit": [{}],
    "starc_bands": [{}],
    "historical_volatility": [{}, {"period": 20, "annualization": 365}],
    "adx": [{}, {"period": 7}],
    "dmi": [{}],
    "supertrend": [{}, {"period": 7, "multiplier": 2.0}],
    "parabolic_sar": [{}, {"af_step": 0.01, "af_max": 0.1}],
    "ichimoku": [{}],
    "obv": [{}],
    "ad": [{}],
    "pvt": [{}],
    "mfi": [{}],
    "cmf": [{}],
    "vwap": [{}],
}

# Periods the Python functions require but the Rust catalogue defaults.
DEFAULT_PERIOD = {
    "sma": 20,
    "ema": 20,
    "wma": 20,
    "dema": 20,
    "tema": 20,
    "hull": 20,
    "rma": 14,
}


def _py_function(name: str) -> Any:
    import flinttrade_indicators as fi
    from flinttrade_indicators import trend

    if name.startswith("trend."):
        return getattr(trend, name.removeprefix("trend."))
    return getattr(fi, name)


def _py_kwargs(code: str, params: dict[str, float]) -> dict[str, Any]:
    kwargs: dict[str, Any] = {}
    for key, value in params.items():
        if key == "ema":
            kwargs["ma_type"] = "ema" if value else "sma"
        elif key in ("pct", "offset", "sigma", "vfactor", "std_dev", "multiplier", "af_step", "af_max"):
            kwargs[key] = float(value)
        else:
            kwargs[key] = int(value)
    if code in DEFAULT_PERIOD and "period" not in kwargs:
        kwargs["period"] = DEFAULT_PERIOD[code]
    return kwargs


def _arrays(bars: dict[str, Any], inputs: str) -> list[Any]:
    import numpy as np

    names = {"h": "high", "l": "low", "c": "close", "v": "volume"}
    return [np.asarray(bars[names[ch]], dtype=np.float64) for ch in inputs]


def _outputs(names: list[str], result: Any) -> dict[str, list[Any]]:
    import numpy as np

    parts = result if isinstance(result, tuple) else (result,)
    out: dict[str, list[Any]] = {}
    for name, part in zip(names, parts, strict=True):
        arr = np.asarray(part)
        if arr.dtype == np.bool_:
            out[name] = [bool(x) for x in arr]
        else:
            out[name] = [float(x) for x in arr]
    return out


def _run(code: str, bars: dict[str, Any], params: dict[str, float]) -> dict[str, list[Any]]:
    inputs, name, outs = SPECS[code]
    return _outputs(outs, _py_function(name)(*_arrays(bars, inputs), **_py_kwargs(code, params)))


def _obv_conventional(close: list[float], volume: list[float]) -> list[float]:
    """OBV with an unchanged close leaving OBV unchanged (Granville, TA-Lib)."""
    out = [0.0] * len(close)
    for i in range(1, len(close)):
        if close[i] > close[i - 1]:
            out[i] = out[i - 1] + volume[i]
        elif close[i] < close[i - 1]:
            out[i] = out[i - 1] - volume[i]
        else:
            out[i] = out[i - 1]
    return out


def _stoch_rsi_conventional(close: list[float], params: dict[str, float]) -> dict[str, list[float]]:
    """Today's stoch_rsi with a flat RSI window giving 0.5 (mid-range on the
    0..1 scale the rest of the window uses), not 50."""
    import numpy as np

    from flinttrade_indicators import rsi, sma

    rsi_period = int(params.get("rsi_period", 14))
    stoch_period = int(params.get("stoch_period", 14))
    k_period = int(params.get("k_period", 3))
    d_period = int(params.get("d_period", 3))
    values = rsi(np.asarray(close, dtype=np.float64), rsi_period)
    raw_k = np.full(len(close), np.nan)
    for i in range(stoch_period - 1, len(close)):
        window = values[i - stoch_period + 1 : i + 1]
        if np.any(np.isnan(window)):
            continue
        lo, hi = float(np.min(window)), float(np.max(window))
        raw_k[i] = 0.5 if hi == lo else (values[i] - lo) / (hi - lo)
    k = sma(raw_k, k_period) * 100.0
    d = sma(k, d_period)
    return {"k": [float(x) for x in k], "d": [float(x) for x in d]}


CONVENTIONAL = {"obv", "stoch_rsi"}


def _case(code: str, name: str, bars: dict[str, Any], params: dict[str, float]) -> dict[str, Any]:
    case: dict[str, Any] = {"code": code, "series": name, "params": params}
    try:
        python = _run(code, bars, params)
    except ValueError:
        case["error"] = True
        return case
    if code == "obv":
        case["outputs"] = {"values": _obv_conventional(bars["close"], bars["volume"])}
    elif code == "stoch_rsi":
        case["outputs"] = _stoch_rsi_conventional(bars["close"], params)
    else:
        case["outputs"] = python
    if code in CONVENTIONAL and case["outputs"] != python:
        case["python"] = python
    return case


def _session_vwap(bars: dict[str, Any]) -> dict[str, Any]:
    """VWAP restarting at 09:15 or when the clock goes backwards."""
    import numpy as np

    from flinttrade_indicators import vwap

    h, lo, c, v = _arrays(bars, "hlcv")
    values = vwap(h, lo, c, v, timestamps=bars["timestamps"])
    return {
        "code": "vwap",
        "series": "nifty",
        "params": {},
        "anchors": "session",
        "outputs": {"values": [float(x) for x in np.asarray(values)]},
    }


def _vwap_bands(name: str, bars: dict[str, Any]) -> dict[str, Any]:
    """VWAP and its volume-weighted deviation, restarting each date."""
    import numpy as np

    from flinttrade_indicators import vwap_bands as vb

    stamps = bars.get("timestamps") or ["2026-03-02 09:15:00"] * len(bars["close"])
    ohlcv = [
        {
            "timestamp": stamps[i],
            "high": bars["high"][i],
            "low": bars["low"][i],
            "close": bars["close"][i],
            "volume": bars["volume"][i],
        }
        for i in range(len(stamps))
    ]
    result = vb.calculate_vwap_bands(ohlcv)
    # sigma is not in the result model; rebuild it with the same session
    # splitting and the module's own per-session function.
    tp = (np.asarray(bars["high"]) + np.asarray(bars["low"]) + np.asarray(bars["close"])) / 3.0
    vol = np.asarray(bars["volume"], dtype=np.float64)
    vwap_out = np.full(len(tp), math.nan)
    sigma_out = np.full(len(tp), math.nan)
    start = 0
    for i in range(1, len(tp) + 1):
        if i == len(tp) or stamps[i][:10] != stamps[start][:10]:
            seg_v, seg_s = vb._compute_session_vwap(tp[start:i], vol[start:i])
            vwap_out[start:i] = seg_v
            sigma_out[start:i] = seg_s
            start = i
    same = [(math.isnan(a) and math.isnan(b)) or a == b for a, b in zip(result.vwap, vwap_out, strict=True)]
    assert all(same), "session splitting differs from calculate_vwap_bands"
    return {
        "code": "vwap_bands",
        "series": name,
        "params": {},
        "anchors": "date" if "timestamps" in bars else "none",
        "outputs": {"vwap": [float(x) for x in vwap_out], "sigma": [float(x) for x in sigma_out]},
        "upper_1": [float(x) for x in result.upper_1],
    }


def _laguerre(name: str, bars: dict[str, Any]) -> list[dict[str, Any]]:
    from flinttrade_backtest.strategies._indicators import laguerre_rsi

    return [
        {
            "code": "laguerre_rsi",
            "series": name,
            "params": {"gamma": gamma},
            "outputs": {"values": laguerre_rsi(list(bars["close"]), gamma)},
        }
        for gamma in (0.5, 0.2, 0.8)
    ]


def _errors(all_series: dict[str, dict[str, Any]]) -> list[dict[str, Any]]:
    """Inputs Rust refuses. "python" says what today's Python does with them:
    the exception it raises, or "ok" where it returns values (a register
    row: Rust refuses a period below 1 everywhere)."""
    long = all_series["synthetic"]
    trials: list[tuple[str, str, dict[str, Any], dict[str, float]]] = []
    for code in SPECS:
        if any("period" in p for p in PARAMS[code]) or code in DEFAULT_PERIOD:
            trials.append((code, "synthetic", long, {"period": 0}))
    trials.append(("macd", "synthetic", long, {"fast": 26, "slow": 12, "signal": 9}))
    trials.append(("macd", "synthetic", long, {"fast": 12, "slow": 12, "signal": 9}))
    cases = []
    for code, name, bars, params in trials:
        try:
            _run(code, bars, params)
        except Exception as exc:  # noqa: BLE001 - the class is what is recorded
            cases.append({"code": code, "series": name, "params": params, "python": type(exc).__name__})
            continue
        if params:
            cases.append({"code": code, "series": name, "params": params, "python": "ok"})
    return cases


def _pivots(all_series: dict[str, dict[str, Any]]) -> list[dict[str, Any]]:
    from flinttrade_screener import pivot_calculator as pc

    class Capture:
        def __init__(self, **kwargs: Any) -> None:
            self.kwargs = kwargs

    bars = all_series["nifty"]
    picks = [(bars["high"][i], bars["low"][i], bars["close"][i], bars["open"][i]) for i in (0, 74, 140, 300)]
    picks += [(105.0, 95.0, 100.0, 100.0), (100.0, 100.0, 100.0, None), (110.0, 90.0, 95.0, None)]
    cases = []
    real = pc.PivotLevels
    for high, low, close, open_ in picks:
        for method in pc.PivotMethod:
            rounded = pc.PivotCalculator.calculate(high, low, close, open_, method).to_dict()
            pc.PivotLevels = Capture  # type: ignore[misc,assignment]
            try:
                raw = pc.PivotCalculator.calculate(high, low, close, open_, method).kwargs
            finally:
                pc.PivotLevels = real  # type: ignore[misc]
            raw.pop("method")
            cases.append(
                {
                    "high": high,
                    "low": low,
                    "close": close,
                    "open": open_,
                    "method": method.value,
                    "levels": raw,
                    "rounded": rounded,
                }
            )
    return cases


def record() -> None:
    all_series = series()
    _write("series.json", {"series": [{"name": k, **v} for k, v in all_series.items()]})
    for name in ("synthetic", "nifty"):
        bars = all_series[name]
        cases = [_case(code, name, bars, p) for code in SPECS for p in PARAMS[code]]
        if name == "nifty":
            cases.append(_session_vwap(bars))
        cases.append(_vwap_bands(name, bars))
        cases.extend(_laguerre(name, bars))
        _write(f"cases_{name}.json", {"cases": cases})
    ramp = all_series["ramp"]
    _write(
        "cases_ramp.json",
        {
            "cases": [
                _case("stoch_rsi", "ramp", ramp, {}),
                _case("stoch_rsi", "ramp", ramp, {"rsi_period": 5, "stoch_period": 5}),
                _case("rsi", "ramp", ramp, {}),
                _case("obv", "ramp", ramp, {}),
            ]
        },
    )
    short = all_series["short"]
    _write("cases_short.json", {"cases": [_case(code, "short", short, {}) for code in SPECS]})
    _write("errors.json", {"cases": _errors(all_series)})
    _write("pivots.json", {"cases": _pivots(all_series)})


# ------------------------------------------------------------------- TA-Lib


# (FlintTrade code, params, output, TA-Lib call, values compared from the end,
#  relative tolerance, note)
def _talib_cases(bars: dict[str, Any]) -> list[dict[str, Any]]:
    import numpy as np
    import talib

    h, lo, c, v = (np.asarray(bars[k], dtype=np.float64) for k in ("high", "low", "close", "volume"))
    n = len(c)
    full = n  # compare every value both sides have
    clv = np.where(h - lo != 0.0, ((c - lo) - (h - c)) / np.where(h - lo != 0.0, h - lo, 1.0), 0.0)
    cases = [
        ("sma", {"period": 20}, "values", talib.SMA(c, 20), full, 1e-9, ""),
        ("ema", {"period": 20}, "values", talib.EMA(c, 20), full, 1e-9, ""),
        ("wma", {"period": 20}, "values", talib.WMA(c, 20), full, 1e-9, ""),
        ("dema", {"period": 20}, "values", talib.DEMA(c, 20), full, 1e-9, ""),
        ("tema", {"period": 20}, "values", talib.TEMA(c, 20), full, 1e-9, ""),
        (
            "trima",
            {"period": 21},
            "values",
            talib.TRIMA(c, 21),
            full,
            1e-9,
            "odd period only: for an even period today's TRIMA spans one bar fewer (register)",
        ),
        ("rsi", {"period": 14}, "values", talib.RSI(c, 14), full, 1e-9, ""),
        (
            "macd",
            {},
            "line",
            talib.MACD(c, 12, 26, 9)[0],
            100,
            1e-6,
            "TA-Lib starts the fast EMA later; compare once both have settled",
        ),
        ("bollinger_bands", {}, "upper", talib.BBANDS(c, 20, 2.0, 2.0, 0)[0], full, 1e-9, ""),
        ("bollinger_bands", {}, "lower", talib.BBANDS(c, 20, 2.0, 2.0, 0)[2], full, 1e-9, ""),
        (
            "stochastic",
            {},
            "k",
            talib.STOCHF(h, lo, c, 14, 3, 0)[0],
            full,
            1e-9,
            "a flat window is 50 here and 0 in TA-Lib",
        ),
        (
            "stochastic",
            {},
            "d",
            talib.STOCHF(h, lo, c, 14, 3, 0)[1],
            full,
            1e-9,
            "a flat window is 50 here and 0 in TA-Lib",
        ),
        (
            "williams_r",
            {},
            "values",
            talib.WILLR(h, lo, c, 14),
            full,
            1e-9,
            "a flat window is -50 here and 0 in TA-Lib",
        ),
        ("cci", {}, "values", talib.CCI(h, lo, c, 20), full, 1e-9, ""),
        ("mom", {}, "values", talib.MOM(c, 10), full, 1e-9, ""),
        ("roc", {}, "values", talib.ROC(c, 12), full, 1e-9, ""),
        ("linreg", {}, "values", talib.LINEARREG(c, 14), full, 1e-9, ""),
        (
            "atr",
            {},
            "values",
            talib.ATR(h, lo, c, 14),
            100,
            1e-6,
            "TA-Lib seeds from the second bar's true range; compare once settled",
        ),
        ("adx", {}, "values", talib.ADX(h, lo, c, 14), 100, 1e-5, "seeding differs; compare once settled"),
        ("dmi", {}, "plus", talib.PLUS_DI(h, lo, c, 14), 100, 1e-5, "seeding differs; compare once settled"),
        ("dmi", {}, "minus", talib.MINUS_DI(h, lo, c, 14), 100, 1e-5, "seeding differs; compare once settled"),
        (
            "mfi",
            {},
            "values",
            talib.MFI(h, lo, c, v, 14),
            full,
            1e-9,
            "a window with no money flow either way is 100 here and 0 in TA-Lib",
        ),
        (
            "obv",
            {},
            "values",
            talib.OBV(c, v) - v[0],
            full,
            1e-9,
            "TA-Lib starts OBV at the first bar's volume; shifted by it here",
        ),
        (
            "ad",
            {},
            "values",
            talib.AD(h, lo, c, v) - clv[0] * v[0],
            full,
            1e-9,
            "TA-Lib counts the first bar's flow; shifted by it here",
        ),
        ("kama", {}, "values", talib.KAMA(c, 10), 100, 1e-5, "seeding differs; compare once settled"),
    ]
    # Bars whose 14-bar window has no range, and those whose %D reads one.
    flat = [i for i in range(13, n) if max(h[i - 13 : i + 1]) == min(lo[i - 13 : i + 1])]
    flat_d = sorted({j for i in flat for j in range(i, min(i + 3, n))})
    # Bars whose 14-bar money-flow window has no flow either way.
    tp = (h + lo + c) / 3.0
    flow = [0.0] + [abs(tp[i] - tp[i - 1]) * v[i] for i in range(1, n)]
    no_flow = [i for i in range(14, n) if sum(flow[i - 13 : i + 1]) == 0.0]
    skips = {
        ("stochastic", "k"): flat,
        ("stochastic", "d"): flat_d,
        ("williams_r", "values"): flat,
        ("mfi", "values"): no_flow,
    }
    out = []
    for code, params, output, ref, tail, tol, note in cases:
        out.append(
            {
                "code": code,
                "params": params,
                "output": output,
                "talib": [float(x) for x in ref],
                "tail": tail,
                "tolerance": tol,
                "skip": skips.get((code, output), []),
                "note": note,
            }
        )
    return out


def record_talib() -> None:
    import talib

    data = json.loads((OUT / "series.json").read_text(encoding="utf-8"))
    cases = []
    for entry in data["series"]:
        if entry["name"] in ("ramp", "short"):
            continue
        for case in _talib_cases(entry):
            cases.append({"series": entry["name"], **case})
    _write("talib.json", {"talib_version": talib.__version__, "cases": cases})


def main() -> None:
    if sys.argv[1:] == ["--talib"]:
        record_talib()
    elif not sys.argv[1:]:
        record()
    else:
        raise SystemExit("usage: indicators.py [--talib]")


if __name__ == "__main__":
    main()
