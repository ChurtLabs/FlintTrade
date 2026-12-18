"""Historify Watchlist: auto-download OHLCV data for tracked symbols.

Maintains a persistent list of (symbol, exchange, interval) items
in SQLite.  The scheduler calls :meth:`DownloadWatchlist.get_enabled`
and downloads OHLCV data for each item via the
:class:`~flinttrade_historical.downloader.HistoricalDownloader`.

The database (``watchlist.db``) is opened and written by the Rust store
(``flinttrade_store::watchlist`` through ``flinttrade_native.WatchlistStore``)
with the same table, statements and pragmas as before.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass
from pathlib import Path

import flinttrade_native as native

logger = logging.getLogger("flinttrade.historical.watchlist")


@dataclass
class WatchlistItem:
    """A single entry in the download watchlist."""

    symbol: str
    exchange: str
    interval: str = "1d"
    enabled: bool = True


class DownloadWatchlist:
    """Persistent watchlist for scheduled OHLCV downloads.

    Stores items in an SQLite database so they survive restarts.
    The download trigger (``/v1/historify/download``) iterates
    only over enabled items.

    Args:
        db_path: Path to the SQLite database file.  The parent directory
                 is created if it does not exist.

    Example::

        from flinttrade_core.workspace import workspace_dir

        wl = DownloadWatchlist(workspace_dir() / "watchlist.db")
        wl.add("NIFTY", "NSE_INDEX", "1d")
        wl.add("RELIANCE", "NSE", "15m")
        enabled = wl.get_enabled()
    """

    def __init__(self, db_path: Path) -> None:
        self._db_path = db_path
        self._store = native.WatchlistStore(db_path)
        logger.info("DownloadWatchlist: SQLite at %s", db_path)

    # ------------------------------------------------------------------
    # CRUD
    # ------------------------------------------------------------------

    def add(
        self,
        symbol: str,
        exchange: str,
        interval: str = "1d",
    ) -> WatchlistItem:
        """Add a symbol to the watchlist (or update interval if it exists).

        Args:
            symbol: Instrument symbol, e.g. ``"RELIANCE"``.
            exchange: Exchange code, e.g. ``"NSE"``.
            interval: OHLCV interval, e.g. ``"1d"``, ``"15m"``.

        Returns:
            The created or updated :class:`WatchlistItem`.
        """
        stored_symbol, stored_exchange = self._store.add(symbol, exchange, interval)
        item = WatchlistItem(symbol=stored_symbol, exchange=stored_exchange, interval=interval, enabled=True)
        logger.info("Watchlist: added %s/%s interval=%s", symbol, exchange, interval)
        return item

    def remove(self, symbol: str, exchange: str) -> None:
        """Remove a symbol from the watchlist.

        Args:
            symbol: Instrument symbol.
            exchange: Exchange code.
        """
        self._store.remove(symbol, exchange)
        logger.info("Watchlist: removed %s/%s", symbol, exchange)

    def list_items(self) -> list[WatchlistItem]:
        """Return all watchlist items (enabled and disabled).

        Returns:
            List of :class:`WatchlistItem` in insertion order.
        """
        return [
            WatchlistItem(symbol=symbol, exchange=exchange, interval=interval, enabled=enabled)
            for symbol, exchange, interval, enabled in self._store.list_items()
        ]

    def toggle(self, symbol: str, exchange: str, enabled: bool) -> None:
        """Enable or disable a watchlist item.

        Args:
            symbol: Instrument symbol.
            exchange: Exchange code.
            enabled: ``True`` to enable, ``False`` to disable.
        """
        self._store.toggle(symbol, exchange, enabled)
        state = "enabled" if enabled else "disabled"
        logger.info("Watchlist: %s %s/%s", state, symbol, exchange)

    def get_enabled(self) -> list[WatchlistItem]:
        """Return only the enabled watchlist items.

        Returns:
            List of :class:`WatchlistItem` with ``enabled=True``.
        """
        return [
            WatchlistItem(symbol=symbol, exchange=exchange, interval=interval, enabled=True)
            for symbol, exchange, interval, _ in self._store.enabled_items()
        ]

    def close(self) -> None:
        """Close the SQLite connection."""
        try:
            self._store.close()
        except Exception:
            pass
