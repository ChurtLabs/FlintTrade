"""Dynamic lot size resolver for F&O instruments.

Fetches authoritative lot sizes from the broker ``instruments`` endpoint
and caches them for 24 hours.  Falls back to a built-in table of common lot
sizes when the live fetch is unavailable.

Nifty, Bank Nifty, and Sensex multipliers are not written in this table.
They are read from the cached broker instrument master (Dhan ``SEM_LOT_UNITS``
and Kotak Neo ``lLotSize``). Other underlyings stay in the built-in table
until that master carries a row for them.

Usage::

    resolver = LotSizeResolver(client)
    lot = await resolver.get_lot_size("NIFTY", "NFO")   # master, or live value
    lot = await resolver.get_lot_size("UNKNOWN", "NFO")  # None (unknown)

    # Or use the convenience module-level function (uses shared instance):
    lot = get_lot_size_sync("BANKNIFTY", "NFO")  # synchronous fallback only
"""

from __future__ import annotations

import inspect
import logging
import math
import time
from typing import TYPE_CHECKING, Any, NamedTuple

import flinttrade_native._native as native

from flinttrade_core.instrument_lots import (
    lot_size_from_master,
    lot_unknown_message as lot_size_unknown_message,  # noqa: F401
    missing_lot_refusal,  # noqa: F401
)

if TYPE_CHECKING:
    from flinttrade_core.broker_client import BrokerClient

logger = logging.getLogger("flinttrade.screener.lot_sizes")

# Index names whose contract multiplier comes only from the instrument master.
_MASTER_UNDERLYINGS: tuple[str, ...] = ("NIFTY", "BANKNIFTY", "SENSEX")

# ---------------------------------------------------------------------------
# Built-in fallback table
# ---------------------------------------------------------------------------

# The built-in fallback: the only lot table. The option chain, Greeks and
# analysis routes all read it. Its rows (index derivatives other than Nifty,
# Bank Nifty and Sensex, BSE derivatives, currency and MCX contracts) are
# embedded in the Rust core (``crates/core/data/orders/lot_sizes.json``) and
# read through ``flinttrade_native``.
#
# Nifty, Bank Nifty, and Sensex are filled below from the instrument master.
FALLBACK_LOT_SIZES: dict[str, int] = dict(native.lot_sizes())

for _underlying in _MASTER_UNDERLYINGS:
    _master_lot = lot_size_from_master(_underlying)
    if _master_lot is not None:
        FALLBACK_LOT_SIZES[_underlying] = _master_lot

# Cache TTL — lot sizes change infrequently; 24 hours is safe
_CACHE_TTL_SECONDS: int = 86_400  # 24 hours
_MAX_LIVE_LOT_SIZE: int = 1_000_000


def _authoritative_live_lot_size(value: Any) -> int | None:
    """Return a bounded whole contract multiplier without numeric truncation."""
    if value is None or isinstance(value, bool):
        return None
    try:
        number = float(value)
    except (TypeError, ValueError, OverflowError):
        return None
    if not math.isfinite(number) or number <= 0 or number > _MAX_LIVE_LOT_SIZE or not number.is_integer():
        return None
    return int(number)


class LotResolution(NamedTuple):
    """Outcome of a lot-size lookup, carrying provenance.

    Attributes:
        lot_size: Resolved lot size, or ``None`` when the symbol is unknown.
        source: Where the value came from — ``"live"`` (broker symbol master
            via the broker ``instruments`` endpoint, possibly cache-served
            within TTL), ``"fallback"`` (the built-in table), or
            ``"default"`` (unknown symbol, no lot size).
            Consumers that size real orders must treat anything other than
            ``"live"`` as unverified.
    """

    lot_size: int | None
    source: str


def get_lot_size_sync(symbol: str, exchange: str = "") -> int | None:  # noqa: ARG001
    """Return the lot size for a symbol using the built-in fallback table only.

    This synchronous function never makes a network call.  Use
    ``LotSizeResolver.get_lot_size`` for the live-fetch variant.

    Args:
        symbol: Underlying or instrument symbol, e.g. ``"NIFTY"``.
        exchange: Exchange code (unused in sync fallback; reserved for future
            exchange-specific overrides).

    Returns:
        Lot size as an integer, or ``None`` for unknown symbols.
    """
    return FALLBACK_LOT_SIZES.get(symbol.upper().strip())


# ---------------------------------------------------------------------------
# LotSizeResolver — live fetch with 24-hour cache
# ---------------------------------------------------------------------------


