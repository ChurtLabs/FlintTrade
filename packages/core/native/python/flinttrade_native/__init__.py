"""flinttrade-core, FlintTrade's Rust core, for the Python backend.

Phase 1 of the migration plan moves FlintTrade's pure logic into the Rust
crate ``flinttrade-core`` and points the Python callers here, one module at a time.
Everything crosses the boundary as codes, strings and plain numbers.
"""

from flinttrade_native._native import (
    CORE_VERSION,
    SessionCalendar,
    codes,
    exchange_is_quote_only,
    opposite_side,
    session_authoritative_expiry,
    session_cash_auction_order_entry,
    session_contract_close,
    session_decision,
    session_deploy_frozen,
    session_fo_state,
    session_market_hours,
    session_muhurat_amo_note,
    session_muhurat_equity_phase,
    session_muhurat_funds_note,
    session_nse_cash_phase,
    session_special,
    session_standard_hours,
    session_upcoming,
)

__all__ = [
    "CORE_VERSION",
    "SessionCalendar",
    "codes",
    "exchange_is_quote_only",
    "opposite_side",
    "session_authoritative_expiry",
    "session_cash_auction_order_entry",
    "session_contract_close",
    "session_decision",
    "session_deploy_frozen",
    "session_fo_state",
    "session_market_hours",
    "session_muhurat_amo_note",
    "session_muhurat_equity_phase",
    "session_muhurat_funds_note",
    "session_nse_cash_phase",
    "session_special",
    "session_standard_hours",
    "session_upcoming",
]
