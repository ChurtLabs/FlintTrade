"""Record golden vectors for flinttrade-core's Groww account reads.

``flinttrade_core::brokers::groww_reads`` reads Groww's order book, trade
book, positions, holdings and margin answer the way the gateway's
``from_order``, ``from_trade``, ``from_position``, ``from_holding`` and
``from_funds`` (in ``groww_mapping``) did in Python. This script builds
made-up Groww records in the shapes the Groww trading API answers with, and
many broken ones (missing fields, blanks, ``None``, wrong types, numbers as
text, ints and floats, ``nan`` and ``inf``, huge values, foreign objects,
unknown exchanges, segments, products, order types and statuses, quantities
that do not add up), runs each through the Python function and writes::

    crates/core/tests/vectors/brokers/groww_reads.json

Each case holds ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": code}`` for what it raised), which the Rust port must
give too. Values are written as ``flinttrade_native.tagged`` JSON, so a
``nan``, a 30-digit int or a ``Decimal`` crosses as what it was. A tag with an
``id`` also carries a hint (``hint``) the Python replay test uses to build the
object again. A trade's input is the list ``[row, missing]``: ``missing`` is
the gateway's own marker object (hint ``missing``), which Python's read
answers as the trade id of a row that has none.

A case where Rust deliberately differs names its Known-failures register row
(docs/RUST.md) under ``register`` and holds the Rust answer as ``expected``,
which this script takes from ``flinttrade_native.groww_read``.

The gateway's five functions now call the Rust port, so this recorder must be
run against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/groww_reads.py
"""

from __future__ import annotations

import json
from collections import OrderedDict
from decimal import Decimal, Overflow
from enum import IntEnum
from pathlib import Path
from typing import Any

import flinttrade_native
from flinttrade_native import tagged

from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
from flinttrade_gateway.brokers import groww_mapping as M

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "groww_reads.json"

MISSING = object()

SUBCLASS = "groww-reads-builtin-subclass"


class Side(IntEnum):
    """An int subclass, which the reads treat as a foreign object."""

    BUY = 1


class Text(str):
    """A str subclass, which the reads treat as a foreign object."""

    __slots__ = ()


def make(hint: dict[str, Any]) -> Any:
    """A foreign object the vectors use, rebuilt by the replay test from its hint."""
    name, arg = hint["make"], hint.get("arg")
    if name == "decimal":
        return Decimal(arg)
    if name == "tuple":
        return tuple(arg)
    if name == "ordered_dict":
        return OrderedDict(arg)
    if name == "int_enum":
        return Side(arg)
    if name == "str_subclass":
        return Text(arg)
    if name == "nested_list":
        value: Any = []
        for _ in range(arg):
            value = [value]
        return value
    raise ValueError(name)


def hint_for(obj: Any) -> dict[str, Any]:
    kind = type(obj)
    if obj is M._MISSING:
        return {"make": "missing"}
    if kind is float:
        return {"make": "float", "arg": repr(obj)}
    if kind is int:
        if obj == 10**5000:
            return {"make": "power_of_ten", "arg": 5000}
        return {"make": "int", "arg": hex(obj)}
    if kind is str:
        return {"make": "str", "arg": obj.encode("utf-16-be", "surrogatepass").hex()}
    if kind is Decimal:
        return {"make": "decimal", "arg": str(obj)}
    if kind is tuple:
        return {"make": "tuple", "arg": list(obj)}
    if kind is OrderedDict:
        return {"make": "ordered_dict", "arg": dict(obj)}
    if kind is Side:
        return {"make": "int_enum", "arg": int(obj)}
    if kind is Text:
        return {"make": "str_subclass", "arg": str.__str__(obj)}
    if kind is list:
        depth = 0
        while type(obj) is list and obj:
            obj = obj[0]
            depth += 1
        return {"make": "nested_list", "arg": depth}
    raise ValueError(f"no hint for {kind}")


def add_hints(node: Any, objects: list[Any]) -> Any:
    if type(node) is list:
        return [add_hints(item, objects) for item in node]
    if type(node) is not dict:
        return node
    out = {key: add_hints(item, objects) for key, item in node.items()}
    if tagged.TAG in node and "id" in node:
        out["hint"] = hint_for(objects[node["id"]])
    return out