class LotSizeResolver:
    """Fetch and cache lot sizes from the broker ``instruments`` endpoint.

    The resolver keeps an in-process cache keyed by ``(symbol, exchange)``
    with a configurable TTL (default 24 hours).  On cache miss it queries
    broker; on network failure it falls back to the built-in table.

    Args:
        client: An ``BrokerClient`` instance used for API calls.
        cache_ttl: Cache lifetime in seconds (default 86400 = 24 hours).

    Usage::

        resolver = LotSizeResolver(client)
        lot = resolver.get_lot_size("NIFTY", "NFO")
    """

    def __init__(
        self,
        client: BrokerClient,
        cache_ttl: int = _CACHE_TTL_SECONDS,
    ) -> None:
        self._client = client
        self._cache_ttl = cache_ttl
        # Cache entries: (symbol_upper, exchange_upper) -> (lot_size, fetched_at, source)
        self._cache: dict[tuple[str, str], tuple[int | None, float, str]] = {}

    def _is_fresh(self, key: tuple[str, str]) -> bool:
        """Return True if the cache entry for *key* is still within TTL."""
        entry = self._cache.get(key)
        if entry is None:
            return False
        fetched_at = entry[1]
        return (time.monotonic() - fetched_at) < self._cache_ttl

    def _fetch_from_broker(self, exchange: str) -> dict[str, int]:
        """Fetch all lot sizes for an exchange from broker instruments endpoint.

        Returns a mapping of ``{symbol_upper: lot_size}`` or an empty dict on
        failure.

        Args:
            exchange: Exchange code, e.g. ``"NFO"``.

        Returns:
            Dict of symbol → lot size.  Empty on any error.
        """
        try:
            # broker /api/v1/instruments returns a successful response
            # envelope whose data rows identify their exchange explicitly.
            raw: Any = self._client.instruments(exchange=exchange)
            if inspect.iscoroutine(raw):
                # Drive the coroutine on the client's OWNER loop — ad-hoc
                # asyncio.run() poisons the pooled httpx connections.
                from flinttrade_core.broker_client import client_call_sync  # noqa: PLC0415

                raw = client_call_sync(self._client, raw)
            if (
                not isinstance(raw, dict)
                or not isinstance(raw.get("status"), str)
                or raw["status"].strip().lower() != "success"
            ):
                return {}
            instruments = raw.get("data")
            if not isinstance(instruments, list):
                return {}
            result: dict[str, int] = {}
            for inst in instruments:
                if not isinstance(inst, dict):
                    return {}
                raw_symbol = inst.get("symbol")
                raw_exchange = inst.get("exchange")
                if not isinstance(raw_symbol, str) or not (sym := raw_symbol.upper().strip()):
                    return {}
                if not isinstance(raw_exchange, str) or raw_exchange.upper().strip() != exchange:
                    return {}
                raw_lot = next(
                    (inst[key] for key in ("lot_size", "lotsize", "lot") if key in inst),
                    None,
                )
                lot = _authoritative_live_lot_size(raw_lot)
                if lot is None:
                    continue
                if sym in result and result[sym] != lot:
                    return {}
                result[sym] = lot
            logger.debug(
                "Fetched %d lot sizes for exchange %s from broker",
                len(result),
                exchange,
            )
            return result
        except Exception as exc:  # noqa: BLE001
            logger.warning(
                "Failed to fetch instruments from broker for exchange %s: %s",
                exchange,
                exc,
            )
            return {}

    def resolve(self, symbol: str, exchange: str) -> LotResolution:
        """Resolve the lot size for a symbol, reporting where it came from.

        Lookup order:
        1. In-process cache (if within TTL) — keeps the source it was
           cached with.
        2. Live fetch from broker ``/api/v1/instruments`` for the exchange
           (``source="live"``).
        3. Built-in fallback table (``source="fallback"``).
        4. ``None`` for unknown symbols (``source="default"``).

        Args:
            symbol: Underlying or contract symbol, e.g. ``"NIFTY"``.
            exchange: Exchange code, e.g. ``"NFO"``, ``"MCX"``.

        Returns:
            A :class:`LotResolution`: lot size, or ``None``, plus source.
        """
        sym_key = symbol.upper().strip()
        exc_key = exchange.upper().strip()
        cache_key = (sym_key, exc_key)

        if self._is_fresh(cache_key):
            lot, _, source = self._cache[cache_key]
            return LotResolution(lot, source)

        # Fetch the full instrument list for this exchange and populate cache
        live_data = self._fetch_from_broker(exc_key)
        now = time.monotonic()
        for fetched_sym, lot in live_data.items():
            self._cache[(fetched_sym, exc_key)] = (lot, now, "live")

        if cache_key in self._cache:
            lot, _, source = self._cache[cache_key]
            return LotResolution(lot, source)

        # Fall back to the built-in table. An unknown symbol has no lot size.
        table_lot = FALLBACK_LOT_SIZES.get(sym_key)
        source = "fallback" if table_lot is not None else "default"
        # Cache the result with the same TTL to avoid repeated fetches
        self._cache[cache_key] = (table_lot, now, source)
        return LotResolution(table_lot, source)

    def get_lot_size(self, symbol: str, exchange: str) -> int | None:
        """Return the lot size for a symbol, fetching live data if needed.

        Thin wrapper over :meth:`resolve` for callers that only need the
        number. Order-sizing callers should prefer :meth:`resolve` and treat
        any source other than ``"live"`` as unverified.

        Args:
            symbol: Underlying symbol, e.g. ``"NIFTY"`` or ``"BANKNIFTY"``.
            exchange: Exchange code, e.g. ``"NFO"``, ``"MCX"``.

        Returns:
            Lot size as an integer, or ``None`` for unknown symbols.
        """
        return self.resolve(symbol, exchange).lot_size

    def invalidate(self, symbol: str | None = None, exchange: str | None = None) -> None:
        """Invalidate cache entries.

        Args:
            symbol: If provided, only invalidate entries for this symbol.
            exchange: If provided, only invalidate entries for this exchange.
            When both are None, the entire cache is cleared.
        """
        if symbol is None and exchange is None:
            self._cache.clear()
            return
        keys_to_remove = [
            k for k in self._cache
            if (symbol is None or k[0] == symbol.upper().strip())
            and (exchange is None or k[1] == exchange.upper().strip())
        ]
        for k in keys_to_remove:
            del self._cache[k]

    @property
    def cache_size(self) -> int:
        """Return the number of entries currently in the cache."""
        return len(self._cache)
