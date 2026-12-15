"""The Rust option maths against the golden vectors.

Inputs and the old Python copies' answers come from
``crates/core/tests/vectors/options/``. The screener's Python copies were
recorded there before they were deleted; their callers now use these native
functions, so the recorded answers are the comparison.

Where a copy differed from the Rust on purpose (settled Greeks, zero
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
import flinttrade_native.options as public
import pytest

pytestmark = pytest.mark.unit

# The date a test rate applies from. It plays no part in the maths; every
# discounting function takes one because the rate is a dated setting.
RATE_FROM = "2026-01-01"

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "options"


@cache
def _vectors(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / name).read_text(encoding="utf-8"))


def _args(case: dict[str, Any]) -> tuple[float, float, float, float, float]:
    return case["spot"], case["strike"], case["years"], case["rate"], case["vol"]


def _rounded(rust: float, python: float, digits: int) -> bool:
    return abs(rust - python) <= 0.5 * 10.0**-digits + 1e-8 + 1e-9 * abs(python)


def _live(case: dict[str, Any]) -> bool:
    return case["years"] > 0 and case["vol"] > 0


# ---------------------------------------------------------------------------
# flinttrade_screener.greeks (local_greeks, gamma_density)
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("case", _vectors("screener_greeks.json")["cases"])
def test_screener_greeks(case: dict[str, Any]) -> None:
    args = _args(case)
    python_value = case["value"]
    rust_value = native.options_black_scholes_price(case["kind"], *args[:4], case["vol"], rate_from=RATE_FROM)
    rust = native.options_black_scholes_greeks(case["kind"], *args[:4], case["vol"], rate_from=RATE_FROM)
    if case["vol"] == 0 and case["years"] > 0:
        # Register "Zero volatility": the copy answers undiscounted intrinsic.
        assert rust_value == pytest.approx(
            max(
                0.0,
                (1 if case["kind"] == "CE" else -1)
                * (case["spot"] - case["strike"] * math.exp(-case["rate"] * case["years"])),
            )
        )
    else:
        assert rust_value == pytest.approx(python_value, rel=1e-12, abs=1e-9 * case["spot"])
    if not _live(case):
        # Register "Settled delta": the copy returned every Greek as 0.
        assert case["delta"] == 0.0
        return
    assert _rounded(rust["delta"], case["delta"], 4)
    assert _rounded(rust["gamma"], case["gamma"], 6)
    assert _rounded(rust["theta"], case["theta"], 2)
    assert _rounded(rust["vega"], case["vega"], 2)


@pytest.mark.parametrize("case", _vectors("portfolio_rho.json")["cases"])
def test_portfolio_rho(case: dict[str, Any]) -> None:
    python = case["rho"]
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
    python = case["price"]
    rust = native.options_black_scholes_price(case["kind"], *_args(case)[:4], case["vol"], rate_from=RATE_FROM)
    if case["vol"] == 0 and case["years"] > 0:
        return  # Register "Zero volatility".
    # Register "ln epsilon": the copy prices ln(S / K + 1e-9).
    assert abs(rust - python) <= 2e-9 * case["strike"] + 1e-9 + 1e-12 * abs(python)


def _engine_legs(strategy: dict[str, Any]) -> list[tuple[str, str, int, float, float]]:
    return [
        (kind, side, lots * lot_size, float(strike), premium)
        for side, kind, strike, lots, premium, lot_size in strategy["legs"]
    ]


@pytest.mark.parametrize(
    "strategy", _vectors("payoff_engine.json")["strategies"], ids=lambda s: f"{s['name']}-{s['days']}d"
)
def test_payoff_engine_strategy(strategy: dict[str, Any]) -> None:
    rust_legs = _engine_legs(strategy)
    spot, iv, days, rate = strategy["spot"], strategy["iv"], strategy["days"], strategy["rate"]

    prices = [point[0] for point in strategy["at_expiry"]]
    for rust, (_, pnl) in zip(native.options_payoff_at_expiry(rust_legs, prices), strategy["at_expiry"], strict=True):
        assert _rounded(rust, pnl, 2)

    summary = native.options_payoff_summary(rust_legs)
    assert _rounded(summary["net_premium"], strategy["net_premium"], 2)
    # Register "Sampled maximum profit and loss": the copy read extremes off
    # spot +-30% and never reported a side as unbounded.
    assert strategy["max_profit"] is not None and strategy["max_loss"] is not None
    if summary["max_profit_kind"] == "FINITE":
        assert strategy["max_profit"] <= summary["max_profit"] + 0.005
    if summary["max_loss_kind"] == "FINITE":
        assert strategy["max_loss"] >= summary["max_loss"] - 0.005

    # Register "Monte Carlo probability of profit".
    years = days / 365.0
    exact = native.options_probability_of_profit(rust_legs, spot * math.exp(rate * years), iv, years)
    error = math.sqrt(exact * (1 - exact) / _vectors("payoff_engine.json")["monte_carlo_samples"])
    assert abs(exact - strategy["pop"]) <= 4 * error + 2e-3

    greeks = native.options_position_greeks(rust_legs, "SPOT", spot, iv, years, rate, rate_from=RATE_FROM)
    units = sum(leg[2] for leg in rust_legs)
    assert abs(greeks["delta"] - strategy["net_delta"]) <= units * 0.5e-6 + 0.5e-4
    assert abs(greeks["vega"] - strategy["net_vega"]) <= units * 0.5e-4 + 0.5e-4
    assert abs(greeks["theta"] - strategy["net_theta"]) <= units * 0.5e-4 + 0.5e-4


def test_payoff_engine_curve_before_expiry() -> None:
    for strategy in _vectors("payoff_engine.json")["strategies"]:
        rust_legs = _engine_legs(strategy)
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


# The fixed rate the deleted vol-surface copy discounted at, as recorded.
_VS_RATE = _vectors("vol_surface.json")["discount_rate"]


@pytest.mark.parametrize("case", _vectors("vol_surface.json")["prices"])
def test_vol_surface_price(case: dict[str, Any]) -> None:
    python = case["price"]
    if case["vol"] == 0:
        return  # Register "Zero volatility".
    rust = native.options_black76_price(
        "CE", case["forward"], case["strike"], case["years"], _VS_RATE, case["vol"], rate_from=RATE_FROM
    )
    assert rust == pytest.approx(python, rel=1e-12, abs=1e-10 * case["forward"])


@pytest.mark.parametrize("case", _vectors("vol_surface.json")["ivs"])
def test_vol_surface_iv(case: dict[str, Any]) -> None:
    forward, strike, years, price = case["forward"], case["strike"], case["years"], case["price"]
    python = case["iv"]
    rust, reason = native.options_implied_volatility("CE", price, forward, strike, years, _VS_RATE, rate_from=RATE_FROM)

    def reprice(vol: float) -> float:
        return native.options_black76_price("CE", forward, strike, years, _VS_RATE, vol, rate_from=RATE_FROM)

    converged = 0.001 < python < 5.0 and abs(reprice(python) - price) < 1e-6
    if converged:
        assert rust is not None
        vega = (
            native.options_black76_greeks("CE", forward, strike, years, _VS_RATE, rust, rate_from=RATE_FROM)["vega"]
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
# The tick engine and the independent reference
# ---------------------------------------------------------------------------


def test_tick_engine() -> None:
    """The tick engine's ``black_scholes_greeks`` is the core's Black-Scholes.

    ``tick_engine.json`` holds what the engine's own copy answered before it
    moved onto ``flinttrade-core``. With time left and a volatility above 0
    the engine answers exactly what the core answers, within the copy's
    Abramowitz and Stegun error of what the copy answered (register "normal
    CDF"). At or after expiry it settles, delta 1 in the money and every other
    Greek 0 (register "Settled delta"); with no volatility and time left it
    still answers every Greek 0, as the copy did.
    """
    import tick_engine  # built by uv sync; a missing extension fails rather than skips

    for case in _vectors("tick_engine.json")["cases"]:
        engine = tick_engine.black_scholes_greeks(
            case["spot"], case["strike"], case["rate"], case["vol"], case["years"], case["kind"] == "CE"
        )
        greeks = (engine.delta, engine.gamma, engine.theta, engine.vega, engine.rho)
        if case["years"] <= 0:
            # Register "Settled delta": exchange settlement.
            if case["kind"] == "CE":
                delta = 1.0 if case["spot"] > case["strike"] else 0.0
            else:
                delta = -1.0 if case["spot"] < case["strike"] else 0.0
            assert greeks == (delta, 0.0, 0.0, 0.0, 0.0)
            continue
        if not _live(case):
            assert greeks == (case["delta"], case["gamma"], case["theta"], case["vega"], case["rho"])
            continue
        rust = native.options_black_scholes_greeks(case["kind"], *_args(case)[:4], case["vol"], rate_from=RATE_FROM)
        assert greeks == (rust["delta"], rust["gamma"], rust["theta"], rust["vega"], rust["rho"])
        assert abs(engine.delta - case["delta"]) <= 2e-7
        assert engine.gamma == pytest.approx(case["gamma"], rel=1e-12)
        assert engine.vega == pytest.approx(case["vega"], rel=1e-12)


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


def _chain() -> list[tuple[float, float, float, int, int]]:
    """``(strike, call gamma, put gamma, call OI, put OI)`` rows."""
    return [
        (
            float(strike),
            0.00031 - 0.00002 * abs(i - 3),
            0.00029 - 0.00002 * abs(i - 3),
            400 + 150 * i,
            1_500 - 180 * i,
        )
        for i, strike in enumerate(range(23_700, 24_400, 100))
    ]


def test_gamma_exposure_against_the_formula() -> None:
    # The deleted screener copy: +-gamma x OI in contracts x lot x spot^2 / 100.
    rows, spot, lot = _chain(), 24_013.5, 65
    rust = native.options_gamma_exposure(rows, "CONTRACTS", spot, lot)
    assert rust is not None
    expected = [(k, cg * c * lot * spot**2 / 100, -(pg * p * lot * spot**2 / 100)) for k, cg, pg, c, p in rows]
    for (strike, call, put, net), (k, call_gex, put_gex) in zip(rust["strikes"], expected, strict=True):
        assert (strike, call, put) == pytest.approx((k, call_gex, put_gex), rel=1e-12)
        assert net == pytest.approx(call_gex + put_gex, rel=1e-12, abs=1e-6)
    assert rust["total_call"] == pytest.approx(math.fsum(e[1] for e in expected), rel=1e-12)
    assert rust["total_net"] == pytest.approx(math.fsum(e[1] + e[2] for e in expected), rel=1e-12)
    units = [(k, cg, pg, c * lot, p * lot) for k, cg, pg, c, p in rows]
    assert native.options_gamma_exposure(units, "UNITS", spot, lot) == rust
    # Signed-off decision: an unknown unit gives nothing, not a guess.
    assert native.options_gamma_exposure(rows, "UNKNOWN", spot, lot) is None


def test_max_pain_against_brute_force() -> None:
    lot = 65
    rows = [(k, c, p) for k, _cg, _pg, c, p in _chain()]

    def payout(settle: float) -> float:
        return sum(c * lot * max(0.0, settle - k) + p * lot * max(0.0, k - settle) for k, c, p in rows)

    expected = min((k for k, _c, _p in rows), key=payout)
    rust = native.options_max_pain(rows, "CONTRACTS", lot)
    assert rust is not None
    assert rust["strike"] == expected
    # Payouts are in price x units of the underlying.
    assert rust["payout"] == pytest.approx(payout(expected), rel=1e-12)
    assert native.options_max_pain(rows, "UNKNOWN", lot) is None
    assert native.options_max_pain([(24_000.0, 0, 0)], "CONTRACTS", lot) is None


# ---------------------------------------------------------------------------
# The public module and the helpers the screener calls
# ---------------------------------------------------------------------------


def test_public_module_re_exports_the_option_functions() -> None:
    for name in public.__all__:
        assert getattr(public, name) is getattr(native, name)
    assert "options_years_from_days" in public.__all__


def test_years_from_days_counts_calendar_days() -> None:
    assert public.options_years_from_days(73) == pytest.approx(0.2)
    assert public.options_years_from_days(365) == 1.0
    assert public.options_years_from_days(0) == 0.0
    assert public.options_years_from_days(-3) == 0.0


def test_normal_cdf() -> None:
    assert public.options_normal_cdf(0.0) == pytest.approx(0.5, abs=1e-15)
    assert public.options_normal_cdf(10.0) == pytest.approx(1.0, abs=1e-15)
    assert public.options_normal_cdf(-10.0) == pytest.approx(0.0, abs=1e-15)


def test_black_scholes_reference_value_and_parity() -> None:
    # S=100, K=100, T=1y, r=0.05, sigma=0.20 -> about 10.45 (moved from the screener tests).
    call = public.options_black_scholes_price("CE", 100.0, 100.0, 1.0, 0.05, 0.2, rate_from=RATE_FROM)
    put = public.options_black_scholes_price("PE", 100.0, 100.0, 1.0, 0.05, 0.2, rate_from=RATE_FROM)
    assert call == pytest.approx(10.4506, abs=1e-4)
    assert put == pytest.approx(call - 100.0 + 100.0 * math.exp(-0.05), abs=1e-12)


@pytest.mark.parametrize(("kind", "spot", "expected"), [("CE", 105.0, 5.0), ("CE", 95.0, 0.0), ("PE", 95.0, 5.0)])
def test_black_scholes_at_expiry_is_intrinsic(kind: str, spot: float, expected: float) -> None:
    price = public.options_black_scholes_price(kind, spot, 100.0, 0.0, 0.05, 0.2, rate_from=RATE_FROM)
    assert price == pytest.approx(expected)
