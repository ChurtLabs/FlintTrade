"""Options payoff analysis for multi-leg strategies, on the native option maths.

The maths is ``flinttrade_core::options`` through ``flinttrade_native``:

- the payoff at expiry is exact and piecewise linear: maximum profit and loss
  are over all prices and ``None`` (kind ``UNBOUNDED``) where the slope never
  turns, and breakevens are exact;
- Greeks are Black-76 on the forward, per unit and unrounded (vega per
  volatility point, theta per calendar day, rho per rate point);
- probability of profit is the lognormal integral at the forward and the IV.

The forward comes from the future's price when the caller has it, else from
spot carried at the rate less a carry yield the caller gives; the rate is the
dated 91-day Treasury bill setting and, with a future, only discounts.
Without a forward, the Greeks and the probability of profit answer ``None``
with a reason code; without a rate, the Greeks do.

This module only converts between the request models and the native calls.
"""

from __future__ import annotations

import logging
import math
from typing import Literal

from flinttrade_native.options import (
    options_forward,
    options_payoff_at_expiry,
    options_payoff_summary,
    options_position_greeks,
    options_position_value,
    options_probability_of_profit,
    options_years_from_days,
)
from pydantic import BaseModel, Field

from flinttrade_core.risk_free_rate import RATE_NOT_SET, RiskFreeRate

logger = logging.getLogger("flinttrade.screener.options_payoff")

_DEFAULT_N_POINTS: int = 200  # Resolution of the charted curve
_CURVE_SPAN: float = 0.3  # The charted curve covers the reference price +-30%

FORWARD_UNAVAILABLE = "FORWARD_UNAVAILABLE"
FUTURE_SOURCE = "FUTURE"


# ---------------------------------------------------------------------------
# Pydantic models
# ---------------------------------------------------------------------------


class OptionLeg(BaseModel):
    """A single option leg in a multi-leg strategy.

    Attributes:
        side: 'BUY' or 'SELL'.
        option_type: 'CE' (call) or 'PE' (put).
        strike: Strike price.
        lots: Number of lots.
        premium: Premium paid/received per unit.
        lot_size: Units per lot (default 1 for index normalised).
    """

    side: Literal["BUY", "SELL"]
    option_type: Literal["CE", "PE"]
    strike: float = Field(gt=0)
    lots: int = Field(ge=1)
    premium: float = Field(ge=0)
    lot_size: int = Field(default=1, ge=1)

    @property
    def quantity(self) -> int:
        """Total units (lots x lot_size)."""
        return self.lots * self.lot_size

    @property
    def sign(self) -> int:
        """Position sign: +1 for BUY, -1 for SELL."""
        return 1 if self.side == "BUY" else -1


class PayoffPoint(BaseModel):
    """A single point on the charted P&L curve (rounded for display)."""

    spot: float
    pnl: float


class PayoffAnalysis(BaseModel):
    """Full payoff analysis result for a multi-leg strategy.

    ``max_profit``/``max_loss`` are ``None`` when that side is unbounded
    (``max_profit_kind``/``max_loss_kind`` say ``UNBOUNDED``). Greeks and the
    probability of profit are ``None`` when they cannot be computed, with the
    reason code beside them.
    """

    legs: list[OptionLeg]
    points: list[PayoffPoint]
    max_profit: float | None
    max_profit_kind: str = "FINITE"
    max_loss: float | None
    max_loss_kind: str = "FINITE"
    breakevens: list[float]
    net_premium: float
    forward: float | None = None
    forward_source: str | None = None
    rate: float | None = None
    rate_applies_from: str | None = None
    net_delta: float | None = None
    net_gamma: float | None = None
    net_theta: float | None = None
    net_vega: float | None = None
    net_rho: float | None = None
    greeks_unavailable_reason: str | None = None
    pop: float | None = Field(default=None, ge=0.0, le=1.0)
    pop_unavailable_reason: str | None = None


# ---------------------------------------------------------------------------
# Conversion to the native calls
# ---------------------------------------------------------------------------


def native_legs(legs: list[OptionLeg]) -> list[tuple[str, str, int, float, float]]:
    """Legs as the native ``(kind, side, quantity in units, strike, entry)`` tuples."""
    return [(leg.option_type, leg.side, leg.quantity, float(leg.strike), float(leg.premium)) for leg in legs]


def net_premium(legs: list[OptionLeg]) -> float:
    """Premium received (+) or paid (-) across the legs."""
    return float(options_payoff_summary(native_legs(legs))["net_premium"])  # type: ignore[arg-type]


def strategy_forward(
    years: float,
    rate: RiskFreeRate | None,
    *,
    future_price: float | None = None,
    spot: float | None = None,
    carry_yield: float | None = None,
) -> tuple[float, str] | None:
    """The forward from the future's price, else spot and its carry yield.

    Without a rate only the future's own price can be the forward.
    """
    if rate is None:
        if future_price is not None and math.isfinite(future_price) and future_price > 0:
            return future_price, FUTURE_SOURCE
        return None
    use_spot = spot if carry_yield is not None else None
    return options_forward(
        years, rate.rate, rate_from=rate.rate_from, future=future_price, spot=use_spot, carry_yield=carry_yield
    )


# ---------------------------------------------------------------------------
# Engine
# ---------------------------------------------------------------------------


