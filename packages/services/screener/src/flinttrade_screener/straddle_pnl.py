"""Straddle P&L simulation with dynamic re-hedging.

Simulates the intraday P&L of a short straddle (sell ATM CE + sell ATM PE).
The simulation:
1. Starts with combined premium received (ce_premium + pe_premium).
2. Tracks combined premium cost over time using candle OHLCV data.
3. When the net P&L moves by adjustment_points from the last hedge level,
   records an adjustment event (simulating re-entry at new ATM).
4. Returns full P&L series, adjustment timestamps, and summary stats.

Candle format (dict):
    {
        "time": int,    # Unix timestamp (seconds)
        "open": float,
        "high": float,
        "low": float,
        "close": float,
        "volume": float  # optional
    }

P&L is expressed in points (not ₹). Multiply by lot_size to get ₹ P&L.

The simulation runs in the native core
(``flinttrade_core::options::chain::straddle``).
"""

from __future__ import annotations

import logging
from dataclasses import dataclass, field
from typing import Any

from flinttrade_native.chain import chain_straddle_pnl

logger = logging.getLogger("flinttrade.screener.straddle_pnl")


@dataclass
class AdjustmentEvent:
    """A single re-hedge / adjustment event during simulation.

    Attributes:
        timestamp: Unix timestamp when adjustment occurred.
        trigger_pnl: P&L value that triggered the adjustment.
        new_strike: Estimated new ATM strike after adjustment.
        direction: 'UP' if spot moved up, 'DOWN' if moved down.
    """

    timestamp: int = 0
    trigger_pnl: float = 0.0
    new_strike: float = 0.0
    direction: str = ""


@dataclass
class StraddlePnLResult:
    """Complete straddle P&L simulation result.

    Attributes:
        timestamps: Unix timestamps for each data point.
        pnl_series: P&L at each timestamp (in points).
        adjustments: List of re-hedge events.
        max_pnl: Best (highest) P&L achieved during simulation.
        min_pnl: Worst (lowest) P&L during simulation.
        final_pnl: P&L at end of simulation.
        initial_premium: Combined premium received at entry.
        lot_size: Lot size used for ₹ conversion.
        adjustment_count: Total number of adjustments made.
        strike: Initial strike used for the straddle.
    """

    timestamps: list[int] = field(default_factory=list)
    pnl_series: list[float] = field(default_factory=list)
    adjustments: list[AdjustmentEvent] = field(default_factory=list)
    max_pnl: float = 0.0
    min_pnl: float = 0.0
    final_pnl: float = 0.0
    initial_premium: float = 0.0
    lot_size: int = 0
    adjustment_count: int = 0
    strike: float = 0.0

    @property
    def pnl_rupees(self) -> list[float]:
        """P&L series in Indian Rupees (points × lot_size)."""
        return [p * self.lot_size for p in self.pnl_series]

    @property
    def max_pnl_rupees(self) -> float:
        """Best P&L in ₹."""
        return self.max_pnl * self.lot_size

    @property
    def min_pnl_rupees(self) -> float:
        """Worst P&L in ₹."""
        return self.min_pnl * self.lot_size

    @property
    def final_pnl_rupees(self) -> float:
        """Final P&L in ₹."""
        return self.final_pnl * self.lot_size


def simulate_straddle_pnl(
    candles: list[dict[str, Any]],
    strike: float,
    ce_premium: float,
    pe_premium: float,
    adjustment_points: float,
    lot_size: int,
) -> StraddlePnLResult:
    """Simulate short straddle P&L with dynamic re-hedging.

    The simulation sells a straddle at the given strike and tracks P&L
    over the candle series. When P&L deteriorates by adjustment_points
    from the last adjustment level, a re-hedge event is recorded.

    Args:
        candles: List of OHLCV candle dicts, each with 'time', 'open',
                 'high', 'low', 'close' keys.
        strike: Straddle strike price (ideally ATM at entry).
        ce_premium: CE (call) premium received per lot.
        pe_premium: PE (put) premium received per lot.
        adjustment_points: P&L drawdown (in points) that triggers re-hedging.
        lot_size: Contract lot size for ₹ conversion.

    Returns:
        StraddlePnLResult with full P&L series and adjustment events.
    """
    rows: list[tuple[int, float | None, float | None, float | None]] = []
    opening: float | None = None
    if candles and not (ce_premium <= 0 or pe_premium <= 0):
        first = candles[0]
        opening = float(first["open"]) if "open" in first else None
        for candle in candles:
            close = float(candle["close"]) if "close" in candle else None
            rows.append((
                int(candle.get("time", 0)),
                close,
                float(candle["high"]) if "high" in candle else None,
                float(candle["low"]) if "low" in candle else None,
            ))
    sim = chain_straddle_pnl(rows, opening, strike, ce_premium, pe_premium, adjustment_points)
    adjustments = [AdjustmentEvent(**adjustment) for adjustment in sim["adjustments"]]
    return StraddlePnLResult(
        timestamps=sim["timestamps"],
        pnl_series=sim["pnl_series"],
        adjustments=adjustments,
        max_pnl=sim["max_pnl"],
        min_pnl=sim["min_pnl"],
        final_pnl=sim["final_pnl"],
        initial_premium=sim["initial_premium"],
        lot_size=lot_size,
        adjustment_count=len(adjustments),
        strike=strike,
    )
