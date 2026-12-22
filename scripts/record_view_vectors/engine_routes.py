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
the same numbers on every run. Some values are replaced after recording: the
signed session the sign-in returns (a fixed placeholder, so no signed token
sits in the repository), each action log entry's random id, in the data
routes' answers, the session's principal and the recorded histories' content
hashes (which hash that principal), and, in the uploaded strategies, the path
of each strategy's log. The automation routes read stand-ins for what a
recording cannot start: running strategy processes and the in-process
strategy runners. The evaluation routes read a real evidence store and a
real adoption owner, kept with stand-ins for the grader, the run, the
serving side, the grant and the qualification, and the evidence identities
the stores mint are replaced by fixed ones. Their lists and checks read the
same stores, a stand-in retrainer holding real retraining results, real model
files in a throwaway folder, and the app's own Live qualification owner with
a record set on it and the read's clock fixed.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from contextlib import ExitStack, contextmanager, nullcontext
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
# The stamp a saved note is given in the recording.
NOTE_STAMP = "2026-12-16T10:31:00+05:30"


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


def _record(name: str, response: Any, replace: dict[str, str] | None = None) -> dict[str, Any]:
    body = response.get_json()
    recorded = {"status": response.status_code, "body": body}
    text = json.dumps(recorded, indent=2, ensure_ascii=False, sort_keys=True) + "\n"
    # Values that change on every run (random ids) are replaced before the
    # check below, so the check reads only what is written.
    for old, new in (replace or {}).items():
        text = text.replace(old, new)
    lowered = text.lower()
    # FlintTrade's own rule: neither name appears anywhere in the repository.
    for banned in ("9" + "15", "open" + "algo"):
        if banned in lowered:
            raise SystemExit(f"{name}: recorded text holds a value the repository refuses")
    (OUT / f"{name}.json").write_text(text, encoding="utf-8")
    return body


# The fills the journal records: three days of December 2026, an opening and
# a closing leg each, one fill restored from a backup and one strategy. The
# times are IST; no fill is at the market's opening minute.
_FILLS: tuple[tuple[str, str, str, str, int, float, dict[str, Any]], ...] = (
    ("2026-12-14T10:05:12", "NIFTY26DEC24000CE", "NFO", "BUY", 75, 112.35, {"strategy": "manual"}),
    (
        "2026-12-14T10:41:30",
        "NIFTY26DEC24000CE",
        "NFO",
        "SELL",
        75,
        131.80,
        {"strategy": "manual", "entry_price": 112.35, "exit_price": 131.80, "pnl": 1458.75, "fees": 42.18},
    ),
    ("2026-12-14T11:02:00", "BANKNIFTY26DEC52000PE", "NFO", "SELL", 30, 245.50, {"strategy": "Breakout"}),
    (
        "2026-12-14T11:37:45",
        "BANKNIFTY26DEC52000PE",
        "NFO",
        "BUY",
        30,
        268.10,
        {"strategy": "Breakout", "entry_price": 245.50, "exit_price": 268.10, "pnl": -678.0, "fees": 31.40},
    ),
    ("2026-12-15T10:12:00", "NIFTY26DEC23900PE", "NFO", "BUY", 75, 98.40, {"strategy": "manual"}),
    (
        "2026-12-15T10:58:20",
        "NIFTY26DEC23900PE",
        "NFO",
        "SELL",
        75,
        90.15,
        {"strategy": "manual", "entry_price": 98.40, "exit_price": 90.15, "pnl": -618.75, "fees": 28.90},
    ),
    (
        "2026-12-15T13:20:00",
        "SENSEX26DEC80000CE",
        "BFO",
        "SELL",
        20,
        410.0,
        {"strategy": "Restored from backup", "pnl": 820.0},
    ),
    ("2026-12-16T10:20:05", "NIFTY26DECFUT", "NFO", "BUY", 75, 24012.40, {"strategy": "manual"}),
    (
        "2026-12-16T10:26:40",
        "NIFTY26DECFUT",
        "NFO",
        "SELL",
        75,
        24041.10,
        {"strategy": "manual", "entry_price": 24012.40, "exit_price": 24041.10, "pnl": 2152.50, "fees": 55.75},
    ),
)

_NOTE = (
    "Waited for the opening range to settle. Took the 24000 call on the break and kept the stop.\n\n"
    "Tomorrow: no trade before 10:00, half size after two losses."
)


def _record_journal(app: Any, client: Any, bearer: dict[str, str], json_headers: dict[str, str]) -> None:
    """The routes the desk's Journal reads: recorded fills and the daily note."""
    from zoneinfo import ZoneInfo  # noqa: PLC0415

    storage = app.config["TRADE_STORAGE"]
    if storage is None:
        raise SystemExit("the trade journal store did not open")
    ist = ZoneInfo("Asia/Kolkata")
    for when, symbol, exchange, action, quantity, price, extra in _FILLS:
        storage.insert_trade(
            datetime.fromisoformat(when).replace(tzinfo=ist),
            f"ord-{symbol[-6:].lower()}-{action.lower()}",
            symbol,
            exchange,
            action,
            quantity,
            price,
            product="NRML",
            **extra,
        )

    window = "start_date=2026-12-14&end_date=2026-12-16"
    _record("journal_fills", client.get(f"/api/v1/trades/journal?{window}&limit=1000", headers=bearer))
    _record("journal_fills_capped", client.get(f"/api/v1/trades/journal?{window}&limit=3", headers=bearer))
    _record(
        "journal_fills_strategy",
        client.get(f"/api/v1/trades/journal?{window}&strategy=Breakout&limit=1000", headers=bearer),
    )
    _record(
        "journal_fills_empty",
        client.get("/api/v1/trades/journal?start_date=2026-11-02&end_date=2026-11-06&limit=1000", headers=bearer),
    )

    _record("journal_note_empty", client.get(f"/api/v1/journal/notes/{DAY}", headers=bearer))
    saved = client.put(f"/api/v1/journal/notes/{DAY}", json={"content": _NOTE}, headers={**json_headers, **bearer})
    _record("journal_note_saved", saved)
    stamp = saved.get_json()["data"]["updated_at"]
    _record("journal_note", client.get(f"/api/v1/journal/notes/{DAY}", headers=bearer))
    cleared = client.put(f"/api/v1/journal/notes/{DAY}", json={"content": ""}, headers={**json_headers, **bearer})
    _record("journal_note_cleared", cleared)
    _record("journal_note_bad_date", client.get("/api/v1/journal/notes/2026-02-30", headers=bearer))
    # The store stamps a note with the computer's clock; the stamp is fixed
    # so a new recording changes only what changed.
    for name in ("journal_note_saved", "journal_note"):
        path = OUT / f"{name}.json"
        path.write_text(path.read_text(encoding="utf-8").replace(stamp, NOTE_STAMP), encoding="utf-8")


