"""Record golden vectors for flinttrade-core's Kotak Neo account reads.

``flinttrade_core::brokers::kotakneo_reads`` reads Kotak Neo's order report,
order history, trade report, positions, holdings and margin check the way the
gateway's ``from_kotak_order``, ``order_history_rows``, ``from_kotak_trade``,
``from_kotak_position``, ``from_kotak_holding`` and ``from_kotak_margin`` did
in Python. This script builds made-up Kotak Neo records in the shapes the Neo
API answers with, and many broken ones (missing fields, blanks, ``None``,
wrong types, numbers as text, ints and floats, ``nan`` and ``inf``, huge
values, foreign objects, quantities and amounts that do not add up), runs each
through the Python function and writes::

    crates/core/tests/vectors/brokers/kotakneo_reads.json

Each case holds ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": code}`` for what it raised), which the Rust port must
give too. Values are written as ``flinttrade_native.tagged`` JSON, so a
``nan``, a 30-digit int or a ``Decimal`` crosses as what it was. A tag with an
``id`` also carries a hint (``hint``) the Python replay test uses to build the
object again. A trade's input is the list ``[row, order_evidence,
expected_account_id]``, the function's argument and its two keywords.

A case where Rust deliberately differs names its Known-failures register row
(docs/RUST.md) under ``register`` and holds the Rust answer as ``expected``.

The gateway's six functions now call the Rust port, so this recorder must be
run against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/kotakneo_reads.py
"""

from __future__ import annotations

import json
from collections import OrderedDict
from decimal import Decimal
from enum import IntEnum
from pathlib import Path
from typing import Any

from flinttrade_native import tagged

from flinttrade_core.broker_read_port import BrokerReadResponseInvalid
from flinttrade_gateway.brokers import kotakneo_mapping as M

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers" / "kotakneo_reads.json"

MISSING = object()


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
    if name == "value_error":
        return ValueError(arg)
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
    if kind is ValueError:
        return {"make": "value_error", "arg": obj.args[0]}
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


def run(kind: str, record: Any) -> Any:
    if kind == "order":
        return M.from_kotak_order(record)
    if kind == "order_history":
        return M.order_history_rows(record)
    if kind == "trade":
        row, evidence, account = record
        return M.from_kotak_trade(row, order_evidence=evidence, expected_account_id=account)
    if kind == "position":
        return M.from_kotak_position(record)
    if kind == "holding":
        return M.from_kotak_holding(record)
    if kind == "margin":
        return M.from_kotak_margin(record)
    raise ValueError(kind)


def answer(kind: str, record: Any) -> Any:
    try:
        return run(kind, record)
    except BrokerReadResponseInvalid:
        return {"error": "broker_read_response_invalid"}


CASES: list[dict[str, Any]] = []


def tag(value: Any, objects: list[Any]) -> Any:
    return add_hints(json.loads(tagged.encode(value, objects)[0]), objects)


def case(kind: str, note: str, record: Any, *, register: str | None = None, rust: Any = None) -> None:
    """Record one case. ``rust`` is the Rust answer where the case names a register row."""
    objects: list[Any] = []
    input_tree = tag(record, objects)
    python = answer(kind, record)
    expected = rust if register is not None else python
    entry = {"kind": kind, "note": note, "input": input_tree, "python": tag(python, objects)}
    if register is not None:
        entry["expected"] = tag(expected, objects)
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
    ("64 digits", "9" * 64),
    ("65 digits", "9" * 65),
    ("64 integer digits by exponent", "1E+63"),
    ("65 integer digits by exponent", "1E+64"),
    ("scale 16", "0.0000000000000001"),
    ("scale 17", "0.00000000000000001"),
    ("huge exponent", "1e999999999999999999"),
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
    ("control character", "A\x07B"),
]

ORDER = {
    "nOrdNo": "250114000012345",
    "exOrdId": "1100000012345678",
    "exchOrdId": "1100000012345678",
    "ordSt": "complete",
    "stat": "Ok",
    "trdSym": "TCS-EQ",
    "sym": "TCS",
    "exSeg": "nse_cm",
    "trnsTp": "B",
    "prcTp": "L",
    "prod": "CNC",
    "qty": 10,
    "fldQty": 10,
    "prc": "3500.00",
    "trgPrc": "0.00",
    "avgPrc": "3499.50",
    "ordDtTm": "14-Jan-2025 10:20:31",
    "flDtTm": "14-Jan-2025 10:20:33",
    "exchTmstp": "14-Jan-2025 10:20:32",
    "vldt": "DAY",
    "ordDur": "DAY",
    "dscQty": 0,
    "GuiOrdId": "flint-0001",
    "actId": "XQ7KA",
    "usrId": "XQ7KA",
    "rejRsn": "--",
    "ordGenTp": "NA",
    "tok": "11536",
    "brkClnt": "--",
    "hsUpTm": "2025/01/14 10:20:33",
    "boeSec": 1736830233,
    "uSec": 1736830233,
}

HISTORY_ROW = {
    "nOrdNo": "250114000012345",
    "exchOrdId": "1100000012345678",
    "ordSt": "open",
    "trdSym": "NIFTY25JAN24000CE",
    "exSeg": "nse_fo",
    "trnsTp": "S",
    "prcTp": "SL",
    "prod": "NRML",
    "qty": "75",
    "fldQty": "0",
    "prc": "102.05",
    "trgPrc": "102.00",
    "avgPrc": "0.00",
    "exchTmstp": "14-Jan-2025 10:21:07",
    "flDtTm": "--",
    "ordDur": "DAY",
    "dclQty": "0",
    "actId": "XQ7KA",
    "rejRsn": "NA",
    "ordGenTp": "--",
    "tok": "43781",
}


