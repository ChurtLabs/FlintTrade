"""Tests for packages/core/core/src/indicators_routes.py (Flask Blueprint).

The route computes with FlintTrade's Rust core (``flinttrade_native``), so
these tests run the real indicators.

Run with:
    python -m pytest packages/core/core/tests/test_indicators_routes.py -v --import-mode=importlib
"""

from __future__ import annotations

import importlib

import pytest
from flask import Flask

pytestmark = pytest.mark.unit


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _sample_bars(n: int = 30) -> list[dict]:
    """Generate *n* synthetic OHLCV bars."""
    bars = []
    base = 100.0
    for i in range(n):
        o = base + i * 0.5
        c = o + 0.3
        bars.append(
            {
                "time": 1_700_000_000 + i * 60,
                "open": o,
                "high": o + 1.0,
                "low": o - 0.5,
                "close": c,
                "volume": 1000 + i * 10,
            }
        )
    return bars


# ---------------------------------------------------------------------------
# Fixtures
# ---------------------------------------------------------------------------


@pytest.fixture()
def app():
    flask_app = Flask(__name__)
    flask_app.config["TESTING"] = True
    # Import the blueprint directly via importlib to avoid
    # triggering flinttrade_core.__init__ side effects.
    mod = importlib.import_module("flinttrade_core.indicators_routes")
    flask_app.register_blueprint(mod.indicators_bp)
    return flask_app


@pytest.fixture()
def client(app):
    return app.test_client()


# ---------------------------------------------------------------------------
# Tests — /indicators/compute
# ---------------------------------------------------------------------------


