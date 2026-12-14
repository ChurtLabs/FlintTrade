"""Today's vault reads a vault the Rust store (flinttrade-store) wrote.

``crates/store/tests/fixtures/vault/rust-written.db`` is written by the Rust
tests (``FLINTTRADE_RECORD_FIXTURES=1 cargo nextest run -p flinttrade-store``).
The Rust tests check the other direction against fixtures Python wrote.
"""

import json
import shutil
import sqlite3
from contextlib import closing
from pathlib import Path

from flinttrade_core.broker_identity import BrokerSelector
from flinttrade_core.secure_file import harden, harden_directory
from flinttrade_gateway import credentials as vault

FIXTURE = Path(__file__).resolve().parents[4] / "crates" / "store" / "tests" / "fixtures" / "vault" / "rust-written.db"
PASSWORD = "fixture-password-Ω"
DHAN = {"client_id": "1100223344", "access_token": "tok-é-₹", "nested": {"lots": [1, 2.5, None, True]}}
UPSTOX = {"api_key": "k-1", "api_secret": 's\u0000\u001f"\\/'}


def test_python_reads_a_vault_rust_wrote(tmp_path):
    folder = tmp_path / "workspace"
    folder.mkdir()
    harden_directory(folder)
    path = folder / "credentials.db"
    shutil.copyfile(FIXTURE, path)
    harden(path)

    store = vault.CredentialStore(path, PASSWORD, verify_existing_credentials=True)
    try:
        dhan = BrokerSelector("dhan", "1100223344")
        upstox = BrokerSelector("upstox", "UP-77")
        assert store.retrieve_credentials(dhan) == DHAN
        assert store.retrieve_credentials(upstox) == UPSTOX
        assert store.selector_state(dhan).version.generation == 2
        assert [(row["adapter_id"], row["account_id"], row["label"]) for row in store.list_accounts()] == [
            ("dhan", "1100223344", "Dhan main"),
            ("upstox", "UP-77", "Upstox ₹"),
        ]
        # The payload Rust encrypted is the text json.dumps writes.
        with closing(sqlite3.connect(path)) as db:
            salt, token = db.execute("SELECT salt,encrypted_creds FROM accounts WHERE adapter_id='upstox'").fetchone()
        assert store._derive_key(salt).decrypt(token) == json.dumps(UPSTOX).encode("utf-8")
    finally:
        store.close()
