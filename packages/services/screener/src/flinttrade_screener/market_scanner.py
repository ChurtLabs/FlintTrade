"""Declarative market scanner engine.

Provides a condition-based scanner that evaluates a set of named indicator
conditions against OHLCV data and returns matching symbols with a composite
score.  Conditions are expressed as :class:`ScanCondition` instances; a
collection of conditions plus a universe of symbols forms a
:class:`ScanConfig`.

Contrast with ``scanner.py`` (code-execution based, fluxscan pattern): this
module uses typed, serialisable Pydantic models that can be stored, transmitted
as JSON, and edited in the UI without writing Python code.

The condition check, the indicator figures, each condition's evaluation, the
AND combination and score, and the rounding and order of matched symbols run
in the Rust core (``flinttrade_core::scan``) through ``flinttrade_native``.
This module keeps the Pydantic models and their messages, the symbol
universes, reading each bar with ``float()``, the data fetcher loop, the
condition labels, the clock and logging.

Supported indicators
--------------------
- ``rsi``             — Relative Strength Index (14-period default)
- ``macd_crossover``  — MACD line crosses signal line
- ``volume_spike``    — Current volume > N × 20-bar average
- ``ema_cross``       — Fast EMA crosses slow EMA (default 20/50)
- ``price_breakout``  — New N-day high (above) or low (below)
- ``bb_squeeze``      — Bollinger Band width below threshold
- ``gap_up``          — Open > prev close by N %
- ``gap_down``        — Open < prev close by N %
- ``atr_expansion``   — ATR > N × 20-bar average ATR
- ``near_support``    — Price within N % of highest-PE-OI strike
- ``near_resistance`` — Price within N % of highest-CE-OI strike

Usage::

    from .market_scanner import (
        MarketScanner, ScanConfig, ScanCondition, PREBUILT_SCANS,
    )

    scanner = MarketScanner()
    results = scanner.scan(PREBUILT_SCANS["rsi_oversold"], data_fetcher=my_fetch)
    for r in results:
        print(r.symbol, r.score, r.matched_conditions)
"""

from __future__ import annotations

import logging
from datetime import UTC, datetime
from typing import Any, Callable

import flinttrade_native
import numpy as np
from pydantic import BaseModel, Field, model_validator

logger = logging.getLogger("flinttrade.screener.market_scanner")

# ---------------------------------------------------------------------------
# Universe definitions
# ---------------------------------------------------------------------------

_NIFTY50_SYMBOLS: list[str] = [
    "RELIANCE", "TCS", "HDFCBANK", "INFY", "ICICIBANK",
    "BHARTIARTL", "SBIN", "ITC", "HINDUNILVR", "LT",
    "BAJFINANCE", "KOTAKBANK", "MARUTI", "HCLTECH", "SUNPHARMA",
    "TITAN", "TATAMOTORS", "AXISBANK", "ADANIENT", "NTPC",
    "ONGC", "WIPRO", "POWERGRID", "TATASTEEL", "COALINDIA",
    "DRREDDY", "NESTLEIND", "ULTRACEMCO", "JSWSTEEL", "TECHM",
    "BAJAJFINSV", "DIVISLAB", "CIPLA", "BPCL", "HEROMOTOCO",
    "EICHERMOT", "TATACONSUM", "APOLLOHOSP", "BRITANNIA", "GRASIM",
    "HINDALCO", "INDUSINDBK", "M&M", "SBILIFE", "BAJAJ-AUTO",
    "HDFCLIFE", "SHREECEM", "ADANIPORTS", "UPL", "VEDL",
]

_NIFTYBANK_SYMBOLS: list[str] = [
    "HDFCBANK", "ICICIBANK", "KOTAKBANK", "SBIN", "AXISBANK",
    "INDUSINDBK", "BANDHANBNK", "IDFCFIRSTB", "FEDERALBNK", "AUBANK",
    "PNB", "BANKBARODA",
]