def _record_orders() -> None:
    case("order", "a complete equity order", ORDER)
    case("order", "a history row", HISTORY_ROW)
    case(
        "order",
        "a bare minimum",
        {k: ORDER[k] for k in ("nOrdNo", "ordSt", "trdSym", "exSeg", "trnsTp", "prcTp", "prod")},
    )
    case("order", "not a dict", ["nOrdNo"])
    case("order", "None", None)
    case("order", "an int-keyed dict", {**ORDER, 1: "x"})
    case("order", "an OrderedDict", OrderedDict(ORDER))
    case("order", "a key spelt $py", with_(ORDER, **{"$py": "x", "$py$": {"$py$$": 1}}))
    for status in (
        "open",
        "OPEN",
        " traded ",
        "cancelled",
        "rejected",
        "cancel_requested",
        "\x1cCOMPLETE",
        "trigger pending",
        "Complete ",
        "",
        "after market order req received",
    ):
        case("order", f"ordSt {status!r}", with_(ORDER, ordSt=status))
    case("order", "status from stat", with_(ORDER, ordSt=MISSING, stat="Ok"))
    case("order", "ordSt None falls to stat", with_(ORDER, ordSt=None))
    case("order", "ordSt None and no stat", with_(ORDER, ordSt=None, stat=MISSING))
    case("order", "neither status", with_(ORDER, ordSt=MISSING, stat=MISSING))
    case("order", "symbol from sym", with_(ORDER, trdSym=MISSING))
    case("order", "blank symbol", with_(ORDER, trdSym=""))
    case("order", "no symbol", with_(ORDER, trdSym=MISSING, sym=MISSING))
    for segment in ("nse_fo", "bse_cm", "bse_fo", "cde_fo", "bcs-fo", "mcx_fo", "NSE_CM", "nse_idx", "", " nse_cm"):
        case("order", f"exSeg {segment!r}", with_(ORDER, exSeg=segment))
    for side in ("S", "b", "BUY", "ſ", "", " B"):
        case("order", f"trnsTp {side!r}", with_(ORDER, trnsTp=side))
    for price_type in ("MKT", "sl", "SL-M", "sl-m", "LIMIT", ""):
        case("order", f"prcTp {price_type!r}", with_(ORDER, prcTp=price_type))
    for product in ("MIS", "NRML", "MTF", "INTRADAY", "ıntraday", "CO", "BO", "bo", "co", "CNC ", "OTHER", ""):
        case("order", f"prod {product!r}", with_(ORDER, prod=product))
    for generation in ("AMO", "amo", "", "NA", "--", "na", " AMO", "AMO\x00", "GTT", None, 1):
        case("order", f"ordGenTp {generation!r}", with_(ORDER, ordGenTp=generation))
    case("order", "AMO on a bracket order", with_(ORDER, prod="BO", ordGenTp="AMO"))
    case("order", "regular cover order", with_(ORDER, prod="CO", ordGenTp="NA"))
    case("order", "no ordGenTp on a bracket order", with_(ORDER, prod="BO", ordGenTp=MISSING))
    for label, value in TEXTS:
        case("order", f"nOrdNo {label}", with_(ORDER, nOrdNo=value))
    for name in ("trdSym", "trnsTp", "GuiOrdId", "actId", "rejRsn", "ordDtTm", "vldt", "exSeg"):
        for label, value in TEXTS[1:10:3]:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    for name in ("exOrdId", "exchOrdId"):
        for label, value in (
            ("NA", "NA"),
            ("blank", ""),
            ("padded", " 11 "),
            ("space inside", "11 00"),
            ("int", 11),
            ("none", None),
            ("tab", "11\t"),
        ):
            case(
                "order",
                f"{name} {label}",
                with_(ORDER, **{name: value, ("exchOrdId" if name == "exOrdId" else "exOrdId"): MISSING}),
            )
    case("order", "exchange order ids disagree", with_(ORDER, exchOrdId="1100000012345679"))
    case("order", "exchange order id blank on one alias", with_(ORDER, exOrdId=""))
    case("order", "both exchange order ids NA", with_(ORDER, exOrdId="NA", exchOrdId="NA"))
    case("order", "validity aliases disagree", with_(ORDER, ordDur="IOC"))
    case("order", "validity from ordDur", with_(ORDER, vldt=MISSING, ordDur="IOC"))
    case("order", "blank vldt, ordDur IOC", with_(ORDER, vldt="", ordDur="IOC"))
    case("order", "rejection NA", with_(ORDER, rejRsn="NA"))
    case("order", "rejection text", with_(ORDER, ordSt="rejected", rejRsn="RMS:Margin Exceeds"))
    case("order", "rejection blank", with_(ORDER, rejRsn=""))
    case("order", "timestamp falls back to exchTmstp", with_(ORDER, ordDtTm=""))
    case("order", "timestamp falls back to flDtTm", with_(ORDER, ordDtTm=MISSING, exchTmstp=MISSING))
    case("order", "no timestamps", with_(ORDER, ordDtTm=MISSING, exchTmstp=MISSING, flDtTm=MISSING))
    case("order", "account from accountId", with_(ORDER, actId=MISSING, accountId="XQ7KA"))
    for name in ("qty", "fldQty", "dscQty", "prc", "trgPrc", "avgPrc"):
        for label, value in NUMBERS if name in ("qty", "prc") else NUMBERS[1::3]:
            case("order", f"{name} {label}", with_(ORDER, **{name: value}))
    case("order", "filled above quantity", with_(ORDER, fldQty=11))
    case("order", "filled equals quantity in other forms", with_(ORDER, qty="10.0", fldQty=10.0))
    case("order", "fractional quantity", with_(ORDER, qty="10.5"))
    case("order", "disclosed aliases agree", with_(ORDER, dscQty=5, dclQty="5.0"))
    case("order", "disclosed aliases disagree", with_(ORDER, dscQty=5, dclQty="6"))
    case("order", "disclosed from dclQty", with_(ORDER, dscQty=MISSING, dclQty="5"))
    case("order", "blank dscQty falls to dclQty", with_(ORDER, dscQty="", dclQty=7))
    case("order", "negative dclQty", with_(ORDER, dscQty=MISSING, dclQty=-1))
    evidence = with_(
        ORDER,
        ordEntTm="14-Jan-2025 10:20:31",
        exCfmTm="x",
        flDt="14-Jan-2025",
        flTm="10:20:33",
        exTm=None,
        updRecvTm=1736830233000000,
        accountId="XQ7KA",
    )
    case("order", "every evidence field", evidence)
    case("order", "nested evidence", with_(ORDER, brkClnt={"b": [1, 2.5, None, True], "a": {"z": "y"}}))
    case("order", "evidence with a float", with_(ORDER, boeSec=1736830233.5))
    case("order", "evidence with nan", with_(ORDER, boeSec=float("nan")))
    case("order", "evidence with a tuple", with_(ORDER, brkClnt=("a", 1)))
    case("order", "evidence with a surrogate key", with_(ORDER, brkClnt={"a\ud800": 1}))
    case("order", "evidence with an int key", with_(ORDER, brkClnt={1: 1}))
    case("order", "evidence nested 12 deep", with_(ORDER, brkClnt=make({"make": "nested_list", "arg": 12})))
    case("order", "evidence nested 13 deep", with_(ORDER, brkClnt=make({"make": "nested_list", "arg": 13})))
    deep: Any = {}
    for _ in range(12):
        deep = {"d": deep}
    case("order", "evidence of dicts 12 deep", with_(ORDER, brkClnt=deep))
    case("order", "evidence of dicts 13 deep", with_(ORDER, brkClnt={"d": deep}))
    empty: Any = {}
    for _ in range(12):
        empty = [empty]
    case("order", "evidence with an empty dict 12 deep", with_(ORDER, brkClnt=empty))
    case("order", "evidence with a full dict 12 deep", with_(ORDER, brkClnt=[[[[[[[[[[[{"k": 1}]]]]]]]]]]]))
    case("order", "evidence with a big int", with_(ORDER, uSec=10**30))
    case("order", "evidence with an int too long to print", with_(ORDER, uSec=10**5000))
    case("order", "evidence with an int subclass", with_(ORDER, uSec=Side.BUY))
    case("order", "evidence with a str subclass", with_(ORDER, flDt=Text("x")))
    case("order", "evidence nested too deep for JSON", with_(ORDER, brkClnt=make({"make": "nested_list", "arg": 130})))
    case("order", "tok with a surrogate", with_(ORDER, tok="1\udc00"))
    case("order", "key order kept", dict(reversed(list(ORDER.items()))))