# The broker accounts in the vault, as the Brokers panel reads them. The ids
# are made up and look like no broker's client code. Each row: broker,
# account id, label, primary.
_BROKER_ACCOUNTS: tuple[tuple[str, str, str | None, bool], ...] = (
    ("dhan", "DH-SAMPLE-4821", "Dhan main", True),
    ("dhan", "DH-SAMPLE-6604", None, False),
    ("kotakneo", "NEO-SAMPLE-3307", "", False),
    ("upstox", "UP-SAMPLE-5562", "Upstox swing", False),
    ("groww", "GW-SAMPLE-1190", None, False),
)
# 17 Dec 2026, 08:00 IST: when the signed-in sessions run out.
_SESSION_ENDS = 1_797_474_600
# What the signed-in accounts' sessions say; every other account has none.
_SESSIONS: dict[tuple[str, str], dict[str, Any]] = {
    ("dhan", "DH-SAMPLE-4821"): {"read_only": False, "read_smoke_ok": True},
    ("kotakneo", "NEO-SAMPLE-3307"): {"read_only": True, "read_smoke_ok": True},
}
# The SDK each broker pins, as found on this computer: fixed, so the answer
# does not depend on what the recording machine has installed.
_SDKS: dict[str, dict[str, Any]] = {
    "dhanhq": {"pin": "dhanhq", "pinned_version": "2.0.2", "installed_version": "2.0.2", "status": "ok"},
    "upstox-python-sdk": {
        "pin": "upstox-python-sdk",
        "pinned_version": "2.17.0",
        "installed_version": "2.17.0",
        "status": "ok",
    },
    "kotakneoapi": {
        "pin": "kotakneoapi",
        "pinned_version": "2.0.0",
        "installed_version": "1.2.0",
        "status": "mismatch",
    },
    "growwapi": {"pin": "growwapi", "pinned_version": "1.5.0", "installed_version": None, "status": "missing"},
}


class _Vault:
    """The credential store's account list, without any credential."""

    def list_accounts(self) -> list[dict[str, Any]]:
        return [
            {"adapter_id": broker, "account_id": account, "label": label, "is_primary": primary}
            for broker, account, label, primary in _BROKER_ACCOUNTS
        ]


class _Sessions(_Registry):
    """The health stand-in, with each broker account's session as well."""

    def snapshot_exact_state(self, selector: Any) -> Any:
        found = _SESSIONS.get((selector.adapter_id, selector.account_id))
        if found is None:
            return None
        return SimpleNamespace(status="connected", expires_at=_SESSION_ENDS, **found)


def _record_brokers(app: Any, client: Any, bearer: dict[str, str]) -> None:
    """The routes the desk's Brokers panel reads: the catalogue, the accounts,
    their sign-in state and the API rate limits."""
    import flinttrade_core.native_account_routes as native_routes  # noqa: PLC0415
    import flinttrade_core.operations_routes as operations_routes  # noqa: PLC0415
    from flinttrade_gateway.brokers.dhan import DHAN_CAPABILITIES  # noqa: PLC0415
    from flinttrade_gateway.brokers.kotakneo import KOTAKNEO_CAPABILITIES  # noqa: PLC0415
    from flinttrade_gateway.native_login import BROKER_LOGIN_RETRY_MESSAGE  # noqa: PLC0415
    from flinttrade_gateway.rate_limiter import BrokerRateLimiter  # noqa: PLC0415

    with patch.object(native_routes, "_sdk_attestations_by_pin", lambda: _SDKS):
        _record("broker_catalogue", client.get("/api/v1/native/brokers", headers=bearer))

    saved = {key: app.config.get(key) for key in ("CREDENTIAL_STORE", "REGISTRY", "NATIVE_SESSION_STATUS")}
    app.config["CREDENTIAL_STORE"] = None
    _record("broker_accounts_no_vault", client.get("/api/v1/native/accounts", headers=bearer))
    # The status route stamps each row with the computer's clock.
    with patch.object(operations_routes, "_dt", _frozen_datetime(_Clock())):
        _record("account_status_empty", client.get("/api/v1/accounts/status", headers=bearer))

    app.config["CREDENTIAL_STORE"] = _Vault()
    app.config["REGISTRY"] = _Sessions()
    # The last sign-in each account without a session tried: one refused,
    # one the broker could not take just then.
    app.config["NATIVE_SESSION_STATUS"] = {
        "dhan:DH-SAMPLE-6604": "Broker refused the sign-in. Sign in again.",
        "upstox:UP-SAMPLE-5562": BROKER_LOGIN_RETRY_MESSAGE,
    }
    refused = {("dhan", "DH-SAMPLE-6604"): "rejected"}
    with patch.object(native_routes, "_sign_in_outcome", lambda broker, account: refused.get((broker, account))):
        _record("broker_accounts", client.get("/api/v1/native/accounts", headers=bearer))
    with patch.object(operations_routes, "_dt", _frozen_datetime(_Clock())):
        _record("account_status", client.get("/api/v1/accounts/status", headers=bearer))
    for key, value in saved.items():
        app.config[key] = value

    router = app.config.get("BROKER_ROUTER")
    app.config["BROKER_ROUTER"] = None
    _record("rate_limits_empty", client.get("/v1/rate-limits", headers=bearer))
    limiter = BrokerRateLimiter.from_capabilities(
        {"dhan": DHAN_CAPABILITIES, "kotakneo": KOTAKNEO_CAPABILITIES},
        overrides={"dhan": {"data": 3}},
    )
    app.config["BROKER_ROUTER"] = SimpleNamespace(rate_limiter=limiter)
    _record("rate_limits", client.get("/v1/rate-limits", headers=bearer))
    app.config["BROKER_ROUTER"] = router


class _TickRecorder:
    """The tick recorder's counters and capture list, as the engine's own
    recorder reports them. Nothing is captured: the counters are fixed."""

    def __init__(self, errors: dict[str, str]) -> None:
        self.errors = errors

    def status_snapshot(self) -> dict[str, Any]:
        return {
            "tick_count": 148_260,
            "persisted_tick_count": 147_900,
            "pending_tick_count": 340,
            "dropped_tick_count": 20,
            "stale_source_timestamp_rejections": 12,
            "future_source_timestamp_rejections": 0,
            "invalid_source_timestamp_rejections": 3,
            **self.errors,
        }

    def get_watchlist(self) -> dict[str, list[dict[str, str]]]:
        return {
            "ltp": [{"exchange": "NSE", "symbol": "NIFTY"}, {"exchange": "NSE", "symbol": "BANKNIFTY"}],
            "quote": [{"exchange": "NFO", "symbol": "NIFTY26DECFUT"}, {"exchange": "NSE", "symbol": "NIFTY"}],
            "depth": [{"exchange": "BFO", "symbol": "SENSEX26DECFUT"}],
        }


def _bar(when: str, close: float) -> dict[str, Any]:
    return {
        "timestamp": when,
        "open": close - 4.0,
        "high": close + 6.5,
        "low": close - 8.25,
        "close": close,
        "volume": 1_200,
        "oi": 0,
    }


