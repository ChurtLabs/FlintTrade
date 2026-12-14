"""Record golden vectors for flinttrade-core's Dhan account reads.

``flinttrade_core::brokers::dhan_reads`` reads Dhan's order book, positions,
holdings, trade book and fund limit the way the gateway's
``from_dhan_order``, ``from_dhan_position``, ``from_dhan_holding``,
``from_dhan_trade`` and ``from_dhan_funds`` did in Python. This script builds
made-up Dhan records in the shapes Dhan's API answers with, and many broken
ones (missing fields, blanks, ``None``, wrong types, numbers as text, ints and
floats, ``nan`` and ``inf``, huge values, foreign objects, sums that do not add
up), runs each through the Python function and writes::

    crates/core/tests/vectors/brokers/dhan_reads.json

Each case holds ``kind``, ``note``, ``input``, ``python`` (the Python answer,
or ``{"error": code, ...}`` for what it raised) and ``expected`` (what the
Rust port answers). Values are written as ``flinttrade_native.tagged`` JSON,
so a ``nan``, a 30-digit int or a ``Decimal`` crosses as what it was. A tag
with an ``id`` also carries a hint (``hint``) the Python replay test uses to
build the object again.

``expected`` equals ``python`` except that:

- a refused Dhan answer's display text (``text`` on ``dhan_api_rejection``)
  is made on the Python side, so it is left out of ``expected``;
- a fund-limit amount that is a list, a dict or a foreign object is answered
  as ``{"$py": "str_of", "value": ...}``: Python's ``str()`` of it, which the
  binding writes;
- a case where Rust deliberately differs names its Known-failures register
  row (docs/RUST.md) under ``register``.

The gateway's five functions now call the Rust port, so this recorder must be
run against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/dhan_reads.py
"""

from __future__ import annotations

import json
from collections import OrderedDict
from decimal import Decimal, InvalidOperation, Overflow
from enum import IntEnum
from pathlib import Path
from typing import Any

from flinttrade_native import tagged

from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
from flinttrade_gateway.brokers import dhan_mapping as M
from flinttrade_gateway.brokers._native_map import BrokerValueRefused

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "dhan_reads.json"

FUNCTIONS = {
    "order": M.from_dhan_order,
    "position": M.from_dhan_position,
    "holding": M.from_dhan_holding,
    "trade": M.from_dhan_trade,
    "funds": M.from_dhan_funds,
}

MISSING = object()


class Side(IntEnum):
    """An int subclass, which the reads treat as a foreign object."""

    BUY = 1


class Text(str):
    """A str subclass, which the reads treat as a foreign object."""

    __slots__ = ()


# Foreign objects the vectors use, rebuilt by the replay test from their hint.
def make(hint: dict[str, Any]) -> Any:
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


def _int_hint(value: int) -> dict[str, Any]:
    # An int too long to print is a power of ten here; its hex would be long.
    for exponent in (5000,):
        if value == 10**exponent:
            return {"make": "power_of_ten", "arg": exponent}
    return {"make": "int", "arg": hex(value)}


def hint_for(obj: Any) -> dict[str, Any]:
    kind = type(obj)
    if kind is float:
        return {"make": "float", "arg": repr(obj)}
    if kind is int:
        return _int_hint(obj)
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


def answer(kind: str, record: Any) -> tuple[dict[str, Any], dict[str, Any]]:
    """``(python, expected)`` for one case, before tagging."""
    try:
        result = FUNCTIONS[kind](record)
    except BrokerReadResponseInvalid:
        error = {"error": "broker_read_response_invalid"}
        return error, error
    except BrokerValueRefused as exc:
        error = {"error": exc.code, "value": exc.value}
        return error, error
    except M.DhanApiRejection as exc:
        error = {"error": "dhan_api_rejection", "broker_code": exc.broker_code, "broker_message": exc.broker_message}
        return {**error, "text": str(exc)}, error
    except Overflow:
        error = {"error": "decimal_overflow"}
        return error, error
    except ValueError as exc:
        if "integer string conversion" not in str(exc):
            raise
        error = {"error": "int_text_limit"}
        return error, error
    expected = dict(result)
    if kind == "funds" and "extra" in result:
        data = result["extra"]
        sources = {
            "available_balance": data.get("availabelBalance", data.get("availableBalance", 0)),
            "used_margin": data.get("utilizedAmount", 0),
            "total_balance": data.get("sodLimit", data.get("availabelBalance", data.get("availableBalance", 0))),
            "opening_risk_capital": data.get("sodLimit", 0),
        }
        for field, source in sources.items():
            if type(source) not in (type(None), bool, int, float, str):
                expected[field] = {"$py_str_of": source}
    return result, expected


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


