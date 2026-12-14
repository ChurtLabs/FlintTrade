"""Guard flinttrade-store's sample workspace fixtures against Python schema drift.

``crates/store/schemas/catalogue.json`` names every database file a workspace
holds with its exact schema, and ``crates/store/tests/fixtures/workspace/``
holds a sample workspace; ``scripts/record_store_fixtures/workspace.py``
records both, and the Rust store reads both. This
test builds the same workspace with today's Python stores in a scratch
directory and checks every file's schema (and SQLite ``user_version``) still
equals the catalogue, so a Python schema change fails here until the fixtures
are recorded again:

    uv run python scripts/record_store_fixtures/workspace.py
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import pytest

_REPO_ROOT = Path(__file__).resolve().parents[4]
_RECORDER = _REPO_ROOT / "scripts" / "record_store_fixtures"
_CATALOGUE = _REPO_ROOT / "crates" / "store" / "schemas" / "catalogue.json"
_ROWS = _REPO_ROOT / "crates" / "store" / "tests" / "fixtures" / "workspace" / "rows.json"

if str(_RECORDER) not in sys.path:
    sys.path.insert(0, str(_RECORDER))

import workspace as recorder  # noqa: E402

pytestmark = pytest.mark.integration

_RECORDED = {entry["path"]: entry for entry in json.loads(_CATALOGUE.read_text())["files"]}
_SAMPLE_TABLES = {path: sorted(tables) for path, tables in json.loads(_ROWS.read_text()).items()}
_SCHEMA_KEYS = (
    "sample",
    "engine",
    "owner",
    "opener",
    "pragmas",
    "markers",
    "user_version",
    "schema",
    "sequences",
    "indexes",
)


@pytest.fixture(scope="module")
def built(tmp_path_factory: pytest.TempPathFactory) -> dict[str, dict[str, Any]]:
    workspace = tmp_path_factory.mktemp("store-catalogue") / "workspace"
    stores = recorder.build_workspace(workspace)
    return {entry["path"]: entry for entry in recorder.describe(workspace, stores)["files"]}


def test_same_database_files(built: dict[str, dict[str, Any]]) -> None:
    assert sorted(built) == sorted(_RECORDED)


@pytest.mark.parametrize("path", sorted(_RECORDED))
def test_schema_matches_catalogue(built: dict[str, dict[str, Any]], path: str) -> None:
    current, recorded = built.get(path), _RECORDED[path]
    assert current is not None, f"{path} is no longer created"
    for key in _SCHEMA_KEYS:
        assert current.get(key) == recorded.get(key), f"{path}: {key} differs from catalogue.json"
    assert sorted(current["tables"]) == _SAMPLE_TABLES[recorded["sample"]], f"{path}: table set differs"