# The bars kept in the local store: three days of daily bars for two
# symbols and a few five-minute and hourly bars for one. No bar is at the
# market's opening minute.
_STORE_BARS: tuple[tuple[str, str, str, list[dict[str, Any]]], ...] = (
    (
        "ohlcv_1d",
        "NIFTY",
        "NSE",
        [
            _bar("2026-12-14 00:00:00", 23_980.4),
            _bar("2026-12-15 00:00:00", 24_011.2),
            _bar("2026-12-16 00:00:00", 24_046.8),
        ],
    ),
    (
        "ohlcv_1d",
        "BANKNIFTY",
        "NSE",
        [
            _bar("2026-12-14 00:00:00", 52_110.6),
            _bar("2026-12-15 00:00:00", 52_064.3),
            _bar("2026-12-16 00:00:00", 52_188.0),
        ],
    ),
    (
        "ohlcv_5m",
        "NIFTY",
        "NSE",
        [
            _bar("2026-12-16 10:00:00", 24_020.1),
            _bar("2026-12-16 10:05:00", 24_026.7),
            _bar("2026-12-16 10:10:00", 24_031.4),
        ],
    ),
    ("ohlcv_1h", "NIFTY", "NSE", [_bar("2026-12-16 10:00:00", 24_031.4)]),
)

# The recorded histories in the data runtime: one complete and one with a
# missing minute. Times are UTC, as the history contract writes them: 04:30
# UTC is 10:00 IST.
# Each row: instrument, venue, the session's start and end (the end is the
# minute after the last bar), and the minutes kept.
_HISTORIES: tuple[tuple[str, str, tuple[str, str], list[str]], ...] = (
    ("NIFTY26DECFUT", "NFO", ("04:30", "04:33"), ["04:30", "04:31", "04:32"]),
    ("BANKNIFTY26DECFUT", "NFO", ("04:30", "04:34"), ["04:30", "04:31", "04:33"]),
)
# Fixed stand-ins for the values a recording cannot repeat: the session's
# principal (random per sign-in) and the histories' content hashes, which
# hash that principal.
_PRINCIPAL_PLACEHOLDER = "recorded-principal"


def _history(
    scope: dict[str, Any], instrument: str, venue: str, session: tuple[str, str], kept: list[str]
) -> dict[str, Any]:
    identity = {
        "instrument_id": instrument,
        "venue": venue,
        "asset_class": "future",
        "currency": "INR",
        "quantity_unit": "contracts",
        "price_unit": "currency_per_unit",
        "multiplier": "1",
        "interval_seconds": 60,
        "adjustment": "raw",
        "calendar_id": "nse-fo",
        "calendar_revision": "2026",
    }
    policy = {
        "mode": "single",
        "priority": ["broker-history"],
        "duplicates": "identical_only",
        "conflicts": "reject",
        "revision": "recorder-policy-1",
        "sessions": [{"start": f"2026-12-16T{session[0]}:00+00:00", "end": f"2026-12-16T{session[1]}:00+00:00"}],
    }
    bars = [
        {
            "timestamp": f"2026-12-16T{minute}:00+00:00",
            "open": 24_000.0 + i,
            "high": 24_006.0 + i,
            "low": 23_996.0 + i,
            "close": 24_002.0 + i,
            "volume": 75.0,
            "oi": None,
            "published_at": None,
        }
        for i, minute in enumerate(kept)
    ]
    contributor = {
        "source": {
            "connection_id": "broker-history",
            "provider": "inert",
            "environment": "local_history",
            "account_id": None,
            "auth_generation": 1,
            "configuration_generation": 1,
        },
        "identity": identity,
        "revision": "1",
        "status": "available",
        "retrieved_at": "2026-12-16T05:00:00+00:00",
        "bars": bars,
    }
    return {"identity": identity, "scope": scope, "policy": policy, "contributors": [contributor]}


def _record_data(app: Any, client: Any, bearer: dict[str, str], service: Any) -> None:
    """The routes the desk's Data section reads: the tick recorder's state,
    the local price store's tables and the recorded datasets."""
    # The data routes check the session against the app's own sign-in
    # service, which in production is the one that issued it.
    saved = {name: app.config.get(name) for name in ("AUTH_SERVICE", "TICK_RECORDER", "TICK_CAPTURE_ERROR")}
    app.config["AUTH_SERVICE"] = service

    _record("data_ticks_off", client.get("/api/v1/data/ticks/status", headers=bearer))
    app.config["TICK_RECORDER"] = _TickRecorder({})
    _record("data_ticks", client.get("/api/v1/data/ticks/status", headers=bearer))
    app.config["TICK_RECORDER"] = _TickRecorder(
        {"persistence_error": "Disk write failed", "last_error": "Disk write failed"}
    )
    app.config["TICK_CAPTURE_ERROR"] = "Feed source closed"
    _record("data_ticks_errors", client.get("/api/v1/data/ticks/status", headers=bearer))
    for name in ("TICK_RECORDER", "TICK_CAPTURE_ERROR"):
        app.config[name] = saved[name]

    _record("data_store_empty", client.get("/v1/historify/bars/summary", headers=bearer))
    pipeline = app.config["HISTORY_PIPELINE"]
    # The store makes its tables on first use, as a download would.
    pipeline.initialise()
    for table, symbol, exchange, bars in _STORE_BARS:
        pipeline.store_bars(table, symbol, exchange, bars)
    _record("data_store", client.get("/v1/historify/bars/summary", headers=bearer))

    with app.test_request_context(headers=bearer):
        scope = app.config["DATA_SCOPE_RESOLVER"]()
    replace = {scope["principal_id"]: _PRINCIPAL_PLACEHOLDER}
    _record("data_datasets_native", client.get("/api/v1/data/datasets", headers=bearer), replace=replace)
    runtime = app.config["DATA_RUNTIME"]
    for n, (instrument, venue, session, kept) in enumerate(_HISTORIES, start=1):
        snapshot = runtime.history.publish_history(**_history(scope, instrument, venue, session, kept))
        replace[snapshot["snapshot_id"]] = f"{n:x}" * 64
    _record("data_datasets", client.get("/api/v1/data/datasets", headers=bearer), replace=replace)

    app.config["AUTH_SERVICE"] = saved["AUTH_SERVICE"]


# The uploaded strategies' ids: fixed, so a new recording lists them in the
# same order (the runner sorts by id).
_STRATEGY_IDS = tuple(f"00000000-0000-4000-8000-00000000000{n}" for n in range(1, 5))
# Where the runner keeps each strategy's log, replaced after recording: the
# path is the throwaway workspace's.
_LOG_PATH_PLACEHOLDER = "recorded-log-path"

# What the recorder uploads. It is never started.
_STRATEGY_CODE = '''"""A strategy the recorder uploads. It is never started."""


def on_tick(quote):
    return None
'''

# What a strategy writes to its log, in the shape the terminal's log viewer
# reads: a date and time, the level in brackets, the message.
_STRATEGY_LOG = (
    "2026-12-16 10:20:01 [INFO] Strategy started",
    "2026-12-16 10:20:02 [INFO] Watching NIFTY26DECFUT",
    "2026-12-16 10:24:40 [WARNING] Quote 3 seconds old; waiting for a fresh one",
    "2026-12-16 10:26:05 [ERROR] Order refused by the safety gate: most open lots reached",
    "a line with no time or level",
)


