"""Kotak Neo's account reads in Rust answer as the golden vectors say.

``crates/core/tests/vectors/brokers/kotakneo_reads.json`` holds, for every
case, the Neo record as ``flinttrade_native.tagged`` JSON and what the
gateway's Python read answered before the cut-over (``python``). This test
replays every case twice:

- through ``flinttrade_native.kotakneo_read``, which must give the same
  values in the same key order;
- through the gateway's functions, rebuilt from real Python objects, which
  must give the Python answer exactly (types, key order, the very objects
  passed through, and the error raised).

A case that names a Known-failures register row compares with its
``expected`` answer instead.
"""

from __future__ import annotations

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
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "kotakneo_reads.json"
REGISTER = (ROOT / "docs" / "RUST.md").read_text("utf-8")
DATA = json.loads(VECTORS.read_text("utf-8"))
CASES = DATA["cases"]
IDS = [f"{case['kind']}-{index}-{case['note']}" for index, case in enumerate(CASES)]
INVALID = {"error": "broker_read_response_invalid"}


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
        "value_error": ValueError,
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
    raise AssertionError(f"unknown tag {tag!r}")


def _same(left: Any, right: Any) -> bool:
    """Equal values of the same exact types and key order, -0.0 apart from 0.0, nan equal to nan."""
    if left is right:
        return True
    if type(left) is not type(right):
        return False
    if type(left) is float:
        if math.isnan(left) or math.isnan(right):
            return math.isnan(left) and math.isnan(right)
        return left == right and math.copysign(1, left) == math.copysign(1, right)
    if type(left) is dict:
        return list(left) == list(right) and all(_same(left[key], right[key]) for key in left)
    if type(left) is list:
        return len(left) == len(right) and all(_same(a, b) for a, b in zip(left, right, strict=True))
    return bool(left == right)


def _want(case: dict[str, Any], memo: dict[int, Any]) -> Any:
    return _rebuild(case["expected" if "register" in case else "python"], memo)


def _native(kind: str, record: Any, memo: dict[int, Any]) -> Any:
    try:
        answer = flinttrade_native.kotakneo_read(kind, json.dumps(record))
    except ValueError as error:
        assert error.args[1] == "{}"
        return {"error": error.args[0]}
    return _rebuild(json.loads(answer), memo)


def _gateway(kind: str, record: Any) -> Any:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import kotakneo_mapping as M

    try:
        if kind == "trade":
            row, evidence, account = record
            return M.from_kotak_trade(row, order_evidence=evidence, expected_account_id=account)
        read = {
            "order": M.from_kotak_order,
            "order_history": M.order_history_rows,
            "position": M.from_kotak_position,
            "holding": M.from_kotak_holding,
            "margin": M.from_kotak_margin,
        }[kind]
        return read(record)
    except BrokerReadResponseInvalid:
        return dict(INVALID)


def test_vectors_cover_every_read() -> None:
    assert DATA["counts"] == {kind: sum(case["kind"] == kind for case in CASES) for kind in DATA["counts"]}
    assert set(DATA["counts"]) == {"order", "order_history", "trade", "position", "holding", "margin"}
    assert all(count >= 60 for count in DATA["counts"].values())
    assert len(CASES) >= 300
    for case in CASES:
        if "register" in case:
            assert f"`{case['register']}`" in REGISTER


@pytest.mark.parametrize("case", CASES, ids=IDS)
def test_native_read_gives_the_python_answer(case: dict[str, Any]) -> None:
    memo: dict[int, Any] = {}
    got = _native(case["kind"], case["input"], memo)
    want = _want(case, memo)
    assert _same(got, want), f"{got!r} != {want!r}"


@pytest.mark.parametrize("case", CASES, ids=IDS)
def test_gateway_read_gives_the_python_answer(case: dict[str, Any]) -> None:
    memo: dict[int, Any] = {}
    record = _rebuild(case["input"], memo)
    want = _want(case, memo)
    got = _gateway(case["kind"], record)
    assert _same(got, want), f"{got!r} != {want!r}"


def test_passed_through_objects_are_the_same_objects() -> None:
    from flinttrade_gateway.brokers import kotakneo_mapping as M

    huge = 10**5000
    order = {
        "nOrdNo": "250114000012345",
        "ordSt": "open",
        "trdSym": "TCS-EQ",
        "exSeg": "nse_cm",
        "trnsTp": "B",
        "prcTp": "L",
        "prod": "CNC",
        "boeSec": huge,
        "uSec": {"b": [1, 2.5], "a": None},
    }
    answer = M.from_kotak_order(order)
    assert answer["broker_fields"]["boeSec"] is huge
    assert answer["broker_fields"]["uSec"] == order["uSec"]
    assert list(answer["broker_fields"]["uSec"]) == ["b", "a"]
    assert list(answer)[:9] == [
        "orderid",
        "status",
        "symbol",
        "exchange",
        "action",
        "pricetype",
        "product",
        "broker_product",
        "attempt_state",
    ]


def test_order_variety_follows_python_key_order() -> None:
    from flinttrade_gateway.brokers import kotakneo_mapping as M

    base = {
        "nOrdNo": "1",
        "ordSt": "open",
        "trdSym": "TCS-EQ",
        "exSeg": "nse_cm",
        "trnsTp": "S",
        "prcTp": "MKT",
        "ordGenTp": "AMO",
    }
    bracket = M.from_kotak_order({**base, "prod": "BO"})
    regular = M.from_kotak_order({**base, "prod": "NRML"})
    assert list(bracket).index("variety") < list(bracket).index("amo")
    assert list(regular).index("variety") > list(regular).index("amo")
    assert (bracket["variety"], regular["variety"], regular["amo"]) == ("bracket", "amo", True)


def test_order_history_rows_answers_the_rows() -> None:
    from flinttrade_gateway.brokers import kotakneo_mapping as M

    rows = [{"nOrdNo": "1", "ordSt": "open"}, {"nOrdNo": "1", "ordSt": "put order req received"}]
    assert M.order_history_rows({"data": {"stat": "Ok", "stCode": 200, "data": rows}}) == rows
    assert M.order_history_rows({"stat": "Ok", "data": rows}) == rows


def test_gateway_errors_are_the_python_exceptions() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import kotakneo_mapping as M

    with pytest.raises(BrokerReadResponseInvalid):
        M.from_kotak_order([])
    with pytest.raises(BrokerReadResponseInvalid):
        M.order_history_rows({"data": {"stat": "Not_Ok", "stCode": 500, "data": []}})
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_kotak_trade({}, order_evidence=None, expected_account_id=None)
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_kotak_margin({"data": {"stat": "Ok", "stCode": True}})
    with pytest.raises(ValueError, match="unknown Kotak Neo read"):
        flinttrade_native.kotakneo_read("funds", "{}")
    with pytest.raises(ValueError) as refused:
        flinttrade_native.kotakneo_read("order", "not json")
    assert refused.value.args == ("broker_read_response_invalid", "{}")
