"""Record golden vectors for flinttrade-core's Delta Exchange account reads.

``flinttrade_core::brokers::delta_reads`` reads Delta Exchange's order rows,
positions, fills and wallet balances the way the gateway's ``from_order``,
``from_position``, ``from_fill`` and ``funds_from_wallets`` (in
``delta_mapping``) did in Python. This script builds made-up Delta records in
the shapes the Delta v2 API answers with, and many broken ones (missing
fields, blanks, ``None``, wrong types, counts as text, ints and floats, signs,
leading zeros, counts too long for Python to write, ``nan`` and ``inf``,
foreign objects, unknown sides, states and order types), runs each through
the Python function and writes::

    crates/core/tests/vectors/brokers/delta_reads.json

Each case holds ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": code}`` for what it raised, with the refused ``value``
for a mapping refusal), which the Rust port must give too. Values are written
as ``flinttrade_native.tagged`` JSON, so a ``nan``, a 5000-digit int or a
``Decimal`` crosses as what it was. A tag with an ``id`` also carries a hint
(``hint``) the Python replay test uses to build the object again.

Python's ``str()`` of a list, a dict or a foreign object is left to Python by
the Rust reads (a ``str_of`` tag the binding writes), so the Rust replay test
takes any text for it; the Python replay test compares it exactly.

A case where Rust deliberately differs names its Known-failures register row
(docs/RUST.md) under ``register`` and holds the Rust answer as ``expected``,
which this script takes from ``flinttrade_native.delta_read``.

The gateway's four functions now call the Rust port, so this recorder must be
run against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/delta_reads.py
"""

from __future__ import annotations

import json
from collections import OrderedDict
from decimal import Decimal, Overflow
from enum import IntEnum
from pathlib import Path
from types import MappingProxyType
from typing import Any

import flinttrade_native
from flinttrade_native import tagged

from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
from flinttrade_gateway.brokers import delta_mapping as M
from flinttrade_gateway.brokers._native_map import BrokerValueRefused

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "delta_reads.json"

FUNCTIONS = {
    "order": M.from_order,
    "position": M.from_position,
    "fill": M.from_fill,
    "funds": M.funds_from_wallets,
}

MISSING = object()

SUBCLASS = "delta-reads-builtin-subclass"
SURROGATE = "delta-reads-unpaired-surrogate"
SIDE_TEXT = "delta-reads-side-refusal-text"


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
    if name == "mapping_proxy":
        return MappingProxyType(arg)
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
    if kind is MappingProxyType:
        return {"make": "mapping_proxy", "arg": dict(obj)}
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
        return tagged.decode(flinttrade_native.delta_read(kind, text), objects)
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
    rust = tag(rust_answer(kind, record), objects, known)
    if register is None and _has_foreign(record) and not _agrees(rust, entry["python"]):
        # A subclass of a built-in type (or a Decimal or tuple) is foreign to
        # the Rust reads: they cannot ask it for its truth, its text or its
        # value, and the Python read's deepcopy made a new object of it.
        register = SUBCLASS
    if register is not None:
        entry["expected"] = rust
        entry["register"] = register
    CASES.append(entry)


def _has_foreign(node: Any) -> bool:
    """Whether a record holds an object the tagged JSON carries as foreign."""
    kind = type(node)
    if kind in (list, dict):
        items = node.items() if kind is dict else enumerate(node)
        return any(_has_foreign(key) or _has_foreign(item) for key, item in items)
    return isinstance(node, (Decimal, tuple, dict, IntEnum)) or (isinstance(node, str) and kind is not str)


def _canonical(node: Any) -> Any:
    """Every dict, plain object or ``dict`` tag, as its ordered items; hints dropped."""
    if type(node) is list:
        return [_canonical(item) for item in node]
    if type(node) is not dict:
        return node
    kind = node.get(tagged.TAG)
    if kind is None:
        return {tagged.TAG: "dict", "items": [[tagged._unescape_key(k), _canonical(v)] for k, v in node.items()]}
    if kind == "dict":
        return {tagged.TAG: "dict", "items": [_canonical(item) for item in node["items"]]}
    return {key: value for key, value in node.items() if key != "hint"}


