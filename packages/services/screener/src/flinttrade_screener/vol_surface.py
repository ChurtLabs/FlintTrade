"""Volatility surface interpolation from multi-expiry option chains.

Builds a 3-D implied volatility surface:
    x-axis: strike prices (moneyness relative to spot)
    y-axis: days to expiry (DTE)
    z-axis: implied volatility (%)

The surface is constructed by:
1. Collecting per-strike IVs for each expiry: the broker's own IV where the
   chain carries one, else the native Black-76 implied volatility of the
   option's price (calls as calls, puts as puts) on the forward that put-call
   parity gives from the same chain, discounted at the dated 91-day Treasury
   bill rate. A price with no implied volatility gets ``None`` and the native
   reason code, never a number.
2. Interpolating each expiry's IVs linearly onto one strike grid.
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field

from flinttrade_native.options import options_forward, options_implied_volatility, options_years_from_days

from flinttrade_core.risk_free_rate import RATE_NOT_SET, RiskFreeRate

logger = logging.getLogger("flinttrade.screener.vol_surface")

FORWARD_UNAVAILABLE = "FORWARD_UNAVAILABLE"
NO_PRICE = "NO_PRICE"


def chain_forward(
    rows: list[dict], years: float, rate: RiskFreeRate
) -> tuple[float, str] | None:
    """The forward from put-call parity on a chain's call and put prices."""
    quotes = [
        (float(row.get("strike", 0) or 0), float(row.get("ce_ltp", 0) or 0), float(row.get("pe_ltp", 0) or 0))
        for row in rows
    ]
    return options_forward(years, rate.rate, rate_from=rate.rate_from, quotes=quotes)


def implied_volatility_pct(
    kind: str, price: float, forward: float, strike: float, years: float, rate: RiskFreeRate
) -> tuple[float | None, str | None]:
    """Native Black-76 implied volatility in percent, or ``(None, reason)``."""
    if price <= 0:
        return None, NO_PRICE
    vol, reason = options_implied_volatility(kind, price, forward, strike, years, rate.rate, rate_from=rate.rate_from)
    return (None, reason) if vol is None else (vol * 100.0, None)


# ---------------------------------------------------------------------------
# Data models
# ---------------------------------------------------------------------------

@dataclass
class ExpiryIVCurve:
    """IV curve for a single expiry.

    Attributes:
        expiry_label: Human-readable expiry label (e.g. '26MAR26').
        dte: Days to expiry.
        strikes: Strike prices in the chain.
        call_ivs: Call IVs per strike (percent), ``None`` where there is none.
        put_ivs: Put IVs per strike (percent), ``None`` where there is none.
        call_iv_reasons: Why each missing call IV is missing (a code).
        put_iv_reasons: Why each missing put IV is missing (a code).
        atm_iv: ATM IV for this expiry (average of ATM call/put IV), or None.
        forward: The forward the IVs were solved on, when any were solved.
        forward_source: Where the forward came from (``PUT_CALL_PARITY``).
    """

    expiry_label: str = ""
    dte: int = 0
    strikes: list[float] = field(default_factory=list)
    call_ivs: list[float | None] = field(default_factory=list)
    put_ivs: list[float | None] = field(default_factory=list)
    call_iv_reasons: list[str | None] = field(default_factory=list)
    put_iv_reasons: list[str | None] = field(default_factory=list)
    atm_iv: float | None = None
    forward: float | None = None
    forward_source: str | None = None

    @property
    def has_iv(self) -> bool:
        return any(iv is not None for iv in (*self.call_ivs, *self.put_ivs))


