"""OHLCV normaliser — converts provider-specific formats to a standard schema.

Adapted patterns from:
- openchart utils.py: timestamp-from-milliseconds, column renaming, intraday
  cutoff at 15:29:59 IST, timezone stripping
- historify data_fetcher.py: DataFrame-vs-dict response handling, date/time
  splitting, exchange field propagation

Normalisation steps:
    1. Accept data in any supported input form (dict list, DataFrame, ProviderBar list)
    2. Apply column name mapping to a standard schema
    3. Convert timestamps to IST (UTC+5:30), stored as timezone-naive strings
    4. Apply intraday cutoff (market close = 15:29:59) for intraday intervals
    5. Validate each bar (prices positive, high >= low >= 0, volume >= 0)
    6. Mark or drop gap rows depending on caller preference
    7. Forward-fill missing close prices for tick gaps if requested

Standard schema fields:
    timestamp   str       "YYYY-MM-DD HH:MM:SS" (IST, timezone-naive)
    open        float     >= 0
    high        float     >= open (after validation)
    low         float     <= close, >= 0
    close       float     >= 0
    volume      int       >= 0
    oi          int       >= 0
    symbol      str       optional, passed through
    exchange    str       optional, passed through
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field
from typing import Any

import flinttrade_native

from flinttrade_core import market_data
from flinttrade_core.market_timezone import IST as _IST

logger = logging.getLogger("flinttrade.historical.normaliser")

# The intraday cutoff (bars opening after 15:29:59 IST are dropped for
# intraday intervals), the column aliases and the bar checks live in
# flinttrade-core (``flinttrade_native.history_normalise``).


# ---------------------------------------------------------------------------
# Result types
# ---------------------------------------------------------------------------


@dataclass
class NormalisedBar:
    """Single OHLCV bar in the standard FlintTrade schema.

    All bars produced by the normaliser are in IST, timezone-naive.
    """

    timestamp: str = ""
    open: float = 0.0
    high: float = 0.0
    low: float = 0.0
    close: float = 0.0
    volume: int = 0
    oi: int = 0
    symbol: str = ""
    exchange: str = ""


@dataclass
class NormaliseResult:
    """Result of a normalisation pass.

    Attributes:
        bars: Normalised bars sorted oldest-first.
        dropped: Count of bars rejected by validation.
        warnings: Non-fatal issues encountered during normalisation.
        error: Non-empty if the entire normalisation failed.
    """

    bars: list[NormalisedBar] = field(default_factory=list)
    dropped: int = 0
    warnings: list[str] = field(default_factory=list)
    error: str = ""

    @property
    def total_bars(self) -> int:
        """Number of valid bars produced."""
        return len(self.bars)

    @property
    def success(self) -> bool:
        """True when at least one bar was produced without a fatal error."""
        return self.total_bars > 0 and not self.error


# ---------------------------------------------------------------------------
# Timestamp normalisation
# ---------------------------------------------------------------------------


def _to_ist_naive(raw: Any) -> str:
    """Convert a raw timestamp value to an IST naive string "YYYY-MM-DD HH:MM:SS".

    The reading is the market-data time convention (``flinttrade_core.market_data``):
    an epoch is read by its size (seconds, milliseconds, microseconds or
    nanoseconds) and must fall in 2000 to 2100; ISO 8601 text without a zone,
    a "YYYY-MM-DD" date and a naive ``datetime`` are the IST wall clock.

    Args:
        raw: The raw timestamp in any supported form.

    Returns:
        Normalised timestamp string in IST.

    Raises:
        ValueError: If the timestamp cannot be parsed.
    """
    moment = market_data.parse_instant(raw)
    if moment is None:
        raise ValueError(f"Cannot parse timestamp: {raw!r}")
    return moment.astimezone(_IST).replace(tzinfo=None).strftime("%Y-%m-%d %H:%M:%S")


def _instant_us(raw: Any) -> int | None:  # noqa: ANN401
    """The microseconds a raw timestamp names, read as ``_to_ist_naive`` reads it."""
    moment = market_data.parse_instant(raw)
    return None if moment is None else market_data.micros(moment)


# ---------------------------------------------------------------------------
# Validation
# ---------------------------------------------------------------------------

#: The en-IN wording of each bar fault code.
_BAR_FAULT_TEXT = {
    "not_finite": "Price, volume or OI is not a finite number",
    "price_not_positive": "Price not positive",
    "high_below_low": "high < low",
    "open_outside_range": "open outside [low, high]",
    "close_outside_range": "close outside [low, high]",
    "volume_negative": "Negative volume",
    "oi_negative": "Negative OI",
}


def _validate_bar(bar: dict[str, Any], *, exchange: str = "", symbol: str = "") -> str:
    """Validate a single normalised bar dict.

    Args:
        bar: Dict with keys: open, high, low, close, volume, oi.
        exchange: The bar's exchange, when known.
        symbol: The bar's symbol, when known; a commodity future may price at or below zero.

    Returns:
        Empty string if valid, else a human-readable error message.
    """
    o, h, lo, c = bar.get("open", 0), bar.get("high", 0), bar.get("low", 0), bar.get("close", 0)
    v = bar.get("volume", 0)
    oi = bar.get("oi", 0)
    fault = market_data.bar_fault(o, h, lo, c, v, oi, exchange=exchange or None, symbol=symbol or None)
    if fault is None:
        return ""
    return f"{_BAR_FAULT_TEXT[fault]}: open={o} high={h} low={lo} close={c} volume={v} oi={oi}"


def _warning(note: tuple[Any, ...]) -> str:
    """The en-IN warning for a note flinttrade-core's normaliser made."""
    kind = note[0]
    if kind == "missing":
        return f"Bar missing timestamp: {note[1]}"
    if kind == "bad_time":
        _, shown, reason = note
        return f"Bad timestamp {shown}: {reason if reason is not None else f'Cannot parse timestamp: {shown}'}"
    if kind == "non_numeric":
        return f"Non-numeric field in bar at {note[1]}: {note[2]}"
    _, timestamp, fault, o, h, lo, c, v, oi = note
    return f"Invalid bar at {timestamp}: {_BAR_FAULT_TEXT[fault]}: open={o} high={h} low={lo} close={c} volume={v} oi={oi}"


