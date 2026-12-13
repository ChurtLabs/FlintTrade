"""flinttrade-core, FlintTrade's Rust core, for the Python backend.

Phase 1 of the migration plan moves FlintTrade's pure logic into the Rust
crate ``flinttrade-core`` and points the Python callers here, one module at a time.
Everything crosses the boundary as codes, strings and plain numbers.
"""

from flinttrade_native._native import (
    CHART_DRAWINGS_VERSION,
    CHART_INDICATOR_MAX_BARS,
    CORE_VERSION,
    chart_codes,
    chart_default_style,
    chart_normalise_drawings,
    chart_oi_overlay_bar,
    chart_parse,
    chart_validate,
    codes,
    exchange_is_quote_only,
    link_channel_rgb,
    link_instrument_context,
    link_instrument_from_context,
    link_intent_target,
    link_membership,
    link_parse,
    opposite_side,
)

__all__ = [
    "CHART_DRAWINGS_VERSION",
    "CHART_INDICATOR_MAX_BARS",
    "CORE_VERSION",
    "chart_codes",
    "chart_default_style",
    "chart_normalise_drawings",
    "chart_oi_overlay_bar",
    "chart_parse",
    "chart_validate",
    "codes",
    "exchange_is_quote_only",
    "link_channel_rgb",
    "link_instrument_context",
    "link_instrument_from_context",
    "link_intent_target",
    "link_membership",
    "link_parse",
    "opposite_side",
]
