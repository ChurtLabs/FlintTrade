"""Series validation shared by the statistics and signal helpers."""

from __future__ import annotations

import numpy as np
from numpy.typing import NDArray


def validate_series(data: NDArray[np.float64], min_length: int = 1) -> None:
    """Validate a numeric input series.

    Args:
        data: Input array to validate.
        min_length: Minimum number of elements required.

    Raises:
        TypeError: If data is not a numpy ndarray.
        ValueError: If the series is shorter than min_length.
    """
    if not isinstance(data, np.ndarray):
        raise TypeError(f"Expected numpy array, got {type(data).__name__}")
    if len(data) < min_length:
        raise ValueError(f"Series length {len(data)} < minimum required {min_length}")
