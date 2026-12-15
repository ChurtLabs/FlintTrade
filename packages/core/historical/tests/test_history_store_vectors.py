"""The historical package answers as the history store's golden vectors say.

``scripts/record_core_vectors/history_store.py`` recorded what the download
watchlist (and its Flask routes), the download jobs, the expiry tracker, the
master contract checks and the OHLCV cache answered before they moved onto
the Rust core. This test runs the same recorder against the package as it is
now (``flinttrade_historical`` calling ``flinttrade_native``) and compares
every case and every HTTP exchange with the recorded files.

A case that differs names its Known-failures register row in docs/RUST.md.
"""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
from types import ModuleType
from typing import Any

import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
RECORDER = ROOT / "scripts" / "record_core_vectors" / "history_store.py"
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "historical"

# What the package answers now where it differs from the recording, by
# register row.
KNOWN: dict[tuple[str, str], Any] = {
    # history-contracts-checksum-types
    ("contracts_checksum", json.dumps({"symbols": ["A", 1], "shape": "list"})): {
        "raises": "TypeError",
        "message": "sequence item 1: expected str instance, int found",
    },
}


def _recorder() -> ModuleType:
    spec = importlib.util.spec_from_file_location("history_store_recorder", RECORDER)
    assert spec is not None
    assert spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.fixture(scope="module")
def replayed(tmp_path_factory: pytest.TempPathFactory) -> ModuleType:
    recorder = _recorder()
    scratch = tmp_path_factory.mktemp("history-store")
    recorder.record_watchlist_store(scratch)
    recorder.record_watchlist_routes(scratch)
    recorder.record_jobs()
    recorder.record_tracker()
    recorder.record_contracts()
    recorder.record_cache()
    return recorder


def test_every_case_matches(replayed: ModuleType) -> None:
    recorded = json.loads((VECTORS / "store.json").read_text("utf-8"))
    assert len(replayed.CASES) == len(recorded) == 411
    for now, then in zip(replayed.CASES, recorded, strict=True):
        assert (now["kind"], now["note"], now["input"]) == (then["kind"], then["note"], then["input"])
        want = KNOWN.get((then["kind"], json.dumps(then["input"])), then["python"])
        assert now["python"] == want, (then["kind"], then["note"], then["input"])


def test_every_route_exchange_matches(replayed: ModuleType) -> None:
    recorded = json.loads((VECTORS / "watchlist_routes.json").read_text("utf-8"))
    assert len(replayed.ROUTES) == len(recorded) == 60
    for now, then in zip(replayed.ROUTES, recorded, strict=True):
        assert now == then, (then["method"], then["path"], then["note"])