def _agrees(got: Any, want: Any) -> bool:
    """The Rust replay test's comparison: a ``str_of`` tag agrees with any text."""
    got, want = _canonical(got), _canonical(want)

    def same(g: Any, w: Any) -> bool:
        if type(g) is dict and g.get(tagged.TAG) == "str_of":
            return type(w) is str or (type(w) is dict and w.get(tagged.TAG) == "str_of")
        if type(g) is list and type(w) is list:
            return len(g) == len(w) and all(same(a, b) for a, b in zip(g, w, strict=True))
        if type(g) is dict and type(w) is dict:
            return g.keys() == w.keys() and all(same(g[k], w[k]) for k in g)
        return type(g) is type(w) and g == w

    return same(got, want)


def with_(base: dict[str, Any], **changes: Any) -> dict[str, Any]:
    out = dict(base)
    for key, value in changes.items():
        if value is MISSING:
            out.pop(key, None)
        else:
            out[key] = value
    return out


# Values a contract count may hold, good and bad.
COUNTS: list[tuple[str, Any]] = [
    ("int", 5),
    ("one", 1),
    ("zero int", 0),
    ("negative int", -5),
    ("text", "5"),
    ("zero text", "0"),
    ("leading zeros", "007"),
    ("all zeros", "000"),
    ("negative text", "-5"),
    ("negative zero text", "-0"),
    ("double minus", "--5"),
    ("minus only", "-"),
    ("plus sign", "+5"),
    ("padded text", " 5"),
    ("trailing space", "5 "),
    ("decimal text", "5.0"),
    ("exponent text", "5e2"),
    ("underscore text", "1_000"),
    ("arabic-indic digits", "٥"),
    ("full-width digits", "５"),
    ("superscript two", "²"),
    ("blank", ""),
    ("spaces", "  "),
    ("words", "abc"),
    ("none", None),
    ("true", True),
    ("false", False),
    ("float", 5.0),
    ("nan float", float("nan")),
    ("list", [5]),
    ("dict", {"n": 5}),
    ("int beyond 64 bits", 10**30),
    ("negative int beyond 64 bits", -(10**30)),
    ("text beyond 64 bits", "1" * 30),
    ("4300 digits", "9" * 4300),
    ("4301 digits", "9" * 4301),
    ("4300 digits with leading zeros", "0" * 4299 + "7"),
    ("4301 digits with leading zeros", "0" * 4300 + "7"),
    ("signed 4300 digits", "-" + "9" * 4300),
    ("int too long to print", 10**5000),
    ("decimal object", Decimal(5)),
    ("int subclass", Side.BUY),
    ("str subclass", Text("5")),
    ("lone surrogate", "5\udc80"),
]

# Values a text field may hold.
TEXTS: list[tuple[str, Any]] = [
    ("text", "BTCUSD"),
    ("blank", ""),
    ("spaces", "  "),
    ("none", None),
    ("int", 27),
    ("zero int", 0),
    ("float", 1.5),
    ("zero float", 0.0),
    ("negative zero float", -0.0),
    ("nan float", float("nan")),
    ("inf float", float("-inf")),
    ("true", True),
    ("false", False),
    ("list", ["A"]),
    ("empty list", []),
    ("dict", {"a": 1}),
    ("empty dict", {}),
    ("int beyond 64 bits", 10**30),
    ("int too long to print", 10**5000),
    ("decimal object", Decimal("1.50")),
    ("decimal zero", Decimal("0.00")),
    ("int subclass", Side.BUY),
    ("str subclass", Text("BTC")),
    ("empty str subclass", Text("")),
    ("tuple", (1,)),
    ("empty tuple", ()),
    ("lone surrogate", "B\udc80"),
    ("devanagari", "बिटकॉइन"),
]

SIDES: list[tuple[str, Any]] = [
    ("buy", "buy"),
    ("sell", "sell"),
    ("BUY", "BUY"),
    ("Sell", "Sell"),
    ("padded buy", " buy"),
    ("b", "b"),
    ("long", "long"),
    ("blank", ""),
    ("spaces", "  "),
    ("no-break space", "\xa0"),
    ("none", None),
    ("zero", 0),
    ("false", False),
    ("one", 1),
    ("true", True),
    ("float", 1.5),
    ("nan float", float("nan")),
    ("list", ["buy"]),
    ("empty list", []),
    ("dict", {"side": "buy"}),
    ("int too long to print", 10**5000),
    ("str subclass", Text("buy")),
    ("empty str subclass", Text("")),
    ("decimal object", Decimal(1)),
    ("lone surrogate", "b\udc80"),
    ("dotted i", "buİ"),
]

