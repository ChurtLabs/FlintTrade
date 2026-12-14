"""Groww's account reads in Rust answer as the golden vectors say.

``crates/core/tests/vectors/brokers/groww_reads.json`` holds, for every
case, the Groww record as ``flinttrade_native.tagged`` JSON and what the
gateway's Python read answered before the cut-over (``python``). This test
replays every case twice:

- through ``flinttrade_native.groww_read``, which must give the same values
  in the same key order;
- through the gateway's functions, rebuilt from real Python objects, which
  must give the Python answer exactly (types, key order, the very objects
  passed through, and the error raised).

A case that names a Known-failures register row compares with its
``expected`` answer instead. A trade's input is ``[row, missing]``:
``missing`` is the gateway's own marker object, which a row without a trade
id answers as its ``tradeid``.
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
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "groww_reads.json"
REGISTER = (ROOT / "docs" / "RUST.md").read_text("utf-8")
DATA = json.loads(VECTORS.read_text("utf-8"))
CASES = DATA["cases"]
IDS = [f"{case['kind']}-{index}-{case['note']}" for index, case in enumerate(CASES)]
INVALID = {"error": "broker_read_response_invalid"}
READS = ("order", "trade", "position", "holding", "funds")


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
    if name == "missing":
        from flinttrade_gateway.brokers import groww_mapping as M

        return M._MISSING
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
        answer = flinttrade_native.groww_read(kind, json.dumps(record))
    except ValueError as error:
        return {"error": error.args[0]}
    return _rebuild(json.loads(answer), memo)


def _gateway(kind: str, record: Any) -> Any:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import groww_mapping as M

    read = {
        "order": M.from_order,
        "trade": lambda pair: M.from_trade(pair[0]),
        "position": M.from_position,
        "holding": M.from_holding,
        "funds": M.from_funds,
    }[kind]
    try:
        return read(record)
    except BrokerReadResponseInvalid:
        return dict(INVALID)
    except decimal.Overflow:
        return {"error": "decimal_overflow"}
    except OverflowError:
        return {"error": "float_overflow"}
    except AttributeError as exc:
        assert str(exc).endswith("object has no attribute 'get'")
        return {"error": "no_attribute"}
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


def test_passed_through_objects_are_the_same_objects() -> None:
    from flinttrade_gateway.brokers import groww_mapping as M

    huge = 10**5000
    holding = M.from_holding({"quantity": huge, "average_price": 1.5, "isin": "INE002A01018"})
    assert holding["quantity"] is huge
    assert list(holding) == ["quantity", "average_price", "isin"]
    payload = {"clear_cash": "10.5", "collateral_available": 2}
    funds = M.from_funds(payload)
    assert funds["raw"] == payload
    assert (funds["availablecash"], funds["total_balance"], funds["used_margin"]) == (10.5, 12.5, 0.0)


def test_a_trade_without_an_id_answers_the_marker() -> None:
    from flinttrade_gateway.brokers import groww_mapping as M

    row = {
        "trading_symbol": "RELIANCE",
        "exchange": "NSE",
        "segment": "FNO",
        "transaction_type": "SELL",
        "quantity": 1,
        "price": "2.5",
        "product": "MARGIN",
        "trade_date_time": "t",
    }
    trade = M.from_trade(row)
    assert trade["tradeid"] is M._MISSING
    assert (trade["exchange"], trade["action"], trade["product"]) == ("NFO", "SELL", "NRML")
    assert M.from_trade({**row, "groww_trade_id": "T1"})["tradeid"] == "T1"


def test_order_status_follows_the_quantities() -> None:
    from flinttrade_gateway.brokers import groww_mapping as M

    order = M.from_order({"order_status": "OPEN", "quantity": 10, "filled_quantity": 4, "order_type": "SLM"})
    assert list(order)[:2] == ["status", "raw_status"]
    assert order["raw_status"] == "OPEN"
    assert (order["pricetype"], order["order_type"]) == ("SL-M", "SL-M")
    assert M.from_order({"order_status": "SOMETHING_NEW"})["status"] == "UNKNOWN"


def test_gateway_errors_are_the_python_exceptions() -> None:
    from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
    from flinttrade_gateway.brokers import groww_mapping as M

    with pytest.raises(BrokerReadResponseInvalid):
        M.from_order([])
    with pytest.raises(BrokerReadResponseInvalid):
        M.from_trade({})
    with pytest.raises(UnicodeEncodeError):
        M.from_holding({"quantity": 1, "isin": "IN\udc80"})
    with pytest.raises(decimal.Overflow):
        M.from_position({"credit_quantity": "9e999999", "debit_quantity": "-9e999999"})
    with pytest.raises(ValueError, match="integer string conversion"):
        M.from_order({"order_status": "OPEN", "quantity": "1e4400"})
    with pytest.raises(OverflowError):
        M.from_funds({"clear_cash": 10**400})
    with pytest.raises(AttributeError, match="'list' object has no attribute 'get'"):
        M.from_funds([])
    with pytest.raises(ValueError, match="unknown Groww read"):
        flinttrade_native.groww_read("quote", "{}")
    with pytest.raises(ValueError) as invalid:
        flinttrade_native.groww_read("order", "not json")
    assert invalid.value.args == ("broker_read_response_invalid", "{}")
