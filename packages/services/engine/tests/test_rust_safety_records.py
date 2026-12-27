"""Today's audit log and emergency journal read what the Rust store wrote.

``crates/store/tests/fixtures/safety_records/rust/`` is written by the Rust
tests (``FLINTTRADE_RECORD_FIXTURES=1 cargo nextest run -p flinttrade-store``).
The Rust tests check the other direction against fixtures Python wrote.
"""

import math
import shutil
from pathlib import Path

import pytest
from flinttrade_data.audit_logger import AuditLogger
from flinttrade_engine.emergency_intents import EmergencyIntentConflict, EmergencyIntentJournal

FIXTURES = Path(__file__).resolve().parents[4] / "crates" / "store" / "tests" / "fixtures" / "safety_records" / "rust"
ACCOUNT = "dhan:1100223344"


def test_python_verifies_and_goes_on_with_a_chain_rust_wrote(tmp_path):
    for path in FIXTURES.glob("audit_*.jsonl"):
        shutil.copyfile(path, tmp_path / path.name)
    with AuditLogger(str(tmp_path)) as audit:
        report = audit.verify_chain()
        assert report == {"ok": True, "checked": 2, "anchored_at_genesis": True, "break": None}
        detail = audit.read_day("2026-12-24")[0]["detail"]
        assert detail[0] == 1e-07
        assert math.isnan(detail[1])
        assert detail[2:] == [None, '₹ " \\ \u0001 \u007f 😀']
        audit.log_kill_switch(activated=False, reason="Manual reset via API")
        assert audit.verify_chain()["checked"] == 3


def test_python_reads_and_settles_a_journal_rust_wrote(tmp_path):
    path = tmp_path / "emergency_intents.sqlite"
    shutil.copyfile(FIXTURES / path.name, path)
    journal = EmergencyIntentJournal(path)
    journal.healthcheck()
    (latch,) = journal.active_episodes()
    assert (latch.source, latch.selector, latch.session_key) == ("l5", "*", "manual")
    assert latch.affected_selectors == (ACCOUNT,)
    assert journal.blocking_sources(ACCOUNT) == frozenset({"l5"})

    (kept,) = journal.unresolved(ACCOUNT, ("exit_all_positions",), source="l5")
    assert (kept.state, kept.broker_order_ids, kept.episode_id) == ("acknowledged", ("42",), latch.episode_id)
    with pytest.raises(EmergencyIntentConflict):
        journal.deactivate_episode(expected=latch)
    assert journal.settle(ACCOUNT, ("exit_all_positions",), source="l5", expected_intent_ids=(kept.intent_id,))
    journal.deactivate_episode(expected=latch)
    assert journal.active_episodes() == ()
