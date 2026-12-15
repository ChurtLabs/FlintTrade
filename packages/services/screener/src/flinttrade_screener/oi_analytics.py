"""Enhanced Open Interest analytics backend.

Provides heatmap generation, OI change interpretation (long build-up,
short covering, etc.), unusual OI activity detection, and multi-session
OI trend analysis.  Operates on :class:`OISnapshot` Pydantic models rather
than the dataclass-based :class:`OptionChainSnapshot` in ``oi_analysis.py``.

Use this module when the caller can supply per-strike OI and OI-change data
directly (e.g. from a stored snapshot or from a pre-processed option chain).
Use ``oi_analysis.py`` when working with live :class:`OptionChainSnapshot`
objects from the option chain fetcher.

Typical usage::

    from .oi_analytics import (
        OIAnalytics, OISnapshot,
    )

    analytics = OIAnalytics()
    snapshots = [OISnapshot(strike=24000, ce_oi=120000, pe_oi=95000, ...)]

    heatmap = analytics.oi_heatmap(snapshots)
    analysis = analytics.oi_change_analysis(snapshots)
    levels = analytics.support_resistance_from_oi(snapshots)
    unusual = analytics.unusual_oi_activity(snapshots)

The maths runs in the native core
(``flinttrade_core::options::chain::analytics``); this module turns its
answers into the Pydantic models below and the signal codes into labels.
"""

from __future__ import annotations

import logging
from typing import Any

from flinttrade_native.chain import (
    chain_oi_change_analysis,
    chain_oi_heatmap,
    chain_oi_signal,
    chain_oi_trend,
    chain_support_resistance_levels,
    chain_unusual_oi,
)
from pydantic import BaseModel, Field, computed_field

logger = logging.getLogger("flinttrade.screener.oi_analytics")


# ---------------------------------------------------------------------------
# Pydantic models
# ---------------------------------------------------------------------------


class OISnapshot(BaseModel):
    """Open Interest data for a single strike at a point in time.

    Attributes:
        strike:     Strike price.
        ce_oi:      Call open interest (contracts).
        pe_oi:      Put open interest (contracts).
        ce_change:  Change in call OI from the previous session.
        pe_change:  Change in put OI from the previous session.
        ce_volume:  Call trading volume for the session.
        pe_volume:  Put trading volume for the session.
        ce_ltp:     Call last traded price (optional, used for notional calc).
        pe_ltp:     Put last traded price (optional).
    """

    strike: float
    ce_oi: int = 0
    pe_oi: int = 0
    ce_change: int | None = None
    pe_change: int | None = None
    ce_volume: int = 0
    pe_volume: int = 0
    ce_ltp: float = 0.0
    pe_ltp: float = 0.0

    @computed_field  # type: ignore[misc]
    @property
    def pcr(self) -> float | None:
        """Per-strike Put-Call Ratio (OI-based).

        Returns:
            pe_oi / ce_oi, or ``None`` when call OI is zero.
        """
        return self.pe_oi / self.ce_oi if self.ce_oi > 0 else None

    @computed_field  # type: ignore[misc]
    @property
    def total_oi(self) -> int:
        """Total OI (CE + PE) at this strike."""
        return self.ce_oi + self.pe_oi


class OIHeatmapEntry(BaseModel):
    """Single row of heatmap data for one strike.

    Attributes:
        strike:        Strike price.
        ce_oi:         Call OI.
        pe_oi:         Put OI.
        ce_oi_pct:     CE OI as % of maximum CE OI across all strikes.
        pe_oi_pct:     PE OI as % of maximum PE OI across all strikes.
        ce_change:     CE OI change.
        pe_change:     PE OI change.
        pcr:           Per-strike PCR.
        is_atm:        True for the strike nearest to spot (if spot provided).
    """

    strike: float
    ce_oi: int
    pe_oi: int
    ce_oi_pct: float = Field(ge=0.0, le=100.0)
    pe_oi_pct: float = Field(ge=0.0, le=100.0)
    ce_change: int | None
    pe_change: int | None
    pcr: float | None
    is_atm: bool = False


class OIHeatmapData(BaseModel):
    """Full heatmap dataset for all strikes.

    Attributes:
        entries:          Per-strike heatmap rows.
        max_ce_oi_strike: Strike with highest call OI.
        max_pe_oi_strike: Strike with highest put OI.
        total_ce_oi:      Sum of all CE OI.
        total_pe_oi:      Sum of all PE OI.
        overall_pcr:      total_pe_oi / total_ce_oi.
    """

    entries: list[OIHeatmapEntry]
    max_ce_oi_strike: float | None
    max_pe_oi_strike: float | None
    total_ce_oi: int
    total_pe_oi: int
    overall_pcr: float | None


