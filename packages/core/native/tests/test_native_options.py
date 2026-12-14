"""The Rust option maths give today's Python answers over the golden vectors.

Inputs come from ``crates/core/tests/vectors/options/`` (recorded by
``scripts/record_core_vectors/options.py``). Every answer is checked against
the live Python copy, not only the recorded one, so a Python change that was
not re-recorded shows up here too.

Where a copy differs from the Rust on purpose (settled Greeks, zero
volatility, a sampled payoff, a Monte Carlo probability of profit, a capped
bisection), the test checks the difference named in the known-failures
register in docs/RUST.md rather than equality.
"""

from __future__ import annotations

import json
import math
from functools import cache
from pathlib import Path
from typing import Any

import flinttrade_native._native as native
import pytest
from flinttrade_screener import options_payoff as op
from flinttrade_screener.gex import calculate_gex
from flinttrade_screener.oi_analysis import OIAnalysis
from flinttrade_screener.option_chain import OptionChainSnapshot, StrikeData
from flinttrade_screener import vol_surface as vs
from flinttrade_screener.greeks import PortfolioGreeks, _bs_greeks, _option_value
from flinttrade_screener.portfolio_greeks import _bs_rho

pytestmark = pytest.mark.unit

# The date a test rate applies from. It plays no part in the maths; every
# discounting function takes one because the rate is a dated setting.
RATE_FROM = "2026-01-01"

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "options"


@cache
def _vectors(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / name).read_text(encoding="utf-8"))


def _flag(kind: str) -> str:
    return "c" if kind == "CE" else "p"


def _args(case: dict[str, Any]) -> tuple[float, float, float, float, float]:
    return case["spot"], case["strike"], case["years"], case["rate"], case["vol"]


def _rounded(rust: float, python: float, digits: int) -> bool:
    return abs(rust - python) <= 0.5 * 10.0**-digits + 1e-8 + 1e-9 * abs(python)


def _live(case: dict[str, Any]) -> bool:
    return case["years"] > 0 and case["vol"] > 0


def _recorded(live: float, recorded: float, scale: float = 0.0) -> bool:
    """The live Python answer still matches the recorded one.

    The recorder and the test can run on different machines, whose maths
    libraries round exp, log and erf differently in the last bits, so the
    check allows a relative 1e-12 rather than equality. A price is a
    difference of two terms the size of ``scale`` (the spot, strike or
    forward), so a far out-of-the-money price near zero also gets 1e-12 of
    that size.
    """
    return live == pytest.approx(recorded, rel=1e-12, abs=1e-12 * scale)


# ---------------------------------------------------------------------------
# flinttrade_screener.greeks (local_greeks, gamma_density)
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("case", _vectors("screener_greeks.json")["cases"])
def test_screener_greeks(case: dict[str, Any]) -> None:
    flag, args = _flag(case["kind"]), _args(case)
    python_value = _option_value(flag, *args)
    python = _bs_greeks(flag, *args)
    # The vectors are current.
    assert _recorded(python_value, case["value"], max(case["spot"], case["strike"]))
    assert _recorded(python.delta, case["delta"])
    rust_value = native.options_black_scholes_price(case["kind"], *args[:4], case["vol"], rate_from=RATE_FROM)
    rust = native.options_black_scholes_greeks(case["kind"], *args[:4], case["vol"], rate_from=RATE_FROM)
    if case["vol"] == 0 and case["years"] > 0:
        # Register "Zero volatility": the copy answers undiscounted intrinsic.
        assert rust_value == pytest.approx(
            max(
                0.0,
                (1 if flag == "c" else -1) * (case["spot"] - case["strike"] * math.exp(-case["rate"] * case["years"])),
            )
        )
    else:
        assert rust_value == pytest.approx(python_value, rel=1e-12, abs=1e-9 * case["spot"])
    if not _live(case):
        # Register "Settled delta": the copy returns every Greek as 0.
        assert python.delta == 0.0
        return
    assert _rounded(rust["delta"], python.delta, 4)
    assert _rounded(rust["gamma"], python.gamma, 6)
    assert _rounded(rust["theta"], python.theta, 2)
    assert _rounded(rust["vega"], python.vega, 2)


