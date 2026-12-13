"""flinttrade-core, FlintTrade's Rust core, for the Python backend.

Phase 1 of the migration plan moves FlintTrade's pure logic into the Rust
crate ``flinttrade-core`` and points the Python callers here, one module at a time.
Everything crosses the boundary as codes, strings and plain numbers.
"""

from flinttrade_native._native import (
    CORE_VERSION,
    DATA_LIVE_MAX_AGE_US,
    DATA_MAX_CLOCK_SKEW_US,
    DATA_TICK_MAX_AGE_US,
    codes,
    data_bar_end,
    data_bar_interval_seconds,
    data_bar_max_age_us,
    data_bar_open,
    data_check_age,
    data_check_ascending,
    data_check_bar,
    data_check_bar_ready,
    data_check_live,
    data_check_tick,
    data_codes,
    data_instant_from_epoch,
    data_parse_instant,
    exchange_is_quote_only,
    opposite_side,
)

__all__ = [
    "CORE_VERSION",
    "DATA_LIVE_MAX_AGE_US",
    "DATA_MAX_CLOCK_SKEW_US",
    "DATA_TICK_MAX_AGE_US",
    "codes",
    "data_bar_end",
    "data_bar_interval_seconds",
    "data_bar_max_age_us",
    "data_bar_open",
    "data_check_age",
    "data_check_ascending",
    "data_check_bar",
    "data_check_bar_ready",
    "data_check_live",
    "data_check_tick",
    "data_codes",
    "data_instant_from_epoch",
    "data_parse_instant",
    "exchange_is_quote_only",
    "opposite_side",
]