class _ProcessRunner:
    """The uploaded strategies with the process states a recording cannot
    start: the real runner's two stopped strategies, one of them reporting a
    process tree it cannot read, and two more reporting a running and a
    crashed process, in the shapes ``UserStrategyRunner.get_status`` builds
    for them. Logs are the real runner's."""

    def __init__(self, runner: Any) -> None:
        self.runner = runner

    def list_strategies(self) -> list[dict[str, Any]]:
        from flinttrade_engine.strategy_status import annotate_status  # noqa: PLC0415

        stopped = self.runner.list_strategies()
        log = stopped[0]["log_path"]
        unreadable = annotate_status(
            {
                "strategy_id": stopped[1]["strategy_id"],
                "name": stopped[1]["name"],
                "state": "unknown",
                "pid": 48_402,
                "memory_mb": None,
                "uptime_seconds": None,
                "ownership_retained": True,
                "log_path": stopped[1]["log_path"],
            },
            reason="tree_unreadable",
        )
        running = annotate_status(
            {
                "strategy_id": _STRATEGY_IDS[2],
                "name": "nifty_orb",
                "state": "running",
                "pid": 48_213,
                "leader_exited": False,
                "memory_mb": 212.4,
                "uptime_seconds": 3_725.5,
                "log_path": log,
            },
            reason="running",
        )
        crashed = annotate_status(
            {
                "strategy_id": _STRATEGY_IDS[3],
                "name": "gap_fade",
                "state": "crashed",
                "pid": None,
                "memory_mb": None,
                "uptime_seconds": None,
                "exit_code": 1,
                "log_path": log,
            },
            reason="exit_nonzero",
        )
        return [stopped[0], unreadable, running, crashed]

    def get_logs(self, strategy_id: str, lines: int = 100) -> list[str]:
        return self.runner.get_logs(strategy_id, lines=lines)


class _Scheduler:
    """The engine's in-process strategy runners, as
    ``StrategyScheduler.status()`` reports them: one active and ticking, one
    paused and one whose cleanup could not be proven. Registering one needs an
    execution contract the recording does not have, so the rows are fixed."""

    def status(self) -> dict[str, dict[str, Any]]:
        return {
            "nifty_orb": {
                "state": "ACTIVE",
                "is_running": True,
                "exchange": "NSE",
                "tick_count": 18_430,
                "quarantined": False,
                "reason": "running",
                "lifecycle": "ACTIVE",
                "process_state": "running",
            },
            "banknifty_straddle": {
                "state": "PAUSED",
                "is_running": True,
                "exchange": "NFO",
                "tick_count": 6_120,
                "quarantined": False,
                "reason": "running",
                "lifecycle": "PAUSED",
                "process_state": "running",
            },
            "finnifty_trend": {
                "state": "ERROR",
                "is_running": False,
                "exchange": "NFO",
                "tick_count": 940,
                "quarantined": True,
                "reason": "cleanup_unproven",
                "lifecycle": "ERROR",
                "process_state": "unknown",
                "ownership_retained": True,
            },
        }


def _ms(when: str) -> int:
    """Milliseconds since the Unix epoch for an IST time on ``DAY``."""
    return int(datetime.fromisoformat(f"{DAY}T{when}:00+05:30").timestamp() * 1000)


# The scan alerts: two on (one over a named universe, one over Bank Nifty with
# a shorter bar and two conditions) and one off, over the operator's own
# symbols on BSE. Each: the body the routes accept, when it was made, and when
# it last ran with the symbols it notified.
_SCAN_ALERTS: tuple[tuple[dict[str, Any], str, tuple[str, list[str]] | None], ...] = (
    (
        {
            "name": "RSI strong",
            "conditions": [{"indicator": "rsi", "operator": "above", "value": 70, "params": {"period": 14}}],
            "universe": "nifty50",
            "every_minutes": 15,
            "cooldown_minutes": 60,
            "enabled": True,
        },
        "10:01",
        ("10:16", ["RELIANCE", "INFY"]),
    ),
    (
        {
            "name": "Bank volume burst",
            "conditions": [
                {"indicator": "volume_spike", "operator": "above", "value": 2.5, "params": {"period": 20}},
                {"indicator": "rsi", "operator": "crosses_above", "value": 55},
            ],
            "universe": "niftybank",
            "timeframe": "15m",
            "every_minutes": 5,
            "cooldown_minutes": 30,
            "enabled": True,
        },
        "10:02",
        ("10:25", []),
    ),
    (
        {
            "name": "Calm RSI",
            "conditions": [{"indicator": "rsi", "operator": "between", "value": [40, 60]}],
            "universe": "custom",
            "symbols": ["TCS", "HDFCBANK", "SBIN"],
            "exchange": "BSE",
            "enabled": False,
        },
        "10:03",
        None,
    ),
)


