"""Replays the journal route exchanges recorded from the Python journal.

``crates/core/tests/vectors/journal/routes.json`` holds every request the
recorder (``scripts/record_core_vectors/journal.py``) sent to the journal and
execution-analytics routes before the Rust cut-over, with the status, headers
and response body each got. The routes now run on the Rust core and store,
and must answer byte for byte the same, except where an exchange names the
``journal-money-decimal`` register row: there the Rust answer (exact decimal
P&L) is expected, and it may differ from the Python one only in P&L figures,
each within a hair of the Python float. Ids and "now" times are masked the way
the recorder masked them.
"""

from __future__ import annotations

import csv
import io
import json
import math
import os
import re
import time
from collections.abc import Iterator
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

import pytest
from flask import Flask

from flinttrade_journal import journal_routes
from flinttrade_journal.order_analytics import order_analytics_bp
from flinttrade_journal.trade_journal import TradeJournal

_VECTORS = Path(__file__).resolve().parents[4] / "crates/core/tests/vectors/journal/routes.json"
_IST = timezone(timedelta(hours=5, minutes=30))
_UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")
_NOW = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:\+05:30)")


# Where the journal's exact decimal money may change a figure in the last bits.
_MONEY_KEYS = frozenset(
    {"pnl", "pnl_pct", "avg_pnl", "total_pnl", "best_trade_pnl", "worst_trade_pnl", "by_strategy", "by_day_of_week"}
)


def _money_leaves(python: Any, rust: Any, key: str = "", money: bool = False) -> list[str]:
    """Paths where the two answers differ outside a P&L figure, or by more than a hair."""
    money = money or key in _MONEY_KEYS
    if isinstance(python, dict) and isinstance(rust, dict) and python.keys() == rust.keys():
        return [p for k in python for p in _money_leaves(python[k], rust[k], k, money)]
    if isinstance(python, list) and isinstance(rust, list) and len(python) == len(rust):
        return [p for a, b in zip(python, rust, strict=True) for p in _money_leaves(a, b, key, money)]
    if python == rust and type(python) is type(rust):
        return []
    if money and type(python) is float and type(rust) is float and math.isclose(python, rust, rel_tol=1e-12):
        return []
    return [f"{key}: {python!r} -> {rust!r}"]


def _register_differences(python: str, rust: str) -> list[str]:
    """How a register exchange's Rust answer departs from its Python one, P&L aside."""
    try:
        return _money_leaves(json.loads(python), json.loads(rust))
    except ValueError:
        pass
    # A CSV export: compare cell by cell, P&L columns as floats.
    py_rows = list(csv.reader(io.StringIO(python)))
    rs_rows = list(csv.reader(io.StringIO(rust)))
    if len(py_rows) != len(rs_rows) or not py_rows or py_rows[0] != rs_rows[0]:
        return ["the CSV rows differ"]
    found: list[str] = []
    for py_row, rs_row in zip(py_rows[1:], rs_rows[1:], strict=True):
        for column, a, b in zip(py_rows[0], py_row, rs_row, strict=True):
            if a != b and not (column in _MONEY_KEYS and math.isclose(float(a), float(b), rel_tol=1e-12)):
                found.append(f"{column}: {a!r} -> {b!r}")
    return found


def test_register_answers_differ_only_in_money() -> None:
    recorded = json.loads(_VECTORS.read_text("utf-8"))["exchanges"]
    registered = [e for e in recorded if "register" in e]
    assert registered, "no register exchanges"
    for exchange in registered:
        assert exchange["register"] == "journal-money-decimal"
        assert exchange["rust"]["response"] != exchange["response"]
        assert not _register_differences(exchange["response"], exchange["rust"]["response"]), exchange["note"]


@pytest.fixture
def ist_zone() -> Iterator[None]:
    """The host zone the routes were recorded in."""
    before = os.environ.get("TZ")
    os.environ["TZ"] = "Asia/Kolkata"
    time.tzset()
    try:
        yield
    finally:
        if before is None:
            os.environ.pop("TZ", None)
        else:
            os.environ["TZ"] = before
        time.tzset()


def test_routes_answer_as_recorded(tmp_path: Path, ist_zone: None) -> None:
    recorded = json.loads(_VECTORS.read_text("utf-8"))["exchanges"]
    assert len(recorded) > 100, "the route vectors are missing exchanges"

    journal = TradeJournal(":memory:", screenshots_dir=tmp_path / "journal_screenshots")
    journal.initialise()
    app = Flask("vectors")
    journal_routes.init_journal_routes(journal)
    app.register_blueprint(journal_routes.journal_bp)
    app.register_blueprint(order_analytics_bp, url_prefix="/api/v1")
    client = app.test_client()

    names: dict[str, str] = {}
    started = datetime.now(_IST)

    def uid(match: re.Match[str]) -> str:
        return names.setdefault(match.group(0), f"<id{len(names) + 1}>")

    def now(match: re.Match[str]) -> str:
        try:
            when = datetime.fromisoformat(match.group(0))
        except ValueError:
            return match.group(0)
        return "<now>" if abs((when - started).total_seconds()) < 3600 else match.group(0)

    def mask(text: str) -> str:
        return _NOW.sub(now, _UUID.sub(uid, text))

    failures: list[str] = []
    try:
        for exchange in recorded:
            path = exchange["path"]
            if "{" in path:
                path = path.format(**{name[1:-1]: real for real, name in names.items()})
            kwargs: dict[str, Any] = {}
            if exchange["raw"] is not None:
                kwargs["data"] = exchange["raw"]
                kwargs["content_type"] = "application/json"
            elif exchange["body"] is not None:
                kwargs["json"] = exchange["body"]
            resp = client.open(path, method=exchange["method"], **kwargs)
            got = {
                "status": resp.status_code,
                "content_type": resp.headers.get("Content-Type"),
                "disposition": resp.headers.get("Content-Disposition"),
                "response": mask(resp.get_data(as_text=True)),
            }
            want = {key: exchange[key] for key in got}
            if "register" in exchange:
                want["response"] = exchange["rust"]["response"]
            if got != want:
                failures.append(f"{exchange['method']} {exchange['path']} ({exchange['note']}):\n  want {want}\n  got  {got}")
    finally:
        journal.close()
        journal_routes.init_journal_routes(None)  # type: ignore[arg-type]

    assert not failures, f"{len(failures)} of {len(recorded)} route exchanges differ:\n" + "\n".join(failures)
