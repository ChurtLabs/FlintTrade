"""Tests for the options payoff analysis engine.

All tests are self-contained — no API calls, no broker connection required.
Uses pytest with --import-mode=importlib (set in pyproject.toml).

The maths is the native core's; these tests check the engine's conversion and
the behaviour callers see (exact summary, Black-76 Greeks on the forward,
"not available" with a reason code when the forward or rate is missing).
"""

from __future__ import annotations

import math
from datetime import date

import pytest
from flinttrade_core.risk_free_rate import RATE_NOT_SET, RiskFreeRate
from flinttrade_native.options import options_black76_greeks, options_payoff_at_expiry

from flinttrade_screener.options_payoff import (
    FORWARD_UNAVAILABLE,
    OptionLeg,
    OptionsPayoffEngine,
    PayoffAnalysis,
    native_legs,
    net_premium,
    strategy_forward,
)

# A dated test rate; production reads the 91-day T-bill setting.
RATE = RiskFreeRate(0.05, date(2026, 1, 1))


def _pnl(leg: OptionLeg, price: float) -> float:
    """One leg's P&L at expiry at ``price``."""
    return options_payoff_at_expiry(native_legs([leg]), [price])[0]


def _calc(engine: OptionsPayoffEngine, legs: list[OptionLeg], **kwargs) -> PayoffAnalysis:
    """``calculate`` with a 20% IV, 30 days, the test rate and a future at 24000."""
    kwargs.setdefault("spot", 24000)
    kwargs.setdefault("iv", 0.20)
    kwargs.setdefault("days_to_expiry", 30)
    kwargs.setdefault("rate", RATE)
    kwargs.setdefault("future_price", 24000.0)
    return engine.calculate(legs, **kwargs)


# ---------------------------------------------------------------------------
# Fixtures
# ---------------------------------------------------------------------------

@pytest.fixture
def engine() -> OptionsPayoffEngine:
    return OptionsPayoffEngine()


@pytest.fixture
def long_call() -> OptionLeg:
    return OptionLeg(side="BUY", option_type="CE", strike=24000, lots=1, premium=200)


@pytest.fixture
def short_call() -> OptionLeg:
    return OptionLeg(side="SELL", option_type="CE", strike=24000, lots=1, premium=200)


@pytest.fixture
def long_put() -> OptionLeg:
    return OptionLeg(side="BUY", option_type="PE", strike=24000, lots=1, premium=210)


@pytest.fixture
def short_put() -> OptionLeg:
    return OptionLeg(side="SELL", option_type="PE", strike=24000, lots=1, premium=210)


@pytest.fixture
def short_straddle(short_call, short_put) -> list[OptionLeg]:
    return [short_call, short_put]


@pytest.fixture
def long_straddle(long_call, long_put) -> list[OptionLeg]:
    return [long_call, long_put]


# ---------------------------------------------------------------------------
# OptionLeg model tests
# ---------------------------------------------------------------------------