def tag_answer(value: dict[str, Any], objects: list[Any], known: int) -> Any:
    markers = {key: item["$py_str_of"] for key, item in value.items() if type(item) is dict and "$py_str_of" in item}
    plain = {key: item for key, item in value.items() if key not in markers}
    tree = json.loads(tagged.encode(plain, objects)[0])
    for key, source in markers.items():
        marker = {tagged.TAG: "str_of", "value": json.loads(tagged.encode(source, objects)[0])}
        if tree.get(tagged.TAG) == "dict":  # an answer whose keys are not sorted
            tree["items"].append([key, marker])
        else:
            tree[key] = marker
    return add_hints(drop_new_float_ids(tree, known), objects)


CASES: list[dict[str, Any]] = []


def case(kind: str, note: str, record: Any, *, register: str | None = None, rust: Any = None) -> None:
    """Record one case. ``rust`` is the Rust answer, or a function of ``expected``."""
    objects: list[Any] = []
    input_tree = add_hints(json.loads(tagged.encode(record, objects)[0]), objects)
    known = len(objects)
    python, expected = answer(kind, record)
    if python.get("error") == "utf-8":
        # Text with an unpaired surrogate reached the Rust mapping, which
        # cannot take it (a UnicodeEncodeError, read as a refusal coded
        # "utf-8"); the Rust reads refuse such text as an invalid answer.
        register = register or "dhan-reads-unpaired-surrogate"
        rust = rust or {"error": "broker_read_response_invalid"}
    if register is not None and rust is not None:
        expected = rust(expected) if callable(rust) else rust
    entry = {
        "kind": kind,
        "note": note,
        "input": input_tree,
        "python": tag_answer(python, objects, known),
        "expected": tag_answer(expected, objects, known),
    }
    if register is not None:
        entry["register"] = register
    CASES.append(entry)


def foreign_ledger(record: dict[str, Any]) -> Any:
    """Rust reads a subclass of int or str as a foreign object, worth 0 here."""
    data = record["data"]

    def money(value: Any) -> Decimal:
        # The Python read's fund-limit amount: a finite decimal, or 0.
        if type(value) in (Side, Text) or isinstance(value, bool) or not isinstance(value, (int, float, str)):
            return Decimal(0)
        try:
            number = Decimal(str(value).strip())
        except InvalidOperation, ValueError:
            return Decimal(0)
        return number if number.is_finite() else Decimal(0)

    available = data.get("availabelBalance", data.get("availableBalance", 0))
    ledger = money(available) + money(data.get("utilizedAmount", 0))
    return lambda expected: {**expected, "ledger_balance": str(ledger)}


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
    ("exponent text", "1E+3"),
    ("underscore text", "1_000"),
    ("full-width digits", "７５"),
    ("arabic-indic digits", "٧٥.٥"),
    ("words", "abc"),
    ("nan text", "NaN"),
    ("infinity text", "-Infinity"),
    ("blank", ""),
    ("spaces", "   "),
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
    ("huge exponent", "1e999999999999999999"),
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
]

ORDER = {
    "dhanClientId": "1000000001",
    "orderId": "112111182198",
    "exchangeOrderId": "1100000012345678",
    "correlationId": "flint-0001",
    "orderStatus": "PENDING",
    "transactionType": "BUY",
    "exchangeSegment": "NSE_EQ",
    "productType": "INTRADAY",
    "orderType": "LIMIT",
    "validity": "DAY",
    "tradingSymbol": "TCS",
    "securityId": "11536",
    "quantity": 5,
    "disclosedQuantity": 0,
    "price": 3345.8,
    "triggerPrice": 0,
    "afterMarketOrder": False,
    "legName": "ENTRY_LEG",
    "createTime": "2026-12-10 09:15:01",
    "updateTime": "2026-12-10 09:15:02",
    "exchangeTime": "2026-12-10 09:15:02",
    "omsErrorCode": "",
    "omsErrorDescription": "",
    "filledQty": 0,
    "averageTradedPrice": 0,
}
OPTION_ORDER = with_(
    ORDER,
    exchangeSegment="NSE_FNO",
    productType="MARGIN",
    tradingSymbol="NIFTY-Dec2026-21000-CE",
    securityId="35001",
    quantity=75,
    price=120.5,
    drvExpiryDate="2026-12-24",
    drvOptionType="CALL",
    drvStrikePrice=21000.0,
)

