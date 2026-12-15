"""Implied Volatility analysis — skew, smile, percentile, term structure.

All functions operate on option chain data. No direct API calls — the
option_chain module handles fetching. The maths runs in the native core
(``flinttrade_core::options::chain::smile``).
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field

from flinttrade_native.chain import chain_iv_percentile, chain_iv_skew, chain_iv_term_structure

from .option_chain import OptionChainSnapshot

logger = logging.getLogger("flinttrade.screener.iv_analysis")


@dataclass
class IVSkewPoint:
    """Single point in an IV skew chart."""

    strike_price: float = 0.0
    ce_iv: float = 0.0
    pe_iv: float = 0.0
    moneyness: float = 0.0  # strike / spot — <1 ITM calls, >1 OTM calls


@dataclass
class IVSkewResult:
    """IV across strikes for a given expiry (skew/smile)."""

    underlying: str = ""
    spot_price: float = 0.0
    atm_iv: float = 0.0
    points: list[IVSkewPoint] = field(default_factory=list)

    @property
    def skew_slope(self) -> float:
        """Approximate skew slope: IV difference between OTM puts and OTM calls.

        Positive = put skew (typical equity markets).
        """
        if len(self.points) < 3:
            return 0.0
        sorted_pts = sorted(self.points, key=lambda p: p.strike_price)
        lowest = sorted_pts[0]
        highest = sorted_pts[-1]
        return lowest.pe_iv - highest.ce_iv


@dataclass
class IVPercentileResult:
    """IV percentile — where current IV sits in historical range."""

    current_iv: float = 0.0
    iv_history: list[float] = field(default_factory=list)
    percentile: float = 0.0     # 0-100
    iv_rank: float = 0.0        # (current - min) / (max - min) * 100
    iv_min: float = 0.0
    iv_max: float = 0.0
    iv_mean: float = 0.0

    @property
    def is_high(self) -> bool:
        """IV > 80th percentile."""
        return self.percentile > 80

    @property
    def is_low(self) -> bool:
        """IV < 20th percentile."""
        return self.percentile < 20


@dataclass
class IVTermPoint:
    """Single point in IV term structure."""

    expiry: str = ""
    days_to_expiry: int = 0
    atm_ce_iv: float = 0.0
    atm_pe_iv: float = 0.0
    avg_iv: float = 0.0


@dataclass
class IVTermStructure:
    """IV across expiries for ATM strike (term structure)."""

    underlying: str = ""
    points: list[IVTermPoint] = field(default_factory=list)

    @property
    def is_contango(self) -> bool:
        """Near-term IV < far-term IV (normal term structure)."""
        if len(self.points) < 2:
            return False
        return self.points[0].avg_iv < self.points[-1].avg_iv

    @property
    def is_backwardation(self) -> bool:
        """Near-term IV > far-term IV (inverted — event expected)."""
        if len(self.points) < 2:
            return False
        return self.points[0].avg_iv > self.points[-1].avg_iv


class IVAnalysis:
    """Implied Volatility analysis on option chain data.

    Usage::

        iv = IVAnalysis()
        skew = iv.skew(snapshot)
        percentile = iv.iv_percentile(current_iv=18.5, history=[12, 14, 16, 18, 20, 22, 25])
    """

    # ------------------------------------------------------------------
    # IV Skew / Smile
    # ------------------------------------------------------------------

    @staticmethod
    def skew(
        snapshot: OptionChainSnapshot,
        num_strikes: int = 10,
    ) -> IVSkewResult:
        """Build IV skew data across strikes near ATM.

        Returns IV for each strike along with moneyness.
        """
        spot = snapshot.spot_price
        skew = chain_iv_skew(snapshot.strikes_near_atm(num_strikes), spot, snapshot.atm_strike)
        return IVSkewResult(
            underlying=snapshot.underlying,
            spot_price=spot,
            atm_iv=skew["atm_iv"],
            points=[
                IVSkewPoint(strike_price=p["strike"], ce_iv=p["ce_iv"], pe_iv=p["pe_iv"], moneyness=p["moneyness"])
                for p in skew["points"]
            ],
        )

    # ------------------------------------------------------------------
    # IV Percentile / Rank
    # ------------------------------------------------------------------

    @staticmethod
    def iv_percentile(
        current_iv: float,
        history: list[float],
    ) -> IVPercentileResult:
        """Calculate IV percentile and IV rank.

        IV Percentile = % of historical readings below current IV.
        IV Rank = (current - min) / (max - min) * 100.
        """
        if not history:
            return IVPercentileResult(current_iv=current_iv)
        figures = chain_iv_percentile(current_iv, history)
        return IVPercentileResult(
            current_iv=current_iv,
            iv_history=history,
            percentile=figures["percentile"],
            iv_rank=figures["iv_rank"],
            iv_min=figures["iv_min"],
            iv_max=figures["iv_max"],
            iv_mean=figures["iv_mean"],
        )

    # ------------------------------------------------------------------
    # IV Term Structure
    # ------------------------------------------------------------------

    @staticmethod
    def term_structure(
        snapshots: list[tuple[str, int, OptionChainSnapshot]],
    ) -> IVTermStructure:
        """Build IV term structure from multiple expiry snapshots.

        Each tuple: (expiry_label, days_to_expiry, snapshot)
        """
        if not snapshots:
            return IVTermStructure()
        term = chain_iv_term_structure([(dte, _atm_ivs(snap)) for _expiry, dte, snap in snapshots])
        points = [
            IVTermPoint(
                expiry=snapshots[p["index"]][0],
                days_to_expiry=snapshots[p["index"]][1],
                atm_ce_iv=p["atm_ce_iv"],
                atm_pe_iv=p["atm_pe_iv"],
                avg_iv=p["avg_iv"],
            )
            for p in term["points"]
        ]
        return IVTermStructure(underlying=snapshots[0][2].underlying, points=points)

    # ------------------------------------------------------------------
    # ATM IV shortcut
    # ------------------------------------------------------------------

    @staticmethod
    def atm_iv(snapshot: OptionChainSnapshot) -> float:
        """Get ATM IV as average of ATM CE and PE IV."""
        ivs = _atm_ivs(snapshot)
        if ivs is None:
            return 0.0
        return chain_iv_term_structure([(0.0, ivs)])["points"][0]["avg_iv"]


def _atm_ivs(snapshot: OptionChainSnapshot) -> tuple[float, float] | None:
    """The ATM strike's call and put IV, or None when the chain lacks it."""
    atm = snapshot.get_strike(snapshot.atm_strike)
    return (atm.ce_iv, atm.pe_iv) if atm else None
