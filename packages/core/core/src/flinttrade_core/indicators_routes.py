"""Indicators blueprint — /api/v1/indicators/* endpoints.

Computes technical indicators (EMA, SMA, MACD, Bollinger Bands, etc.) over
OHLCV bar series supplied by the frontend. The indicators are FlintTrade's
Rust core (``flinttrade_native.indicator``); the request and the answer are
read and written through its chart contracts (``flinttrade_native.chart_*``).
"""

from __future__ import annotations

import json
import logging
import math
from typing import Any

import flinttrade_native
from flask import Blueprint, jsonify, request

logger = logging.getLogger("flinttrade")

indicators_bp = Blueprint("indicators", __name__, url_prefix="/api/v1")

# IST is UTC+05:30; a session VWAP restarts at 09:15 IST.
_IST_OFFSET_SECONDS = 19_800

# The names the route answers, in the order they are matched. Each row is
# (name, exact, core code, period parameter or None, default period).
# A name that is not exact also matches with a ``_<period>`` suffix, as
# ``ema_20`` does; an exact name takes the core's defaults.
ROUTE_NAMES: tuple[tuple[str, bool, str, str | None, int], ...] = (
    # --- trend ---
    ("ema", False, "ema", "period", 20),
    ("sma", False, "sma", "period", 20),
    ("dema", False, "dema", "period", 20),
    ("wma", False, "wma", "period", 20),
    ("hull", False, "hull", "period", 20),
    ("alma", False, "alma", "period", 9),
    ("kama", False, "kama", "period", 10),
    # "tema"/"t3"/"trima"/"trix" share a leading "t" but none is a prefix of
    # another, so matching by prefix cannot shadow here.
    ("tema", False, "tema", "period", 20),
    ("t3", False, "t3", "period", 5),
    ("trima", False, "trima", "period", 20),
    ("mcginley_dynamic", False, "mcginley_dynamic", "period", 14),
    # Before the "mom" oscillator below, and distinct from it anyway.
    ("moving_average_envelopes", False, "moving_average_envelopes", "period", 20),
    ("vwap", False, "vwap", None, 0),
    ("supertrend", False, "supertrend", None, 0),
    ("parabolic_sar", False, "parabolic_sar", None, 0),
    # --- momentum ---
    ("rsi", False, "rsi", "period", 14),
    ("macd", True, "macd", None, 0),
    ("williams_r", False, "williams_r", "period", 14),
    ("cci", False, "cci", "period", 20),
    # The suffix sets the RSI period; the stochastic window and the %K/%D
    # smoothing keep their defaults.
    ("stoch_rsi", False, "stoch_rsi", "rsi_period", 14),
    ("mfi", False, "mfi", "period", 14),
    ("cmf", False, "cmf", "period", 20),
    ("roc", False, "roc", "period", 12),
    ("trix", False, "trix", "period", 18),
    ("mom", False, "mom", "period", 10),
    ("awesome_oscillator", True, "awesome_oscillator", None, 0),
    ("squeeze_momentum", True, "squeeze_momentum", None, 0),
    ("vortex", False, "vortex", "period", 14),
    ("chop", False, "chop", "period", 14),
    ("fisher_transform", False, "fisher_transform", "period", 9),
    ("kst", True, "kst", None, 0),
    ("coppock_curve", True, "coppock_curve", None, 0),
    # --- volatility ---
    ("bollinger_bands", False, "bollinger_bands", "period", 20),
    ("atr", False, "atr", "period", 14),
    ("keltner_channels", False, "keltner_channels", "ema_period", 20),
    ("donchian_channels", False, "donchian_channels", "period", 20),
    ("chandelier_exit", False, "chandelier_exit", "period", 22),
    ("starc_bands", True, "starc_bands", None, 0),
    ("historical_volatility", False, "historical_volatility", "period", 10),
    # --- volume ---
    ("obv", True, "obv", None, 0),
    ("vwma", False, "vwma", "period", 20),
    ("ad", True, "ad", None, 0),
    ("pvt", True, "pvt", None, 0),
)


def _match(key: str) -> tuple[str, str | None, int] | None:
    for name, exact, code, parameter, default in ROUTE_NAMES:
        if key == name if exact else key.startswith(name):
            return code, parameter, default
    return None


def _parse_period(name: str, default: int) -> int:
    parts = name.rsplit("_", 1)
    if len(parts) == 2:
        try:
            return int(parts[1])
        except ValueError:
            pass
    return default


def _gaps(values: list[float]) -> list[float | None]:
    """NaN (too little history) becomes ``null``."""
    return [None if math.isnan(v) else v for v in values]