POSITION = {
    "dhanClientId": "1000000001",
    "tradingSymbol": "NIFTY-Dec2026-FUT",
    "securityId": "35002",
    "positionType": "LONG",
    "exchangeSegment": "NSE_FNO",
    "productType": "MARGIN",
    "buyAvg": 21510.25,
    "costPrice": 21400.0,
    "buyQty": 75,
    "sellAvg": 0,
    "sellQty": 0,
    "netQty": 75,
    "realizedProfit": 0,
    "unrealizedProfit": 1842.5,
    "rbiReferenceRate": 1.0,
    "multiplier": 1,
    "carryForwardBuyQty": 75,
    "carryForwardSellQty": 0,
    "carryForwardBuyValue": 1605000.0,
    "carryForwardSellValue": 0,
    "dayBuyQty": 0,
    "daySellQty": 0,
    "dayBuyValue": 0,
    "daySellValue": 0,
    "drvExpiryDate": "2026-12-24",
    "drvOptionType": None,
    "drvStrikePrice": 0,
    "crossCurrency": False,
    "lastTradedPrice": 21535.0,
}
EQUITY_POSITION = with_(
    POSITION,
    tradingSymbol="INFY",
    securityId="1594",
    exchangeSegment="NSE_EQ",
    productType="CNC",
    buyAvg=1890.4,
    costPrice=1890.4,
    buyQty=10,
    netQty=10,
    carryForwardBuyQty=0,
    dayBuyQty=10,
    drvExpiryDate="0001-01-01",
    lastTradedPrice=1902.15,
)
OPTION_POSITION = with_(
    POSITION,
    tradingSymbol="BANKNIFTY-Dec2026-48000-PE",
    securityId="35111",
    drvOptionType="PUT",
    drvStrikePrice=48000.0,
    buyAvg=310.5,
    costPrice=310.5,
    buyQty=30,
    netQty=30,
    carryForwardBuyQty=30,
)

HOLDING = {
    "exchange": "NSE",
    "tradingSymbol": "HDFCBANK",
    "securityId": "1333",
    "isin": "INE040A01034",
    "totalQty": 10,
    "dpQty": 8,
    "t1Qty": 2,
    "availableQty": 10,
    "collateralQty": 0,
    "avgCostPrice": 1600.5,
    "lastTradedPrice": 1650.0,
}

TRADE = {
    "dhanClientId": "1000000001",
    "orderId": "112111182198",
    "exchangeOrderId": "1100000012345678",
    "exchangeTradeId": "200000001",
    "transactionType": "BUY",
    "exchangeSegment": "NSE_FNO",
    "productType": "MARGIN",
    "orderType": "LIMIT",
    "tradingSymbol": "NIFTY-Dec2026-21000-CE",
    "customSymbol": "Nifty 24 Dec 21000 Call",
    "securityId": "35001",
    "tradedQuantity": 75,
    "tradedPrice": 120.5,
    "isin": "NA",
    "instrument": "OPTIDX",
    "sebiTax": 0.01,
    "stt": 0,
    "brokerageCharges": 20,
    "serviceTax": 3.6,
    "exchangeTransactionCharges": 4.2,
    "stampDuty": 0,
    "createTime": "2026-12-10 09:20:11",
    "updateTime": "2026-12-10 09:20:11",
    "exchangeTime": "2026-12-10 09:20:11",
    "drvExpiryDate": "2026-12-24",
    "drvOptionType": "CALL",
    "drvStrikePrice": 21000.0,
}

FUND_DATA = {
    "dhanClientId": "1000000001",
    "availabelBalance": 98440.0,
    "sodLimit": 113642,
    "collateralAmount": 0,
    "receiveableAmount": 0,
    "utilizedAmount": 15202,
    "blockedPayoutAmount": 0,
    "withdrawableBalance": 98310.0,
}


def funds(**changes: Any) -> dict[str, Any]:
    return {"status": "success", "remarks": "", "data": with_(FUND_DATA, **changes)}


def _record_non_records() -> None:
    """Rows that are not records."""
    for kind in ("order", "position", "holding", "trade"):
        case(kind, "a list is not a record", [ORDER])
        case(kind, "None is not a record", None)
        case(kind, "a dict with an int key", {1: "x", "tradingSymbol": "TCS"})
        case(kind, "an OrderedDict is foreign", OrderedDict(ORDER))
        case(kind, "an empty record", {})