def drop_new_float_ids(node: Any, known: int) -> Any:
    """A non-finite float the read made itself is a new object: no id."""
    if type(node) is list:
        return [drop_new_float_ids(item, known) for item in node]
    if type(node) is not dict:
        return node
    out = {key: drop_new_float_ids(item, known) for key, item in node.items()}
    if node.get(tagged.TAG) == "float" and node.get("id", -1) >= known:
        out.pop("id")
    return out


def run(kind: str, record: Any) -> Any:
    if kind == "order":
        return M.from_order(record)
    if kind == "trade":
        row, _missing = record
        return M.from_trade(row)
    if kind == "position":
        return M.from_position(record)
    if kind == "holding":
        return M.from_holding(record)
    if kind == "funds":
        return M.from_funds(record)
    raise ValueError(kind)


def answer(kind: str, record: Any) -> Any:
    """The Python answer, or the error it raised as ``{"error": code}``."""
    try:
        return run(kind, record)
    except BrokerReadResponseInvalid:
        return {"error": "broker_read_response_invalid"}
    except Overflow:
        return {"error": "decimal_overflow"}
    except OverflowError:
        return {"error": "float_overflow"}
    except AttributeError:
        return {"error": "no_attribute"}
    except UnicodeEncodeError:
        return {"error": "utf8_text"}
    except ValueError as exc:
        if "integer string conversion" not in str(exc):
            raise
        return {"error": "int_text_limit"}


def rust_answer(kind: str, record: Any) -> Any:
    """What the Rust port answers, through the native module."""
    text, objects = tagged.encode(record)
    try:
        return tagged.decode(flinttrade_native.groww_read(kind, text), objects)
    except ValueError as error:
        return {"error": error.args[0]}


CASES: list[dict[str, Any]] = []


def case(kind: str, note: str, record: Any, *, register: str | None = None) -> None:
    """Record one case; with ``register``, the Rust answer is ``expected``."""
    objects: list[Any] = []
    input_tree = add_hints(json.loads(tagged.encode(record, objects)[0]), objects)
    known = len(objects)

    def tag(value: Any) -> Any:
        return add_hints(drop_new_float_ids(json.loads(tagged.encode(value, objects)[0]), known), objects)

    entry = {"kind": kind, "note": note, "input": input_tree, "python": tag(answer(kind, record))}
    if register is not None:
        entry["expected"] = tag(rust_answer(kind, record))
        entry["register"] = register
    CASES.append(entry)


def with_(base: dict[str, Any], **changes: Any) -> dict[str, Any]:
    out = dict(base)
    for key, value in changes.items():
        if value is MISSING:
            out.pop(key, None)
        else:
            out[key] = value
    return out


# Values a numeric field may hold, good and bad.
NUMBERS: list[tuple[str, Any]] = [
    ("int", 75),
    ("zero int", 0),
    ("negative int", -25),
    ("float", 120.5),
    ("whole float", 75.0),
    ("negative zero float", -0.0),
    ("tiny float", 1e-7),
    ("large float", 1e16),
    ("text", "120.50"),
    ("padded text", " 75 "),
    ("negative zero text", "-0"),
    ("exponent text", "1E+3"),
    ("dot only", "."),
    ("trailing dot", "75."),
    ("leading dot", ".5"),
    ("plus sign", "+75"),
    ("underscore text", "1_000"),
    ("full-width digits", "７５"),
    ("arabic-indic digits", "٧٥.٥"),
    ("words", "abc"),
    ("nan text", "NaN"),
    ("infinity text", "-Infinity"),
    ("blank", ""),
    ("spaces", "   "),
    ("no-break space", "\xa0"),
    ("none", None),
    ("true", True),
    ("list", [75]),
    ("dict", {"value": 75}),
    ("nan float", float("nan")),
    ("inf float", float("inf")),
    ("int beyond 64 bits", 10**30),
    ("int too long to print", 10**5000),
    ("decimal object", Decimal(75)),
    ("int subclass", Side.BUY),
    ("str subclass", Text("75")),
    ("64 digits", "9" * 64),
    ("huge exponent", "1e999999"),
    ("exponent out of range", "1e1000000000000000000"),
    ("tiny exponent", "1e-1999999999999999997"),
    ("lone surrogate", "7\ud8005"),
]

