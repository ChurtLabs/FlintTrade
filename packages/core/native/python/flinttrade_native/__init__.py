"""flinttrade-core, FlintTrade's Rust core, for the Python backend.

Phase 1 of the migration plan moves FlintTrade's pure logic into the Rust
crate ``flinttrade-core`` and points the Python callers here, one module at a time.
Everything crosses the boundary as codes, strings and plain numbers.
"""

from flinttrade_native._native import (
    CORE_VERSION,
    classify_symbol,
    codes,
    contract_lot_size,
    exchange_is_quote_only,
    exchange_segment,
    format_expiry,
    format_future_symbol,
    format_option_symbol,
    index_codes,
    last_listed_lot,
    near_month_lot_size,
    normalise_symbol,
    opposite_side,
    parse_canonical_future,
    parse_canonical_option,
    parse_expiry,
    parse_symbol,
    reconcile_contracts,
    resolve_index,
)

__all__ = [
    "CORE_VERSION",
    "classify_symbol",
    "codes",
    "contract_lot_size",
    "exchange_is_quote_only",
    "exchange_segment",
    "format_expiry",
    "format_future_symbol",
    "format_option_symbol",
    "index_codes",
    "last_listed_lot",
    "near_month_lot_size",
    "normalise_symbol",
    "opposite_side",
    "parse_canonical_future",
    "parse_canonical_option",
    "parse_expiry",
    "parse_symbol",
    "reconcile_contracts",
    "resolve_index",
]