def _record_automation(app: Any, client: Any, bearer: dict[str, str], frozen: type[datetime], work: Path) -> None:
    """The routes the desk's Automation window reads: the uploaded strategies
    and a strategy's log, the in-process strategy runners, the scheduled
    jobs, the scan alerts and a page of a day's order audit."""
    from uuid import UUID  # noqa: PLC0415

    from flinttrade_automation import scan_alerts  # noqa: PLC0415
    from flinttrade_automation.cron_manager import DEFAULT_JOBS, CronManager  # noqa: PLC0415
    from flinttrade_engine.strategy_runner import UserStrategyRunner  # noqa: PLC0415

    saved = {name: app.config.get(name) for name in ("STRATEGY_RUNNER", "SCHEDULER", "CRON", "SCAN_ALERTS")}

    # Uploaded strategies: none without a runner, two stopped with one, then
    # the process states a recording cannot start.
    app.config["STRATEGY_RUNNER"] = None
    _record("automation_strategies_off", client.get("/api/v1/strategies", headers=bearer))
    runner = UserStrategyRunner(work / "strategies")
    with patch("flinttrade_engine.strategy_runner.uuid.uuid4", side_effect=[UUID(i) for i in _STRATEGY_IDS[:2]]):
        first = runner.upload("nifty_breakout", _STRATEGY_CODE)
        runner.upload("bank_mean_revert", _STRATEGY_CODE)
    log_dir = runner._log_dir  # noqa: SLF001 - where the runner reads logs from
    log_dir.mkdir(parents=True, exist_ok=True)
    (log_dir / f"{first}.log").write_text("\n".join(_STRATEGY_LOG) + "\n", encoding="utf-8")
    replace = {str(log_dir): _LOG_PATH_PLACEHOLDER}
    app.config["STRATEGY_RUNNER"] = runner
    _record("automation_strategies", client.get("/api/v1/strategies", headers=bearer), replace=replace)
    _record("automation_strategy_log", client.get(f"/api/v1/strategies/{first}/logs", headers=bearer))
    _record("automation_strategy_log_empty", client.get(f"/api/v1/strategies/{_STRATEGY_IDS[1]}/logs", headers=bearer))
    _record("automation_strategy_log_gone", client.get(f"/api/v1/strategies/{_STRATEGY_IDS[3]}/logs", headers=bearer))
    app.config["STRATEGY_RUNNER"] = _ProcessRunner(runner)
    _record("automation_strategies_states", client.get("/api/v1/strategies", headers=bearer), replace=replace)

    # The in-process runners.
    app.config["SCHEDULER"] = None
    _record("automation_monitors_none", client.get("/api/v1/backtest/strategies/running", headers=bearer))
    app.config["SCHEDULER"] = _Scheduler()
    _record("automation_monitors", client.get("/api/v1/backtest/strategies/running", headers=bearer))

    # Scheduled jobs: none without a scheduler; then the built-in jobs, a
    # system job and one of the operator's, with a few runs (one failing),
    # one paused and one switched off. The handlers that run are stand-ins
    # but the scan alert job's own, which does nothing without a store.
    app.config["CRON"] = None
    _record("automation_jobs_none", client.get("/api/v1/cron/jobs", headers=bearer))
    cron = CronManager()
    cron.register_builtin_jobs()

    def done() -> None:
        return None

    def fails() -> None:
        raise RuntimeError("tick store locked")

    cron.register("post_market_analysis", handler=done, **DEFAULT_JOBS["post_market_analysis"])
    cron.register("tick_retention_job", handler=fails, **DEFAULT_JOBS["tick_retention_job"])
    cron.register("backup", handler=done, **DEFAULT_JOBS["backup"])
    cron.register(
        "weekly_review",
        handler=done,
        description="Weekly P&L review on Saturday morning",
        trigger_type="cron",
        trigger_args={"day_of_week": "sat", "hour": 8, "minute": 30},
    )
    with patch("flinttrade_automation.cron_manager.datetime", frozen):
        for name in ("post_market_analysis", "post_market_analysis", "tick_retention_job", "backup"):
            cron.run_now(name)
        for _ in range(3):
            cron.run_now(scan_alerts.JOB_NAME)
    cron.pause("square_off_warning_job")
    cron.disable("weekly_review")
    app.config["CRON"] = cron
    _record("automation_jobs", client.get("/api/v1/cron/jobs", headers=bearer))

    # Scan alerts: the store not open, empty, then three alerts.
    app.config["SCAN_ALERTS"] = None
    _record("automation_scan_alerts_off", client.get("/v1/scan-alerts", headers=bearer))
    store = scan_alerts.ScanAlertStore(work / "scan_alerts.db")
    app.config["SCAN_ALERTS"] = store
    _record("automation_scan_alerts_empty", client.get("/v1/scan-alerts", headers=bearer))
    for body, made, ran in _SCAN_ALERTS:
        definition, enabled, errors = scan_alerts.validate(body)
        if definition is None:
            raise SystemExit(f"scan alert refused: {errors}")
        alert = store.create(definition, bool(enabled), _ms(made))
        if ran is not None:
            store.record_run(alert["id"], _ms(ran[0]), ran[1])
    _record("automation_scan_alerts", client.get("/v1/scan-alerts", headers=bearer))
    store.close()

    # The second page of today's order audit, two events a page.
    _record("automation_audit_page", client.get(f"/v1/audit/events?date={DAY}&limit=2&offset=2", headers=bearer))

    for name, value in saved.items():
        app.config[name] = value


# The Practice fills the recording places straight into the throwaway
# workspace's own sandbox, as the sandbox's tests do: a put bought and
# held, and a call bought and sold. Prices are fixed, so every figure the
# routes work out is the same on every run. No order route is called.
_PRACTICE_FILLS: tuple[tuple[str, str, str, int, str, float], ...] = (
    ("NIFTY29DEC2623900PE", "NFO", "BUY", 75, "LIMIT", 98.40),
    ("NIFTY29DEC2624000CE", "NFO", "BUY", 75, "LIMIT", 112.35),
    ("NIFTY29DEC2624000CE", "NFO", "SELL", 75, "LIMIT", 131.80),
)


def _record_practice(app: Any, client: Any, bearer: dict[str, str], username: str) -> None:
    """The routes the desk reads in Practice: the session's mode and the Practice book."""
    import uuid  # noqa: PLC0415

    from flinttrade_core import operator_status  # noqa: PLC0415
    from flinttrade_core.auth_routes import _create_token  # noqa: PLC0415
    from flinttrade_data import sandbox_engine  # noqa: PLC0415

    # The operator status reads the market session at its own clock.
    with patch.object(operator_status, "_now", lambda: START):
        _record("operator_status", client.get("/api/v1/operator/status", headers=bearer))
        _record("operator_status_signed_out", client.get("/api/v1/operator/status"))
        # Sessions with other claims, minted by the throwaway app's own
        # signing key: what the desk must never take for Practice.
        for claim, unlocked in (("live", True), ("explore", False)):
            other = _create_token(username, mode=claim, live_mode_unlocked=unlocked)
            _record(
                f"operator_status_{claim}",
                client.get("/api/v1/operator/status", headers={"Authorization": f"Bearer {other}"}),
            )

    sandbox = app.config["DATA_SANDBOX_ENGINE"]
    _record("practice_funds_empty", client.get("/v1/sandbox/funds", headers=bearer))
    _record("practice_positions_empty", client.get("/v1/sandbox/positions", headers=bearer))
    _record("practice_orders_empty", client.get("/v1/sandbox/orders", headers=bearer))

    # Fixed order ids and times: 16 Dec 2026 from 10:40 IST, a minute a fill.
    ids = iter(range(1, 100))
    moments = iter(range(0, 6_000, 60))
    base = START.timestamp() + 600
    stamps = SimpleNamespace(time=lambda: base + next(moments))
    with ExitStack() as stack:
        stack.enter_context(patch.object(sandbox_engine, "time", stamps))
        stack.enter_context(
            patch.object(sandbox_engine, "uuid", SimpleNamespace(uuid4=lambda: uuid.UUID(int=next(ids))))
        )
        stack.enter_context(patch.object(sandbox_engine, "_practice_today", lambda: START.date()))
        stack.enter_context(patch.object(sandbox_engine, "datetime", _frozen_datetime(_Clock())))
        for symbol, exchange, side, quantity, kind, price in _PRACTICE_FILLS:
            placed = sandbox.place_order(
                symbol, exchange, side, quantity, price, "NRML", order_type=kind, fill_price=price
            )
            if placed["status"] != "COMPLETE":
                raise SystemExit(f"practice fill refused: {placed}")
        # The held put marked at a fixed price, as a live tick marks it.
        with sandbox._lock:
            sandbox._mark_position("NFO", "NIFTY29DEC2623900PE", 90.15)
        _record("practice_funds", client.get("/v1/sandbox/funds", headers=bearer))
        _record("practice_positions", client.get("/v1/sandbox/positions", headers=bearer))
        _record("practice_orders", client.get("/v1/sandbox/orders", headers=bearer))