TEXTS: list[tuple[str, Any]] = [
    ("text", "ABC123"),
    ("blank", ""),
    ("spaces", " \t"),
    ("none", None),
    ("int", 12345),
    ("float", 1.5),
    ("true", True),
    ("list", ["A"]),
    ("str subclass", Text("ABC")),
    ("lone surrogate", "A\udc80B"),
    ("devanagari", "टाटा"),
    ("padded", " A1 "),
]

PAIRS = (
    ("NSE", "CASH"),
    ("BSE", "CASH"),
    ("NSE", "FNO"),
    ("BSE", "FNO"),
    ("MCX", "COMMODITY"),
    ("nse", "cash"),
    ("bse", "fno"),
    ("MCX", "FNO"),
    ("NSE", "COMMODITY"),
    ("MCX", "CASH"),
    ("NSE", ""),
    ("", "CASH"),
    ("NSE ", "CASH"),
    ("NFO", "FNO"),
    ("XYZ", "CASH"),
    ("NSE", "EQ"),
    ("NSE", None),
    (None, "CASH"),
    (None, None),
    (1, "CASH"),
    ("NSE", 1),
    ("NSE", MISSING),
    (MISSING, "CASH"),
    ("N\udc80", "CASH"),
    ("NSE", "C\udc80"),
    ("ıse", "CASH"),
)

PRODUCTS = ("CNC", "MIS", "NRML", "MARGIN", "cnc", "margin", "MTF", "", " CNC", None, 1, "C\udc80", "ﬀ")

ORDER_TYPES = (
    "MARKET",
    "LIMIT",
    "SL",
    "SL-M",
    "SLM",
    "SL_M",
    "STOP_LOSS_LIMIT",
    "STOP_LOSS_MARKET",
    "market",
    "sl_m",
    "STOP",
    "",
    " LIMIT",
    None,
    1,
    "L\udc80",
)

SIDES = ("BUY", "SELL", "buy", "Sell", "B", "S", "", " BUY", None, 1, "BUY\udc80")


def _record_common(kind: str, base: dict[str, Any]) -> None:
    """The exchange, product, symbol and record cases every row read shares."""
    for exchange, segment in PAIRS:
        case(kind, f"exchange {exchange!r} segment {segment!r}", with_(base, exchange=exchange, segment=segment))
    case(kind, "no exchange or segment", with_(base, exchange=MISSING, segment=MISSING))
    for product in PRODUCTS:
        case(kind, f"product {product!r}", with_(base, product=product))
    case(kind, "no product", with_(base, product=MISSING))
    for label, symbol in TEXTS:
        case(kind, f"trading_symbol {label}", with_(base, trading_symbol=symbol))
    case(kind, "no trading_symbol", with_(base, trading_symbol=MISSING))
    case(kind, "not a dict", ["x"])
    case(kind, "None", None)
    case(kind, "an int-keyed dict", {**base, 1: "x"})
    case(kind, "a surrogate key", {**base, "k\udc80": 1})
    case(kind, "an OrderedDict", OrderedDict(base))
    case(kind, "an empty dict", {})
    case(kind, "a key spelt $py", with_(base, **{"$py": "x", "$py$": {"$py$$": 1}}))
    case(kind, "key order kept", dict(reversed(list(base.items()))))


ORDER = {
    "groww_order_id": "GMK39038RDT490CCVRO",
    "trading_symbol": "RELIANCE",
    "order_status": "EXECUTED",
    "remark": "Order placed successfully",
    "quantity": 100,
    "price": 2500,
    "trigger_price": 2450,
    "filled_quantity": 90,
    "remaining_quantity": 10,
    "average_fill_price": 2500.5,
    "deliverable_quantity": 10,
    "amo_status": "NA",
    "validity": "DAY",
    "exchange": "NSE",
    "order_type": "LIMIT",
    "transaction_type": "BUY",
    "segment": "CASH",
    "product": "CNC",
    "created_at": "2019-08-24T14:15:22Z",
    "exchange_time": "2019-08-24T14:15:22Z",
    "trade_date": "2019-08-24T14:15:22Z",
    "order_reference_id": "Ab-654321234-1628190",
}

