"""Tests for volatility surface interpolation module.

All tests use synthetic multi-expiry chain data — no API calls required.
"""

from __future__ import annotations

from datetime import date

import pytest
from flinttrade_core.risk_free_rate import RATE_NOT_SET, RiskFreeRate

# A dated test rate; production reads the 91-day T-bill setting.
RATE = RiskFreeRate(0.05, date(2026, 1, 1))


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _make_chain_data(
    dte: int,
    spot: float = 24000.0,
    step: float = 100.0,
    count: int = 10,
    iv_base: float = 15.0,
) -> dict:
    """Create synthetic chain data dict for a single expiry."""
    strikes = []
    for i in range(-count, count + 1):
        k = spot + i * step
        dist = abs(i)
        iv = iv_base + dist * 0.6
        ce_ltp = max(1.0, 200 - max(0, i) * 15)
        pe_ltp = max(1.0, 200 + min(0, i) * 15)
        strikes.append({
            "strike": k,
            "ce_ltp": ce_ltp,
            "pe_ltp": pe_ltp,
            "ce_iv": iv,
            "pe_iv": iv + 0.5,
        })
    return {"dte": dte, "spot": spot, "strikes": strikes}


def _make_multi_expiry(spot: float = 24000.0) -> dict:
    """Create three expiry chains (near, mid, far)."""
    return {
        "26MAR26": _make_chain_data(dte=7, spot=spot, iv_base=14.0),
        "24APR26": _make_chain_data(dte=37, spot=spot, iv_base=16.0),
        "29MAY26": _make_chain_data(dte=67, spot=spot, iv_base=18.0),
    }


# ---------------------------------------------------------------------------
# Surface structure
# ---------------------------------------------------------------------------


