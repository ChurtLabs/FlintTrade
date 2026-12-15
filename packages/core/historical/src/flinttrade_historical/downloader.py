"""Synchronous helpers for chunking and combining provider-supplied OHLCV history.

The retained BrokerClient facade refuses history reads until the native read
cutover; it provides no working broker download path today. Exchange and interval
support depend on the supplied provider. Recognised storage labels do not grant
provider support. Independent free-data downloads live in free_data.py.
"""

from __future__ import annotations

import asyncio
import inspect
import logging
from dataclasses import dataclass, field
from datetime import date
from typing import Any

import flinttrade_native

from flinttrade_core.broker_client import BrokerClient
from flinttrade_core.models import OHLCV

logger = logging.getLogger("flinttrade.historical.downloader")

# Most brokers allow ~30 days of intraday data per API call
_DEFAULT_CHUNK_DAYS_INTRADAY = 30
_DEFAULT_CHUNK_DAYS_DAILY = 365

# Recognised storage exchange labels. Actual download support is determined
# by the selected provider and its instrument catalogue.
SUPPORTED_EXCHANGES = {
    "NSE",
    "BSE",
    "NFO",
    "BFO",
    "CDS",
    "BCD",
    "MCX",
    "NCDEX",
    "NCO",
    "NSE_INDEX",
    "BSE_INDEX",
    "MCX_INDEX",
    "GLOBAL_INDEX",
}

@dataclass
class DownloadResult:
    """Result of a download operation."""

    symbol: str
    exchange: str
    interval: str
    start_date: str
    end_date: str
    bars: list[OHLCV] = field(default_factory=list)
    chunks_fetched: int = 0
    errors: list[str] = field(default_factory=list)

    @property
    def total_bars(self) -> int:
        return len(self.bars)

    @property
    def success(self) -> bool:
        return self.total_bars > 0


def compute_date_chunks(
    start: date,
    end: date,
    chunk_days: int,
) -> list[tuple[date, date]]:
    """Split a date range into chunks of at most chunk_days.

    Returns list of (chunk_start, chunk_end) tuples. flinttrade-core plans
    them; ``chunk_days`` under 1 raises ``ValueError``.
    """
    return _dates(flinttrade_native.history_date_chunks(start.isoformat(), end.isoformat(), chunk_days))


def plan_download(
    interval: str,
    start_date: str,
    end_date: str,
    chunk_days_intraday: int = _DEFAULT_CHUNK_DAYS_INTRADAY,
    chunk_days_daily: int = _DEFAULT_CHUNK_DAYS_DAILY,
) -> tuple[str, list[tuple[date, date]] | None]:
    """The interval a download sends and its date chunks.

    The interval is canonical (``1d`` is ``D``); intraday intervals use
    ``chunk_days_intraday`` days a chunk and the rest ``chunk_days_daily``.
    The chunks are ``None`` when ``start_date`` is after ``end_date``.
    """
    start = date.fromisoformat(start_date)
    end = date.fromisoformat(end_date)
    canonical, chunks = flinttrade_native.history_download_plan(
        interval, start.isoformat(), end.isoformat(), chunk_days_intraday, chunk_days_daily
    )
    return canonical, None if chunks is None else _dates(chunks)


def combine_chunks(bars: list[OHLCV]) -> list[OHLCV]:
    """Chunk results without repeats, by timestamp.

    Overlapping chunks may return the same bar: the first one fetched for a
    timestamp stays.
    """
    positions = flinttrade_native.history_combine([bar.timestamp for bar in bars])
    return [bars[position] for position in positions]


def _dates(chunks: list[tuple[str, str]]) -> list[tuple[date, date]]:
    return [(date.fromisoformat(first), date.fromisoformat(last)) for first, last in chunks]


def resolve_maybe_awaitable(value: Any, *, caller: str) -> Any:
    """Resolve an awaitable from sync historical helpers when no loop is active."""
    if not inspect.isawaitable(value):
        return value
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return asyncio.run(value)
    raise RuntimeError(f"{caller} cannot resolve async client calls inside a running event loop")