STATUSES = (
    "NEW",
    "ACKED",
    "APPROVED",
    "OPEN",
    "TRIGGER_PENDING",
    "MODIFICATION_REQUESTED",
    "CANCELLATION_REQUESTED",
    "EXECUTED",
    "COMPLETED",
    "DELIVERY_AWAITED",
    "CANCELLED",
    "REJECTED",
    "FAILED",
    "executed",
    " OPEN ",
    "PARTIALLY_EXECUTED",
    "SOMETHING_NEW",
    "UNKNOWN",
    "x",
)


def _record_orders() -> None:
    case("order", "an executed equity order", ORDER)
    _record_common("order", ORDER)
    case("order", "exchange alone", with_(ORDER, segment=MISSING))
    case("order", "segment alone", with_(ORDER, exchange=MISSING))
    case("order", "exchange None and segment", with_(ORDER, exchange=None))
    for status in STATUSES:
        case("order", f"order_status {status!r}", with_(ORDER, order_status=status))
        case(
            "order",
            f"open {status!r} part filled",
            with_(ORDER, order_status=status, filled_quantity=40, remaining_quantity=60),
        )
        case(
            "order",
            f"{status!r} without quantities",
            with_(ORDER, order_status=status, quantity=MISSING, filled_quantity=MISSING, remaining_quantity=MISSING),
        )
    for label, value in TEXTS:
        case("order", f"order_status {label}", with_(ORDER, order_status=value))
    case("order", "status from status", with_(ORDER, order_status=MISSING, status="OPEN"))
    case("order", "order_status None does not fall back", with_(ORDER, order_status=None, status="OPEN"))
    case("order", "no status", with_(ORDER, order_status=MISSING))
    for order_type in ORDER_TYPES:
        case("order", f"order_type {order_type!r}", with_(ORDER, order_type=order_type))
    case("order", "no order_type", with_(ORDER, order_type=MISSING))
    for side in SIDES:
        case("order", f"transaction_type {side!r}", with_(ORDER, transaction_type=side))
    case("order", "no transaction_type", with_(ORDER, transaction_type=MISSING))
    for name in ("groww_order_id", "remark", "created_at", "order_reference_id"):
        for label, value in TEXTS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    case("order", "orderid from order_id", with_(ORDER, groww_order_id=MISSING, order_id="X1"))
    case("order", "groww_order_id None falls to order_id", with_(ORDER, groww_order_id=None, order_id="X1"))
    case("order", "timestamp from order_date_time", with_(ORDER, created_at=MISSING, order_date_time="t"))
    for name in ("quantity", "filled_quantity", "remaining_quantity", "price", "trigger_price", "average_fill_price"):
        for label, value in NUMBERS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    case("order", "average from average_price", with_(ORDER, average_fill_price=MISSING, average_price="2500"))
    case("order", "blank average falls to average_price", with_(ORDER, average_fill_price=" ", average_price=1))
    case("order", "filled and remaining above quantity", with_(ORDER, filled_quantity=91))
    case("order", "filled above quantity", with_(ORDER, filled_quantity=101, remaining_quantity=MISSING))
    case("order", "remaining above quantity", with_(ORDER, filled_quantity=MISSING, remaining_quantity=101))
    case("order", "no quantity", with_(ORDER, quantity=MISSING))
    case("order", "fractional quantity", with_(ORDER, quantity="100.5"))
    case("order", "whole fractional quantity", with_(ORDER, quantity="100.00", filled_quantity=90.0))
    case("order", "a 30-digit quantity", with_(ORDER, quantity=10**30, order_status="OPEN"))
    case("order", "a 30-digit text quantity", with_(ORDER, quantity="1" + "0" * 29, order_status="OPEN"))
    case("order", "a quantity past the text limit", with_(ORDER, quantity="1e4400", order_status="OPEN"))
    case("order", "a quantity at the text limit", with_(ORDER, quantity="1e4299", order_status="OPEN"))
    case("order", "a quantity one past the text limit", with_(ORDER, quantity="1e4300", order_status="OPEN"))
    case(
        "order",
        "a filled quantity past the text limit",
        with_(ORDER, quantity="1e4400", filled_quantity="1e4400", remaining_quantity=0),
    )
    case("order", "a bare minimum", {"order_status": "OPEN"})


