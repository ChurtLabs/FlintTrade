"""Record the broker account ledger fixtures flinttrade-store's tests read.

Run from the repository root:

    uv run python scripts/record_store_fixtures/accounts.py

It writes ``crates/store/tests/fixtures/accounts/``:

* One folder per moment a change to a broker account can be interrupted at,
  each a vault (``credentials.db``) and its settings (``workspace.json``) as
  today's ``AccountTransactionStore`` and ``BrokerAccountWorkspace`` left
  them. ``settled`` holds finished operations of every kind.
* ``settled/v3.db``: the same vault before schema 4 added the audit outbox.
* ``expected.json``: for each folder, what Python's own recovery makes of a
  copy: its receipt or that it refuses, the settings file's exact text and
  every row of the ledger; and the ledger rows ``v3.db`` upgrades to.

Every credential is encrypted with ``PASSWORD``. Salts and identities are
random, so recording again changes every file.

``rust-written/`` beside them is written by the Rust tests (set
``FLINTTRADE_RECORD_FIXTURES=1`` and run ``cargo nextest run -p
flinttrade-store``), and ``packages/integrations/gateway/tests/
test_accounts_rust_ledger.py`` checks today's Python goes on from it.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import sqlite3
import tempfile
from collections.abc import Iterator
from contextlib import closing, contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from uuid import uuid4

from flinttrade_core.account_lifecycle_contracts import (
    AccountActorContext,
    AccountMutationKind,
    AccountMutationRequest,
    AccountOperationStage,
    broker_account_digest,
    canonical_account_json,
    parse_account_json,
)
from flinttrade_core.backend_instance import acquire_backend_instance_lease
from flinttrade_core.broker_account_workspace import BrokerAccountPatch, BrokerAccountWorkspace
from flinttrade_core.broker_identity import BrokerSelector
from flinttrade_core.secure_file import harden, harden_directory
from flinttrade_core.workspace_migrations import (
    broker_workspace_version,
    default_workspace_config,
    read_workspace_snapshot,
    update_workspace_config,
    write_workspace_config,
)
from flinttrade_gateway import credentials as vault
from flinttrade_gateway.account_transaction_store import AccountTransactionStore, _receipt_dict

PASSWORD = "fixture-password-Ω"
ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "store" / "tests" / "fixtures" / "accounts"
MAIN = BrokerSelector("dhan", "SAMPLE-1")
OTHER = BrokerSelector("upstox", "SAMPLE-2")
ACTOR = AccountActorContext("sample-operator", "session:" + "a1" * 32)
CONNECT, RECONNECT = AccountMutationKind.CONNECT, AccountMutationKind.RECONNECT
ROTATE, REMOVE = AccountMutationKind.ROTATE, AccountMutationKind.REMOVE
LEDGER = ("account_store_head", "account_operations", "account_audit_outbox")


@dataclass
class Owner:
    """One workspace, owned as the backend owns it."""

    path: Path
    credentials: vault.CredentialStore
    store: AccountTransactionStore
    workspace: BrokerAccountWorkspace

    def admit(self, kind: AccountMutationKind, selector: BrokerSelector, roles: tuple[str, ...] = ()) -> Any:
        """Record a request made against the workspace as it is now."""
        snapshot = self.workspace.assert_coherent()
        request = AccountMutationRequest(
            uuid4(),
            kind,
            selector,
            ACTOR,
            snapshot.version,
            broker_workspace_version(snapshot),
            self.credentials.selector_state(selector).version,
            selector.adapter_id,
            "Sample ₹ é",
            None if kind in (REMOVE, ROTATE) else {"token": "given-é-₹", "count": 2, "rate": 1.5},
            roles,
        )
        self.store.admit(request)
        return request

    def plan(self, request: Any, *, read_only: bool = False) -> BrokerAccountPatch:
        """Sign in, as far as the ledger can tell, and keep the change."""
        remove = request.kind is REMOVE
        patch = BrokerAccountPatch(request.kind, request.selector, request.data_roles, None if remove else read_only)
        if not remove:
            self.store.mark_authentication_started(request.operation_id)
        snapshot = self.workspace.assert_coherent()
        self.store.stage_plan(
            request.operation_id,
            replay_credentials=None if remove else {"token": "kept-é-₹", "session": {"id": 7}},
            read_only=patch.read_only,
            before_digest=broker_account_digest(snapshot),
            after_digest=broker_account_digest(patch.apply(snapshot.config)),
        )
        return patch

    def change(self, kind: AccountMutationKind, selector: BrokerSelector, roles: tuple[str, ...] = ()) -> None:
        """One whole change."""
        request = self.admit(kind, selector, roles)
        witness = self.workspace.commit(request.operation_id, self.plan(request))
        self.store.apply(request.operation_id, witness)
        self.store.release_claim(request.operation_id)


@contextmanager
def owned(path: Path) -> Iterator[Owner]:
    os.environ["FLINTTRADE_WORKSPACE_DIR"] = str(path)
    lease = acquire_backend_instance_lease()
    credentials = vault.CredentialStore(path / "credentials.db", PASSWORD)
    try:
        store = AccountTransactionStore(credentials, workspace_path=path, backend_proof=lease.proof)
        yield Owner(path, credentials, store, BrokerAccountWorkspace(path, store, lease.proof))
    finally:
        credentials.close()
        lease.release()


def new_workspace() -> Path:
    path = Path(tempfile.mkdtemp(prefix="accounts-fixture-")).resolve() / "workspace"
    path.mkdir()
    harden_directory(path)
    write_workspace_config(path, default_workspace_config(), expected_version=None)
    return path


def seed_routes(path: Path) -> None:
    """Name accounts in every place a removal or a read-only session clears."""

    def change(config: dict) -> None:
        brokers = config["brokers"]
        main, other = "dhan:SAMPLE-1", "upstox:SAMPLE-2"
        brokers["registered"].extend([main, other])
        brokers["execution"]["default"] = main
        brokers["failover"]["order"] = [main, other]
        brokers["account_acls"] = {
            "dhan": {"SAMPLE-1": ["sample-operator"]},
            "upstox": {"SAMPLE-2": ["sample-operator"]},
        }
        brokers["data"]["quote"] = main
        brokers["data"]["ticks"] = other

    update_workspace_config(path, change)


def keep(path: Path, name: str) -> None:
    """Copy a closed workspace's two files into the fixtures."""
    with closing(sqlite3.connect(path / "credentials.db")) as conn:
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    target = OUT / name
    target.mkdir(parents=True)
    for file in ("credentials.db", "workspace.json"):
        shutil.copyfile(path / file, target / file)