class TestIndicatorsCompute:
    """Tests for POST /api/v1/indicators/compute."""

    def test_valid_ema_indicator(self, client):
        """Compute a single EMA indicator returns a list of values."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["ema_20"],
            },
        )
        assert resp.status_code == 200
        data = resp.get_json()
        assert data["status"] == "success"
        assert "ema_20" in data["data"]
        assert isinstance(data["data"]["ema_20"], list)
        assert len(data["data"]["ema_20"]) == 30

    def test_valid_macd_indicator(self, client):
        """MACD returns a dict with line, signal, histogram."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["macd"],
            },
        )
        assert resp.status_code == 200
        data = resp.get_json()
        macd_data = data["data"]["macd"]
        assert "line" in macd_data
        assert "signal" in macd_data
        assert "histogram" in macd_data

    def test_missing_bars(self, client):
        """Empty bars list returns 400."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": [],
                "indicators": ["ema_20"],
            },
        )
        assert resp.status_code == 400
        assert "non-empty" in resp.get_json()["message"]

    def test_missing_indicators_list(self, client):
        """Empty indicators list returns 400."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": [],
            },
        )
        assert resp.status_code == 400
        assert "indicators" in resp.get_json()["message"]

    def test_invalid_bar_data(self, client):
        """Bars without required OHLC fields return 400."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": [{"time": 1, "close": 100}],  # missing open/high/low
                "indicators": ["ema_20"],
            },
        )
        assert resp.status_code == 400

    def test_unknown_indicator_returns_error_key(self, client):
        """An unrecognised indicator name returns an error entry, not 400."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["nonexistent_indicator"],
            },
        )
        assert resp.status_code == 200
        data = resp.get_json()
        assert "error" in data["data"]["nonexistent_indicator"]

    def test_new_single_line_indicators(self, client):
        """New single-line indicators return bar-count arrays with None warm-up."""
        names = [
            "alma_20",
            "kama_10",
            "tema_20",
            "t3_5",
            "trima_20",
            "mcginley_dynamic_14",
            "mfi_14",
            "cmf_20",
            "roc_12",
            "mom_10",
            "trix_18",
            "chop_14",
            "historical_volatility_10",
        ]
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(120),
                "indicators": names,
            },
        )
        assert resp.status_code == 200
        data = resp.get_json()["data"]
        for name in names:
            values = data[name]
            assert isinstance(values, list), name
            assert len(values) == 120, name
            assert values[0] is None, name  # leading warm-up bar
            assert values[-1] is not None, name  # computed once warmed up

    def test_new_periodless_indicators(self, client):
        """Cumulative/fixed-window indicators accept their exact names only."""
        names = ["ad", "pvt", "awesome_oscillator", "coppock_curve"]
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(120),
                "indicators": names,
            },
        )
        assert resp.status_code == 200
        data = resp.get_json()["data"]
        for name in names:
            assert isinstance(data[name], list), name
            assert len(data[name]) == 120, name

    def test_donchian_channels_multiline(self, client):
        """Donchian Channels return upper/middle/lower sub-arrays."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["donchian_channels_20"],
            },
        )
        assert resp.status_code == 200
        channels = resp.get_json()["data"]["donchian_channels_20"]
        assert set(channels) == {"upper", "middle", "lower"}
        for line in channels.values():
            assert len(line) == 30

    def test_stoch_rsi_multiline(self, client):
        """Stochastic RSI returns %K and %D sub-arrays."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["stoch_rsi_14"],
            },
        )
        assert resp.status_code == 200
        stoch = resp.get_json()["data"]["stoch_rsi_14"]
        assert set(stoch) == {"k", "d"}
        assert len(stoch["k"]) == 30
        assert len(stoch["d"]) == 30

    @pytest.mark.parametrize(
        ("name", "keys"),
        [
            ("moving_average_envelopes_20", {"upper", "middle", "lower"}),
            ("starc_bands", {"upper", "middle", "lower"}),
            ("chandelier_exit_22", {"long", "short"}),
            ("vortex_14", {"plus", "minus"}),
            ("kst", {"line", "signal"}),
            ("fisher_transform_9", {"fisher", "signal"}),
        ],
    )
    def test_multiline_indicator_keys(self, client, name, keys):
        """Each multi-line indicator returns its documented sub-array keys."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(120),
                "indicators": [name],
            },
        )
        assert resp.status_code == 200
        payload = resp.get_json()["data"][name]
        assert set(payload) == keys
        for line in payload.values():
            assert len(line) == 120

    def test_squeeze_momentum_multiline(self, client):
        """Squeeze Momentum returns a momentum array plus boolean squeeze flags."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["squeeze_momentum"],
            },
        )
        assert resp.status_code == 200
        squeeze = resp.get_json()["data"]["squeeze_momentum"]
        assert set(squeeze) == {"momentum", "squeeze_on"}
        assert len(squeeze["momentum"]) == 30
        assert len(squeeze["squeeze_on"]) == 30
        assert all(isinstance(flag, bool) for flag in squeeze["squeeze_on"])

    def test_alma_period_suffix_changes_output(self, client):
        """The parsed period suffix is forwarded to the indicator."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["alma_10", "alma_50"],
            },
        )
        assert resp.status_code == 200
        data = resp.get_json()["data"]
        # A period of 10 warms up at the tenth bar; 50 exceeds the 30 bars.
        assert data["alma_10"][8] is None
        assert data["alma_10"][9] is not None
        assert data["alma_50"] == {"error": "indicator calculation failed"}

    def test_fixed_name_with_suffix_is_unknown(self, client):
        """Fixed-parameter names are exact-match; a suffixed form is unknown."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={
                "bars": _sample_bars(),
                "indicators": ["kst_9"],
            },
        )
        assert resp.status_code == 200
        assert "error" in resp.get_json()["data"]["kst_9"]

    def test_parabolic_sar_answers_values(self, client):
        """Parabolic SAR answers one value per bar (it used to fail every time)."""
        resp = client.post(
            "/api/v1/indicators/compute",
            json={"bars": _sample_bars(), "indicators": ["parabolic_sar"]},
        )
        assert resp.status_code == 200
        sar = resp.get_json()["data"]["parabolic_sar"]
        assert isinstance(sar, list)
        assert len(sar) == 30
        assert sar[-1] is not None

    def test_vwap_restarts_at_the_session_open(self, client):
        """VWAP restarts at 09:15 IST; before that it runs on from the day before."""
        # 2026-12-07 09:10 IST and one-minute bars across the open.
        bars = _sample_bars(10)
        for i, bar in enumerate(bars):
            bar["time"] = 1_765_078_800 + i * 60
        resp = client.post(
            "/api/v1/indicators/compute",
            json={"bars": bars, "indicators": ["vwap"]},
        )
        assert resp.status_code == 200
        vwap = resp.get_json()["data"]["vwap"]
        opening = bars[5]  # 09:15
        typical = (opening["high"] + opening["low"] + opening["close"]) / 3
        assert vwap[5] == pytest.approx(typical)
        assert vwap[4] != pytest.approx((bars[4]["high"] + bars[4]["low"] + bars[4]["close"]) / 3)

    @pytest.mark.parametrize(
        "bars",
        [
            [{"time": 1_700_000_000, "open": "100", "high": 101, "low": 99, "close": 100}],
            [{"time": 1_700_000_000.5, "open": 100, "high": 101, "low": 99, "close": 100}],
        ],
    )
    def test_bars_must_be_numbers_and_whole_seconds(self, client, bars):
        resp = client.post("/api/v1/indicators/compute", json={"bars": bars, "indicators": ["ema_5"]})
        assert resp.status_code == 400
        assert "Invalid bar data" in resp.get_json()["message"]

    def test_bars_out_of_order_or_range_are_refused_with_the_code(self, client):
        bars = _sample_bars(3)
        bars[1]["high"] = bars[1]["low"] - 1
        resp = client.post("/api/v1/indicators/compute", json={"bars": bars, "indicators": ["ema_5"]})
        assert resp.status_code == 400
        assert "bar_range" in resp.get_json()["message"]
        bars = _sample_bars(3)[::-1]
        resp = client.post("/api/v1/indicators/compute", json={"bars": bars, "indicators": ["ema_5"]})
        assert resp.status_code == 400
        assert "times_not_ascending" in resp.get_json()["message"]

    def test_every_route_name_has_a_core_code(self):
        from flinttrade_core.indicators_routes import ROUTE_NAMES  # noqa: PLC0415

        import flinttrade_native  # noqa: PLC0415

        codes = set(flinttrade_native.indicator_codes()[0])
        assert {code for _, _, code, _, _ in ROUTE_NAMES} <= codes