def _record_orders() -> None:
    """Order-book rows."""
    case("order", "equity limit order", ORDER)
    case("order", "option order with drvOptionType", OPTION_ORDER)
    case("order", "a key spelt $py is kept apart from tags", with_(ORDER, **{"$py": "x", "$py$": "y"}))
    case("order", "option from the symbol's CE suffix", with_(OPTION_ORDER, drvOptionType=MISSING))
    case(
        "order",
        "option from a lower-case pe suffix",
        with_(OPTION_ORDER, drvOptionType=MISSING, tradingSymbol="NIFTY-Dec2026-21000-pe"),
    )
    case("order", "symbol suffix gives the strike", with_(OPTION_ORDER, drvStrikePrice=MISSING))
    case("order", "blank strike falls to the symbol", with_(OPTION_ORDER, drvStrikePrice="  "))
    case(
        "order",
        "symbol strike that is not a number",
        with_(OPTION_ORDER, drvStrikePrice=None, tradingSymbol="NIFTY-Dec2026-abc-CE"),
    )
    case(
        "order",
        "symbol strike that is blank",
        with_(OPTION_ORDER, drvStrikePrice=None, tradingSymbol="NIFTY-Dec2026--CE"),
    )
    case(
        "order",
        "two-part option symbol keeps no strike",
        with_(OPTION_ORDER, drvStrikePrice=None, tradingSymbol="X-CE"),
    )
    case("order", "hyphenated underlying", with_(OPTION_ORDER, tradingSymbol="BAJAJ-AUTO-Dec2026-9000-CE"))
    case(
        "order",
        "future symbol",
        with_(OPTION_ORDER, drvOptionType=None, drvStrikePrice=0, tradingSymbol="NIFTY-Dec2026-FUT"),
    )
    for label, value in [
        ("PUT", "PUT"),
        ("CE", "CE"),
        ("pe lower", "pe"),
        ("padded call", " call "),
        ("NA", "NA"),
        ("FUT", "FUT"),
        ("XX", "XX"),
        ("blank", ""),
        ("none", None),
        ("int", 5),
        ("list", ["CALL"]),
        ("surrogate", "C\ud800"),
    ]:
        case("order", f"drvOptionType {label}", with_(OPTION_ORDER, drvOptionType=value))
    for label, value in [
        ("1e400 text", "1e400"),
        ("1e-400 text", "1e-400"),
        ("-0 text", "-0"),
        ("text", "21000.50"),
        ("true", True),
        ("nan", float("nan")),
        ("zero", 0),
        ("decimal object", Decimal(21000)),
        ("long digits", "1" * 40),
    ]:
        case("order", f"drvStrikePrice {label}", with_(OPTION_ORDER, drvStrikePrice=value))
    for segment in (
        "BSE_EQ",
        "NSE_FNO",
        "BSE_FNO",
        "NSE_CURRENCY",
        "BSE_CURRENCY",
        "MCX_COMM",
        "IDX_I",
        "nse_eq",
        " NSE_EQ",
        "NSE",
        "",
        None,
        7,
        "nsıe",
    ):
        case("order", f"exchangeSegment {segment!r}", with_(ORDER, exchangeSegment=segment))
    case("order", "no exchangeSegment", with_(ORDER, exchangeSegment=MISSING))
    for side in ("SELL", "buy", "B", "", None, 1, Side.BUY):
        case("order", f"transactionType {side!r}", with_(ORDER, transactionType=side))
    for order_type in ("MARKET", "STOP_LOSS", "STOP_LOSS_MARKET", "SL", "limit", ""):
        case("order", f"orderType {order_type!r}", with_(ORDER, orderType=order_type))
    for product in ("CNC", "MARGIN", "MTF", "CO", "BO", "MIS", "intraday", ""):
        case("order", f"productType {product!r}", with_(ORDER, productType=product))
    for label, value in NUMBERS:
        case("order", f"quantity {label}", with_(ORDER, quantity=value))
    for label, value in NUMBERS[::3]:
        case("order", f"price {label}", with_(ORDER, price=value))
        case("order", f"triggerPrice {label}", with_(ORDER, triggerPrice=value))
    case("order", "filledQty None falls to tradedQty", with_(ORDER, filledQty=None, tradedQty=3))
    case("order", "filledQty blank falls to tradedQty", with_(ORDER, filledQty="", tradedQty="4"))
    case("order", "tradedQty alone", with_(ORDER, filledQty=MISSING, tradedQty=2))
    case("order", "no filled quantity", with_(ORDER, filledQty=MISSING))
    case("order", "filledQty bad, tradedQty good", with_(ORDER, filledQty="x", tradedQty=2))
    case("order", "disclosed_quantity alias", with_(ORDER, disclosedQuantity=MISSING, disclosed_quantity=10))
    case("order", "remarks fall back", with_(ORDER, omsErrorDescription="", remarks="checked"))
    case("order", "Remarks fall back", with_(ORDER, omsErrorDescription=None, Remarks="Checked"))
    case("order", "remarks that is not text", with_(ORDER, omsErrorDescription=5))
    for label, value in TEXTS:
        case("order", f"orderId {label}", with_(ORDER, orderId=value))
    for label, value in TEXTS[::2]:
        case("order", f"legName {label}", with_(ORDER, legName=value))
    for label, value in TEXTS:
        surrogate = label == "lone surrogate"
        case(
            "order",
            f"tradingSymbol {label}",
            with_(ORDER, tradingSymbol=value),
            register="dhan-reads-unpaired-surrogate" if surrogate else None,
            rust={"error": "broker_read_response_invalid"} if surrogate else None,
        )
    case("order", "option refusal comes before a bad orderId", with_(OPTION_ORDER, drvOptionType="FUT", orderId=5))
    case("order", "segment refusal comes before a bad quantity", with_(ORDER, exchangeSegment="X", quantity="x"))
    case("order", "bad orderId comes before a segment refusal", with_(ORDER, exchangeSegment="X", orderId=5))
    case(
        "order",
        "symbol surrogate",
        with_(OPTION_ORDER, tradingSymbol="NIFTY-Dec2026-21000-CE\ud800"),
        register="dhan-reads-unpaired-surrogate",
        rust={"error": "broker_read_response_invalid"},
    )
    case(
        "order",
        "segment surrogate",
        with_(ORDER, exchangeSegment="NSE_EQ\ud800"),
        register="dhan-reads-unpaired-surrogate",
        rust={"error": "broker_read_response_invalid"},
    )


