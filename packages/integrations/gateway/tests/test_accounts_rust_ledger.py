"""Today's account ledger goes on from one the Rust store (flinttrade-store) wrote.

``crates/store/tests/fixtures/accounts/rust-written/`` is written by the Rust
tests (``FLINTTRADE_RECORD_FIXTURES=1 cargo nextest run -p flinttrade-store``)
and stops with a change planned. The Rust tests check the other direction
against workspaces Python wrote.
"""

import shutil
from pathlib import Path

from flinttrade_core.account_lifecycle_contracts import AccountOperationStage
from flinttrade_core.backend_instance import acquire_backend_instance_lease
from flinttrade_core.broker_account_workspace import BrokerAccountWorkspace
from flinttrade_core.broker_identity import BrokerSelector
from flinttrade_core.secure_file import harden, harden_directory
from flinttrade_gateway.account_transaction_store import AccountTransactionStore
from flinttrade_gateway.credentials import CredentialStore

FIXTURE = Path(__file__).resolve().parents[4] / "crates" / "store" / "tests" / "fixtures" / "accounts" / "rust-written"
PASSWORD = "fixture-password-Ω"


def test_python_finishes_a_change_rust_planned(tmp_path, monkeypatch):
    path = tmp_path / "workspace"
    path.mkdir()
    harden_directory(path)
    for name in ("credentials.db", "workspace.json"):
        shutil.copyfile(FIXTURE / name, path / name)
        harden(path / name)
    monkeypatch.setenv("FLINTTRADE_WORKSPACE_DIR", str(path))

    account = BrokerSelector("dhan", "SAMPLE-1")
    lease = acquire_backend_instance_lease()
    credentials = CredentialStore(path / "credentials.db", PASSWORD, verify_existing_credentials=True)
    try:
        store = AccountTransactionStore(credentials, workspace_path=path, backend_proof=lease.proof)
        workspace = BrokerAccountWorkspace(path, store, lease.proof)
        assert "dhan:SAMPLE-1" in workspace.assert_coherent().as_dict()["brokers"]["registered"]
        assert credentials.retrieve_credentials(account) == {"token": "kept-₹"}

        (receipt,) = workspace.recover()
        assert receipt.state is AccountOperationStage.COMMITTED
        assert receipt.credential_version.generation == 2
        assert credentials.retrieve_credentials(account) == {"token": "rotated-₹"}
        store.release_claim(receipt.operation_id)
        events = store.pending_audit_events(store.owner_capability(lease.proof))
        assert [event.kind.value for event in sorted(events, key=lambda event: event.workspace_generation)] == [
            "connect",
            "rotate",
        ]
    finally:
        credentials.close()
        lease.release()
