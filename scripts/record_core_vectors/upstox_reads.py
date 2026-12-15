"""Record golden vectors for flinttrade-core's Upstox account reads.

``flinttrade_core::brokers::upstox_reads`` reads Upstox's order book,
positions, holdings, trade book, margin check, funds and trade history the
way the gateway's ``from_upstox_order``, ``from_upstox_position``,
``from_upstox_holding``, ``from_upstox_trade``, ``from_upstox_margin``,
``from_upstox_funds`` and ``from_upstox_trade_history`` did in Python. This
script builds made-up Upstox records in the shapes the Upstox v2 and v3 APIs
answer with, and many broken ones (missing fields, blanks, ``None``, wrong
types, numbers as text, ints and floats, ``nan`` and ``inf``, huge values,
foreign objects, unknown segments, products and order types, quantities that
do not add up), runs each through the Python function and writes::

    crates/core/tests/vectors/brokers/upstox_reads.json

Each case holds ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": code}`` for what it raised, with the refused ``value``
for a mapping refusal), which the Rust port must give too. Values are written
as ``flinttrade_native.tagged`` JSON, so a ``nan``, a 30-digit int or a
``Decimal`` crosses as what it was. A tag with an ``id`` also carries a hint
(``hint``) the Python replay test uses to build the object again.

Python's ``str()`` of a list, a dict or a foreign object is left to Python by
the Rust reads (a ``str_of`` tag the binding writes), so the Rust replay test
takes any text for it; the Python replay test compares it exactly.

A case where Rust deliberately differs names its Known-failures register row
(docs/RUST.md) under ``register`` and holds the Rust answer as ``expected``,
which this script takes from ``flinttrade_native.upstox_read``.

The gateway's seven functions now call the Rust port, so this recorder must be
run against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/upstox_reads.py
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
from flinttrade_gateway.brokers import upstox_mapping as M
from flinttrade_gateway.brokers._native_map import BrokerValueRefused

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "upstox_reads.json"

FUNCTIONS = {
    "order": M.from_upstox_order,
    "position": M.from_upstox_position,
    "holding": M.from_upstox_holding,
    "trade": M.from_upstox_trade,
    "margin": M.from_upstox_margin,
    "funds": M.from_upstox_funds,
    "trade_history": M.from_upstox_trade_history,
}

MISSING = object()

SUBCLASS = "upstox-reads-builtin-subclass"
SURROGATE = "upstox-reads-unpaired-surrogate"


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


def answer(kind: str, record: Any) -> Any:
    """The Python answer, or the error it raised as ``{"error": code}``."""
    try:
        return FUNCTIONS[kind](record)
    except BrokerReadResponseInvalid:
        return {"error": "broker_read_response_invalid"}
    except BrokerValueRefused as exc:
        return {"error": exc.code, "value": exc.value}
    except Overflow:
        return {"error": "decimal_overflow"}
    except OverflowError:
        return {"error": "float_overflow"}
    except ValueError as exc:
        if "integer string conversion" not in str(exc):
            raise
        return {"error": "int_text_limit"}


def rust_answer(kind: str, record: Any) -> Any:
    """What the Rust port answers, through the native module."""
    text, objects = tagged.encode(record)
    try:
        return tagged.decode(flinttrade_native.upstox_read(kind, text), objects)
    except ValueError as error:
        code, detail_text = error.args
        out: dict[str, Any] = {"error": code}
        detail = json.loads(detail_text)
        if "value" in detail:
            out["value"] = detail["value"]
        return out


CASES: list[dict[str, Any]] = []


def tag(value: Any, objects: list[Any], known: int) -> Any:
    return add_hints(drop_new_float_ids(json.loads(tagged.encode(value, objects)[0]), known), objects)


def case(kind: str, note: str, record: Any, *, register: str | None = None) -> None:
    """Record one case; with ``register``, the Rust answer is ``expected``."""
    objects: list[Any] = []
    input_tree = add_hints(json.loads(tagged.encode(record, objects)[0]), objects)
    known = len(objects)
    python = answer(kind, record)
    if type(python) is dict and python.get("error") == "utf-8":
        # Text with an unpaired surrogate reached the Rust mapping, which
        # cannot take it (a UnicodeEncodeError, read as a refusal coded
        # "utf-8"); the Rust reads refuse such text as an invalid answer.
        register = register or SURROGATE
    entry = {"kind": kind, "note": note, "input": input_tree, "python": tag(python, objects, known)}
    if register is not None:
        entry["expected"] = tag(rust_answer(kind, record), objects, known)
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

ORDER = {
    "exchange": "NSE",
    "product": "D",
    "price": 571.0,
    "quantity": 10,
    "status": "complete",
    "guid": None,
    "tag": "flint-0001",
    "instrument_token": "NSE_EQ|INE062A01020",
    "placed_by": "AB1234",
    "tradingsymbol": "SBIN-EQ",
    "trading_symbol": "SBIN-EQ",
    "order_type": "LIMIT",
    "validity": "DAY",
    "trigger_price": 0.0,
    "disclosed_quantity": 0,
    "transaction_type": "BUY",
    "average_price": 570.95,
    "filled_quantity": 10,
    "pending_quantity": 0,
    "status_message": None,
    "status_message_raw": None,
    "exchange_order_id": "1300000025660919",
    "parent_order_id": None,
    "order_id": "231019025057849",
    "variety": "SIMPLE",
    "order_timestamp": "2023-10-19 13:25:56",
    "exchange_timestamp": "2023-10-19 13:25:56",
    "is_amo": False,
    "order_request_id": "1",
    "order_ref_id": "GTT-C231019000184",
}

SEGMENTS = (
    "NSE_EQ",
    "BSE_EQ",
    "NSE_FO",
    "BSE_FO",
    "NCD_FO",
    "BCD_FO",
    "MCX_FO",
    "NSE_COM",
    "NSE_INDEX",
    "BSE_INDEX",
    "MCX_INDEX",
    "nse_eq",
    " NSE_EQ",
    "XYZ_EQ",
    "",
)

PRODUCTS = ("D", "d", "I", "i", "MTF", "mtf", "CO", "OCO", "NRML", "CNC", " D", "Ⅾ", "ı", "", "X")

ORDER_TYPES = ("MARKET", "LIMIT", "SL", "SL-M", "sl", "market", " LIMIT", "SLM", "STOP", "")


def _record_common(kind: str, base: dict[str, Any]) -> None:
    """The exchange, token, segment and product cases every row read shares."""
    for segment in SEGMENTS:
        case(
            kind,
            f"token segment {segment!r} without an exchange",
            with_(base, exchange=MISSING, instrument_token=f"{segment}|12345"),
        )
    for exchange in ("NSE", "NFO", "nfo", "MCX", "BCD", "CDS", "BFO", "XYZ", " NFO", "", None, 1, "N\udc80"):
        case(kind, f"exchange {exchange!r}", with_(base, exchange=exchange))
    for label, token in (
        ("no bar", "NSE_EQ"),
        ("blank", ""),
        ("none", None),
        ("int", 12345),
        ("two bars", "NSE_FO|1|2"),
        ("surrogate after the bar", "NSE_EQ|INE\udc80"),
        ("surrogate segment", "NSE\udc80|1"),
        ("missing", MISSING),
        ("str subclass", Text("NSE_EQ|1")),
    ):
        register = SURROGATE if "surrogate" in label else None
        case(
            kind,
            f"token {label} without an exchange",
            with_(base, exchange=MISSING, instrument_token=token),
            register=register,
        )
        case(kind, f"token {label} with an exchange", with_(base, instrument_token=token))
    for product in PRODUCTS:
        case(kind, f"product {product!r}", with_(base, product=product))
        case(
            kind,
            f"product {product!r} on a token's F&O segment",
            with_(base, exchange=MISSING, instrument_token="NSE_FO|52618", product=product),
        )
    for label, product in (("none", None), ("int", 1), ("list", ["D"]), ("missing", MISSING), ("surrogate", "D\udc80")):
        case(kind, f"product {label}", with_(base, product=product))
    for segment in ("NSE_FO", "BCD_FO", "MCX_COM", "nse_fo", "NSE_EQ", "", None, 1, "X_CD_Y", "NSE\udc80_FO"):
        register = SURROGATE if type(segment) is str and "\udc80" in segment else None
        case(
            kind,
            f"D with segment {segment!r}",
            with_(base, exchange="NSE", product="D", segment=segment),
            register=register,
        )
    for label, symbol in TEXTS:
        case(kind, f"trading_symbol {label}", with_(base, trading_symbol=symbol))
    case(kind, "symbol from tradingsymbol", with_(base, trading_symbol=MISSING))
    case(kind, "blank trading_symbol falls to tradingsymbol", with_(base, trading_symbol=" "))
    case(kind, "no symbol", with_(base, trading_symbol=MISSING, tradingsymbol=MISSING))
    case(kind, "not a dict", ["x"])
    case(kind, "None", None)
    case(kind, "an int-keyed dict", {**base, 1: "x"})
    case(kind, "a surrogate key", {**base, "k\udc80": 1})
    case(kind, "an OrderedDict", OrderedDict(base))
    case(kind, "an empty dict", {})
    case(kind, "a key spelt $py", with_(base, **{"$py": "x", "$py$": {"$py$$": 1}}))
    case(kind, "key order kept", dict(reversed(list(base.items()))))


def _record_orders() -> None:
    case("order", "a complete equity order", ORDER)
    _record_common("order", ORDER)
    for order_type in ORDER_TYPES:
        case("order", f"order_type {order_type!r}", with_(ORDER, order_type=order_type))
    for label, value in (("none", None), ("int", 1), ("missing", MISSING), ("surrogate", "LIMIT\udc80")):
        case("order", f"order_type {label}", with_(ORDER, order_type=value))
    for name in ("order_id", "status", "tag", "transaction_type", "segment"):
        for label, value in TEXTS:
            # Product D on NSE is settled by searching the segment's text.
            register = SURROGATE if name == "segment" and label == "lone surrogate" else None
            case("order", f"{name} {label}", with_(ORDER, **{name: value}), register=register)
    for name in (
        "quantity",
        "filled_quantity",
        "pending_quantity",
        "price",
        "trigger_price",
        "average_price",
        "disclosed_quantity",
    ):
        for label, value in NUMBERS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    case("order", "disclosed from disclosedQuantity", with_(ORDER, disclosed_quantity=MISSING, disclosedQuantity=5))
    case(
        "order",
        "blank disclosed falls to disclosedQuantity",
        with_(ORDER, disclosed_quantity="", disclosedQuantity="5"),
    )
    case("order", "bad disclosedQuantity", with_(ORDER, disclosed_quantity=MISSING, disclosedQuantity="x"))
    case("order", "pending from quantity and filled", with_(ORDER, pending_quantity=MISSING, filled_quantity=4))
    case(
        "order",
        "pending from text quantities",
        with_(ORDER, pending_quantity=MISSING, quantity="10.0", filled_quantity="3"),
    )
    case(
        "order",
        "pending from exponent quantities",
        with_(ORDER, pending_quantity=MISSING, quantity="1E+2", filled_quantity="2E+1"),
    )
    case(
        "order",
        "pending from 30-digit quantities",
        with_(ORDER, pending_quantity=MISSING, quantity=10**30, filled_quantity=1),
    )
    case(
        "order",
        "pending past the text limit",
        with_(ORDER, pending_quantity=MISSING, quantity="1e4400", filled_quantity=1),
    )
    case(
        "order",
        "pending at the text limit",
        with_(ORDER, pending_quantity=MISSING, quantity="1e4299", filled_quantity=0),
    )
    case(
        "order",
        "pending one past the text limit",
        with_(ORDER, pending_quantity=MISSING, quantity="1e4300", filled_quantity=0),
    )
    case(
        "order",
        "a huge quantity with no filled",
        with_(ORDER, pending_quantity=MISSING, filled_quantity=MISSING, quantity="1e4400"),
    )
    case("order", "no pending without filled", with_(ORDER, pending_quantity=MISSING, filled_quantity=MISSING))
    case("order", "no pending without quantity", with_(ORDER, pending_quantity=MISSING, quantity=MISSING))
    case("order", "filled above quantity", with_(ORDER, filled_quantity=11))
    case("order", "filled and pending above quantity", with_(ORDER, filled_quantity=6, pending_quantity=5))
    case("order", "filled and pending equal quantity", with_(ORDER, filled_quantity=6, pending_quantity=4))
    case("order", "pending above quantity", with_(ORDER, filled_quantity=MISSING, pending_quantity=11))
    case("order", "fractional quantity", with_(ORDER, quantity="10.5"))
    case("order", "whole fractional quantity", with_(ORDER, quantity="10.000"))
    case("order", "negative filled", with_(ORDER, filled_quantity=-1))
    case("order", "float quantities", with_(ORDER, quantity=10.0, filled_quantity=2.0, pending_quantity=MISSING))
    case("order", "a bare minimum", {"order_id": "1", "instrument_token": "NSE_EQ|1"})
    case("order", "nothing but a status", {"status": "open"})


POSITION = {
    "exchange": "NFO",
    "multiplier": 1.0,
    "value": 0.0,
    "pnl": -25.0,
    "product": "D",
    "instrument_token": "NSE_FO|52618",
    "average_price": None,
    "buy_value": 7525.0,
    "overnight_quantity": 0,
    "day_buy_value": 7525.0,
    "day_buy_price": 100.33,
    "overnight_buy_amount": 0.0,
    "overnight_buy_quantity": 0,
    "day_buy_quantity": 75,
    "day_sell_price": 100.0,
    "day_sell_value": 7500.0,
    "overnight_sell_amount": 0.0,
    "overnight_sell_quantity": 0,
    "day_sell_quantity": 75,
    "quantity": 0,
    "last_price": 101.5,
    "unrealised": 0,
    "realised": -25,
    "sell_value": 7500.0,
    "trading_symbol": "NIFTY24OCT24000CE",
    "tradingsymbol": "NIFTY24OCT24000CE",
    "close_price": 98.2,
    "buy_price": 100.33,
    "sell_price": 100.0,
    "instrument_type": "CE",
    "expiry": "2024-10-31",
    "strike_price": 24000.0,
    "underlying_symbol": "NIFTY",
    "segment": "NSE_FO",
    "fx_rate": None,
}


def _record_positions() -> None:
    case("position", "a closed option position", POSITION)
    _record_common("position", POSITION)
    case(
        "position",
        "an open future",
        with_(POSITION, quantity=75, day_sell_quantity=0, instrument_type="FUT", strike_price=MISSING),
    )
    case(
        "position",
        "an overnight equity position",
        with_(
            POSITION,
            exchange="NSE",
            instrument_token="NSE_EQ|INE002A01018",
            segment="NSE_EQ",
            quantity=20,
            overnight_quantity=20,
            day_buy_quantity=0,
            day_sell_quantity=0,
            instrument_type=MISSING,
            strike_price=MISSING,
            expiry=MISSING,
            underlying_symbol=MISSING,
        ),
    )
    for name in (
        "quantity",
        "overnight_quantity",
        "day_buy_quantity",
        "day_sell_quantity",
        "average_price",
        "buy_price",
        "last_price",
        "pnl",
        "strike_price",
        "close_price",
    ):
        for label, value in NUMBERS:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
    for name in (
        "quantity",
        "overnight_quantity",
        "day_buy_quantity",
        "day_sell_quantity",
        "strike_price",
        "close_price",
        "average_price",
    ):
        case("position", f"no {name}", with_(POSITION, **{name: MISSING}))
    case("position", "average from buy_price", with_(POSITION, average_price=MISSING, buy_price="100.5"))
    case("position", "blank average falls to buy_price", with_(POSITION, average_price=" ", buy_price=99))
    case("position", "accounting does not add up", with_(POSITION, quantity=1))
    case(
        "position",
        "accounting with text and exponents",
        with_(POSITION, quantity="1E+2", overnight_quantity="50", day_buy_quantity=50.0, day_sell_quantity="0"),
    )
    case(
        "position",
        "accounting rounded at 28 digits",
        with_(
            POSITION,
            quantity="10000000000000000000000000000",
            overnight_quantity="9999999999999999999999999999",
            day_buy_quantity="1",
            day_sell_quantity="0",
        ),
    )
    case(
        "position",
        "accounting at 28 digits that differs",
        with_(
            POSITION,
            quantity="99999999999999999999999999999",
            overnight_quantity="99999999999999999999999999999",
            day_buy_quantity="1",
            day_sell_quantity="1",
        ),
    )
    case(
        "position",
        "accounting that overflows",
        with_(
            POSITION, quantity="1", overnight_quantity="9e999999", day_buy_quantity="9e999999", day_sell_quantity="0"
        ),
    )
    case(
        "position",
        "accounting with negative zero",
        with_(POSITION, quantity="-0", overnight_quantity="0", day_buy_quantity="0", day_sell_quantity="0"),
    )
    case(
        "position",
        "accounting with fractions",
        with_(POSITION, quantity="0.5", overnight_quantity="0.25", day_buy_quantity="0.25", day_sell_quantity="0"),
    )
    case(
        "position",
        "accounting with tiny exponents",
        with_(
            POSITION, quantity="0", overnight_quantity="1e-999999", day_buy_quantity="0", day_sell_quantity="1e-999999"
        ),
    )
    for name in ("multiplier", "fx_rate", "close_price"):
        for label, value in NUMBERS[::3]:
            case("position", f"copied {name} {label}", with_(POSITION, **{name: value}))
    case("position", "fx_rate from reference_rate", with_(POSITION, fx_rate=MISSING, reference_rate=83.2))
    case("position", "fx_rate None does not fall back", with_(POSITION, fx_rate=None, reference_rate=83.2))
    case("position", "no fx_rate at all", with_(POSITION, fx_rate=MISSING))
    case("position", "no multiplier", with_(POSITION, multiplier=MISSING))
    for name in ("instrument_type", "expiry", "underlying_symbol", "segment"):
        for label, value in TEXTS:
            register = SURROGATE if name == "instrument_type" and label == "lone surrogate" else None
            case("position", f"{name} {label}", with_(POSITION, **{name: value}), register=register)
    case("position", "option_type alias", with_(POSITION, instrument_type=MISSING, option_type=" pe "))
    case(
        "position", "blank instrument_type falls to option_type", with_(POSITION, instrument_type="", option_type="pe")
    )
    case("position", "dotted i option type", with_(POSITION, instrument_type="ı"))
    case("position", "sharp s option type", with_(POSITION, instrument_type="ß"))
    case("position", "expiry_date alias", with_(POSITION, expiry=MISSING, expiry_date="2024-10-31"))
    case("position", "underlying alias", with_(POSITION, underlying="NIFTY 50"))
    case("position", "a bare minimum", {"quantity": "0"})


HOLDING = {
    "isin": "INE245A01021",
    "cnc_used_quantity": 0,
    "collateral_type": "WC",
    "company_name": "TATA POWER CO. LTD.",
    "haircut": 0.2,
    "product": "D",
    "quantity": 36,
    "tradingsymbol": "TATAPOWER",
    "trading_symbol": "TATAPOWER",
    "last_price": 239.4,
    "close_price": 238.8,
    "pnl": -114.18,
    "day_change": 0.6,
    "day_change_percentage": 0.25,
    "instrument_token": "NSE_EQ|INE245A01021",
    "average_price": 242.57,
    "collateral_quantity": 0,
    "collateral_update_quantity": 0,
    "t1_quantity": 0,
    "exchange": "NSE",
}


def _record_holdings() -> None:
    case("holding", "an equity holding", HOLDING)
    _record_common("holding", HOLDING)
    for name in ("quantity", "average_price", "last_price", "pnl", "t1_quantity", "close_price"):
        for label, value in NUMBERS:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
    for name in ("quantity", "close_price", "t1_quantity"):
        case("holding", f"no {name}", with_(HOLDING, **{name: MISSING}))
    case("holding", "a BSE holding", with_(HOLDING, exchange="BSE", instrument_token="BSE_EQ|INE245A01021"))
    case("holding", "fx_rate from reference_rate", with_(HOLDING, reference_rate="83.2"))
    case("holding", "a multiplier", with_(HOLDING, multiplier=[1]))
    case("holding", "a bare minimum", {"quantity": 1})


TRADE = {
    "exchange": "NSE",
    "product": "D",
    "trading_symbol": "GOLDBEES",
    "tradingsymbol": "GOLDBEES",
    "instrument_token": "NSE_EQ|INF204KB17I5",
    "order_type": "LIMIT",
    "transaction_type": "BUY",
    "quantity": 1,
    "exchange_order_id": "1000000000100101",
    "order_id": "170803000000123",
    "exchange_timestamp": "03-Aug-2017 15:03:42",
    "average_price": 44.4,
    "trade_id": "50091602",
    "order_ref_id": "udapi-aqwsed14356",
    "order_timestamp": "03-Aug-2017 15:03:42",
}


def _record_trades() -> None:
    case("trade", "an equity fill", TRADE)
    _record_common("trade", TRADE)
    for name in ("quantity", "average_price", "price"):
        for label, value in NUMBERS:
            case("trade", f"{name} {label}", with_(TRADE, **{name: value}))
    case("trade", "price from price", with_(TRADE, average_price=MISSING, price="44.5"))
    case("trade", "blank average falls to price", with_(TRADE, average_price="", price=44))
    case("trade", "None average does not fall to price", with_(TRADE, average_price=None, price=44))
    case("trade", "no price", with_(TRADE, average_price=MISSING))
    case("trade", "no quantity", with_(TRADE, quantity=MISSING))
    for name in ("order_id", "transaction_type", "exchange_timestamp"):
        for label, value in TEXTS:
            case("trade", f"{name} {label}", with_(TRADE, **{name: value}))
    case("trade", "timestamp from order_timestamp", with_(TRADE, exchange_timestamp=MISSING))
    case("trade", "no timestamp", with_(TRADE, exchange_timestamp=MISSING, order_timestamp=MISSING))
    case("trade", "copied multiplier and fx_rate", with_(TRADE, multiplier="1", fx_rate=float("nan")))
    case("trade", "fx_rate from reference_rate", with_(TRADE, reference_rate=Decimal("83.2")))
    case("trade", "a bare minimum", {"quantity": 1, "price": 2})


AMOUNTS: list[tuple[str, Any]] = [
    ("int", 1500),
    ("float", 1500.25),
    ("negative float", -12.5),
    ("text", "1500.25"),
    ("words", "abc"),
    ("blank", ""),
    ("none", None),
    ("true", True),
    ("false", False),
    ("list", [1]),
    ("dict", {"a": 1}),
    ("nan float", float("nan")),
    ("inf float", float("inf")),
    ("nan text", "nan"),
    ("infinity text", "-Infinity"),
    ("underscore text", "1_500"),
    ("full-width digits", "１５"),
    ("padded text", " 15 "),
    ("int beyond 64 bits", 10**30),
    ("int past a float", 10**400),
    ("int too long to print", 10**5000),
    ("list with a long int", [10**5000]),
    ("dict with a long int", {"a": 10**5000}),
    ("decimal object", Decimal("1.5")),
    ("int subclass", Side.BUY),
    ("str subclass", Text("15")),
    ("tuple", (1, 2)),
    ("lone surrogate", "1\udc005"),
    ("float text past a float", "1e400"),
]


def _foreign(value: Any) -> bool:
    """Whether Python reads ``value`` through methods Rust does not run."""
    return type(value) in (Decimal, Side, Text, OrderedDict)


def _record_margins() -> None:
    case(
        "margin",
        "a margin answer",
        {
            "status": "success",
            "data": {
                "margins": [{"equity_margin": 0, "total_margin": 2650.5}],
                "required_margin": 2650.5,
                "final_margin": 2600,
            },
        },
    )
    case("margin", "data without an envelope", {"required_margin": "10", "final_margin": "9"})
    case("margin", "no margins", {"status": "success", "data": {}})
    case("margin", "data None", {"status": "success", "data": None})
    case("margin", "data a list", {"status": "success", "data": [1]})
    case("margin", "data a str", {"data": "x"})
    case("margin", "not a dict", ["x"])
    case("margin", "None", None)
    case("margin", "an int", 1)
    case("margin", "an empty dict", {})
    case("margin", "an OrderedDict envelope", OrderedDict(data={"required_margin": 1}), register=SUBCLASS)
    case("margin", "an OrderedDict data", {"data": OrderedDict(required_margin=1)}, register=SUBCLASS)
    case("margin", "an int-keyed envelope", {1: 2, "data": {"required_margin": 1}})
    case("margin", "an int-keyed data", {"data": {1: 2, "final_margin": 3}})
    case("margin", "a surrogate key", {"data": {"x\udc80": 2, "final_margin": 3}})
    for name in ("required_margin", "final_margin"):
        for label, value in AMOUNTS:
            case("margin", f"{name} {label}", {"status": "success", "data": {name: value}})
    case("margin", "nested 100 deep", {"data": {"required_margin": make({"make": "nested_list", "arg": 100})}})


V3_FUNDS = {
    "available_to_trade": {
        "total": 125000.5,
        "cash_available_to_trade": {
            "total": 100000.5,
            "cash": {"opening_balance": 90000.0, "payin": 10000.5},
            "margin_used": {"total": 2500.25, "span": 2000, "exposure": 500.25},
        },
        "pledge_available_to_trade": {
            "total": 25000,
            "margin_used": {"total": 1000},
        },
    },
}

V2_FUNDS = {
    "commodity": {"used_margin": 0, "available_margin": 0},
    "equity": {
        "used_margin": 120.5,
        "payin_amount": 0,
        "span_margin": 0,
        "adhoc_margin": 0,
        "notional_cash": 0,
        "available_margin": 19.8,
        "exposure_margin": 0,
    },
}


def _v3(**changes: Any) -> dict[str, Any]:
    """A V3 answer with fields of the breakdown changed by path (``a__b``)."""
    data = json.loads(json.dumps(V3_FUNDS))
    for path, value in changes.items():
        node = data["available_to_trade"]
        parts = path.split("__")
        for part in parts[:-1]:
            node = node[part]
        if value is MISSING:
            node.pop(parts[-1], None)
        else:
            node[parts[-1]] = value
    return {"status": "success", "data": data}


def _record_funds() -> None:
    case("funds", "a V3 answer", {"status": "success", "data": V3_FUNDS})
    case("funds", "a V2 answer", {"status": "success", "data": V2_FUNDS})
    case("funds", "V3 data without an envelope", V3_FUNDS)
    case("funds", "V2 data without an envelope", V2_FUNDS)
    case("funds", "data None", {"status": "success", "data": None})
    case("funds", "data a list", {"status": "success", "data": [V2_FUNDS]})
    case("funds", "data a str", {"data": "x"})
    case("funds", "not a dict", [V2_FUNDS])
    case("funds", "None", None)
    case("funds", "an empty dict", {})
    case("funds", "no equity", {"data": {"commodity": {}}})
    case("funds", "equity None", {"data": {"equity": None}})
    case("funds", "equity a list", {"data": {"equity": [1]}})
    case("funds", "available_to_trade None", {"data": {"available_to_trade": None, "equity": V2_FUNDS["equity"]}})
    case("funds", "available_to_trade a list", {"data": {"available_to_trade": [1], "equity": V2_FUNDS["equity"]}})
    case("funds", "available_to_trade empty", {"data": {"available_to_trade": {}}})
    case("funds", "an OrderedDict envelope", OrderedDict(data=V2_FUNDS), register=SUBCLASS)
    case("funds", "an OrderedDict data", {"data": OrderedDict(V2_FUNDS)}, register=SUBCLASS)
    case("funds", "an OrderedDict equity", {"data": {"equity": OrderedDict(V2_FUNDS["equity"])}}, register=SUBCLASS)
    case("funds", "an OrderedDict breakdown", {"data": {"available_to_trade": OrderedDict(total=5)}}, register=SUBCLASS)
    case("funds", "an int-keyed data", {"data": {1: 2, "equity": V2_FUNDS["equity"]}})
    for name in ("available_margin", "used_margin"):
        for label, value in AMOUNTS:
            equity = with_(V2_FUNDS["equity"], **{name: value})
            case(
                "funds",
                f"V2 {name} {label}",
                {"data": {"equity": equity}},
                register=SUBCLASS if _foreign(value) else None,
            )
        case("funds", f"V2 no {name}", {"data": {"equity": with_(V2_FUNDS["equity"], **{name: MISSING})}})
    for path in (
        "total",
        "cash_available_to_trade__margin_used__total",
        "pledge_available_to_trade__margin_used__total",
        "cash_available_to_trade__cash__opening_balance",
    ):
        for label, value in AMOUNTS:
            # The opening balance is only written as text, never added.
            summed = not path.endswith("opening_balance")
            register = SUBCLASS if summed and _foreign(value) else None
            case("funds", f"V3 {path} {label}", _v3(**{path: value}), register=register)
        case("funds", f"V3 no {path}", _v3(**{path: MISSING}))
    for path in (
        "cash_available_to_trade",
        "pledge_available_to_trade",
        "cash_available_to_trade__margin_used",
        "pledge_available_to_trade__margin_used",
        "cash_available_to_trade__cash",
    ):
        for label, value in (("missing", MISSING), ("none", None), ("a list", [1]), ("a str", "x")):
            case("funds", f"V3 {path} {label}", _v3(**{path: value}))
        inner = {"total": 7, "opening_balance": 8}
        subclass = OrderedDict(margin_used=inner, cash=inner) if path.endswith("_to_trade") else OrderedDict(inner)
        case("funds", f"V3 {path} an OrderedDict", _v3(**{path: subclass}), register=SUBCLASS)
    case(
        "funds",
        "V3 margin used sums to a float",
        _v3(cash_available_to_trade__margin_used__total=0.1, pledge_available_to_trade__margin_used__total=0.2),
    )
    case(
        "funds",
        "V3 margin used overflows a float",
        _v3(cash_available_to_trade__margin_used__total=1e308, pledge_available_to_trade__margin_used__total=1e308),
    )
    case("funds", "V2 total overflows a float", {"data": {"equity": {"available_margin": 1e308, "used_margin": 1e308}}})
    case("funds", "V2 total of nan and a number", {"data": {"equity": {"available_margin": "nan", "used_margin": 1}}})
    case("funds", "V2 negative zero", {"data": {"equity": {"available_margin": -0.0, "used_margin": -0.0}}})
    case("funds", "both shapes, V3 wins", {"data": {**V3_FUNDS, **V2_FUNDS}})


HISTORY_ROW = {
    "exchange": "NSE",
    "segment": "EQ",
    "option_type": "",
    "quantity": 1,
    "amount": 2500.5,
    "trade_id": "55555555",
    "trade_date": "2023-04-01",
    "transaction_type": "BUY",
    "scrip_name": "RELIANCE INDUSTRIES LTD",
    "strike_price": "0",
    "price": "2500.50",
    "expiry": "",
    "instrument_token": "NSE_EQ|INE002A01018",
    "isin": "INE002A01018",
}


def _record_trade_history() -> None:
    case("trade_history", "one row", {"status": "success", "data": [HISTORY_ROW]})
    case("trade_history", "two rows", {"status": "success", "data": [HISTORY_ROW, with_(HISTORY_ROW, trade_id=7)]})
    case("trade_history", "no rows", {"status": "success", "data": []})
    case("trade_history", "no data", {"status": "success"})
    case("trade_history", "data None", {"data": None})
    case("trade_history", "data a dict", {"data": HISTORY_ROW})
    case("trade_history", "data a tuple", {"data": (HISTORY_ROW,)})
    case("trade_history", "not a dict", [HISTORY_ROW])
    case("trade_history", "None", None)
    case("trade_history", "an empty dict", {})
    case("trade_history", "an OrderedDict envelope", OrderedDict(data=[HISTORY_ROW]), register=SUBCLASS)
    case("trade_history", "an OrderedDict row", {"data": [OrderedDict(HISTORY_ROW)]}, register=SUBCLASS)
    case("trade_history", "rows that are not dicts skipped", {"data": [1, "x", None, [HISTORY_ROW], HISTORY_ROW]})
    case("trade_history", "an int-keyed row", {"data": [{1: 2, "trade_id": "9"}]})
    case("trade_history", "an empty row", {"data": [{}]})
    case("trade_history", "symbol over scrip_name", {"data": [with_(HISTORY_ROW, symbol="RELIANCE")]})
    case("trade_history", "symbol None kept", {"data": [with_(HISTORY_ROW, symbol=None)]})
    case("trade_history", "no symbol or scrip_name", {"data": [with_(HISTORY_ROW, scrip_name=MISSING)]})
    for name in (
        "trade_id",
        "quantity",
        "price",
        "amount",
        "trade_date",
        "isin",
        "instrument_token",
        "exchange",
        "segment",
        "transaction_type",
        "scrip_name",
    ):
        for label, value in AMOUNTS[::2] + [("missing", MISSING)]:
            case("trade_history", f"{name} {label}", {"data": [with_(HISTORY_ROW, **{name: value})]})
    case("trade_history", "a long int in the second row", {"data": [HISTORY_ROW, with_(HISTORY_ROW, amount=10**5000)]})
    case("trade_history", "rows nested too deep", {"data": make({"make": "nested_list", "arg": 130})})


def main() -> None:
    for record in (
        _record_orders,
        _record_positions,
        _record_holdings,
        _record_trades,
        _record_margins,
        _record_funds,
        _record_trade_history,
    ):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/upstox_reads.py",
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