class HistoricalDownloader:
    """Downloads historical OHLCV data via native broker with automatic date chunking.

    Usage::

        dl = HistoricalDownloader(client)
        result = dl.download("RELIANCE", "NSE", "5m", "2025-01-01", "2025-12-31")
        print(f"Downloaded {result.total_bars} bars in {result.chunks_fetched} chunks")
    """

    def __init__(
        self,
        client: BrokerClient,
        chunk_days_intraday: int = _DEFAULT_CHUNK_DAYS_INTRADAY,
        chunk_days_daily: int = _DEFAULT_CHUNK_DAYS_DAILY,
    ) -> None:
        self._client = client
        self._chunk_days_intraday = chunk_days_intraday
        self._chunk_days_daily = chunk_days_daily

    def download(
        self,
        symbol: str,
        exchange: str,
        interval: str,
        start_date: str,
        end_date: str,
    ) -> DownloadResult:
        """Download historical data for a symbol, chunking if needed.

        Args:
            symbol: e.g. "RELIANCE", "NIFTY26MARFUT"
            exchange: e.g. "NSE", "NFO", "MCX"
            interval: e.g. "1m", "5m", "1h", "D", "1d", "1W", "1M"
            start_date: "YYYY-MM-DD"
            end_date: "YYYY-MM-DD"
        """
        canonical, chunks = plan_download(
            interval, start_date, end_date, self._chunk_days_intraday, self._chunk_days_daily
        )
        result = DownloadResult(
            symbol=symbol,
            exchange=exchange,
            interval=canonical,
            start_date=start_date,
            end_date=end_date,
        )

        if chunks is None:
            result.errors.append(f"start_date {start_date} is after end_date {end_date}")
            return result

        logger.info(
            "Downloading %s %s %s from %s to %s (%d chunks)",
            symbol,
            exchange,
            canonical,
            start_date,
            end_date,
            len(chunks),
        )

        all_bars: list[OHLCV] = []
        for i, (c_start, c_end) in enumerate(chunks, 1):
            c_start_str = c_start.isoformat()
            c_end_str = c_end.isoformat()
            logger.info(
                "  Chunk %d/%d: %s to %s",
                i,
                len(chunks),
                c_start_str,
                c_end_str,
            )

            try:
                bars = resolve_maybe_awaitable(
                    self._client.history(
                        symbol=symbol,
                        exchange=exchange,
                        interval=canonical,
                        start_date=c_start_str,
                        end_date=c_end_str,
                    ),
                    caller="HistoricalDownloader.download",
                )
                chunk_bars = list(bars or [])
                all_bars.extend(chunk_bars)
                result.chunks_fetched += 1
                logger.info("    Got %d bars", len(chunk_bars))
            except Exception as exc:
                msg = f"Chunk {i} ({c_start_str} to {c_end_str}) failed: {exc}"
                result.errors.append(msg)
                logger.warning("    %s", msg)

        # Deduplicate by timestamp (overlapping chunks may return same bar)
        # and sort by timestamp.
        result.bars = combine_chunks(all_bars)

        logger.info(
            "Download complete: %s %s %s — %d bars (%d errors)",
            symbol,
            exchange,
            canonical,
            result.total_bars,
            len(result.errors),
        )
        return result

    def download_batch(
        self,
        symbols: list[dict[str, str]],
        interval: str,
        start_date: str,
        end_date: str,
    ) -> list[DownloadResult]:
        """Download historical data for multiple symbols.

        Each entry: {"symbol": "RELIANCE", "exchange": "NSE"}
        """
        results: list[DownloadResult] = []
        for entry in symbols:
            sym = entry["symbol"]
            exch = entry.get("exchange", "NSE")
            result = self.download(sym, exch, interval, start_date, end_date)
            results.append(result)
        return results