_NIFTY200_SYMBOLS: list[str] = _NIFTY50_SYMBOLS + [
    "ABB", "ACC", "ADANIGREEN", "ADANITRANS", "AIAENG",
    "ALKEM", "AMBUJACEM", "APLLTD", "ASTRAL", "ATUL",
    "AUROBINDO", "AUROPHARMA", "BALKRISIND", "BATAINDIA", "BERGERPAINTS",
    "BIOCON", "BOSCHLTD", "CANBK", "CHOLAFIN", "COLPAL",
    "CONCOR", "CROMPTON", "DALBHARAT", "DEEPAKNTR", "DELTACORP",
    "DMART", "ELGIEQUIP", "EMAMILTD", "ESCORTS", "FLUOROCHEM",
    "FORTIS", "GAIL", "GLENMARK", "GODREJCP", "GODREJPROP",
    "HAVELLS", "IEX", "INDHOTEL", "INDUSTOWER", "IRCTC",
    "JUBLFOOD", "LAURUSLABS", "LICHSGFIN", "LUPIN", "MANAPPURAM",
    "MARICO", "MCDOWELL-N", "METROPOLIS", "MFSL", "MINDTREE",
    "MPHASIS", "MRF", "MUTHOOTFIN", "NMDC", "OFSS",
    "PAGEIND", "PERSISTENT", "PETRONET", "PIDILITIND", "PIIND",
    "POLYCAB", "RBLBANK", "SAIL", "SBICARD", "SIEMENS",
    "SRF", "STAR", "SUNDARMFIN", "SUPREMEIND", "SYNGENE",
    "TORNTPHARM", "TRENT", "TVSMOTOR", "VOLTAS", "WHIRLPOOL",
    "YESBANK", "ZOMATO", "NYKAA", "PAYTM", "POLICYBZR",
    "DELHIVERY", "CAMPUS", "HARIOMTILE", "LATENTVIEW", "MAPMYINDIA",
    "MEDPLUS", "METRO", "NUVAMA", "RVNL", "SJVN",
    "GPIL", "GESHIP", "ITI", "NBCC", "RITES",
    "RAILVIKAS", "IRFC", "HUDCO", "RECLTD", "PFC",
    "NHPC", "NLCINDIA", "CPCL", "MRPL", "CHENNPETRO",
    "IPCALAB", "TORNTPOWER", "TATAPOWER", "JSL", "HINDZINC",
    "NATIONALUM", "HINDCOPPER", "MOIL", "GMRINFRA", "AARTIIND",
    "BASF", "BAYERCROP", "CLEAN", "COROMANDEL", "DHARMASHIP",
    "FINPIPE", "FINEORG", "GHCL", "GNFC", "GSFC",
    "IDFCFIRSTB", "IL&FSTRANS", "INDIAMART", "INDIGRID", "INKIA",
    "IOB", "IOBL", "JBCHEPHARM", "JKPAPER", "JSWENERGY",
    "KAJARIACER", "KPIT", "KPRMILL", "LALPATHLAB", "LINDEINDIA",
    "LUXIND", "MAHINDCIE", "MAITHANALL", "MAZDOCK", "MIDHANI",
]

_ALL_FNO_SYMBOLS: list[str] = list({*_NIFTY200_SYMBOLS, *_NIFTYBANK_SYMBOLS})

_UNIVERSES: dict[str, list[str]] = {
    "nifty50": _NIFTY50_SYMBOLS,
    "niftybank": _NIFTYBANK_SYMBOLS,
    "nifty200": _NIFTY200_SYMBOLS,
    "all_fno": _ALL_FNO_SYMBOLS,
}


def universe_codes() -> list[str]:
    """The named universes a scan can run over (besides ``custom``), sorted."""
    return sorted(_UNIVERSES)

# ---------------------------------------------------------------------------
# Pydantic models
# ---------------------------------------------------------------------------

_INDICATOR_CODES, _OPERATOR_CODES = flinttrade_native.scan_codes()

_VALID_INDICATORS = frozenset(_INDICATOR_CODES)

_VALID_OPERATORS = frozenset(_OPERATOR_CODES)


class ScanCondition(BaseModel):
    """A single named condition for a scan.

    Attributes:
        indicator: Indicator key (e.g. "rsi", "volume_spike").
        operator:  Comparison operator ("above", "below", "crosses_above",
                   "crosses_below", "between").
        value:     Threshold value, or a (low, high) tuple for "between".
        params:    Optional extra parameters forwarded to the indicator
                   calculator (e.g. ``{"period": 14}`` for RSI).
    """

    indicator: str
    operator: str
    value: float | tuple[float, float]
    params: dict[str, Any] = Field(default_factory=dict)

    @model_validator(mode="after")
    def _validate_fields(self) -> ScanCondition:
        is_pair = isinstance(self.value, (tuple, list)) and len(self.value) == 2
        fault = flinttrade_native.scan_check(self.indicator, self.operator, is_pair)
        if fault == "unknown_indicator":
            raise ValueError(
                f"Unknown indicator '{self.indicator}'. "
                f"Valid indicators: {sorted(_VALID_INDICATORS)}"
            )
        if fault == "unknown_operator":
            raise ValueError(
                f"Unknown operator '{self.operator}'. "
                f"Valid operators: {sorted(_VALID_OPERATORS)}"
            )
        if fault == "between_needs_pair":
            raise ValueError(
                "Operator 'between' requires value to be a (low, high) tuple."
            )
        return self

    @property
    def label(self) -> str:
        """Human-readable condition label.

        Returns:
            Descriptive string, e.g. "rsi below 30".
        """
        if self.operator == "between":
            lo, hi = self.value  # type: ignore[misc]
            return f"{self.indicator} between {lo} and {hi}"
        return f"{self.indicator} {self.operator} {self.value}"

    model_config = {"arbitrary_types_allowed": True}


