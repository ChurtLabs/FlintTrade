"""Dhan's account reads in Rust answer as the golden vectors say.

``crates/core/tests/vectors/brokers/dhan_reads.json`` holds, for every case,
the Dhan record as ``flinttrade_native.tagged`` JSON, what the gateway's
Python read answered before the cut-over (``python``) and what the Rust port
answers (``expected``). This test replays every case twice:

- through ``flinttrade_native.dhan_read``, which must give ``expected``;
- through the gateway's ``from_dhan_*`` functions, rebuilt from real Python
  objects, which must give the Python answer exactly (types, key order, the
  very objects passed through, and the error raised), or ``expected`` where
  the case names a Known-failures register row.

It also checks the tagged JSON form on its own.
"""

from __future__ import annotations

import decimal
import json
import math
from collections import OrderedDict
from decimal import Decimal
from enum import IntEnum
from pathlib import Path
from typing import Any

import flinttrade_native
import pytest
from flinttrade_native import tagged

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "dhan_reads.json"
REGISTER = (ROOT / "docs" / "RUST.md").read_text("utf-8")
DATA = json.loads(VECTORS.read_text("utf-8"))
CASES = DATA["cases"]
IDS = [f"{case['kind']}-{index}-{case['note']}" for index, case in enumerate(CASES)]


class Side(IntEnum):
    """The recorder's int subclass."""

    BUY = 1


class Text(str):
    """The recorder's str subclass."""

    __slots__ = ()


def _make(hint: dict[str, Any]) -> Any:
    name, arg = hint["make"], hint.get("arg")
    makers = {
        "float": float,
        "int": lambda text: int(text, 16),
        "str": lambda text: bytes.fromhex(text).decode("utf-16-be", "surrogatepass"),
        "decimal": Decimal,
        "tuple": tuple,
        "ordered_dict": OrderedDict,
        "int_enum": Side,
        "str_subclass": Text,
    }
    if name == "power_of_ten":
        return 10**arg
    if name == "nested_list":
        value: Any = []
        for _ in range(arg):
            value = [value]
        return value
    return makers[name](arg)


def _rebuild(node: Any, memo: dict[int, Any]) -> Any:
    """The Python value a vector's tagged JSON stands for."""
    if type(node) is list:
        return [_rebuild(item, memo) for item in node]
    if type(node) is not dict:
        return node
    if tagged.TAG not in node:
        return {tagged._unescape_key(key): _rebuild(item, memo) for key, item in node.items()}
    tag = node[tagged.TAG]
    if "id" in node:
        if node["id"] not in memo:
            memo[node["id"]] = _make(node["hint"])
        return memo[node["id"]]
    if tag == "float":
        return float(node["value"])
    if tag == "int":
        return int(node["value"])
    if tag == "dict":
        return {_rebuild(key, memo): _rebuild(item, memo) for key, item in node["items"]}
    if tag == "str_of":
        return str(_rebuild(node["value"], memo))
    raise AssertionError(f"unknown tag {tag!r}")


def _same(left: Any, right: Any, *, ordered: bool = True) -> bool:
    """Equal values of the same exact types, -0.0 apart from 0.0, nan equal to nan."""
    if left is right:
        return True
    if type(left) is not type(right):
        return False
    if type(left) is float:
        if math.isnan(left) or math.isnan(right):
            return math.isnan(left) and math.isnan(right)
        return left == right and math.copysign(1, left) == math.copysign(1, right)
    if type(left) is dict:
        if (list(left) != list(right)) if ordered else (set(left) != set(right)):
            return False
        return all(_same(left[key], right[key], ordered=ordered) for key in left)
    if type(left) is list:
        return len(left) == len(right) and all(_same(a, b, ordered=ordered) for a, b in zip(left, right, strict=True))
    return bool(left == right)


def _plain(node: Any) -> Any:
    """Tagged JSON with the Rust answer's ordered dicts as plain JSON objects."""
    if type(node) is list:
        return [_plain(item) for item in node]
    if type(node) is not dict:
        return node
    if node.get(tagged.TAG) == "dict" and all(type(key) is str for key, _ in node["items"]):
        return {key: _plain(item) for key, item in node["items"]}
    return {key: _plain(item) for key, item in node.items()}


