"""Local portfolio sensitivities, volatility ranks and payoff surfaces.

The calculations consume supplied observations and mathematical option values.
They do not fetch broker data or choose live execution targets. The maths runs
in the native core (``flinttrade_core::options::chain::portfolio`` and
``flinttrade_core::options``).
"""
from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import NamedTuple

import flinttrade_native
import numpy as np
from flinttrade_native.chain import (
    chain_exact_total,
    chain_iv_percentile_series,
    chain_iv_rank_series,
    chain_pain_surface,
    chain_pnl_attribution,
    chain_portfolio_pcr,
)
from numpy.typing import NDArray

from flinttrade_core.models import OptionGreek
from flinttrade_core.risk_free_rate import RiskFreeRate

from .greeks import OptionPosition, PortfolioGreeks, PortfolioGreeksResult, PositionGreeks, black76_greek


@dataclass
class PositionGreeksEx(PositionGreeks):
    rho: float = 0.0


@dataclass
class PortfolioGreeksResultEx(PortfolioGreeksResult):
    net_rho: float = 0.0
    rho_available: bool = False
    positions: list[PositionGreeksEx] = field(default_factory=list)  # type: ignore[assignment]


def iv_percentile(iv_history: NDArray[np.float64]) -> float:
    return chain_iv_percentile_series([float(value) for value in iv_history])


def iv_rank(iv_history: NDArray[np.float64]) -> float:
    return chain_iv_rank_series([float(value) for value in iv_history])


class GreeksPnlAttribution(NamedTuple):
    delta_pnl: float
    gamma_pnl: float
    theta_pnl: float
    vega_pnl: float
    total_greek_pnl: float


def greeks_pnl_attribution(net_delta: float, net_gamma: float, net_theta: float, net_vega: float,
                           spot_move: float, iv_change: float, days: float = 1.0) -> GreeksPnlAttribution:
    return GreeksPnlAttribution(*chain_pnl_attribution(net_delta, net_gamma, net_theta, net_vega,
                                                       spot_move, iv_change, days))


def portfolio_pcr(positions: list[OptionPosition]) -> float:
    return chain_portfolio_pcr([(position.option_type.upper(), position.action.upper() == "BUY", position.lots)
                                for position in positions])


class MaxPainResult(NamedTuple):
    max_pain_strike: float
    pain_by_strike: dict[float, float]
    min_pain_strike: float


def max_pain_enhanced(strikes: list[float], ce_oi: list[int], pe_oi: list[int], lot_size: int = 1) -> MaxPainResult:
    """Return extrema of weighted intrinsic payouts for candidate strike prices.

    Field names retain the saved analytics contract: ``max_pain_strike`` is the
    largest payout, and ``min_pain_strike`` the smallest payout.
    """
    surface = chain_pain_surface(list(strikes), list(ce_oi), list(pe_oi), lot_size)
    return MaxPainResult(surface["max_pain_strike"], dict(surface["pain_by_strike"]), surface["min_pain_strike"])


class EnhancedPortfolioGreeks(PortfolioGreeks):
    """Extend supplied position sensitivities with local rate sensitivity."""

    def calculate_enhanced(self, positions: list[OptionPosition], forward: float | None = None,
                           time_to_expiry: float | None = None, rate: RiskFreeRate | None = None,
                           greeks_override: dict[str, OptionGreek] | None = None) -> PortfolioGreeksResultEx:
        """Aggregate the observations and add Black-76 rho per rate point.

        Rho needs the forward, the time to the cut-off and the dated rate; with
        any of them missing it stays 0 and ``rho_available`` is False.
        """
        base = self.calculate(positions, greeks_override)
        enhanced = []
        rho_available = forward is not None and time_to_expiry is not None and rate is not None
        for observation in base.positions:
            rate_exposure = 0.0
            # Positions carry FlintTrade's canonical spelling (NIFTY28MAR2420800CE).
            contract = flinttrade_native.parse_canonical_option(observation.symbol)
            if contract is not None and forward is not None and time_to_expiry is not None and rate is not None:
                strike = float(contract[2])
                value = black76_greek(observation.option_type, forward, strike, time_to_expiry, rate,
                                      observation.iv / 100 if observation.iv > 0 else 0.2).rho
                rate_exposure = value * observation.quantity * (1 if observation.action.upper() == "BUY" else -1)
            enhanced.append(PositionGreeksEx(**asdict(observation), rho=rate_exposure))
        return PortfolioGreeksResultEx(net_delta=base.net_delta, net_gamma=base.net_gamma,
                                       net_theta=base.net_theta, net_vega=base.net_vega, positions=enhanced,
                                       net_rho=chain_exact_total([position.rho for position in enhanced]),
                                       rho_available=rho_available)

    @staticmethod
    def attribute_pnl(result: PortfolioGreeksResult | PortfolioGreeksResultEx, spot_move: float,
                      iv_change: float = 0.0, days: float = 1.0) -> GreeksPnlAttribution:
        return greeks_pnl_attribution(result.net_delta, result.net_gamma, result.net_theta, result.net_vega,
                                      spot_move, iv_change, days)

    @staticmethod
    def pcr(positions: list[OptionPosition]) -> float:
        return portfolio_pcr(positions)
