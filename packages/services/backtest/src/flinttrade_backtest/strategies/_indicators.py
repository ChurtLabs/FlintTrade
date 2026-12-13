"""Indicator helpers for backtest strategies, on plain Python lists.

The indicators are FlintTrade's Rust core (``flinttrade_native.indicator``)
with its standard definitions: EMAs seeded with the SMA of their first
``period`` values, Wilder's RSI and ATR, population-deviation Bollinger
Bands, Supertrend on Wilder's ATR. Bars with too little history are NaN
(never 0 or 50), so a comparison with them is false and no signal fires
during warm-up. These functions only convert lists in and out; the one
exception is Ichimoku, whose leading spans and lagging line are displaced
here, at the caller, as the core leaves to its callers.
"""

from __future__ import annotations

import math
from typing import Any

import flinttrade_native

_NAN = math.nan


def _run(
    code: str,
    close: list[float],
    *,
    high: list[float] | None = None,
    low: list[float] | None = None,
    **params: Any,
) -> dict[str, list[Any]] | None:
    """The core's outputs by name, or ``None`` when the series is too short."""
    try:
        return dict(
            flinttrade_native.indicator(
                code,
                [float(v) for v in close],
                high=None if high is None else [float(v) for v in high],
                low=None if low is None else [float(v) for v in low],
                **params,
            )
        )
    except ValueError as exc:
        if exc.args == ("too_short",):
            return None
        raise


def _nans(n: int) -> list[float]:
    return [_NAN] * n


def ema(values: list[float], period: int) -> list[float]:
    """Exponential Moving Average, seeded with the SMA of the first ``period`` values."""
    if not values:
        return []
    out = _run("ema", values, period=period)
    return out["values"] if out else _nans(len(values))


def dema(values: list[float], period: int) -> list[float]:
    """Double Exponential Moving Average."""
    if not values:
        return []
    out = _run("dema", values, period=period)
    return out["values"] if out else _nans(len(values))


def sma(values: list[float], period: int) -> list[float]:
    """Simple Moving Average."""
    if not values:
        return []
    out = _run("sma", values, period=period)
    return out["values"] if out else _nans(len(values))


def rsi(closes: list[float], period: int = 14) -> list[float]:
    """Wilder's Relative Strength Index."""
    if not closes:
        return []
    out = _run("rsi", closes, period=period)
    return out["values"] if out else _nans(len(closes))


def bollinger_bands(
    closes: list[float],
    period: int = 20,
    std_mult: float = 2.0,
) -> tuple[list[float], list[float], list[float]]:
    """Bollinger Bands (population deviation): ``(upper, middle, lower)``."""
    n = len(closes)
    out = _run("bollinger_bands", closes, period=period, std_dev=std_mult) if n else None
    if out is None:
        return _nans(n), _nans(n), _nans(n)
    return out["upper"], out["middle"], out["lower"]


def macd(
    closes: list[float],
    fast: int = 12,
    slow: int = 26,
    signal: int = 9,
) -> tuple[list[float], list[float], list[float]]:
    """MACD: ``(macd_line, signal_line, histogram)``."""
    n = len(closes)
    out = _run("macd", closes, fast=fast, slow=slow, signal=signal) if n else None
    if out is None:
        return _nans(n), _nans(n), _nans(n)
    return out["line"], out["signal"], out["histogram"]


def supertrend(
    highs: list[float],
    lows: list[float],
    closes: list[float],
    period: int = 10,
    multiplier: float = 3.0,
) -> tuple[list[float], list[bool]]:
    """Supertrend on Wilder's ATR: ``(supertrend_values, is_uptrend)``."""
    n = len(closes)
    out = _run("supertrend", closes, high=highs, low=lows, period=period, multiplier=multiplier) if n else None
    if out is None:
        return _nans(n), [True] * n
    return out["values"], [bool(v) for v in out["uptrend"]]


def atr(
    highs: list[float],
    lows: list[float],
    closes: list[float],
    period: int = 14,
) -> list[float]:
    """Wilder's Average True Range."""
    n = len(closes)
    if n == 0:
        return []
    out = _run("atr", closes, high=highs, low=lows, period=period)
    return out["values"] if out else _nans(n)


def laguerre_rsi(closes: list[float], gamma: float = 0.5) -> list[float]:
    """Laguerre RSI, bounded in [0, 1]."""
    if not closes:
        return []
    out = _run("laguerre_rsi", closes, gamma=gamma)
    return out["values"] if out else _nans(len(closes))