def test_local_greeks_default_rate_is_seven_percent() -> None:
    python = PortfolioGreeks.local_greeks("CE", 24_000.0, 24_100.0, 7 / 365.0)
    rust = native.options_black_scholes_greeks("CE", 24_000.0, 24_100.0, 7 / 365.0, 0.07, 0.20, rate_from=RATE_FROM)
    assert _rounded(rust["delta"], python.delta, 4)
    assert _rounded(rust["theta"], python.theta, 2)


@pytest.mark.parametrize("case", _vectors("portfolio_rho.json")["cases"])
def test_portfolio_rho(case: dict[str, Any]) -> None:
    python = _bs_rho(_flag(case["kind"]), *_args(case))
    assert _recorded(python, case["rho"])
    if not _live(case):
        assert python == 0.0
        return
    rust = native.options_black_scholes_greeks(case["kind"], *_args(case)[:4], case["vol"], rate_from=RATE_FROM)["rho"]
    assert abs(rust - python) <= 0.5e-4 + 1e-9 * max(case["spot"], case["strike"]) + 1e-9


# ---------------------------------------------------------------------------
# flinttrade_screener.options_payoff
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("case", _vectors("payoff_engine.json")["prices"])
def test_payoff_engine_price(case: dict[str, Any]) -> None:
    python = op._bs_price(_flag(case["kind"]), *_args(case))
    assert _recorded(python, case["price"], max(case["spot"], case["strike"]))
    rust = native.options_black_scholes_price(case["kind"], *_args(case)[:4], case["vol"], rate_from=RATE_FROM)
    if case["vol"] == 0 and case["years"] > 0:
        return  # Register "Zero volatility".
    # Register "ln epsilon": the copy prices ln(S / K + 1e-9).
    assert abs(rust - python) <= 2e-9 * case["strike"] + 1e-9 + 1e-12 * abs(python)


def _engine_legs(strategy: dict[str, Any]) -> tuple[list[op.OptionLeg], list[tuple[str, str, int, float, float]]]:
    python, rust = [], []
    for side, kind, strike, lots, premium, lot_size in strategy["legs"]:
        python.append(
            op.OptionLeg(side=side, option_type=kind, strike=strike, lots=lots, premium=premium, lot_size=lot_size)
        )
        rust.append((kind, side, lots * lot_size, float(strike), premium))
    return python, rust


@pytest.mark.parametrize(
    "strategy", _vectors("payoff_engine.json")["strategies"], ids=lambda s: f"{s['name']}-{s['days']}d"
)
def test_payoff_engine_strategy(strategy: dict[str, Any]) -> None:
    legs, rust_legs = _engine_legs(strategy)
    spot, iv, days, rate = strategy["spot"], strategy["iv"], strategy["days"], strategy["rate"]
    python = op.OptionsPayoffEngine().calculate(legs, spot=spot, iv=iv, days_to_expiry=days, risk_free_rate=rate)
    assert python.pop == strategy["pop"] and python.breakevens == strategy["breakevens"]

    prices = [point[0] for point in strategy["at_expiry"]]
    for rust, (_, pnl) in zip(native.options_payoff_at_expiry(rust_legs, prices), strategy["at_expiry"], strict=True):
        assert _rounded(rust, pnl, 2)

    summary = native.options_payoff_summary(rust_legs)
    assert _rounded(summary["net_premium"], python.net_premium, 2)
    # Register "Sampled maximum profit and loss": the copy reads extremes off
    # spot +-30% and never reports a side as unbounded.
    assert python.max_profit is not None and python.max_loss is not None
    if summary["max_profit_kind"] == "FINITE":
        assert python.max_profit <= summary["max_profit"] + 0.005
    if summary["max_loss_kind"] == "FINITE":
        assert python.max_loss >= summary["max_loss"] - 0.005

    # Register "Monte Carlo probability of profit".
    years = days / 365.0
    exact = native.options_probability_of_profit(rust_legs, spot * math.exp(rate * years), iv, years)
    error = math.sqrt(exact * (1 - exact) / op._MC_SAMPLES)
    assert abs(exact - python.pop) <= 4 * error + 2e-3

    greeks = native.options_position_greeks(rust_legs, "SPOT", spot, iv, years, rate, rate_from=RATE_FROM)
    units = sum(leg[2] for leg in rust_legs)
    assert abs(greeks["delta"] - python.net_delta) <= units * 0.5e-6 + 0.5e-4
    assert abs(greeks["vega"] - python.net_vega) <= units * 0.5e-4 + 0.5e-4
    assert abs(greeks["theta"] - python.net_theta) <= units * 0.5e-4 + 0.5e-4