TRADE = {
    "nOrdNo": "250114000012345",
    "flId": "50012345",
    "flLeg": 1,
    "exOrdId": "1100000012345678",
    "exSeg": "nse_fo",
    "trdSym": "NIFTY25JAN24000CE",
    "sym": "NIFTY",
    "trnsTp": "B",
    "prod": "NRML",
    "rptTp": "fill",
    "fldQty": 75,
    "qty": 150,
    "avgPrc": "102.05",
    "flPrc": "102.05",
    "tok": "43781",
    "actId": "XQ7KA",
    "usrId": "XQ7KA",
    "flDt": "14-Jan-2025",
    "flTm": "10:21:07",
    "exTm": "14-Jan-2025 10:21:07",
    "flDtTm": "14-Jan-2025 10:21:07",
    "ordDtTm": "14-Jan-2025 10:21:05",
    "hsUpTm": "2025/01/14 10:21:07",
    "updRecvTm": 1736830267000000,
    "boeSec": 1736830267,
    "uSec": 1736830267,
    "lotSz": "75",
    "brdLtQty": "75",
    "multiplier": "1",
    "genNum": "1",
    "genDen": "1",
    "prcNum": "1",
    "prcDen": "1",
    "precision": "2",
    "it": "OPTIDX",
    "optTp": "CE",
    "exp": "30 Jan, 2025",
    "expDt": "",
    "stkPrc": "24000.00",
    "prcTp": "L",
    "ordDur": "DAY",
    "ordGenTp": "NA",
    "GuiOrdId": "flint-0002",
    "prc": "102.10",
}

EVIDENCE_ROW = {
    "nOrdNo": "250114000012345",
    "trdSym": "NIFTY25JAN24000CE",
    "exSeg": "nse_fo",
    "tok": "43781",
    "prod": "NRML",
    "actId": "XQ7KA",
    "ordSt": "complete",
}


def trade(row: Any, evidence: Any = None, account: Any = None) -> list[Any]:
    return [row, evidence, account]


