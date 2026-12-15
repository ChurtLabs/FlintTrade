"""Derivative expiry tracking and continuous futures construction.

Tracks expiry dates for all derivative segments:
- NFO: NIFTY weekly (Tuesday); other index and stock contracts monthly
- BFO: SENSEX weekly (Thursday); other index contracts monthly
- CDS: USDINR, EURINR monthly
- MCX: commodity-specific expiries

The weekly expiry days are defined once in ``flinttrade_core.index_expiry``.
Uses native broker /api/v1/expiry to fetch available expiry dates.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field
from datetime import date

import flinttrade_native

from flinttrade_core.broker_client import BrokerClient

from .downloader import resolve_maybe_awaitable

logger = logging.getLogger("flinttrade.historical.expiry")


@dataclass
class ExpiryInfo:
    """Expiry dates for a derivative symbol."""

    symbol: str
    exchange: str
    expiry_dates: list[str] = field(default_factory=list)  # YYMMDD format from native broker

    @property
    def count(self) -> int:
        return len(self.expiry_dates)

    def nearest(self, reference_date: date | None = None) -> str | None:
        """Get the nearest future expiry from a reference date."""
        ref = reference_date or date.today()
        position = flinttrade_native.history_nearest_expiry(_expiry_texts(self.expiry_dates), ref.isoformat())
        return None if position is None else self.expiry_dates[position]

    def weekly(self) -> list[str]:
        """Filter to weekly expiries (at most 8 days after the previous one)."""
        positions = flinttrade_native.history_weekly_expiries(_expiry_texts(self.expiry_dates))
        return [self.expiry_dates[position] for position in positions]

    def monthly(self) -> list[str]:
        """Return the last listed expiry of each month.

        NSE monthly contracts expire on the last Tuesday. BSE monthly
        contracts expire on the last Thursday.
        """
        positions = flinttrade_native.history_monthly_expiries(_expiry_texts(self.expiry_dates))
        return [self.expiry_dates[position] for position in positions]


def _expiry_texts(expiry_dates: list[str]) -> list[str]:
    """The text flinttrade-core reads for each listed expiry."""
    return [str(exp_str or "") for exp_str in expiry_dates]


def _parse_expiry_date(exp_str: str) -> date:
    """Parse historical and official native broker expiry strings to a date."""
    iso = flinttrade_native.history_read_expiry(str(exp_str or ""))
    if iso is None:
        raise ValueError(f"Invalid expiry date: {exp_str!r}")
    return date.fromisoformat(iso)


def _dated_expiries(expiry_dates: list[str]) -> list[tuple[date, str]]:
    """Return valid expiry strings sorted by their parsed calendar date."""
    return [
        (date.fromisoformat(iso), expiry_dates[position])
        for position, iso in flinttrade_native.history_dated_expiries(_expiry_texts(expiry_dates))
    ]


@dataclass
class ContinuousFuturesBar:
    """A single bar in a continuous futures series with roll info."""

    timestamp: str
    open: float
    high: float
    low: float
    close: float
    volume: int = 0
    oi: int = 0
    contract: str = ""  # The specific contract symbol, e.g. "NIFTY26MARFUT"
    is_roll: bool = False  # True on the bar where we rolled to next contract


class ExpiryManager:
    """Track derivative expiries and construct continuous futures.

    Usage::

        mgr = ExpiryManager(client)
        info = mgr.get_expiries("NIFTY", "NFO", instrumenttype="options")
        nearest = info.nearest()
        monthly = info.monthly()

        # Continuous futures (rolls on expiry day)
        bars = mgr.build_continuous_futures("NIFTY", "NFO", "1d", "2025-01-01", "2025-12-31")
    """

    def __init__(self, client: BrokerClient) -> None:
        self._client = client
        self._cache: dict[str, ExpiryInfo] = {}

    def get_expiries(
        self,
        symbol: str,
        exchange: str = "NFO",
        *,
        instrumenttype: str,
    ) -> ExpiryInfo:
        """Fetch expiry dates from native broker /api/v1/expiry.

        Results are cached per (symbol, exchange, instrumenttype).
        """
        cache_key = f"{exchange}:{symbol}:{instrumenttype}"
        if cache_key in self._cache:
            return self._cache[cache_key]

        info = ExpiryInfo(symbol=symbol, exchange=exchange)

        try:
            data = resolve_maybe_awaitable(
                self._client.expiry(symbol, exchange, instrumenttype=instrumenttype),
                caller="ExpiryManager.get_expiries",
            )
            # native broker returns expiries in various formats depending on broker
            if isinstance(data, dict):
                nested = data.get("data")
                if isinstance(nested, list):
                    expiry_list = nested
                elif isinstance(nested, dict):
                    expiry_list = nested.get("expiry", nested.get("expiries", []))
                else:
                    expiry_list = data.get("expiry", data.get("expiries", []))
            elif isinstance(data, list):
                expiry_list = data
            else:
                expiry_list = []

            info.expiry_dates = [str(e) for e in expiry_list]
            logger.info(
                "Loaded %d expiries for %s:%s",
                info.count,
                exchange,
                symbol,
            )
        except Exception as exc:
            logger.error("Failed to fetch expiries for %s:%s: %s", exchange, symbol, exc)

        self._cache[cache_key] = info
        return info

    def clear_cache(self) -> None:
        """Clear the expiry cache (e.g. after market hours to refresh)."""
        self._cache.clear()

    def nearest_expiry(
        self,
        symbol: str,
        exchange: str = "NFO",
        reference_date: date | None = None,
        *,
        instrumenttype: str,
    ) -> str | None:
        """Get the nearest expiry date for a symbol."""
        info = self.get_expiries(symbol, exchange, instrumenttype=instrumenttype)
        return info.nearest(reference_date)

    def build_continuous_futures(
        self,
        underlying: str,
        exchange: str,
        interval: str,
        start_date: str,
        end_date: str,
    ) -> list[ContinuousFuturesBar]:
        """Build a continuous futures series by rolling on expiry day.

        Algorithm:
        1. Get all expiry dates for the underlying
        2. For each contract period (from one expiry to the next):
           - Download OHLCV for that specific FUT contract
        3. Stitch together with roll markers

        The contract symbol format follows native broker conventions:
        e.g. "NIFTY26MARFUT", "BANKNIFTY26MARFUT"
        """
        info = self.get_expiries(underlying, exchange, instrumenttype="futures")
        if not info.expiry_dates:
            logger.warning("No expiries found for %s:%s", exchange, underlying)
            return []

        start = date.fromisoformat(start_date)
        end = date.fromisoformat(end_date)

        # flinttrade-core plans the contract periods: expiries in parsed
        # calendar order (official dashed values such as 26-MAR-26 /
        # 02-APR-26 sort April first as strings), from 60 days before the
        # start to the first expiry after the end, each contract running
        # from the day after the previous expiry to its own expiry.
        periods, overflow = flinttrade_native.history_roll_plan(
            _expiry_texts(info.expiry_dates), start.isoformat(), end.isoformat()
        )

        continuous: list[ContinuousFuturesBar] = []
        for position, period_start, period_end, is_roll in periods:
            # Build contract symbol — convention: {UNDERLYING}{YY}{MON}FUT
            contract_symbol = self._build_futures_symbol(underlying, info.expiry_dates[position])
            c_start = date.fromisoformat(period_start)
            c_end = date.fromisoformat(period_end)

            try:
                bars = resolve_maybe_awaitable(
                    self._client.history(
                        symbol=contract_symbol,
                        exchange=exchange,
                        interval=interval,
                        start_date=c_start.isoformat(),
                        end_date=c_end.isoformat(),
                    ),
                    caller="ExpiryManager.build_continuous_futures",
                )

                contract_bars = list(bars or [])
                is_first = True
                for bar in contract_bars:
                    continuous.append(
                        ContinuousFuturesBar(
                            timestamp=bar.timestamp,
                            open=bar.open,
                            high=bar.high,
                            low=bar.low,
                            close=bar.close,
                            volume=bar.volume,
                            contract=contract_symbol,
                            is_roll=(is_roll and is_first),
                        )
                    )
                    is_first = False

                logger.info(
                    "Continuous futures: %s %s to %s — %d bars",
                    contract_symbol,
                    c_start,
                    c_end,
                    len(contract_bars),
                )
            except Exception as exc:
                logger.warning(
                    "Failed to fetch %s: %s",
                    contract_symbol,
                    exc,
                )

        if overflow is not None:
            raise OverflowError(overflow)
        return continuous

    @staticmethod
    def _build_futures_symbol(underlying: str, expiry_str: str) -> str:
        """Build futures symbol from underlying and expiry string.

        Input expiry: "260326" (YYMMDD)
        Output: "NIFTY26MARFUT" (just ``{underlying}FUT`` when the expiry
        does not read)
        """
        return flinttrade_native.history_futures_symbol(f"{underlying}", str(expiry_str or ""))