def test_payoff_engine_curve_before_expiry() -> None:
    for strategy in _vectors("payoff_engine.json")["strategies"]:
        _, rust_legs = _engine_legs(strategy)
        years = strategy["days"] / 365.0
        units = sum(leg[2] for leg in rust_legs)
        for price, pnl in strategy["before_expiry"]:
            rust = native.options_position_value(
                rust_legs, "SPOT", price, strategy["iv"], years, strategy["rate"], rate_from=RATE_FROM
            )
            assert abs(rust - pnl) <= 0.005 + 3e-9 * 25_000 * units


# ---------------------------------------------------------------------------
# flinttrade_screener.vol_surface
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("case", _vectors("vol_surface.json")["prices"])
def test_vol_surface_price(case: dict[str, Any]) -> None:
    python = vs._black76_call(case["forward"], case["strike"], case["years"], case["vol"])
    assert _recorded(python, case["price"], max(case["forward"], case["strike"]))
    if case["vol"] == 0:
        return  # Register "Zero volatility".
    rust = native.options_black76_price(
        "CE", case["forward"], case["strike"], case["years"], vs._RISK_FREE_RATE, case["vol"], rate_from=RATE_FROM
    )
    assert rust == pytest.approx(python, rel=1e-12, abs=1e-10 * case["forward"])


@pytest.mark.parametrize("case", _vectors("vol_surface.json")["ivs"])
def test_vol_surface_iv(case: dict[str, Any]) -> None:
    forward, strike, years, price = case["forward"], case["strike"], case["years"], case["price"]
    python = vs._black76_iv(price, forward, strike, years)
    assert _recorded(python, case["iv"])
    rust, reason = native.options_implied_volatility(
        "CE", price, forward, strike, years, vs._RISK_FREE_RATE, rate_from=RATE_FROM
    )

    def reprice(vol: float) -> float:
        return native.options_black76_price("CE", forward, strike, years, vs._RISK_FREE_RATE, vol, rate_from=RATE_FROM)

    converged = 0.001 < python < 5.0 and abs(reprice(python) - price) < 1e-6
    if converged:
        assert rust is not None
        vega = (
            native.options_black76_greeks("CE", forward, strike, years, vs._RISK_FREE_RATE, rust, rate_from=RATE_FROM)[
                "vega"
            ]
            * 100
        )
        assert abs(rust - python) <= 2e-6 / vega + 1e-7
    elif rust is None:
        # Register "IV with no answer": 0 below intrinsic, about 5.0 above the bound.
        assert (reason == "ABOVE_UPPER_BOUND" and python > 4.99) or (
            reason in {"BELOW_INTRINSIC", "NO_TIME_VALUE", "INVALID_PRICE"} and python == 0.0
        )
    else:
        assert abs(reprice(rust) - price) <= 1e-9 * max(price, 1.0)


# ---------------------------------------------------------------------------
# The tick engine (when built) and the independent reference
# ---------------------------------------------------------------------------