def _native(kind: str, record: Any) -> Any:
    try:
        return _plain(json.loads(flinttrade_native.dhan_read(kind, json.dumps(record))))
    except ValueError as error:
        code, detail_text = error.args
        detail = json.loads(detail_text)
        if "value" in detail:
            return {"error": code, "value": detail["value"]}
        if code == "dhan_api_rejection":
            return {"error": code, "broker_code": detail["broker_code"], "broker_message": detail["broker_message"]}
        return {"error": code}


def _gateway(kind: str, record: Any) -> Any:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import dhan_mapping
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    read = {
        "order": dhan_mapping.from_dhan_order,
        "position": dhan_mapping.from_dhan_position,
        "holding": dhan_mapping.from_dhan_holding,
        "trade": dhan_mapping.from_dhan_trade,
        "funds": dhan_mapping.from_dhan_funds,
    }[kind]
    try:
        return read(record)
    except BrokerReadResponseInvalid:
        return {"error": "broker_read_response_invalid"}
    except BrokerValueRefused as error:
        assert error.broker == "dhan"
        return {"error": error.code, "value": error.value}
    except dhan_mapping.DhanApiRejection as error:
        return {
            "error": "dhan_api_rejection",
            "broker_code": error.broker_code,
            "broker_message": error.broker_message,
            "text": str(error),
        }
    except decimal.Overflow as error:
        assert error.args == ([decimal.Overflow],)
        return {"error": "decimal_overflow"}
    except ValueError as error:
        assert "integer string conversion" in str(error)
        return {"error": "int_text_limit"}


def test_vectors_cover_every_read() -> None:
    assert DATA["counts"] == {kind: sum(case["kind"] == kind for case in CASES) for kind in DATA["counts"]}
    assert set(DATA["counts"]) == {"order", "position", "holding", "trade", "funds"}
    assert len(CASES) >= 300
    for case in CASES:
        if "register" in case:
            assert f"`{case['register']}`" in REGISTER


@pytest.mark.parametrize("case", CASES, ids=IDS)
def test_native_read_gives_the_rust_answer(case: dict[str, Any]) -> None:
    assert _same(_native(case["kind"], case["input"]), case["expected"], ordered=False)


@pytest.mark.parametrize("case", CASES, ids=IDS)
def test_gateway_read_gives_the_python_answer(case: dict[str, Any]) -> None:
    memo: dict[int, Any] = {}
    record = _rebuild(case["input"], memo)
    want = _rebuild(case["expected" if "register" in case else "python"], memo)
    got = _gateway(case["kind"], record)
    if "register" in case and want.get("error") == "dhan_api_rejection":
        got.pop("text", None)
    # The recorder wrote a register case's ``expected`` in its own key order.
    assert _same(got, want, ordered="register" not in case), f"{got!r} != {want!r}"
    if type(got) is dict and "extra" in got and type(want.get("extra")) is not dict:
        assert got["extra"] is want["extra"]


def test_passed_through_objects_are_the_same_objects() -> None:
    from flinttrade_gateway.brokers import dhan_mapping

    rate = Decimal("83.1")
    close = ("a", 1)
    position = {
        "exchangeSegment": "NSE_EQ",
        "tradingSymbol": "TCS",
        "productType": "CNC",
        "netQty": 1,
        "rbiReferenceRate": rate,
        "closePrice": close,
        "multiplier": float("nan"),
    }
    answer = dhan_mapping.from_dhan_position(position)
    assert answer["fx_rate"] is rate
    assert answer["close_price"] is close
    assert answer["multiplier"] is position["multiplier"]
    assert list(answer)[:7] == ["symbol", "exchange", "product", "quantity", "multiplier", "fx_rate", "close_price"]


def test_trade_evidence_is_detached_and_in_python_order() -> None:
    from flinttrade_gateway.brokers import dhan_mapping

    nested = {"z": 1, "a": [1, 2]}
    trade = {
        "tradingSymbol": "TCS",
        "orderId": "1",
        "exchangeSegment": "NSE_EQ",
        "transactionType": "BUY",
        "productType": "CNC",
        "tradedQuantity": 1,
        "tradedPrice": 10,
        "isin": "INE467B01029",
        "exchangeTradeId": "9",
        "customSymbol": "Tata Consultancy",
        "instrument": "EQUITY",
        "drvExpiryDate": "",
        "multiplier": 1,
        "sebiTax": 0.01,
    }
    answer = dhan_mapping.from_dhan_trade(trade)
    fields = answer["broker_fields"]
    assert list(fields) == [
        "exchangeTradeId",
        "exchangeSegment",
        "productType",
        "drvExpiryDate",
        "sebiTax",
        "multiplier",
        "orderId",
        "tradingSymbol",
        "transactionType",
        "tradedQuantity",
        "tradedPrice",
        "customSymbol",
        "isin",
        "instrument",
    ]
    assert fields == {key: trade[key] for key in fields}
    funds = dhan_mapping.from_dhan_funds({"status": "success", "data": {"sodLimit": 5, "x": nested}})
    assert funds["extra"] == {"sodLimit": 5, "x": nested}
    assert list(funds["extra"]["x"]) == ["z", "a"]