class OIChangeSignal(BaseModel):
    """OI change interpretation for a single strike.

    Attributes:
        strike:         Strike price.
        option_type:    "CE" or "PE".
        oi:             Current OI.
        oi_change:      OI change (positive = addition, negative = reduction).
        price_change:   Underlying price change context (up/down/flat).
        signal:         Interpretation label.
        signal_short:   Short code for colour-coding in the UI.
    """

    strike: float
    option_type: str
    oi:  int
    oi_change: int
    price_change: str  # "up", "down", "flat"
    signal: str
    signal_short: str  # "LB", "SC", "SB", "LU", "N"


# The native signal codes as the screener shows them: (label, short code).
_SIGNAL_LABELS: dict[str, tuple[str, str]] = {
    "LONG_BUILDUP": ("Long Build-up", "LB"),
    "SHORT_COVERING": ("Short Covering", "SC"),
    "SHORT_BUILDUP": ("Short Build-up", "SB"),
    "LONG_UNWINDING": ("Long Unwinding", "LU"),
    "OI_ADDITION": ("OI Addition", "OA"),
    "OI_REDUCTION": ("OI Reduction", "OR"),
    "PRICE_UP_FLAT_OI": ("Price Up, No OI", "N"),
    "PRICE_DOWN_FLAT_OI": ("Price Down, No OI", "N"),
    "NEUTRAL": ("Neutral", "N"),
}


def _classify_signal(price_change: str, oi_change: int) -> tuple[str, str]:
    """Map price direction and OI change to a trading signal.

    Args:
        price_change: "up", "down", or "flat".
        oi_change:    OI delta (positive, negative, or zero).

    Returns:
        Tuple of (signal_label, short_code).
    """
    return _SIGNAL_LABELS[chain_oi_signal(price_change, oi_change)]


class OIChangeAnalysis(BaseModel):
    """Full OI change analysis across all strikes.

    Attributes:
        signals:       Per-strike, per-option-type signal entries.
        long_buildups: Strikes showing long build-up.
        short_coverings: Strikes showing short covering.
        short_buildups:  Strikes showing short build-up.
        long_unwindings: Strikes showing long unwinding.
        summary:       Aggregate counts per signal type.
    """

    signals: list[OIChangeSignal]
    long_buildups: list[float]
    short_coverings: list[float]
    short_buildups: list[float]
    long_unwindings: list[float]
    summary: dict[str, int]


class UnusualOIEntry(BaseModel):
    """A strike/option-type combination with abnormal OI change.

    Attributes:
        strike:       Strike price.
        option_type:  "CE" or "PE".
        oi:           Current OI.
        oi_change:    OI change from previous session.
        change_pct:   OI change as a percentage of average absolute change.
        z_score:      Standard-deviations above/below average OI change.
        direction:    "addition" or "reduction".
    """

    strike: float
    option_type: str
    oi: int
    oi_change: int
    change_pct: float
    z_score: float
    direction: str


class SupportResistanceLevels(BaseModel):
    """Support and resistance levels derived from OI.

    Attributes:
        resistance_strike: Highest CE-OI strike (resistance).
        resistance_oi:     CE OI at resistance strike.
        support_strike:    Highest PE-OI strike (support).
        support_oi:        PE OI at support strike.
        secondary_resistance: Second-highest CE-OI strike.
        secondary_support:   Second-highest PE-OI strike.
    """

    resistance_strike: float | None
    resistance_oi: int | None
    support_strike: float | None
    support_oi: int | None
    secondary_resistance: float | None = None
    secondary_support: float | None = None


class OITrendEntry(BaseModel):
    """OI summary for one session in a multi-session trend.

    Attributes:
        session_idx:   Index (0 = oldest, n-1 = latest).
        total_ce_oi:   Sum of CE OI across all strikes.
        total_pe_oi:   Sum of PE OI across all strikes.
        overall_pcr:   Total PE OI / Total CE OI.
    """

    session_idx: int
    total_ce_oi: int
    total_pe_oi: int
    overall_pcr: float | None


# ---------------------------------------------------------------------------
# OIAnalytics
# ---------------------------------------------------------------------------


