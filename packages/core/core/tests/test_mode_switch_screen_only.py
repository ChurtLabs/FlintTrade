"""The trading mode changes only from a screen.

``POST /v1/auth/mode`` (back to Practice) and ``POST /v1/auth/live`` (into
Live) refuse the REST API key and in-process automation before they read the
body, the PIN or the session, so a refused call changes nothing: the session
keeps working, no token is minted and no PIN attempt is spent. A person at a
screen, holding the full session they signed in with, still switches as
before.
"""

from __future__ import annotations

from unittest.mock import patch

import pytest
from flinttrade_core.app import create_flask_app
from flinttrade_core.mode_switch_guard import SCREEN_ONLY_CODE

pytestmark = pytest.mark.usefixtures("owned_flask_apps")

_PASSWORD = "StrongP@ss123!"
_PIN = "123456"


@pytest.fixture()
def client(tmp_path, monkeypatch):
    monkeypatch.delenv("FLINTTRADE_API_KEY", raising=False)
    with patch("flinttrade_core.auth_routes._get_auth_service") as mock:
        from flinttrade_core.auth_service import AuthService

        svc = AuthService(db_path=tmp_path / "auth.db")
        mock.return_value = svc
        app = create_flask_app()
        app.config["TESTING"] = True
        with app.test_client() as c:
            c.post(
                "/v1/auth/setup",
                json={"username": "nav", "email": "nav@example.com", "password": _PASSWORD, "pin": _PIN},
                headers={"Content-Type": "application/json"},
            )
            import pyotp

            assert svc.verify_password(_PASSWORD)
            assert svc.enable_totp(pyotp.TOTP(svc.get_totp_secret()).now())
            yield c, svc


def _token(mode: str, *, unlocked: bool = False) -> str:
    from flinttrade_core.auth_routes import _create_token

    return _create_token("nav", mode=mode, live_mode_unlocked=unlocked)


def _headers(token: str, **extra: str) -> dict[str, str]:
    return {"Content-Type": "application/json", "Authorization": f"Bearer {token}", **extra}


def _claims(token: str) -> dict:
    from flinttrade_core.auth_routes import decode_token

    return decode_token(token)


# The markers only in-process automation places on a request.
_AUTOMATION_ENVIRON = [
    {"flinttrade.practice_agent_guard": lambda body, positions, orders: None},
    {"flinttrade.execution_binding": object()},
    {"flinttrade.protection_principal": object()},
]

_SWITCHES = [
    ("/v1/auth/mode", "live", True, {"mode": "practice"}),
    ("/v1/auth/live", "practice", False, {"pin": _PIN}),
]


@pytest.mark.parametrize(("path", "mode", "unlocked", "body"), _SWITCHES)
@pytest.mark.parametrize("key", ["the-configured-key", "anything"])
def test_the_rest_api_key_cannot_change_the_mode(client, path, mode, unlocked, body, key, monkeypatch):
    c, svc = client
    monkeypatch.setenv("FLINTTRADE_API_KEY", "the-configured-key")
    token = _token(mode, unlocked=unlocked)

    resp = c.post(path, json=body, headers=_headers(token, **{"X-API-Key": key}))

    assert resp.status_code == 403
    data = resp.get_json()
    assert data["code"] == SCREEN_ONLY_CODE
    assert "token" not in data.get("data", {})
    assert "Nothing was changed" in data["message"]
    # Nothing was revoked: the same session still reads as before.
    assert _claims(token)["mode"] == mode
    assert not svc.is_locked()


@pytest.mark.parametrize(("path", "mode", "unlocked", "body"), _SWITCHES)
@pytest.mark.parametrize("environ", _AUTOMATION_ENVIRON)
def test_in_process_automation_cannot_change_the_mode(client, path, mode, unlocked, body, environ):
    c, _ = client
    token = _token(mode, unlocked=unlocked)

    resp = c.post(path, json=body, headers=_headers(token), environ_overrides=environ)

    assert resp.status_code == 403
    assert resp.get_json()["code"] == SCREEN_ONLY_CODE
    assert _claims(token)["mode"] == mode


def test_a_wrong_pin_from_automation_is_not_counted(client):
    c, svc = client
    token = _token("practice")
    # Fewer than the route's ten calls a minute, more than the PIN's
    # five tries before a lock.
    for _ in range(6):
        resp = c.post("/v1/auth/live", json={"pin": "000000"}, headers=_headers(token, **{"X-API-Key": "k"}))
        assert resp.status_code == 403
    assert not svc.is_locked()
    # The person at the screen still switches with the right PIN.
    ok = c.post("/v1/auth/live", json={"pin": _PIN}, headers=_headers(token))
    assert ok.status_code == 200, ok.get_json()


def test_a_person_at_a_screen_still_switches_both_ways(client):
    c, _ = client
    practice = _token("practice")

    live = c.post("/v1/auth/live", json={"pin": _PIN}, headers=_headers(practice))
    assert live.status_code == 200, live.get_json()
    live_token = live.get_json()["data"]["token"]
    assert _claims(live_token)["mode"] == "live"

    back = c.post("/v1/auth/mode", json={"mode": "practice"}, headers=_headers(live_token))
    assert back.status_code == 200, back.get_json()
    assert _claims(back.get_json()["data"]["token"])["mode"] == "practice"


def test_quick_unlock_is_not_a_mode_change_and_is_unchanged(client):
    """``/v1/auth/pin`` restores the session's own mode; it is not guarded here."""
    c, _ = client
    token = _token("practice")
    resp = c.post("/v1/auth/pin", json={"pin": _PIN}, headers=_headers(token))
    assert resp.status_code == 200
    assert _claims(resp.get_json()["data"]["token"])["mode"] == "practice"
