"""Tests for the series validation helper the statistics and signal helpers use."""

from __future__ import annotations

import numpy as np
import pytest

from flinttrade_indicators.utils import validate_series


class TestValidateSeries:
    def test_rejects_list(self):
        with pytest.raises(TypeError):
            validate_series([1.0, 2.0, 3.0], min_length=1)  # type: ignore[arg-type]

    def test_rejects_short_array(self):
        with pytest.raises(ValueError):
            validate_series(np.array([1.0], dtype=np.float64), min_length=5)

    def test_passes_for_valid_array(self):
        validate_series(np.array([1.0, 2.0, 3.0], dtype=np.float64), min_length=3)