class TestVolSurfaceStructure:
    """Verify the shape and structure of the vol surface output."""

    def test_result_has_strikes(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        assert len(result.strikes) > 0

    def test_result_has_expiries(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        assert len(result.expiries_dte) == 3

    def test_expiries_sorted_ascending(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        dtes = result.expiries_dte
        assert dtes == sorted(dtes)

    def test_iv_matrix_dimensions(self):
        """iv_matrix should have shape [n_expiries][n_strikes]."""
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        n_expiries = len(result.expiries_dte)
        n_strikes = len(result.strikes)
        assert len(result.iv_matrix) == n_expiries
        for row in result.iv_matrix:
            assert len(row) == n_strikes

    def test_atm_ivs_count_matches_expiries(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        assert len(result.atm_ivs) == len(result.expiries_dte)

    def test_expiry_labels_match_expiries(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        assert len(result.expiry_labels) == len(result.expiries_dte)
        assert "26MAR26" in result.expiry_labels


# ---------------------------------------------------------------------------
# IV values
# ---------------------------------------------------------------------------


class TestVolSurfaceIVValues:
    """Verify IV values are reasonable."""

    def test_iv_values_are_positive(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        for row in result.iv_matrix:
            for iv in row:
                assert iv >= 0, f"IV should be non-negative, got {iv}"

    def test_atm_ivs_positive(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        for atm_iv in result.atm_ivs:
            assert atm_iv > 0

    def test_term_structure_increasing(self):
        """Longer expiries should have higher base IV (normal term structure)."""
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        # Our synthetic data has iv_base 14, 16, 18 for near, mid, far
        atm_ivs = result.atm_ivs
        assert atm_ivs[0] < atm_ivs[-1], "Near expiry ATM IV should be less than far expiry"

    def test_strike_count_limit_applied(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=24000.0, strike_count=10, rate=RATE)
        assert len(result.strikes) <= 10


# ---------------------------------------------------------------------------
# Black-76 IV solver
# ---------------------------------------------------------------------------


class TestBlack76IV:
    """The native Black-76 IV solver, as the surface calls it."""

    def test_iv_solver_atm_option(self):
        from flinttrade_native.options import options_black76_price
        from flinttrade_screener.vol_surface import implied_volatility_pct
        # For ATM option, IV should round-trip
        iv = 0.20  # 20%
        price = options_black76_price("CE", 24000, 24000, 30 / 365, RATE.rate, iv, rate_from=RATE.rate_from)
        recovered_iv, reason = implied_volatility_pct("CE", price, 24000, 24000, 30 / 365, RATE)
        assert reason is None
        assert recovered_iv == pytest.approx(20.0, abs=1e-6)

    def test_iv_solver_zero_time_answers_no_iv(self):
        from flinttrade_screener.vol_surface import implied_volatility_pct
        iv, reason = implied_volatility_pct("CE", 100.0, 24000, 24000, 0.0, RATE)
        assert iv is None
        assert reason == "EXPIRED"

    def test_iv_solver_zero_price_answers_no_iv(self):
        from flinttrade_screener.vol_surface import NO_PRICE, implied_volatility_pct
        iv, reason = implied_volatility_pct("CE", 0.0, 24000, 24000, 30 / 365, RATE)
        assert iv is None
        assert reason == NO_PRICE

    def test_iv_solver_price_above_bound_answers_no_iv(self):
        from flinttrade_screener.vol_surface import implied_volatility_pct
        iv, reason = implied_volatility_pct("CE", 1e6, 24000, 24000, 30 / 365, RATE)
        assert iv is None
        assert reason == "ABOVE_UPPER_BOUND"

    def test_black76_call_price_positive(self):
        from flinttrade_native.options import options_black76_price
        price = options_black76_price("CE", 24000, 24000, 30 / 365, RATE.rate, 0.15, rate_from=RATE.rate_from)
        assert price > 0


# ---------------------------------------------------------------------------
# Edge cases
# ---------------------------------------------------------------------------


class TestVolSurfaceEdgeCases:
    """Edge case handling for vol surface calculation."""

    def test_empty_chains_returns_empty(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        result = calculate_vol_surface({}, spot=24000.0, rate=RATE)
        assert result.strikes == []
        assert result.iv_matrix == []

    def test_zero_spot_returns_empty(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = _make_multi_expiry()
        result = calculate_vol_surface(chains, spot=0.0, rate=RATE)
        assert result.strikes == []

    def test_single_expiry_works(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chains = {"26MAR26": _make_chain_data(dte=7)}
        result = calculate_vol_surface(chains, spot=24000.0, rate=RATE)
        assert len(result.expiries_dte) == 1
        assert len(result.iv_matrix) == 1

    def test_fallback_when_iv_missing(self):
        """When ce_iv/pe_iv are 0, Black-76 fallback should still produce IVs."""
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chain = {
            "26MAR26": {
                "dte": 15,
                "spot": 24000.0,
                "strikes": [
                    {"strike": 24000, "ce_ltp": 200.0, "pe_ltp": 210.0, "ce_iv": 0, "pe_iv": 0},
                    {"strike": 24100, "ce_ltp": 150.0, "pe_ltp": 250.0, "ce_iv": 0, "pe_iv": 0},
                ],
            }
        }
        result = calculate_vol_surface(chain, spot=24000.0, rate=RATE)
        # Surface should be built even without pre-computed IVs
        assert len(result.strikes) > 0

    def test_fallback_solves_on_the_parity_forward(self):
        """Missing IVs are solved on the put-call parity forward."""
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chain = {
            "26MAR26": {
                "dte": 15,
                "spot": 24000.0,
                "strikes": [
                    {"strike": 24000, "ce_ltp": 200.0, "pe_ltp": 210.0, "ce_iv": 0, "pe_iv": 0},
                    {"strike": 24100, "ce_ltp": 150.0, "pe_ltp": 250.0, "ce_iv": 0, "pe_iv": 0},
                ],
            }
        }
        result = calculate_vol_surface(chain, spot=24000.0, rate=RATE)
        assert result.atm_ivs[0] is not None
        assert result.atm_ivs[0] > 0
        assert result.unavailable_expiries == []

    def test_missing_ivs_without_rate_answer_rate_not_set(self):
        """With no rate the missing IVs cannot be solved; the expiry is not available."""
        from flinttrade_screener.vol_surface import calculate_vol_surface
        chain = {
            "26MAR26": {
                "dte": 15,
                "spot": 24000.0,
                "strikes": [
                    {"strike": 24000, "ce_ltp": 200.0, "pe_ltp": 210.0, "ce_iv": 0, "pe_iv": 0},
                ],
            }
        }
        result = calculate_vol_surface(chain, spot=24000.0, rate=None, rate_reason=RATE_NOT_SET)
        assert result.strikes == []
        assert result.unavailable_expiries == ["26MAR26"]

    def test_broker_ivs_need_no_rate(self):
        from flinttrade_screener.vol_surface import calculate_vol_surface
        result = calculate_vol_surface(_make_multi_expiry(), spot=24000.0, rate=None)
        assert len(result.expiries_dte) == 3