def _record_trades() -> None:
    case("trade", "an option fill", trade(TRADE))
    case("trade", "bound to its account", trade(TRADE, None, "XQ7KA"))
    case("trade", "bound to another account", trade(TRADE, None, "ZZ9"))
    case(
        "trade",
        "an unbound minimum",
        trade({k: TRADE[k] for k in ("nOrdNo", "exSeg", "trdSym", "trnsTp", "prod", "fldQty", "avgPrc", "flDtTm")}),
    )
    case("trade", "not a dict", trade("x"))
    case("trade", "an OrderedDict", trade(OrderedDict(TRADE)))
    case("trade", "int keys", trade({**TRADE, 2: 3}))
    case("trade", "expected account blank", trade(TRADE, None, ""))
    case("trade", "expected account padded", trade(TRADE, None, " XQ7KA"))
    case("trade", "expected account an int", trade(TRADE, None, 7))
    case("trade", "expected account a str subclass", trade(TRADE, None, Text("XQ7KA")))
    case("trade", "account aliases disagree", trade(with_(TRADE, usrId="XQ7KB")))
    case("trade", "account from usrId only", trade(with_(TRADE, actId=MISSING)))
    case("trade", "no account", trade(with_(TRADE, actId=MISSING, usrId=MISSING)))
    case("trade", "no account, bound", trade(with_(TRADE, actId=MISSING, usrId=MISSING), None, "XQ7KA"))
    case("trade", "account with a space", trade(with_(TRADE, actId="XQ 7KA", usrId=MISSING)))
    for report in ("fill", "Fill", "", None, 1, "trade"):
        case("trade", f"rptTp {report!r}", trade(with_(TRADE, rptTp=report)))
    case("trade", "no rptTp", trade(with_(TRADE, rptTp=MISSING)))
    for side in ("S", "s", "X", "", None):
        case("trade", f"trnsTp {side!r}", trade(with_(TRADE, trnsTp=side)))
    for name in (
        "fldQty",
        "qty",
        "flLeg",
        "lotSz",
        "precision",
        "updRecvTm",
        "avgPrc",
        "flPrc",
        "multiplier",
        "genDen",
        "stkPrc",
    ):
        for label, value in NUMBERS[::4] if name not in ("fldQty", "avgPrc") else NUMBERS:
            case("trade", f"{name} {label}", trade(with_(TRADE, **{name: value})))
    case("trade", "fldQty zero", trade(with_(TRADE, fldQty="0.0")))
    case("trade", "price from flPrc", trade(with_(TRADE, avgPrc=MISSING)))
    case("trade", "avgPrc None falls to flPrc", trade(with_(TRADE, avgPrc=None, flPrc="102")))
    case("trade", "no price", trade(with_(TRADE, avgPrc=MISSING, flPrc=MISSING)))
    case("trade", "flPrc negative", trade(with_(TRADE, flPrc="-1")))
    case("trade", "timestamp from exTm", trade(with_(TRADE, flDtTm=MISSING)))
    case("trade", "blank timestamp", trade(with_(TRADE, flDtTm="")))
    case("trade", "no timestamp", trade(with_(TRADE, flDtTm=MISSING, exTm=MISSING)))
    case("trade", "symbol from sym", trade(with_(TRADE, trdSym=MISSING)))
    for segment in ("NSE_FO", "mcx_fo", "cde_fo", "xx", ""):
        case("trade", f"exSeg {segment!r}", trade(with_(TRADE, exSeg=segment)))
    for product in ("MIS", "co", "", None, "XX"):
        case("trade", f"prod {product!r}", trade(with_(TRADE, prod=product)))
    for name in ("flId", "exOrdId", "nOrdNo"):
        for label, value in (("padded", " 5 "), ("blank", ""), ("int", 5), ("none", None), ("printable", "50-12")):
            case("trade", f"{name} {label}", trade(with_(TRADE, **{name: value})))
    for name in ("flDt", "flTm", "exTm", "ordDtTm", "hsUpTm"):
        for label, value in (("blank", ""), ("none", None), ("int", 1), ("missing", MISSING)):
            case("trade", f"{name} {label}", trade(with_(TRADE, **{name: value})))
    for label, value in (
        ("blank", ""),
        ("int", 43781),
        ("zero", "0"),
        ("zeros", "000"),
        ("padded", " 43781"),
        ("65 digits", "1" * 65),
        ("bool", True),
        ("negative int", -5),
        ("big int", 2**213),
        ("too big int", 2**214),
        ("none", None),
        ("float", 43781.0),
        ("decimal", Decimal(5)),
        ("arabic-indic digits", "٤٣"),
        ("str subclass", Text("43781")),
        ("empty str subclass", Text("")),
        ("int subclass", Side.BUY),
    ):
        case("trade", f"tok {label}", trade(with_(TRADE, tok=value)))
    case("trade", "no tok", trade(with_(TRADE, tok=MISSING)))
    # Order evidence: same-order rows resolve the token.
    case("trade", "evidence resolves the token", trade(with_(TRADE, tok=""), [EVIDENCE_ROW]))
    case("trade", "evidence agrees with the token", trade(TRADE, [EVIDENCE_ROW], "XQ7KA"))
    case("trade", "evidence disagrees with the token", trade(TRADE, [with_(EVIDENCE_ROW, tok="43782")]))
    case("trade", "evidence for another order only", trade(TRADE, [with_(EVIDENCE_ROW, nOrdNo="9")]))
    case("trade", "evidence empty", trade(TRADE, []))
    case("trade", "evidence twice", trade(TRADE, [EVIDENCE_ROW, EVIDENCE_ROW]))
    case("trade", "evidence not a list", trade(TRADE, (EVIDENCE_ROW,)))
    case("trade", "evidence a dict", trade(TRADE, EVIDENCE_ROW))
    case("trade", "evidence row not a dict", trade(TRADE, [EVIDENCE_ROW, "x"]))
    case("trade", "evidence row without an order id", trade(TRADE, [with_(EVIDENCE_ROW, nOrdNo=MISSING)]))
    case("trade", "evidence segment differs", trade(TRADE, [with_(EVIDENCE_ROW, exSeg="NSE_FO")]))
    case("trade", "evidence symbol differs", trade(TRADE, [with_(EVIDENCE_ROW, trdSym="NIFTY")]))
    case("trade", "evidence symbol missing", trade(with_(TRADE, trdSym=MISSING), [EVIDENCE_ROW]))
    case("trade", "evidence product differs", trade(TRADE, [with_(EVIDENCE_ROW, prod="MIS")]))
    case("trade", "evidence product blank", trade(TRADE, [with_(EVIDENCE_ROW, prod="")]))
    case("trade", "evidence product None", trade(TRADE, [with_(EVIDENCE_ROW, prod=None)]))
    case("trade", "evidence product an int", trade(TRADE, [with_(EVIDENCE_ROW, prod=1)]))
    case("trade", "evidence product missing", trade(TRADE, [with_(EVIDENCE_ROW, prod=MISSING)]))
    case("trade", "evidence product a str subclass", trade(TRADE, [with_(EVIDENCE_ROW, prod=Text("NRML"))]))
    case("trade", "evidence product an empty str subclass", trade(TRADE, [with_(EVIDENCE_ROW, prod=Text(""))]))
    case("trade", "evidence product a decimal", trade(TRADE, [with_(EVIDENCE_ROW, prod=Decimal(1))]))
    case("trade", "evidence token missing", trade(TRADE, [with_(EVIDENCE_ROW, tok=MISSING)]))
    case("trade", "evidence token an int", trade(with_(TRADE, tok=""), [with_(EVIDENCE_ROW, tok=43781)]))
    case("trade", "evidence token zero", trade(with_(TRADE, tok=""), [with_(EVIDENCE_ROW, tok="0")]))
    case(
        "trade",
        "evidence account, unbound trade without one",
        trade(with_(TRADE, actId=MISSING, usrId=MISSING), [EVIDENCE_ROW]),
    )
    case("trade", "evidence account, unbound trade with one", trade(TRADE, [EVIDENCE_ROW]))
    case(
        "trade",
        "evidence account differs from the bound one",
        trade(TRADE, [with_(EVIDENCE_ROW, actId="ZZ9")], "XQ7KA"),
    )
    case("trade", "evidence without account, bound", trade(TRADE, [with_(EVIDENCE_ROW, actId=MISSING)], "XQ7KA"))
    case("trade", "evidence usrId differs", trade(TRADE, [with_(EVIDENCE_ROW, usrId="XQ7KB")], "XQ7KA"))
    case(
        "trade",
        "evidence extra fields are left out",
        trade(TRADE, [with_(EVIDENCE_ROW, extra={"x": 1}, usrId="XQ7KA")], "XQ7KA"),
    )
    case("trade", "evidence row with nan", trade(TRADE, [with_(EVIDENCE_ROW, ordSt=float("nan"))]))
    case(
        "trade",
        "evidence with a nested kept field",
        trade(TRADE, [with_(EVIDENCE_ROW, usrId=MISSING, prod="NRML")], "XQ7KA"),
    )
    case("trade", "evidence with int keys", trade(TRADE, [{**EVIDENCE_ROW, 5: 1}]))
    case("trade", "evidence bad row after the match", trade(TRADE, [EVIDENCE_ROW, {"nOrdNo": " 1"}]))
    case("trade", "evidence row before the match is checked", trade(TRADE, [{"nOrdNo": 1}, EVIDENCE_ROW]))
    case("trade", "evidence for an untokened trade, token text", trade(with_(TRADE, tok=MISSING), [EVIDENCE_ROW]))
    case("trade", "nested evidence fields", trade(with_(TRADE, it={"b": [1, {"c": None}], "a": 2.5})))
    case("trade", "evidence field nan", trade(with_(TRADE, it=float("inf"))))
    case("trade", "evidence field surrogate", trade(with_(TRADE, it="\udfff")))
    case("trade", "key order kept", trade(dict(reversed(list(TRADE.items())))))