# The Evaluation window's evidence. The stores mint random identities; each
# is replaced after recording by a fixed one of the same shape.
_EXPERIMENT_ID = "e" * 32
_TRIAL_IDS = ("a" * 32, "b" * 32, "c" * 32)
_UNKNOWN_ID = "d" * 32
_SUITE_ID = "forward-suite-dec-2026"
_ADOPTED = "adopt-practice-signal-1"
_REFUSED = "adopt-practice-signal-2"
_EVALUATOR = "independent-forward-v1"
_CANDIDATE = "nifty-signal-v3"
_INCUMBENT = "nifty-signal-v2"
# The served model's identity, as the serving stand-in reports it.
_SERVED = "sha256:" + "4c" * 32
# A month after START: when the stand-in grant and qualification lapse.
_VALID_UNTIL = START.timestamp() + 30 * 86_400
_SCOPE = {
    "principal_id": "recorder",
    "environment": "paper",
    "account_id": None,
    "run_id": None,
    "generation": 1,
}
# The backtest metrics a finished backtest trial keeps, as the backtest
# route writes them: its stage, the metrics, never qualified.
_BACKTEST_METRICS = {
    "total_return": 12.4,
    "cagr": 11.8,
    "sharpe_ratio": 1.42,
    "sortino_ratio": 1.97,
    "max_drawdown": -6.3,
    "win_rate": 54.2,
    "profit_factor": 1.38,
    "total_trades": 118,
    "expectancy": 412.5,
}


def _forward_grader(_manifest: dict[str, Any], rows: list[dict[str, Any]]) -> dict[str, float]:
    """The stand-in independent grader: fixed measurements of the held-out rows."""
    return {"sharpe_ratio": 1.08, "max_drawdown": -7.1, "rows": float(len(rows))}


def _partition(prefix: str, days: tuple[str, ...]) -> list[dict[str, Any]]:
    return [
        {"id": f"{prefix}-{i}", "group": f"{prefix}-{day}", "as_of": f"{day}T15:00:00+05:30"}
        for i, day in enumerate(days)
    ]


def _record_evaluation(app: Any, client: Any, bearer: dict[str, str]) -> None:
    """The Evaluation window's reads.

    The decision model's state comes from the ping, as the terminal's chip
    reads it. One candidate model's experiment is kept in a real evidence
    store: a backtest trial, a trial graded on a frozen, held-out forward
    window by an independent grader, and a trial that never finished. Two
    adoptions are kept by the real adoption owner with stand-ins for the run,
    the serving side, the grant and the qualification: one bound for
    Practice, one refused. The model-control guard's run authority is a
    stand-in that lets the recorder's session read; the routes and stores
    are the real ones.
    """
    from dataclasses import replace as replaced  # noqa: PLC0415

    from flinttrade_core.artifact_activation import ArtifactActivation, RunState  # noqa: PLC0415
    from flinttrade_core.evaluation import EvaluationStore  # noqa: PLC0415
    from flinttrade_engine.laya import DecisionStatus, process_laya  # noqa: PLC0415

    engine = process_laya()
    with (
        patch("flinttrade_core.health_routes._reconcile_laya_for_desk", lambda: None),
        patch("flinttrade_core.health_routes.datetime", _frozen_datetime(_Clock())),
    ):
        _record("evaluation_ping", client.get("/api/v1/ping", headers=bearer))
        for name, practice, live, qualified in (
            ("evaluation_ping_practice", DecisionStatus.READY, DecisionStatus.DOWN, False),
            ("evaluation_ping_qualified", DecisionStatus.READY, DecisionStatus.READY, True),
        ):
            with (
                patch.object(engine, "desk_heartbeat", lambda p=practice, s=live, q=qualified: (p, s, q)),
                patch.object(engine, "runtime_reason", lambda: (None, 8000)),
            ):
                _record(name, client.get("/api/v1/ping", headers=bearer))

    # The evidence store, with the stand-in grader.
    work = Path(tempfile.mkdtemp(prefix="evaluation-"))
    store = EvaluationStore(work / "evidence.sqlite", graders={_EVALUATOR: _forward_grader})
    app.config["EVALUATION_STORE"] = store
    app.config["DATA_SCOPE_RESOLVER"] = lambda: dict(_SCOPE)
    manifest = {
        "schema_version": 1,
        "producer": "training",
        "role": "signal",
        "data": {"digest": "1d" * 32, "source": "history", "provenance_status": "qualified", "scope": dict(_SCOPE)},
        "strategy": {"name": "NIFTY 5m signal", "source_digest": "2e" * 32},
        "config": {"interval": "5m", "lookahead": 5, "initial_capital": 1000000.0},
        "model": _CANDIDATE,
        "skill": "none",
        "training_job": "train-nifty-signal-3",
        "evaluator": _EVALUATOR,
    }
    experiment = store.create(manifest)
    backtest, forward, unfinished = (store.begin(experiment) for _ in range(3))
    store.finish(
        backtest,
        status="completed",
        evidence={"stage": "metrics", "metrics": _BACKTEST_METRICS, "qualified": False, "nonfinite_metrics": []},
    )
    store.freeze(
        _SUITE_ID,
        {
            "development": _partition("dev", ("2026-09-01", "2026-09-02")),
            "calibration": _partition("cal", ("2026-10-01", "2026-10-02")),
            "final": _partition("fin", ("2026-11-02", "2026-11-03", "2026-11-04")),
        },
        evaluator=_EVALUATOR,
        policy={"thresholds": {"sharpe_ratio": {"min": 0.8}, "max_drawdown": {"min": -10.0}}, "budgets": {"max_trials": 3}},
    )
    store.score_final(_SUITE_ID, forward, prospective={"candidate": manifest, "receipt": "forward-receipt-1"})
    ids = {experiment: _EXPERIMENT_ID, backtest: _TRIAL_IDS[0], forward: _TRIAL_IDS[1], unfinished: _TRIAL_IDS[2]}
    services = app.config["MODEL_RUN_SERVICES"]
    with patch.object(services, "authorise", lambda *_a, **_k: None):
        _record("evaluation_experiment", client.get(f"/api/v1/backtest/experiments/{experiment}", headers=bearer), replace=ids)
        for trial, name in ((backtest, "backtest"), (forward, "forward"), (unfinished, "unfinished")):
            _record(
                f"evaluation_trial_{name}",
                client.get(f"/api/v1/backtest/trials/{trial}", headers=bearer),
                replace=ids,
            )
        _record("evaluation_experiment_unknown", client.get(f"/api/v1/backtest/experiments/{_UNKNOWN_ID}", headers=bearer))
        # Another data scope: the session may not read this history.
        app.config["DATA_SCOPE_RESOLVER"] = lambda: {**_SCOPE, "generation": 2}
        _record(
            "evaluation_experiment_refused",
            client.get(f"/api/v1/backtest/experiments/{experiment}", headers=bearer),
            replace=ids,
        )
        app.config["DATA_SCOPE_RESOLVER"] = lambda: dict(_SCOPE)

        # The adoption owner, over stand-ins for the run and the serving side.
        state = RunState(
            run_id="practice-signal",
            role="signal",
            account="practice",
            environment="paper",
            generation=4,
            config_generation=2,
            risk_fingerprint="3f" * 32,
            frontier="fills:12",
            protection_id="protection-1",
            protection_verified=True,
            binding=_INCUMBENT,
            entries_armed=False,
        )
        runs = SimpleNamespace(state=state)
        runs.snapshot = lambda _run, _role: runs.state
        runs.fence = lambda _run, _role: nullcontext()
        runs.pause_entries = lambda _run, _role: None

        def bind(candidate: str, before: Any) -> None:
            runs.state = replaced(before, binding=candidate, generation=before.generation + 1)

        runs.bind = bind
        serving = SimpleNamespace(staging_preserves_incumbent=True)
        serving.stage = lambda candidate, _state: candidate
        serving.identity = lambda _handle: _SERVED
        serving.commit = lambda _handle, _run, _role: None
        serving.current = lambda _run, _role: _SERVED
        grant = {
            "id": "grant-1",
            "generation": 1,
            "valid_until": _VALID_UNTIL,
            "operation": "planned-adoption",
            "identity_scope": "practice-signal-scope",
            "run_id": state.run_id,
            "role": state.role,
            "account": state.account,
            "environment": state.environment,
            "risk_fingerprint": state.risk_fingerprint,
        }

        def qualification(candidate: str) -> dict[str, Any]:
            return {
                "candidate": candidate,
                "role": "signal",
                "qualified": candidate == _CANDIDATE,
                "independent": True,
                "policy": "forward-v1",
                "prospective": _TRIAL_IDS[1],
                "identity": _SERVED,
                "receipt": "forward-receipt-1",
                "identity_scope": "practice-signal-scope",
                "valid_until": _VALID_UNTIL,
            }

        adoptions = ArtifactActivation(
            work / "adoptions.sqlite",
            runs=runs,
            serving=serving,
            authority=lambda _state, _candidate: dict(grant),
            qualification=qualification,
            clock=START.timestamp,
        )
        adoptions.adopt(_ADOPTED, run_id=state.run_id, role="signal", candidate=_CANDIDATE, expected_generation=4)
        adoptions.adopt(
            _REFUSED, run_id=state.run_id, role="signal", candidate="nifty-signal-v4", expected_generation=5
        )
        owner = app.config.get("ARTIFACT_ACTIVATION")
        app.config["ARTIFACT_ACTIVATION"] = adoptions
        _record("evaluation_adoption", client.get(f"/api/v1/backtest/adoptions/{_ADOPTED}", headers=bearer))
        _record("evaluation_adoption_refused", client.get(f"/api/v1/backtest/adoptions/{_REFUSED}", headers=bearer))
        _record("evaluation_adoption_unknown", client.get("/api/v1/backtest/adoptions/adopt-unknown", headers=bearer))
        app.config["ARTIFACT_ACTIVATION"] = None
        _record("evaluation_adoption_off", client.get(f"/api/v1/backtest/adoptions/{_ADOPTED}", headers=bearer))
        app.config["ARTIFACT_ACTIVATION"] = owner
        _record_evaluation_lists(app, client, bearer, store, adoptions, work, ids)
    shutil.rmtree(work, ignore_errors=True)