def test_tick_engine() -> None:
    import tick_engine  # built by uv sync; a missing extension fails rather than skips

    for case in _vectors("tick_engine.json")["cases"]:
        python = tick_engine.black_scholes_greeks(
            case["spot"], case["strike"], case["rate"], case["vol"], case["years"], case["kind"] == "CE"
        )
        assert _recorded(python.delta, case["delta"])
        if not _live(case):
            continue  # Register "Settled delta".
        rust = native.options_black_scholes_greeks(case["kind"], *_args(case)[:4], case["vol"], rate_from=RATE_FROM)
        assert abs(rust["delta"] - python.delta) <= 2e-7
        assert rust["gamma"] == pytest.approx(python.gamma, rel=1e-12)
        assert rust["vega"] == pytest.approx(python.vega, rel=1e-12)


def test_reference_prices_and_iv() -> None:
    reference = _vectors("reference_black.json")
    for case in reference["prices"]:
        rust = native.options_black76_price(
            case["kind"], case["forward"], case["strike"], case["years"], case["rate"], case["vol"], rate_from=RATE_FROM
        )
        assert rust == pytest.approx(case["price"], rel=1e-10, abs=1e-10 * max(case["forward"], case["strike"]))
    for case in reference["ivs"]:
        rust, reason = native.options_implied_volatility(
            case["kind"],
            case["price"],
            case["forward"],
            case["strike"],
            case["years"],
            case["rate"],
            rate_from=RATE_FROM,
        )
        if case["error"] == "AboveMaximumException":
            assert reason == "ABOVE_UPPER_BOUND"
        elif case["error"] == "BelowIntrinsicException":
            assert reason in {"BELOW_INTRINSIC", "NO_TIME_VALUE"}
        elif rust is None:
            assert reason == "NO_TIME_VALUE"


def test_open_interest_units() -> None:
    assert native.options_open_interest(1_200, "CONTRACTS", 65) == ("1200", 78_000)
    assert native.options_open_interest(78_000, "UNITS", 65) == ("1200", 78_000)
    assert native.options_open_interest(78_000, "UNKNOWN", 65) == (None, None)
    with pytest.raises(ValueError, match="UNKNOWN_OI_UNIT"):
        native.options_open_interest(1, "LOTS", 65)


def test_forward_sources_and_refusals() -> None:
    assert native.options_forward(0.1, 0.0, future=24_150.0, spot=24_000.0, carry_yield=0.0, rate_from=RATE_FROM) == (
        24_150.0,
        "FUTURE",
    )
    price, source = native.options_forward(
        0.1, 0.0, quotes=[(24_000.0, 200.0, 150.0)], spot=24_000.0, carry_yield=0.0, rate_from=RATE_FROM
    )
    assert (price, source) == (24_050.0, "PUT_CALL_PARITY")
    assert native.options_forward(0.1, 0.07, spot=24_000.0, carry_yield=0.0, rate_from=RATE_FROM)[1] == "CARRY"
    assert native.options_forward(0.1, 0.07, rate_from=RATE_FROM) is None
    with pytest.raises(ValueError, match="MISSING_CARRY_YIELD"):
        native.options_forward(0.1, 0.07, spot=24_000.0, rate_from=RATE_FROM)
    with pytest.raises(ValueError, match="NON_POSITIVE_STRIKE"):
        native.options_black76_price("CE", 100.0, 0.0, 1.0, 0.0, 0.2, rate_from=RATE_FROM)
    with pytest.raises(ValueError, match="UNKNOWN_OPTION_KIND"):
        native.options_black76_price("CALL", 100.0, 100.0, 1.0, 0.0, 0.2, rate_from=RATE_FROM)


def test_settled_after_the_cut_off() -> None:
    cutoff = 1_798_106_400_000  # 2026-12-24 15:30 IST, in Unix milliseconds
    assert native.options_years_to_expiry(cutoff + 1, cutoff) == 0.0
    assert native.options_years_to_expiry(cutoff - 3_600_000, cutoff) == pytest.approx(1 / (24 * 365))
    greeks = native.options_black76_greeks("PE", 23_900.0, 24_000.0, 0.0, 0.065, 0.2, rate_from=RATE_FROM)
    assert greeks == {"delta": -1.0, "gamma": 0.0, "vega": 0.0, "theta": 0.0, "rho": 0.0, "valuation": "SETTLED"}