class TestOptionLeg:
    """Tests for the OptionLeg Pydantic model."""

    def test_quantity_is_lots_times_lot_size(self):
        leg = OptionLeg(side="BUY", option_type="CE", strike=24000, lots=3, premium=100, lot_size=75)
        assert leg.quantity == 225

    def test_sign_buy_is_positive(self, long_call):
        assert long_call.sign == 1

    def test_sign_sell_is_negative(self, short_call):
        assert short_call.sign == -1

    def test_ce_intrinsic_itm(self, long_call):
        # Call ITM: spot > strike
        assert _pnl(long_call, 25000) + long_call.premium == pytest.approx(1000.0)

    def test_ce_intrinsic_otm(self, long_call):
        # Call OTM: spot < strike → 0
        assert _pnl(long_call, 23000) + long_call.premium == pytest.approx(0.0)

    def test_pe_intrinsic_itm(self, long_put):
        # Put ITM: spot < strike
        assert _pnl(long_put, 23000) + long_put.premium == pytest.approx(1000.0)

    def test_pe_intrinsic_otm(self, long_put):
        assert _pnl(long_put, 25000) + long_put.premium == pytest.approx(0.0)

    def test_long_call_pnl_at_expiry_profit(self, long_call):
        # Bought at 200, spot = 24500 → intrinsic 500 → P&L = 300
        assert _pnl(long_call, 24500) == pytest.approx(300.0)

    def test_long_call_pnl_at_expiry_loss(self, long_call):
        # OTM: intrinsic 0, paid 200 → loss 200
        assert _pnl(long_call, 23000) == pytest.approx(-200.0)

    def test_short_call_pnl_at_expiry_profit(self, short_call):
        # OTM: received 200, pay 0 → profit 200
        assert _pnl(short_call, 23000) == pytest.approx(200.0)

    def test_short_call_pnl_at_expiry_loss(self, short_call):
        # ITM: intrinsic 500, received 200 → loss 300
        assert _pnl(short_call, 24500) == pytest.approx(-300.0)

    def test_invalid_strike_raises(self):
        with pytest.raises(Exception):
            OptionLeg(side="BUY", option_type="CE", strike=-100, lots=1, premium=50)

    def test_invalid_side_raises(self):
        with pytest.raises(Exception):
            OptionLeg(side="HOLD", option_type="CE", strike=24000, lots=1, premium=50)

    def test_invalid_option_type_raises(self):
        with pytest.raises(Exception):
            OptionLeg(side="BUY", option_type="FUT", strike=24000, lots=1, premium=50)


# ---------------------------------------------------------------------------
# Payoff at expiry
# ---------------------------------------------------------------------------

class TestPayoffAtExpiry:
    """Tests for OptionsPayoffEngine.payoff_at_expiry."""

    def test_returns_correct_count(self, engine, short_straddle):
        points = engine.payoff_at_expiry(short_straddle, spot_range=(20000, 28000), n_points=100)
        assert len(points) == 100

    def test_points_sorted_ascending(self, engine, long_call):
        points = engine.payoff_at_expiry([long_call], spot_range=(22000, 26000), n_points=50)
        spots = [p.spot for p in points]
        assert spots == sorted(spots)

    def test_short_straddle_max_profit_at_atm(self, engine, short_straddle):
        # Short straddle: max profit when spot == strike at expiry
        points = engine.payoff_at_expiry(
            short_straddle, spot_range=(23000, 25000), n_points=200
        )
        atm_points = [p for p in points if abs(p.spot - 24000) < 15]
        assert atm_points, "No ATM points found in range"
        max_pnl_near_atm = max(p.pnl for p in atm_points)
        # Net premium = 200 + 210 = 410 per lot
        assert max_pnl_near_atm == pytest.approx(410.0, abs=30.0)

    def test_long_straddle_loss_at_atm(self, engine, long_straddle):
        points = engine.payoff_at_expiry(
            long_straddle, spot_range=(23500, 24500), n_points=100
        )
        atm_points = [p for p in points if abs(p.spot - 24000) < 15]
        assert atm_points
        min_pnl_near_atm = min(p.pnl for p in atm_points)
        assert min_pnl_near_atm == pytest.approx(-410.0, abs=30.0)

    def test_empty_legs_returns_empty(self, engine):
        points = engine.payoff_at_expiry([], spot_range=(22000, 26000))
        assert points == []

    def test_invalid_range_returns_empty(self, engine, long_call):
        points = engine.payoff_at_expiry([long_call], spot_range=(26000, 22000))
        assert points == []

    def test_single_long_call_payoff_shape(self, engine, long_call):
        points = engine.payoff_at_expiry([long_call], spot_range=(22000, 26000), n_points=100)
        # All spots below 24000: pnl == -premium = -200
        otm = [p for p in points if p.spot < 24000]
        for p in otm:
            assert p.pnl == pytest.approx(-200.0, abs=0.5)
        # Some spots above 24000 should have positive pnl
        itm = [p for p in points if p.spot > 24200]
        assert any(p.pnl > 0 for p in itm)

    def test_lot_size_scales_pnl(self, engine):
        leg_1 = OptionLeg(side="SELL", option_type="CE", strike=24000, lots=1, premium=200, lot_size=75)
        leg_2 = OptionLeg(side="SELL", option_type="CE", strike=24000, lots=1, premium=200, lot_size=1)
        points_1 = engine.payoff_at_expiry([leg_1], spot_range=(23000, 23500), n_points=5)
        points_2 = engine.payoff_at_expiry([leg_2], spot_range=(23000, 23500), n_points=5)
        for p1, p2 in zip(points_1, points_2):
            assert p1.pnl == pytest.approx(p2.pnl * 75, rel=1e-6)