@dataclass
class VolSurfaceResult:
    """3-D implied volatility surface result.

    Attributes:
        strikes: Strike prices (x-axis of the surface grid).
        expiries_dte: Days-to-expiry for each expiry (y-axis).
        expiry_labels: Human-readable expiry labels.
        iv_matrix: 2-D IV grid, shape [len(expiries_dte)][len(strikes)].
                   iv_matrix[i][j] = IV at expiry i and strike j.
        atm_ivs: ATM IV per expiry (term structure).
        spot: Spot price used for calculation.
        curves: Per-expiry IV curves (raw data before interpolation), only
            those with at least one IV.
        unavailable_expiries: Expiries left out because no strike had an IV.
    """

    strikes: list[float] = field(default_factory=list)
    expiries_dte: list[int] = field(default_factory=list)
    expiry_labels: list[str] = field(default_factory=list)
    iv_matrix: list[list[float]] = field(default_factory=list)
    atm_ivs: list[float | None] = field(default_factory=list)
    spot: float = 0.0
    curves: list[ExpiryIVCurve] = field(default_factory=list)
    unavailable_expiries: list[str] = field(default_factory=list)


# ---------------------------------------------------------------------------
# Chain data type alias
# ---------------------------------------------------------------------------

# chains_by_expiry: dict mapping expiry label -> chain data dict:
#   {
#       "dte": int,
#       "spot": float,
#       "strikes": list[dict] with keys: strike, ce_ltp, pe_ltp, ce_iv, pe_iv
#   }
ChainsByExpiry = dict[str, dict]


def _blend(call_iv: float | None, put_iv: float | None) -> float | None:
    """The average of the call and put IVs present, or None."""
    present = [iv for iv in (call_iv, put_iv) if iv is not None]
    return sum(present) / len(present) if present else None


def _extract_iv_curve(
    expiry_label: str,
    expiry_data: dict,
    spot: float,
    rate: RiskFreeRate | None,
    rate_reason: str | None = None,
) -> ExpiryIVCurve:
    """Extract an IV curve for a single expiry from chain data.

    Args:
        expiry_label: Expiry label string.
        expiry_data: Dict with 'dte', 'spot', and 'strikes' keys.
        spot: Spot price of the underlying.
        rate: The dated risk-free rate, or None when it is not set.
        rate_reason: The code saying why there is no rate.

    Returns:
        ExpiryIVCurve with per-strike IVs.
    """
    dte = int(expiry_data.get("dte", 0))
    years = options_years_from_days(max(dte, 1))  # at least 1 day
    chain_spot = float(expiry_data.get("spot", spot)) or spot
    rows = [row for row in expiry_data.get("strikes", []) if float(row.get("strike", 0)) > 0]

    # The forward is solved only when a broker IV is missing.
    needs_solving = any(float(row.get("ce_iv", 0)) <= 0 or float(row.get("pe_iv", 0)) <= 0 for row in rows)
    forward: float | None = None
    source: str | None = None
    no_iv_reason: str | None = None
    if needs_solving:
        if rate is None:
            no_iv_reason = rate_reason or RATE_NOT_SET
        elif (chosen := chain_forward(rows, years, rate)) is None:
            no_iv_reason = FORWARD_UNAVAILABLE
        else:
            forward, source = chosen

    curve = ExpiryIVCurve(expiry_label=expiry_label, dte=dte, forward=forward, forward_source=source)
    atm_distance = float("inf")
    centre = forward if forward is not None else chain_spot

    for row in rows:
        k = float(row.get("strike", 0))
        sides: list[tuple[float | None, str | None]] = []
        for kind, iv_key, ltp_key in (("CE", "ce_iv", "ce_ltp"), ("PE", "pe_iv", "pe_ltp")):
            broker_iv = float(row.get(iv_key, 0))
            if broker_iv > 0:
                sides.append((broker_iv, None))  # Prefer the broker's own IV
            elif forward is None or rate is None:
                sides.append((None, no_iv_reason))
            else:
                sides.append(implied_volatility_pct(kind, float(row.get(ltp_key, 0)), forward, k, years, rate))
        (ce_iv, ce_reason), (pe_iv, pe_reason) = sides

        curve.strikes.append(k)
        curve.call_ivs.append(ce_iv)
        curve.put_ivs.append(pe_iv)
        curve.call_iv_reasons.append(ce_reason)
        curve.put_iv_reasons.append(pe_reason)

        dist = abs(k - centre)
        if dist < atm_distance:
            atm_distance = dist
            curve.atm_iv = _blend(ce_iv, pe_iv)

    return curve