# ---------------------------------------------------------------------------
# The dated risk-free rate, open-interest units, GEX and max pain
# ---------------------------------------------------------------------------


def test_rate_is_dated_and_has_no_default() -> None:
    with pytest.raises(TypeError, match="rate_from"):
        native.options_black76_price("CE", 100.0, 100.0, 1.0, 0.05, 0.2)  # type: ignore[call-arg]
    with pytest.raises(ValueError, match="INVALID_RATE_DATE"):
        native.options_black76_price("CE", 100.0, 100.0, 1.0, 0.05, 0.2, rate_from="13 Dec 2026")
    with pytest.raises(ValueError, match="NON_FINITE_INPUT"):
        native.options_black76_price("CE", 100.0, 100.0, 1.0, math.nan, 0.2, rate_from=RATE_FROM)


def test_broker_feeds_have_no_documented_oi_unit() -> None:
    for broker in ("dhan", "upstox", "kotakneo", "indmoney", "deltaexchange"):
        assert native.options_broker_oi_unit(broker) == "UNKNOWN"
    with pytest.raises(ValueError, match="UNKNOWN_BROKER"):
        native.options_broker_oi_unit("nobroker")


def _chain() -> list[StrikeData]:
    rows = []
    for i, strike in enumerate(range(23_700, 24_400, 100)):
        rows.append(
            StrikeData(
                strike_price=float(strike),
                ce_oi=400 + 150 * i,
                pe_oi=1_500 - 180 * i,
                ce_gamma=0.00031 - 0.00002 * abs(i - 3),
                pe_gamma=0.00029 - 0.00002 * abs(i - 3),
            )
        )
    return rows


def test_gamma_exposure_against_the_screener() -> None:
    chain, spot, lot = _chain(), 24_013.5, 65
    python = calculate_gex(OptionChainSnapshot(spot_price=spot, strikes=chain), spot=spot, lot_size=lot)
    rows = [(s.strike_price, s.ce_gamma, s.pe_gamma, s.ce_oi, s.pe_oi) for s in chain]
    # The screener's formula assumes contracts.
    rust = native.options_gamma_exposure(rows, "CONTRACTS", spot, lot)
    assert rust is not None
    assert rust["total_net"] == pytest.approx(python.total_net_gex, rel=1e-12)
    assert rust["total_call"] == pytest.approx(python.total_call_gex, rel=1e-12)
    for (strike, call, put, net), line in zip(rust["strikes"], python.strikes, strict=True):
        assert (strike, call, put) == pytest.approx((line.strike_price, line.call_gex, line.put_gex), rel=1e-12)
        assert net == pytest.approx(line.net_gex, rel=1e-12, abs=1e-6)
    units = [(k, cg, pg, c * lot, p * lot) for k, cg, pg, c, p in rows]
    assert native.options_gamma_exposure(units, "UNITS", spot, lot) == rust
    # Signed-off decision: an unknown unit gives nothing, not a guess.
    assert native.options_gamma_exposure(rows, "UNKNOWN", spot, lot) is None


def test_max_pain_against_the_screener() -> None:
    chain, lot = _chain(), 65
    python = OIAnalysis.max_pain(OptionChainSnapshot(strikes=chain))
    rows = [(s.strike_price, s.ce_oi, s.pe_oi) for s in chain]
    rust = native.options_max_pain(rows, "CONTRACTS", lot)
    assert rust is not None
    assert rust["strike"] == python.max_pain_strike
    # The screener sums raw open interest; Rust counts units of the underlying.
    assert rust["payout"] == pytest.approx(python.total_loss_at_max_pain * lot, rel=1e-12)
    assert native.options_max_pain(rows, "UNKNOWN", lot) is None
    assert native.options_max_pain([(24_000.0, 0, 0)], "CONTRACTS", lot) is None