POSITION = {
    "actId": "XQ7KA",
    "exSeg": "nse_fo",
    "trdSym": "NIFTY25JAN24000CE",
    "sym": "NIFTY",
    "prod": "NRML",
    "cfBuyQty": "0",
    "flBuyQty": "150",
    "cfSellQty": "0",
    "flSellQty": "75",
    "cfBuyAmt": "0.00",
    "buyAmt": "15307.50",
    "cfSellAmt": "0.00",
    "sellAmt": "7800.00",
    "genNum": "1",
    "genDen": "1",
    "prcNum": "1",
    "prcDen": "1",
    "multiplier": "1",
    "precision": "2",
    "lotSz": "75",
    "tok": "43781",
    "type": "OPTIDX",
    "optTp": "CE",
    "stkPrc": "24000.00",
    "expDt": "30 Jan, 2025",
    "series": "XX",
    "brdLtQty": "75",
    "sqrFlg": "Y",
    "posFlg": "true",
    "hsUpTm": "2025/01/14 10:21:07",
}

FUTURE = with_(
    POSITION,
    trdSym="NIFTY25JANFUT",
    type="FUTIDX",
    optTp="XX",
    stkPrc="0.00",
    cfBuyQty="75",
    flBuyQty="0",
    flSellQty="0",
    cfBuyAmt="1802343.75",
    buyAmt="0",
    sellAmt="0",
)

EQUITY = with_(
    POSITION,
    exSeg="nse_cm",
    trdSym="TCS-EQ",
    sym="TCS",
    prod="MIS",
    cfBuyQty=0,
    flBuyQty=10,
    cfSellQty=0,
    flSellQty=4,
    cfBuyAmt=0,
    buyAmt=35000.5,
    cfSellAmt=0,
    sellAmt=14010,
    lotSz="1",
)


