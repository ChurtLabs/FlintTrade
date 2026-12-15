"""Record the sample workspace flinttrade-store's tests read.

Run from the repository root:

    uv run python scripts/record_store_fixtures/workspace.py

It builds a throwaway workspace with today's Python stores, puts a few rows of
Indian-market sample data in every database file the app keeps there, and
writes:

* ``crates/store/schemas/catalogue.json``: the store's catalogue of every
  database file, which ``flinttrade-store`` compiles in. One entry per file:
  its path in a workspace (``{broker}`` or ``{run_id}`` where there is one per
  broker or run), the sample file it was read from, its engine, owning class,
  how Python opens it, the pragmas that opener sets (``null`` where it sets
  none and SQLite's default applies; ``busy_timeout`` counts the
  ``sqlite3.connect`` timeout), the marker files it needs, and its schema
  exactly as stored (and ``user_version`` for SQLite).
* ``crates/store/tests/fixtures/workspace/sample/``: the finished workspace
  tree. Every SQLite file is checkpointed so no ``-wal`` or ``-shm`` file
  remains, every DuckDB file is checkpointed so no ``.wal`` file remains, and
  runtime ``*.lock`` files are removed. Marker files a store needs to open
  again (``authority.json``, ``established``, ``<name>.authority.json``,
  ``.<name>.authority``, ``protection.registry``,
  ``.execution-owner-execution-sessions.json``, ``totp_install_key``) stay.
* ``crates/store/tests/fixtures/workspace/rows.json``: the row count of every
  table in the sample.

The schema always comes from the Python stores themselves; this script never
writes DDL. Where a store has no public writer for a table, rows go in with
plain SQL through the store's own connection or transaction.

``build_workspace`` is also what ``packages/core/core/tests/
test_store_catalogue.py`` calls, so a Python schema change fails that test
until the fixtures are recorded again.

Passwords, secrets and PINs are fixed test values. Salts, nonces, uuids and
the times the stores stamp themselves are random or current by nature, so
recording again changes the files and those values, but never the schema
``catalogue.json``.

Three stores are left out: ``credentials.db`` (covered by ``vault.py``),
``maintenance-history.sqlite`` (it lives in the installation root, outside
the workspace) and ``MasterContractStatus`` (not used in production; it would
add a table to ``data/flint.duckdb`` that production never creates).
``screener_cache.duckdb`` is hardcoded to ``~/.flinttrade`` in production; here
it sits at the workspace root under the same name.
"""

from __future__ import annotations

import contextlib
import hashlib
import json
import os
import shutil
import sqlite3
import tempfile
from collections.abc import Iterator
from dataclasses import dataclass
from datetime import UTC, date, datetime, timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from uuid import UUID

import duckdb

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "store" / "tests" / "fixtures" / "workspace"
CATALOGUE = ROOT / "crates" / "store" / "schemas" / "catalogue.json"

# Files that exist once per broker or per run: the catalogue names each by the
# pattern the store's path takes in a real workspace.
PATTERNS = {
    "contracts/dhan.db": "contracts/{broker}.db",
    "execution-sessions/paper-nifty-run-01/runs.sqlite": "execution-sessions/{run_id}/runs.sqlite",
    "execution-sessions/paper-nifty-run-01/state.sqlite": "execution-sessions/{run_id}/state.sqlite",
}

PASSWORD = "fixture-password-Ω"
WRONG_PASSWORD = "fixture-wrong-password"
# AuthService accepts only a six-digit PIN.
PIN = "482604"
WEBHOOK_SECRET = "fixture-webhook-signing-secret"

IST = timezone(timedelta(hours=5, minutes=30))
NOW = datetime(2026, 3, 13, 10, 5, 30, tzinfo=IST)
NOW_UTC = NOW.astimezone(UTC)
NOW_TS = NOW.timestamp()
SESSION = "2026-03-13"

ENV_OVERRIDES = (
    "DUCKDB_PATH",
    "SANDBOX_STATE_PATH",
    "SANDBOX_DB_PATH",
    "HISTORIFY_QUEUE_DB",
    "DATA_DIR",
    "FLINTTRADE_JOURNAL_DB",
    "FLINTTRADE_HOME",
    "SANDBOX_ENGINE_DB_PATH",
    "ENABLE_ANALYZER",
)

# The pragmas each Python opener sets. ``None``: the opener sets nothing and
# SQLite's default applies. busy_timeout is in milliseconds and includes the
# ``timeout`` passed to ``sqlite3.connect``.
# flinttrade_core/db.py:_connect (open_sqlite).
OPEN_SQLITE_NORMAL = {"journal_mode": "WAL", "synchronous": "NORMAL", "foreign_keys": "ON", "busy_timeout": 5000}
OPEN_SQLITE_FULL = {**OPEN_SQLITE_NORMAL, "synchronous": "FULL"}
# flinttrade_core/auth_state_runtime.py:open_authority_database and
# flinttrade_webhooks/webhook_secret_store.py:_connect.
AUTHORITY = {"journal_mode": "WAL", "synchronous": "FULL", "foreign_keys": None, "busy_timeout": 5000}
# flinttrade_ai/session_store.py:AiSessionStore.__init__.
AI_SESSIONS = {"journal_mode": None, "synchronous": None, "foreign_keys": "ON", "busy_timeout": 5000}
# flinttrade_ai/run_store.py:AgentRunStore.__init__ (timeout=10.0).
AGENT_RUNS = {"journal_mode": "WAL", "synchronous": "FULL", "foreign_keys": "ON", "busy_timeout": 10000}
# flinttrade_ai/local_vector_store.py:LocalVectorClient.__init__.
VECTORS = {"journal_mode": "WAL", "synchronous": "NORMAL", "foreign_keys": "ON", "busy_timeout": 5000}
# flinttrade_engine/safety.py:_OrderExposureReservationStore._connect.
EXPOSURE = {"journal_mode": "WAL", "synchronous": "FULL", "foreign_keys": None, "busy_timeout": 5000}
# flinttrade_ditto/account_manager.py:AccountManager.__init__ (default timeout).
DITTO = {"journal_mode": None, "synchronous": None, "foreign_keys": None, "busy_timeout": 5000}


@dataclass(frozen=True)
class Store:
    """One database file in the sample workspace and how Python owns it."""

    path: str
    engine: str
    owner: str
    opener: str
    pragmas: dict[str, Any]
    markers: tuple[str, ...] = ()


