"""The published set of rule and charge tables, and its number."""

from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path

import pytest
import yaml

_ROOT = Path(__file__).resolve().parents[2]
_SPEC = importlib.util.spec_from_file_location("rule_files", _ROOT / "scripts" / "rule_files.py")
assert _SPEC and _SPEC.loader
rule_files = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(rule_files)


@pytest.fixture
def folder(tmp_path: Path) -> Path:
    """A copy of the tables."""
    return Path(shutil.copytree(rule_files.TABLES, tmp_path / "orders"))


def test_the_tables_have_their_number() -> None:
    """Fails when a table was changed without ``scripts/rule_files.py --number``."""
    pack = json.loads(rule_files.pack(rule_files.TABLES))
    assert pack["number"] >= 1
    for name, text in pack["files"].items():
        assert text == (rule_files.TABLES / name).read_text(encoding="utf-8")


def test_a_changed_table_needs_the_next_number(folder: Path) -> None:
    before = rule_files.current(folder)["number"]
    assert not rule_files.renumber(folder)
    (folder / "lot_sizes.json").write_text("{}", encoding="utf-8")
    with pytest.raises(ValueError, match="--number"):
        rule_files.pack(folder)
    assert rule_files.renumber(folder)
    assert json.loads(rule_files.pack(folder))["number"] == before + 1


def test_the_rust_reads_every_table_that_is_published() -> None:
    source = (_ROOT / "crates/core/src/orders/rule_files.rs").read_text(encoding="utf-8")
    for name in rule_files.tables(rule_files.TABLES):
        assert f'"{name}"' in source


@pytest.mark.parametrize(
    ("workflow", "paths", "module"),
    [
        ("rule-files.yml", "crates/core/data/orders/**", "rules.rs"),
        ("safety-notices.yml", "crates/update/data/safety-notices.json", "notices.rs"),
    ],
)
def test_only_main_publishes_and_nothing_else_can_sign(workflow: str, paths: str, module: str) -> None:
    """The app trusts these file names on this branch, and no other."""
    name = f".github/workflows/{workflow}"
    triggers = yaml.safe_load((_ROOT / name).read_text(encoding="utf-8"))[True]
    assert triggers == {"push": {"branches": ["main"], "paths": [paths, name]}}
    source = _ROOT / "crates/update/src"
    assert f'"{name}"' in (source / module).read_text(encoding="utf-8")
    assert '"refs/heads/main"' in (source / "published.rs").read_text(encoding="utf-8")