TRADE_ROW = {
    "settlement_number": "2019123",
    "groww_trade_id": "GMK39038RDT490CCVRO-T1",
    "exchange_trade_id": "449922",
    "groww_order_id": "GMK39038RDT490CCVRO",
    "exchange_order_id": "1100000000123456",
    "trading_symbol": "RELIANCE",
    "price": 2500,
    "quantity": 100,
    "exchange": "NSE",
    "segment": "CASH",
    "product": "CNC",
    "transaction_type": "BUY",
    "trade_date_time": "2019-08-24T14:15:22Z",
    "created_at": "2019-08-24T14:15:22Z",
}


def trade(row: Any) -> list[Any]:
    return [row, M._MISSING]


def _record_trades() -> None:
    case("trade", "an equity fill", trade(TRADE_ROW))
    for exchange, segment in PAIRS:
        case(
            "trade",
            f"exchange {exchange!r} segment {segment!r}",
            trade(with_(TRADE_ROW, exchange=exchange, segment=segment)),
        )
    for product in PRODUCTS:
        case("trade", f"product {product!r}", trade(with_(TRADE_ROW, product=product)))
    case("trade", "no product", trade(with_(TRADE_ROW, product=MISSING)))
    for side in SIDES:
        case("trade", f"transaction_type {side!r}", trade(with_(TRADE_ROW, transaction_type=side)))
    case("trade", "no transaction_type", trade(with_(TRADE_ROW, transaction_type=MISSING)))
    for name in ("trading_symbol", "trade_date_time", "groww_order_id"):
        for label, value in TEXTS:
            case("trade", f"{name} {label}", trade(with_(TRADE_ROW, **{name: value})))
        case("trade", f"no {name}", trade(with_(TRADE_ROW, **{name: MISSING})))
    case("trade", "timestamp from created_at", trade(with_(TRADE_ROW, trade_date_time=MISSING)))
    case("trade", "trade_date_time None falls to created_at", trade(with_(TRADE_ROW, trade_date_time=None)))
    for name in ("groww_trade_id", "exchange_trade_id"):
        for label, value in TEXTS:
            case("trade", f"{name} {label}", trade(with_(TRADE_ROW, **{name: value})))
            case(
                "trade",
                f"{name} {label}, the other missing",
                trade(
                    with_(
                        TRADE_ROW,
                        **{
                            name: value,
                            ("exchange_trade_id" if name == "groww_trade_id" else "groww_trade_id"): MISSING,
                        },
                    )
                ),
            )
    case("trade", "no trade id at all", trade(with_(TRADE_ROW, groww_trade_id=MISSING, exchange_trade_id=MISSING)))
    case(
        "trade", "blank groww id, no exchange id", trade(with_(TRADE_ROW, groww_trade_id="", exchange_trade_id=MISSING))
    )
    case(
        "trade", "blank groww id, None exchange id", trade(with_(TRADE_ROW, groww_trade_id="", exchange_trade_id=None))
    )
    for name in ("quantity", "price"):
        for label, value in NUMBERS:
            case("trade", f"{name} {label}", trade(with_(TRADE_ROW, **{name: value})))
        case("trade", f"no {name}", trade(with_(TRADE_ROW, **{name: MISSING})))
    case("trade", "price from average_price", trade(with_(TRADE_ROW, price=MISSING, average_price=2500.5)))
    case("trade", "price None is required", trade(with_(TRADE_ROW, price=None, average_price=2500.5)))
    case("trade", "not a dict", trade(["x"]))
    case("trade", "None", trade(None))
    case("trade", "an int-keyed dict", trade({**TRADE_ROW, 1: "x"}))
    case("trade", "an OrderedDict", trade(OrderedDict(TRADE_ROW)))
    case("trade", "an empty dict", trade({}))
    case("trade", "key order kept", trade(dict(reversed(list(TRADE_ROW.items())))))