def _record_positions() -> None:
    """Position rows."""
    case("position", "carried long future", POSITION)
    case("position", "equity delivery", EQUITY_POSITION)
    case("position", "long put", OPTION_POSITION)
    short = with_(
        POSITION,
        buyQty=0,
        buyAvg=0,
        sellQty=75,
        sellAvg=21490.0,
        netQty=-75,
        carryForwardBuyQty=0,
        carryForwardSellQty=75,
    )
    case("position", "carried short future", short)
    case("position", "short future without sellAvg uses costPrice", with_(short, sellAvg=MISSING))
    case("position", "long future without buyAvg or costPrice", with_(POSITION, buyAvg=None, costPrice=None))
    case("position", "long future, buyAvg missing", with_(POSITION, buyAvg=MISSING))
    case("position", "flat future", with_(POSITION, netQty=0, carryForwardBuyQty=0))
    for segment in ("BSE_FNO", "MCX_COMM", "NSE_CURRENCY", "BSE_CURRENCY", "BSE_EQ", "IDX_I", "", None, "x"):
        case("position", f"exchangeSegment {segment!r}", with_(POSITION, exchangeSegment=segment))
    for field in ("exchangeSegment", "tradingSymbol", "productType", "netQty"):
        case("position", f"no {field}", with_(POSITION, **{field: MISSING}))
        case("position", f"{field} None", with_(POSITION, **{field: None}))
        case("position", f"{field} blank", with_(POSITION, **{field: " "}))
    case("position", "productType unknown", with_(POSITION, productType="DELIVERY"))
    case(
        "position",
        "option kind refusal comes before segment refusal",
        with_(POSITION, drvOptionType="XX", exchangeSegment="IDX_I"),
    )
    case("position", "accounting does not add up", with_(POSITION, netQty=74))
    case("position", "accounting with day trades", with_(POSITION, netQty=50, dayBuyQty=25, daySellQty=50))
    case("position", "accounting with decimal text", with_(POSITION, netQty="75.0", carryForwardBuyQty="75.00"))
    case("position", "accounting incomplete", with_(POSITION, dayBuyQty=MISSING))
    case("position", "accounting with a blank day quantity", with_(POSITION, daySellQty=""))
    case(
        "position",
        "overnight from text",
        with_(POSITION, carryForwardBuyQty="1E+3", carryForwardSellQty="1E+3", netQty=0),
    )
    case(
        "position",
        "overnight from floats",
        with_(POSITION, carryForwardBuyQty=10.0, carryForwardSellQty=4.5, netQty=5.5),
    )
    case(
        "position",
        "overnight overflows",
        with_(POSITION, carryForwardBuyQty="9e999999", carryForwardSellQty="-9e999999", netQty=MISSING),
    )
    case(
        "position",
        "accounting overflows",
        with_(
            POSITION,
            netQty="1",
            carryForwardBuyQty="9e999999",
            carryForwardSellQty="0",
            dayBuyQty="9e999999",
            daySellQty=0,
        ),
    )
    for label, realised, unrealised in [
        ("integers", 0, 1842),
        ("text with zeros", "1.50", "2.25"),
        ("float and text", 0.1, "0.2"),
        ("exponent text", "1E+2", "1E+2"),
        ("negative zeros", "-0", "-0"),
        ("negative and positive zero", "-0", "0"),
        ("cancelling", "12.5", "-12.5"),
        ("large float", 1e16, 1),
        ("28 digits round half even", "1234567890123456789012345678", "0.5"),
        ("28 digits carry", "9999999999999999999999999999", "1"),
        ("tiny and one", "1e-50", "1"),
        ("tiny alone", "1e-999999999", "0"),
        ("subnormal sum", "1.5e-1000000", "1.5e-1000000"),
        ("huge alone overflows", "1e999999999", "0"),
        ("huge pair overflows", "9e999999", "9e999999"),
        ("huge and negative", "1e999999", "-1e999999"),
        ("zero exponents", "0E+5", "0E-3"),
        ("zero exponent below range", "0E-1999999999999999997", "0"),
        ("long coefficient", "1" * 60, "1"),
        ("arabic digits", "١٢", "1"),
        ("nan realised", "nan", "1"),
        ("realised None", None, "1"),
        ("unrealised blank", "1", ""),
        ("realised only", "5", MISSING),
        ("int too long", 10**5000, 1),
    ]:
        case("position", f"pnl {label}", with_(POSITION, realizedProfit=realised, unrealizedProfit=unrealised))
    for label, value in NUMBERS[::2]:
        case("position", f"netQty {label}", with_(POSITION, netQty=value, carryForwardBuyQty=MISSING))
    for label, value in NUMBERS[1::4]:
        case("position", f"buyAvg {label}", with_(POSITION, buyAvg=value))
        case("position", f"lastTradedPrice {label}", with_(POSITION, lastTradedPrice=value))
    case("position", "ltp alias", with_(POSITION, lastTradedPrice=MISSING, ltp=21540))
    for label, value in [("true", True), ("none", None), ("text", "true"), ("int", 1)]:
        case("position", f"crossCurrency {label}", with_(POSITION, crossCurrency=value))
    for label, value in [
        ("none", None),
        ("missing", MISSING),
        ("text", "1"),
        ("nan", float("nan")),
        ("decimal object", Decimal(1)),
        ("list", [1, 2]),
        ("dict", {"a": 1}),
        ("int too long", 10**5000),
        ("tuple", (1, 2)),
    ]:
        case("position", f"multiplier {label}", with_(POSITION, multiplier=value))
    case("position", "referenceRate fallback", with_(POSITION, rbiReferenceRate=MISSING, referenceRate=83.2))
    case(
        "position",
        "rbiReferenceRate None does not fall back",
        with_(POSITION, rbiReferenceRate=None, referenceRate=83.2),
    )
    case("position", "closePrice copied", with_(POSITION, closePrice=21400.0))
    for label, value in TEXTS[::2]:
        case("position", f"securityId {label}", with_(POSITION, securityId=value))
    case(
        "position",
        "symbol surrogate",
        with_(POSITION, tradingSymbol="NIFTY\ud800-FUT"),
        register="dhan-reads-unpaired-surrogate",
        rust={"error": "broker_read_response_invalid"},
    )
    case(
        "position",
        "product surrogate",
        with_(POSITION, productType="MARGIN\ud800"),
        register="dhan-reads-unpaired-surrogate",
        rust={"error": "broker_read_response_invalid"},
    )


