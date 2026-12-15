"""Flask blueprint for scan alerts: saved scans that notify on new matches.

External URLs (the frontend calls /ft-api/v1/scan-alerts/*; the WSGI prefix
stripper in app.py rewrites to /v1/scan-alerts/* before Flask dispatch):

    GET    /ft-api/v1/scan-alerts               — list every alert
    POST   /ft-api/v1/scan-alerts               — create an alert (off unless ``enabled`` is true)
    GET    /ft-api/v1/scan-alerts/<id>          — one alert
    PUT    /ft-api/v1/scan-alerts/<id>          — change an alert (fields left out keep their values)
    DELETE /ft-api/v1/scan-alerts/<id>          — delete an alert
    POST   /ft-api/v1/scan-alerts/<id>/enable   — switch an alert on
    POST   /ft-api/v1/scan-alerts/<id>/disable  — switch an alert off

The store is ``current_app.config["SCAN_ALERTS"]``; without one every route
answers 503. Checks and their messages come from the Rust rules
(``flinttrade_native.scan_alert_validate``). Scan alerts only notify: none of
these routes, and nothing they switch on, places, changes or cancels an order.
Flask serves them until Phase 10.
"""

from __future__ import annotations

import logging
import time
from typing import Any

from flask import Blueprint, current_app, jsonify, request

from .scan_alerts import DEFINITION_FIELDS, ScanAlertStore, validate

logger = logging.getLogger("flinttrade.automation.scan_alert_routes")

scan_alerts_bp = Blueprint("scan_alerts", __name__, url_prefix="/v1/scan-alerts")


def _now_ms() -> int:
    return int(time.time() * 1000)


def _store() -> ScanAlertStore | None:
    return current_app.config.get("SCAN_ALERTS")


def _unavailable() -> tuple[Any, int]:
    return jsonify({"status": "error", "message": "Scan alerts are unavailable."}), 503


def _not_found(alert_id: int) -> tuple[Any, int]:
    return jsonify({"status": "error", "message": f"Scan alert {alert_id} not found."}), 404


def _refused(errors: list[str]) -> tuple[Any, int]:
    return jsonify({"status": "error", "message": errors[0], "errors": errors}), 400


def _failed() -> tuple[Any, int]:
    return jsonify({"status": "error", "message": "Internal server error"}), 500


def _alert(alert: dict[str, Any], code: int = 200) -> tuple[Any, int]:
    return jsonify({"status": "success", "data": {"alert": alert}}), code


@scan_alerts_bp.route("", methods=["GET"])
def scan_alerts_list() -> tuple[Any, int]:
    """List every alert, oldest first."""
    store = _store()
    if store is None:
        return _unavailable()
    try:
        alerts = store.list()
    except Exception:
        logger.exception("scan alert route failed: %s", "list")
        return _failed()
    return jsonify({"status": "success", "data": {"alerts": alerts}}), 200


@scan_alerts_bp.route("", methods=["POST"])
def scan_alerts_create() -> tuple[Any, int]:
    """Create an alert; it stays off unless the body sets ``enabled`` to true."""
    store = _store()
    if store is None:
        return _unavailable()
    definition, enabled, errors = validate(request.get_json(silent=True))
    if definition is None:
        return _refused(errors)
    try:
        alert = store.create(definition, bool(enabled), _now_ms())
    except Exception:
        logger.exception("scan alert route failed: %s", "create")
        return _failed()
    return _alert(alert, 201)


@scan_alerts_bp.route("/<int:alert_id>", methods=["GET"])
def scan_alerts_get(alert_id: int) -> tuple[Any, int]:
    """One alert."""
    store = _store()
    if store is None:
        return _unavailable()
    try:
        alert = store.get(alert_id)
    except Exception:
        logger.exception("scan alert route failed: %s", "get")
        return _failed()
    return _not_found(alert_id) if alert is None else _alert(alert)


@scan_alerts_bp.route("/<int:alert_id>", methods=["PUT"])
def scan_alerts_update(alert_id: int) -> tuple[Any, int]:
    """Change an alert: the body's fields replace the stored ones."""
    store = _store()
    if store is None:
        return _unavailable()
    body = request.get_json(silent=True)
    try:
        current = store.get(alert_id)
    except Exception:
        logger.exception("scan alert route failed: %s", "update")
        return _failed()
    if current is None:
        return _not_found(alert_id)
    if isinstance(body, dict):
        body = {**{key: current[key] for key in DEFINITION_FIELDS if key in current}, **body}
    definition, enabled, errors = validate(body)
    if definition is None:
        return _refused(errors)
    try:
        alert = store.update(alert_id, definition, enabled, _now_ms())
    except Exception:
        logger.exception("scan alert route failed: %s", "update")
        return _failed()
    return _not_found(alert_id) if alert is None else _alert(alert)


@scan_alerts_bp.route("/<int:alert_id>", methods=["DELETE"])
def scan_alerts_delete(alert_id: int) -> tuple[Any, int]:
    """Delete an alert and its notification times."""
    store = _store()
    if store is None:
        return _unavailable()
    try:
        deleted = store.delete(alert_id)
    except Exception:
        logger.exception("scan alert route failed: %s", "delete")
        return _failed()
    if not deleted:
        return _not_found(alert_id)
    return jsonify({"status": "success", "data": {"id": alert_id, "deleted": True}}), 200


def _switch(alert_id: int, enabled: bool) -> tuple[Any, int]:
    store = _store()
    if store is None:
        return _unavailable()
    try:
        alert = store.set_enabled(alert_id, enabled, _now_ms())
    except Exception:
        logger.exception("scan alert route failed: %s", "enable" if enabled else "disable")
        return _failed()
    return _not_found(alert_id) if alert is None else _alert(alert)


@scan_alerts_bp.route("/<int:alert_id>/enable", methods=["POST"])
def scan_alerts_enable(alert_id: int) -> tuple[Any, int]:
    """Switch an alert on."""
    return _switch(alert_id, True)


@scan_alerts_bp.route("/<int:alert_id>/disable", methods=["POST"])
def scan_alerts_disable(alert_id: int) -> tuple[Any, int]:
    """Switch an alert off."""
    return _switch(alert_id, False)