def _record_positions() -> None:
    case("position", "an option bought and partly sold", POSITION)
    case("position", "a carried future", FUTURE)
    case("position", "an equity line with ints and floats", EQUITY)
    case("position", "not a dict", 7)
    case("position", "an OrderedDict", OrderedDict(POSITION))
    case("position", "a flat line", with_(POSITION, flSellQty="150", sellAmt="16000"))
    case(
        "position", "a short future", with_(FUTURE, cfBuyQty="0", cfBuyAmt="0", cfSellQty="75", cfSellAmt="1802343.75")
    )
    case("position", "a flat future", with_(FUTURE, flSellQty="75", sellAmt="1803000"))
    case("position", "a future on mcx", with_(FUTURE, exSeg="mcx_fo", trdSym="CRUDEOIL25JANFUT", multiplier="100"))
    case("position", "a future by exchange only", with_(FUTURE, trdSym="NIFTY JAN"))
    case("position", "an option on bfo", with_(POSITION, exSeg="bse_fo", trdSym="SENSEX2511480000PE"))
    case(
        "position",
        "a currency future",
        with_(FUTURE, exSeg="cde_fo", trdSym="USDINR25JANFUT", multiplier="1000", precision="4", cfBuyAmt="6450.2500"),
    )
    case("position", "a currency option", with_(POSITION, exSeg="cde_fo", trdSym="USDINR25JAN86CE", precision="4"))
    case("position", "an equity symbol ending CE", with_(EQUITY, trdSym="RELIANCE"))
    case("position", "an equity symbol ending FUT", with_(EQUITY, trdSym="ABCFUT"))
    case("position", "a lower-case future symbol", with_(FUTURE, trdSym=" nifty 25 jan fut "))
    case("position", "a symbol with superscript digit", with_(FUTURE, trdSym="X²CE"))
    case("position", "a symbol with arabic-indic digit", with_(FUTURE, trdSym="X٢CE"))
    case("position", "a symbol with only letters and CE", with_(FUTURE, trdSym="NICE"))
    case("position", "a symbol with ideographic space", with_(FUTURE, trdSym="NIFTY　FUT"))
    case("position", "a symbol from sym", with_(FUTURE, trdSym=MISSING, sym="NIFTY25JANFUT"))
    for name in ("cfBuyQty", "flBuyQty", "cfSellQty", "flSellQty"):
        for label, value in NUMBERS if name == "cfBuyQty" else NUMBERS[1::3]:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
        case("position", f"{name} missing", with_(POSITION, **{name: MISSING}))
    for name in ("cfBuyAmt", "buyAmt", "cfSellAmt", "sellAmt"):
        for label, value in NUMBERS if name == "buyAmt" else NUMBERS[2::4]:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
        case("position", f"{name} missing", with_(POSITION, **{name: MISSING}))
    for name in ("genNum", "genDen", "prcNum", "prcDen", "multiplier", "precision"):
        for label, value in NUMBERS[name == "genDen" :: 4]:
            case("position", f"{name} {label}", with_(POSITION, **{name: value}))
        case("position", f"{name} missing", with_(POSITION, **{name: MISSING}))
    for precision in ("0", "8", "9", "-1", "2.0", "2.5", 3):
        case("position", f"precision {precision!r}", with_(POSITION, precision=precision))
    case("position", "an amount on a zero quantity", with_(POSITION, cfBuyAmt="1"))
    case("position", "a zero amount on a zero quantity", with_(POSITION, cfBuyAmt="-0"))
    case("position", "negative zero amounts", with_(POSITION, buyAmt="-0", sellAmt="-0.00"))
    case("position", "a negative amount", with_(POSITION, sellAmt="-1"))
    case("position", "an odd price ratio", with_(POSITION, genNum="2", genDen="3", prcNum="7", prcDen="11"))
    case(
        "position",
        "a tiny ratio",
        with_(
            POSITION,
            genNum="0.0000000000000001",
            prcNum="0.0000000000000001",
            multiplier="0.0000000000000001",
            genDen="9" * 64,
            prcDen="9" * 64,
        ),
    )
    case(
        "position",
        "a huge ratio",
        with_(
            POSITION,
            genNum="9" * 64,
            prcNum="9" * 64,
            multiplier="9" * 64,
            genDen="0.0000000000000001",
            prcDen="0.0000000000000001",
        ),
    )
    case("position", "huge quantities", with_(POSITION, cfBuyQty="9" * 64, flBuyQty="9" * 64, cfBuyAmt="9" * 64))
    case("position", "huge amounts", with_(POSITION, cfBuyAmt="9" * 64, buyAmt="9" * 64, sellAmt="1E+63"))
    case("position", "quantities past 28 digits", with_(POSITION, cfBuyQty="1" + "0" * 40, flBuyQty="1", cfBuyAmt="5"))
    case("position", "quantities with exponents", with_(POSITION, cfBuyQty="1E+2", flBuyQty="0E+3", flSellQty="5E+1"))
    case("position", "quantities as floats", with_(POSITION, cfBuyQty=0.0, flBuyQty=150.0, flSellQty=75.0))
    case("position", "a negative zero quantity", with_(POSITION, cfBuyQty="-0", cfSellQty=-0.0))
    case("position", "rounding half even", with_(EQUITY, flBuyQty=8, buyAmt="1.00", flSellQty=0, sellAmt=0))
    case("position", "rounding half even up", with_(EQUITY, flBuyQty=8, buyAmt="1.40", flSellQty=0, sellAmt=0))
    case(
        "position", "precision 0 rounding", with_(EQUITY, precision="0", flBuyQty=2, buyAmt="5", flSellQty=0, sellAmt=0)
    )
    case(
        "position", "a small loss rounds to -0.00", with_(EQUITY, flBuyQty=3, buyAmt="10", flSellQty=3, sellAmt="9.999")
    )
    case("position", "a recurring average", with_(EQUITY, flBuyQty=3, buyAmt="10", flSellQty=1, sellAmt="3"))
    case("position", "a loss", with_(EQUITY, flBuyQty=3, buyAmt="300", flSellQty=3, sellAmt="150.75"))
    case("position", "sold more than bought", with_(EQUITY, flBuyQty=2, buyAmt="200", flSellQty=5, sellAmt="600"))
    case(
        "position",
        "all sold from carry",
        with_(EQUITY, cfBuyQty=5, cfBuyAmt="500", flBuyQty=0, buyAmt=0, flSellQty=5, sellAmt="505.55"),
    )
    case(
        "position",
        "precision 8 on a currency",
        with_(POSITION, exSeg="cde_fo", precision="8", multiplier="1000", buyAmt="12904.123456789"),
    )
    case("position", "exponent amounts", with_(POSITION, buyAmt="1.530750E+4", sellAmt="7.8E+3"))
    case("position", "an amount with 16 decimals", with_(POSITION, buyAmt="15307.5000000000000001"))
    for segment in ("NSE_FO", "xx", "", None):
        case("position", f"exSeg {segment!r}", with_(POSITION, exSeg=segment))
    for product in ("BO", "intraday", "", None, "X"):
        case("position", f"prod {product!r}", with_(POSITION, prod=product))
    case("position", "no symbol", with_(POSITION, trdSym=MISSING, sym=MISSING))
    case("position", "blank symbol", with_(POSITION, trdSym=""))
    case("position", "symbol int", with_(POSITION, trdSym=5))
    case("position", "key order kept", dict(reversed(list(POSITION.items()))))


HOLDING = {
    "displaySymbol": "TCS",
    "averagePrice": 3400.5,
    "quantity": 10,
    "exchangeSegment": "nse_cm",
    "exchangeIdentifier": "11536",
    "holdingCost": 34005,
    "mktValue": 35000,
    "scripId": "TCS-EQ",
    "instrumentToken": 11536,
    "instrumentType": "Equity",
    "isAlternateScrip": False,
    "closingPrice": 3500,
    "symbol": "TCS",
    "sellableQuantity": 10,
    "securityType": "Stock",
    "securitySubType": "EQ",
    "instrumentName": "TATA CONSULTANCY SERV LT",
    "commonScripCode": "TCS",
}