class ScanConfig(BaseModel):
    """Configuration for a single market scan.

    Attributes:
        name:            Display name shown in the UI.
        conditions:      List of conditions that must ALL match (AND logic).
        universe:        Named universe or "custom".
        custom_symbols:  Symbols to scan when universe == "custom".
        timeframe:       Candle timeframe passed to the data fetcher.
    """

    name: str
    conditions: list[ScanCondition]
    universe: str = "nifty50"
    custom_symbols: list[str] = Field(default_factory=list)
    timeframe: str = "1D"

    def get_symbols(self) -> list[str]:
        """Resolve the universe to a concrete list of symbols.

        Returns:
            List of exchange symbols to scan.

        Raises:
            ValueError: If universe is "custom" and no custom_symbols provided.
        """
        if self.universe == "custom":
            if not self.custom_symbols:
                raise ValueError("Universe is 'custom' but custom_symbols is empty.")
            return list(self.custom_symbols)
        return list(_UNIVERSES.get(self.universe, _NIFTY50_SYMBOLS))


class ScanResult(BaseModel):
    """Result for a single symbol that matched a scan.

    Attributes:
        symbol:             NSE/BSE symbol string.
        exchange:           Exchange code (e.g. "NSE").
        ltp:                Last traded price at scan time.
        change_pct:         Day change percentage.
        matched_conditions: Labels of conditions that matched.
        scan_time:          UTC timestamp of the scan.
        score:              Composite match strength in [0, 1].
    """

    symbol: str
    exchange: str
    ltp: float
    change_pct: float
    matched_conditions: list[str]
    scan_time: datetime
    score: float = Field(ge=0.0, le=1.0)

    model_config = {"arbitrary_types_allowed": True}


# ---------------------------------------------------------------------------
# Indicator calculators (flinttrade_core::scan::figures)
# ---------------------------------------------------------------------------


def _floats(values: Any) -> list[float]:
    """A 1-D price array as a list of floats."""
    return np.asarray(values, dtype=float).tolist()


def _rsi(closes: np.ndarray, period: int = 14) -> float:
    """Calculate RSI for the last bar from a close-price array.

    The simple averages of the gains and losses over the last ``period + 1``
    closes (not Wilder's smoothing).

    Args:
        closes: 1-D array of close prices, oldest first.
        period: RSI period (default 14).

    Returns:
        RSI value in [0, 100], or 50.0 if insufficient data.
    """
    return flinttrade_native.scan_rsi(_floats(closes), period)


def _ema(values: np.ndarray, period: int) -> np.ndarray:
    """Exponential moving average array (same length as input).

    Args:
        values: 1-D price array, oldest first.
        period: EMA period.

    Returns:
        EMA array; first ``period - 1`` values are NaN.
    """
    return np.array(flinttrade_native.scan_ema(_floats(values), period), dtype=float)


def _macd(closes: np.ndarray, fast: int = 12, slow: int = 26, signal: int = 9) -> tuple[float, float, float, float]:
    """Calculate MACD line and signal line (last two bars).

    Args:
        closes: Close price array, oldest first.
        fast:   Fast EMA period (default 12).
        slow:   Slow EMA period (default 26).
        signal: Signal EMA period (default 9).

    Returns:
        Tuple of (macd_now, signal_now, macd_prev, signal_prev).
        Returns (0, 0, 0, 0) on insufficient data.
    """
    return flinttrade_native.scan_macd(_floats(closes), fast, slow, signal)


def _atr(highs: np.ndarray, lows: np.ndarray, closes: np.ndarray, period: int = 14) -> float:
    """Calculate Average True Range for the most recent bar.

    The simple mean of the last ``period`` true ranges (not Wilder's
    smoothing).

    Args:
        highs:  High price array.
        lows:   Low price array.
        closes: Close price array.
        period: ATR period (default 14).

    Returns:
        Current ATR value, or 0.0 on insufficient data.
    """
    return flinttrade_native.scan_atr(_floats(highs), _floats(lows), _floats(closes), period)


