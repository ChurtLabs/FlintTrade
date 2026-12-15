"""Delta Exchange's account reads in Rust answer as the golden vectors say.

``crates/core/tests/vectors/brokers/delta_reads.json`` holds, for every
case, the Delta record as ``flinttrade_native.tagged`` JSON and what the
gateway's Python read answered before the cut-over (``python``). This test
replays every case twice:

- through ``flinttrade_native.delta_read``, which must give the same values
  in the same key order;
- through the gateway's functions, rebuilt from real Python objects, which
  must give the Python answer exactly (types, key order, the very objects
  passed through, and the error raised).

The Python reads deep-copied the row into ``native``; the Rust reads answer
new dicts and lists too, so only objects foreign to the tagged JSON (which
JSON answers never hold) stay shared, as the register row says.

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
from types import MappingProxyType
from typing import Any

import flinttrade_native
import pytest
from flinttrade_native import tagged

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "delta_reads.json"
REGISTER = (ROOT / "docs" / "RUST.md").read_text("utf-8")
DATA = json.loads(VECTORS.read_text("utf-8"))
CASES = DATA["cases"]
IDS = [f"{case['kind']}-{index}-{case['note']}" for index, case in enumerate(CASES)]
INVALID = {"error": "broker_read_response_invalid"}
READS = ("order", "position", "fill", "funds")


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
        "mapping_proxy": MappingProxyType,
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
        answer = flinttrade_native.delta_read(kind, json.dumps(record))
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
    from flinttrade_gateway.brokers import delta_mapping as M
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    read = {
        "order": M.from_order,
        "position": M.from_position,
        "fill": M.from_fill,
        "funds": M.funds_from_wallets,
    }[kind]
    try:
        return read(record)
    except BrokerReadResponseInvalid:
        return dict(INVALID)
    except BrokerValueRefused as exc:
        return {"error": exc.code, "value": exc.value}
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


def test_native_evidence_is_detached() -> None:
    from flinttrade_gateway.brokers import delta_mapping as M

    meta = {"b": [1, {"c": None}], "a": 2.5}
    row = {"id": 7, "size": "3", "unfilled_size": 0, "state": "closed", "meta_data": meta, "big": 10**5000}
    order = M.from_order(row)
    assert order["native"] == row
    assert order["native"] is not row
    assert order["native"]["meta_data"] is not meta
    assert order["native"]["meta_data"]["b"] is not meta["b"]
    assert list(order["native"]["meta_data"]) == ["b", "a"]
    assert order["native"]["big"] is row["big"]
    assert (order["status"], order["attempt_state"], order["filled_quantity"]) == ("COMPLETE", "FILLED", "3")


def test_order_follows_python_key_order() -> None:
    from flinttrade_gateway.brokers import delta_mapping as M

    order = M.from_order(
        {
            "id": 1,
            "side": "sell",
            "size": 10,
            "unfilled_size": "4",
            "state": "open",
            "order_type": "market_order",
            "stop_order_type": "stop_loss_order",
            "stop_price": 64000,
            "limit_price": "",
            "average_fill_price": None,
        }
    )
    assert list(order) == [
        "orderid",
        "symbol",
        "exchange",
        "product",
        "action",
        "price_type",
        "status",
        "product_id",
        "raw_status",
        "quantity_unit",
        "native",
        "quantity",
        "remaining_quantity",
        "filled_quantity",
        "attempt_state",
        "trigger_price",
    ]
    assert (order["action"], order["price_type"], order["trigger_price"]) == ("SELL", "SL-M", "64000")


def test_funds_pick_the_first_quote_wallet() -> None:
    from flinttrade_gateway.brokers import delta_mapping as M

    btc = {"asset_symbol": "BTC", "balance": "1"}
    inr = {"asset_symbol": "INR", "balance": "2", "available_balance": 0}
    usdt = {"asset_symbol": "USDT", "balance": "3"}
    funds = M.funds_from_wallets([btc, 5, inr, usdt])
    assert funds == {
        "available_balance": "0",
        "used_margin": "0",
        "total_balance": "3",
        "asset_symbol": "USDT",
        "wallets": [btc, inr, usdt],
    }
    assert M.funds_from_wallets([btc])["asset_symbol"] == "BTC"
    assert M.funds_from_wallets({"result": [btc]})["wallets"] == []


def test_gateway_errors_are_the_python_exceptions() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import delta_mapping as M
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    with pytest.raises(BrokerReadResponseInvalid):
        M.from_order([])
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_order({"size": 3, "unfilled_size": 4})
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_position({"size": "+1"})
    with pytest.raises(BrokerValueRefused) as refused:
        M.from_fill({"size": 1, "side": "long"})
    assert (refused.value.code, refused.value.broker, refused.value.value) == ("unknown_side", "deltaexchange", "long")
    with pytest.raises(ValueError, match="integer string conversion"):
        M.from_fill({"size": "9" * 4301})
    with pytest.raises(ValueError, match="integer string conversion"):
        M.from_position({"size": 10**5000})
    with pytest.raises(ValueError, match="unknown Delta read"):
        flinttrade_native.delta_read("ticker", "{}")
    with pytest.raises(ValueError) as invalid:
        flinttrade_native.delta_read("order", "not json")
    assert invalid.value.args == ("broker_read_response_invalid", "{}")
