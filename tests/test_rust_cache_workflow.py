"""The saved Rust builds only help when both workflows ask for the same key.

``rust-cache.yml`` compiles the dependencies on main and ``test.yml`` reads
them. The cache action builds its key from the shared name and every ``CARGO``
and ``RUST`` variable, so a variable set on one side only makes every lookup
miss, quietly.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import pytest
import yaml

_WORKFLOWS = Path(__file__).resolve().parents[1] / ".github" / "workflows"


def _load(name: str) -> dict[str, Any]:
    return yaml.safe_load((_WORKFLOWS / name).read_text(encoding="utf-8"))


def _key_inputs(workflow: dict[str, Any], job: str) -> tuple[dict[str, Any], dict[str, str]]:
    """Return a job's cache step inputs and the variables that enter its key."""
    steps = workflow["jobs"][job]["steps"]
    [cache] = [step for step in steps if str(step.get("uses", "")).startswith("Swatinem/rust-cache@")]
    variables = {**workflow.get("env", {}), **workflow["jobs"][job].get("env", {})}
    named = {k: str(v) for k, v in variables.items() if k.startswith(("CARGO", "RUST"))}
    return cache, named


@pytest.mark.parametrize(
    ("writer", "reader"),
    [
        ("workspace", "rust-workspace"),
        ("golden-contracts", "golden-contracts"),
        ("python-extensions", "python-invariants"),
        ("python-extensions", "python-shards"),
        ("python-extensions", "python-tests"),
    ],
)
def test_reader_and_writer_use_the_same_cache_key(writer: str, reader: str) -> None:
    saved, saved_variables = _key_inputs(_load("rust-cache.yml"), writer)
    read, read_variables = _key_inputs(_load("test.yml"), reader)
    assert saved["uses"] == read["uses"]
    assert saved["with"]["shared-key"] == read["with"]["shared-key"]
    assert saved["with"].get("cache-bin") == read["with"].get("cache-bin")
    assert saved_variables == read_variables


def test_cache_is_filled_on_main() -> None:
    triggers = _load("rust-cache.yml")[True]  # YAML reads the key ``on`` as true
    assert triggers["push"]["branches"] == ["main"]