def _bollinger_width(closes: np.ndarray, period: int = 20, num_std: float = 2.0) -> float:
    """Bollinger Band width as a fraction of the middle band.

    Args:
        closes:  Close price array.
        period:  Bollinger period (default 20).
        num_std: Standard deviation multiplier (default 2).

    Returns:
        Band width (upper - lower) / middle.  0.0 on insufficient data.
    """
    return flinttrade_native.scan_bollinger_width(_floats(closes), period, num_std)


# ---------------------------------------------------------------------------
# Condition evaluator (flinttrade_core::scan::evaluate)
# ---------------------------------------------------------------------------


def _columns(ohlcv: list[dict[str, Any]]) -> tuple[list[float], ...]:
    """Each bar read with ``float()``: opens, highs, lows, closes, volumes.

    Raises what ``float()`` or the bar's own lookup raises.
    """
    closes = [float(c["close"]) for c in ohlcv]
    highs = [float(c["high"]) for c in ohlcv]
    lows = [float(c["low"]) for c in ohlcv]
    opens = [float(c["open"]) for c in ohlcv]
    volumes = [float(c.get("volume", 0)) for c in ohlcv]
    return opens, highs, lows, closes, volumes


def _wire(condition: ScanCondition) -> tuple[Any, Any, Any, Any]:
    return condition.indicator, condition.operator, condition.value, condition.params


def _evaluate_single(
    condition: ScanCondition,
    ohlcv: list[dict[str, Any]],
) -> bool:
    """Evaluate one condition against OHLCV history.

    Args:
        condition: The condition to evaluate.
        ohlcv:     List of OHLCV dicts ordered oldest-to-newest.  Each dict
                   must have keys "open", "high", "low", "close", "volume".

    Returns:
        True if the condition is satisfied for the most recent bar.

    Raises:
        Whatever reading a bar, a parameter or a figure raised.
    """
    if not ohlcv:
        return False
    (outcome,) = flinttrade_native.scan_evaluate([_wire(condition)], *_columns(ohlcv))
    if isinstance(outcome, BaseException):
        raise outcome
    return outcome


# ---------------------------------------------------------------------------
# MarketScanner
# ---------------------------------------------------------------------------


class MarketScanner:
    """Declarative market scanner engine.

    Runs a :class:`ScanConfig` across a universe of symbols by fetching OHLCV
    data for each symbol via a caller-supplied ``data_fetcher`` callable and
    evaluating all conditions.

    All conditions in a config use AND logic — a symbol must satisfy every
    condition to appear in results.  The composite score is the fraction of
    conditions matched (so a symbol that matches 3 of 3 conditions scores 1.0).

    Args:
        exchange: Default exchange for all symbols (default "NSE").
    """

    def __init__(self, exchange: str = "NSE") -> None:
        self._exchange = exchange
        self._predefined_universes: dict[str, list[str]] = _UNIVERSES

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    def scan(
        self,
        config: ScanConfig,
        data_fetcher: Callable[[str, str, str], list[dict[str, Any]]],
    ) -> list[ScanResult]:
        """Run a scan across the configured universe.

        Args:
            config:       :class:`ScanConfig` defining conditions and universe.
            data_fetcher: Callable with signature
                          ``(symbol: str, exchange: str, timeframe: str) → list[dict]``
                          where each dict is an OHLCV bar
                          ``{"open": f, "high": f, "low": f, "close": f, "volume": i}``.
                          May return an empty list on error; that symbol is skipped.

        Returns:
            List of :class:`ScanResult` objects for matching symbols, sorted by
            score descending then symbol ascending.
        """
        symbols = config.get_symbols()
        hits: list[tuple[str, float, float | None, float, list[str]]] = []
        now = datetime.now(UTC)

        for symbol in symbols:
            try:
                ohlcv = data_fetcher(symbol, self._exchange, config.timeframe)
            except Exception as exc:
                # warning, not debug: a debug-level swallow here hid a fetcher
                # whose signature was wrong for EVERY symbol — the live scanner
                # silently matched nothing with no operator-visible signal.
                logger.warning("data_fetcher error for %s: %s", symbol, exc)
                continue

            if not ohlcv:
                continue

            matched, matched_names, score = self.evaluate_conditions(ohlcv, config.conditions)
            if not matched:
                continue

            ltp = float(ohlcv[-1]["close"])
            prev_close = float(ohlcv[-2]["close"]) if len(ohlcv) >= 2 else None
            hits.append((symbol, ltp, prev_close, score, matched_names))

        # Rounding (ltp and change to 2 places, score to 4) and the order
        # (score descending, then symbol) come from the Rust core.
        ranked = flinttrade_native.scan_rank([hit[:4] for hit in hits])
        results = [
            ScanResult(
                symbol=hits[i][0],
                exchange=self._exchange,
                ltp=ltp,
                change_pct=change_pct,
                matched_conditions=hits[i][4],
                scan_time=now,
                score=score,
            )
            for i, ltp, change_pct, score in ranked
        ]
        logger.info(
            "Scan '%s' completed: %d/%d symbols matched",
            config.name, len(results), len(symbols),
        )
        return results

    def evaluate_conditions(
        self,
        ohlcv: list[dict[str, Any]],
        conditions: list[ScanCondition],
    ) -> tuple[bool, list[str], float]:
        """Evaluate all conditions against OHLCV history for a single symbol.

        Args:
            ohlcv:      OHLCV list, oldest bar first.
            conditions: List of conditions to evaluate.

        Returns:
            Tuple of:
            - ``matched`` (bool): True only if ALL conditions are satisfied.
            - ``matched_names`` (list[str]): Labels of satisfied conditions.
            - ``score`` (float): Fraction of conditions satisfied in [0, 1].
        """
        if not conditions:
            return False, [], 0.0

        try:
            columns = _columns(ohlcv) if ohlcv else ([], [], [], [], [])
        except Exception as exc:
            # Every condition reads the bars first, so every one fails.
            for cond in conditions:
                logger.debug("Condition evaluation error (%s): %s", cond.label, exc)
            outcomes: list[Any] = [False] * len(conditions)
        else:
            outcomes = flinttrade_native.scan_evaluate([_wire(c) for c in conditions], *columns)

        held: list[bool] = []
        for cond, outcome in zip(conditions, outcomes, strict=True):
            if isinstance(outcome, BaseException):
                logger.debug("Condition evaluation error (%s): %s", cond.label, outcome)
                held.append(False)
            else:
                held.append(bool(outcome))

        all_matched, positions, score = flinttrade_native.scan_combine(held)
        matched_names = [conditions[i].label for i in positions]
        return all_matched, matched_names, score