# ---------------------------------------------------------------------------
# Column name normalisation
# ---------------------------------------------------------------------------


def _normalise_columns(raw_bar: dict[str, Any]) -> dict[str, Any]:
    """Apply column alias mapping to a raw dict bar.

    Args:
        raw_bar: Dict possibly using source-specific column names.

    Returns:
        Dict with standardised lowercase column names.
    """
    normalised: dict[str, Any] = {}
    for k, v in raw_bar.items():
        standard = flinttrade_native.history_column_name(k) if isinstance(k, str) else k.lower()
        normalised[standard] = v
    return normalised


# ---------------------------------------------------------------------------
# Core normaliser
# ---------------------------------------------------------------------------


class OHLCVNormaliser:
    """Normalise heterogeneous OHLCV data to the standard FlintTrade schema.

    Usage::

        normaliser = OHLCVNormaliser()

        # From a list of dicts (historify / broker format)
        result = normaliser.normalise(raw_bars, symbol="RELIANCE", exchange="NSE", interval="5m")

        # From a pandas DataFrame (openchart format)
        result = normaliser.normalise_dataframe(df, symbol="NIFTY", exchange="NFO", interval="1d")

        # From ProviderBar list (registry output)
        result = normaliser.normalise_provider_bars(provider_result.bars)
    """

    def __init__(
        self,
        *,
        apply_intraday_cutoff: bool = True,
        drop_invalid: bool = True,
        forward_fill: bool = False,
    ) -> None:
        """Initialise the normaliser.

        Args:
            apply_intraday_cutoff: If True, bars after 15:29:59 IST are
                dropped for intraday intervals (adapted from openchart).
            drop_invalid: If True (default), invalid bars are dropped.
                If False, they are kept but a warning is added.
            forward_fill: If True, missing close values are forward-filled
                from the previous bar's close. Useful for thinly-traded
                instruments with gaps.
        """
        self._cutoff = apply_intraday_cutoff
        self._drop_invalid = drop_invalid
        self._forward_fill = forward_fill

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    def normalise(
        self,
        bars: list[dict[str, Any]],
        *,
        symbol: str = "",
        exchange: str = "",
        interval: str = "",
    ) -> NormaliseResult:
        """Normalise a list of raw dict bars.

        Each dict may use any of the supported column name variants.

        Args:
            bars: Raw OHLCV bars as a list of dicts.
            symbol: Symbol to annotate on each bar (optional).
            exchange: Exchange to annotate on each bar (optional).
            interval: Interval string — used for intraday cutoff logic.

        Returns:
            NormaliseResult with sorted, validated bars.
        """
        result = NormaliseResult()

        if not bars:
            return result

        try:
            normalised_bars = self._process_dicts(
                bars,
                symbol=symbol,
                exchange=exchange,
                interval=interval,
            )
            result.bars = normalised_bars.bars
            result.dropped = normalised_bars.dropped
            result.warnings = normalised_bars.warnings
        except Exception as exc:
            result.error = str(exc)
            logger.error("Normalisation failed: %s", exc)

        return result

    def normalise_dataframe(
        self,
        df: Any,
        *,
        symbol: str = "",
        exchange: str = "",
        interval: str = "",
    ) -> NormaliseResult:
        """Normalise a pandas DataFrame to the standard schema.

        The DataFrame may use either the openchart column names
        (Timestamp/Open/High/Low/Close/Volume) or the index as timestamp.

        Args:
            df: pandas DataFrame with OHLCV data.
            symbol: Symbol to annotate.
            exchange: Exchange to annotate.
            interval: Interval for intraday cutoff.

        Returns:
            NormaliseResult with sorted, validated bars.
        """
        result = NormaliseResult()

        try:
            import pandas  # noqa: F401
        except ImportError:
            result.error = "pandas is required for normalise_dataframe"
            return result

        if df is None or df.empty:
            return result

        try:
            # If timestamp is the index (openchart style), reset it to a column
            if "timestamp" not in df.columns and "Timestamp" not in df.columns:
                df = df.reset_index()

            records = df.to_dict("records")
            return self.normalise(records, symbol=symbol, exchange=exchange, interval=interval)

        except Exception as exc:
            result.error = str(exc)
            logger.error("DataFrame normalisation failed: %s", exc)
        return result

    def normalise_provider_bars(
        self,
        bars: list[Any],
        *,
        interval: str = "",
    ) -> NormaliseResult:
        """Normalise a list of ProviderBar objects.

        Args:
            bars: List of ProviderBar instances from a data provider.
            interval: Interval string for intraday cutoff.

        Returns:
            NormaliseResult with validated NormalisedBar objects.
        """
        raw = [
            {
                "timestamp": b.timestamp,
                "open": b.open,
                "high": b.high,
                "low": b.low,
                "close": b.close,
                "volume": b.volume,
                "oi": b.oi,
                "symbol": getattr(b, "source", ""),
                "exchange": "",
            }
            for b in bars
        ]
        return self.normalise(raw, interval=interval)

    # ------------------------------------------------------------------
    # Internal processing
    # ------------------------------------------------------------------

    def _process_dicts(
        self,
        bars: list[dict[str, Any]],
        *,
        symbol: str,
        exchange: str,
        interval: str,
    ) -> NormaliseResult:
        """Internal: process a list of raw dicts into NormalisedBar objects."""
        result = NormaliseResult()
        rows, dropped, notes = flinttrade_native.history_normalise(
            bars,
            symbol,
            exchange,
            interval,
            bool(self._cutoff),
            bool(self._drop_invalid),
            bool(self._forward_fill),
            _instant_us,
        )
        result.bars = [NormalisedBar(*row) for row in rows]
        result.dropped = dropped
        result.warnings = [_warning(note) for note in notes]

        if result.dropped:
            logger.info(
                "Normaliser: %d/%d bars dropped (%d valid)",
                result.dropped,
                len(bars),
                result.total_bars,
            )

        return result


# ---------------------------------------------------------------------------
# Module-level convenience function
# ---------------------------------------------------------------------------


def normalise(
    bars: list[dict[str, Any]],
    *,
    symbol: str = "",
    exchange: str = "",
    interval: str = "",
    apply_intraday_cutoff: bool = True,
    drop_invalid: bool = True,
    forward_fill: bool = False,
) -> NormaliseResult:
    """Convenience wrapper: normalise raw bar dicts with a one-liner.

    Args:
        bars: Raw OHLCV bar dicts.
        symbol: Symbol annotation.
        exchange: Exchange annotation.
        interval: Interval string for intraday cutoff logic.
        apply_intraday_cutoff: Drop bars after 15:29:59 for intraday intervals.
        drop_invalid: Drop bars failing validation (default True).
        forward_fill: Forward-fill zero close values.

    Returns:
        NormaliseResult with validated, sorted NormalisedBar objects.
    """
    return OHLCVNormaliser(
        apply_intraday_cutoff=apply_intraday_cutoff,
        drop_invalid=drop_invalid,
        forward_fill=forward_fill,
    ).normalise(bars, symbol=symbol, exchange=exchange, interval=interval)
