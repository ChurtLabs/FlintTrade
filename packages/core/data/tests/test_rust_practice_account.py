"""Today's Practice engine goes on from an account the Rust store changed.

``crates/store/tests/fixtures/practice/rust.sqlite`` is written by the Rust
tests (``FLINTTRADE_RECORD_FIXTURES=1 cargo nextest run -p
flinttrade-store``). The Rust tests check the other direction against an
account Python kept.
"""

import json
import shutil
import threading
from pathlib import Path

import pytest
from filelock import Timeout
from flinttrade_core.owner_file_lock import OwnerSafeFileLock
from flinttrade_data.sandbox_engine import SandboxEngine, _BookLock

FIXTURES = Path(__file__).resolve().parents[4] / "crates" / "store" / "tests" / "fixtures" / "practice"


@pytest.fixture
def account(tmp_path):
    path = tmp_path / "state.sqlite"
    shutil.copyfile(FIXTURES / "rust.sqlite", path)
    return path


def test_python_reads_and_goes_on_from_an_account_rust_changed(account):
    expected = json.loads((FIXTURES / "after.json").read_text(encoding="utf-8"))
    with SandboxEngine(str(account)) as engine:
        engine.verify_existing_book()
        assert engine._conn.execute("PRAGMA foreign_key_check").fetchall() == []
        capital = engine.get_capital()
        assert [capital["initial"], capital["current"], capital["used_margin"]] == pytest.approx(expected["capital"][0])
        trades = engine.get_trades()
        assert len(trades) == len(expected["trades"])
        square_off = trades[0]
        assert square_off["strategy"] == "SQUAREOFF"
        assert square_off["charges_breakdown"]["total"] == square_off["charges"]
        assert [row for row in trades if row["symbol"] == "USDINR26DECFUT"][0]["charges_breakdown"] is None

        margin = capital["used_margin"]
        placed = engine.place_order("INFY", "NSE", "BUY", 2, 1500.0, order_type="LIMIT")
        assert placed["status"] == "PENDING"
        assert engine.get_capital()["used_margin"] == pytest.approx(margin + 3000.0)
        assert engine.process_tick("NSE", "INFY", 1499.0) == [placed["order_id"]]


def test_the_accounts_lock_is_taken_only_when_the_host_shares_it(account, monkeypatch):
    host = OwnerSafeFileLock(f"{account}.lock", timeout=0, mode=0o600, thread_local=False)
    with SandboxEngine(str(account)) as engine, host:
        engine.adjust_capital(1)

    monkeypatch.setenv("FLINTTRADE_PRACTICE_SHARED", "true")
    monkeypatch.setattr(_BookLock, "_WAIT_S", 0)
    with SandboxEngine(str(account)) as engine:
        before = engine.get_capital()["current"]
        with host, pytest.raises(Timeout):
            engine.adjust_capital(1)
        # A refused wait leaves the book usable, from any thread.
        worker = threading.Thread(target=engine.adjust_capital, args=(1,))
        worker.start()
        worker.join(timeout=10)
        assert engine.get_capital()["current"] == before + 1
        with engine._lock:
            engine.adjust_capital(1)
            with pytest.raises(Timeout):
                host.acquire()
        host.acquire()
        host.release()