class OIAnalytics:
    """Enhanced Open Interest analytics operating on :class:`OISnapshot` lists.

    All methods are pure functions (no state, no I/O).  The caller is
    responsible for supplying snapshot data from the option chain or a cache.
    """

    # ------------------------------------------------------------------
    # OI Heatmap
    # ------------------------------------------------------------------

    def oi_heatmap(
        self,
        chain: list[OISnapshot],
        n_strikes: int = 20,
        spot: float | None = None,
    ) -> OIHeatmapData:
        """Generate heatmap data for OI across strikes.

        Selects the ``n_strikes`` strikes nearest to spot (or the most active
        if spot is not supplied), normalises OI values to a 0-100% scale, and
        flags the ATM strike.

        Args:
            chain:     List of :class:`OISnapshot` for all available strikes.
            n_strikes: Number of strikes to include in the heatmap (default 20).
            spot:      Current spot/futures price for ATM identification.

        Returns:
            :class:`OIHeatmapData` ready for the frontend heatmap widget.
        """
        heatmap = chain_oi_heatmap(chain, n_strikes, spot)
        return OIHeatmapData(
            entries=[OIHeatmapEntry(**entry) for entry in heatmap["entries"]],
            max_ce_oi_strike=heatmap["max_ce_oi_strike"],
            max_pe_oi_strike=heatmap["max_pe_oi_strike"],
            total_ce_oi=heatmap["total_ce_oi"],
            total_pe_oi=heatmap["total_pe_oi"],
            overall_pcr=heatmap["overall_pcr"],
        )

    # ------------------------------------------------------------------
    # OI Change Analysis
    # ------------------------------------------------------------------

    def oi_change_analysis(
        self,
        chain: list[OISnapshot],
        price_change: str = "flat",
    ) -> OIChangeAnalysis:
        """Analyse OI changes across strikes and classify each position.

        Interpretation logic:
        - Price up + OI up   → Long Build-up    (bullish)
        - Price up + OI down → Short Covering   (weakly bullish)
        - Price down + OI up → Short Build-up   (bearish)
        - Price down + OI down → Long Unwinding (weakly bearish)

        The ``price_change`` argument represents the direction of the
        underlying's move since the previous session.  Use "up", "down",
        or "flat".

        Args:
            chain:        List of :class:`OISnapshot` with ce_change / pe_change
                          populated from the previous session.
            price_change: Underlying price movement direction: "up", "down",
                          or "flat" (default "flat").

        Returns:
            :class:`OIChangeAnalysis` with per-strike signals and summary.
        """
        analysis = chain_oi_change_analysis(chain, price_change)
        signals: list[OIChangeSignal] = []
        for entry in analysis["signals"]:
            label, code = _SIGNAL_LABELS[entry["signal"]]
            signals.append(OIChangeSignal(
                strike=entry["strike"],
                option_type=entry["option_type"],
                oi=entry["oi"],
                oi_change=entry["oi_change"],
                price_change=price_change,
                signal=label,
                signal_short=code,
            ))
        return OIChangeAnalysis(
            signals=signals,
            long_buildups=analysis["long_buildups"],
            short_coverings=analysis["short_coverings"],
            short_buildups=analysis["short_buildups"],
            long_unwindings=analysis["long_unwindings"],
            summary={_SIGNAL_LABELS[signal][0]: count for signal, count in analysis["summary"]},
        )

    # ------------------------------------------------------------------
    # Support / Resistance from OI
    # ------------------------------------------------------------------

    def support_resistance_from_oi(
        self,
        chain: list[OISnapshot],
    ) -> SupportResistanceLevels:
        """Identify support and resistance levels from max OI strikes.

        Highest CE OI strike → resistance (call writers expect price cap).
        Highest PE OI strike → support (put writers expect price floor).

        Args:
            chain: List of :class:`OISnapshot`.

        Returns:
            :class:`SupportResistanceLevels` with primary and secondary levels.
        """
        return SupportResistanceLevels(**chain_support_resistance_levels(chain))

    # ------------------------------------------------------------------
    # Unusual OI Activity
    # ------------------------------------------------------------------

    def unusual_oi_activity(
        self,
        chain: list[OISnapshot],
        threshold: float = 2.0,
    ) -> list[UnusualOIEntry]:
        """Detect unusual OI changes using z-score analysis.

        A strike/option-type combination is flagged as unusual when its OI
        change z-score exceeds ``threshold`` (default 2.0 σ) above the mean
        absolute OI change across all strikes.

        Args:
            chain:     List of :class:`OISnapshot` with ce_change / pe_change set.
            threshold: Z-score threshold for flagging (default 2.0).

        Returns:
            List of :class:`UnusualOIEntry` sorted by |z_score| descending.
        """
        return [UnusualOIEntry(**entry) for entry in chain_unusual_oi(chain, threshold)]

    # ------------------------------------------------------------------
    # Multi-session OI Trend
    # ------------------------------------------------------------------

    def oi_trend(
        self,
        history: list[list[OISnapshot]],
        n_sessions: int = 5,
    ) -> dict[str, Any]:
        """Analyse OI trend across multiple sessions.

        Args:
            history:    List of :class:`OISnapshot` lists, one per session,
                        ordered oldest-to-newest.
            n_sessions: How many recent sessions to include (default 5).

        Returns:
            Dict with keys:
            - ``sessions`` (list[OITrendEntry]): Per-session totals.
            - ``ce_trend``  ("up" | "down" | "flat"): Direction of CE OI.
            - ``pe_trend``  ("up" | "down" | "flat"): Direction of PE OI.
            - ``pcr_trend`` ("up" | "down" | "flat"): Direction of PCR.
        """
        trend = chain_oi_trend(history, n_sessions)
        return {
            "sessions": [OITrendEntry(**session).model_dump() for session in trend["sessions"]],
            "ce_trend": trend["ce_trend"],
            "pe_trend": trend["pe_trend"],
            "pcr_trend": trend["pcr_trend"],
        }
