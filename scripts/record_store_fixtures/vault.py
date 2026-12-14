"""Record the credential vault fixtures flinttrade-store's tests read.

Run from the repository root:

    uv run python scripts/record_store_fixtures/vault.py

It writes ``crates/store/tests/fixtures/vault/``:

* ``v4.db``, ``v3.db``, ``v2.db``: vaults at schemas 4, 3 and 2 with no
  enrolled account. ``v4.db`` is written by today's ``CredentialStore``; the
  older two are cut down from it the way the Python vault tests do.
* ``v1.db``: a schema-1 vault holding the reserved bridge account and setup
  rows that migration quarantines, beside an ordinary account.
* ``v0.db`` and ``v0-adapter.db``: pre-authority vaults, without and with
  the ``adapter_id`` column, holding valid, invalid and unresolved rows.
* ``expected.json``: for each vault, what today's ``CredentialStore`` makes
  of a copy of it when the backend opens it (``verify_existing_credentials``):
  the schema, every row of every table with random identities masked, the
  account list, each account's credentials and each selector's state.
* ``setup_cases.json``: setup records and what ``_normalise_setup`` makes of
  them, ``null`` where it refuses.

Every credential is encrypted with ``PASSWORD``. Salts, IVs and vault
identities are random, so recording again changes every file; review the
``expected.json`` diff, which should change only in masked or encrypted
values.

``rust-written.db`` beside them is written by the Rust tests (set
``FLINTTRADE_RECORD_FIXTURES=1`` and run ``cargo nextest run -p
flinttrade-store``), and ``packages/integrations/gateway/tests/
test_credentials_rust_vault.py`` checks today's Python reads it.
"""

from __future__ import annotations

import base64
import json
import shutil
import sqlite3
import tempfile
from contextlib import closing
from pathlib import Path
from typing import Any

from flinttrade_core.broker_identity import BrokerSelector
from flinttrade_gateway import credentials as vault

PASSWORD = "fixture-password-Ω"
ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "store" / "tests" / "fixtures" / "vault"
INCARNATION = "384bdd4b-929f-4ead-b171-d8351c9eb9b0"
# The adapter id older releases gave a bridge account. Old vaults can hold it,
# and migration quarantines its reserved rows.
BRIDGE = "openalgo"

LEGACY_ACCOUNTS = """CREATE TABLE accounts (
    account_id TEXT PRIMARY KEY, adapter_id TEXT NOT NULL DEFAULT '',
    broker TEXT NOT NULL, label TEXT NOT NULL, salt BLOB NOT NULL,
    encrypted_creds BLOB NOT NULL, is_primary INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
)"""
METADATA_V1 = """CREATE TABLE credential_vault_metadata (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        schema_version INTEGER NOT NULL CHECK(typeof(schema_version)='integer' AND schema_version=1),
        vault_incarnation TEXT NOT NULL
    )"""

DHAN = {"client_id": "1100223344", "access_token": "tok-é-₹", "nested": {"lots": [1, 2.5, None, True], "x": -0.0}}
UPSTOX = {"api_key": "k-1", "api_secret": 's\u0000\u001f"\\/'}


def private_dir() -> Path:
    return Path(tempfile.mkdtemp(prefix="vault-fixture-"))


def encryptor() -> tuple[vault.CredentialStore, Path]:
    """A throwaway store whose ``_encrypt`` uses ``PASSWORD``."""
    folder = private_dir()
    return vault.CredentialStore(folder / "credentials.db", PASSWORD), folder


def checkpoint(path: Path) -> None:
    """Fold the write-ahead log into the file so it stands alone."""
    with closing(sqlite3.connect(path)) as conn:
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    for suffix in ("-wal", "-shm"):
        path.with_name(path.name + suffix).unlink(missing_ok=True)


