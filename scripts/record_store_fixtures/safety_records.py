"""Record the audit chain and emergency journal fixtures flinttrade-store's tests read.

Run from the repository root:

    uv run python scripts/record_store_fixtures/safety_records.py

It writes ``crates/store/tests/fixtures/safety_records/python/``:

* ``audit_*.jsonl`` and ``audit_*.jsonl.gz``: one chain over three days, the
  oldest compressed, written by today's ``AuditLogger``. It holds text outside
  ASCII, floats, a ``NaN``, nested values and a record from before the chain.
* ``emergency_intents.sqlite``: a journal with an active kill-switch latch, a
  settled daily-loss latch and writes in every state, written by today's
  ``EmergencyIntentJournal``.

``rust/`` beside it is written by the Rust tests (set
``FLINTTRADE_RECORD_FIXTURES=1`` and run ``cargo nextest run -p
flinttrade-store``), and ``packages/services/engine/tests/
test_rust_safety_records.py`` checks today's Python reads it.
"""

from __future__ import annotations

import hashlib
import json
import shutil
import sqlite3
import tempfile
from contextlib import closing
from datetime import datetime, timedelta
from pathlib import Path
from unittest import mock

from flinttrade_core.market_timezone import IST
from flinttrade_data import audit_logger
from flinttrade_engine.emergency_intents import EmergencyIntentJournal

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "store" / "tests" / "fixtures" / "safety_records" / "python"
ACCOUNT = "dhan:1100223344"


def sha256(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def record_audit(folder: Path) -> None:
    """Three days of one chain, the first compressed."""
    clock = {"now": datetime(2026, 9, 1, 10, 0, tzinfo=IST)}

    class Clock(datetime):
        @classmethod
        def now(cls, tz=None):  # noqa: ANN001, ANN206
            clock["now"] += timedelta(seconds=1, microseconds=250)
            return clock["now"].astimezone(tz)

    # A record from before the chain, which verification passes over.
    (folder / "audit_2026-09-01.jsonl").write_text(
        json.dumps({"ts": "2026-09-01T09:00:00+05:30", "event_type": "LOGIN", "user": "admin"}) + "\n",
        encoding="utf-8",
    )
    with mock.patch.object(audit_logger, "datetime", Clock), audit_logger.AuditLogger(str(folder)) as audit:
        audit.log_order_placed(
            strategy="Flint ₹", symbol="RELIANCE", exchange="NSE", action="BUY", quantity="1", price="2500.05"
        )
        audit.log_event("PNL", value=1e-07, big=12345678901234567.0, odd=float("nan"), low=float("-inf"), whole=3)
        clock["now"] = datetime(2026, 12, 24, 10, 0, tzinfo=IST)
        audit.log_event("NESTED", detail={"z": [1, 2.5, None, True], "a": 'quote " \\ \u0001 \u007f 😀'}, empty="")
        clock["now"] = datetime(2026, 12, 26, 10, 0, tzinfo=IST)
        audit.log_kill_switch(activated=True, reason="flash crash")
        audit.log_kill_switch(activated=False, reason="Manual reset via API")
        assert audit.compress_old_files() >= 1
        assert audit.verify_chain()["ok"]


def record_journal(path: Path) -> None:
    journal = EmergencyIntentJournal(path)

    def reserve(source: str, scope: str, verb: str, **more: str) -> int:
        intent, created = journal.reserve(
            source=source,
            selector=ACCOUNT,
            parent_verb="cancel_all_orders" if verb == "cancel_order" else "exit_all_positions",
            verb=verb,
            payload_hash=sha256(scope),
            scope=scope,
            **more,
        )
        assert created
        return intent.intent_id

    loss, _ = journal.activate_episode(
        source="mtm", selector=ACCOUNT, session_key="2026-12-24", reason_hash=sha256("daily loss")
    )
    done = reserve("mtm", "position:NIFTY", "place_reducing_order", exit_tag="FTE-1")
    journal.acknowledge(done, ("250313000123458",))
    assert journal.settle(ACCOUNT, ("exit_all_positions",), source="mtm", expected_intent_ids=(done,))
    journal.deactivate_episode(expected=loss)

    latch, _ = journal.activate_episode(
        source="l5", selector="*", session_key="manual", reason_hash=sha256("flash crash")
    )
    journal.record_episode_targets(expected=latch, selectors=("upstox:UP7781", ACCOUNT))
    reserve("l5", "order:101", "cancel_order", target_order_id="101")
    journal.mark_unknown(reserve("l5", "order:102", "cancel_order", target_order_id="102"))
    exit_ = reserve("l5", "position:RELIANCE", "place_reducing_order", exit_tag="FTE-2")
    journal.acknowledge(exit_, ("250313000123460", "250313000123461"))
    with closing(sqlite3.connect(path)) as db:
        db.execute("PRAGMA journal_mode = DELETE")


def main() -> None:
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        record_audit(folder)
        record_journal(folder / "emergency_intents.sqlite")
        shutil.rmtree(OUT, ignore_errors=True)
        OUT.mkdir(parents=True)
        for path in sorted(folder.glob("audit_*")) + [folder / "emergency_intents.sqlite"]:
            shutil.copyfile(path, OUT / path.name)


if __name__ == "__main__":
    main()