def _record_holdings() -> None:
    case("holding", "an equity holding", HOLDING)
    case("holding", "not a dict", "TCS")
    case("holding", "an OrderedDict", OrderedDict(HOLDING))
    case(
        "holding",
        "the OMS spellings",
        {"trdSym": "INFY-EQ", "exSeg": "bse_cm", "quantity": "5", "avgPrc": "1500", "pnl": "-12.5"},
    )
    case("holding", "a gain", with_(HOLDING, unrealisedGainLoss="995.0"))
    case("holding", "symbol from symbol", with_(HOLDING, displaySymbol=MISSING))
    case("holding", "symbol None falls through", with_(HOLDING, displaySymbol=None))
    case("holding", "symbol blank", with_(HOLDING, displaySymbol=""))
    case("holding", "no symbol", with_(HOLDING, displaySymbol=MISSING, symbol=MISSING))
    case("holding", "exchange from exSeg", with_(HOLDING, exchangeSegment=MISSING, exSeg="nse_cm"))
    case("holding", "quantity from sellableQuantity", with_(HOLDING, quantity=MISSING))
    case("holding", "quantity None falls through", with_(HOLDING, quantity=None))
    case("holding", "no quantity", with_(HOLDING, quantity=MISSING, sellableQuantity=MISSING))
    for name in ("displaySymbol", "exchangeSegment"):
        for label, value in TEXTS[name == "exchangeSegment" :: 2]:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
    for segment in ("bse_cm", "NSE_CM", "nse_fo", "mcx_fo", "xx"):
        case("holding", f"exchangeSegment {segment!r}", with_(HOLDING, exchangeSegment=segment))
    for name in ("quantity", "averagePrice", "closingPrice", "unrealisedGainLoss"):
        for label, value in NUMBERS if name == "quantity" else NUMBERS[1::3]:
            case("holding", f"{name} {label}", with_(HOLDING, **{name: value}))
    case("holding", "average from avgPrc", with_(HOLDING, averagePrice=None, avgPrc="10"))
    case("holding", "pnl from pnl", with_(HOLDING, pnl=5))
    case("holding", "key order kept", dict(reversed(list(HOLDING.items()))))


MARGIN_DATA = {
    "stat": "Ok",
    "stCode": 200,
    "ordMrgn": "1234.56",
    "reqdMrgn": "0.00",
    "avlCash": "50000.00",
    "insufFund": "0.00",
    "rmsVldtd": "OK",
    "totMrgnUsd": "1234.56",
    "mrgnUsd": "1234.56",
    "avlMrgn": "48765.44",
}


def margin(**changes: Any) -> dict[str, Any]:
    return {"data": with_(MARGIN_DATA, **changes)}


def _record_margins() -> None:
    case("margin", "a margin check", margin())
    case("margin", "insufficient funds", margin(ordMrgn="80000", insufFund="30000", rmsVldtd="NOT_OK", avlCash=50000))
    case("margin", "with an outer status", {"status": "success", "data": dict(MARGIN_DATA)})
    case("margin", "no optional fields", margin(totMrgnUsd=MISSING, mrgnUsd=MISSING, avlMrgn=MISSING))
    case("margin", "not a dict", [MARGIN_DATA])
    case("margin", "no data", {"stat": "Ok"})
    case("margin", "data None", {"data": None})
    case("margin", "data a list", {"data": [MARGIN_DATA]})
    case("margin", "data an OrderedDict", {"data": OrderedDict(MARGIN_DATA)})
    case("margin", "an OrderedDict envelope", OrderedDict(data=MARGIN_DATA))
    case("margin", "an int-keyed envelope", {"data": MARGIN_DATA, 1: 2})
    case("margin", "int keys in data", {"data": {**MARGIN_DATA, 1: 2}})
    for status in ("ok", "OK", "Not_Ok", "", None, 1, "success", "Ok "):
        case("margin", f"stat {status!r}", margin(stat=status))
    case("margin", "no stat", margin(stat=MISSING))
    for code in (200, 201, 400, "200", True, 200.0, None, 10**30):
        case("margin", f"stCode {code!r}", margin(stCode=code))
    case("margin", "no stCode", margin(stCode=MISSING))
    for name in ("ordMrgn", "reqdMrgn", "avlCash", "insufFund"):
        for label, value in NUMBERS if name == "ordMrgn" else NUMBERS[2::5]:
            case("margin", f"{name} {label}", margin(**{name: value}))
        case("margin", f"{name} missing", margin(**{name: MISSING}))
    for name in ("totMrgnUsd", "mrgnUsd", "avlMrgn"):
        for label, value in NUMBERS[3::6]:
            case("margin", f"{name} {label}", margin(**{name: value}))
    for amount in (
        "1",
        "1.5",
        "1.50",
        "1.234",
        "1.2300",
        "0",
        "-0",
        "0.000",
        "1E+3",
        "0E+3",
        "1.000000000000000",
        "0.0000000000000001",
        "12345678901234567890123456789012.5",
    ):
        case("margin", f"ordMrgn {amount!r} formatting", margin(ordMrgn=amount))
    for flag in ("OK", "NOT_OK", "ok", "", None, "YES"):
        case("margin", f"rmsVldtd {flag!r}", margin(rmsVldtd=flag))
    case("margin", "rmsVldtd missing", margin(rmsVldtd=MISSING))
    case("margin", "extra fields are not evidence", margin(extra={"x": 1}, actId="XQ7KA"))
    case("margin", "an outer failure is not checked", {"stat": "Not_Ok", "data": dict(MARGIN_DATA)})
    case("margin", "key order kept", {"data": dict(reversed(list(MARGIN_DATA.items())))})


HISTORY_ROWS = [
    HISTORY_ROW,
    with_(HISTORY_ROW, ordSt="validation pending"),
    with_(HISTORY_ROW, ordSt="put order req received"),
]