STATES = (
    "open",
    "pending",
    "cancelled",
    "canceled",
    "closed",
    "OPEN",
    "Closed",
    " open",
    "",
    "rejected",
    None,
    1,
    ["open"],
)

ORDER_TYPES = (
    "limit_order",
    "market_order",
    "stop_market_order",
    "stop_limit_order",
    "LIMIT_ORDER",
    "limit",
    "",
    None,
    0,
    1,
    ["limit_order"],
    "l\udc80",
)

STOP_TYPES = (
    "stop_loss_order",
    "take_profit_order",
    "STOP_LOSS_ORDER",
    "trailing_stop",
    "",
    None,
    0,
    False,
    1,
    ["stop_loss_order"],
    [],
    "s\udc80",
)

PRICES: list[tuple[str, Any]] = [
    ("text", "65000.5"),
    ("zero text", "0"),
    ("int", 65000),
    ("zero int", 0),
    ("float", 65000.5),
    ("zero float", 0.0),
    ("nan float", float("nan")),
    ("inf float", float("inf")),
    ("blank", ""),
    ("spaces", " "),
    ("none", None),
    ("false", False),
    ("true", True),
    ("list", [1]),
    ("empty list", []),
    ("dict", {"p": 1}),
    ("int too long to print", 10**5000),
    ("decimal object", Decimal("1.0")),
    ("str subclass", Text("")),
    ("lone surrogate", "6\udc80"),
]

ORDER = {
    "id": 1700000001,
    "product_id": 27,
    "product_symbol": "BTCUSD",
    "side": "buy",
    "size": 10,
    "unfilled_size": 4,
    "state": "open",
    "order_type": "limit_order",
    "stop_order_type": None,
    "limit_price": "65000.5",
    "stop_price": None,
    "average_fill_price": "64999.0",
    "created_at": "2026-06-12T03:45:00Z",
    "client_order_id": "flint-1",
    "meta_data": {"pnl": "0", "source": "api"},
    "reduce_only": False,
    "time_in_force": "gtc",
}


