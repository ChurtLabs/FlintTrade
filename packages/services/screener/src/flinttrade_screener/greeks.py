"""Native option exposure scaling and local Black-76 sensitivities.

Inputs are typed option positions and caller-supplied native Greek observations.
No broker endpoint or symbol inference is used to source missing observations.
The signed exposures and their exact totals come from the native core
(``flinttrade_core::options::chain::portfolio``).
"""
from __future__ import annotations

from dataclasses import dataclass, field

from flinttrade_native.chain import chain_exposures
from flinttrade_native.options import options_black76_greeks

from flinttrade_core.broker_client import BrokerClient
from flinttrade_core.models import OptionGreek
from flinttrade_core.risk_free_rate import RiskFreeRate

from .lot_sizes import get_lot_size_sync


@dataclass
class OptionPosition:
    symbol: str
    exchange: str = "NFO"
    option_type: str = "CE"
    action: str = "BUY"
    lots: int = 1
    lot_size: int = field(kw_only=True)
    underlying: str = ""

    @property
    def quantity(self) -> int:
        return self.lots * self.lot_size

    @property
    def sign(self) -> int:
        return 1 if self.action.upper() == "BUY" else -1


@dataclass
class PositionGreeks:
    symbol: str = ""
    option_type: str = ""
    action: str = ""
    lots: int = 0
    quantity: int = 0
    delta: float = 0.0
    gamma: float = 0.0
    theta: float = 0.0
    vega: float = 0.0
    iv: float = 0.0


@dataclass
class PortfolioGreeksResult:
    net_delta: float = 0.0
    net_gamma: float = 0.0
    net_theta: float = 0.0
    net_vega: float = 0.0
    positions: list[PositionGreeks] = field(default_factory=list)

    @property
    def position_count(self) -> int:
        return len(self.positions)

    @property
    def is_delta_neutral(self) -> bool:
        return abs(self.net_delta) < 5


def _signed(greek: OptionGreek, position: OptionPosition) -> tuple[float, float, float, float, int]:
    return greek.delta, greek.gamma, greek.theta, greek.vega, position.sign * position.quantity


def _position_greeks(greek: OptionGreek, position: OptionPosition, exposure: dict[str, float]) -> PositionGreeks:
    return PositionGreeks(symbol=position.symbol, option_type=position.option_type, action=position.action,
                          lots=position.lots, quantity=position.quantity, iv=greek.iv, **exposure)


def apply_position_sign(greek: OptionGreek, position: OptionPosition) -> PositionGreeks:
    exposure = chain_exposures([_signed(greek, position)])["positions"][0]
    return _position_greeks(greek, position, exposure)


EXPIRY_TIMES = {"NFO": (15, 30), "BFO": (15, 30), "CDS": (12, 30), "MCX": (23, 30)}


def black76_greek(option_type: str, forward: float, strike: float, years: float,
                  rate: RiskFreeRate, iv: float) -> OptionGreek:
    """Black-76 Greeks per unit from the native core, as an ``OptionGreek``.

    Unrounded: vega per volatility point, theta per calendar day, rho per
    rate point; settled (delta 1 or 0) at or after the cut-off. ``iv`` is a
    decimal and comes back in percent, as observations carry it.
    """
    greeks = options_black76_greeks(option_type.upper(), forward, strike, years, rate.rate, iv,
                                    rate_from=rate.rate_from)
    return OptionGreek(delta=greeks["delta"], gamma=greeks["gamma"], theta=greeks["theta"],
                       vega=greeks["vega"], rho=greeks["rho"], iv=iv * 100)


class PortfolioGreeks:
    """Aggregate supplied native observations without guessing missing transport."""

    def __init__(self, client: BrokerClient | None = None) -> None:
        self._client = client

    def _fetch_greeks(self, positions: list[OptionPosition]) -> dict[str, OptionGreek]:
        if not positions:
            return {}
        raise RuntimeError("Native portfolio Greeks require an admitted typed snapshot")

    def calculate(self, positions: list[OptionPosition],
                  greeks_override: dict[str, OptionGreek] | None = None) -> PortfolioGreeksResult:
        observations = (greeks_override if greeks_override is not None else
                        self._fetch_greeks(positions) if self._client is not None else {})
        greeks = [observations.get(position.symbol, OptionGreek()) for position in positions]
        exposures = chain_exposures([_signed(g, p) for g, p in zip(greeks, positions, strict=True)])
        scaled = [_position_greeks(g, p, e) for g, p, e in zip(greeks, positions, exposures["positions"], strict=True)]
        return PortfolioGreeksResult(positions=scaled, net_delta=exposures["net_delta"], net_gamma=exposures["net_gamma"],
                                     net_theta=exposures["net_theta"], net_vega=exposures["net_vega"])

    @staticmethod
    def from_lot_size(underlying: str, lots: int = 1) -> int | None:
        lot = get_lot_size_sync(underlying)
        return None if lot is None else lots * lot

    @staticmethod
    def local_greeks(option_type: str, forward: float, strike: float, time_to_expiry: float,
                     rate: RiskFreeRate, iv: float) -> OptionGreek:
        """Black-76 Greeks on the forward, discounted at the dated rate."""
        return black76_greek(option_type, forward, strike, time_to_expiry, rate, iv)