# ---------------------------------------------------------------------------
# Pre-built scans
# ---------------------------------------------------------------------------

PREBUILT_SCANS: dict[str, ScanConfig] = {
    "rsi_oversold": ScanConfig(
        name="RSI Oversold",
        conditions=[
            ScanCondition(indicator="rsi", operator="below", value=30.0),
        ],
        universe="nifty50",
    ),
    "rsi_overbought": ScanConfig(
        name="RSI Overbought",
        conditions=[
            ScanCondition(indicator="rsi", operator="above", value=70.0),
        ],
        universe="nifty50",
    ),
    "volume_breakout": ScanConfig(
        name="Volume Breakout",
        conditions=[
            ScanCondition(indicator="volume_spike", operator="above", value=2.0),
            ScanCondition(indicator="price_breakout", operator="above", value=0.0,
                          params={"days": 20}),
        ],
        universe="nifty50",
    ),
    "bullish_momentum": ScanConfig(
        name="Bullish Momentum",
        conditions=[
            ScanCondition(indicator="ema_cross", operator="above", value=0.0),
            ScanCondition(indicator="rsi", operator="above", value=50.0),
            ScanCondition(indicator="volume_spike", operator="above", value=1.5),
        ],
        universe="nifty50",
    ),
    "bearish_reversal": ScanConfig(
        name="Bearish Reversal",
        conditions=[
            ScanCondition(indicator="rsi", operator="above", value=65.0),
            ScanCondition(indicator="macd_crossover", operator="crosses_below", value=0.0),
        ],
        universe="nifty50",
    ),
    "pre_market_movers": ScanConfig(
        name="Pre-Market Movers",
        conditions=[
            ScanCondition(indicator="gap_up", operator="above", value=0.5),
            ScanCondition(indicator="volume_spike", operator="above", value=1.5),
        ],
        universe="nifty50",
    ),
    "volatility_expansion": ScanConfig(
        name="Volatility Expansion",
        conditions=[
            ScanCondition(indicator="atr_expansion", operator="above", value=1.5),
        ],
        universe="nifty50",
    ),
    "52_week_breakout": ScanConfig(
        name="52-Week Breakout",
        conditions=[
            ScanCondition(indicator="price_breakout", operator="above", value=0.0,
                          params={"days": 252}),
        ],
        universe="nifty50",
    ),
}