def _record_orders() -> None:
    case("order", "an open, partly filled limit order", ORDER)
    for name in ("id", "product_symbol"):
        for label, value in TEXTS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
        case("order", f"no {name}", with_(ORDER, **{name: MISSING}))
    for label, value in SIDES:
        register = SIDE_TEXT if type(value) in (list, dict) and value else None
        case("order", f"side {label}", with_(ORDER, side=value), register=register)
    case("order", "no side", with_(ORDER, side=MISSING))
    for state in STATES:
        case("order", f"state {state!r}", with_(ORDER, state=state))
        case("order", f"state {state!r}, nothing unfilled", with_(ORDER, state=state, unfilled_size=0))
        case(
            "order",
            f"state {state!r}, nothing unfilled, no size",
            with_(ORDER, state=state, unfilled_size=0, size=MISSING),
        )
    case("order", "state str subclass closed", with_(ORDER, state=Text("closed"), unfilled_size=0))
    case("order", "state str subclass open", with_(ORDER, state=Text("open")))
    case("order", "no state", with_(ORDER, state=MISSING))
    for order_type in ORDER_TYPES:
        for stop in STOP_TYPES:
            case(
                "order",
                f"order_type {order_type!r} stop {stop!r}",
                with_(ORDER, order_type=order_type, stop_order_type=stop),
            )
    case("order", "no order_type", with_(ORDER, order_type=MISSING))
    case("order", "no stop_order_type", with_(ORDER, stop_order_type=MISSING))
    for label, value in TEXTS:
        case("order", f"order_type {label}", with_(ORDER, order_type=value))
        case("order", f"stop_order_type {label}", with_(ORDER, stop_order_type=value))
    for name in ("size", "unfilled_size"):
        for label, value in COUNTS:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
        case("order", f"no {name}", with_(ORDER, **{name: MISSING}))
    case("order", "no counts", with_(ORDER, size=MISSING, unfilled_size=MISSING))
    for size, unfilled in (
        (10, 10),
        (10, 11),
        ("10", "0"),
        ("10", "010"),
        ("1" * 30, "1"),
        ("1" * 30, "1" * 31),
        ("9" * 4300, "0"),
        ("9" * 4300, "9" * 4300),
        (5, 0),
        (0, 0),
    ):
        for state in ("closed", "open"):
            case(
                "order",
                f"size {size!r:.20} unfilled {unfilled!r:.20} {state}",
                with_(ORDER, size=size, unfilled_size=unfilled, state=state),
            )
    for name in ("limit_price", "stop_price", "average_fill_price"):
        for label, value in PRICES:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
        case("order", f"no {name}", with_(ORDER, **{name: MISSING}))
    for label, value in TEXTS:
        case("order", f"product_id {label}", with_(ORDER, product_id=value))
    case("order", "no product_id", with_(ORDER, product_id=MISSING))
    case(
        "order",
        "a market order with a stop loss",
        with_(ORDER, order_type="market_order", stop_order_type="stop_loss_order", stop_price="64000"),
    )
    case("order", "a closed order, all filled", with_(ORDER, state="closed", unfilled_size=0))
    case("order", "a cancelled order", with_(ORDER, state="cancelled", unfilled_size=10))
    case("order", "a sell order", with_(ORDER, side="sell"))
    case("order", "native keeps nested values", with_(ORDER, meta_data={"a": [1, {"b": float("nan")}], "c": None}))
    case("order", "native keeps a str subclass", with_(ORDER, client_order_id=Text("x")))
    case("order", "native keeps an OrderedDict", with_(ORDER, meta_data=OrderedDict(a=1)))
    case("order", "native keeps a decimal", with_(ORDER, meta_data=Decimal("1.5")))
    case("order", "native keeps an int-keyed dict", with_(ORDER, meta_data={1: "a", "b": 2}))
    case("order", "native keeps a long int", with_(ORDER, meta_data=10**5000))
    case("order", "an int-keyed row", {**ORDER, 1: "x"})
    case("order", "a surrogate key", {**ORDER, "k\udc80": 1})
    case("order", "a key spelt $py", with_(ORDER, **{"$py": "x"}))
    case("order", "key order kept", dict(reversed(list(ORDER.items()))))
    case("order", "an empty row", {})
    case("order", "only a size", {"size": 3})
    case("order", "not a dict", [ORDER])
    case("order", "None", None)
    case("order", "a str", "x")
    case("order", "an OrderedDict", OrderedDict(ORDER))
    case("order", "a mappingproxy", MappingProxyType(ORDER), register=SUBCLASS)


POSITION = {
    "product_id": 27,
    "product_symbol": "BTCUSD",
    "size": -3,
    "entry_price": "65000.5",
    "mark_price": "65100",
    "unrealized_pnl": "-300.0",
    "margin_mode": "isolated",
    "margin": "125.5",
    "liquidation_price": "70000",
    "realized_pnl": "0",
}


def _record_positions() -> None:
    case("position", "a short isolated position", POSITION)
    for label, value in COUNTS:
        case("position", f"size {label}", with_(POSITION, size=value))
    case("position", "no size", with_(POSITION, size=MISSING))
    for name in ("product_symbol", "margin_mode", "entry_price", "mark_price", "unrealized_pnl"):
        for label, value in TEXTS:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
        case("position", f"no {name}", with_(POSITION, **{name: MISSING}))
    for label, value in PRICES[::2]:
        case("position", f"entry_price {label} (price)", with_(POSITION, entry_price=value))
    for label, value in TEXTS[::3]:
        case("position", f"product_id {label}", with_(POSITION, product_id=value))
    case("position", "no product_id", with_(POSITION, product_id=MISSING))
    case("position", "native keeps a str subclass", with_(POSITION, margin=Text("1")))
    case("position", "native keeps nested values", with_(POSITION, margin={"a": [float("inf")]}))
    case("position", "an int-keyed row", {**POSITION, 2: None})
    case("position", "key order kept", dict(reversed(list(POSITION.items()))))
    case("position", "only a size", {"size": "0"})
    case("position", "an empty row", {})
    case("position", "not a dict", [POSITION])
    case("position", "None", None)
    case("position", "an OrderedDict", OrderedDict(POSITION))
    case("position", "a mappingproxy", MappingProxyType(POSITION), register=SUBCLASS)


FILL = {
    "id": 9001,
    "order_id": "1700000001",
    "product_id": 27,
    "product_symbol": "BTCUSD",
    "side": "sell",
    "size": 2,
    "price": "65010.5",
    "fill_type": "normal",
    "role": "taker",
    "commission": "0.65",
    "created_at": "2026-06-12T03:45:02Z",
}