def _record_history() -> None:
    nested = {"data": {"stat": "Ok", "stCode": 200, "data": HISTORY_ROWS}}
    flat = {"stat": "Ok", "stCode": 200, "data": HISTORY_ROWS}
    case("order_history", "the nested envelope", nested)
    case("order_history", "the flat envelope", flat)
    case("order_history", "nested with outer success", {"status": "success", "data": nested["data"]})
    case("order_history", "flat with status success", {"status": "success", "data": HISTORY_ROWS})
    case("order_history", "flat with status Success", {"status": "Success", "data": HISTORY_ROWS})
    case("order_history", "flat with stCode 1000", {"stat": "ok", "stCode": 1000, "data": HISTORY_ROWS})
    case("order_history", "flat with stCode 201", {"stat": "Ok", "stCode": 201, "data": HISTORY_ROWS})
    case("order_history", "flat with stCode as text", {"stat": "Ok", "stCode": "200", "data": HISTORY_ROWS})
    case("order_history", "flat with stCode True", {"stat": "Ok", "stCode": True, "data": HISTORY_ROWS})
    case("order_history", "flat with stCode None", {"stat": "Ok", "stCode": None, "data": HISTORY_ROWS})
    case("order_history", "flat with no status", {"data": HISTORY_ROWS})
    case("order_history", "nested with no inner status", {"data": {"data": HISTORY_ROWS}})
    case("order_history", "nested with inner status success", {"data": {"status": "success", "data": HISTORY_ROWS}})
    case(
        "order_history",
        "nested with a status in a third layer",
        {"data": {"data": {"stat": "Ok", "data": HISTORY_ROWS}}},
    )
    case("order_history", "empty rows", {"stat": "Ok", "data": []})
    case("order_history", "nested empty rows", {"data": {"stat": "Ok", "data": []}})
    case("order_history", "rows not a list", {"stat": "Ok", "data": "rows"})
    case("order_history", "rows a tuple", {"stat": "Ok", "data": tuple(HISTORY_ROWS)})
    case("order_history", "a row not a dict", {"stat": "Ok", "data": [HISTORY_ROW, ["x"]]})
    case("order_history", "a row an OrderedDict", {"stat": "Ok", "data": [OrderedDict(HISTORY_ROW)]})
    case("order_history", "a row with int keys", {"stat": "Ok", "data": [{**HISTORY_ROW, 1: 1}]})
    case("order_history", "nested row with int keys", {"data": {"stat": "Ok", "data": [{1: 1}]}})
    case(
        "order_history",
        "rows with foreign values",
        {"stat": "Ok", "data": [with_(HISTORY_ROW, qty=Decimal(75), prc=float("nan"))]},
    )
    case(
        "order_history",
        "rows keep their key order",
        {"stat": "Ok", "data": [dict(reversed(list(HISTORY_ROW.items())))]},
    )
    case("order_history", "not a dict", HISTORY_ROWS)
    case("order_history", "None", None)
    case("order_history", "an OrderedDict", OrderedDict(stat="Ok", data=HISTORY_ROWS))
    case("order_history", "int keys", {"stat": "Ok", "data": HISTORY_ROWS, 1: 1})
    case("order_history", "nested int keys", {"data": {"stat": "Ok", "data": HISTORY_ROWS, 1: 1}})
    for name, value in (
        ("stat", "Not_Ok"),
        ("stat", "NOT_OK"),
        ("stat", 1),
        ("stat", None),
        ("status", "error"),
        ("status", 1),
        ("status", "ok"),
        ("status", "OK"),
        ("status", "K"),
        ("stat", "oK"),
        ("stat", "ok\udc00"),
        ("status", None),
    ):
        case("order_history", f"flat {name} {value!r}", {name: value, "data": HISTORY_ROWS})
        case(
            "order_history",
            f"nested {name} {value!r}",
            {"data": {name: value, "stat": "Ok", "data": HISTORY_ROWS}}
            if name == "status"
            else {"data": {name: value, "data": HISTORY_ROWS}},
        )
        case("order_history", f"outer {name} {value!r}", {name: value, "data": {"stat": "Ok", "data": HISTORY_ROWS}})
    case("order_history", "status and stat agree", {"status": "success", "stat": "Ok", "data": HISTORY_ROWS})
    case("order_history", "status ok and stat ok", {"status": "ok", "stat": "ok", "data": HISTORY_ROWS})
    case("order_history", "status and stat disagree", {"status": "success", "stat": "Not_Ok", "data": HISTORY_ROWS})
    case(
        "order_history",
        "status and stat disagree with a message",
        {"status": "success", "stat": "Not_Ok", "message": "x", "data": HISTORY_ROWS},
    )
    case("order_history", "status fails, stat ok", {"status": "error", "stat": "Ok", "data": HISTORY_ROWS})
    for key, value in (
        ("Error", "boom"),
        ("Error", None),
        ("Error Message", "2fa"),
        ("error", []),
        ("error", [{"code": "500"}]),
    ):
        case("order_history", f"flat {key} {value!r}", {"stat": "Ok", key: value, "data": HISTORY_ROWS})
        case("order_history", f"nested {key} {value!r}", {"data": {"stat": "Ok", key: value, "data": HISTORY_ROWS}})
    case("order_history", "an embedded exception", {"stat": "Ok", "Error": ValueError("x"), "data": HISTORY_ROWS})
    for key, value in (
        ("stCode", 400),
        ("stCode", 399),
        ("stCode", 10**30),
        ("stCode", -(10**30)),
        ("code", 400),
        ("code", 399),
        ("code", "400"),
        ("code", "399"),
        ("code", "500"),
        ("code", "4000"),
        ("code", "too_many_requests"),
        ("code", "４００"),
        ("code", "40a"),
        ("code", True),
        ("status_code", 200),
        ("status_code", 404),
        ("status_code", 99),
        ("status_code", 600),
        ("status_code", "200"),
        ("status_code", 200.0),
        ("status_code", None),
        ("code", None),
        ("code", 10**30),
        ("status_code", 10**30),
    ):
        case("order_history", f"flat {key} {value!r}", {"stat": "Ok", key: value, "data": HISTORY_ROWS})
        case("order_history", f"nested {key} {value!r}", {"data": {"stat": "Ok", key: value, "data": HISTORY_ROWS}})
    case(
        "order_history",
        "an outer stCode on the nested envelope",
        {"stCode": 201, "data": {"stat": "Ok", "data": HISTORY_ROWS}},
    )
    case("order_history", "an outer rate limit", {"code": "429", "data": {"stat": "Ok", "data": HISTORY_ROWS}})
    case(
        "order_history",
        "a deep third layer that fails",
        {"data": {"stat": "Ok", "data": {"stat": "Not_Ok", "data": HISTORY_ROWS}}},
    )


def _record_non_records() -> None:
    for kind in ("order", "position", "holding"):
        for label, value in (
            ("a list", []),
            ("an int", 1),
            ("a str", "x"),
            ("a tuple", ("a",)),
            ("a decimal", Decimal(1)),
            ("an empty dict", {}),
        ):
            case(kind, f"the record is {label}", value)
    case("margin", "the answer is an empty dict", {})
    case("order_history", "the answer is an empty dict", {})
    case("trade", "the row is an empty dict", trade({}))


def main() -> None:
    for record in (
        _record_non_records,
        _record_orders,
        _record_history,
        _record_trades,
        _record_positions,
        _record_holdings,
        _record_margins,
    ):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/kotakneo_reads.py",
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
