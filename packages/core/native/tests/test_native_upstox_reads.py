"""Upstox's account reads in Rust answer as the golden vectors say.

``crates/core/tests/vectors/brokers/upstox_reads.json`` holds, for every
case, the Upstox record as ``flinttrade_native.tagged`` JSON and what the
gateway's Python read answered before the cut-over (``python``). This test
replays every case twice:

- through ``flinttrade_native.upstox_read``, which must give the same values
  in the same key order;
- through the gateway's functions, rebuilt from real Python objects, which
  must give the Python answer exactly (types, key order, the very objects
  passed through, and the error raised).

A case that names a Known-failures register row compares with its
``expected`` answer instead.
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
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "upstox_reads.json"
REGISTER = (ROOT / "docs" / "RUST.md").read_text("utf-8")
DATA = json.loads(VECTORS.read_text("utf-8"))
CASES = DATA["cases"]
IDS = [f"{case['kind']}-{index}-{case['note']}" for index, case in enumerate(CASES)]
INVALID = {"error": "broker_read_response_invalid"}
READS = ("order", "position", "holding", "trade", "margin", "funds", "trade_history")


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
        answer = flinttrade_native.upstox_read(kind, json.dumps(record))
    except ValueError as error:
        code, detail = error.args
        out = {"error": code}
        value = json.loads(detail).get("value")
        if value is not None:
            out["value"] = value
        return out
    return _rebuild(json.loads(answer), memo)


def _gateway(kind: str, record: Any) -> Any:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import upstox_mapping as M
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    read = {
        "order": M.from_upstox_order,
        "position": M.from_upstox_position,
        "holding": M.from_upstox_holding,
        "trade": M.from_upstox_trade,
        "margin": M.from_upstox_margin,
        "funds": M.from_upstox_funds,
        "trade_history": M.from_upstox_trade_history,
    }[kind]
    try:
        return read(record)
    except BrokerReadResponseInvalid:
        return dict(INVALID)
    except BrokerValueRefused as exc:
        return {"error": exc.code, "value": exc.value}
    except decimal.Overflow:
        return {"error": "decimal_overflow"}
    except OverflowError:
        return {"error": "float_overflow"}
    except ValueError as exc:
        assert "integer string conversion" in str(exc)
        return {"error": "int_text_limit"}


def test_vectors_cover_every_read() -> None:
    assert DATA["counts"] == {kind: sum(case["kind"] == kind for case in CASES) for kind in DATA["counts"]}
    assert set(DATA["counts"]) == set(READS)
    assert all(count >= 60 for count in DATA["counts"].values())
    assert len(CASES) >= 1000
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
    from flinttrade_gateway.brokers import upstox_mapping as M

    huge = 10**5000
    multiplier = {"b": [1, 2.5], "a": None}
    position = {"quantity": "1", "exchange": "NSE", "multiplier": multiplier, "close_price": 5, "fx_rate": huge}
    answer = M.from_upstox_position(position)
    assert answer["fx_rate"] is huge
    assert answer["multiplier"] == multiplier
    assert list(answer["multiplier"]) == ["b", "a"]
    nan = float("nan")
    funds = {"data": {"equity": {"available_margin": 1, "used_margin": nan}}}
    extra = M.from_upstox_funds(funds)["extra"]
    assert extra["equity"]["used_margin"] is nan
    assert list(extra["equity"]) == ["available_margin", "used_margin"]
    margin = {"data": {"required_margin": [1, Decimal("2.5")]}}
    assert M.from_upstox_margin(margin) == {
        "required_margin": "[1, Decimal('2.5')]",
        "final_margin": "0",
        "available_balance": "0",
        "extra": margin["data"],
    }


def test_order_follows_python_key_order() -> None:
    from flinttrade_gateway.brokers import upstox_mapping as M

    order = M.from_upstox_order(
        {"quantity": 10, "filled_quantity": 4, "instrument_token": "NSE_FO|1", "product": "D", "price": "1.5"}
    )
    assert list(order) == [
        "orderid",
        "status",
        "symbol",
        "exchange",
        "segment",
        "instrument_token",
        "tag",
        "action",
        "pricetype",
        "product",
        "pending_quantity",
        "instrument_id",
        "quantity",
        "filled_quantity",
        "price",
    ]
    assert (order["exchange"], order["product"], order["pending_quantity"]) == ("NFO", "NRML", "6")


def test_gateway_errors_are_the_python_exceptions() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import upstox_mapping as M
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    with pytest.raises(BrokerReadResponseInvalid):
        M.from_upstox_order([])
    with pytest.raises(BrokerValueRefused) as refused:
        M.from_upstox_holding({"quantity": 1, "exchange": "NSE", "product": "X"})
    assert (refused.value.code, refused.value.broker, refused.value.value) == ("unknown_product", "upstox", "X")
    with pytest.raises(decimal.Overflow):
        M.from_upstox_position(
            {"quantity": "1", "overnight_quantity": "9e999999", "day_buy_quantity": "9e999999", "day_sell_quantity": 0}
        )
    with pytest.raises(ValueError, match="integer string conversion"):
        M.from_upstox_order({"quantity": "1e4400", "filled_quantity": 0})
    with pytest.raises(ValueError, match="integer string conversion"):
        M.from_upstox_margin({"required_margin": 10**5000})
    with pytest.raises(OverflowError):
        M.from_upstox_funds({"equity": {"available_margin": 10**400}})
    with pytest.raises(ValueError, match="unknown Upstox read"):
        flinttrade_native.upstox_read("quote", "{}")
    with pytest.raises(ValueError) as invalid:
        flinttrade_native.upstox_read("order", "not json")
    assert invalid.value.args == ("broker_read_response_invalid", "{}")