def _record_holdings() -> None:
    """Holding rows."""
    case("holding", "delivery holding", HOLDING)
    for exchange in ("BSE", "nse ", "NSE_EQ", "BSE_EQ", "MCX", "NSE_INDEX", "NFO", "ALL", "IDX_I", "ıdx", "", None, 5):
        case("holding", f"exchange {exchange!r}", with_(HOLDING, exchange=exchange))
    case(
        "holding",
        "exchangeSegment when exchange is missing",
        with_(HOLDING, exchange=MISSING, exchangeSegment="BSE_EQ"),
    )
    case("holding", "exchangeSegment when exchange is None", with_(HOLDING, exchange=None, exchangeSegment="NSE_EQ"))
    case("holding", "no exchange at all", with_(HOLDING, exchange=MISSING))
    for field in ("tradingSymbol", "totalQty"):
        case("holding", f"no {field}", with_(HOLDING, **{field: MISSING}))
        case("holding", f"{field} None", with_(HOLDING, **{field: None}))
    case("holding", "bad symbol comes before exchange refusal", with_(HOLDING, tradingSymbol=5, exchange="X"))
    case("holding", "bad total comes before bad symbol", with_(HOLDING, tradingSymbol=5, totalQty="x"))
    for product in ("CNC", "MTF", "", None, "XYZ", 3):
        case("holding", f"productType {product!r}", with_(HOLDING, productType=product))
    case("holding", "accounting does not add up", with_(HOLDING, totalQty=11))
    case("holding", "accounting without t1Qty", with_(HOLDING, t1Qty=MISSING))
    case("holding", "accounting with text", with_(HOLDING, totalQty="10.0", dpQty="8", t1Qty="2.00"))
    case("holding", "accounting overflows", with_(HOLDING, totalQty="1", dpQty="9e999999", t1Qty="9e999999"))
    case("holding", "pnl from unrealizedProfit", with_(HOLDING, unrealizedProfit=495.0, pnl=1))
    case("holding", "pnl alias", with_(HOLDING, pnl="495.00"))
    case("holding", "pnl None falls to alias", with_(HOLDING, unrealizedProfit=None, pnl="1"))
    for label, value in NUMBERS[::2]:
        case("holding", f"totalQty {label}", with_(HOLDING, totalQty=value, t1Qty=MISSING))
    for label, value in NUMBERS[1::3]:
        case("holding", f"avgCostPrice {label}", with_(HOLDING, avgCostPrice=value))
    for label, value in [("true", True), ("false", False), ("text", "no")]:
        case("holding", f"crossCurrency {label}", with_(HOLDING, crossCurrency=value))
    case("holding", "passthrough values", with_(HOLDING, multiplier=1, referenceRate="1.0", closePrice=1640))
    case(
        "holding",
        "exchange surrogate",
        with_(HOLDING, exchange="NSE\ud800"),
        register="dhan-reads-unpaired-surrogate",
        rust={"error": "broker_read_response_invalid"},
    )
    case("holding", "isin surrogate is never read", with_(HOLDING, isin="INE\ud800"))