# ---------------------------------------------------------------------------
# Payoff before expiry
# ---------------------------------------------------------------------------

class TestPayoffBeforeExpiry:
    """Tests for OptionsPayoffEngine.payoff_before_expiry (Black-76 on the forward)."""

    def test_returns_correct_count(self, engine, long_call):
        points = engine.payoff_before_expiry([long_call], forward=24000, iv=0.20, days=30, rate=RATE, n_points=100)
        assert len(points) == 100

    def test_pnl_is_finite(self, engine, long_call):
        points = engine.payoff_before_expiry([long_call], forward=24000, iv=0.20, days=30, rate=RATE)
        assert all(math.isfinite(p.pnl) for p in points)

    def test_long_call_at_entry_spot_near_zero_pnl(self, engine):
        # A 30-day, IV=20% at-the-money call on a 24000 forward is worth about
        # 24000 * 0.20 * sqrt(30/365) / sqrt(2π) ≈ 550, discounted.
        # We use premium=550 (close to fair value) → P&L near the forward should be near 0.
        realistic_leg = OptionLeg(side="BUY", option_type="CE", strike=24000, lots=1, premium=550)
        points = engine.payoff_before_expiry(
            [realistic_leg], forward=24000, iv=0.20, days=30, rate=RATE, n_points=200
        )
        closest = min(points, key=lambda p: abs(p.spot - 24000))
        # The P&L at the forward with a fair premium should be within 10% of the premium
        assert abs(closest.pnl) < realistic_leg.premium * 0.10

    def test_zero_days_matches_expiry_payoff(self, engine, long_call):
        """At 0 days, the before-expiry payoff is the expiry payoff."""
        before = engine.payoff_before_expiry([long_call], forward=24000, iv=0.20, days=0, rate=RATE, n_points=50)
        expiry = engine.payoff_at_expiry([long_call], spot_range=(24000 * 0.7, 24000 * 1.3), n_points=50)
        for b, e in zip(before, expiry, strict=True):
            assert b.spot == pytest.approx(e.spot)
            assert b.pnl == pytest.approx(e.pnl, abs=0.01)


# ---------------------------------------------------------------------------
# Probability of Profit
# ---------------------------------------------------------------------------

class TestProbabilityOfProfit:
    """Tests for OptionsPayoffEngine.probability_of_profit (lognormal at the forward)."""

    def test_pop_in_range(self, engine, short_straddle):
        pop = engine.probability_of_profit(short_straddle, forward=24000, iv=0.20, days=30)
        assert 0.0 <= pop <= 1.0

    def test_short_straddle_pop_reasonable(self, engine, short_straddle):
        # Short straddle with 410 combined premium, forward=24000 → breakevens at
        # 23590 and 24410. With IV=20%, 30 days, the lognormal distribution
        # gives ~20-35% probability of staying within that range.
        pop = engine.probability_of_profit(short_straddle, forward=24000, iv=0.20, days=30)
        assert pop > 0.15
        assert pop < 0.60

    def test_deep_otm_short_call_high_pop(self, engine):
        # Short call far OTM → very high probability of expiring worthless
        leg = OptionLeg(side="SELL", option_type="CE", strike=30000, lots=1, premium=5)
        pop = engine.probability_of_profit([leg], forward=24000, iv=0.20, days=30)
        assert pop > 0.8

    def test_deep_itm_long_call_high_pop(self, engine):
        # Long call deeply ITM with premium well below intrinsic value.
        # Strike=18000, forward=24000 → breakeven=22000, ~8.3% below the forward.
        leg = OptionLeg(side="BUY", option_type="CE", strike=18000, lots=1, premium=4000)
        pop = engine.probability_of_profit([leg], forward=24000, iv=0.20, days=30)
        assert pop > 0.85

    def test_zero_days_settles(self, engine, short_straddle):
        # At expiry the outcome is known: the forward is inside the breakevens.
        pop = engine.probability_of_profit(short_straddle, forward=24000, iv=0.20, days=0)
        assert pop == pytest.approx(1.0)

    def test_returns_deterministic(self, engine, short_straddle):
        pop1 = engine.probability_of_profit(short_straddle, forward=24000, iv=0.20, days=30)
        pop2 = engine.probability_of_profit(short_straddle, forward=24000, iv=0.20, days=30)
        assert pop1 == pop2


