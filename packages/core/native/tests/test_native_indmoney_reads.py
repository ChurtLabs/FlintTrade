"""INDmoney's account reads in Rust answer as the golden vectors say.

``crates/core/tests/vectors/brokers/indmoney_reads.json`` holds, for every
case, the INDstocks record as ``flinttrade_native.tagged`` JSON and what the
gateway's Python read answered before the cut-over (``python``). This test
replays every case twice:

- through ``flinttrade_native.indmoney_read``, which must give the same values
  in the same key order;
- through the gateway's functions, rebuilt from real Python objects, which
  must give the Python answer exactly (types, key order, the very objects
  passed through, and the error raised).

An order fill's input is ``[row, order_id]`` and a position's
``[row, product]``.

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
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "indmoney_reads.json"
REGISTER = (ROOT / "docs" / "RUST.md").read_text("utf-8")
DATA = json.loads(VECTORS.read_text("utf-8"))
CASES = DATA["cases"]
IDS = [f"{case['kind']}-{index}-{case['note']}" for index, case in enumerate(CASES)]
INVALID = {"error": "broker_read_response_invalid"}
READS = ("order", "trade", "order_fill", "tradebook_row", "position", "holding", "funds", "margin")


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
        answer = flinttrade_native.indmoney_read(kind, json.dumps(record))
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
    from flinttrade_gateway.brokers import indmoney_mapping as M
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    read = {
        "order": M.from_indmoney_order,
        "trade": M.from_indmoney_trade,
        "order_fill": lambda pair: M.from_indmoney_order_fill(pair[0], order_id=pair[1]),
        "tradebook_row": M.from_indmoney_tradebook_row,
        "position": lambda pair: M.from_indmoney_position(pair[0], product=pair[1]),
        "holding": M.from_indmoney_holding,
        "funds": M.from_indmoney_funds,
        "margin": M.from_indmoney_margin,
    }[kind]
    try:
        return read(record)
    except BrokerReadResponseInvalid:
        return dict(INVALID)
    except BrokerValueRefused as exc:
        return {"error": exc.code, "value": exc.value}
    except M.IndMoneyMappingError as exc:
        assert str(exc).startswith("IndMoney API error: ")
        return {"error": "api_error"}
    except decimal.Overflow:
        return {"error": "decimal_overflow"}
    except OverflowError:
        return {"error": "float_overflow"}
    except UnicodeEncodeError:
        return {"error": "utf8_text"}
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


def test_funds_keep_the_payload_and_round_half_even() -> None:
    from flinttrade_gateway.brokers import indmoney_mapping as M

    data = {"sod_balance": 100.125, "withdrawal_balance": 0, "available_balance": {"cnc": 1}}
    funds = M.from_indmoney_funds({"status": "success", "data": data})
    assert funds == {
        "available_balance": "0.0",
        "used_margin": "100.12",
        "total_balance": "100.125",
        "extra": data,
    }
    assert list(funds) == ["available_balance", "used_margin", "total_balance", "extra"]
    nan = float("nan")
    assert M.from_indmoney_funds({"data": {"sod_balance": nan}})["extra"]["sod_balance"] is nan
    charges = {"stt": [1, Decimal("2.5")]}
    margin = M.from_indmoney_margin({"data": {"total_margin": 10**30, "charges": charges}})
    assert margin["required_margin"] == margin["total_margin"] == str(10**30)
    assert margin["charges"] == charges
    assert margin["charges"]["stt"][1] is charges["stt"][1]


def test_order_follows_python_key_order() -> None:
    from flinttrade_gateway.brokers import indmoney_mapping as M

    order = M.from_indmoney_order(
        {
            "id": "GTT-1",
            "status": "O-PENDING",
            "name": "RELIANCE",
            "exchange": "NSE",
            "segment": "DERIVATIVE",
            "txn_type": "BUY",
            "order_type": "LIMIT",
            "product": "MARGIN",
            "requested_qty": "10",
            "traded_qty": 4,
            "security_id": "2885",
            "requested_price": 1.5,
        }
    )
    assert list(order) == [
        "orderid",
        "status",
        "symbol",
        "exchange",
        "action",
        "pricetype",
        "product",
        "attempt_state",
        "quantity",
        "filled_quantity",
        "instrument_id",
        "security_id",
        "price",
    ]
    assert (order["exchange"], order["product"], order["attempt_state"]) == ("NFO", "NRML", "UNKNOWN")
    assert (order["quantity"], order["filled_quantity"], order["price"]) == ("10", "4", "1.5")


def test_an_order_fill_is_bound_to_its_order() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import indmoney_mapping as M

    row = {"order_id": "EQ-1", "fill_id": "12", "exch_order_id": "X1", "trade_date": "2026-06-12 09:15:01"}
    fill = M.from_indmoney_order_fill(row, order_id="EQ-1")
    assert fill["orderid"] == "EQ-1" and fill["fill_id"] == 12 and type(fill["fill_id"]) is int
    assert M.from_indmoney_tradebook_row(row)["orderid"] == "EQ-1"
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_indmoney_order_fill(row, order_id="EQ-2")


def test_gateway_errors_are_the_python_exceptions() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import indmoney_mapping as M
    from flinttrade_gateway.brokers._native_map import BrokerValueRefused

    with pytest.raises(BrokerReadResponseInvalid):
        M.from_indmoney_order([])
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_indmoney_position(
            {"trading_symbol": "X", "exchange_segment": "NSE_EQ", "net_quantity": 1}, product="MTF"
        )
    with pytest.raises(BrokerValueRefused) as refused:
        M.from_indmoney_trade({"order_id": "EQ-1", "product_type": "MTF"})
    assert (refused.value.code, refused.value.broker, refused.value.value) == ("unknown_product", "indmoney", "MTF")
    with pytest.raises(M.IndMoneyMappingError, match="IndMoney API error: Invalid token"):
        M.from_indmoney_funds({"status": "ERROR", "message": "Invalid token"})
    envelope = {"status": "error", "message": ""}
    with pytest.raises(M.IndMoneyMappingError) as api_error:
        M.from_indmoney_margin(envelope)
    assert str(api_error.value) == f"IndMoney API error: {envelope}"
    with pytest.raises(UnicodeEncodeError):
        M.from_indmoney_holding({"trading_symbol": "A\udc80", "exchange_segment": "NSE_EQ", "quantity": 1})
    with pytest.raises(ValueError, match="integer string conversion"):
        M.from_indmoney_holding({"trading_symbol": "A", "exchange_segment": "NSE_EQ", "quantity": 10**5000})
    with pytest.raises(ValueError, match="unknown INDmoney read"):
        flinttrade_native.indmoney_read("quote", "{}")
    with pytest.raises(ValueError) as invalid:
        flinttrade_native.indmoney_read("order", "not json")
    assert invalid.value.args == ("broker_read_response_invalid", "{}")
