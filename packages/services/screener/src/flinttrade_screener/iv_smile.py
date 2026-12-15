"""IV smile curve extraction from option chain data.

The IV smile (or volatility smile/skew) shows how implied volatility varies
across strike prices for a single expiry. Key metrics:
- ATM IV: IV at the at-the-money strike.
- Skew: 25-delta put IV - 25-delta call IV. Positive skew = put skew (typical
  for equity indices — downside protection is more expensive than upside calls).
- Smile curvature: Wings have higher IV than ATM (V-shaped smile).

For Indian indices, the typical pattern is:
- Deep OTM puts (far below spot) have very high IV (crash risk premium).
- Calls are relatively cheaper OTM.
- This creates a negative / put skew.

The smile maths runs in the native core
(``flinttrade_core::options::chain::smile``).
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field

from flinttrade_native.chain import chain_iv_smile

from .option_chain import OptionChainSnapshot

logger = logging.getLogger("flinttrade.screener.iv_smile")


@dataclass
class IVSmilePoint:
    """IV smile data for a single strike.

    Attributes:
        strike_price: Strike price.
        moneyness: (strike - spot) / spot * 100 (percent).
        call_iv: Call IV at this strike (%).
        put_iv: Put IV at this strike (%).
        mid_iv: Average of call and put IV.
        call_delta: Call delta (0 to 1).
        put_delta: Put delta (-1 to 0).
    """

    strike_price: float = 0.0
    moneyness: float = 0.0
    call_iv: float = 0.0
    put_iv: float = 0.0
    mid_iv: float = 0.0
    call_delta: float = 0.0
    put_delta: float = 0.0


@dataclass
class IVSmileResult:
    """Complete IV smile analysis for a single expiry.

    Attributes:
        strikes: Strike prices in the chain.
        call_iv: Call IVs per strike (%, same order as strikes).
        put_iv: Put IVs per strike (%, same order as strikes).
        atm_iv: ATM IV (average of ATM call and put IV).
        atm_strike: Nearest-to-spot strike.
        skew: 25-delta put IV - 25-delta call IV (positive = put skew).
        points: Full smile data with moneyness and delta per strike.
        spot: Spot price used.
        expiry_date: Expiry label or date string.
    """

    strikes: list[float] = field(default_factory=list)
    call_iv: list[float] = field(default_factory=list)
    put_iv: list[float] = field(default_factory=list)
    atm_iv: float = 0.0
    atm_strike: float = 0.0
    skew: float = 0.0
    points: list[IVSmilePoint] = field(default_factory=list)
    spot: float = 0.0
    expiry_date: str = ""

    @property
    def has_put_skew(self) -> bool:
        """True if puts are more expensive than equivalent calls (normal for indices)."""
        return self.skew > 0


def calculate_iv_smile(
    snapshot: OptionChainSnapshot,
    spot: float,
    expiry_date: str = "",
) -> IVSmileResult:
    """Extract IV smile curve from an option chain snapshot.

    Args:
        snapshot: Full option chain snapshot with per-strike CE/PE IVs.
        spot: Current spot/futures price of the underlying.
        expiry_date: Expiry label or date string for annotation.

    Returns:
        IVSmileResult with IV per strike, ATM IV, skew, and full smile data.
    """
    smile = chain_iv_smile(snapshot.strikes, spot)
    points = [
        IVSmilePoint(
            strike_price=p["strike"],
            moneyness=p["moneyness"],
            call_iv=p["call_iv"],
            put_iv=p["put_iv"],
            mid_iv=p["mid_iv"],
            call_delta=p["call_delta"],
            put_delta=p["put_delta"],
        )
        for p in smile["points"]
    ]
    if not points:
        return IVSmileResult(spot=spot, expiry_date=expiry_date)
    return IVSmileResult(
        strikes=[p.strike_price for p in points],
        call_iv=[p.call_iv for p in points],
        put_iv=[p.put_iv for p in points],
        atm_iv=smile["atm_iv"],
        atm_strike=smile["atm_strike"],
        skew=smile["skew"],
        points=points,
        spot=spot,
        expiry_date=expiry_date,
    )