def _record_trades() -> None:
    """Trade-book rows."""
    case("trade", "option fill", TRADE)
    case(
        "trade",
        "equity fill",
        with_(
            TRADE,
            exchangeSegment="NSE_EQ",
            productType="CNC",
            tradingSymbol="TCS",
            drvOptionType="NA",
            drvStrikePrice=0,
            drvExpiryDate="0001-01-01",
            instrument="EQUITY",
            isin="INE467B01029",
        ),
    )
    case("trade", "quantity aliases agree", with_(TRADE, quantity="75.0"))
    case("trade", "quantity aliases disagree", with_(TRADE, quantity=76))
    case("trade", "quantity alias alone", with_(TRADE, tradedQuantity=MISSING, quantity="75"))
    case("trade", "no quantity", with_(TRADE, tradedQuantity=MISSING))
    case("trade", "quantity None", with_(TRADE, tradedQuantity=None))
    case("trade", "price alias disagrees", with_(TRADE, price=120))
    case("trade", "no price", with_(TRADE, tradedPrice=MISSING))
    case("trade", "negative quantity", with_(TRADE, tradedQuantity=-75))
    case("trade", "fractional quantity", with_(TRADE, tradedQuantity="7.5"))
    case("trade", "whole quantity with zeros", with_(TRADE, tradedQuantity="75.000"))
    case("trade", "exponent quantity", with_(TRADE, tradedQuantity="7.5E+1"))
    case("trade", "negative price", with_(TRADE, tradedPrice="-0.05"))
    case("trade", "zero price and negative zero quantity", with_(TRADE, tradedPrice=0, tradedQuantity="-0"))
    for label, value in NUMBERS[::2]:
        case("trade", f"tradedQuantity {label}", with_(TRADE, tradedQuantity=value))
    for label, value in NUMBERS[1::3]:
        case("trade", f"tradedPrice {label}", with_(TRADE, tradedPrice=value))
    case("trade", "dhanClientId None", with_(TRADE, dhanClientId=None))
    case("trade", "dhanClientId blank", with_(TRADE, dhanClientId=""))
    case("trade", "no dhanClientId", with_(TRADE, dhanClientId=MISSING))
    case("trade", "dhanClientId int", with_(TRADE, dhanClientId=1000000001))
    for right in ("PUT", "CE", "PE", "NA", "call", "FUT", "", None, 1):
        case("trade", f"drvOptionType {right!r}", with_(TRADE, drvOptionType=right))
    for label, value in [("text", "21000.5"), ("none", None), ("blank", ""), ("words", "x"), ("int", 21000)]:
        case("trade", f"drvStrikePrice {label}", with_(TRADE, drvStrikePrice=value))
    for field in (
        "sebiTax",
        "stt",
        "brokerageCharges",
        "serviceTax",
        "exchangeTransactionCharges",
        "stampDuty",
        "multiplier",
        "rbiReferenceRate",
        "referenceRate",
    ):
        case("trade", f"{field} words", with_(TRADE, **{field: "x"}))
        case("trade", f"{field} None", with_(TRADE, **{field: None}))
    case("trade", "multiplier and fx copied", with_(TRADE, multiplier="1", referenceRate=83.25))
    case("trade", "multiplier nan", with_(TRADE, multiplier=float("nan")))
    for field in (
        "customSymbol",
        "isin",
        "instrument",
        "orderType",
        "exchangeTradeId",
        "exchangeOrderId",
        "createTime",
        "updateTime",
        "exchangeTime",
        "drvExpiryDate",
    ):
        case("trade", f"{field} int", with_(TRADE, **{field: 1}))
        case("trade", f"{field} blank", with_(TRADE, **{field: " "}))
    case("trade", "timestamp falls to createTime", with_(TRADE, exchangeTime=MISSING))
    for label, value in [("true", True), ("none", None), ("int", 0)]:
        case("trade", f"crossCurrency {label}", with_(TRADE, crossCurrency=value))
    for segment in ("NSE_EQ", "MCX_COMM", "IDX_I", "", "bse_fno"):
        case("trade", f"exchangeSegment {segment!r}", with_(TRADE, exchangeSegment=segment))
    case("trade", "segment refusal comes before bad quantity", with_(TRADE, exchangeSegment="X", tradedQuantity="x"))
    case("trade", "bad quantity comes before product refusal", with_(TRADE, productType="X", tradedQuantity="x"))
    case("trade", "extra fields are left out of the evidence", with_(TRADE, unknownField=[1, {"a": None}]))
    case("trade", "evidence keeps nested values", with_(TRADE, orderId="1", multiplier=10**30))
    case(
        "trade",
        "product surrogate",
        with_(TRADE, productType="MARGIN\ud800"),
        register="dhan-reads-unpaired-surrogate",
        rust={"error": "broker_read_response_invalid"},
    )
    case("trade", "evidence surrogate is copied", with_(TRADE, customSymbol="Nifty\ud800"))