# ---------------------------------------------------------------------------
# Full calculate method
# ---------------------------------------------------------------------------

class TestCalculate:
    """Integration tests for OptionsPayoffEngine.calculate."""

    def test_returns_payoff_analysis(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        assert isinstance(result, PayoffAnalysis)

    def test_points_not_empty(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        assert len(result.points) == 200

    def test_net_premium_short_straddle(self, engine, short_straddle):
        # Sell CE 200 + Sell PE 210 = credit 410
        result = _calc(engine, short_straddle)
        assert result.net_premium == pytest.approx(410.0)
        assert net_premium(short_straddle) == pytest.approx(410.0)

    def test_net_premium_long_straddle(self, engine, long_straddle):
        # Buy CE 200 + Buy PE 210 = debit 410
        result = _calc(engine, long_straddle)
        assert result.net_premium == pytest.approx(-410.0)

    def test_breakevens_exist_for_straddle(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        assert len(result.breakevens) == 2

    def test_short_straddle_breakevens_exact(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        assert result.breakevens == pytest.approx([23590.0, 24410.0])

    def test_greeks_are_finite(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        for value in (result.net_delta, result.net_gamma, result.net_theta, result.net_vega, result.net_rho):
            assert value is not None
            assert math.isfinite(value)
        assert result.greeks_unavailable_reason is None

    def test_short_straddle_near_delta_neutral(self, engine, short_straddle):
        # ATM straddle on the forward → delta (per unit, unrounded) close to zero
        result = _calc(engine, short_straddle)
        assert result.net_delta is not None
        assert abs(result.net_delta) < 0.1

    def test_greeks_are_black76_on_the_forward(self, engine, long_call):
        # Vega per volatility point, theta per calendar day, unrounded.
        result = _calc(engine, [long_call], future_price=24100.0)
        expected = options_black76_greeks(
            "CE", 24100.0, 24000.0, 30 / 365, RATE.rate, 0.20, rate_from=RATE.rate_from
        )
        assert result.forward == 24100.0
        assert result.forward_source == "FUTURE"
        assert result.net_delta == pytest.approx(expected["delta"], rel=1e-12)
        assert result.net_vega == pytest.approx(expected["vega"], rel=1e-12)
        assert result.net_theta == pytest.approx(expected["theta"], rel=1e-12)
        assert result.net_rho == pytest.approx(expected["rho"], rel=1e-12)
        assert result.rate == RATE.rate
        assert result.rate_applies_from == "2026-01-01"

    def test_no_forward_answers_not_available(self, engine, short_straddle):
        result = _calc(engine, short_straddle, future_price=None)
        assert result.forward is None
        assert result.net_delta is None
        assert result.pop is None
        assert result.greeks_unavailable_reason == FORWARD_UNAVAILABLE
        assert result.pop_unavailable_reason == FORWARD_UNAVAILABLE
        # The exact expiry summary needs neither.
        assert result.net_premium == pytest.approx(410.0)

    def test_no_rate_keeps_pop_but_not_greeks(self, engine, short_straddle):
        result = _calc(engine, short_straddle, rate=None)
        assert result.net_delta is None
        assert result.greeks_unavailable_reason == RATE_NOT_SET
        assert result.pop is not None

    def test_no_rate_passes_the_reading_reason(self, engine, short_straddle):
        result = _calc(engine, short_straddle, rate=None, rate_reason="RATE_INVALID")
        assert result.greeks_unavailable_reason == "RATE_INVALID"

    def test_forward_from_spot_and_carry(self, engine, short_straddle):
        result = _calc(engine, short_straddle, future_price=None, carry_yield=0.01)
        assert result.forward is not None
        assert result.forward > 24000
        assert result.forward_source is not None
        assert result.forward_source != "FUTURE"

    def test_strategy_forward_without_rate_needs_a_future(self):
        assert strategy_forward(0.1, None, future_price=24050.0) == (24050.0, "FUTURE")
        assert strategy_forward(0.1, None, spot=24000.0, carry_yield=0.01) is None

    def test_max_profit_le_net_premium_for_short_straddle(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        # Max profit at expiry is exactly the net premium received
        assert result.max_profit == pytest.approx(result.net_premium)

    def test_short_call_loss_is_unbounded(self, engine, short_call):
        result = _calc(engine, [short_call])
        assert result.max_loss is None
        assert result.max_loss_kind == "UNBOUNDED"
        assert result.max_profit == pytest.approx(200.0)

    def test_empty_legs_returns_zero_analysis(self, engine):
        result = _calc(engine, [])
        assert result.net_premium == 0.0
        assert result.pop == 0.0
        assert result.points == []
        assert result.breakevens == []

    def test_pop_in_range(self, engine, short_straddle):
        result = _calc(engine, short_straddle)
        assert result.pop is not None
        assert 0.0 <= result.pop <= 1.0

    def test_lot_size_scales_max_profit(self, engine):
        leg_1 = OptionLeg(side="SELL", option_type="CE", strike=24500, lots=1, premium=100, lot_size=1)
        leg_2 = OptionLeg(side="SELL", option_type="CE", strike=24500, lots=1, premium=100, lot_size=75)
        r1 = _calc(engine, [leg_1])
        r2 = _calc(engine, [leg_2])
        assert r2.max_profit == pytest.approx(r1.max_profit * 75, rel=1e-12)

    def test_bull_call_spread(self, engine):
        """Bull call spread: buy lower strike CE, sell higher strike CE."""
        buy_leg = OptionLeg(side="BUY", option_type="CE", strike=24000, lots=1, premium=200)
        sell_leg = OptionLeg(side="SELL", option_type="CE", strike=24500, lots=1, premium=80)
        result = _calc(engine, [buy_leg, sell_leg])
        # Net premium = debit (paid 200, received 80 = -120)
        assert result.net_premium == pytest.approx(-120.0)
        # Max profit = spread width (500) - debit (120) = 380, exactly
        assert result.max_profit == pytest.approx(380.0)
        # Max loss = debit = 120
        assert result.max_loss == pytest.approx(-120.0)
        assert result.breakevens == pytest.approx([24120.0])

    def test_invalid_input_raises_a_code(self, engine, long_call):
        with pytest.raises(ValueError):
            _calc(engine, [long_call], iv=-0.2)


# ---------------------------------------------------------------------------
# Breakevens (exact, from the native summary)
# ---------------------------------------------------------------------------

class TestBreakevens:
    """Breakevens are exact; the old sampled finder's cases, on the summary."""

    def test_simple_sign_change(self, engine):
        leg = OptionLeg(side="BUY", option_type="CE", strike=100, lots=1, premium=5)
        assert _calc(engine, [leg], spot=100, future_price=100.0).breakevens == pytest.approx([105.0])

    def test_two_crossings(self, engine, short_straddle):
        bes = _calc(engine, short_straddle).breakevens
        assert len(bes) == 2
        assert bes[0] < 24000 < bes[1]

    def test_empty_list_returns_empty(self, engine):
        assert _calc(engine, []).breakevens == []
