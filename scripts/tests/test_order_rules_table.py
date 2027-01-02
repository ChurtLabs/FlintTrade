"""The table in docs/BROKER_AND_EXCHANGE_RULES.md is the one the app applies."""

from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import order_rules_table  # noqa: E402


def test_the_docs_hold_the_current_table() -> None:
    assert order_rules_table.main(["--check", str(ROOT / "docs/BROKER_AND_EXCHANGE_RULES.md")]) == 0


def test_an_old_table_is_refused(tmp_path: Path) -> None:
    page = tmp_path / "page.md"
    page.write_text(order_rules_table.rules_markdown().replace("Blocks", "Warns", 1), encoding="utf-8")
    assert order_rules_table.main(["--check", str(page)]) == 1
