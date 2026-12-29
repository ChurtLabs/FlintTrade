"""Tests for the weekly check of the pages the order rules and charges come from.

A page that cannot be read says nothing about our figures, so it is listed as
not checked and never reported as a change. Every test is offline.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from datetime import date
from pathlib import Path
from types import ModuleType

import pytest

_ROOT = Path(__file__).resolve().parents[1]
_SCRIPT = _ROOT / "scripts" / "check-rule-sources.py"
_SOURCES = _ROOT / "scripts" / "rule_sources.json"
_TODAY = date(2027, 1, 10)

pytestmark = pytest.mark.unit


@pytest.fixture(scope="module")
def check() -> ModuleType:
    spec = importlib.util.spec_from_file_location("check_rule_sources", _SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _source(**changes: object) -> dict[str, object]:
    return {
        "url": "https://broker.example/pricing",
        "used_for": "Example broker's prices",
        "figures": ["0.03%", "₹20"],
        "read_on": "2026-12-29",
        **changes,
    }


def test_a_page_with_every_figure_needs_nothing(check: ModuleType) -> None:
    page = "<p>Intraday <b>0.03</b> % or &#8377;20 an order</p>"
    result = check.check([_source()], lambda _url: page, _TODAY)
    assert result.findings == []
    assert result.unread == []


def test_a_figure_that_is_gone_is_reported_with_its_page(check: ModuleType) -> None:
    result = check.check([_source()], lambda _url: "<p>Intraday 0.05% or ₹20</p>", _TODAY)
    [finding] = result.findings
    assert "0.03%" in finding
    assert "₹20" not in finding
    assert "https://broker.example/pricing" in finding


def test_a_figure_inside_a_longer_number_does_not_count(check: ModuleType) -> None:
    result = check.check([_source(figures=["₹20"])], lambda _url: "<p>₹200, ₹20.5</p>", _TODAY)
    assert len(result.findings) == 1
    result = check.check([_source(figures=["0.03%"])], lambda _url: "<p>10.03%</p>", _TODAY)
    assert len(result.findings) == 1


def test_a_figure_after_a_full_stop_or_in_the_next_cell_counts(check: ModuleType) -> None:
    page = "<p>Sold the same day. 0.03% applies.</p><td>1</td><td>0.03%</td><td>₹ 20</td><td>5</td>"
    assert check.check([_source()], lambda _url: page, _TODAY).findings == []


def test_a_page_that_cannot_be_read_is_not_a_change(check: ModuleType) -> None:
    def refuse(_url: str) -> str:
        raise OSError("refused")

    result = check.check([_source()], refuse, _TODAY)
    assert result.findings == []
    assert result.unread == ["https://broker.example/pricing (refused)"]


def test_a_page_no_person_has_read_for_120_days_is_reported(check: ModuleType) -> None:
    page = "0.03% ₹20"
    assert check.check([_source()], lambda _url: page, date(2027, 4, 28)).findings == []
    [finding] = check.check([_source()], lambda _url: page, date(2027, 4, 29)).findings
    assert "29 December 2026" in finding


def test_a_page_read_only_by_people_is_not_opened(check: ModuleType) -> None:
    def never(_url: str) -> str:
        raise AssertionError("opened")

    assert check.check([_source(figures=[])], never, _TODAY).unread == []


def test_every_page_the_broker_prices_come_from_is_listed() -> None:
    listed = {row["url"]: row for row in json.loads(_SOURCES.read_text(encoding="utf-8"))["sources"]}
    table = json.loads((_ROOT / "crates/core/data/orders/broker_charges.json").read_text(encoding="utf-8"))
    used = {row["source"] for row in [*table["brokerage"], *table["extras"]]}
    assert used <= set(listed)
    for row in listed.values():
        assert set(row) == {"url", "used_for", "figures", "read_on"}
        date.fromisoformat(row["read_on"])