def pivot_points(
    highs: list[float],
    lows: list[float],
    closes: list[float],
) -> tuple[float, float, float, float, float]:
    """Standard floor pivots over a window: ``(P, R1, S1, R2, S2)``.

    The window's highest high, lowest low and last close are the bar.
    """
    if not highs or not lows or not closes:
        return 0.0, 0.0, 0.0, 0.0, 0.0
    levels = flinttrade_native.pivot_levels(float(max(highs)), float(min(lows)), float(closes[-1]))
    return levels["pivot"], levels["r1"], levels["s1"], levels["r2"], levels["s2"]


def heikin_ashi(
    opens: list[float],
    highs: list[float],
    lows: list[float],
    closes: list[float],
) -> tuple[list[float], list[float], list[float], list[float]]:
    """Heikin-Ashi candle conversion.

    Transforms standard OHLCV candles into Heikin-Ashi candles which
    smooth price action and make trends easier to identify.

        HA_close = (O + H + L + C) / 4
        HA_open  = (prev_HA_open + prev_HA_close) / 2   (seed: (O[0] + C[0]) / 2)
        HA_high  = max(H, HA_open, HA_close)
        HA_low   = min(L, HA_open, HA_close)

    Args:
        opens: Open prices.
        highs: High prices.
        lows: Low prices.
        closes: Close prices.

    Returns:
        Tuple of (ha_opens, ha_highs, ha_lows, ha_closes) lists.
    """
    n = len(closes)
    if n == 0:
        return [], [], [], []

    ha_opens: list[float] = [0.0] * n
    ha_highs: list[float] = [0.0] * n
    ha_lows: list[float] = [0.0] * n
    ha_closes: list[float] = [0.0] * n

    # Seed first bar
    ha_closes[0] = (opens[0] + highs[0] + lows[0] + closes[0]) / 4
    ha_opens[0] = (opens[0] + closes[0]) / 2
    ha_highs[0] = max(highs[0], ha_opens[0], ha_closes[0])
    ha_lows[0] = min(lows[0], ha_opens[0], ha_closes[0])

    for i in range(1, n):
        ha_closes[i] = (opens[i] + highs[i] + lows[i] + closes[i]) / 4
        ha_opens[i] = (ha_opens[i - 1] + ha_closes[i - 1]) / 2
        ha_highs[i] = max(highs[i], ha_opens[i], ha_closes[i])
        ha_lows[i] = min(lows[i], ha_opens[i], ha_closes[i])

    return ha_opens, ha_highs, ha_lows, ha_closes


def donchian_channel(
    highs: list[float],
    lows: list[float],
    period: int = 20,
) -> tuple[list[float], list[float], list[float]]:
    """Donchian Channel: ``(upper, middle, lower)`` over ``period`` bars."""
    n = len(highs)
    out = _run("donchian_channels", [0.0] * n, high=highs, low=lows, period=period) if n else None
    if out is None:
        return _nans(n), _nans(n), _nans(n)
    return out["upper"], out["middle"], out["lower"]


def ichimoku(
    highs: list[float],
    lows: list[float],
    closes: list[float],
    tenkan_period: int = 9,
    kijun_period: int = 26,
    senkou_b_period: int = 52,
    displacement: int = 26,
) -> tuple[list[float], list[float], list[float], list[float], list[float]]:
    """Ichimoku Kinko Hyo, aligned to the current bar.

    Returns ``(tenkan, kijun, senkou_a, senkou_b, chikou)``: the leading
    spans as they stand at each bar (computed ``displacement`` bars earlier)
    and the lagging line as the close ``displacement`` bars earlier. NaN
    before each line has its history.
    """
    n = len(closes)
    shift = max(displacement, 0)
    out = (
        _run(
            "ichimoku",
            closes,
            high=highs,
            low=lows,
            conversion_period=tenkan_period,
            base_period=kijun_period,
            span_b_period=senkou_b_period,
            displacement=displacement,
        )
        if n
        else None
    )
    if out is None:
        return _nans(n), _nans(n), _nans(n), _nans(n), _nans(n)

    def forward(values: list[float]) -> list[float]:
        return (_nans(shift) + list(values))[:n]

    chikou = forward([float(c) for c in closes])
    return out["tenkan"], out["kijun"], forward(out["senkou_a"]), forward(out["senkou_b"]), chikou


__all__ = [
    "atr",
    "bollinger_bands",
    "dema",
    "donchian_channel",
    "ema",
    "heikin_ashi",
    "ichimoku",
    "laguerre_rsi",
    "macd",
    "pivot_points",
    "rsi",
    "sma",
    "supertrend",
]
