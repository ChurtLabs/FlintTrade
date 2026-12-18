"""Scan alerts' Flask routes (/v1/scan-alerts, external /ft-api/v1/scan-alerts).

The store is the real ``scan_alerts.db`` in a temporary directory; nothing
runs a scan or raises a notification here.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import pytest
from flask import Flask

from flinttrade_automation.scan_alert_routes import scan_alerts_bp
from flinttrade_automation.scan_alerts import ScanAlertStore

BODY: dict[str, Any] = {
    "name": "RSI dip",
    "conditions": [{"indicator": "rsi", "operator": "below", "value": 30, "params": {"period": 14}}],
    "universe": "custom",
    "symbols": ["reliance", "TCS"],
}


@pytest.fixture()
def client(tmp_path: Path):
    app = Flask(__name__)
    store = ScanAlertStore(tmp_path / "scan_alerts.db")
    app.config["SCAN_ALERTS"] = store
    app.register_blueprint(scan_alerts_bp)
    yield app.test_client()
    store.close()


def _create(client, **fields: Any) -> dict[str, Any]:
    response = client.post("/v1/scan-alerts", json={**BODY, **fields})
    assert response.status_code == 201, response.get_json()
    return response.get_json()["data"]["alert"]


def test_create_lists_and_reads_back_off_by_default(client) -> None:
    alert = _create(client)
    assert alert["enabled"] is False
    assert alert["name"] == "RSI dip"
    assert alert["symbols"] == ["RELIANCE", "TCS"]
    assert alert["exchange"] == "NSE"
    assert (alert["every_minutes"], alert["cooldown_minutes"]) == (15, 60)
    assert alert["last_run_ms"] is None
    assert alert["conditions"] == [
        {"indicator": "rsi", "operator": "below", "value": 30.0, "params": {"period": 14}}
    ]

    listed = client.get("/v1/scan-alerts").get_json()
    assert listed["status"] == "success"
    assert [a["id"] for a in listed["data"]["alerts"]] == [alert["id"]]
    one = client.get(f"/v1/scan-alerts/{alert['id']}").get_json()["data"]["alert"]
    assert one == alert


def test_create_can_switch_on(client) -> None:
    assert _create(client, enabled=True)["enabled"] is True


def test_refusals_carry_every_message(client) -> None:
    response = client.post(
        "/v1/scan-alerts",
        json={"name": "x", "conditions": [{"indicator": "rsi", "operator": "between", "value": 30}], "every_minutes": 2},
    )
    assert response.status_code == 400
    payload = response.get_json()
    assert payload["status"] == "error"
    assert payload["message"] == "Condition 1: 'between' needs a pair of numbers, the low and the high."
    assert payload["errors"] == [
        "Condition 1: 'between' needs a pair of numbers, the low and the high.",
        "Run every must be a whole number of minutes from 5 to 60.",
    ]
    empty = client.post("/v1/scan-alerts", data="not json", content_type="application/json")
    assert empty.status_code == 400
    assert empty.get_json()["message"] == "The alert must be a JSON object."
    assert client.get("/v1/scan-alerts").get_json()["data"]["alerts"] == []


def test_update_keeps_what_the_body_leaves_out(client) -> None:
    alert = _create(client, enabled=True)
    response = client.put(f"/v1/scan-alerts/{alert['id']}", json={"cooldown_minutes": 120, "name": "RSI dip, slow"})
    assert response.status_code == 200
    changed = response.get_json()["data"]["alert"]
    assert changed["cooldown_minutes"] == 120
    assert changed["name"] == "RSI dip, slow"
    assert changed["symbols"] == ["RELIANCE", "TCS"]
    assert changed["enabled"] is True
    assert changed["updated_ms"] >= alert["updated_ms"]

    bad = client.put(f"/v1/scan-alerts/{alert['id']}", json={"exchange": "MCX"})
    assert bad.status_code == 400
    assert bad.get_json()["message"] == "Exchange must be NSE or BSE."
    assert client.put(f"/v1/scan-alerts/{alert['id']}", json=[1]).status_code == 400
    assert client.get(f"/v1/scan-alerts/{alert['id']}").get_json()["data"]["alert"]["cooldown_minutes"] == 120


def test_enable_disable_and_delete(client) -> None:
    alert = _create(client)
    on = client.post(f"/v1/scan-alerts/{alert['id']}/enable")
    assert on.status_code == 200 and on.get_json()["data"]["alert"]["enabled"] is True
    off = client.post(f"/v1/scan-alerts/{alert['id']}/disable")
    assert off.status_code == 200 and off.get_json()["data"]["alert"]["enabled"] is False
    gone = client.delete(f"/v1/scan-alerts/{alert['id']}")
    assert gone.status_code == 200
    assert gone.get_json()["data"] == {"id": alert["id"], "deleted": True}
    for response in (
        client.get(f"/v1/scan-alerts/{alert['id']}"),
        client.put(f"/v1/scan-alerts/{alert['id']}", json={"name": "x"}),
        client.delete(f"/v1/scan-alerts/{alert['id']}"),
        client.post(f"/v1/scan-alerts/{alert['id']}/enable"),
    ):
        assert response.status_code == 404
        assert response.get_json()["message"] == f"Scan alert {alert['id']} not found."


def test_without_a_store_every_route_is_unavailable() -> None:
    app = Flask(__name__)
    app.config["SCAN_ALERTS"] = None
    app.register_blueprint(scan_alerts_bp)
    client = app.test_client()
    for response in (
        client.get("/v1/scan-alerts"),
        client.post("/v1/scan-alerts", json=BODY),
        client.get("/v1/scan-alerts/1"),
        client.put("/v1/scan-alerts/1", json=BODY),
        client.delete("/v1/scan-alerts/1"),
        client.post("/v1/scan-alerts/1/enable"),
        client.post("/v1/scan-alerts/1/disable"),
    ):
        assert response.status_code == 503
        assert response.get_json() == {"status": "error", "message": "Scan alerts are unavailable."}


def test_a_store_failure_is_a_500_without_details(client, monkeypatch: pytest.MonkeyPatch) -> None:
    store = client.application.config["SCAN_ALERTS"]

    def broken() -> list[dict[str, Any]]:
        raise RuntimeError("disk on fire")

    monkeypatch.setattr(store, "list", broken)
    response = client.get("/v1/scan-alerts")
    assert response.status_code == 500
    assert response.get_json() == {"status": "error", "message": "Internal server error"}