def _record_fills() -> None:
    case("fill", "a taker fill", FILL)
    for label, value in COUNTS:
        case("fill", f"size {label}", with_(FILL, size=value))
    case("fill", "no size", with_(FILL, size=MISSING))
    for label, value in SIDES:
        register = SIDE_TEXT if type(value) in (list, dict) and value else None
        case("fill", f"side {label}", with_(FILL, side=value), register=register)
    case("fill", "no side", with_(FILL, side=MISSING))
    for name in ("order_id", "product_symbol", "price", "fill_type", "created_at"):
        for label, value in TEXTS:
            case("fill", f"{name} {label}", with_(FILL, **{name: value}))
        case("fill", f"no {name}", with_(FILL, **{name: MISSING}))
    for label, value in PRICES:
        case("fill", f"price {label} (price)", with_(FILL, price=value))
    for label, value in TEXTS[::2]:
        case("fill", f"id {label}", with_(FILL, id=value))
    case("fill", "no id", with_(FILL, id=MISSING))
    case("fill", "native keeps a str subclass", with_(FILL, role=Text("maker")))
    case("fill", "an int-keyed row", {**FILL, 3: 3})
    case("fill", "key order kept", dict(reversed(list(FILL.items()))))
    case("fill", "only a size", {"size": "1"})
    case("fill", "an empty row", {})
    case("fill", "not a dict", "fill")
    case("fill", "None", None)
    case("fill", "an OrderedDict", OrderedDict(FILL))
    case("fill", "a mappingproxy", MappingProxyType(FILL), register=SUBCLASS)


def wallet(symbol: Any, **fields: Any) -> dict[str, Any]:
    row = {
        "asset_id": 3,
        "asset_symbol": symbol,
        "available_balance": "1500.25",
        "blocked_margin": "200.5",
        "balance": "1700.75",
        "commission": "0",
    }
    return with_(row, **fields)


def _record_funds() -> None:
    case("funds", "one USD wallet", [wallet("USD")])
    case("funds", "an empty list", [])
    for label, value in (
        ("None", None),
        ("a dict", {"result": []}),
        ("a str", "USD"),
        ("a tuple", (wallet("USD"),)),
        ("an int", 1),
    ):
        case("funds", f"rows {label}", value)
    symbols = ("USD", "USDT", "INR", "BTC", "usd", " USD", "", None, 1, ["USD"])
    for first in symbols:
        for second in symbols:
            case(
                "funds", f"wallets {first!r} then {second!r}", [wallet(first, balance="1"), wallet(second, balance="2")]
            )
    case("funds", "INR before USDT before USD", [wallet("INR"), wallet("USDT"), wallet("USD", balance="3")])
    case("funds", "two USD wallets", [wallet("USD", balance="1"), wallet("USD", balance="2")])
    case("funds", "no asset_symbol", [wallet("USD", asset_symbol=MISSING)])
    for name in ("available_balance", "blocked_margin", "balance", "asset_symbol"):
        for label, value in TEXTS:
            case("funds", f"{name} {label}", [wallet("USD", **{name: value})])
        case("funds", f"no {name}", [wallet("USD", **{name: MISSING})])
    for label, value in PRICES[::2]:
        case("funds", f"balance {label} (price)", [wallet("USD", balance=value)])
    case("funds", "rows that are not dicts are dropped", [1, None, "USD", [wallet("USD")], wallet("BTC")])
    case("funds", "only rows that are not dicts", [1, "x", []])
    case("funds", "an int-keyed wallet", [{**wallet("USD"), 1: 2}])
    case("funds", "key order kept", [dict(reversed(list(wallet("USD").items())))])
    case("funds", "an empty wallet", [{}])
    case("funds", "an empty wallet and a USD wallet", [{}, wallet("USD")])
    case("funds", "a wallet keeps nested values", [wallet("USD", meta={"x": [float("nan")]})])
    case("funds", "a USD str subclass", [wallet("BTC"), wallet(Text("USD"))])
    case("funds", "an OrderedDict wallet", [OrderedDict(wallet("USD"))])
    case("funds", "an OrderedDict wallet after a plain one", [wallet("BTC"), OrderedDict(wallet("USD"))])


def main() -> None:
    for record in (_record_orders, _record_positions, _record_fills, _record_funds):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/delta_reads.py",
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