def record_v4(target: Path) -> None:
    folder = private_dir()
    store = vault.CredentialStore(folder / "credentials.db", PASSWORD)
    dhan = BrokerSelector("dhan", "1100223344")
    upstox = BrokerSelector("upstox", "UP-77")
    groww = BrokerSelector("groww", "G1")
    first = store.put_credentials(
        dhan, "dhan", "Dhan main", {"access_token": "old"}, expected=store.selector_state(dhan).version
    )
    store.update_credentials(dhan, DHAN, expected=first)
    store.put_credentials(upstox, "upstox", "Upstox ₹ é", UPSTOX, expected=store.selector_state(upstox).version)
    added = store.put_credentials(groww, "groww", "Groww", {"t": 1}, expected=store.selector_state(groww).version)
    store.remove_selector(groww, expected=added)
    store.close()
    checkpoint(folder / "credentials.db")
    shutil.copyfile(folder / "credentials.db", target)


def downgrade(source: Path, target: Path, version: int) -> None:
    shutil.copyfile(source, target)
    with closing(sqlite3.connect(target)) as db:
        incarnation = db.execute("SELECT vault_incarnation FROM credential_vault_metadata").fetchone()[0]
        if version == 3:
            db.execute("DROP TABLE account_audit_outbox")
        else:
            for name in ("account_operations", "account_store_head", "account_store_key"):
                db.execute(f"DROP TABLE IF EXISTS {name}")
        db.execute("DROP TABLE credential_vault_metadata")
        if version == 3:
            db.execute(vault._AUTHORITY_SCHEMA_THREE["credential_vault_metadata"])
            db.execute("INSERT INTO credential_vault_metadata VALUES(1,3,?,0)", (incarnation,))
        else:
            db.execute(vault._AUTHORITY_SCHEMA["credential_vault_metadata"])
            db.execute("INSERT INTO credential_vault_metadata VALUES(1,2,?)", (incarnation,))
        db.execute(f"PRAGMA user_version={version}")
        db.commit()
    checkpoint(target)


def record_v1(target: Path, store: vault.CredentialStore) -> None:
    with closing(sqlite3.connect(target)) as db:
        db.execute("PRAGMA journal_mode=WAL")
        db.execute(LEGACY_ACCOUNTS)
        db.execute(METADATA_V1)
        db.execute(vault._AUTHORITY_SCHEMA["credential_selector_versions"])
        db.execute(vault._AUTHORITY_SCHEMA["broker_selector_setup"])
        db.execute("INSERT INTO credential_vault_metadata VALUES(1,1,?)", (INCARNATION,))
        db.execute("CREATE UNIQUE INDEX idx_accounts_adapter_account ON accounts(adapter_id, account_id)")
        for adapter, account, broker, label, payload, generation in [
            ("dhan", "1100223344", "dhan", "Dhan", DHAN, 3),
            (BRIDGE, "default", "dhan", "Bridge", {"apikey": "x"}, 5),
        ]:
            salt, token = store._encrypt(payload)
            db.execute(
                "INSERT INTO accounts VALUES(?,?,?,?,?,?,0,'2025-03-01T09:15:00+05:30')",
                (account, adapter, broker, label, salt, token),
            )
            db.execute(
                "INSERT INTO credential_selector_versions VALUES(?,?,?,1,'managed')", (adapter, account, generation)
            )
        db.execute("INSERT INTO credential_selector_versions VALUES(?,'other',1,1,'legacy_interim_writer')", (BRIDGE,))
        for account, setup in [
            ("default", '{"base_url":"http://127.0.0.1:5000","ws_port":8765}'),
            ("other", '{"base_url":"https://bridge.example.in"}'),
        ]:
            db.execute("INSERT INTO broker_selector_setup VALUES(?,?,1,?)", (BRIDGE, account, setup))
        db.execute("PRAGMA user_version=1")
        db.commit()
    checkpoint(target)