class OptionsPayoffEngine:
    """Payoff analysis for multi-leg option strategies.

    Usage::

        engine = OptionsPayoffEngine()
        legs = [
            OptionLeg(side="SELL", option_type="CE", strike=24000, lots=1, premium=200),
            OptionLeg(side="SELL", option_type="PE", strike=24000, lots=1, premium=210),
        ]
        reading = current_rate()
        result = engine.calculate(legs, spot=24000, iv=0.13, days_to_expiry=7,
                                  rate=reading.rate, future_price=24040)
    """

    def calculate(
        self,
        legs: list[OptionLeg],
        spot: float,
        iv: float,
        days_to_expiry: float,
        rate: RiskFreeRate | None,
        *,
        rate_reason: str | None = None,
        future_price: float | None = None,
        carry_yield: float | None = None,
    ) -> PayoffAnalysis:
        """Full payoff analysis with Greeks and probability of profit.

        Args:
            legs: List of option legs.
            spot: Reference price for the charted curve (and, with
                ``carry_yield``, the spot the forward is carried from).
            iv: Implied volatility as a decimal (e.g. 0.20 = 20%).
            days_to_expiry: Calendar days to the expiry cut-off.
            rate: The dated risk-free rate, or None when it is not set.
            rate_reason: The code saying why there is no rate.
            future_price: The price of the future expiring with the options.
            carry_yield: Dividend or carry yield, to carry ``spot`` forward
                when no future price is given.

        Raises:
            ValueError: with a stable code when an input is refused.
        """
        if not legs:
            return _empty_analysis(legs)

        rust_legs = native_legs(legs)
        summary = options_payoff_summary(rust_legs)
        years = options_years_from_days(days_to_expiry)
        points = self.payoff_at_expiry(
            legs, spot_range=(spot * (1 - _CURVE_SPAN), spot * (1 + _CURVE_SPAN)), n_points=_DEFAULT_N_POINTS
        )

        chosen = strategy_forward(years, rate, future_price=future_price, spot=spot, carry_yield=carry_yield)
        forward, source = chosen if chosen is not None else (None, None)

        greeks: dict[str, float | str] | None = None
        greeks_reason: str | None = None
        pop: float | None = None
        pop_reason: str | None = None
        if forward is None:
            greeks_reason = pop_reason = FORWARD_UNAVAILABLE
        else:
            pop = options_probability_of_profit(rust_legs, forward, iv, years)
            if rate is None:
                greeks_reason = rate_reason or RATE_NOT_SET
            else:
                greeks = options_position_greeks(
                    rust_legs, "FORWARD", forward, iv, years, rate.rate, rate_from=rate.rate_from
                )

        def greek(name: str) -> float | None:
            return None if greeks is None else float(greeks[name])

        return PayoffAnalysis(
            legs=legs,
            points=points,
            max_profit=summary["max_profit"],  # type: ignore[arg-type]
            max_profit_kind=str(summary["max_profit_kind"]),
            max_loss=summary["max_loss"],  # type: ignore[arg-type]
            max_loss_kind=str(summary["max_loss_kind"]),
            breakevens=list(summary["breakevens"]),  # type: ignore[call-overload]
            net_premium=float(summary["net_premium"]),  # type: ignore[arg-type]
            forward=forward,
            forward_source=source,
            rate=None if rate is None else rate.rate,
            rate_applies_from=None if rate is None else rate.rate_from,
            net_delta=greek("delta"),
            net_gamma=greek("gamma"),
            net_theta=greek("theta"),
            net_vega=greek("vega"),
            net_rho=greek("rho"),
            greeks_unavailable_reason=greeks_reason,
            pop=pop,
            pop_unavailable_reason=pop_reason,
        )

    def payoff_at_expiry(
        self,
        legs: list[OptionLeg],
        spot_range: tuple[float, float],
        n_points: int = _DEFAULT_N_POINTS,
    ) -> list[PayoffPoint]:
        """P&L at expiry at evenly spaced prices, rounded for the chart."""
        lo, hi = spot_range
        if not legs or n_points < 2 or lo >= hi:
            return []
        step = (hi - lo) / (n_points - 1)
        prices = [lo + i * step for i in range(n_points)]
        pnls = options_payoff_at_expiry(native_legs(legs), prices)
        return [PayoffPoint(spot=round(s, 2), pnl=round(pnl, 2)) for s, pnl in zip(prices, pnls, strict=True)]

    def payoff_before_expiry(
        self,
        legs: list[OptionLeg],
        forward: float,
        iv: float,
        days: float,
        rate: RiskFreeRate,
        n_points: int = _DEFAULT_N_POINTS,
    ) -> list[PayoffPoint]:
        """P&L now at forwards across ``forward`` +-30%, legs priced by Black-76."""
        if not legs or n_points < 2:
            return []
        years = options_years_from_days(days)
        rust_legs = native_legs(legs)
        lo, hi = forward * (1 - _CURVE_SPAN), forward * (1 + _CURVE_SPAN)
        step = (hi - lo) / (n_points - 1)
        points: list[PayoffPoint] = []
        for i in range(n_points):
            price = lo + i * step
            pnl = options_position_value(rust_legs, "FORWARD", price, iv, years, rate.rate, rate_from=rate.rate_from)
            points.append(PayoffPoint(spot=round(price, 2), pnl=round(pnl, 2)))
        return points

    def probability_of_profit(self, legs: list[OptionLeg], forward: float, iv: float, days: float) -> float:
        """Lognormal probability of a profit at expiry, at the forward and the IV."""
        return options_probability_of_profit(native_legs(legs), forward, iv, options_years_from_days(days))


def _empty_analysis(legs: list[OptionLeg]) -> PayoffAnalysis:
    """The analysis of no legs: nothing to gain or lose."""
    return PayoffAnalysis(
        legs=legs,
        points=[],
        max_profit=0.0,
        max_loss=0.0,
        breakevens=[],
        net_premium=0.0,
        net_delta=0.0,
        net_gamma=0.0,
        net_theta=0.0,
        net_vega=0.0,
        net_rho=0.0,
        pop=0.0,
    )
