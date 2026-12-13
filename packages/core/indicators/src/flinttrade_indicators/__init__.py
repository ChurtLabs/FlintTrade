"""FlintTrade indicators — helpers the Rust core does not cover.

The technical indicators themselves (moving averages, oscillators, bands,
volume studies, pivots and the streaming states) live in the Rust core and
are called through ``flinttrade_native.indicator``, ``pivot_levels`` and the
``*State`` types. This package keeps the rest:

- ``seasonality``: monthly, weekday and day-of-month return statistics
- ``signals``: crossover, crossunder, pivot high/low, exrem, flip, valuewhen
- ``statistics``: linear-regression slope, correlation, beta, variance,
  time-series forecast, rolling median and mode, median bands
- ``pine_converter``: Pine Script to Python source conversion
"""

from __future__ import annotations

# Seasonality
from .seasonality import (
    MonthlyStats,
    WeekdayStats,
    build_seasonality_matrix,
    compute_day_of_month_seasonality,
    compute_monthly_seasonality,
    compute_weekday_seasonality,
)

# Signals
from .signals import (
    crossover,
    crossunder,
    exrem,
    flip,
    pivothigh,
    pivotlow,
    valuewhen,
)

# Statistics
from .statistics import (
    beta,
    correl,
    lrslope,
    median,
    median_bands,
    mode,
    tsf,
    var,
)

__all__ = [
    # Seasonality
    "MonthlyStats",
    "WeekdayStats",
    "build_seasonality_matrix",
    "compute_day_of_month_seasonality",
    "compute_monthly_seasonality",
    "compute_weekday_seasonality",
    # Signals
    "crossover",
    "crossunder",
    "exrem",
    "flip",
    "pivothigh",
    "pivotlow",
    "valuewhen",
    # Statistics
    "beta",
    "correl",
    "lrslope",
    "median",
    "median_bands",
    "mode",
    "tsf",
    "var",
]
