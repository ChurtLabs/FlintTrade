"""Record what the engine's routes answer, for the desk's engine link.

Run from the repository root:

    uv run python scripts/record_view_vectors/engine_routes.py

It builds today's Flask app (``create_flask_app``) in a throwaway workspace,
sets up an operator account with fixed test values, and calls the routes the
desk reads through the whole app, sign-in and the global session check
included. Each answer is written, status and body, to
``crates/view/tests/vectors/engine/<name>.json``, where ``flinttrade-view``'s
tests read them back with its message types.

Nothing here reaches a broker or the network. The host readings (disk,
memory, processor, graphics card and network), the clock and the broker
registry are fixed stand-ins, so the bodies come from the real handlers with
the same numbers on every run. Two values are replaced after recording: the
signed session the sign-in returns (a fixed placeholder, so no signed token
sits in the repository) and each action log entry's random id.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from contextlib import ExitStack, contextmanager
from datetime import datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "view" / "tests" / "vectors" / "engine"

# Fixed test values for the throwaway account. Not anyone's credentials.
ACCOUNT_NAME = "recorder"
ACCOUNT_MAIL = "recorder@example.com"
ACCOUNT_PHRASE = "Recorder-Phrase-2026!"
ACCOUNT_PIN = "246813"
VAULT_PHRASE = "recorder-vault-phrase"
SESSION_PLACEHOLDER = "recorded-session"

# 16 Dec 2026, 10:30 IST: every stamped time starts here and moves on by a
# second a call, so no recorded time depends on when the script runs.
START = datetime.fromisoformat("2026-12-16T10:30:00+05:30")
DAY = "2026-12-16"


class _Clock:
    """A clock that starts at ``START`` and moves on a second per call."""

    def __init__(self) -> None:
        self.moment = START

    def tick(self) -> datetime:
        self.moment = self.moment + timedelta(seconds=1)
        return self.moment


def _frozen_datetime(clock: _Clock) -> type[datetime]:
    class Frozen(datetime):
        @classmethod
        def now(cls, tz: Any = None) -> datetime:  # type: ignore[override]
            moment = clock.tick()
            return moment.astimezone(tz) if tz is not None else moment.replace(tzinfo=None)

    return Frozen


def _fake_psutil() -> SimpleNamespace:
    gib = 1024**3
    memory = SimpleNamespace(total=32 * gib, available=20 * gib, percent=37.5)
    process = SimpleNamespace(
        memory_info=lambda: SimpleNamespace(rss=412 * 1024**2, vms=2_048 * 1024**2),
        memory_percent=lambda: 1.26,
    )
    return SimpleNamespace(
        virtual_memory=lambda: memory,
        Process=lambda: process,
        cpu_percent=lambda interval=None: 23.4,
        cpu_count=lambda logical=True: 16,
        net_io_counters=lambda: SimpleNamespace(bytes_sent=1_234_567_890, bytes_recv=9_876_543_210),
    )


class _Registry:
    """Two broker accounts, one signed in."""

    def list_sessions(self) -> list[dict[str, Any]]:
        return [
            {"account_id": "dhan-main", "is_connected": True},
            {"account_id": "kotak-family", "is_connected": False},
        ]


def _gpu_run(*_args: Any, **_kwargs: Any) -> subprocess.CompletedProcess[str]:
    return subprocess.CompletedProcess(
        args=["nvidia-smi"], returncode=0, stdout="NVIDIA RTX A4000, 37, 6144, 16376\n", stderr=""
    )


@contextmanager
def _host_readings(present: bool) -> Iterator[None]:
    """Fixed host readings, or none at all when ``present`` is false."""
    from flinttrade_core import monitoring  # noqa: PLC0415

    usage = shutil._ntuple_diskusage(1_000 * 1024**3, 640 * 1024**3, 360 * 1024**3)  # type: ignore[attr-defined]
    with ExitStack() as stack:
        stack.enter_context(patch.object(monitoring.time, "time", lambda: 1_797_399_000.0))
        if present:
            stack.enter_context(patch.object(monitoring, "_load_psutil", _fake_psutil))
            stack.enter_context(patch.object(monitoring.shutil, "disk_usage", lambda _p: usage))
            stack.enter_context(patch.object(monitoring.shutil, "which", lambda _n: "/usr/bin/nvidia-smi"))
            stack.enter_context(patch.object(monitoring.subprocess, "run", _gpu_run))
        else:
            stack.enter_context(patch.object(monitoring, "_load_psutil", lambda: None))
            stack.enter_context(patch.object(monitoring.shutil, "disk_usage", _no_disk))
            stack.enter_context(patch.object(monitoring.shutil, "which", lambda _n: None))
        yield


def _no_disk(_path: str) -> Any:
    raise OSError("no disk reading")


def _record(name: str, response: Any) -> dict[str, Any]:
    body = response.get_json()
    recorded = {"status": response.status_code, "body": body}
    text = json.dumps(recorded, indent=2, ensure_ascii=False, sort_keys=True) + "\n"
    lowered = text.lower()
    # FlintTrade's own rule: neither name appears anywhere in the repository.
    for banned in ("9" + "15", "open" + "algo"):
        if banned in lowered:
            raise SystemExit(f"{name}: recorded text holds a value the repository refuses")
    (OUT / f"{name}.json").write_text(text, encoding="utf-8")
    return body


def main() -> None:
    work = Path(tempfile.mkdtemp(prefix="engine-routes-"))
    os.environ["FLINTTRADE_WORKSPACE_DIR"] = str(work / "workspace")
    os.environ.pop("FLINTTRADE_API_KEY", None)
    OUT.mkdir(parents=True, exist_ok=True)
    clock = _Clock()
    frozen = _frozen_datetime(clock)

    import flinttrade_core.app as app_module  # noqa: PLC0415
    from flinttrade_core import auth_state  # noqa: PLC0415
    from flinttrade_core.app import create_flask_app  # noqa: PLC0415
    from flinttrade_core.auth_service import AuthService  # noqa: PLC0415
    from flinttrade_core.monitoring_routes import get_latency_tracker  # noqa: PLC0415
    from flinttrade_core.secure_file import write_secret_text  # noqa: PLC0415

    # The vault's master phrase, hardened the way the backend reads it, as the
    # test suite seeds it; and a fresh session-revocation store.
    workspace = work / "workspace"
    workspace.mkdir(parents=True, exist_ok=True)
    write_secret_text(workspace / "master_password", VAULT_PHRASE)
    app_module._MASTER_PASSWORD = VAULT_PHRASE
    auth_state.reset_singleton_for_tests()
    auth_state.get_auth_state(db_path=work / "auth_state.sqlite")

    service = AuthService(db_path=work / "auth.db")
    with ExitStack() as stack:
        stack.enter_context(patch("flinttrade_core.auth_routes._get_auth_service", lambda: service))
        stack.enter_context(patch("flinttrade_data.activity_log.datetime", frozen))
        stack.enter_context(patch("flinttrade_data.audit_logger.datetime", frozen))
        app = create_flask_app()
        app.config["TESTING"] = True
        app.config["REGISTRY"] = _Registry()
        client = app.test_client()
        json_headers = {"Content-Type": "application/json"}

        _record("alive", client.get("/healthz"))
        _record("auth_status_new", client.get("/v1/auth/status"))
        created = client.post(
            "/v1/auth/setup",
            json={"username": ACCOUNT_NAME, "email": ACCOUNT_MAIL, "password": ACCOUNT_PHRASE, "pin": ACCOUNT_PIN},
            headers=json_headers,
        )
        if created.status_code != 201:
            raise SystemExit(f"setup failed: {created.status_code} {created.get_json()}")
        _record("auth_status", client.get("/v1/auth/status"))

        refused = client.post(
            "/v1/auth/login", json={"password": "not-the-phrase", "totp_code": ""}, headers=json_headers
        )
        _record("sign_in_refused", refused)
        signed = client.post("/v1/auth/login", json={"password": ACCOUNT_PHRASE, "totp_code": ""}, headers=json_headers)
        if signed.status_code != 200:
            raise SystemExit(f"sign-in failed: {signed.status_code} {signed.get_json()}")
        session = signed.get_json()["data"]["token"]
        answer = signed.get_json()
        answer["data"]["token"] = SESSION_PLACEHOLDER
        (OUT / "sign_in.json").write_text(
            json.dumps({"status": 200, "body": answer}, indent=2, ensure_ascii=False, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        bearer = {"Authorization": f"Bearer {session}"}

        _record("not_signed_in", client.get("/api/v1/health"))
        with _host_readings(present=True):
            _record("health", client.get("/api/v1/health", headers=bearer))
        with _host_readings(present=False):
            _record("health_unmeasured", client.get("/api/v1/health", headers=bearer))

        _record("latency_empty", client.get("/api/v1/latency/stats", headers=bearer))
        tracker = get_latency_tracker()
        for broker, millis in (("DHAN", (38.2, 41.0, 44.7, 52.3, 61.9)), ("KOTAKNEO", (72.4, 80.1, 95.6))):
            for value in millis:
                tracker.record_order_latency(broker, "NIFTY", value)
        _record("latency", client.get("/api/v1/latency/stats", headers=bearer))

        actions = app.config["ACTIVITY_LOG"]
        actions.log("auth.login", {"method": "password"}, user=ACCOUNT_NAME, ip="127.0.0.1")
        actions.log("mode.transitioned", {"from": "explore", "to": "practice"}, user=ACCOUNT_NAME, ip="127.0.0.1")
        actions.log("killswitch.engaged", {"reason": "Day loss limit"}, user=ACCOUNT_NAME, ip="127.0.0.1")
        actions.log("gateway.session.refresh", {"broker": "dhan"}, user="system")
        page = _record("action_log", client.get("/v1/audit/log?per_page=10", headers=bearer))
        # The random ids are replaced so a new recording changes only what changed.
        ids = {entry["log_id"]: f"log-{i + 1}" for i, entry in enumerate(page["data"]["entries"])}
        path = OUT / "action_log.json"
        text = path.read_text(encoding="utf-8")
        for old, new in ids.items():
            text = text.replace(old, new)
        path.write_text(text, encoding="utf-8")

        # The app is given its audit log by its launcher, as production does.
        from flinttrade_data.audit_logger import AuditLogger  # noqa: PLC0415

        audit = AuditLogger(str(work / "audit"))
        app.config["AUDIT"] = audit
        audit.log_safety_check(
            layer="L2", verdict="ALLOW", symbol="NIFTY26DEC24000CE", exchange="NFO", strategy="manual"
        )
        audit.log_order_placed(
            strategy="manual",
            symbol="NIFTY26DEC24000CE",
            exchange="NFO",
            action="BUY",
            quantity="75",
            price="112.35",
            pricetype="LIMIT",
            product="NRML",
            orderid="ord-1",
        )
        audit.log_safety_check(
            layer="L3",
            verdict="BLOCK",
            reason="Most open lots reached",
            symbol="BANKNIFTY26DEC52000PE",
            exchange="NFO",
            strategy="manual",
        )
        audit.log_kill_switch(activated=True, reason="Day loss limit")
        _record("audit_events", client.get(f"/v1/audit/events?limit=10&date={DAY}", headers=bearer))
        _record("audit_events_empty", client.get("/v1/audit/events?limit=10&date=2026-12-14", headers=bearer))

        _record("sign_out", client.post("/v1/auth/logout", json={}, headers={**json_headers, **bearer}))
        _record("session_ended", client.get("/api/v1/health", headers=bearer))

    shutil.rmtree(work, ignore_errors=True)
    print(f"wrote {OUT.relative_to(ROOT)}", file=sys.stderr)


if __name__ == "__main__":
    main()
