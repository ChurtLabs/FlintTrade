"""flinttrade-core, FlintTrade's Rust core, for the Python backend.

Phase 1 of the migration plan moves FlintTrade's pure logic into the Rust
crate ``flinttrade-core`` and points the Python callers here, one module at a time.
Everything crosses the boundary as codes, strings and plain numbers.
"""

from flinttrade_native._native import (
    CORE_VERSION,
    AtrState,
    BollingerState,
    EmaState,
    MacdState,
    RsiState,
    SmaState,
    VwapState,
    codes,
    exchange_is_quote_only,
    indicator,
    indicator_codes,
    opposite_side,
    pivot_levels,
    session_anchors,
)

__all__ = [
    "CORE_VERSION",
    "AtrState",
    "BollingerState",
    "EmaState",
    "MacdState",
    "RsiState",
    "SmaState",
    "VwapState",
    "codes",
    "exchange_is_quote_only",
    "indicator",
    "indicator_codes",
    "opposite_side",
    "pivot_levels",
    "session_anchors",
]
