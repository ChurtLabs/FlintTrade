"""Gamma Density analytics (DP2).

Computes the "Gamma Density" view (inspired by Vtrender's Gamma Density chart),
ported natively onto FlintTrade's own option-chain snapshot and the native
Black-76 Greeks — no broker call, no external ``opengreeks`` dependency:

  * **Density (Γ×OI)** — per-strike dealer gamma exposure = option gamma × open
    interest, summed across CE and PE legs. The headline curve.
  * **Convexity Zone** — the ±1σ / ±2σ expected-move band around spot, derived
    from ATM IV. Marks where price is statistically expected to gravitate.

Two horizons are returned so the UI can show side-by-side panels:

  * **To Expiry** — density from the snapshot's own greeks (computed at the
    chain's days-to-expiry horizon). The terminal pin/gravity view.
  * **Intraday** — density from gamma recomputed at a one-day horizon
    (per-strike IV, Black-76 on the forward from put-call parity on the same
    chain, discounted at the dated 91-day Treasury bill rate). Sharpens the
    ATM gamma wall — today's hedging pressure. Without a rate or a forward
    the intraday density is ``None`` with a reason code.

Reuses :class:`OptionChainSnapshot` (already carries per-strike OI, IV and
gamma) so there is no extra broker fetch beyond the single option-chain call the
GEX endpoint already makes. The density, bands and peaks are computed by the
native core (``flinttrade_core::options::chain::gamma``).
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Any

from flinttrade_native.chain import chain_gamma_density

from flinttrade_core.risk_free_rate import RATE_NOT_SET, RiskFreeRate

FORWARD_UNAVAILABLE = "FORWARD_UNAVAILABLE"


@dataclass
class GammaDensityStrike:
    """Per-strike gamma density at both horizons."""

    strike: float = 0.0
    ce_oi: int = 0
    pe_oi: int = 0
    iv: float = 0.0  # blended strike IV, percent
    density_intraday: float | None = 0.0  # None when the intraday view is unavailable
    density_expiry: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        """Return a JSON-serialisable dictionary."""
        return asdict(self)


@dataclass
class ExpectedMoveBand:
    """±1σ / ±2σ expected-move levels around spot (the convexity zone)."""

    sigma_move: float = 0.0
    one_sigma_low: float = 0.0
    one_sigma_high: float = 0.0
    two_sigma_low: float = 0.0
    two_sigma_high: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        """Return a JSON-serialisable dictionary."""
        return asdict(self)


@dataclass
class GammaDensityResult:
    """Full gamma density payload for an underlying / expiry."""

    underlying: str = ""
    exchange: str = ""
    spot_price: float = 0.0
    atm_strike: float = 0.0
    atm_iv: float = 0.0  # percent
    dte_days: float = 0.0
    peak_intraday_strike: float | None = None
    peak_expiry_strike: float | None = None
    intraday_band: ExpectedMoveBand = field(default_factory=ExpectedMoveBand)
    expiry_band: ExpectedMoveBand = field(default_factory=ExpectedMoveBand)
    strikes: list[GammaDensityStrike] = field(default_factory=list)
    forward: float | None = None
    forward_source: str | None = None
    rate: float | None = None
    rate_applies_from: str | None = None
    intraday_unavailable_reason: str | None = None

    def to_dict(self) -> dict[str, Any]:
        """Return a JSON-serialisable dictionary."""
        return {
            "underlying": self.underlying,
            "exchange": self.exchange,
            "spot_price": self.spot_price,
            "atm_strike": self.atm_strike,
            "atm_iv": self.atm_iv,
            "dte_days": self.dte_days,
            "peak_intraday_strike": self.peak_intraday_strike,
            "peak_expiry_strike": self.peak_expiry_strike,
            "intraday_band": self.intraday_band.to_dict(),
            "expiry_band": self.expiry_band.to_dict(),
            "strikes": [s.to_dict() for s in self.strikes],
            "forward": self.forward,
            "forward_source": self.forward_source,
            "rate": self.rate,
            "rate_applies_from": self.rate_applies_from,
            "intraday_unavailable_reason": self.intraday_unavailable_reason,
        }


def calculate_gamma_density(
    snapshot: Any,
    spot: float,
    dte_days: float,
    rate: RiskFreeRate | None,
    rate_reason: str | None = None,
) -> GammaDensityResult:
    """Calculate the gamma density surface from an option-chain snapshot.

    Args:
        snapshot: An :class:`OptionChainSnapshot` carrying per-strike OI, IV and
            gamma (the same object the GEX endpoint builds).
        spot: Current spot price of the underlying.
        dte_days: Calendar days to expiry (used for the to-expiry horizon and
            both expected-move bands).
        rate: The dated risk-free rate (91-day Treasury bill yield), or None
            when it is not set.
        rate_reason: The code saying why there is no rate.

    Returns:
        A :class:`GammaDensityResult` with per-strike density at both horizons,
        the convexity-zone bands, and the peak-density strikes. Returns an empty
        result if the snapshot has no strikes or spot is non-positive.
    """
    strikes = getattr(snapshot, "strikes", None) or []
    atm_strike = float(getattr(snapshot, "atm_strike", 0.0) or 0.0)
    density = chain_gamma_density(
        strikes,
        atm_strike,
        spot,
        dte_days,
        None if rate is None else rate.rate,
        None if rate is None else rate.rate_from,
    )
    if density is None:
        return GammaDensityResult(
            underlying=getattr(snapshot, "underlying", ""),
            exchange=getattr(snapshot, "exchange", ""),
            spot_price=round(spot, 2) if spot > 0 else 0.0,
            dte_days=round(dte_days, 2),
        )
    reason = density["intraday_unavailable_reason"]
    if rate is None:
        reason = rate_reason or RATE_NOT_SET
    return GammaDensityResult(
        underlying=getattr(snapshot, "underlying", ""),
        exchange=getattr(snapshot, "exchange", ""),
        spot_price=round(spot, 2),
        atm_strike=density["atm_strike"],
        atm_iv=density["atm_iv"],
        dte_days=round(dte_days, 2),
        peak_intraday_strike=density["peak_intraday_strike"],
        peak_expiry_strike=density["peak_expiry_strike"],
        intraday_band=ExpectedMoveBand(**density["intraday_band"]),
        expiry_band=ExpectedMoveBand(**density["expiry_band"]),
        strikes=[GammaDensityStrike(**s) for s in density["strikes"]],
        forward=density["forward"],
        forward_source=density["forward_source"],
        rate=None if rate is None else rate.rate,
        rate_applies_from=None if rate is None else rate.rate_from,
        intraday_unavailable_reason=reason,
    )
