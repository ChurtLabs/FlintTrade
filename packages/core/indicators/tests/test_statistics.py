"""Tests for the statistics helpers (LRSLOPE, CORREL, BETA, VAR, TSF, MEDIAN,
MODE, median bands).

Moved here from the Wave 54 indicator tests when the indicator modules moved
to the Rust core.
"""

from __future__ import annotations

import numpy as np
import pytest
from numpy.testing import assert_array_almost_equal


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _arange(n: int, start: float = 1.0, step: float = 1.0) -> np.ndarray:
    return np.arange(start, start + n * step, step, dtype=np.float64)


def _flat(n: int, value: float = 100.0) -> np.ndarray:
    return np.full(n, value, dtype=np.float64)


def _sine(n: int, amplitude: float = 10.0, base: float = 100.0) -> np.ndarray:
    t = np.linspace(0, 4 * np.pi, n)
    return (base + amplitude * np.sin(t)).astype(np.float64)


class TestLRSlope:
    def test_shape(self):
        from flinttrade_indicators.statistics import lrslope

        close = _arange(40)
        result = lrslope(close, period=14)
        assert result.shape == (40,)

    def test_nan_warmup(self):
        from flinttrade_indicators.statistics import lrslope

        close = _arange(40)
        result = lrslope(close, period=14)
        assert np.all(np.isnan(result[:13]))

    def test_linear_series_slope_equals_step(self):
        from flinttrade_indicators.statistics import lrslope

        close = _arange(30, step=2.0)
        result = lrslope(close, period=5)
        valid = result[~np.isnan(result)]
        # Slope of y = 2x should be 2.0
        assert_array_almost_equal(valid, np.full(len(valid), 2.0), decimal=5)

    def test_period_less_than_2_raises(self):
        from flinttrade_indicators.statistics import lrslope

        with pytest.raises(ValueError):
            lrslope(_arange(20), period=1)


# ---------------------------------------------------------------------------
# Statistics — CORREL
# ---------------------------------------------------------------------------


class TestCORREL:
    def test_shape(self):
        from flinttrade_indicators.statistics import correl

        a = _arange(40)
        b = _arange(40, start=2.0)
        result = correl(a, b, period=10)
        assert result.shape == (40,)

    def test_identical_series_returns_one(self):
        from flinttrade_indicators.statistics import correl

        close = _arange(40)
        result = correl(close, close, period=10)
        valid = result[~np.isnan(result)]
        assert_array_almost_equal(valid, np.ones(len(valid)), decimal=6)

    def test_anti_correlated_returns_minus_one(self):
        from flinttrade_indicators.statistics import correl

        close = _arange(40)
        anti = -close
        result = correl(close, anti, period=10)
        valid = result[~np.isnan(result)]
        assert_array_almost_equal(valid, -np.ones(len(valid)), decimal=6)

    def test_length_mismatch_raises(self):
        from flinttrade_indicators.statistics import correl

        with pytest.raises(ValueError):
            correl(_arange(20), _arange(30), period=5)


# ---------------------------------------------------------------------------
# Statistics — BETA
# ---------------------------------------------------------------------------


class TestBETA:
    def test_shape(self):
        from flinttrade_indicators.statistics import beta

        asset = _arange(50, start=50.0)
        bench = _arange(50, start=40.0)
        result = beta(asset, bench, period=20)
        assert result.shape == (50,)

    def test_nan_warmup(self):
        from flinttrade_indicators.statistics import beta

        asset = _arange(50, start=50.0)
        bench = _arange(50, start=40.0)
        result = beta(asset, bench, period=20)
        assert np.all(np.isnan(result[:20]))

    def test_non_positive_raises(self):
        from flinttrade_indicators.statistics import beta

        asset = np.array([-1.0] + [50.0] * 29, dtype=np.float64)
        bench = _arange(30, start=50.0)
        with pytest.raises(ValueError):
            beta(asset, bench, period=10)


# ---------------------------------------------------------------------------
# Statistics — VAR
# ---------------------------------------------------------------------------