def record_v0(target: Path, store: vault.CredentialStore, *, adapter: bool) -> None:
    sql = LEGACY_ACCOUNTS if adapter else LEGACY_ACCOUNTS.replace(" adapter_id TEXT NOT NULL DEFAULT '',", "")
    if adapter:
        rows = [
            ("A1", "", "dhan"),
            ("A2", "upstox", "upstox"),
            ("A3", "zerodha", "dhan"),
            ("default", BRIDGE, BRIDGE),
            ("A5", "Not Valid", "dhan"),
        ]
    else:
        rows = [
            ("1100223344", None, "dhan"),
            ("U-1", None, "upstox"),
            ("bad acct", None, "dhan"),
            ("X-9", None, "notabroker"),
            ("Y-2", None, "Bad_Broker"),
        ]
    with closing(sqlite3.connect(target)) as db:
        db.execute(sql)
        for index, (account, adapter_id, broker) in enumerate(rows):
            salt, token = store._encrypt({"row": index, "account": account})
            values = {
                "account_id": account,
                "adapter_id": adapter_id,
                "broker": broker,
                "label": f"Legacy {index} ₹",
                "salt": salt,
                "encrypted_creds": token,
                "is_primary": index % 2,
                "created_at": f"2024-0{index + 1}-15T10:00:00",
            }
            columns = [row[1] for row in db.execute("PRAGMA table_info(accounts)")]
            db.execute(
                f"INSERT INTO accounts({','.join(columns)}) VALUES({','.join('?' for _ in columns)})",
                [values[name] for name in columns],
            )
        db.commit()


def cell(value: Any) -> Any:
    if isinstance(value, bytes):
        return ["blob", base64.b64encode(value).decode("ascii")]
    if value is None:
        return ["null", None]
    if isinstance(value, int):
        return ["integer", value]
    return ["text", value]


MASKED = {
    ("credential_vault_metadata", "vault_incarnation"),
    ("credential_quarantine", "quarantine_id"),
    ("credential_quarantine", "source_vault_incarnation"),
    ("account_store_key", "salt"),
    ("account_store_key", "encrypted_creds"),
}