def _record_funds() -> None:
    """Fund-limit answers."""
    case("funds", "fund limit", funds())
    case("funds", "fund limit without the envelope", FUND_DATA)
    case("funds", "availableBalance spelling", funds(availabelBalance=MISSING, availableBalance=1000))
    case("funds", "both spellings", funds(availableBalance=1))
    case("funds", "no balance", funds(availabelBalance=MISSING))
    case("funds", "no sodLimit", funds(sodLimit=MISSING))
    case("funds", "no utilizedAmount", funds(utilizedAmount=MISSING))
    case("funds", "empty data", {"status": "success", "data": {}})
    case("funds", "data None", {"status": "success", "data": None})
    case("funds", "data list", {"status": "success", "data": [FUND_DATA]})
    case("funds", "a list answer", [FUND_DATA])
    case("funds", "None answer", None)
    case("funds", "text answer", "ok")
    case("funds", "status FAILURE is not failure", {"status": "FAILURE", "data": FUND_DATA})
    case(
        "funds",
        "failure with remarks",
        {
            "status": "failure",
            "remarks": {
                "error_code": "DH-901",
                "error_message": "Client ID or user generated access token is invalid or expired.",
                "error_type": "Invalid_Authentication",
            },
            "data": {},
        },
    )
    case(
        "funds",
        "failure with a static-IP message",
        {"status": "failure", "remarks": {"error_code": "DH-906", "error_message": "Order not allowed from this IP"}},
    )
    case("funds", "failure with text remarks", {"status": "failure", "remarks": "Something went wrong"})
    case("funds", "failure with no remarks", {"status": "failure"})
    case("funds", "failure with an int code", {"status": "failure", "remarks": {"error_code": 901, "error_message": 5}})
    case(
        "funds",
        "failure with an empty message",
        {"status": "failure", "remarks": {"error_code": "DH-1", "error_message": ""}},
    )
    case("funds", "failure with list remarks", {"status": "failure", "remarks": ["a"]})
    for label, value in NUMBERS:
        record = funds(availabelBalance=value)
        subclass = type(value) in (Side, Text)
        case(
            "funds",
            f"availabelBalance {label}",
            record,
            register="dhan-reads-builtin-subclass" if subclass else None,
            rust=foreign_ledger(record) if subclass else None,
        )
    for label, value in NUMBERS[::3]:
        record = funds(utilizedAmount=value)
        subclass = type(value) in (Side, Text)
        case(
            "funds",
            f"utilizedAmount {label}",
            record,
            register="dhan-reads-builtin-subclass" if subclass else None,
            rust=foreign_ledger(record) if subclass else None,
        )
        case("funds", f"sodLimit {label}", funds(sodLimit=value))
    case("funds", "ledger overflows", funds(availabelBalance="9e999999", utilizedAmount="9e999999"))
    case(
        "funds",
        "ledger rounds to 28 digits",
        funds(availabelBalance="1234567890123456789012345678", utilizedAmount="0.5"),
    )
    case("funds", "ledger keeps exponents", funds(availabelBalance="1E+3", utilizedAmount="0E+2"))
    case("funds", "a key spelt $py", funds(**{"$py": {"$py$$": 1}}))
    case("funds", "a dict with int keys", {"status": "success", "data": {1: 2, "sodLimit": 5}})
    case("funds", "an int-keyed envelope", {1: "x", "data": {"sodLimit": 5}})
    case(
        "funds",
        "an OrderedDict envelope",
        OrderedDict(status="success", data=FUND_DATA),
        register="dhan-reads-builtin-subclass",
        rust={"available_balance": "0", "used_margin": "0", "total_balance": "0", "opening_risk_capital": "0"},
    )
    case(
        "funds",
        "an OrderedDict data",
        {"status": "success", "data": OrderedDict(FUND_DATA)},
        register="dhan-reads-builtin-subclass",
        rust={"available_balance": "0", "used_margin": "0", "total_balance": "0", "opening_risk_capital": "0"},
    )
    case("funds", "a deep value", funds(collateralAmount=make({"make": "nested_list", "arg": 130})))


def main() -> None:
    for record in (
        _record_non_records,
        _record_orders,
        _record_positions,
        _record_holdings,
        _record_trades,
        _record_funds,
    ):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/dhan_reads.py",
        "counts": counts,
        "cases": CASES,
    }
    OUT.write_text(json.dumps(payload, indent=1, ensure_ascii=False) + "\n", "utf-8")
    print(f"wrote {len(CASES)} cases to {OUT.relative_to(ROOT)}: {counts}")


if __name__ == "__main__":
    main()
