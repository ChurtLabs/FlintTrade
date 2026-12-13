"""The risk-free rate for option maths: one dated workspace setting.

The option maths discounts at the 91-day Treasury bill yield and takes it as
an argument with the date it applies from; it has no default rate. This
module reads that setting from ``workspace.json`` (key ``risk_free_rate``):

    "risk_free_rate": {"rate": 0.061449, "applies_from": "2026-12-09"}

``rate`` is the yield as a decimal per year and ``applies_from`` the ISO date
of the auction it comes from. A workspace that has never set it gets the
seed below; one that sets it to ``null`` has no rate, and every caller that
needs one answers ``RATE_NOT_SET`` rather than guessing.
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from datetime import date
from typing import Any

from .workspace import Workspace

WORKSPACE_KEY = "risk_free_rate"

RATE_NOT_SET = "RATE_NOT_SET"
RATE_INVALID = "RATE_INVALID"
RATE_UNDATED = "RATE_UNDATED"

# Request keys that once carried a bare rate with no date; refused now.
_UNDATED_KEYS = ("interest_rate",)


@dataclass(frozen=True)
class RiskFreeRate:
    """The 91-day Treasury bill yield and the date it applies from."""

    rate: float
    applies_from: date

    @property
    def rate_from(self) -> str:
        """The start date as the ISO text the native option maths takes."""
        return self.applies_from.isoformat()

    def as_dict(self) -> dict[str, Any]:
        return {"rate": self.rate, "applies_from": self.rate_from}


# Seed: the 91-day Treasury bill implicit yield at cut-off, 6.1449%, from the
# Reserve Bank of India's press release 2026-2027/1677 of 9 December 2026,
# "91-Day, 182-Day and 364-Day T-Bill Auction Result: Cut-off" (cut-off price
# 98.4911), https://www.rbi.org.in/scripts/BS_PressReleaseDisplay.aspx?prid=64155
SEED = RiskFreeRate(rate=0.061449, applies_from=date(2026, 12, 9))


@dataclass(frozen=True)
class RateReading:
    """The rate in effect, or the code saying why there is none."""

    rate: RiskFreeRate | None
    reason: str | None = None


def parse_setting(value: Any) -> RateReading:
    """Read a stored ``risk_free_rate`` value; fail closed on anything odd."""
    if value is None:
        return RateReading(None, RATE_NOT_SET)
    if not isinstance(value, dict):
        return RateReading(None, RATE_INVALID)
    rate, applies_from = value.get("rate"), value.get("applies_from")
    if isinstance(rate, bool) or not isinstance(rate, int | float) or not math.isfinite(rate):
        return RateReading(None, RATE_INVALID)
    if not isinstance(applies_from, str):
        return RateReading(None, RATE_INVALID)
    try:
        start = date.fromisoformat(applies_from)
    except ValueError:
        return RateReading(None, RATE_INVALID)
    if start.isoformat() != applies_from:
        return RateReading(None, RATE_INVALID)
    return RateReading(RiskFreeRate(float(rate), start))


_UNSET = object()


def current_rate(workspace: Workspace | None = None) -> RateReading:
    """The dated rate from the workspace, the seed when it was never set."""
    stored = (workspace or Workspace()).get(WORKSPACE_KEY, _UNSET)
    if stored is _UNSET:
        return RateReading(SEED)
    return parse_setting(stored)


def store_rate(rate: RiskFreeRate | None, workspace: Workspace | None = None) -> None:
    """Save a new dated rate, or ``None`` to leave the rate unset."""
    (workspace or Workspace()).set(WORKSPACE_KEY, None if rate is None else rate.as_dict())


def rate_from_request(body: dict[str, Any], workspace: Workspace | None = None) -> RateReading:
    """A dated rate given in a request (``risk_free_rate`` with ``rate_applies_from``).

    Without either key the workspace's setting applies. A rate without its
    date, or a bare ``interest_rate``, is refused.

    Raises:
        ValueError: with ``RATE_INVALID`` or ``RATE_UNDATED`` as its message.
    """
    if any(key in body for key in _UNDATED_KEYS):
        raise ValueError(RATE_UNDATED)
    if "risk_free_rate" not in body and "rate_applies_from" not in body:
        return current_rate(workspace)
    reading = parse_setting({"rate": body.get("risk_free_rate"), "applies_from": body.get("rate_applies_from")})
    if reading.rate is None:
        raise ValueError(reading.reason)
    return reading
