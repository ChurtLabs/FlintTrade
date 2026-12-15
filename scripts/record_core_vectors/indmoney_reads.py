"""Record golden vectors for flinttrade-core's INDmoney account reads.

``flinttrade_core::brokers::indmoney_reads`` reads INDstocks' order book,
trade book, order fills, positions, holdings, funds and margin answer the way
the gateway's ``from_indmoney_order``, ``from_indmoney_trade``,
``from_indmoney_order_fill``, ``from_indmoney_tradebook_row``,
``from_indmoney_position``, ``from_indmoney_holding``, ``from_indmoney_funds``
and ``from_indmoney_margin`` (in ``indmoney_mapping``) did in Python. This
script builds made-up INDstocks records in the shapes the INDstocks API
answers with, and many broken ones (missing fields, blanks, ``None``, wrong
types, numbers as text, ints and floats, ``nan`` and ``inf``, huge values,
foreign objects, identifiers with spaces or separators, unknown exchanges,
segments and products, aliases that disagree, quantities that do not add up,
error envelopes), runs each through the Python function and writes::

    crates/core/tests/vectors/brokers/indmoney_reads.json

Each case holds ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": code}`` for what it raised), which the Rust port must
give too. Values are written as ``flinttrade_native.tagged`` JSON, so a
``nan``, a 30-digit int or a ``Decimal`` crosses as what it was. A tag with
an ``id`` also carries a hint (``hint``) the Python replay test uses to build
the object again. An order fill's input is the list ``[row, order_id]`` and a
position's ``[row, product]``.

Python's ``str()`` of a list, a dict or a foreign object is left to Python by
the Rust reads (a ``str_of`` tag the binding writes), so the Rust replay test
takes any text for it; the Python replay test compares it exactly.

A case where Rust deliberately differs names its Known-failures register row
(docs/RUST.md) under ``register`` and holds the Rust answer as ``expected``,
which this script takes from ``flinttrade_native.indmoney_read``.

The gateway's eight functions now call the Rust port, so this recorder must be
run against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/indmoney_reads.py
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
from flinttrade_gateway.brokers import indmoney_mapping as M
from flinttrade_gateway.brokers._native_map import BrokerValueRefused

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "indmoney_reads.json"

FUNCTIONS = {
    "order": M.from_indmoney_order,
    "trade": M.from_indmoney_trade,
    "order_fill": lambda pair: M.from_indmoney_order_fill(pair[0], order_id=pair[1]),
    "tradebook_row": M.from_indmoney_tradebook_row,
    "position": lambda pair: M.from_indmoney_position(pair[0], product=pair[1]),
    "holding": M.from_indmoney_holding,
    "funds": M.from_indmoney_funds,
    "margin": M.from_indmoney_margin,
}


class _Missing:
    """A field left out of a record; its repr keeps the case notes the same run to run."""

    def __repr__(self) -> str:
        return "missing"


MISSING = _Missing()

SUBCLASS = "indmoney-reads-builtin-subclass"
SURROGATE = "indmoney-reads-unpaired-surrogate"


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
    except M.IndMoneyMappingError as exc:
        assert str(exc).startswith("IndMoney API error: ")
        return {"error": "api_error"}
    except Overflow:
        return {"error": "decimal_overflow"}
    except OverflowError:
        return {"error": "float_overflow"}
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
        return tagged.decode(flinttrade_native.indmoney_read(kind, text), objects)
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
    ("whole text", "75"),
    ("whole text with zeros", "75.000"),
    ("padded text", " 75 "),
    ("negative text", "-3"),
    ("negative zero text", "-0"),
    ("exponent text", "1E+3"),
    ("zero with a large exponent", "0E+400"),
    ("exponent 308", "1e308"),
    ("exponent 309", "1e309"),
    ("dot only", "."),
    ("trailing dot", "75."),
    ("leading dot", ".5"),
    ("plus sign", "+75"),
    ("underscore text", "1_000"),
    ("comma text", "1,000"),
    ("full-width digits", "７５"),
    ("arabic-indic digits", "٧٥.٥"),
    ("words", "abc"),
    ("nan text", "NaN"),
    ("snan text", "sNaN"),
    ("infinity text", "-Infinity"),
    ("blank", ""),
    ("spaces", "   "),
    ("no-break space", "\xa0"),
    ("none", None),
    ("true", True),
    ("false", False),
    ("list", [75]),
    ("dict", {"value": 75}),
    ("nan float", float("nan")),
    ("inf float", float("inf")),
    ("int beyond 64 bits", 10**30),
    ("256 digits", "1" * 256),
    ("257 digits", "1" * 257),
    ("int of 257 digits", 10**256),
    ("int too long to print", 10**5000),
    ("decimal object", Decimal(75)),
    ("int subclass", Side.BUY),
    ("str subclass", Text("75")),
    ("huge exponent", "1e999999"),
    ("exponent out of range", "1e1000000000000000000"),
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

IDENTIFIERS: list[tuple[str, Any]] = [
    *TEXTS,
    ("hyphenated", "EQ-250612000001"),
    ("smart id", "GTT-1"),
    ("inner space", "A B"),
    ("ideographic space", "A　B"),
    ("slash", "A/B"),
    ("question mark", "A?B"),
    ("hash", "A#B"),
    ("backslash", "A\\B"),
    ("bell", "A\x07"),
    ("soft hyphen", "A\xadB"),
    ("private use", "A"),
    ("unassigned", "A͸"),
    ("int 0", 0),
]

PAIRS = (
    ("NSE", "EQUITY"),
    ("BSE", "EQUITY"),
    ("NSE", "DERIVATIVE"),
    ("BSE", "DERIVATIVE"),
    ("nse", "equity"),
    ("Bse", "Derivative"),
    ("MCX", "EQUITY"),
    ("NSE", "FNO"),
    ("NFO", "DERIVATIVE"),
    ("NSE", ""),
    ("", "EQUITY"),
    (" NSE", "EQUITY"),
    ("NSE", None),
    (None, "EQUITY"),
    (1, "EQUITY"),
    ("NSE", 1),
    ("NSE", MISSING),
    (MISSING, "EQUITY"),
    (MISSING, MISSING),
    ("N\udc80", "EQUITY"),
    ("NSE", "E\udc80"),
    ("nſe", "EQUITY"),
)

SEGMENTS = (
    "NSE_EQ",
    "BSE_EQ",
    "NSE_FNO",
    "BSE_FNO",
    "nse_eq",
    "Bse_Fno",
    "MCX_COMM",
    "NSE",
    "NSE_EQ ",
    "",
    "  ",
    None,
    1,
    ["NSE_EQ"],
    Text("NSE_EQ"),
    "N\udc80",
)

PRODUCTS = (
    "CNC",
    "INTRADAY",
    "MARGIN",
    "cnc",
    "intraday",
    "Margin",
    "MIS",
    "NRML",
    "MTF",
    "",
    " CNC",
    None,
    1,
    "C\udc80",
)


ORDER = {
    "id": "EQ-250612000001",
    "status": "SUCCESS",
    "name": "RELIANCE",
    "exchange": "NSE",
    "segment": "EQUITY",
    "txn_type": "BUY",
    "order_type": "LIMIT",
    "product": "CNC",
    "security_id": "2885",
    "requested_qty": 10,
    "traded_qty": 10,
    "requested_price": 2500.5,
    "traded_price": "2500.50",
    "validity": "DAY",
    "created_at": "2026-06-12 09:15:00",
    "updated_at": "2026-06-12 09:15:02",
    "remarks": "",
    "extra_info": "placed by API",
    "exch_order_id": "1100000000123456",
    "trigger_price": None,
    "trigger_limit_price": None,
    "sl_trigger_price": "",
}

STATUSES = (
    "SUCCESS",
    "CANCELLED",
    "PARTIALLY FILLED - CANCELLED",
    "EXPIRED",
    "PARTIALLY FILLED - EXPIRED",
    "PARTIALLY FILLED",
    "INITIATED",
    "QUEUED",
    "PROCESSING",
    "O-PENDING",
    "SL-PENDING",
    "PENDING",
    "MODIFIED",
    "CANCEL_PENDING",
    "CANCEL REQUESTED",
    "CANCELLATION-PENDING",
    "FAILED",
    "ABORTED",
    "success",
    " SUCCESS",
    "",
    "UNKNOWN",
)


def _record_orders() -> None:
    case("order", "a filled equity order", ORDER)
    for exchange, segment in PAIRS:
        case("order", f"exchange {exchange!r} segment {segment!r}", with_(ORDER, exchange=exchange, segment=segment))
    for product in PRODUCTS:
        case("order", f"product {product!r}", with_(ORDER, product=product))
    case("order", "no product", with_(ORDER, product=MISSING))
    for status in STATUSES:
        case("order", f"status {status!r}", with_(ORDER, status=status))
        case("order", f"smart {status!r}", with_(ORDER, status=status, id="GTT-77"))
    for label, value in TEXTS:
        case("order", f"status {label}", with_(ORDER, status=value))
    case("order", "no status", with_(ORDER, status=MISSING))
    for order_type in ("LIMIT", "MARKET", "GTT", "OCO", "TRIGGER", "limit", "", "SL"):
        case("order", f"order_type {order_type!r}", with_(ORDER, order_type=order_type))
    for name in ("name", "txn_type", "order_type"):
        for label, value in TEXTS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
        case("order", f"no {name}", with_(ORDER, **{name: MISSING}))
    for name in ("extra_info", "remarks", "created_at", "updated_at", "validity"):
        for label, value in TEXTS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    for name in ("id", "security_id", "exch_order_id"):
        for label, value in IDENTIFIERS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    case("order", "no id", with_(ORDER, id=MISSING))
    case("order", "id from order_id", with_(ORDER, id=MISSING, order_id="EQ-2"))
    case("order", "id from orderid", with_(ORDER, id=MISSING, orderid="EQ-3"))
    case("order", "ids agree", with_(ORDER, order_id="EQ-250612000001", orderid="EQ-250612000001"))
    case("order", "ids disagree", with_(ORDER, order_id="EQ-2"))
    case("order", "id None, order_id kept", with_(ORDER, id=None, order_id="EQ-2"))
    case("order", "id blank, order_id kept", with_(ORDER, id="", order_id="EQ-2"))
    case("order", "a bad later alias", with_(ORDER, orderid="A B"))
    case("order", "exchange_order_id alias", with_(ORDER, exch_order_id=MISSING, exchange_order_id="X1"))
    case("order", "exchange ids disagree", with_(ORDER, exchange_order_id="X1"))
    for name in ("requested_qty", "traded_qty"):
        for label, value in NUMBERS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    for label, value in NUMBERS[::2]:
        case("order", f"quantity alias {label}", with_(ORDER, requested_qty=MISSING, quantity=value))
        case("order", f"filled alias {label}", with_(ORDER, traded_qty=MISSING, filled_quantity=value))
    case("order", "quantities agree as decimals", with_(ORDER, quantity="10.0", filled_quantity=10.0))
    case("order", "quantities disagree", with_(ORDER, quantity=11))
    case("order", "filled quantities disagree", with_(ORDER, filled_quantity="9"))
    case("order", "filled above requested", with_(ORDER, traded_qty=11))
    case("order", "filled below requested", with_(ORDER, traded_qty="4", status="O-PENDING"))
    case("order", "no quantities", with_(ORDER, requested_qty=MISSING, traded_qty=MISSING))
    case("order", "filled without requested", with_(ORDER, requested_qty=None, traded_qty=3))
    for name in (
        "requested_price",
        "traded_price",
        "trigger_price",
        "trigger_limit_price",
        "sl_trigger_price",
        "sl_limit_price",
        "tgt_trigger_price",
        "tgt_limit_price",
    ):
        for label, value in NUMBERS[:: 1 if name == "requested_price" else 3]:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    case("order", "not a dict", ["x"])
    case("order", "None", None)
    case("order", "an int-keyed dict", {**ORDER, 1: "x"})
    case("order", "a surrogate key", {**ORDER, "k\udc80": 1})
    case("order", "an OrderedDict", OrderedDict(ORDER))
    case("order", "an empty dict", {})
    case("order", "a key spelt $py", with_(ORDER, **{"$py": "x", "$py$": {"$py$$": 1}}))
    case("order", "key order kept", dict(reversed(list(ORDER.items()))))
    case(
        "order",
        "a derivative smart order",
        with_(ORDER, id="GTT-9", exchange="BSE", segment="DERIVATIVE", product="MARGIN", order_type="GTT"),
    )


TRADE = {
    "order_id": "EQ-250612000001",
    "trading_symbol": "RELIANCE",
    "transaction_type": "BUY",
    "trade_timestamp": "2026-06-12 09:15:01",
    "trade_id": "T-1",
    "exchange_segment": "NSE_EQ",
    "product_type": "CNC",
    "quantity": 10,
    "price": "2500.5",
}


def _record_trades() -> None:
    case("trade", "a populated equity trade", TRADE)
    for segment in SEGMENTS:
        case("trade", f"exchange_segment {segment!r}", with_(TRADE, exchange_segment=segment))
    case("trade", "no exchange_segment", with_(TRADE, exchange_segment=MISSING))
    for product in (*PRODUCTS, "  ", ["CNC"]):
        case("trade", f"product_type {product!r}", with_(TRADE, product_type=product))
    case("trade", "no product_type", with_(TRADE, product_type=MISSING))
    for name in ("trading_symbol", "transaction_type", "trade_timestamp", "trade_id"):
        for label, value in TEXTS:
            case("trade", f"{name} {label}", with_(TRADE, **{name: value}))
        case("trade", f"no {name}", with_(TRADE, **{name: MISSING}))
    for label, value in IDENTIFIERS:
        case("trade", f"order_id {label}", with_(TRADE, order_id=value))
    case("trade", "order id from orderid", with_(TRADE, order_id=MISSING, orderid="EQ-2"))
    case("trade", "order ids disagree", with_(TRADE, orderid="EQ-2"))
    case("trade", "no order id", with_(TRADE, order_id=MISSING))
    for name in ("quantity", "price"):
        for label, value in NUMBERS:
            case("trade", f"{name} {label}", with_(TRADE, **{name: value}))
        case("trade", f"no {name}", with_(TRADE, **{name: MISSING}))
    case("trade", "not a dict", "x")
    case("trade", "an int-keyed dict", {**TRADE, 1: "x"})
    case("trade", "an OrderedDict", OrderedDict(TRADE))
    case("trade", "only an order id", {"orderid": "EQ-1"})
    case("trade", "key order kept", dict(reversed(list(TRADE.items()))))


FILL = {
    "order_id": "EQ-250612000001",
    "fill_id": 1,
    "exch_order_id": "1100000000123456",
    "trade_date": "2026-06-12 09:15:01",
    "quantity": 10,
    "price": 2500.5,
    "trade_serial_no": "1",
    "scrip_code": "NSE_2885",
    "remarks": "",
}

ORDER_IDS: list[tuple[str, Any]] = [
    ("the row's order", "EQ-250612000001"),
    ("another order", "EQ-2"),
    ("None", None),
    ("an int", 1),
    ("blank", ""),
    ("inner space", "EQ 1"),
    ("slash", "EQ/1"),
    ("lone surrogate", "EQ\udc80"),
    ("a list", ["EQ-250612000001"]),
]


def _fill_cases(kind: str, wrap: Any) -> None:
    case(kind, "a current fill", wrap(FILL))
    for name in ("fill_id", "quantity", "price"):
        for label, value in NUMBERS:
            case(kind, f"{name} {label}", wrap(with_(FILL, **{name: value})))
        case(kind, f"no {name}", wrap(with_(FILL, **{name: MISSING})))
    case(kind, "a fill id of 31 digits", wrap(with_(FILL, fill_id="1" + "0" * 30)))
    case(kind, "a fill id with an exponent", wrap(with_(FILL, fill_id="12E+2")))
    for name in ("exch_order_id", "order_id"):
        for label, value in IDENTIFIERS:
            case(kind, f"{name} {label}", wrap(with_(FILL, **{name: value})))
        case(kind, f"no {name}", wrap(with_(FILL, **{name: MISSING})))
    case(kind, "exchange_order_id alias", wrap(with_(FILL, exch_order_id=MISSING, exchange_order_id="X1")))
    case(kind, "exchange ids disagree", wrap(with_(FILL, exchange_order_id="X1")))
    case(kind, "order id from orderid", wrap(with_(FILL, order_id=MISSING, orderid="EQ-250612000001")))
    case(kind, "order ids disagree", wrap(with_(FILL, orderid="EQ-9")))
    for name in ("trade_date", "trade_serial_no", "scrip_code", "remarks"):
        for label, value in TEXTS:
            case(kind, f"{name} {label}", wrap(with_(FILL, **{name: value})))
        case(kind, f"no {name}", wrap(with_(FILL, **{name: MISSING})))
    case(kind, "not a dict", wrap([FILL]))
    case(kind, "an int-keyed dict", wrap({**FILL, 1: 2}))
    case(kind, "an OrderedDict", wrap(OrderedDict(FILL)))
    case(kind, "key order kept", wrap(dict(reversed(list(FILL.items())))))


def _record_fills() -> None:
    _fill_cases("tradebook_row", lambda row: row)
    _fill_cases("order_fill", lambda row: [row, "EQ-250612000001"])
    for label, order_id in ORDER_IDS:
        case("order_fill", f"bound to {label}", [FILL, order_id])
        case("order_fill", f"bound to {label}, no order id in the row", [with_(FILL, order_id=MISSING), order_id])
        case("order_fill", f"historical row bound to {label}", [TRADE, order_id])
    historical = with_(TRADE, trade_timestamp="2026-06-12 09:15:01")
    for name in ("fill_id", "exch_order_id", "trade_date"):
        case(
            "order_fill",
            f"historical row with {name} reads as a fill",
            [with_(historical, **{name: None}), "EQ-250612000001"],
        )
    case("order_fill", "historical row without its order id", [with_(TRADE, order_id=MISSING), "EQ-250612000001"])
    case("order_fill", "historical row with a bad segment", [with_(TRADE, exchange_segment="MCX"), "EQ-250612000001"])
    case("order_fill", "historical row with a negative price", [with_(TRADE, price=-1), "EQ-250612000001"])
    case("order_fill", "historical row, trade_timestamp None", [with_(TRADE, trade_timestamp=None), "EQ-250612000001"])
    case("order_fill", "a fill bound to a str subclass", [FILL, Text("EQ-250612000001")])
    case(
        "order_fill",
        "historical row bound to a str subclass",
        [TRADE, Text("EQ-250612000001")],
        register=SUBCLASS,
    )


POSITION = {
    "trading_symbol": "RELIANCE",
    "exchange_segment": "NSE_EQ",
    "net_quantity": 10,
    "security_id": "2885",
    "average_price": 2500.5,
    "last_traded_price": "2510",
    "pnl_absolute": 95,
}

POSITION_PRODUCTS: list[Any] = [
    "CNC",
    "MIS",
    "NRML",
    "cnc",
    "Nrml",
    "INTRADAY",
    "MARGIN",
    "",
    " CNC",
    None,
    1,
    "C\udc80",
    "ﬀ",
]


def _record_positions() -> None:
    def pos(row: Any, product: Any = "NRML") -> list[Any]:
        return [row, product]

    case("position", "a derivative position", pos(with_(POSITION, exchange_segment="NSE_FNO")))
    for product in POSITION_PRODUCTS:
        case("position", f"product {product!r}", pos(POSITION, product))
    case("position", "product str subclass", pos(POSITION, Text("CNC")))
    for segment in SEGMENTS:
        case("position", f"exchange_segment {segment!r}", pos(with_(POSITION, exchange_segment=segment)))
    case("position", "no exchange_segment", pos(with_(POSITION, exchange_segment=MISSING)))
    for name in ("trading_symbol", "security_id"):
        for label, value in TEXTS:
            case("position", f"{name} {label}", pos(with_(POSITION, **{name: value})))
        case("position", f"no {name}", pos(with_(POSITION, **{name: MISSING})))
    for name in ("net_quantity", "average_price", "last_traded_price", "pnl_absolute"):
        for label, value in NUMBERS[:: 1 if name == "net_quantity" else 2]:
            case("position", f"{name} {label}", pos(with_(POSITION, **{name: value})))
        case("position", f"no {name}", pos(with_(POSITION, **{name: MISSING})))
    case("position", "not a dict", pos(None))
    case("position", "an int-keyed dict", pos({**POSITION, 1: 2}))
    case("position", "an OrderedDict", pos(OrderedDict(POSITION)))
    case("position", "key order kept", pos(dict(reversed(list(POSITION.items())))))
    case("position", "a bad product beats a bad row", pos(None, "MTF"))


HOLDING = {
    "trading_symbol": "RELIANCE",
    "exchange_segment": "NSE_EQ",
    "quantity": 10,
    "security_id": "2885",
    "isin": "INE002A01018",
    "average_price": 2400,
    "last_traded_price": 2510.25,
    "pnl_absolute": "1102.5",
    "pnl_percent": "4.59",
}


def _record_holdings() -> None:
    case("holding", "an equity holding", HOLDING)
    for segment in SEGMENTS:
        case("holding", f"exchange_segment {segment!r}", with_(HOLDING, exchange_segment=segment))
    case("holding", "no exchange_segment", with_(HOLDING, exchange_segment=MISSING))
    for name in ("trading_symbol", "security_id", "isin"):
        for label, value in TEXTS:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
        case("holding", f"no {name}", with_(HOLDING, **{name: MISSING}))
    for name in ("quantity", "average_price", "last_traded_price", "pnl_absolute", "pnl_percent"):
        for label, value in NUMBERS[:: 1 if name == "quantity" else 2]:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
        case("holding", f"no {name}", with_(HOLDING, **{name: MISSING}))
    case("holding", "not a dict", [HOLDING])
    case("holding", "an int-keyed dict", {**HOLDING, 1: 2})
    case("holding", "an OrderedDict", OrderedDict(HOLDING))
    case("holding", "key order kept", dict(reversed(list(HOLDING.items()))))


FUNDS = {
    "sod_balance": 100000.5,
    "withdrawal_balance": 75000.25,
    "funds_added": 0,
    "funds_withdrawn": 0,
    "pledge_received": 0,
    "available_balance": {"cnc": 75000.25, "intraday": 375001.25, "margin": 75000.25},
}

AMOUNTS: list[tuple[str, Any]] = [
    ("int", 1500),
    ("float", 1500.25),
    ("negative float", -12.5),
    ("negative zero", -0.0),
    ("text", "1500.25"),
    ("words", "abc"),
    ("blank", ""),
    ("none", None),
    ("true", True),
    ("false", False),
    ("list", [1]),
    ("empty list", []),
    ("dict", {"a": 1}),
    ("empty dict", {}),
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
    ("decimal object", Decimal("1.5")),
    ("decimal zero", Decimal(0)),
    ("int subclass", Side.BUY),
    ("str subclass", Text("15")),
    ("tuple", (1, 2)),
    ("lone surrogate", "1\udc005"),
    ("float text past a float", "1e400"),
]

STATUS_VALUES: list[tuple[str, Any]] = [
    ("success", "success"),
    ("SUCCESS", "SUCCESS"),
    ("error", "error"),
    ("ERROR", "ERROR"),
    ("Error", "Error"),
    ("padded error", " error"),
    ("failure", "failure"),
    ("blank", ""),
    ("none", None),
    ("int", 1),
    ("list", ["error"]),
    ("int too long to print", 10**5000),
    ("lone surrogate", "error\udc80"),
]


def _envelopes(kind: str, data: dict[str, Any]) -> None:
    case(kind, "a success envelope", {"status": "success", "data": data})
    case(kind, "bare data", data)
    case(kind, "an envelope without status", {"data": data})
    for label, status in STATUS_VALUES:
        case(kind, f"status {label}", {"status": status, "data": data, "message": "Invalid token"})
    case(kind, "status str subclass", {"status": Text("ERROR"), "data": data}, register=SUBCLASS)
    for label, message in (
        ("text", "Invalid token"),
        ("blank", ""),
        ("none", None),
        ("missing", MISSING),
        ("int too long to print", 10**5000),
        ("a list", ["x"]),
    ):
        envelope = with_({"status": "error", "data": data}, message=message)
        case(kind, f"error with message {label}", envelope)
    case(kind, "error with a long int in the envelope", {"status": "error", "data": [10**5000]})
    case(kind, "error without data", {"status": "Error"})
    for label, value in (("list", [data]), ("none", None), ("text", "x"), ("int", 1), ("empty dict", {})):
        case(kind, f"data {label}", {"status": "success", "data": value})
    case(kind, "no data key", {"status": "success"})
    case(kind, "a list answer", [data])
    case(kind, "None", None)
    case(kind, "a str", "x")
    case(kind, "an int-keyed envelope", {"status": "success", "data": data, 1: 2})
    case(kind, "an int-keyed data", {"status": "success", "data": {**data, 1: 2}})
    case(kind, "an OrderedDict envelope", OrderedDict(status="success", data=data), register=SUBCLASS)
    case(kind, "an OrderedDict error envelope", OrderedDict(status="error", data=data), register=SUBCLASS)
    case(kind, "an OrderedDict data", {"status": "success", "data": OrderedDict(data)}, register=SUBCLASS)


def _record_funds() -> None:
    _envelopes("funds", FUNDS)
    for name in ("sod_balance", "withdrawal_balance"):
        for label, value in AMOUNTS:
            # Python adds such an amount through its own __float__; Rust reads 0.0.
            register = SUBCLASS if type(value) in (Decimal, Side, Text) and float(value) else None
            case("funds", f"{name} {label}", {"data": with_(FUNDS, **{name: value})}, register=register)
        case("funds", f"no {name}", {"data": with_(FUNDS, **{name: MISSING})})
    for sod, withdrawal in (
        (100.125, 0),
        (100.375, 0),
        (2.675, 0),
        (0.1, 0.2),
        (0.3, 0.1),
        (50, 100),
        (-0.0, 0.0),
        (0.0, -0.0),
        (-0.0, -0.0),
        (1e308, -1e308),
        ("inf", "inf"),
        ("inf", 0),
        (0, "inf"),
        ("nan", 1),
        (1e16 + 2, 0.005),
        (123456789.123456, 0.004),
        (1e-300, 0),
        (5e-3, 0),
        (1.5e-2, 0),
        (2.5e-2, 0),
    ):
        case(
            "funds",
            f"sod {sod!r} withdrawal {withdrawal!r}",
            {"data": with_(FUNDS, sod_balance=sod, withdrawal_balance=withdrawal)},
        )


MARGIN = {
    "total_margin": 12500.5,
    "span_margin": 9000,
    "exposure_margin": "3500.5",
    "available_balance": 75000.25,
    "insufficient_balance": 0,
    "brokerage": 20,
    "var_margin": 0,
    "delivery_margin": 0,
    "hedge_benefit": 0,
    "charges": {"brokerage": 20, "stt": 2.5},
}


def _record_margins() -> None:
    _envelopes("margin", MARGIN)
    for name in (
        "total_margin",
        "span_margin",
        "exposure_margin",
        "available_balance",
        "insufficient_balance",
        "brokerage",
        "var_margin",
        "delivery_margin",
        "hedge_benefit",
    ):
        for label, value in AMOUNTS[:: 1 if name in ("total_margin", "hedge_benefit") else 4]:
            case("margin", f"{name} {label}", {"data": with_(MARGIN, **{name: value})})
        case("margin", f"no {name}", {"data": with_(MARGIN, **{name: MISSING})})
    for label, value in AMOUNTS:
        register = SUBCLASS if type(value) is Decimal and not value else None
        case("margin", f"charges {label}", {"data": with_(MARGIN, charges=value)}, register=register)
    case("margin", "no charges", {"data": with_(MARGIN, charges=MISSING)})
    case("margin", "charges an OrderedDict", {"data": with_(MARGIN, charges=OrderedDict(a=1))})
    case("margin", "charges an empty OrderedDict", {"data": with_(MARGIN, charges=OrderedDict())}, register=SUBCLASS)


def main() -> None:
    for record in (
        _record_orders,
        _record_trades,
        _record_fills,
        _record_positions,
        _record_holdings,
        _record_funds,
        _record_margins,
    ):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/indmoney_reads.py",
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