def with_account(path: Path) -> None:
    """Enrol the workspace with the main account's credentials in it."""
    with owned(path) as owner:
        state = owner.credentials.selector_state(MAIN)
        owner.credentials.put_credentials(MAIN, "dhan", "Sample", {"token": "first"}, expected=state.version)
        owner.workspace.enrol()


def record_moments() -> None:
    path = new_workspace()
    with owned(path) as owner:
        owner.store.prepare_enrolment(read_workspace_snapshot(path))
    keep(path, "enrolment-begun")

    path = new_workspace()
    with owned(path) as owner:
        original = owner.store.complete_enrolment
        owner.store.complete_enrolment = lambda witness: (_ for _ in ()).throw(OSError("stopped"))
        try:
            owner.workspace.enrol()
        except OSError:
            pass
        owner.store.complete_enrolment = original
    keep(path, "enrolment-marked")

    def moment(name: str, kind: AccountMutationKind, stop: str, *, read_only: bool = False) -> None:
        path = new_workspace()
        if kind is not CONNECT:
            seed_routes(path)
            with_account(path)
        with owned(path) as owner:
            owner.workspace.enrol()
            request = owner.admit(kind, MAIN, ("quote", "ticks") if kind is CONNECT else ())
            if stop == "started":
                owner.store.mark_authentication_started(request.operation_id)
            elif stop != "admitted":
                patch = owner.plan(request, read_only=read_only)
                if stop == "attempted":
                    owner.store.mark_workspace_attempted(request.operation_id)
                elif stop == "written":
                    owner.workspace.commit(request.operation_id, patch)
                elif stop == "abandoned":
                    owner.store.abandon(request.operation_id, committed=False, reason="caller_cancelled")
        keep(path, name)

    moment("connect-admitted", CONNECT, "admitted")
    moment("connect-started", CONNECT, "started")
    moment("connect-planned", CONNECT, "planned")
    moment("connect-attempted", CONNECT, "attempted")
    moment("connect-written", CONNECT, "written")
    moment("connect-abandoned", CONNECT, "abandoned")
    moment("read-only-planned", RECONNECT, "planned", read_only=True)
    moment("rotate-written", ROTATE, "written")
    moment("remove-planned", REMOVE, "planned")