def sha256(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


@contextlib.contextmanager
def workspace_env(workspace: Path) -> Iterator[None]:
    """Point every workspace lookup at ``workspace``; restore the environment after."""
    names = ("FLINTTRADE_WORKSPACE_DIR", *ENV_OVERRIDES)
    saved = {name: os.environ.get(name) for name in names}
    for name in ENV_OVERRIDES:
        os.environ.pop(name, None)
    os.environ["FLINTTRADE_WORKSPACE_DIR"] = str(workspace)
    try:
        yield
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value


# ---------------------------------------------------------------------------
# Auth family
# ---------------------------------------------------------------------------


def build_auth(ws: Path) -> list[Store]:
    from flinttrade_core.auth_service import AuthService
    from flinttrade_core.auth_state import AuthState
    from flinttrade_webhooks.webhook_secret_store import WebhookSecretStore

    auth = AuthService(ws / "auth.db")
    try:
        auth.setup_account("fixture-operator", "operator@example.invalid", PASSWORD, PIN)
        auth.verify_password(PASSWORD)
        auth.verify_password(WRONG_PASSWORD)
    finally:
        auth.close()

    state = AuthState(ws / "auth_state.sqlite")
    try:
        state.revoke_jti("jti-fixture-logout-01", 1893456000.0)
        state.revoke_jti("jti-fixture-logout-02", 1893456060.0)
        state.check_rate_limit("/api/auth/login", "192.168.1.20", 5, 60)
        state.check_rate_limit("/api/auth/otp", "192.168.1.20", 3, 300)
        state.record_otp_request("operator@example.invalid")
    finally:
        state.close()

    webhooks = WebhookSecretStore(ws / "webhook_secrets.db", PASSWORD)
    webhooks.store_secret("/webhooks/tradingview-nifty", "tradingview", "NIFTY breakout", WEBHOOK_SECRET)
    webhooks.store_secret("/webhooks/chartink-banknifty", "chartink", "BANKNIFTY scanner", WEBHOOK_SECRET + "-2")
    for nonce in ("nonce-nifty-0001", "nonce-nifty-0002"):
        webhooks.check_and_record_nonce(
            "/webhooks/tradingview-nifty", nonce, NOW_TS, source_ip_hash=sha256("203.0.113.7"), now=NOW_TS
        )

    return [
        Store("auth.db", "sqlite", "flinttrade_core.auth_service.AuthService", "open_sqlite", OPEN_SQLITE_FULL),
        Store(
            "auth_state.sqlite",
            "sqlite",
            "flinttrade_core.auth_state.AuthState",
            "authority",
            AUTHORITY,
            (".auth_state.sqlite.authority",),
        ),
        Store(
            "webhook_secrets.db",
            "sqlite",
            "flinttrade_webhooks.webhook_secret_store.WebhookSecretStore",
            "authority",
            AUTHORITY,
            (".webhook_secrets.db.authority",),
        ),
    ]


# ---------------------------------------------------------------------------
# Activity and security
# ---------------------------------------------------------------------------


def build_activity(ws: Path) -> list[Store]:
    from flinttrade_data.activity_log import ActivityLog, LoginActivity, SessionTracker
    from flinttrade_data.security_tracker import SecurityTracker

    path = str(ws / "activity.db")
    log = ActivityLog(path)
    log.log(
        "order.place",
        {"symbol": "RELIANCE", "exchange": "NSE", "quantity": 10, "price": "2945.50"},
        user="fixture-operator",
        ip="192.168.1.20",
        source="ui",
    )
    log.log("strategy.start", {"strategy": "nifty-orb", "symbol": "NIFTY"}, user="fixture-operator", source="api")
    log.close()
    logins = LoginActivity(path)
    logins.log_login("fixture-operator", "192.168.1.20", "FlintTrade Desktop", True)
    logins.log_login("fixture-operator", "203.0.113.7", "curl/8.5", False, failure_reason="bad_password")
    logins.close()
    sessions = SessionTracker(path)
    sessions.register_session("sess-desktop-01", "fixture-operator", "192.168.1.20", "FlintTrade Desktop", "dev-01")
    sessions.register_session("sess-browser-02", "fixture-operator", "192.168.1.21", "Firefox", None)
    sessions.end_session("sess-browser-02")
    sessions.close()

    security = SecurityTracker(str(ws / "security.db"))
    security.track_404("203.0.113.7", "/wp-admin")
    security.track_404("203.0.113.7", "/.env")
    security.track_invalid_api_key("203.0.113.7", "ftk_fixture_bad_key")
    security.ban_ip("203.0.113.7", "repeated probes", 24)
    security.record_event(
        "auth.login_failed",
        reason="bad_password",
        actor_type="operator",
        actor_id="fixture-operator",
        ip_hash=sha256("203.0.113.7"),
        ua_hash=sha256("curl/8.5"),
        fields={"route": "/api/auth/login"},
        ts=NOW_TS,
    )
    security.close()

    return [
        Store("activity.db", "sqlite", "flinttrade_data.activity_log.ActivityLog", "open_sqlite", OPEN_SQLITE_NORMAL),
        Store(
            "security.db",
            "sqlite",
            "flinttrade_data.security_tracker.SecurityTracker",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
    ]


# ---------------------------------------------------------------------------
# AI services
# ---------------------------------------------------------------------------


def build_ai(ws: Path) -> list[Store]:
    from flinttrade_ai.local_vector_store import PersistentClient
    from flinttrade_ai.memory_ledger import MemoryDomain, MemoryEvent, MemoryLedger
    from flinttrade_ai.run_store import AgentRunStore
    from flinttrade_ai.session_store import AiSessionStore

    sessions = AiSessionStore(ws / "ai_sessions.sqlite")
    try:
        sessions.record_exchange(
            "advisor-session-01",
            "advisor",
            [
                {
                    "role": "user",
                    "content": "How did BANKNIFTY weekly options trade today?",
                    "created_at": NOW.isoformat(),
                },
                {
                    "role": "assistant",
                    "content": "BANKNIFTY 48500 CE gained 12% on rising open interest.",
                    "created_at": NOW.isoformat(),
                },
                {"role": "user", "content": "And NIFTY?", "created_at": NOW.isoformat()},
            ],
            title="Weekly options review",
        )
    finally:
        sessions.close()

    runs = AgentRunStore(ws / "practice_agent_runs.sqlite")
    try:
        runs.create_run(
            run_id="practice-run-01", mode="practice", config={"symbol": "NIFTY", "exchange": "NFO", "lots": 1}, now=NOW
        )
        runs.append_event(
            "practice-run-01", kind="signal", data={"symbol": "NIFTY", "side": "BUY", "price": "22450.50"}
        )
        runs.append_event("practice-run-01", kind="fill", data={"symbol": "NIFTY", "quantity": 75, "price": "22451.00"})
    finally:
        runs.close()

    client = PersistentClient(str(ws / "rag"))
    try:
        collection = client.get_or_create_collection("market_notes")
        collection.add(
            ids=["note-reliance", "note-nifty", "note-banknifty"],
            documents=[
                "RELIANCE results beat estimates; refining margins improved.",
                "NIFTY held 22400 support through the session.",
                "BANKNIFTY open interest built up at the 48500 strike.",
            ],
            metadatas=[{"symbol": "RELIANCE"}, {"symbol": "NIFTY"}, {"symbol": "BANKNIFTY"}],
            embeddings=[[0.1, 0.2, 0.3, 0.4], [0.5, 0.25, 0.125, 0.0], [-0.5, 1.0, 0.75, 0.25]],
        )
    finally:
        client.close()

    ledger = MemoryLedger(ws / "knowledge")
    try:
        first = MemoryEvent(
            event_id="memory-nifty-01",
            domain=MemoryDomain.KNOWLEDGE,
            payload={"text": "NIFTY weekly expiry moves to Tuesday."},
            as_of=NOW_UTC,
            source_refs=("fixture:circular",),
            provenance_refs=("fixture:receipt",),
        )
        ledger.append(first)
        ledger.append(
            MemoryEvent(
                event_id="memory-nifty-02",
                domain=MemoryDomain.KNOWLEDGE,
                payload={"text": "NIFTY lot size is 75."},
                as_of=NOW_UTC + timedelta(minutes=1),
                source_refs=("fixture:circular",),
                parent_ids=("memory-nifty-01",),
            )
        )
    finally:
        ledger.close()

    return [
        Store(
            "ai_sessions.sqlite", "sqlite", "flinttrade_ai.session_store.AiSessionStore", "plain_sqlite", AI_SESSIONS
        ),
        Store(
            "practice_agent_runs.sqlite", "sqlite", "flinttrade_ai.run_store.AgentRunStore", "plain_sqlite", AGENT_RUNS
        ),
        Store(
            "rag/flinttrade_vectors.sqlite",
            "sqlite",
            "flinttrade_ai.local_vector_store.PersistentClient",
            "plain_sqlite",
            VECTORS,
        ),
        Store(
            "knowledge/memory.sqlite",
            "sqlite",
            "flinttrade_ai.memory_ledger.MemoryLedger",
            "open_sqlite",
            OPEN_SQLITE_FULL,
            ("knowledge/authority.json",),
        ),
    ]


# ---------------------------------------------------------------------------
# Core custody stores
# ---------------------------------------------------------------------------


def build_usage_and_consent(ws: Path) -> list[Store]:
    from flinttrade_core.learning_consent import DatasetRecord, DatasetScope, LearningConsentLedger, Recipient
    from flinttrade_core.service_connections import ServiceConnectionRef
    from flinttrade_core.service_providers import (
        LicenceFact,
        PermissionState,
        RightsBasis,
        RightsGrant,
        UsageRights,
        intersect_rights,
    )
    from flinttrade_core.service_usage import ServiceUsageLedger
    from flinttrade_core.service_usage_contracts import USAGE_DIMENSIONS, BudgetPolicy

    connection = ServiceConnectionRef("llm:openai", UUID("4c0687bf-c7b2-455b-9a43-3220121d40ab"))
    usage = ServiceUsageLedger(ws / "service-usage", clock=lambda: NOW_UTC)
    try:
        usage.configure_budget(
            BudgetPolicy(
                connection, "INR", NOW_UTC, NOW_UTC + timedelta(days=1), dict.fromkeys(USAGE_DIMENSIONS, 100000)
            ),
            expected_revision=0,
        )
        usage.begin_task("task-nifty-summary-01", "fixture-operator", sha256("summarise NIFTY"))
        gate = LearningConsentLedger(ws / "learning-consent", usage=usage, clock=lambda: NOW_UTC)
        try:
            scope = DatasetScope(
                "history",
                "1",
                ("paper:fixture",),
                ("paper",),
                ("run-a",),
                ("journal",),
                ("symbol", "pnl"),
                ("train",),
                "redacted-v1",
                NOW_UTC,
                NOW_UTC + timedelta(days=1),
            )
            recipient = Recipient(
                connection,
                "1",
                "principal-fixture",
                "credential-generation-1",
                "api-key",
                "https://example.invalid/v1/chat/completions",
                "test-region",
                "terms-1",
                "model",
                "1",
                "chat",
                (),
            )
            gate.grant(
                scope=scope,
                recipient=recipient,
                purpose="reflection",
                operations=("chat",),
                approver="fixture-operator",
                valid_from=NOW_UTC,
                valid_until=NOW_UTC + timedelta(hours=1),
                limits=dict.fromkeys(USAGE_DIMENSIONS, 10000),
                max_rows=2,
                max_trials=2,
                retention="fixture:delete-after-1-day",
                derivatives="same-scope-no-publication",
                confirmation="fixture-confirmation",
                objective="checked lessons",
            )
            rights = intersect_rights(
                RightsGrant(
                    "fixture",
                    RightsBasis.LICENCE,
                    UsageRights(
                        output_use=PermissionState.ALLOWED,
                        retention=PermissionState.ALLOWED,
                        training_distillation=PermissionState.ALLOWED,
                    ),
                    (
                        LicenceFact(
                            "fixture",
                            "document",
                            "fixture",
                            "https://example.invalid",
                            "1",
                            "a" * 64,
                            NOW_UTC.isoformat(),
                            RightsBasis.LICENCE,
                        ),
                    ),
                )
            )
            record = DatasetRecord(
                "row-1",
                "paper:fixture",
                "paper",
                "run-a",
                "journal",
                NOW_UTC,
                "train",
                {"symbol": "NIFTY", "pnl": 1250},
                rights,
            )
            gate.batch(scope, (record,), b"fixture", transform="redacted-v1")
        finally:
            gate.close()
    finally:
        usage.close()
    return [
        Store(
            "service-usage/usage.sqlite",
            "sqlite",
            "flinttrade_core.service_usage.ServiceUsageLedger",
            "open_sqlite",
            OPEN_SQLITE_FULL,
            ("service-usage/authority.json",),
        ),
        Store(
            "learning-consent/consent.sqlite",
            "sqlite",
            "flinttrade_core.learning_consent.LearningConsentLedger",
            "open_sqlite",
            OPEN_SQLITE_FULL,
            ("learning-consent/authority.json",),
        ),
    ]


def filled(result: dict[str, Any]) -> None:
    """Fail loudly when the paper book refuses a sample order."""
    if result.get("status") == "REJECTED":
        raise RuntimeError(f"sample order rejected: {result.get('message')}")


def model_evidence(path: str, owner: str, *markers: str) -> Store:
    return Store(path, "sqlite", owner, "model_evidence", OPEN_SQLITE_FULL, (f"{path}.authority.json", *markers))


def build_custody(ws: Path, proof: Any) -> list[Store]:
    from flinttrade_ai.run_store import AgentRunStore
    from flinttrade_core.artifact_activation import ArtifactActivation
    from flinttrade_core.data_runtime import _PortfolioStore
    from flinttrade_core.evaluation import EvaluationStore
    from flinttrade_core.execution_sessions import ExecutionSessions
    from flinttrade_core.practice_exit_feed import PracticeExitFeed
    from flinttrade_core.protection_grants import ProtectionServices
    from flinttrade_core.system_incidents import IncidentTimeline
    from flinttrade_core.training_jobs import TrainingJobs
    from flinttrade_data.sandbox_engine import SandboxEngine

    evaluation = EvaluationStore(ws / "backtest-results" / "experiments.sqlite3")
    manifest = {
        "schema_version": 1,
        "data": "NIFTY-1m-2025",
        "model": "orb-v3",
        "skill": "breakout",
        "strategy": "nifty-orb",
        "config": "lots=1",
        "evaluator": "sharpe",
        "producer": "fixture",
        "role": "candidate",
    }
    experiment = evaluation.create(manifest)
    trial = evaluation.begin(experiment)
    evaluation.finish(trial, status="completed", evidence={"sharpe": "1.42", "max_drawdown": "0.08"})

    activation = ArtifactActivation(
        ws / "artifact-adoptions.sqlite", runs=None, serving=None, authority=None, qualification=None
    )
    with activation._database.transaction() as db:
        db.execute(
            "INSERT INTO transitions VALUES (?,?)",
            ("transition-01", json.dumps({"candidate": "orb-v3", "role": "serving"}, sort_keys=True)),
        )
        db.execute(
            "INSERT INTO events(transition_id, body) VALUES (?,?)",
            ("transition-01", json.dumps({"status": "requested"}, sort_keys=True)),
        )
        db.execute(
            "INSERT INTO events(transition_id, body) VALUES (?,?)",
            ("transition-01", json.dumps({"status": "adopted"}, sort_keys=True)),
        )

    jobs = TrainingJobs(ws / "training-jobs.sqlite", backend=None)
    with jobs._database.transaction() as db:
        db.execute(
            "INSERT INTO jobs VALUES (?,?,?)",
            ("job-01", json.dumps({"dataset": "NIFTY-1m-2025"}), json.dumps({"parent": None})),
        )
        db.execute("INSERT INTO events(job, body) VALUES (?,?)", ("job-01", json.dumps({"state": "submitted"})))
        db.execute("INSERT INTO events(job, body) VALUES (?,?)", ("job-01", json.dumps({"state": "cancelling"})))
        db.execute("INSERT INTO cancellations VALUES (?)", ("job-01",))

    app = SimpleNamespace(config={"BACKEND_LEASE_PROOF": proof})
    run_id = "paper-nifty-run-01"
    registry = ExecutionSessions(app, ws / "execution-sessions")
    try:
        run_dir = ws / "execution-sessions" / run_id
        with registry.db.transaction() as db:
            db.execute(
                "INSERT INTO sessions VALUES (?,?,?,?,?,?,0,0,?,NULL,0)",
                (
                    run_id,
                    "fixture-operator",
                    "paper:fixture",
                    "paper",
                    "practice",
                    json.dumps({"symbol": "NIFTY", "exchange": "NFO"}),
                    "initialising",
                ),
            )
        book = SandboxEngine(str(run_dir / "state.sqlite"))
        filled(book.place_order("NIFTY26MARFUT", "NFO", "BUY", 25, 22450.5, "NRML"))
        book.close()
        with registry.db.transaction() as db:
            db.execute(
                "UPDATE sessions SET book_inode=?, state='ready' WHERE run_id=?",
                ((run_dir / "state.sqlite").stat().st_ino, run_id),
            )
        run_store = AgentRunStore(run_dir / "runs.sqlite")
        run_store.create_run(run_id=run_id, mode="practice", config={"symbol": "NIFTY"}, now=NOW)
        run_store.close()
        with registry.db.transaction() as db:
            db.execute("INSERT INTO session_history VALUES (?,?)", (run_id, (run_dir / "runs.sqlite").stat().st_ino))
        autonomy = registry.autonomy
        with autonomy.db.transaction() as db:
            db.execute(
                "INSERT INTO runs VALUES (?,?)",
                ("native-run-01", json.dumps({"grant": None, "state": "reconciliation_required"})),
            )
            db.execute(
                "INSERT INTO commands VALUES (?,?,?)",
                ("native-run-01", "command-01", json.dumps({"state": "settled", "cause": None})),
            )
    finally:
        registry.close()

    # Issuing a grant needs a live attached practice agent, so the grant row goes in with plain SQL. The owner
    # holds no connection, and its close() rightly refuses while this grant's duty is retained, so it is not called.
    protection = ProtectionServices(app, ws)
    grant = {
        "scope": {"run_id": run_id, "actor": "fixture-operator", "account": "paper:sandbox", "environment": "paper"},
        "policy": {"symbols": ["NIFTY26MARFUT"], "max_quantity": 25, "max_notional": 600000.0},
        "subject": "fixture-operator",
        "monitor": None,
        "risk_fingerprint": sha256("paper:sandbox"),
        "revoked": False,
        "reads": 1,
        "quantity_used": 25,
        "notional_used": 561262.5,
    }
    with protection._db(create=True).transaction() as db:
        db.execute(
            "INSERT INTO grants VALUES (?,?,?)", (run_id, 1, json.dumps(grant, sort_keys=True, separators=(",", ":")))
        )
        db.execute(
            "INSERT INTO attempts VALUES (?,?,?,?,?,?)",
            (
                "attempt-01",
                run_id,
                1,
                json.dumps({"symbol": "NIFTY26MARFUT", "quantity": 25}),
                "confirmed",
                "PAPER-0001",
            ),
        )

    incidents = IncidentTimeline(ws / "operational" / "incidents.sqlite")
    try:
        incidents.observe_http(
            "6f1d3c55-2a8e-4b5e-9a4c-0d2f6a7b8c91", 500, 41.5, critical=True, operation="orders.place"
        )
        incidents.observe_failure("0b9e8f3a-6c4d-4e21-8f7a-5d3c2b1a0e9f", source="history_job")
    finally:
        incidents.close()

    portfolio = _PortfolioStore(ws)
    try:
        scope = {
            "principal_id": "fixture-operator",
            "environment": "research",
            "account_id": "imported-cams",
            "run_id": None,
            "generation": 1,
        }
        records = [
            {
                "record_id": "holding-reliance",
                "kind": "holding",
                "instrument_id": "INE002A01018",
                "venue": "NSE",
                "currency": "INR",
                "quantity_unit": "shares",
                "quantity": "40",
                "observed_at": NOW_UTC.isoformat(),
            },
            {
                "record_id": "buy-hdfcbank",
                "kind": "transaction",
                "instrument_id": "INE040A01034",
                "venue": "NSE",
                "currency": "INR",
                "quantity_unit": "shares",
                "quantity": "12",
                "cash_amount": "-19842.60",
                "observed_at": NOW_UTC.isoformat(),
            },
        ]
        portfolio.append(scope=scope, origin="manual", source_id="manual-entry", records=records)
    finally:
        portfolio.close()

    feed = PracticeExitFeed(app, ws)
    feed._write(0, {"selector": "paper:fixture", "valid_until": NOW_TS + 3600, "max_reads": 100})

    return [
        model_evidence("artifact-adoptions.sqlite", "flinttrade_core.artifact_activation.ArtifactActivation"),
        model_evidence("backtest-results/experiments.sqlite3", "flinttrade_core.evaluation.EvaluationStore"),
        model_evidence("execution-sessions/autonomy.sqlite", "flinttrade_core.native_autonomy.NativeAutonomy"),
        model_evidence(
            "execution-sessions/registry.sqlite",
            "flinttrade_core.execution_sessions.ExecutionSessions",
            ".execution-owner-execution-sessions.json",
        ),
        Store(
            f"execution-sessions/{run_id}/runs.sqlite",
            "sqlite",
            "flinttrade_ai.run_store.AgentRunStore",
            "plain_sqlite",
            AGENT_RUNS,
        ),
        Store(
            f"execution-sessions/{run_id}/state.sqlite",
            "sqlite",
            "flinttrade_data.sandbox_engine.SandboxEngine",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
        model_evidence("operational/incidents.sqlite", "flinttrade_core.system_incidents.IncidentTimeline"),
        Store(
            "portfolio-evidence/evidence.sqlite",
            "sqlite",
            "flinttrade_core.data_runtime._PortfolioStore",
            "open_sqlite",
            OPEN_SQLITE_FULL,
            ("portfolio-evidence/established",),
        ),
        Store(
            "practice/exit_feed.sqlite",
            "sqlite",
            "flinttrade_core.practice_exit_feed.PracticeExitFeed",
            "open_sqlite",
            OPEN_SQLITE_FULL,
        ),
        model_evidence(
            "protection.sqlite", "flinttrade_core.protection_grants.ProtectionServices", "protection.registry"
        ),
        model_evidence("training-jobs.sqlite", "flinttrade_core.training_jobs.TrainingJobs"),
    ]


# ---------------------------------------------------------------------------
# Practice sandbox and engine
# ---------------------------------------------------------------------------


def build_engine(ws: Path) -> list[Store]:
    from flinttrade_core.workspace import sandbox_state_path
    from flinttrade_data.sandbox_engine import SandboxEngine
    from flinttrade_engine.daily_pnl_state import DailyPnLStateStore
    from flinttrade_engine.emergency_intents import EmergencyIntentJournal
    from flinttrade_engine.local_state_provider import OrderLifecycleLedger
    from flinttrade_engine.request_context import RequestContext
    from flinttrade_engine.safety import OrderExposureReservation, _OrderExposureReservationStore

    sandbox_path = sandbox_state_path()
    sandbox = SandboxEngine(str(sandbox_path))
    try:
        filled(sandbox.place_order("RELIANCE", "NSE", "BUY", 10, 2945.5, "CNC"))
        filled(sandbox.place_order("RELIANCE", "NSE", "SELL", 4, 2961.25, "CNC"))
        filled(sandbox.place_order("HDFCBANK", "NSE", "BUY", 5, 1650.0, "MIS", order_type="LIMIT"))
    finally:
        sandbox.close()

    ledger = OrderLifecycleLedger(ledger_path=ws / "order-lifecycle.sqlite3", clock=lambda: NOW_UTC)
    context = RequestContext(
        jti="jti-fixture-order",
        actor_type="human",
        actor_id="fixture-operator",
        mode="live",
        intent_source="manual",
        selector="dhan:1100223344",
    )
    placed = ledger.prepare_dispatch(
        adapter_id="dhan",
        account_id="1100223344",
        operation="place_order",
        request_context=context,
        payload={
            "symbol": "RELIANCE",
            "exchange": "NSE",
            "product": "CNC",
            "action": "BUY",
            "quantity": 10,
            "price": 2945.5,
        },
        observed_at=NOW_UTC,
    )
    ledger.mark_invoked(placed, observed_at=NOW_UTC)
    ledger.acknowledge(placed, "250313000123456", observed_at=NOW_UTC)
    ledger.prepare_dispatch(
        adapter_id="dhan",
        account_id="1100223344",
        operation="place_order",
        request_context=context,
        payload={
            "symbol": "NIFTY26MARFUT",
            "exchange": "NFO",
            "product": "NRML",
            "action": "SELL",
            "quantity": 75,
            "price": 22480.0,
        },
        observed_at=NOW_UTC,
    )

    reservations = _OrderExposureReservationStore(ws / "order_exposure_reservations.sqlite")
    reservations.insert(
        OrderExposureReservation(
            reservation_id="reservation-01",
            selector="dhan:1100223344",
            order={"symbol": "BANKNIFTY26MAR48500CE", "exchange": "NFO", "action": "BUY", "quantity": 30},
            starting_quantity=0.0,
            broker_order_id="",
            created_at=NOW_UTC.isoformat(),
        )
    )
    reservations.insert(
        OrderExposureReservation(
            reservation_id="reservation-02",
            selector="dhan:1100223344",
            order={"symbol": "NIFTY26MARFUT", "exchange": "NFO", "action": "SELL", "quantity": 75},
            starting_quantity=-75.0,
            broker_order_id="250313000123457",
            created_at=NOW_UTC.isoformat(),
        )
    )

    journal = EmergencyIntentJournal(ws / "emergency_intents.sqlite")
    journal.activate_episode(
        source="mtm", selector="dhan:1100223344", session_key=SESSION, reason_hash=sha256("daily loss limit")
    )
    intent, _ = journal.reserve(
        source="mtm",
        selector="dhan:1100223344",
        parent_verb="exit_all_positions",
        verb="place_reducing_order",
        payload_hash=sha256("exit NIFTY26MARFUT"),
        scope="position:NIFTY26MARFUT",
        exit_tag="FTE-1",
    )
    journal.acknowledge(intent.intent_id, ("250313000123458",))

    pnl = DailyPnLStateStore(ws / "daily_pnl_state.sqlite")
    pnl.configure(selector="dhan:1100223344", session_key=SESSION, opening_risk_capital=500000.0)
    pnl.latch(selector="dhan:1100223344", session_key=SESSION, paused=True)
    pnl.configure(selector="upstox:UP7781", session_key=SESSION, opening_risk_capital=250000.0)

    return [
        Store(
            "daily_pnl_state.sqlite",
            "sqlite",
            "flinttrade_engine.daily_pnl_state.DailyPnLStateStore",
            "open_sqlite",
            OPEN_SQLITE_FULL,
        ),
        Store(
            "emergency_intents.sqlite",
            "sqlite",
            "flinttrade_engine.emergency_intents.EmergencyIntentJournal",
            "open_sqlite",
            OPEN_SQLITE_FULL,
        ),
        Store(
            "order-lifecycle.sqlite3",
            "sqlite",
            "flinttrade_engine.local_state_provider.OrderLifecycleLedger",
            "open_sqlite",
            OPEN_SQLITE_FULL,
        ),
        Store(
            "order_exposure_reservations.sqlite",
            "sqlite",
            "flinttrade_engine.safety._OrderExposureReservationStore",
            "plain_sqlite",
            EXPOSURE,
        ),
        Store(
            sandbox_path.relative_to(ws).as_posix(),
            "sqlite",
            "flinttrade_data.sandbox_engine.SandboxEngine",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
    ]


# ---------------------------------------------------------------------------
# Journal, contracts, ditto, historify, watchlist
# ---------------------------------------------------------------------------

# A 1x1 transparent PNG.
PNG_DATA_URL = (
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5E"
    "rkJggg=="
)


def scan_alert_definition(body: dict[str, Any]) -> str:
    from flinttrade_automation.scan_alerts import validate

    definition, _enabled, errors = validate(body)
    if definition is None:
        raise RuntimeError(f"sample scan alert refused: {errors}")
    return definition


def build_journal_and_data(ws: Path) -> list[Store]:
    from flinttrade_automation.scan_alerts import ScanAlertStore
    from flinttrade_core.workspace import ditto_accounts_path, historify_queue_path
    from flinttrade_ditto.account_manager import AccountManager, BrokerAccount
    from flinttrade_gateway.contracts import ContractManager
    from flinttrade_historical.historify import _JobQueue
    from flinttrade_historical.watchlist import DownloadWatchlist
    from flinttrade_journal.trade_journal import JournalEntry, TradeJournal

    journal = TradeJournal(ws / "journal.sqlite")
    try:
        journal.initialise()
        journal.add_entry(
            JournalEntry(
                id="journal-reliance-01",
                symbol="RELIANCE",
                exchange="NSE",
                side="BUY",
                quantity=10,
                entry_price=2945.5,
                exit_price=2961.25,
                entry_time=NOW,
                exit_time=NOW + timedelta(hours=2),
                strategy="swing",
                tags=["equity", "results"],
                notes="Bought the post-results dip.",
                setup_quality=4,
                execution_quality=3,
                created_at=NOW,
                updated_at=NOW,
            )
        )
        journal.add_entry(
            JournalEntry(
                id="journal-banknifty-01",
                symbol="BANKNIFTY26MAR48500CE",
                exchange="NFO",
                side="SELL",
                quantity=30,
                entry_price=212.4,
                exit_price=188.05,
                entry_time=NOW,
                strategy="option-selling",
                tags=["options"],
                notes="Sold into IV crush.",
                created_at=NOW,
                updated_at=NOW,
            )
        )
        journal.upsert_daily_note(SESSION, "Range-bound session; NIFTY held 22400.")
        journal.add_screenshot("journal-reliance-01", PNG_DATA_URL)
    finally:
        journal.close()

    contracts = ContractManager(ws / "contracts")
    contracts.insert_contracts(
        "dhan",
        [
            {
                "symbol": "RELIANCE",
                "broker_symbol": "RELIANCE-EQ",
                "token": 2885,
                "exchange": "NSE_EQ",
                "lot_size": 1,
                "last_updated_at": NOW_TS,
            },
            {
                "symbol": "NIFTY",
                "broker_symbol": "NIFTY 50",
                "token": 13,
                "exchange": "IDX_I",
                "instrument_type": "INDEX",
                "last_updated_at": NOW_TS,
            },
            {
                "symbol": "NIFTY26MAR22500CE",
                "broker_symbol": "NIFTY-Mar2026-22500-CE",
                "token": 48211,
                "exchange": "NSE_FNO",
                "instrument_type": "OPTIDX",
                "lot_size": 75,
                "freeze_qty": 1800,
                "expiry_date": "2026-03-26",
                "strike_price": 22500.0,
                "option_type": "CE",
                "underlying_symbol": "NIFTY",
                "last_updated_at": NOW_TS,
            },
        ],
    )

    ditto_path = ditto_accounts_path()
    accounts = AccountManager(str(ditto_path))
    try:
        accounts.add_account(BrokerAccount("1100223344", "dhan", "Dhan main", allocation_weight=2.0, is_master=True))
        accounts.add_account(BrokerAccount("UP7781", "upstox", "Upstox family", group="family", max_loss_daily=20000.0))
    finally:
        accounts.close()

    queue_path = historify_queue_path()
    queue = _JobQueue(queue_path)
    try:
        queue.enqueue("NIFTY", "NSE_INDEX", "1d", "2025-01-01", "2025-12-31")
        queue.enqueue("RELIANCE", "NSE", "15m", "2026-03-02", "2026-03-13")
    finally:
        queue.close()

    watchlist = DownloadWatchlist(ws / "watchlist.db")
    try:
        watchlist.add("NIFTY", "NSE_INDEX", "1d")
        watchlist.add("RELIANCE", "NSE", "15m")
        watchlist.add("BANKNIFTY", "NSE_INDEX", "5m")
    finally:
        watchlist.close()

    alerts = ScanAlertStore(ws / "scan_alerts.db")
    try:
        at = int(NOW.timestamp() * 1000)
        oversold = scan_alert_definition(
            {
                "name": "Oversold large caps",
                "conditions": [{"indicator": "rsi", "operator": "below", "value": 30, "params": {"period": 14}}],
            }
        )
        volume = scan_alert_definition(
            {
                "name": "Bank volume spikes",
                "conditions": [{"indicator": "volume_spike", "operator": "above", "value": 2}],
                "universe": "custom",
                "symbols": ["HDFCBANK", "ICICIBANK", "SBIN"],
                "every_minutes": 30,
                "cooldown_minutes": 120,
            }
        )
        first = alerts.create(oversold, True, at)
        alerts.create(volume, False, at)
        alerts.record_run(first["id"], at, ["INFY", "TCS"])
    finally:
        alerts.close()

    return [
        Store(
            "contracts/dhan.db",
            "sqlite",
            "flinttrade_gateway.contracts.ContractManager",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
        Store(
            ditto_path.relative_to(ws).as_posix(),
            "sqlite",
            "flinttrade_ditto.account_manager.AccountManager",
            "plain_sqlite",
            DITTO,
        ),
        Store(
            queue_path.relative_to(ws).as_posix(),
            "sqlite",
            "flinttrade_historical.historify._JobQueue",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
        Store(
            "journal.sqlite",
            "sqlite",
            "flinttrade_journal.trade_journal.TradeJournal",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
        Store(
            "scan_alerts.db",
            "sqlite",
            "flinttrade_automation.scan_alerts.ScanAlertStore",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
        Store(
            "watchlist.db",
            "sqlite",
            "flinttrade_historical.watchlist.DownloadWatchlist",
            "open_sqlite",
            OPEN_SQLITE_NORMAL,
        ),
    ]


# ---------------------------------------------------------------------------
# DuckDB
# ---------------------------------------------------------------------------


class _OptionChainClient:
    """A broker client that answers one fixed NIFTY option chain."""

    def get_option_chain(self, payload: dict[str, Any]) -> dict[str, Any]:
        return {
            "chain": [
                {
                    "strike_price": 22400,
                    "ce": {"oi": 182500, "volume": 40125, "ltp": 168.35, "iv": 13.2},
                    "pe": {"oi": 241000, "volume": 52300, "ltp": 92.6, "iv": 14.1},
                },
                {
                    "strike_price": 22500,
                    "ce": {"oi": 305250, "volume": 88400, "ltp": 112.8, "iv": 12.9},
                    "pe": {"oi": 198750, "volume": 61200, "ltp": 137.45, "iv": 13.8},
                },
            ]
        }


def history_input() -> tuple[dict[str, Any], ...]:
    identity = {
        "instrument_id": "NIFTY",
        "venue": "XNSE",
        "asset_class": "index",
        "currency": "INR",
        "quantity_unit": "units",
        "price_unit": "points",
        "multiplier": "1",
        "interval_seconds": 60,
        "adjustment": "raw",
        "calendar_id": "nse-equity",
        "calendar_revision": "1",
    }
    scope = {
        "principal_id": "fixture-operator",
        "environment": "research",
        "account_id": None,
        "run_id": "history-run-01",
        "generation": 1,
    }
    policy = {
        "mode": "priority_fill_gaps",
        "priority": ["primary"],
        "duplicates": "identical_only",
        "conflicts": "prefer_priority",
        "revision": "fixture-policy-1",
        "sessions": [{"start": "2026-03-13T04:30:00+00:00", "end": "2026-03-13T04:32:00+00:00"}],
    }
    bars = [
        {
            "timestamp": f"2026-03-13T04:{minute}:00+00:00",
            "open": 22450.5,
            "high": 22461.0,
            "low": 22447.25,
            "close": 22458.75,
            "volume": 0,
            "oi": None,
            "published_at": None,
        }
        for minute in (30, 31)
    ]
    contributors = [
        {
            "source": {
                "connection_id": "primary",
                "provider": "inert",
                "environment": "research",
                "account_id": None,
                "auth_generation": 1,
                "configuration_generation": 1,
            },
            "identity": dict(identity),
            "revision": "1",
            "status": "available",
            "retrieved_at": "2026-03-13T05:00:00+00:00",
            "bars": bars,
        }
    ]
    return identity, scope, policy, contributors


def build_duckdb(ws: Path) -> list[Store]:
    from flinttrade_automation.post_market import PostMarketAnalysis, TradeEntry
    from flinttrade_core import shortcuts_routes
    from flinttrade_core.api_analyzer import APIAnalyzer
    from flinttrade_core.chart_prefs import ChartPreferences
    from flinttrade_core.error_log import ErrorLog
    from flinttrade_core.totp_auth import TOTPAuth
    from flinttrade_core.traffic_logger import TrafficLogger
    from flinttrade_core.workspace import duckdb_path, workspace_dir
    from flinttrade_data.storage import StorageManager
    from flinttrade_engine.action_center import PendingOrderQueue
    from flinttrade_engine.latency_monitor import LatencyMonitor
    from flinttrade_engine.qty_freeze import QuantityFreezeManager
    from flinttrade_historical.expiry_tracker import ExpiryTracker
    from flinttrade_historical.pipeline import DataPipeline
    from flinttrade_screener.fii_dii import FiiDiiSnapshot, FiiDiiTracker
    from flinttrade_screener.stock_cache import StockCache, StockFundamentals

    flint = duckdb_path()
    with DataPipeline(str(flint)) as pipeline:
        pipeline.initialise()
        pipeline.store_bars(
            "ohlcv_1d",
            "NIFTY",
            "NSE_INDEX",
            [
                {
                    "timestamp": "2026-03-12 00:00:00",
                    "open": 22380.0,
                    "high": 22512.4,
                    "low": 22341.15,
                    "close": 22470.6,
                    "volume": 0,
                },
                {
                    "timestamp": "2026-03-13 00:00:00",
                    "open": 22470.6,
                    "high": 22498.0,
                    "low": 22402.35,
                    "close": 22458.75,
                    "volume": 0,
                },
            ],
        )
        pipeline.store_bars(
            "ohlcv_5m",
            "RELIANCE",
            "NSE",
            [
                {
                    "timestamp": "2026-03-13 10:05:00",
                    "open": 2945.5,
                    "high": 2949.0,
                    "low": 2944.1,
                    "close": 2948.2,
                    "volume": 51230,
                },
                {
                    "timestamp": "2026-03-13 10:10:00",
                    "open": 2948.2,
                    "high": 2952.75,
                    "low": 2947.0,
                    "close": 2951.4,
                    "volume": 44870,
                },
            ],
        )
        identity, scope, policy, contributors = history_input()
        pipeline.publish_history(identity=identity, scope=scope, policy=policy, contributors=contributors)
    with ChartPreferences(str(flint)) as prefs:
        prefs.set_theme("fixture-operator", {"mode": "dark", "candle_up": "#26a69a"})
        prefs.save_indicator_set("fixture-operator", "intraday", [{"type": "vwap"}, {"type": "ema", "period": 20}])
        prefs.save_layout("fixture-operator", "options-desk", {"panes": ["NIFTY", "BANKNIFTY"]})
    with StorageManager(str(flint)) as shared:
        shared.initialise()
        shared.insert_trade(
            NOW, "PAPER-0001", "NIFTY26MARFUT", "NFO", "SELL", 75, 22480.0, product="NRML", strategy="nifty-orb"
        )

    with StorageManager(str(workspace_dir() / "ticks.duckdb")) as ticks:
        ticks.initialise()
        for offset, ltp in enumerate((2945.5, 2946.1, 2945.85)):
            ticks.insert_tick(
                NOW + timedelta(seconds=offset),
                "RELIANCE",
                "NSE",
                "ltp",
                ltp=ltp,
                volume=51230 + offset * 25,
                timestamp_provenance="source",
            )
        ticks.insert_trade(NOW, "PAPER-0002", "RELIANCE", "NSE", "BUY", 10, 2945.5, product="CNC", strategy="swing")
        ticks.insert_trade(
            NOW + timedelta(hours=2),
            "PAPER-0003",
            "RELIANCE",
            "NSE",
            "SELL",
            10,
            2961.25,
            product="CNC",
            strategy="swing",
            entry_price=2945.5,
            exit_price=2961.25,
            pnl=157.5,
            fees=23.4,
        )
        ticks.upsert_daily_summary(date(2026, 3, 13), "swing", 1, 1, 0, 157.5, 23.4, 134.1)
        # StorageManager has no writer for the audit table; production fills it elsewhere.
        ticks.connection.executemany(
            "INSERT INTO audit (ts, event_type, strategy, symbol, exchange, action, quantity, price, layer, verdict,"
            " reason, details) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            [
                [
                    NOW.replace(tzinfo=None),
                    "risk_check",
                    "swing",
                    "RELIANCE",
                    "NSE",
                    "BUY",
                    "10",
                    "2945.50",
                    "L2",
                    "allow",
                    "within limits",
                    "{}",
                ],
                [
                    NOW.replace(tzinfo=None),
                    "risk_check",
                    "nifty-orb",
                    "NIFTY26MARFUT",
                    "NFO",
                    "SELL",
                    "75",
                    "22480.00",
                    "L3",
                    "block",
                    "daily loss limit",
                    "{}",
                ],
            ],
        )

    expiry = ExpiryTracker(client=_OptionChainClient(), db_path=str(workspace_dir() / "data" / "expiry_tracker.duckdb"))
    try:
        expiry.capture_snapshot("NIFTY", "2026-03-26")
    finally:
        expiry.close()

    fii = FiiDiiTracker(workspace_dir() / "data" / "fii_dii.duckdb")
    try:
        fii.store_snapshot(
            FiiDiiSnapshot(
                trade_date="2026-03-12",
                fii_buy=14235.6,
                fii_sell=16120.35,
                fii_net=-1884.75,
                dii_buy=13890.2,
                dii_sell=11402.8,
                dii_net=2487.4,
                fii_idx_fut_long=142310,
                fii_idx_fut_short=168420,
                fii_idx_fut_net=-26110,
                pcr=0.92,
                sentiment_score=46.5,
                updated_at="2026-03-12T19:30:00+05:30",
            )
        )
        fii.store_snapshot(
            FiiDiiSnapshot(
                trade_date=SESSION,
                fii_buy=15012.4,
                fii_sell=13875.1,
                fii_net=1137.3,
                dii_buy=12240.0,
                dii_sell=12988.65,
                dii_net=-748.65,
                pcr=1.08,
                sentiment_score=58.0,
                updated_at="2026-03-13T19:30:00+05:30",
            )
        )
    finally:
        fii.close()

    queue = PendingOrderQueue(workspace_dir() / "action_center.duckdb")
    try:
        queue.enqueue(
            {
                "symbol": "RELIANCE",
                "exchange": "NSE",
                "action": "BUY",
                "quantity": 200,
                "price": "2945.50",
                "product": "CNC",
            },
            "Order value above approval threshold",
            adapter_id="dhan",
            account_id="1100223344",
            source="manual",
        )
        queue.enqueue(
            {
                "symbol": "BANKNIFTY26MAR48500CE",
                "exchange": "NFO",
                "action": "BUY",
                "quantity": 30,
                "price": "212.40",
                "product": "NRML",
            },
            "Agent order needs approval",
            adapter_id="dhan",
            account_id="1100223344",
            source="agent",
            intent_type="entry",
        )
    finally:
        queue.close()

    latency = LatencyMonitor(workspace_dir() / "latency_log.duckdb")
    try:
        latency.record("DHAN", "MARKET", 38.2, symbol="RELIANCE", user_id="fixture-operator")
        latency.record("DHAN", "LIMIT", 44.7, symbol="NIFTY26MARFUT", user_id="fixture-operator")
        latency.record("UPSTOX", "MARKET", 120.5, status="TIMEOUT", symbol="BANKNIFTY")
    finally:
        latency.close()

    errors = ErrorLog(workspace_dir() / "error_log.duckdb")
    try:
        errors.log(
            "/v1/orders/place",
            "POST",
            502,
            request_body={"symbol": "RELIANCE", "quantity": 10},
            error=RuntimeError("broker gateway timeout"),
            user_id="fixture-operator",
        )
        errors.log("/v1/positions", "GET", 500, error=ValueError("position snapshot unavailable"))
    finally:
        errors.close()

    traffic = TrafficLogger(workspace_dir() / "traffic_log.duckdb")
    try:
        traffic.log(
            "192.168.1.20",
            "GET",
            "/v1/positions",
            200,
            12.4,
            user_agent="FlintTrade Desktop",
            response_size=2048,
            user_id="fixture-operator",
        )
        traffic.log("192.168.1.20", "POST", "/v1/orders/place", 201, 88.1, request_size=312, response_size=96)
        traffic.log("203.0.113.7", "GET", "/wp-admin", 404, 1.2, user_agent="curl/8.5")
    finally:
        traffic.close()

    analyzer = APIAnalyzer(workspace_dir() / "api_analyzer.duckdb", enabled=True)
    try:
        analyzer.log_call(
            "/v1/orders/place",
            "POST",
            {"symbol": "RELIANCE", "quantity": 10},
            201,
            {"order_id": "250313000123456"},
            88.1,
            user_id="fixture-operator",
        )
        analyzer.log_call("/v1/quotes", "GET", None, 200, {"NIFTY": 22458.75}, 6.3)
    finally:
        analyzer.close()

    shortcuts_routes._reset_conn()
    try:
        conn = shortcuts_routes._get_conn(workspace_dir() / "shortcuts.duckdb")
        conn.executemany(
            "INSERT INTO shortcuts (user_id, id, keys) VALUES (?, ?, ?)",
            [["fixture-operator", "order.buy", "Shift+B"], ["fixture-operator", "order.sell", "Shift+S"]],
        )
    finally:
        shortcuts_routes._reset_conn()

    PostMarketAnalysis(duckdb_path=str(workspace_dir() / "post_market_reports.duckdb")).run(
        [
            TradeEntry("RELIANCE", "NSE", "BUY", 10, 2945.5, 2961.25, 157.5, "swing"),
            TradeEntry("BANKNIFTY26MAR48500CE", "NFO", "SELL", 30, 212.4, 188.05, 730.5, "option-selling"),
            TradeEntry("NIFTY26MARFUT", "NFO", "SELL", 75, 22480.0, 22510.0, -2250.0, "nifty-orb"),
        ],
        report_date=SESSION,
        include_llm=False,
    )

    with StockCache(str(workspace_dir() / "screener_cache.duckdb")) as cache:
        cache.upsert(
            StockFundamentals(
                "RELIANCE", "Reliance Industries Ltd", "NSE", 1993000.0, 24.8, 2.3, 9.2, 10.1, 0.35, "Energy", NOW_TS
            )
        )
        cache.upsert(
            StockFundamentals(
                "HDFCBANK", "HDFC Bank Ltd", "NSE", 1260000.0, 18.6, 2.6, 16.4, 7.2, 1.1, "Financial Services", NOW_TS
            )
        )
        cache.upsert(
            StockFundamentals(
                "TCS",
                "Tata Consultancy Services Ltd",
                "NSE",
                1405000.0,
                29.1,
                13.4,
                51.6,
                64.2,
                1.8,
                "Information Technology",
                NOW_TS,
            )
        )

    totp = TOTPAuth(workspace_dir() / "totp_auth.duckdb")
    try:
        totp.generate_secret("fixture-operator")
    finally:
        totp.close()

    freeze = QuantityFreezeManager(workspace_dir() / "qty_freeze.duckdb")
    try:
        freeze.validate("NIFTY", "NFO", 5000)
    finally:
        freeze.close()

    def duck(path: Path, owner: str, *markers: str) -> Store:
        return Store(path.relative_to(ws).as_posix(), "duckdb", owner, "duckdb", {}, markers)

    return [
        duck(workspace_dir() / "action_center.duckdb", "flinttrade_engine.action_center.PendingOrderQueue"),
        duck(workspace_dir() / "api_analyzer.duckdb", "flinttrade_core.api_analyzer.APIAnalyzer"),
        duck(workspace_dir() / "data" / "expiry_tracker.duckdb", "flinttrade_historical.expiry_tracker.ExpiryTracker"),
        duck(workspace_dir() / "data" / "fii_dii.duckdb", "flinttrade_screener.fii_dii.FiiDiiTracker"),
        duck(flint, "flinttrade_historical.pipeline.DataPipeline"),
        duck(workspace_dir() / "error_log.duckdb", "flinttrade_core.error_log.ErrorLog"),
        duck(workspace_dir() / "latency_log.duckdb", "flinttrade_engine.latency_monitor.LatencyMonitor"),
        duck(workspace_dir() / "post_market_reports.duckdb", "flinttrade_automation.post_market.PostMarketAnalysis"),
        duck(workspace_dir() / "qty_freeze.duckdb", "flinttrade_engine.qty_freeze.QuantityFreezeManager"),
        duck(workspace_dir() / "screener_cache.duckdb", "flinttrade_screener.stock_cache.StockCache"),
        duck(workspace_dir() / "shortcuts.duckdb", "flinttrade_core.shortcuts_routes._get_conn"),
        duck(workspace_dir() / "ticks.duckdb", "flinttrade_data.storage.StorageManager"),
        duck(workspace_dir() / "totp_auth.duckdb", "flinttrade_core.totp_auth.TOTPAuth", "totp_install_key"),
        duck(workspace_dir() / "traffic_log.duckdb", "flinttrade_core.traffic_logger.TrafficLogger"),
    ]


# ---------------------------------------------------------------------------
# Workspace
# ---------------------------------------------------------------------------


SIDECARS = ("-wal", "-shm", "-journal", ".wal")


def finalise(ws: Path, stores: list[Store]) -> list[str]:
    """Fold every log into its database and drop runtime locks; return what was removed."""
    for store in stores:
        path = ws / store.path
        if store.engine == "sqlite":
            with contextlib.closing(sqlite3.connect(path)) as conn:
                conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        else:
            with contextlib.closing(duckdb.connect(str(path))) as conn:
                conn.execute("CHECKPOINT")
    removed = []
    for path in sorted(ws.rglob("*")):
        if not path.is_file() or not path.name.endswith((".lock", *SIDECARS)):
            continue
        if path.name.endswith(SIDECARS) and path.stat().st_size:
            raise RuntimeError(f"{path.relative_to(ws)} still holds data after its checkpoint")
        removed.append(path.relative_to(ws).as_posix())
        path.unlink()
    return removed


def build_workspace(ws: Path) -> list[Store]:
    """Build the sample workspace at ``ws`` (created, must not exist) and describe its databases."""
    ws.mkdir(mode=0o700)
    ws = ws.resolve()
    with workspace_env(ws):
        from flinttrade_core.backend_instance import acquire_backend_instance_lease

        stores: list[Store] = []
        stores += build_auth(ws)
        stores += build_activity(ws)
        stores += build_ai(ws)
        stores += build_usage_and_consent(ws)
        lease = acquire_backend_instance_lease()
        try:
            stores += build_custody(ws, lease.proof)
        finally:
            lease.release()
        stores += build_engine(ws)
        stores += build_journal_and_data(ws)
        stores += build_duckdb(ws)
    stores.sort(key=lambda store: store.path)
    finalise(ws, stores)
    return stores


def describe_sqlite(path: Path) -> dict[str, Any]:
    # immutable: a read-only WAL connection would otherwise leave -wal and -shm files behind.
    uri = path.absolute().as_uri() + "?mode=ro&immutable=1"
    with contextlib.closing(sqlite3.connect(uri, uri=True)) as conn:
        schema = [
            list(row) for row in conn.execute("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name")
        ]
        tables = [row[1] for row in schema if row[0] == "table"]
        return {
            "user_version": conn.execute("PRAGMA user_version").fetchone()[0],
            "schema": schema,
            "tables": {name: conn.execute(f'SELECT COUNT(*) FROM "{name}"').fetchone()[0] for name in tables},
        }


def describe_duckdb(path: Path) -> dict[str, Any]:
    with contextlib.closing(duckdb.connect(str(path), read_only=True)) as conn:
        tables = [
            row[0]
            for row in conn.execute(
                "SELECT table_name FROM duckdb_tables() WHERE NOT internal AND NOT temporary ORDER BY table_name"
            ).fetchall()
        ]
        schema = [
            list(row)
            for row in conn.execute(
                "SELECT c.table_name, c.column_name, c.data_type, c.column_index FROM duckdb_columns() c"
                " JOIN duckdb_tables() t ON t.table_oid = c.table_oid"
                " WHERE NOT t.internal AND NOT t.temporary ORDER BY c.table_name, c.column_index"
            ).fetchall()
        ]
        sequences = [
            list(row)
            for row in conn.execute(
                "SELECT sequence_name, sql FROM duckdb_sequences() WHERE NOT temporary ORDER BY sequence_name"
            ).fetchall()
        ]
        indexes = [
            list(row)
            for row in conn.execute(
                "SELECT index_name, table_name, sql FROM duckdb_indexes() WHERE database_name NOT IN ('system', 'temp') ORDER BY index_name"
            ).fetchall()
        ]
        return {
            "schema": schema,
            "sequences": sequences,
            "indexes": indexes,
            "tables": {name: conn.execute(f'SELECT COUNT(*) FROM "{name}"').fetchone()[0] for name in tables},
        }


def describe(ws: Path, stores: list[Store]) -> dict[str, Any]:
    """The catalogue document for a built workspace."""
    files = []
    for store in stores:
        path = ws / store.path
        for marker in store.markers:
            if not (ws / marker).is_file():
                raise RuntimeError(f"{store.path}: marker {marker} is missing")
        entry: dict[str, Any] = {
            "path": PATTERNS.get(store.path, store.path),
            "sample": store.path,
            "engine": store.engine,
            "owner": store.owner,
            "opener": store.opener,
            "pragmas": store.pragmas,
            "markers": list(store.markers),
        }
        entry.update(describe_sqlite(path) if store.engine == "sqlite" else describe_duckdb(path))
        files.append(entry)
    files.sort(key=lambda entry: entry["path"])
    return {"files": files}


def split(document: dict[str, Any]) -> tuple[dict[str, Any], dict[str, Any]]:
    """Split the description into the schema catalogue and the sample's row counts."""
    catalogue = {"files": [{k: v for k, v in entry.items() if k != "tables"} for entry in document["files"]]}
    rows = {entry["sample"]: entry["tables"] for entry in document["files"]}
    return catalogue, rows


def main() -> None:
    scratch = Path(tempfile.mkdtemp(prefix="workspace-fixture-"))
    try:
        ws = scratch / "workspace"
        stores = build_workspace(ws)
        document = describe(ws, stores)
        left = [path for path in ws.rglob("*") if path.name.endswith(SIDECARS)]
        if left:
            raise RuntimeError(f"sidecar files left behind: {sorted(map(str, left))}")
        sample = OUT / "sample"
        if sample.exists():
            shutil.rmtree(sample)
        OUT.mkdir(parents=True, exist_ok=True)
        shutil.copytree(ws, sample)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    catalogue, rows = split(document)
    CATALOGUE.parent.mkdir(parents=True, exist_ok=True)
    CATALOGUE.write_text(json.dumps(catalogue, indent=1, ensure_ascii=False) + "\n")
    (OUT / "rows.json").write_text(json.dumps(rows, indent=1, ensure_ascii=False) + "\n")
    (OUT / "catalogue.json").unlink(missing_ok=True)
    print(f"wrote {OUT.relative_to(ROOT)} ({len(stores)} database files)")


if __name__ == "__main__":
    main()
