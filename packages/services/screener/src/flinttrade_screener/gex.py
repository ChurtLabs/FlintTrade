"""Gamma Exposure (GEX) calculation for option chains.

GEX measures the aggregate gamma risk held by market makers (dealers).
Dealers are assumed to be short options (buying from retail), so:
- Call GEX is positive  (dealers long gamma on calls they've sold puts on)
- Put GEX is negative   (dealers short gamma on puts they've sold)

Formula (per strike), from the native core (``flinttrade_core::options::oi``):
    GEX = gamma * OI in units of the underlying * spot^2 / 100

Net GEX = sum(call_gex) + sum(put_gex)

Positive net GEX → dealers are long gamma → mean-reverting, stable market.
Negative net GEX → dealers are short gamma → trend-following, volatile market.

Open interest carries its unit (contracts, units or unknown). When the chain's
unit is unknown there is no GEX: the result is marked unavailable with a
reason code rather than a guessed number.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field

from flinttrade_native.options import options_gamma_exposure

from .option_chain import OptionChainSnapshot

logger = logging.getLogger("flinttrade.screener.gex")


@dataclass
class GEXStrike:
    """GEX components for a single strike."""

    strike_price: float = 0.0
    call_gex: float | None = None
    put_gex: float | None = None
    net_gex: float | None = None
    call_oi: int = 0
    put_oi: int = 0
    call_gamma: float = 0.0
    put_gamma: float = 0.0


@dataclass
class OIWall:
    """OI concentration acting as support or resistance."""

    strike_price: float = 0.0
    option_type: str = ""   # "CE" or "PE"
    oi: int = 0
    gex: float = 0.0


@dataclass
class GEXResult:
    """Full Gamma Exposure analysis result.

    Attributes:
        strikes: Per-strike GEX breakdown.
        total_call_gex: Sum of call-side GEX across all strikes.
        total_put_gex: Sum of put-side GEX across all strikes (negative).
        total_net_gex: Net dealer GEX (positive = long gamma / stable).
        top_gamma_strikes: Top 5 strikes by absolute net GEX (highest gamma exposure).
        oi_walls: Strikes with OI concentration acting as barriers.
        spot: Spot price used for calculation.
        lot_size: Lot size used for calculation.
    """

    strikes: list[GEXStrike] = field(default_factory=list)
    total_call_gex: float | None = None
    total_put_gex: float | None = None
    total_net_gex: float | None = None
    top_gamma_strikes: list[GEXStrike] = field(default_factory=list)
    oi_walls: list[OIWall] = field(default_factory=list)
    spot: float = 0.0
    lot_size: int = 0
    oi_unit: str = "UNKNOWN"
    unavailable_reason: str | None = None

    @property
    def available(self) -> bool:
        """Whether GEX could be computed (a known OI unit and a usable chain)."""
        return self.total_net_gex is not None

    @property
    def is_long_gamma(self) -> bool:
        """Dealers are long gamma — expect mean-reversion, stable price action."""
        return self.total_net_gex is not None and self.total_net_gex > 0

    @property
    def is_short_gamma(self) -> bool:
        """Dealers are short gamma — expect trending, volatile price action."""
        return self.total_net_gex is not None and self.total_net_gex < 0


def _detect_oi_walls(
    snapshot: OptionChainSnapshot,
    n: int = 3,
) -> list[OIWall]:
    """Identify top N OI concentration strikes as walls.

    Args:
        snapshot: Option chain snapshot with strike data.
        n: Number of top OI walls to return per side.

    Returns:
        List of OIWall entries sorted by OI descending.
    """
    walls: list[OIWall] = []

    sorted_ce = sorted(snapshot.strikes, key=lambda s: s.ce_oi, reverse=True)
    for s in sorted_ce[:n]:
        if s.ce_oi > 0:
            walls.append(OIWall(
                strike_price=s.strike_price,
                option_type="CE",
                oi=s.ce_oi,
                gex=0.0,
            ))

    sorted_pe = sorted(snapshot.strikes, key=lambda s: s.pe_oi, reverse=True)
    for s in sorted_pe[:n]:
        if s.pe_oi > 0:
            walls.append(OIWall(
                strike_price=s.strike_price,
                option_type="PE",
                oi=s.pe_oi,
                gex=0.0,
            ))

    return walls


OI_UNIT_UNKNOWN = "OI_UNIT_UNKNOWN"
NO_LOT_SIZE = "NO_LOT_SIZE"
NO_STRIKES = "NO_STRIKES"
NOT_COMPUTABLE = "NOT_COMPUTABLE"


def calculate_gex(
    snapshot: OptionChainSnapshot,
    spot: float,
    lot_size: int,
) -> GEXResult:
    """Calculate Gamma Exposure (GEX) from an option chain snapshot.

    GEX per strike (native core):
        call_gex =  gamma * CE OI in units * spot^2 / 100  (positive)
        put_gex  = -gamma * PE OI in units * spot^2 / 100  (negative)

    Args:
        snapshot: Full option chain snapshot with gamma and OI per strike, and
            the unit its OI is in (``snapshot.oi_unit``).
        spot: Current spot/futures price of the underlying.
        lot_size: Contract lot size. Example: 65 for a NIFTY contract, 30 for a BANKNIFTY contract.

    Returns:
        GEXResult with per-strike breakdown, totals, and key levels; with the
        GEX figures ``None`` and ``unavailable_reason`` set when the OI unit is
        unknown or the chain cannot give an answer.
    """
    oi_walls = _detect_oi_walls(snapshot)
    base = {"spot": spot, "lot_size": lot_size, "oi_unit": snapshot.oi_unit, "oi_walls": oi_walls}
    plain = [
        GEXStrike(strike_price=s.strike_price, call_oi=s.ce_oi, put_oi=s.pe_oi,
                  call_gamma=s.ce_gamma, put_gamma=s.pe_gamma)
        for s in snapshot.strikes
    ]
    if not snapshot.strikes or spot <= 0:
        return GEXResult(strikes=plain, unavailable_reason=NO_STRIKES, **base)
    if lot_size <= 0:
        return GEXResult(strikes=plain, unavailable_reason=NO_LOT_SIZE, **base)

    rows = [(s.strike_price, s.ce_gamma, s.pe_gamma, s.ce_oi, s.pe_oi) for s in snapshot.strikes]
    try:
        exposure = options_gamma_exposure(rows, snapshot.oi_unit, spot, lot_size)
    except (OverflowError, ValueError):  # negative open interest, an unknown unit code
        return GEXResult(strikes=plain, unavailable_reason=NOT_COMPUTABLE, **base)
    if exposure is None:
        reason = OI_UNIT_UNKNOWN if snapshot.oi_unit == "UNKNOWN" else NOT_COMPUTABLE
        return GEXResult(strikes=plain, unavailable_reason=reason, **base)

    gex_strikes = [
        GEXStrike(strike_price=line.strike_price, call_gex=call, put_gex=put, net_gex=net,
                  call_oi=line.call_oi, put_oi=line.put_oi, call_gamma=line.call_gamma, put_gamma=line.put_gamma)
        for line, (_strike, call, put, net) in zip(plain, exposure["strikes"], strict=True)  # type: ignore[call-overload]
    ]

    # Top 5 gamma strikes by absolute net GEX
    top_gamma = sorted(gex_strikes, key=lambda g: abs(g.net_gex or 0.0), reverse=True)[:5]

    return GEXResult(
        strikes=gex_strikes,
        total_call_gex=float(exposure["total_call"]),  # type: ignore[arg-type]
        total_put_gex=float(exposure["total_put"]),  # type: ignore[arg-type]
        total_net_gex=float(exposure["total_net"]),  # type: ignore[arg-type]
        top_gamma_strikes=top_gamma,
        **base,
    )