def record_settled() -> None:
    path = new_workspace()
    with owned(path) as owner:
        owner.workspace.enrol()
        owner.change(CONNECT, MAIN, ("quote",))
        owner.change(CONNECT, OTHER)
        owner.change(ROTATE, MAIN)
        owner.change(REMOVE, OTHER)
        refused = owner.admit(RECONNECT, MAIN)
        owner.store.mark_authentication_started(refused.operation_id)
        owner.store.settle(refused.operation_id, state=AccountOperationStage.REJECTED, reason="authentication_rejected")
        owner.store.release_claim(refused.operation_id)
        unknown = owner.admit(RECONNECT, MAIN)
        owner.store.mark_authentication_started(unknown.operation_id)
        owner.workspace.recover()
        key = owner.store._mac
        keep(path, "settled")
        older(OUT / "settled" / "credentials.db", OUT / "settled" / "v3.db", key)


def older(source: Path, target: Path, mac: Any) -> None:
    """The vault as schema 3 kept it: no outbox, and a head without its digest."""
    shutil.copyfile(source, target)
    with closing(sqlite3.connect(target)) as db:
        incarnation = db.execute("SELECT vault_incarnation FROM credential_vault_metadata").fetchone()[0]
        head = parse_account_json(db.execute("SELECT body FROM account_store_head").fetchone()[0])
        del head["operations_digest"]
        body = canonical_account_json(head)
        db.execute("UPDATE account_store_head SET body=?,mac=?", (body, mac("head", body)))
        db.execute("DROP TABLE account_audit_outbox")
        db.execute("DROP TABLE credential_vault_metadata")
        db.execute(vault._AUTHORITY_SCHEMA_THREE["credential_vault_metadata"])
        db.execute("INSERT INTO credential_vault_metadata VALUES(1,3,?,1)", (incarnation,))
        db.execute("PRAGMA user_version=3")
        db.commit()
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    for suffix in ("-wal", "-shm"):
        target.with_name(target.name + suffix).unlink(missing_ok=True)


def ledger(path: Path) -> dict[str, list]:
    """Every row of the ledger, bytes in base64."""
    with closing(sqlite3.connect(path)) as db:
        return {
            table: [
                [base64.b64encode(cell).decode() if isinstance(cell, bytes) else cell for cell in row]
                for row in db.execute(f"SELECT * FROM {table} ORDER BY rowid")
            ]
            for table in LEDGER
        }


def copied(name: str, file: str = "credentials.db") -> Path:
    """A recorded workspace, copied as it is into a new temporary folder.

    The settings writer will not create settings that already belong to a
    ledger, and recovery checks their exact bytes, so this is a plain copy.
    Nothing has the new folder open yet.
    """
    path = Path(tempfile.mkdtemp(prefix="accounts-fixture-")).resolve() / "workspace"
    shutil.copytree(OUT / name, path)
    harden_directory(path)
    if file != "credentials.db":
        (path / file).replace(path / "credentials.db")
    harden(path / "credentials.db")
    harden(path / "workspace.json")
    return path


def recovered(name: str) -> dict[str, Any]:
    path = copied(name)
    with owned(path) as owner:
        try:
            receipts = owner.workspace.recover()
            result = {"receipt": _receipt_dict(receipts[0]) if receipts else None}
        except ValueError as error:
            result = {"refused": str(error)}
        state = owner.credentials.selector_state(MAIN)
        result["credentials"] = owner.credentials.retrieve_credentials(MAIN) if state.credential_present else None
    result["settings"] = (path / "workspace.json").read_text(encoding="utf-8")
    result["ledger"] = ledger(path / "credentials.db")
    return result


def main() -> None:
    kept = OUT / "rust-written"
    for folder in OUT.iterdir() if OUT.exists() else ():
        if folder.is_dir() and folder != kept:
            shutil.rmtree(folder)
    record_moments()
    record_settled()
    names = sorted(folder.name for folder in OUT.iterdir() if folder.is_dir() and folder != kept)
    path = copied("settled", "v3.db")
    with owned(path):
        pass
    expected = {"recovered": {name: recovered(name) for name in names}, "upgraded": ledger(path / "credentials.db")}
    (OUT / "expected.json").write_text(
        json.dumps(expected, indent=1, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8"
    )


if __name__ == "__main__":
    main()