POSITION = {
    "trading_symbol": "RELIANCE",
    "segment": "CASH",
    "credit_quantity": 10,
    "credit_price": 12500,
    "debit_quantity": 5,
    "debit_price": 12000,
    "carry_forward_credit_quantity": 0,
    "carry_forward_credit_price": 0,
    "carry_forward_debit_quantity": 0,
    "carry_forward_debit_price": 0,
    "exchange": "NSE",
    "symbol_isin": "INE002A01018",
    "quantity": 5,
    "product": "CNC",
    "net_carry_forward_quantity": 0,
    "net_price": 12500,
    "net_carry_forward_price": 0,
    "realised_pnl": 2500,
}


def _record_positions() -> None:
    case("position", "an equity position", POSITION)
    _record_common("position", POSITION)
    for name in ("quantity", "net_price", "realised_pnl"):
        for label, value in NUMBERS:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
    for name in ("average_price", "ltp", "last_price", "pnl", "unrealised_pnl"):
        for label, value in NUMBERS[::4]:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
    case("position", "average_price over net_price", with_(POSITION, average_price="1.5"))
    case("position", "average_price None falls to net_price", with_(POSITION, average_price=None))
    case("position", "pnl over realised", with_(POSITION, pnl=1, unrealised_pnl=2))
    case("position", "ltp from last_price", with_(POSITION, last_price=3))
    without = with_(POSITION, quantity=MISSING)
    case("position", "net from credit and debit", without)
    for label, value in NUMBERS:
        case("position", f"net with credit {label}", with_(without, credit_quantity=value))
        case("position", f"net with debit {label}", with_(without, debit_quantity=value))
    for credit, debit in (
        (10, 5.5),
        (10.5, 5),
        (0.1, 0.2),
        ("10", "5"),
        ("10.50", 5),
        (10, "5"),
        ("1E+2", "1"),
        (10**30, 1),
        (10**30 + 1, 0),
        ("10000000000000000000000000001", "0"),
        (1e308, -1e308),
        ("1e400", 0.5),
        ("9e999999", "-9e999999"),
        ("1e-999999", "1e-999999"),
        (-0.0, 0.0),
        ("-0", "0"),
        (0, 0),
        (5, 10),
        ("1_000", "1"),
    ):
        case("position", f"net {credit!r} - {debit!r}", with_(without, credit_quantity=credit, debit_quantity=debit))
    case("position", "no credit", with_(without, credit_quantity=MISSING))
    case("position", "no debit", with_(without, debit_quantity=MISSING))
    case("position", "quantity None is required", with_(POSITION, quantity=None))
    case("position", "a bare minimum", {"quantity": 0, "exchange": "NSE", "segment": "CASH"})


HOLDING = {
    "isin": "INE002A01018",
    "trading_symbol": "RELIANCE",
    "quantity": 10,
    "average_price": 100,
    "pledge_quantity": 2,
    "demat_locked_quantity": 1,
    "groww_locked_quantity": 1.5,
    "repledge_quantity": 0.5,
    "t1_quantity": 3,
    "demat_free_quantity": 10,
    "corporate_action_additional_quantity": 1,
    "active_demat_transfer_quantity": 1,
}


def _record_holdings() -> None:
    case("holding", "an equity holding", HOLDING)
    _record_common("holding", with_(HOLDING, exchange="NSE"))
    case("holding", "exchange without segment", with_(HOLDING, exchange="BSE"))
    case("holding", "MCX exchange without segment", with_(HOLDING, exchange="mcx"))
    case("holding", "segment without exchange", with_(HOLDING, segment="FNO"))
    case("holding", "exchange None", with_(HOLDING, exchange=None, segment="FNO"))
    for name in ("quantity", "average_price"):
        for label, value in NUMBERS:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
    for name in ("ltp", "last_price"):
        for label, value in NUMBERS[::3]:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
    for label, value in TEXTS:
        case("holding", f"isin {label}", with_(HOLDING, isin=value))
    case("holding", "no quantity", with_(HOLDING, quantity=MISSING))
    case("holding", "a bare minimum", {"quantity": "1"})


