"""Shared acceptance limits for recorded market ticks."""

import flinttrade_native

# native broker and the local host can differ briefly around NTP corrections.
# The limit is the market-data filters' (flinttrade_native).
MAX_SOURCE_CLOCK_SKEW_SECONDS = flinttrade_native.DATA_MAX_CLOCK_SKEW_US / 1_000_000