# The lists' second model run: a backtest of a strategy with no model.
_BACKTEST_RUN_ID = "f" * 32
_BACKTEST_TRIAL_ID = "7" * 32


def _model_files(folder: Path) -> None:
    """Saved models as training leaves them, each with a different state.

    The model copies are stand-in bytes; each manifest is written as
    ``flinttrade_ai.model_export`` writes one, with the SHA-256 of the bytes
    beside it, or not, as the case needs: the signal model's Perpetual copy,
    and an ONNX copy of the stock advisor.
    """
    import hashlib  # noqa: PLC0415

    from flinttrade_ai.model_export import INPUT_NAME, MANIFEST_SCHEMA, PERPETUAL_MANIFEST_SCHEMA  # noqa: PLC0415

    def onnx_manifest(name: str, onnx: bytes) -> str:
        return json.dumps({
            "schema": MANIFEST_SCHEMA,
            "name": name,
            "kind": "catboost",
            "onnx_sha256": hashlib.sha256(onnx).hexdigest(),
            "input": {"name": INPUT_NAME, "dtype": "float32", "features": ["rsi", "atr", "volume_ratio", "vwap_gap"]},
            "output": {"probabilities": "probabilities", "labels": ["SELL", "HOLD", "BUY"]},
        })

    def perpetual_manifest(name: str, model: bytes) -> str:
        return json.dumps({
            "schema": PERPETUAL_MANIFEST_SCHEMA,
            "name": name,
            "kind": "perpetual",
            "perpetual_version": "2.7.1",
            "model_sha256": hashlib.sha256(model).hexdigest(),
            "features": ["rsi", "atr", "volume_ratio", "vwap_gap"],
            "labels": ["SELL", "HOLD", "BUY"],
            "training": {"budget": 0.5, "seed": 0},
        })

    onnx = b"stand-in onnx bytes"
    model = b"stand-in perpetual model text"
    folder.mkdir(parents=True)
    # Ready: the signal model's Perpetual copy and a manifest that matches it.
    (folder / "nifty_signal_v3.joblib").write_bytes(b"stand-in joblib")
    (folder / "nifty_signal_v3.perpetual.json").write_bytes(model)
    (folder / "nifty_signal_v3.manifest.json").write_text(
        perpetual_manifest("nifty_signal_v3", model), encoding="utf-8"
    )
    # The advisor's ONNX copy changed after the manifest was written.
    (folder / "banknifty_advisor.joblib").write_bytes(b"stand-in joblib")
    (folder / "banknifty_advisor.onnx").write_bytes(b"changed after export")
    (folder / "banknifty_advisor.manifest.json").write_text(
        onnx_manifest("banknifty_advisor", onnx), encoding="utf-8"
    )
    # A manifest with no Perpetual copy beside it.
    (folder / "sensex_signal.joblib").write_bytes(b"stand-in joblib")
    (folder / "sensex_signal.manifest.json").write_text(perpetual_manifest("sensex_signal", model), encoding="utf-8")
    # Saved before any copy existed: neither file.
    (folder / "advisor.joblib").write_bytes(b"stand-in joblib")
    # A retrained bundle whose manifest is not JSON.
    bundle = "signal_model_NSE_NIFTY_" + "c" * 64
    (folder / f"{bundle}.bundle").write_bytes(b"stand-in bundle")
    (folder / f"{bundle}.manifest.json").write_text("{not json", encoding="utf-8")
    # Each model was saved on 15 Dec 2026, 10:10 IST, a minute apart.
    saved = datetime.fromisoformat("2026-12-15T10:10:00+05:30").timestamp()
    for n, name in enumerate(sorted(p.name for p in folder.iterdir())):
        moment = saved + 60 * n
        os.utime(folder / name, (moment, moment))


