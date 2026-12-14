"""The terminal's freeze tables must equal the Rust core's, which the order path enforces."""

import re
from pathlib import Path

import flinttrade_native._native as native
import pytest

from flinttrade_engine import qty_freeze

_GUARDS = Path(__file__).resolve().parents[4] / "packages/apps/terminal/src/lib/orderGuards.ts"


def _terminal_table(name: str) -> dict[str, int]:
    body = re.search(rf"export const {name}[^=]*= \{{(.*?)\}};", _GUARDS.read_text(), re.S)
    assert body, name
    return {key: int(value) for key, value in re.findall(r"(\w+): ([\d_]+),", body.group(1))}


@pytest.mark.unit
@pytest.mark.parametrize(
    ("terminal", "engine"),
    [
        ("NSE_INDEX_FREEZE_QUANTITY", "nse_index"),
        ("BSE_OPTION_FREEZE_QUANTITY", "bse_index_options"),
        ("BSE_FUTURE_FREEZE_QUANTITY", "bse_index_futures"),
    ],
)
def test_terminal_freeze_table_matches_the_engine(terminal: str, engine: str) -> None:
    assert _terminal_table(terminal) == native.freeze_tables()[engine]


@pytest.mark.unit
def test_terminal_over_max_refusal_copy_matches_the_engine() -> None:
    copy = re.search(r'export const OVER_MAX_REFUSAL = "([^"]+)";', _GUARDS.read_text())
    assert copy and copy.group(1) == qty_freeze.OVER_MAX_REFUSAL
