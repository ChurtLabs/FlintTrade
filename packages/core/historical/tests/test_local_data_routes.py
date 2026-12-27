"""Tests for the local data-store routes (bars query and summary).

Offline: in-memory DataPipeline.
"""

from __future__ import annotations

import pytest
from flask import Flask

import flinttrade_historical.local_data_routes as mod
from flinttrade_historical.pipeline import DataPipeline


@pytest.fixture()
def pipeline():
    p = DataPipeline(":memory:")
    p.initialise()
    p.store_bars(
        "ohlcv_1d",
        "RELIANCE",
        "NSE",
        [
            {"timestamp": "2026-07-01 00:00:00", "open": 100, "high": 105, "low": 99, "close": 104, "volume": 1000},
            {"timestamp": "2026-07-02 00:00:00", "open": 104, "high": 108, "low": 103, "close": 107, "volume": 1200},
            {"timestamp": "2026-07-03 00:00:00", "open": 107, "high": 109, "low": 105, "close": 106, "volume": 900},
        ],
    )
    return p


@pytest.fixture()
def app(pipeline):
    flask_app = Flask("test_local_data")
    flask_app.config["TESTING"] = True
    flask_app.register_blueprint(mod.local_data_bp)
    mod.init_local_data_routes(pipeline=pipeline)
    return flask_app


@pytest.fixture()
def client(app):
    return app.test_client()


class TestBarsQuery:
    def test_returns_stored_bars(self, client):
        resp = client.get("/v1/historify/bars?symbol=RELIANCE&exchange=NSE&interval=1d")
        assert resp.status_code == 200
        data = resp.get_json()["data"]
        assert data["count"] == 3
        assert data["bars"][0]["close"] == 104.0
        assert isinstance(data["bars"][0]["timestamp"], str)

    def test_date_window(self, client):
        resp = client.get("/v1/historify/bars?symbol=RELIANCE&exchange=NSE&interval=1d&start=2026-07-02&end=2026-07-02")
        data = resp.get_json()["data"]
        assert data["count"] == 1
        assert data["bars"][0]["close"] == 107.0

    def test_limit_keeps_most_recent(self, client):
        resp = client.get("/v1/historify/bars?symbol=RELIANCE&exchange=NSE&interval=1d&limit=1")
        data = resp.get_json()["data"]
        assert data["count"] == 1
        assert data["truncated"] is True
        assert data["bars"][0]["close"] == 106.0  # most recent bar survives

    def test_400_on_missing_or_bad_params(self, client):
        assert client.get("/v1/historify/bars?symbol=RELIANCE").status_code == 400
        assert client.get("/v1/historify/bars?symbol=X&exchange=NSE&interval=bogus").status_code == 400


class TestSummary:
    def test_summary_counts(self, client):
        resp = client.get("/v1/historify/bars/summary")
        assert resp.status_code == 200
        tables = resp.get_json()["data"]["tables"]
        assert tables["ohlcv_1d"]["rows"] == 3
        assert tables["ohlcv_1d"]["symbols"] == 1
        assert tables["ohlcv_1m"]["rows"] == 0