def _record_evaluation_lists(
    app: Any, client: Any, bearer: dict[str, str], store: Any, adoptions: Any, work: Path, ids: dict[str, str]
) -> None:
    """The Evaluation window's lists and checks.

    The model runs come from the same real evidence store, with one more run
    (a backtest) so the list has two pages of one. The adoptions are the real
    adoption owner's, read through the run services the list asks, which are
    pointed at it. Retraining history is real ``RetrainResult`` records held
    by a stand-in retrainer. The model files are real files in a throwaway
    folder (``_model_files``). The Live qualification record is set on the
    app's real qualification owner, with the clock the read uses fixed.
    """
    from flinttrade_ai.signal_retraining import RetrainResult  # noqa: PLC0415

    manifest = {
        "schema_version": 1,
        "producer": "backtest",
        "role": "trading",
        "data": {"digest": "3a" * 32, "source": "history", "provenance_status": "qualified", "scope": dict(_SCOPE)},
        "strategy": {"name": "Opening range breakout", "source_digest": "4b" * 32},
        "config": {
            "symbol": "NIFTY",
            "exchange": "NSE",
            "interval": "5m",
            "start_date": "2026-11-02",
            "end_date": "2026-11-27",
            "initial_capital": 250000,
        },
        "model": "none",
        "skill": "none",
        "training_job": None,
        "evaluator": {"engine.py": "5c" * 32},
    }
    run = store.create(manifest)
    trial = store.begin(run)
    store.finish(trial, status="completed", evidence={"stage": "metrics", "metrics": _BACKTEST_METRICS,
                                                      "qualified": False, "nonfinite_metrics": []})
    ids = {**ids, run: _BACKTEST_RUN_ID, trial: _BACKTEST_TRIAL_ID}
    _record("evaluation_experiments", client.get("/api/v1/backtest/experiments?limit=1", headers=bearer), replace=ids)
    _record(
        "evaluation_experiments_more",
        client.get("/api/v1/backtest/experiments?limit=1&offset=1", headers=bearer),
        replace=ids,
    )
    _record("evaluation_experiments_bad_limit", client.get("/api/v1/backtest/experiments?limit=many", headers=bearer))
    _record("evaluation_experiments_refused", client.get("/api/v1/backtest/experiments", headers={"X-API-Key": "k"}))

    services = app.config["MODEL_RUN_SERVICES"]
    with (
        patch.object(services, "adoption_ids", adoptions.ids),
        patch.object(services, "adoptions", SimpleNamespace(get=adoptions.get)),
    ):
        _record("evaluation_adoptions", client.get("/api/v1/backtest/adoptions", headers=bearer))
    with patch.object(services, "adoption_ids", list):
        _record("evaluation_adoptions_empty", client.get("/api/v1/backtest/adoptions", headers=bearer))

    utc = datetime.fromisoformat("2026-12-16T05:20:00+00:00")
    history = [
        RetrainResult(timestamp=utc, symbol="NIFTY", exchange="NSE", train_accuracy=0.6123, test_accuracy=0.5874,
                      accepted=True, reason="Test accuracy improved on the incumbent", duration_seconds=42.37,
                      drift_detected=True, drift_score=0.2141),
        RetrainResult(timestamp=utc - timedelta(hours=1), symbol="BANKNIFTY", exchange="NSE", train_accuracy=0.5832,
                      test_accuracy=0.5108, accepted=False, reason="Test accuracy below the incumbent",
                      duration_seconds=38.04, drift_detected=False, drift_score=0.0412),
    ]
    with patch.dict(app.config, {"ML_SIGNAL_RETRAINER": SimpleNamespace(get_history=lambda: list(history))}):
        _record("evaluation_retraining", client.get("/api/v1/backtest/evaluation/retraining", headers=bearer))
    with patch.dict(app.config, {"ML_SIGNAL_RETRAINER": None}):
        _record("evaluation_retraining_off", client.get("/api/v1/backtest/evaluation/retraining", headers=bearer))

    folder = work / "model-workspace"
    _model_files(folder / "models")
    with patch.dict(app.config, {"ML_SIGNAL_PIPELINE": None, "ML_SIGNAL_RETRAIN_CONFIG": None,
                                 "WORKSPACE_DIR": folder}):
        _record("evaluation_model_files", client.get("/api/v1/backtest/evaluation/model-files", headers=bearer))

    qualification = app.config["LAYA_QUALIFICATION_OWNER"]
    _record(
        "evaluation_live_qualification_none",
        client.get("/api/v1/backtest/evaluation/live-qualification", headers=bearer),
    )
    cases = (
        ("allow-buy-trend", "BUY", "Trend and volume agree", "allow"),
        ("deny-sell-thin", "SELL", "Thin book near the close", "deny"),
        ("deny-buy-event", "BUY", "Results due today", "deny"),
        ("allow-sell-reversal", "SELL", "Reversal after a gap", "allow"),
    )
    record = {
        "qualified": True,
        "observed_effects": ["allow", "deny", "deny", "allow"],
        "model_revision": "laya-decision-rev-3",
        "policy_revision": "6d" * 32,
        "source_revision": "7e" * 32,
        "config_revision": "8f" * 32,
        "runtime_revision": "runtime-1",
        "case_ids": [case[0] for case in cases],
    }
    # The read's clocks: monotonic 1000 is START, so a record that runs out
    # at monotonic 1300 runs out at 10:35 IST.
    clocks = SimpleNamespace(monotonic=lambda: 1000.0, time=START.timestamp)
    for name, expires in (("evaluation_live_qualification", 1300.0), ("evaluation_live_qualification_expired", 990.0)):
        with (
            patch.object(qualification, "_cases", cases),
            patch.object(qualification, "_max_age", 600.0),
            patch.object(qualification, "_record", record),
            patch.object(qualification, "_expires", expires),
            patch("flinttrade_core.evaluation_reads.time", clocks),
        ):
            _record(name, client.get("/api/v1/backtest/evaluation/live-qualification", headers=bearer))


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
        # The random ids are replaced so a new recording changes only what changed.
        log = client.get("/v1/audit/log?per_page=10", headers=bearer)
        ids = {entry["log_id"]: f"log-{i + 1}" for i, entry in enumerate(log.get_json()["data"]["entries"])}
        _record("action_log", log, replace=ids)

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

        _record_journal(app, client, bearer, json_headers)
        _record_brokers(app, client, bearer)
        _record_data(app, client, bearer, service)
        _record_automation(app, client, bearer, frozen, work)
        _record_practice(app, client, bearer, ACCOUNT_NAME)
        _record_evaluation(app, client, bearer)

        _record("sign_out", client.post("/v1/auth/logout", json={}, headers={**json_headers, **bearer}))
        _record("session_ended", client.get("/api/v1/health", headers=bearer))

    shutil.rmtree(work, ignore_errors=True)
    print(f"wrote {OUT.relative_to(ROOT)}", file=sys.stderr)


if __name__ == "__main__":
    main()
