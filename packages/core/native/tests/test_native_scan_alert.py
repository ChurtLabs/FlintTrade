"""flinttrade_native's scan alert bindings: the definition's checks, when an
alert is due, which matches are new, the notification's text and the
``ScanAlertStore`` database. Scan alerts only notify; nothing here sends an
order."""

from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pytest

import flinttrade_native as native
from flinttrade_native import _native

MINUTE = 60_000
# 15 Dec 2026, 10:30 IST.
NOW = 1_797_744_600_000 - 6 * 24 * 60 * MINUTE - 30 * MINUTE


def _definition(**fields: object) -> str:
    body = {
        "name": "RSI dip",
        "conditions": [{"indicator": "rsi", "operator": "below", "value": 30}],
        **fields,
    }
    definition, enabled, errors = native.scan_alert_validate(json.dumps(body), ["nifty50", "niftybank"])
    assert errors == []
    assert enabled is fields.get("enabled")
    return definition


def test_every_binding_is_public() -> None:
    names = sorted(n for n in dir(_native) if n.startswith("scan_alert_")) + ["ScanAlertStore"]
    assert len(names) == 6
    assert all(n in native.__all__ and getattr(native, n) is getattr(_native, n) for n in names)


def test_validate_answers_the_definition_or_every_error() -> None:
    stored = json.loads(_definition())
    assert stored == {
        "name": "RSI dip",
        "conditions": [{"indicator": "rsi", "operator": "below", "value": 30.0, "params": {}}],
        "universe": "nifty50",
        "symbols": [],
        "exchange": "NSE",
        "timeframe": "1D",
        "every_minutes": 15,
        "cooldown_minutes": 60,
    }
    assert json.loads(_definition(enabled=True))["name"] == "RSI dip"
    definition, enabled, errors = native.scan_alert_validate('{"conditions": 3}', [])
    assert (definition, enabled) == (None, None)
    assert errors == [
        "Give the alert a name.",
        "Add at least one condition.",
        "Unknown universe 'nifty50'. Choose one of: custom.",
    ]
    assert native.scan_alert_validate("not json", [])[2] == ["The alert must be a JSON object."]


def test_job_due_and_new_matches() -> None:
    name, description, minutes = native.scan_alert_job()
    assert name == "scan_alert_job" and minutes == 1
    assert "never places orders" in description
    assert native.scan_alert_is_due(5, None, NOW)
    assert not native.scan_alert_is_due(5, NOW, NOW + 4 * MINUTE)
    assert native.scan_alert_is_due(5, NOW, NOW + 5 * MINUTE)
    previous = [("TCS", NOW - 30 * MINUTE), ("INFY", NOW - 60 * MINUTE)]
    assert native.scan_alert_new_matches(["RELIANCE", "TCS", "INFY", "RELIANCE"], previous, 60, NOW) == [0, 2]


def test_text_is_ist_and_en_in() -> None:
    title, body = native.scan_alert_text("RSI dip", [("RELIANCE", 245000.5, -1.234)], NOW)
    assert title == "Scan alert: RSI dip"
    assert body == "1 new match at 10:30 IST: RELIANCE ₹2,45,000.50 (-1.23%)."
    with pytest.raises(ValueError):
        native.scan_alert_text("x", [], 2**62)


def test_store_round_trip(tmp_path: Path) -> None:
    store = native.ScanAlertStore(tmp_path / "a" / "scan_alerts.db")
    alert_id = store.create(_definition(), False, NOW)
    alert = json.loads(store.get(alert_id))
    assert alert["id"] == alert_id and alert["enabled"] is False and alert["last_run_ms"] is None
    assert store.enabled() == []
    assert store.set_enabled(alert_id, True, NOW + 1)
    assert [json.loads(a)["id"] for a in store.enabled()] == [alert_id]
    assert store.update(alert_id, _definition(cooldown_minutes=90), None, NOW + 2)
    assert json.loads(store.get(alert_id))["cooldown_minutes"] == 90
    assert store.record_run(alert_id, NOW, ["TCS"])
    assert store.notified(alert_id) == [("TCS", NOW)]
    assert store.delete(alert_id)
    assert store.get(alert_id) is None
    assert not store.record_run(alert_id, NOW, ["TCS"])
    with pytest.raises(ValueError):
        store.create('{"name": 1}', False, NOW)
    store.close()
    with pytest.raises(sqlite3.ProgrammingError):
        store.list()


def test_a_newer_file_is_refused(tmp_path: Path) -> None:
    path = tmp_path / "scan_alerts.db"
    native.ScanAlertStore(path).close()
    with sqlite3.connect(path) as connection:
        connection.execute("PRAGMA user_version = 7")
    with pytest.raises(ValueError, match="schema version 7"):
        native.ScanAlertStore(path)
