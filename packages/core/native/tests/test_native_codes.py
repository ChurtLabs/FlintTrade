"""The Rust core's codes are the ones the Python models and the API use."""

from pathlib import Path

import flinttrade_native
import pytest
from flinttrade_core.models import Action, Exchange, OptionType, PriceType, Product

pytestmark = pytest.mark.unit


def _codes() -> dict[str, list[str]]:
    return dict(flinttrade_native.codes())


def test_codes_match_the_python_models_exactly() -> None:
    codes = _codes()
    assert codes["exchange"] == [member.value for member in Exchange]
    assert codes["side"] == [member.value for member in Action]
    assert codes["order_type"] == [member.value for member in PriceType]
    assert codes["product"] == [member.value for member in Product]
    assert codes["option_kind"] == [member.value for member in OptionType]


def test_quote_only_segments() -> None:
    quote_only = {code for code in _codes()["exchange"] if flinttrade_native.exchange_is_quote_only(code)}
    assert quote_only == {"NSE_INDEX", "BSE_INDEX", "MCX_INDEX", "GLOBAL_INDEX"}


def test_opposite_side() -> None:
    assert flinttrade_native.opposite_side("BUY") == "SELL"
    assert flinttrade_native.opposite_side("SELL") == "BUY"


@pytest.mark.parametrize("bad", ["buy", "", "SLM", "NSE "])
def test_unknown_codes_raise_value_error(bad: str) -> None:
    with pytest.raises(ValueError, match="unknown"):
        flinttrade_native.opposite_side(bad)
    with pytest.raises(ValueError, match="unknown"):
        flinttrade_native.exchange_is_quote_only(bad)


def test_bindings_contain_no_hand_written_unsafe() -> None:
    # PyO3's macros expand to unsafe code, which is why crates/py may not
    # forbid it. Code written by hand there must still be safe.
    source = Path(__file__).resolve().parents[4] / "crates" / "py" / "src"
    for path in source.rglob("*.rs"):
        code = [line for line in path.read_text(encoding="utf-8").splitlines() if not line.lstrip().startswith("//")]
        assert not [line for line in code if "unsafe" in line], path