def _answer(code: str, outputs: dict[str, list[Any]]) -> Any:
    """The core's named outputs in the route's answer shape."""
    if code == "supertrend":
        values, up = outputs["values"], outputs["uptrend"]
        return {
            "up": [v if u and not math.isnan(v) else None for v, u in zip(values, up, strict=True)],
            "down": [v if not u and not math.isnan(v) else None for v, u in zip(values, up, strict=True)],
        }
    if "values" in outputs:
        return _gaps(outputs["values"])
    return {
        role: [bool(v) for v in series] if series and isinstance(series[0], bool) else _gaps(series)
        for role, series in outputs.items()
    }


def _session_anchors(times: list[int]) -> list[bool]:
    """Where a session VWAP restarts: 09:15 IST, or a new day."""
    minutes = [((t + _IST_OFFSET_SECONDS) // 60) % 1440 for t in times]
    return flinttrade_native.session_anchors(minutes)


def _error(message: str) -> tuple[Any, int]:
    return jsonify({"status": "error", "message": message}), 400


@indicators_bp.route("/indicators/compute", methods=["POST"])
def indicators_compute() -> tuple[Any, int]:
    """Compute one or more technical indicators over a OHLCV bar series.

    Request JSON:
        bars (list[dict]): OHLCV bars, each with keys
            ``time`` (int, Unix seconds), ``open``, ``high``, ``low``,
            ``close`` (number), ``volume`` (number, optional), oldest first.
        indicators (list[str]): Indicator names such as ``"ema_20"``,
            ``"macd"``, ``"bollinger_bands_20"``, ``"atr_14"``.

            Names accepting a trailing period suffix (``<name>_<n>``):
            ema, sma, dema, wma, hull, alma, kama, tema, t3, trima,
            mcginley_dynamic, moving_average_envelopes, rsi, williams_r,
            cci, stoch_rsi (suffix sets the RSI period; the stochastic
            window and %K/%D smoothing keep their defaults), mfi, cmf,
            roc, mom, trix, vortex, chop, fisher_transform,
            bollinger_bands, atr, keltner_channels, donchian_channels,
            chandelier_exit, historical_volatility, vwma.

            Fixed-parameter names (exact match, defaults): macd,
            starc_bands, kst, coppock_curve, awesome_oscillator,
            squeeze_momentum, obv, ad, pvt.  vwap (restarting at 09:15
            IST each session), supertrend and parabolic_sar also use
            fixed defaults.

    Returns:
        JSON with ``status`` and ``data`` mapping each indicator name to
        its computed values on success, or ``status`` and ``message``
        on error.  Arrays contain ``null`` for bars with insufficient
        history.  Multi-line indicators (MACD, Bollinger Bands, Keltner
        Channels, Supertrend, Moving Average Envelopes, Donchian
        Channels, Chandelier Exit, STARC Bands, Stochastic RSI, Vortex,
        KST, Fisher Transform, Squeeze Momentum) return a dict of named
        sub-arrays.
    """
    body = request.get_json(silent=True) or {}
    raw_bars = body.get("bars")
    raw_indicators = body.get("indicators")

    if not isinstance(raw_bars, list) or len(raw_bars) == 0:
        return _error("bars must be a non-empty list.")

    if not isinstance(raw_indicators, list) or len(raw_indicators) == 0:
        return _error("indicators must be a non-empty list of strings.")

    if len(raw_bars) > flinttrade_native.CHART_INDICATOR_MAX_BARS:
        return _error(f"Maximum {flinttrade_native.CHART_INDICATOR_MAX_BARS} bars per request.")

    # Read the bars as the chart contract: whole Unix seconds, numeric
    # prices, high and low containing open and close, times ascending.
    try:
        bars_text = flinttrade_native.chart_parse("indicator_bars", json.dumps(raw_bars))
    except (TypeError, ValueError) as exc:
        logger.debug("Invalid bar data in indicators/compute: %s", exc)
        return _error("Invalid bar data. Ensure each bar has numeric open/high/low/close and int time fields.")
    verdict = flinttrade_native.chart_validate("indicator_bars", bars_text)
    if verdict != "ok":
        logger.debug("Bars refused in indicators/compute: %s", verdict)
        return _error(f"Invalid bar series ({verdict}).")
    bars = json.loads(bars_text)

    series: dict[str, Any] = {
        "close": [float(b["close"]) for b in bars],
        "high": [float(b["high"]) for b in bars],
        "low": [float(b["low"]) for b in bars],
        "volume": [float(b.get("volume") or 0) for b in bars],
    }
    anchors = _session_anchors([int(b["time"]) for b in bars])

    result: dict[str, object] = {}

    for ind_name in raw_indicators:
        if not isinstance(ind_name, str):
            result[str(ind_name)] = {"error": "indicator name must be a string"}
            continue

        key = ind_name.lower().strip()
        matched = _match(key)
        if matched is None:
            result[ind_name] = {"error": f"unknown indicator: {ind_name!r}"}
            continue
        code, parameter, default = matched
        params: dict[str, Any] = {} if parameter is None else {parameter: _parse_period(key, default)}
        try:
            outputs = flinttrade_native.indicator(
                code,
                series["close"],
                high=series["high"],
                low=series["low"],
                volume=series["volume"],
                anchors=anchors if code == "vwap" else None,
                **params,
            )
            result[ind_name] = _answer(code, dict(outputs))
        except ValueError as exc:
            # The core refuses with a stable code (too_short, bad_period, ...).
            logger.warning("Indicator %r refused: %s", ind_name, exc)
            result[ind_name] = {"error": "indicator calculation failed"}

    # Write the answer through the chart contract, and check every series
    # covers the request's bars.
    answer_text = flinttrade_native.chart_parse("indicator_response", json.dumps(result))
    pair = f'{{"request":{{"bars":{bars_text},"indicators":[]}},"response":{answer_text}}}'
    verdict = flinttrade_native.chart_validate("indicator_response", pair)
    if verdict != "ok":
        logger.error("Indicator answer broke the chart contract: %s", verdict)
        return jsonify({"status": "error", "message": "indicator calculation failed"}), 500

    return jsonify({"status": "success", "data": json.loads(answer_text)}), 200


# ---------------------------------------------------------------------------
# Pine Script → Python compilation endpoint
# ---------------------------------------------------------------------------

# Banned identifiers that must never appear in Pine-converted code
_PINE_BANNED_NAMES = {
    "exec",
    "eval",
    "compile",
    "__import__",
    "open",
    "os",
    "sys",
    "subprocess",
    "shutil",
    "pathlib",
    "importlib",
    "pickle",
    "globals",
    "locals",
    "getattr",
    "setattr",
    "delattr",
    "__builtins__",
    "__class__",
    "__subclasses__",
}


@indicators_bp.route("/indicators/pine/compile", methods=["POST"])
def pine_compile() -> tuple[Any, int]:
    """Compile Pine Script text to Python indicator code.

    Request JSON:
        code (str): Pine Script source text.

    Returns:
        JSON with ``status`` and ``data`` containing:
        - ``python_code`` (str): Converted Python code.
        - ``imports`` (list[str]): Required indicator imports.
        - ``warnings`` (list[str]): Non-fatal conversion notes.
        - ``unsupported`` (list[str]): Unrecognised Pine functions.
        - ``supported_functions`` (list[str]): All supported function names.

        Or ``status: "error"`` with ``message`` on failure.
    """
    import ast  # noqa: PLC0415

    from flinttrade_indicators.pine_converter import (  # noqa: PLC0415
        PineConverter,
    )

    body = request.get_json(silent=True) or {}
    code = body.get("code")

    if not isinstance(code, str) or not code.strip():
        return jsonify(
            {
                "status": "error",
                "message": "code must be a non-empty string.",
            }
        ), 400

    # Length guard — reject scripts that are unreasonably large
    if len(code) > 50_000:
        return jsonify(
            {
                "status": "error",
                "message": "Script too large. Maximum 50,000 characters.",
            }
        ), 400

    try:
        converter = PineConverter()
        result = converter.convert(code)
    except Exception as exc:  # noqa: BLE001
        logger.warning("Pine converter error: %s", exc)
        return jsonify(
            {
                "status": "error",
                "message": "Conversion failed",
            }
        ), 400

    # AST-based safety validation — ensure the generated Python does not
    # contain dangerous constructs (imports of os/sys, exec, eval, etc.)
    safety_errors: list[str] = []
    try:
        tree = ast.parse(result.python_code)
        for node in ast.walk(tree):
            # Check for banned function calls
            if isinstance(node, ast.Call):
                func = node.func
                if isinstance(func, ast.Name) and func.id in _PINE_BANNED_NAMES:
                    safety_errors.append(f"Unsafe function call: {func.id}()")
                elif isinstance(func, ast.Attribute) and func.attr in _PINE_BANNED_NAMES:
                    safety_errors.append(f"Unsafe method call: .{func.attr}()")
            # Check for banned name references
            if isinstance(node, ast.Name) and node.id in _PINE_BANNED_NAMES:
                safety_errors.append(f"Unsafe identifier: {node.id}")
    except SyntaxError:
        # If the converted code doesn't parse as Python, that's OK —
        # it may contain comments or partial conversions.
        pass

    if safety_errors:
        return jsonify(
            {
                "status": "error",
                "message": "Generated code contains unsafe constructs.",
                "data": {"safety_errors": safety_errors},
            }
        ), 400

    return jsonify(
        {
            "status": "success",
            "data": {
                "python_code": result.python_code,
                "imports": result.imports,
                "warnings": result.warnings,
                "unsupported": result.unsupported,
                "supported_functions": converter.get_supported_functions(),
            },
        }
    ), 200