def test_tagged_round_trips_python_values() -> None:
    surrogate = "a\ud800b"
    nan = float("nan")
    big = 10**30
    value = {
        "b": [1, 2.5, -0.0, True, None, big, -(10**25)],
        "a": {"z": nan, "y": float("-inf")},
        "$py": "real key",
        "$py$": "another",
        surrogate: surrogate,
        7: "int key",
        "foreign": (Decimal("1.5"), OrderedDict(a=1)),
    }
    text, objects = tagged.encode(value)
    back = tagged.decode(text, objects)
    assert list(back) == list(value)
    assert back["a"]["z"] is nan
    assert back["b"][5] == big
    assert math.copysign(1, back["b"][2]) == -1
    assert back[surrogate] is surrogate
    assert back["foreign"] is value["foreign"]
    assert back["$py"] == "real key"
    assert back["$py$"] == "another"


def test_tagged_marks_cycles_and_deep_nesting_as_foreign() -> None:
    loop: list[Any] = []
    loop.append(loop)
    deep: Any = []
    for _ in range(200):
        deep = [deep]
    assert json.loads(tagged.encode(loop)[0]) == [{tagged.TAG: "foreign", "id": 0}]
    text, objects = tagged.encode({"deep": deep, "loop": loop})
    back = tagged.decode(text, objects)
    assert back["loop"][0] is loop
    copied, original, levels = back["deep"], deep, 0
    while copied is not original:
        copied, original, levels = copied[0], original[0], levels + 1
    # The lists past serde_json's nesting limit cross as one foreign object.
    assert 100 < levels < 128


def test_tagged_never_calls_an_object_s_own_methods() -> None:
    class Hostile:
        def __eq__(self, other: object) -> bool:
            raise AssertionError("__eq__")

        def __hash__(self) -> int:
            raise AssertionError("__hash__")

        def __str__(self) -> str:
            raise AssertionError("__str__")

        def __iter__(self) -> Any:
            raise AssertionError("__iter__")

    class HostileDict(dict):
        def items(self) -> Any:
            raise AssertionError("items")

        def keys(self) -> Any:
            raise AssertionError("keys")

    hostile = Hostile()
    hostile_dict = HostileDict(a=1)
    text, objects = tagged.encode({"x": hostile, "y": hostile_dict})
    assert json.loads(text) == {"x": {tagged.TAG: "foreign", "id": 0}, "y": {tagged.TAG: "foreign", "id": 1}}
    back = tagged.decode(text, objects)
    assert back["x"] is hostile
    assert back["y"] is hostile_dict


def test_gateway_errors_are_the_python_exceptions() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import dhan_mapping
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    with pytest.raises(BrokerReadResponseInvalid):
        dhan_mapping.from_dhan_order([])
    with pytest.raises(BrokerValueRefused) as refused:
        dhan_mapping.from_dhan_order({"exchangeSegment": "IDX_I"})
    assert (refused.value.code, refused.value.broker, refused.value.value) == ("ambiguous_exchange", "dhan", "IDX_I")
    with pytest.raises(dhan_mapping.DhanApiRejection) as rejected:
        dhan_mapping.from_dhan_funds({"status": "failure", "remarks": {"error_code": "DH-901", "error_message": "x"}})
    assert (rejected.value.broker_code, rejected.value.broker_message) == ("DH-901", "x")
    assert str(rejected.value) == "Dhan API error: x"
    position = {
        "exchangeSegment": "NSE_EQ",
        "tradingSymbol": "TCS",
        "productType": "CNC",
        "netQty": 1,
        "realizedProfit": "9E+999999",
        "unrealizedProfit": "9E+999999",
    }
    with pytest.raises(decimal.Overflow):
        dhan_mapping.from_dhan_position(position)
    with pytest.raises(ValueError, match="integer string conversion"):
        dhan_mapping.from_dhan_funds({"availabelBalance": 10**5000})
