"""Tests for the gamma density analytics module (DP2).

All computation is pure and offline — synthetic snapshots only.
"""

from __future__ import annotations

from datetime import date

from flinttrade_core.risk_free_rate import RATE_NOT_SET, RiskFreeRate

from flinttrade_screener.gamma_density import (
    GammaDensityResult,
    calculate_gamma_density,
)
from flinttrade_screener.option_chain import OptionChainSnapshot, StrikeData

# A dated test rate; production reads the 91-day T-bill setting.
RATE = RiskFreeRate(0.05, date(2026, 1, 1))


def _snapshot(spot: float = 24000.0, step: float = 100.0, count: int = 6) -> OptionChainSnapshot:
    """Build a small synthetic snapshot with gamma peaking at ATM."""
    strikes: list[StrikeData] = []
    for i in range(-count, count + 1):
        k = spot + i * step
        dist = abs(i)
        gamma = max(0.0001, 0.005 - dist * 0.0006)
        oi = max(1000, 50000 - dist * 5000)
        iv = 15.0 + dist * 0.5
        strikes.append(StrikeData(
            strike_price=k,
            ce_oi=oi,
            pe_oi=oi,
            ce_iv=iv,
            pe_iv=iv + 0.5,
            ce_gamma=gamma,
            pe_gamma=gamma,
            # Prices consistent with put-call parity around the spot.
            ce_ltp=100.0 + max(0.0, spot - k),
            pe_ltp=100.0 + max(0.0, k - spot),
        ))
    return OptionChainSnapshot(
        underlying="NIFTY",
        exchange="NFO",
        spot_price=spot,
        atm_strike=spot,
        strikes=strikes,
    )


class TestGammaDensity:
    def test_returns_result_with_all_strikes(self):
        result = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=RATE)
        assert isinstance(result, GammaDensityResult)
        assert len(result.strikes) == 13
        assert result.underlying == "NIFTY"
        assert result.dte_days == 7.0

    def test_peak_density_at_atm(self):
        # Gamma and OI both peak at ATM (24000), so both horizons peak there.
        result = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=RATE)
        assert result.peak_expiry_strike == 24000.0
        assert result.peak_intraday_strike == 24000.0

    def test_expected_move_bands_widen_with_horizon(self):
        # To-expiry (7d) 1σ move must exceed the intraday (1d) 1σ move.
        result = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=RATE)
        assert result.expiry_band.sigma_move > result.intraday_band.sigma_move
        assert result.intraday_band.one_sigma_low < 24000.0 < result.intraday_band.one_sigma_high

    def test_atm_iv_taken_from_atm_strike(self):
        # ATM strike IV = mean(15.0, 15.5) = 15.25%.
        result = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=RATE)
        assert result.atm_iv == 15.25

    def test_empty_snapshot_returns_empty_result(self):
        result = calculate_gamma_density(OptionChainSnapshot(), spot=0.0, dte_days=7.0, rate=RATE)
        assert result.strikes == []
        assert result.peak_expiry_strike is None

    def test_to_dict_is_json_serialisable(self):
        import json

        payload = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=RATE).to_dict()
        loaded = json.loads(json.dumps(payload))
        assert "intraday_band" in loaded
        assert "expiry_band" in loaded
        assert loaded["strikes"][0]["strike"] > 0

    def test_intraday_gamma_is_on_the_parity_forward(self):
        result = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=RATE)
        assert result.forward is not None
        assert abs(result.forward - 24000.0) < 1.0
        assert result.forward_source == "PUT_CALL_PARITY"
        assert result.rate == RATE.rate
        assert result.rate_applies_from == "2026-01-01"
        assert result.intraday_unavailable_reason is None

    def test_no_rate_answers_intraday_not_available(self):
        result = calculate_gamma_density(_snapshot(), spot=24000.0, dte_days=7.0, rate=None)
        assert result.intraday_unavailable_reason == RATE_NOT_SET
        assert result.peak_intraday_strike is None
        assert all(s.density_intraday is None for s in result.strikes)
        # The to-expiry density uses the chain's own Greeks and needs no rate.
        assert result.peak_expiry_strike == 24000.0
        payload = result.to_dict()
        assert payload["intraday_unavailable_reason"] == RATE_NOT_SET
