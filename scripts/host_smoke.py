"""Smoke-test a fresh FlintTrade install through the Rust host on port 5100.

Run against a new, empty workspace only: it creates the operator account.
It checks what the golden cassettes never touch - the terminal document and
its script nonce, a built asset, the missing-asset 404, setting and checking
the PIN, and enrolling and then requiring the authenticator code.

Usage::

    python scripts/host_smoke.py [--base http://127.0.0.1:5100]

Exits 0 when every check passes and 1 with the first failure otherwise.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

import pyotp

PASSWORD = "Smoke-Host-Passw0rd!"
PIN = "246810"


class SmokeError(AssertionError):
    """A check that did not hold."""


def request(
    base: str,
    method: str,
    path: str,
    body: dict[str, Any] | None = None,
    token: str | None = None,
) -> tuple[int, dict[str, str], bytes]:
    """Send one request and return its status, headers and body."""
    data = None if body is None else json.dumps(body).encode()
    headers = {"Accept": "application/json"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(base + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:  # noqa: S310 - loopback only
            return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()
    except urllib.error.HTTPError as error:
        return error.code, {k.lower(): v for k, v in error.headers.items()}, error.read()


def check(condition: bool, message: str) -> None:
    """Raise with ``message`` unless ``condition`` holds."""
    if not condition:
        raise SmokeError(message)


def data_of(raw: bytes) -> dict[str, Any]:
    """The ``data`` object of a FlintTrade JSON envelope."""
    return json.loads(raw)["data"]


def check_terminal(base: str) -> None:
    """The document, its nonce, one built asset and the missing-asset 404."""
    status, headers, body = request(base, "GET", "/")
    check(status == 200, f"GET / answered {status}")
    html = body.decode()
    policy = headers.get("content-security-policy", "")
    policy_nonce = re.search(r"'nonce-([^']+)'", policy)
    check(policy_nonce is not None, "the document's policy carries no nonce")
    scripts = re.findall(r"<script\b[^>]*>", html, flags=re.IGNORECASE)
    check(bool(scripts), "the document has no script tags")
    for tag in scripts:
        check(
            f'nonce="{policy_nonce.group(1)}"' in tag,
            f"a script tag does not carry the policy's nonce: {tag}",
        )
    asset = re.search(r'src="(/assets/[^"]+)"', html)
    if asset is not None:
        status, _, _ = request(base, "GET", asset.group(1))
        check(status == 200, f"{asset.group(1)} answered {status}")
    status, _, body = request(base, "GET", "/assets/host-smoke-missing.js")
    check(status == 404, f"a missing asset answered {status}")
    check(json.loads(body).get("message") == "Not found", "a missing asset's body changed")
    print("terminal: document, nonce, asset and missing asset ok")


def wait_for_next_window(totp: pyotp.TOTP) -> None:
    """Sleep into the next code window so a code is never offered twice."""
    current = int(time.time()) // totp.interval
    while int(time.time()) // totp.interval == current:
        time.sleep(0.5)


def check_pin_and_totp(base: str) -> None:
    """Create the operator, check the PIN, enrol and require the authenticator."""
    status, _, body = request(
        base,
        "POST",
        "/v1/auth/setup",
        {
            "username": "smoke",
            "email": "smoke@example.invalid",
            "password": PASSWORD,
            "pin": PIN,
        },
    )
    check(status == 201, f"setup answered {status}: {body[:200]!r}")
    setup = data_of(body)
    token = setup["token"]
    secret = urllib.parse.parse_qs(urllib.parse.urlparse(setup["totp_uri"]).query)["secret"][0]
    totp = pyotp.TOTP(secret)

    # A PIN unlock replaces the session, so carry on with the new one.
    status, _, body = request(base, "POST", "/v1/auth/pin", {"pin": PIN}, token)
    check(status == 200, f"the right PIN answered {status}")
    token = data_of(body)["token"]

    status, _, body = request(base, "POST", "/v1/auth/totp/enable", {"totp_code": totp.now()}, token)
    check(status == 200, f"enrolling the authenticator answered {status}: {body[:200]!r}")
    check(data_of(body)["totp_enabled"] is True, "the authenticator did not enrol")

    status, _, _ = request(base, "POST", "/v1/auth/pin", {"pin": "000000"}, token)
    check(status in (401, 403), f"a wrong PIN answered {status}")
    print("pin: set at setup, accepted, wrong one refused")

    status, _, _ = request(base, "POST", "/v1/auth/login", {"password": PASSWORD})
    check(status == 401, f"a login without the code answered {status}")
    wait_for_next_window(totp)
    status, _, body = request(
        base, "POST", "/v1/auth/login", {"password": PASSWORD, "totp_code": totp.now()}
    )
    check(status == 200, f"a login with the code answered {status}: {body[:200]!r}")
    check("token" in data_of(body), "a login with the code returned no session")
    print("totp: enrolled, required at login, accepted")


def main(argv: list[str] | None = None) -> int:
    """Run every check against ``--base``."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base", default="http://127.0.0.1:5100")
    args = parser.parse_args(argv)
    base = args.base.rstrip("/")
    try:
        check_terminal(base)
        check_pin_and_totp(base)
    except SmokeError as error:
        print(f"host smoke failed: {error}", file=sys.stderr)
        return 1
    print("host smoke passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