FUNDS = {
    "clear_cash": 5000.5,
    "net_margin_used": 1000,
    "brokerage_and_charges": 50.25,
    "collateral_used": 200,
    "collateral_available": 2000,
    "adhoc_margin": 0,
    "fno_margin_details": {"net_fno_margin_used": 300, "span_margin_used": 200},
    "equity_margin_details": {"net_equity_margin_used": 700, "cnc_margin_used": 500},
    "commodity_margin_details": {"commodity_available_margin": 0},
}

AMOUNTS: list[tuple[str, Any]] = [
    ("int", 1500),
    ("float", 1500.25),
    ("negative float", -12.5),
    ("negative zero", -0.0),
    ("text", "1500.25"),
    ("words", "abc"),
    ("blank", ""),
    ("spaces", "  "),
    ("none", None),
    ("true", True),
    ("false", False),
    ("list", [1]),
    ("empty list", []),
    ("dict", {"a": 1}),
    ("nan float", float("nan")),
    ("inf float", float("inf")),
    ("nan text", "nan"),
    ("infinity text", "-Infinity"),
    ("underscore text", "1_500"),
    ("misplaced underscore", "_15"),
    ("full-width digits", "１５"),
    ("padded text", " 15 "),
    ("no-break space padding", "\xa015 "),
    ("int beyond 64 bits", 10**30),
    ("int past a float", 10**400),
    ("int too long to print", 10**5000),
    ("decimal object", Decimal("1.5")),
    ("int subclass", Side.BUY),
    ("str subclass", Text("15")),
    ("tuple", (1, 2)),
    ("lone surrogate", "1\udc005"),
    ("float text past a float", "1e400"),
    ("hex text", "0x10"),
    ("exponent text", "1e3"),
]


def _record_funds() -> None:
    case("funds", "a margin payload", FUNDS)
    case("funds", "an empty dict", {})
    case("funds", "None", None)
    case("funds", "a list", [FUNDS])
    case("funds", "a str", "x")
    case("funds", "an int", 1)
    case("funds", "an OrderedDict", OrderedDict(FUNDS), register=SUBCLASS)
    case("funds", "an int-keyed dict", {**FUNDS, 1: 2})
    for name in ("clear_cash", "net_margin_used", "collateral_available", "brokerage_and_charges"):
        for label, value in AMOUNTS:
            foreign = type(value) in (Decimal, Side, Text)
            case("funds", f"{name} {label}", with_(FUNDS, **{name: value}), register=SUBCLASS if foreign else None)
        case("funds", f"no {name}", with_(FUNDS, **{name: MISSING}))
    case("funds", "total overflows a float", with_(FUNDS, clear_cash=1e308, collateral_available=1e308))
    case("funds", "total of nan and a number", with_(FUNDS, clear_cash="nan"))
    case("funds", "total of inf and -inf", with_(FUNDS, clear_cash="inf", collateral_available="-inf"))
    case("funds", "total of 0.1 and 0.2", with_(FUNDS, clear_cash=0.1, collateral_available=0.2))


def main() -> None:
    for record in (
        _record_orders,
        _record_trades,
        _record_positions,
        _record_holdings,
        _record_funds,
    ):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/groww_reads.py",
        "counts": counts,
        "cases": CASES,
    }
    # One case a line keeps the file small and its diffs readable.
    head = json.dumps({key: payload[key] for key in ("recorder", "counts")}, ensure_ascii=False)[:-1]
    lines = ",\n".join(json.dumps(entry, ensure_ascii=False) for entry in CASES)
    OUT.write_text(f'{head}, "cases": [\n{lines}\n]}}\n', "utf-8")
    print(f"wrote {len(CASES)} cases to {OUT.relative_to(ROOT)}: {counts}")


if __name__ == "__main__":
    main()
