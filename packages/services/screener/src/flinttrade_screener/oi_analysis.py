"""Open Interest analysis — PCR, Max Pain, OI change, support/resistance, OI spurt.

All functions operate on OptionChainSnapshot from option_chain.py — no direct
API calls. The option_chain module handles fetching. The maths runs in the
native core (``flinttrade_core::options::chain::positioning`` and
``flinttrade_core::options::oi``); this module builds the screener's results.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field

from flinttrade_native.chain import (
    chain_oi_change,
    chain_oi_spurt,
    chain_pcr,
    chain_support_resistance,
    chain_top_oi_strikes,
)
from flinttrade_native.options import options_max_pain

from .option_chain import OptionChainSnapshot, StrikeData

logger = logging.getLogger("flinttrade.screener.oi_analysis")

MAX_PAIN_OI_UNIT_UNKNOWN = "OI_UNIT_UNKNOWN"
MAX_PAIN_NO_LOT_SIZE = "NO_LOT_SIZE"
MAX_PAIN_NO_OI = "NO_OPEN_INTEREST"
MAX_PAIN_NOT_COMPUTABLE = "NOT_COMPUTABLE"


@dataclass
class PCRResult:
    """Put-Call Ratio result."""

    pcr_oi: float | None = None         # Total Put OI / Total Call OI
    pcr_volume: float | None = None     # Total Put Volume / Total Call Volume
    total_ce_oi: int = 0
    total_pe_oi: int = 0
    total_ce_volume: int = 0
    total_pe_volume: int = 0

    @property
    def sentiment(self) -> str:
        """Market sentiment based on PCR OI.

        PCR > 1.0 → Bullish (more puts = hedging/support)
        PCR < 0.7 → Bearish (more calls = resistance)
        0.7-1.0   → Neutral
        Missing call OI denominator → Unavailable
        """
        if self.pcr_oi is None:
            return "UNAVAILABLE"
        if self.pcr_oi > 1.0:
            return "BULLISH"
        if self.pcr_oi < 0.7:
            return "BEARISH"
        return "NEUTRAL"


@dataclass
class MaxPainResult:
    """Max Pain calculation result.

    ``max_pain_strike`` and ``total_loss_at_max_pain`` are ``None`` when there
    is no answer (an unknown open-interest unit, no lot size, no open
    interest), with the code in ``unavailable_reason``. Losses are in price
    times units of the underlying.
    """

    max_pain_strike: float | None = None
    total_loss_at_max_pain: float | None = None
    # Loss at each strike for visualisation
    strike_losses: list[dict[str, float]] = field(default_factory=list)
    unavailable_reason: str | None = None

    @property
    def available(self) -> bool:
        return self.max_pain_strike is not None


@dataclass
class OIChangeEntry:
    """OI change for a single strike."""

    strike_price: float = 0.0
    ce_oi: int = 0
    ce_oi_prev: int | None = None
    ce_oi_change: int | None = None
    pe_oi: int = 0
    pe_oi_prev: int | None = None
    pe_oi_change: int | None = None

    @property
    def ce_writing(self) -> bool:
        """Fresh call writing (OI increase)."""
        return self.ce_oi_change is not None and self.ce_oi_change > 0

    @property
    def pe_writing(self) -> bool:
        """Fresh put writing (OI increase)."""
        return self.pe_oi_change is not None and self.pe_oi_change > 0

    @property
    def ce_unwinding(self) -> bool:
        """Call unwinding (OI decrease)."""
        return self.ce_oi_change is not None and self.ce_oi_change < 0

    @property
    def pe_unwinding(self) -> bool:
        """Put unwinding (OI decrease)."""
        return self.pe_oi_change is not None and self.pe_oi_change < 0


@dataclass
class SupportResistance:
    """Support and resistance levels derived from OI."""

    resistance_strike: float | None = None  # Highest positive call OI
    resistance_oi: int | None = None
    support_strike: float | None = None     # Highest positive put OI
    support_oi: int | None = None


@dataclass
class OISpurtEntry:
    """Strike with abnormal OI change."""

    strike_price: float
    option_type: str  # "CE" or "PE"
    oi: int
    oi_change: int
    change_pct: float


class OIAnalysis:
    """Open Interest analysis on an OptionChainSnapshot.

    Usage::

        oi = OIAnalysis()
        pcr = oi.pcr(snapshot)
        max_pain = oi.max_pain(snapshot, lot_size=65)
        sr = oi.support_resistance(snapshot)
    """

    # ------------------------------------------------------------------
    # PCR
    # ------------------------------------------------------------------

    @staticmethod
    def pcr(snapshot: OptionChainSnapshot) -> PCRResult:
        """Calculate Put-Call Ratio from the option chain."""
        pcr = chain_pcr(snapshot.strikes)
        return PCRResult(
            pcr_oi=pcr["pcr_oi"],
            pcr_volume=pcr["pcr_volume"],
            total_ce_oi=pcr["total_ce_oi"],
            total_pe_oi=pcr["total_pe_oi"],
            total_ce_volume=pcr["total_ce_volume"],
            total_pe_volume=pcr["total_pe_volume"],
        )

    # ------------------------------------------------------------------
    # Max Pain
    # ------------------------------------------------------------------

    @staticmethod
    def max_pain(snapshot: OptionChainSnapshot, lot_size: int | None) -> MaxPainResult:
        """Calculate the Max Pain strike with the native core.

        Max Pain is the strike where the intrinsic value owed to all option
        holders at expiry is least, trying each listed strike as the
        settlement price (ties go to the first strike in the chain). Open
        interest is read in ``snapshot.oi_unit``; an unknown unit or a
        missing lot size gives no answer rather than a guess.
        """
        strikes = snapshot.strikes
        if not strikes:
            return MaxPainResult(unavailable_reason=MAX_PAIN_NO_OI)
        if lot_size is None or lot_size <= 0:
            return MaxPainResult(unavailable_reason=MAX_PAIN_NO_LOT_SIZE)
        rows = [(s.strike_price, s.ce_oi, s.pe_oi) for s in strikes]
        try:
            pain = options_max_pain(rows, snapshot.oi_unit, lot_size)
        except (OverflowError, ValueError):  # negative open interest, an unknown unit code
            return MaxPainResult(unavailable_reason=MAX_PAIN_NOT_COMPUTABLE)
        if pain is None:
            if snapshot.oi_unit == "UNKNOWN":
                return MaxPainResult(unavailable_reason=MAX_PAIN_OI_UNIT_UNKNOWN)
            if sum(s.ce_oi + s.pe_oi for s in strikes) <= 0:
                return MaxPainResult(unavailable_reason=MAX_PAIN_NO_OI)
            return MaxPainResult(unavailable_reason=MAX_PAIN_NOT_COMPUTABLE)
        return MaxPainResult(
            max_pain_strike=float(pain["strike"]),  # type: ignore[arg-type]
            total_loss_at_max_pain=float(pain["payout"]),  # type: ignore[arg-type]
            strike_losses=[
                {"strike": strike, "total_loss": payout}
                for strike, payout in pain["payouts"]  # type: ignore[attr-defined]
            ],
        )

    # ------------------------------------------------------------------
    # OI Change
    # ------------------------------------------------------------------

    @staticmethod
    def oi_change(
        current: OptionChainSnapshot,
        previous: OptionChainSnapshot,
    ) -> list[OIChangeEntry]:
        """Compare two snapshots to find OI changes per strike."""
        return [
            OIChangeEntry(
                strike_price=c["strike"],
                ce_oi=c["ce_oi"],
                ce_oi_prev=c["ce_oi_prev"],
                ce_oi_change=c["ce_oi_change"],
                pe_oi=c["pe_oi"],
                pe_oi_prev=c["pe_oi_prev"],
                pe_oi_change=c["pe_oi_change"],
            )
            for c in chain_oi_change(current.strikes, previous.strikes)
        ]

    # ------------------------------------------------------------------
    # Support / Resistance from OI
    # ------------------------------------------------------------------

    @staticmethod
    def support_resistance(snapshot: OptionChainSnapshot) -> SupportResistance:
        """Derive support and resistance from OI.

        Highest Call OI strike → Resistance (writers expect price won't go above)
        Highest Put OI strike → Support (writers expect price won't go below)
        """
        return SupportResistance(**chain_support_resistance(snapshot.strikes))

    # ------------------------------------------------------------------
    # OI Spurt Detection
    # ------------------------------------------------------------------

    @staticmethod
    def oi_spurt(
        current: OptionChainSnapshot,
        previous: OptionChainSnapshot,
        threshold_pct: float = 20.0,
    ) -> list[OISpurtEntry]:
        """Detect strikes with OI change above a threshold percentage.

        Args:
            threshold_pct: minimum OI change % to flag (default 20%).
        """
        return [
            OISpurtEntry(
                strike_price=s["strike"],
                option_type=s["option_type"],
                oi=s["oi"],
                oi_change=s["oi_change"],
                change_pct=s["change_pct"],
            )
            for s in chain_oi_spurt(current.strikes, previous.strikes, threshold_pct)
        ]

    # ------------------------------------------------------------------
    # Multi-strike comparison
    # ------------------------------------------------------------------

    @staticmethod
    def top_oi_strikes(
        snapshot: OptionChainSnapshot,
        n: int = 5,
    ) -> dict[str, list[StrikeData]]:
        """Get top N strikes by OI for both CE and PE."""
        strikes = snapshot.strikes
        top = chain_top_oi_strikes(strikes, n)
        return {
            "top_ce_oi": [strikes[i] for i in top["top_ce"]],
            "top_pe_oi": [strikes[i] for i in top["top_pe"]],
        }