def _build_iv_matrix(
    curves: list[ExpiryIVCurve],
    target_strikes: list[float],
) -> list[list[float]]:
    """Build the 2-D IV grid using linear interpolation per expiry.

    Each curve's IVs (the average of call and put where both exist) are
    interpolated onto the common grid over the strikes that have an IV;
    outside that range the nearest boundary IV is used.

    Args:
        curves: ExpiryIVCurve objects with at least one IV each.
        target_strikes: Common strike grid for the surface x-axis.

    Returns:
        2-D list of shape [n_expiries][n_strikes] with IV values.
    """
    matrix: list[list[float]] = []
    for curve in curves:
        points = [
            (k, iv)
            for k, c, p in zip(curve.strikes, curve.call_ivs, curve.put_ivs, strict=True)
            if (iv := _blend(c, p)) is not None
        ]
        src_strikes = [k for k, _ in points]
        src_ivs = [iv for _, iv in points]
        matrix.append([round(_interp1d(src_strikes, src_ivs, k), 4) for k in target_strikes])
    return matrix


def _interp1d(
    xs: list[float],
    ys: list[float],
    x: float,
) -> float:
    """Linear interpolation / nearest-boundary extrapolation.

    Args:
        xs: Sorted x-values.
        ys: Corresponding y-values.
        x: Target x-value to interpolate.

    Returns:
        Interpolated y-value.
    """
    if not xs:
        return 0.0
    if x <= xs[0]:
        return ys[0]
    if x >= xs[-1]:
        return ys[-1]
    for i in range(len(xs) - 1):
        if xs[i] <= x <= xs[i + 1]:
            t = (x - xs[i]) / (xs[i + 1] - xs[i])
            return ys[i] + t * (ys[i + 1] - ys[i])
    return ys[-1]


def calculate_vol_surface(
    chains_by_expiry: ChainsByExpiry,
    spot: float,
    strike_count: int = 20,
    *,
    rate: RiskFreeRate | None,
    rate_reason: str | None = None,
) -> VolSurfaceResult:
    """Build a volatility surface from multiple expiry option chains.

    Args:
        chains_by_expiry: Mapping of expiry label -> chain data dict.
            Each value must contain:
                - 'dte': int (days to expiry)
                - 'spot': float (spot price for this expiry, optional)
                - 'strikes': list[dict] with strike, ce_ltp, pe_ltp, ce_iv, pe_iv
        spot: Current spot price of the underlying.
        strike_count: Maximum number of strikes to include in the surface grid.
        rate: The dated risk-free rate (needed only to solve missing IVs).
        rate_reason: The code saying why there is no rate.

    Returns:
        VolSurfaceResult with strikes, expiry DTEs, IV matrix, and ATM IVs.
    """
    if not chains_by_expiry or spot <= 0:
        return VolSurfaceResult(spot=spot)

    curves: list[ExpiryIVCurve] = []
    unavailable: list[str] = []
    for label, data in chains_by_expiry.items():
        curve = _extract_iv_curve(label, data, spot, rate, rate_reason)
        if curve.has_iv:
            curves.append(curve)
        elif curve.strikes:
            unavailable.append(label)

    if not curves:
        return VolSurfaceResult(spot=spot, unavailable_expiries=unavailable)

    # Sort by DTE ascending
    curves.sort(key=lambda c: c.dte)

    # Common strike grid from the union of all expiry strikes
    sorted_strikes = sorted({k for c in curves for k in c.strikes})

    # Limit to strike_count nearest to spot
    if len(sorted_strikes) > strike_count:
        strike_distances = sorted((abs(k - spot), k) for k in sorted_strikes)
        sorted_strikes = sorted(k for _, k in strike_distances[:strike_count])

    return VolSurfaceResult(
        strikes=sorted_strikes,
        expiries_dte=[c.dte for c in curves],
        expiry_labels=[c.expiry_label for c in curves],
        iv_matrix=_build_iv_matrix(curves, sorted_strikes),
        atm_ivs=[c.atm_iv for c in curves],
        spot=spot,
        curves=curves,
        unavailable_expiries=unavailable,
    )