def dump(path: Path) -> dict[str, Any]:
    with closing(sqlite3.connect(path)) as db:
        tables = [row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
        result: dict[str, Any] = {
            "user_version": db.execute("PRAGMA user_version").fetchone()[0],
            "schema": [
                list(row) for row in db.execute("SELECT type,name,tbl_name,sql FROM sqlite_master ORDER BY name")
            ],
            "tables": {},
        }
        for name in tables:
            cursor = db.execute(f"SELECT * FROM {name} ORDER BY rowid")
            columns = [column[0] for column in cursor.description]
            result["tables"][name] = [
                {
                    column: (["masked", None] if (name, column) in MASKED else cell(value))
                    for column, value in zip(columns, row, strict=True)
                }
                for row in cursor.fetchall()
            ]
        return result


def expected(source: Path) -> dict[str, Any]:
    with closing(sqlite3.connect(source)) as db:
        marker = db.execute("PRAGMA user_version").fetchone()[0]
        tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        incarnation = (
            db.execute("SELECT vault_incarnation FROM credential_vault_metadata").fetchone()[0]
            if "credential_vault_metadata" in tables
            else None
        )
    folder = private_dir()
    path = folder / "credentials.db"
    shutil.copyfile(source, path)
    path.chmod(0o600)
    store = vault.CredentialStore(path, PASSWORD, verify_existing_credentials=True)
    try:
        accounts = store.list_accounts()
        credentials = {}
        with closing(sqlite3.connect(path)) as db:
            selectors = [
                tuple(row)
                for row in db.execute("SELECT adapter_id,account_id FROM credential_selector_versions ORDER BY rowid")
            ]
        states = {}
        for adapter, account in selectors:
            selector = BrokerSelector(adapter, account)
            state = store.selector_state(selector)
            states[f"{adapter}:{account}"] = {
                "generation": state.version.generation,
                "present": state.present,
                "credential_present": state.credential_present,
                "setup_present": state.setup_present,
                "origin": state.origin,
            }
            if state.credential_present and adapter != BRIDGE:
                credentials[f"{adapter}:{account}"] = store.retrieve_credentials(selector)
        found_incarnation = str(store.selector_state(BrokerSelector("dhan", "probe")).version.vault_incarnation)
        quarantine = [[item.reason, item.provenance, item.ref.row_generation] for item in store.list_quarantine()]
    finally:
        store.close()
    checkpoint(path)
    return {
        "from": marker,
        "incarnation": incarnation if marker >= 1 else None,
        "incarnation_kept": incarnation is not None and found_incarnation == incarnation,
        "accounts": accounts,
        "credentials": credentials,
        "states": states,
        "quarantine": sorted(quarantine),
        "after": dump(path),
    }


SETUP_CASES: list[tuple[str, Any]] = [
    (BRIDGE, {"base_url": "http://127.0.0.1:5000"}),
    (BRIDGE, {"base_url": "HTTPS://Bridge.Example.IN:8443/", "ws_port": 8765}),
    (BRIDGE, {"ws_port": 1, "base_url": "http://[::1]:5000"}),
    (BRIDGE, {"base_url": "http://[2001:DB8:0:0:0:0:0:1]"}),
    (BRIDGE, {"base_url": "http://host.example."}),
    (BRIDGE, {"base_url": "HTTP://Example.COM:0080/"}),
    (BRIDGE, {"base_url": "https://[::FFFF:1.2.3.4]"}),
    (BRIDGE, {"base_url": "http://[::ffff:0:1.2.3.4]"}),
    (BRIDGE, {"base_url": "http://[1:0:0:2:0:0:0:3]"}),
    (BRIDGE, {"base_url": "http://[::1:2:3:4:5:6:7]"}),
    (BRIDGE, {"base_url": "http://[::]"}),
    (BRIDGE, {"base_url": "http://" + "a" * 64 + ".in"}),
    (BRIDGE, {"base_url": "http://" + ".".join(["abcdefghi"] * 26)}),
    (BRIDGE, {"base_url": "http://a-b.c-d.in:65535"}),
    (BRIDGE, {"base_url": "http://x.in:65536"}),
    (BRIDGE, {"base_url": "http://x.in:0"}),
    (BRIDGE, {"base_url": "http://x.in:"}),
    (BRIDGE, {"base_url": "http://x.in/path"}),
    (BRIDGE, {"base_url": "http://user@x.in"}),
    (BRIDGE, {"base_url": "http://x%41.in"}),
    (BRIDGE, {"base_url": "ftp://x.in"}),
    (BRIDGE, {"base_url": "http://x.in?q=1"}),
    (BRIDGE, {"base_url": "http://-x.in"}),
    (BRIDGE, {"base_url": "http://x..in"}),
    (BRIDGE, {"base_url": "http://x.in", "ws_port": True}),
    (BRIDGE, {"base_url": "http://x.in", "ws_port": 70000}),
    (BRIDGE, {"base_url": "http://x.in", "extra": 1}),
    (BRIDGE, {"base_url": "http://é.in"}),
    (BRIDGE, {"base_url": "http://[::1"}),
    (BRIDGE, {"base_url": "http://[::1]x"}),
    (BRIDGE, {"base_url": "http://[fe80::1%eth0]"}),
    (BRIDGE, {"base_url": 5}),
    (BRIDGE, []),
    ("dhan", {"base_url": "http://127.0.0.1:5000"}),
]


def setup_cases() -> list[dict[str, Any]]:
    cases = []
    for adapter, setup in SETUP_CASES:
        try:
            result: str | None = vault._normalise_setup(BrokerSelector(adapter, "default"), setup)
        except vault.CredentialValidationError:
            result = None
        cases.append({"adapter": adapter, "setup": setup, "normalised": result})
    return cases


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for name in ("v4.db", "v3.db", "v2.db", "v1.db", "v0.db", "v0-adapter.db"):
        (OUT / name).unlink(missing_ok=True)
    store, _ = encryptor()
    try:
        record_v4(OUT / "v4.db")
        downgrade(OUT / "v4.db", OUT / "v3.db", 3)
        downgrade(OUT / "v3.db", OUT / "v2.db", 2)
        record_v1(OUT / "v1.db", store)
        record_v0(OUT / "v0.db", store, adapter=False)
        record_v0(OUT / "v0-adapter.db", store, adapter=True)
    finally:
        store.close()
    results = {name: expected(OUT / f"{name}.db") for name in ("v4", "v3", "v2", "v1", "v0", "v0-adapter")}
    document = {"password": PASSWORD, "vaults": results}
    (OUT / "expected.json").write_text(json.dumps(document, indent=1, ensure_ascii=False, sort_keys=True) + "\n")
    (OUT / "setup_cases.json").write_text(json.dumps(setup_cases(), indent=1, ensure_ascii=False) + "\n")
    print(f"wrote {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