class TestVAR:
    def test_shape(self):
        from flinttrade_indicators.statistics import var

        close = _sine(40)
        result = var(close, period=10)
        assert result.shape == (40,)

    def test_constant_series_zero_variance(self):
        from flinttrade_indicators.statistics import var

        close = _flat(30, 100.0)
        result = var(close, period=5)
        valid = result[~np.isnan(result)]
        assert_array_almost_equal(valid, np.zeros(len(valid)), decimal=8)

    def test_invalid_ddof_raises(self):
        from flinttrade_indicators.statistics import var

        with pytest.raises(ValueError):
            var(_arange(20), ddof=2)


# ---------------------------------------------------------------------------
# Statistics — TSF
# ---------------------------------------------------------------------------


class TestTSF:
    def test_shape(self):
        from flinttrade_indicators.statistics import tsf

        close = _arange(40)
        result = tsf(close, period=14)
        assert result.shape == (40,)

    def test_nan_warmup(self):
        from flinttrade_indicators.statistics import tsf

        close = _arange(40)
        result = tsf(close, period=14)
        assert np.all(np.isnan(result[:13]))

    def test_linear_series_forecasts_next_bar(self):
        from flinttrade_indicators.statistics import tsf

        # close = [1, 2, 3, ..., 30] with step 1
        close = _arange(30)
        result = tsf(close, period=5)
        # At bar 4 (index 4), window = [1,2,3,4,5], TSF forecasts bar 5 = 6.0
        assert result[4] == pytest.approx(6.0, abs=1e-5)


# ---------------------------------------------------------------------------
# Statistics — MEDIAN
# ---------------------------------------------------------------------------


class TestMEDIAN:
    def test_shape(self):
        from flinttrade_indicators.statistics import median

        close = _arange(30)
        result = median(close, period=5)
        assert result.shape == (30,)

    def test_known_value(self):
        from flinttrade_indicators.statistics import median

        close = np.array([1.0, 3.0, 2.0, 5.0, 4.0], dtype=np.float64)
        result = median(close, period=3)
        # Window [1,3,2] → median 2; [3,2,5] → median 3; [2,5,4] → median 4
        assert result[2] == pytest.approx(2.0)
        assert result[3] == pytest.approx(3.0)
        assert result[4] == pytest.approx(4.0)

    def test_nan_warmup(self):
        from flinttrade_indicators.statistics import median

        close = _arange(20)
        result = median(close, period=5)
        assert np.all(np.isnan(result[:4]))


# ---------------------------------------------------------------------------
# Statistics — MODE
# ---------------------------------------------------------------------------


class TestMODE:
    def test_shape(self):
        from flinttrade_indicators.statistics import mode

        close = _arange(30)
        result = mode(close, period=10)
        assert result.shape == (30,)

    def test_constant_series_returns_constant(self):
        from flinttrade_indicators.statistics import mode

        close = _flat(20, 55.0)
        result = mode(close, period=5)
        valid = result[~np.isnan(result)]
        assert_array_almost_equal(valid, np.full(len(valid), 55.0))

    def test_invalid_bins_raises(self):
        from flinttrade_indicators.statistics import mode

        with pytest.raises(ValueError):
            mode(_arange(20), bins=1)


# ---------------------------------------------------------------------------
# Statistics — MedianBands
# ---------------------------------------------------------------------------


class TestMedianBands:
    def test_shapes(self):
        from flinttrade_indicators.statistics import median_bands

        close = _sine(60)
        upper, mid, lower = median_bands(close, period=20)
        assert upper.shape == mid.shape == lower.shape == (60,)

    def test_nan_warmup(self):
        from flinttrade_indicators.statistics import median_bands

        close = _sine(60)
        upper, mid, lower = median_bands(close, period=20)
        assert np.all(np.isnan(upper[:19]))

    def test_upper_greater_than_lower(self):
        from flinttrade_indicators.statistics import median_bands

        close = _sine(60)
        upper, _, lower = median_bands(close, period=20)
        valid = ~np.isnan(upper) & ~np.isnan(lower)
        # For a volatile series, upper >= lower (equal when MAD = 0)
        assert np.all(upper[valid] >= lower[valid])

    def test_invalid_multiplier_raises(self):
        from flinttrade_indicators.statistics import median_bands

        with pytest.raises(ValueError):
            median_bands(_arange(30), multiplier=0.0)
