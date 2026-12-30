"""Record golden vectors for flinttrade-brokers' Upstox write path.

``flinttrade_brokers::upstox`` builds Upstox's place, modify and cancel
requests and reads their answers the way the gateway's ``UpstoxAdapter`` and
``upstox_mapping`` do in Python. This script drives the Python adapter with a
stand-in client (it records the request the adapter would send and answers
with a made-up Upstox reply) and an instrument resolver, and writes::

    crates/brokers/tests/vectors/upstox_writes.json

Nothing here talks to Upstox. Each case holds ``kind``, ``note``, its inputs
and ``python``: the client call the adapter made (``call``) with its
parameters (``params``) and the ids it acknowledged (``ids``), or the error it
raised (``error`` is the exception's class, ``message`` its text). The kinds:

- ``place``: an ``Order`` (its fields, as the gate signs them), the resolved
  instrument key, the session's algo id and the reply to answer with;
- ``modify``: an order id and the changes;
- ``cancel``: an order id;
- ``ack``: a placement reply read by ``extract_order_ids``;
- ``error``: an error answer (HTTP status, body, reason) read by
  ``map_upstox_error``, with the class, message and broker code.

A case where Rust deliberately differs names its Known-failures register row
(docs/RUST.md) under ``register`` and holds the Rust answer under ``rust``.

Run it with the repository's virtual environment::

    uv run python scripts/record_core_vectors/upstox_writes.py
"""

from __future__ import annotations

import asyncio
import json
from copy import deepcopy
from pathlib import Path
from typing import Any

from flinttrade_core.models import Order
from flinttrade_gateway.brokers import upstox_mapping as M
from flinttrade_gateway.brokers._base import ROUTER_TOKEN, Session
from flinttrade_gateway.brokers.upstox import UpstoxAdapter

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "brokers" / "tests" / "vectors" / "upstox_writes.json"

CASES: list[dict[str, Any]] = []

# Made-up instrument keys in Upstox's SEGMENT|TOKEN form.
KEYS = {
    "NSE": "NSE_EQ|INE000A01011",
    "BSE": "BSE_EQ|INE000A01011",
    "NFO": "NSE_FO|43919",
    "BFO": "BSE_FO|1100",
    "MCX": "MCX_FO|441",
    "CDS": "NCD_FO|1201",
    "BCD": "BCD_FO|1301",
}

ACK_V2 = {"status": "success", "data": {"order_id": "250101000000001"}}
ACK_V3 = {"status": "success", "data": {"order_ids": ["250101000000001", "250101000000002"]}}
ACK_GTT = {"status": "success", "data": {"gtt_order_ids": ["GTT-C25010100000001"]}}


class _Client:
    """Records the one write call the adapter makes and answers with ``reply``."""

    def __init__(self, reply: Any) -> None:
        self.reply = reply
        self.calls: list[tuple[str, Any]] = []

    def _record(self, name: str, params: Any) -> Any:
        self.calls.append((name, deepcopy(params)))
        return deepcopy(self.reply)

    def place_order(self, params: dict[str, Any]) -> Any:
        return self._record("place_order", params)

    def place_order_v3(self, params: dict[str, Any]) -> Any:
        return self._record("place_order_v3", params)

    def place_gtt_order(self, params: dict[str, Any]) -> Any:
        return self._record("place_gtt_order", params)

    def modify_order(self, params: dict[str, Any]) -> Any:
        return self._record("modify_order", params)

    def modify_gtt_order(self, params: dict[str, Any]) -> Any:
        return self._record("modify_gtt_order", params)

    def cancel_order(self, order_id: str) -> Any:
        return self._record("cancel_order", order_id)

    def cancel_gtt_order(self, params: dict[str, Any]) -> Any:
        return self._record("cancel_gtt_order", params)


def _session(algo_id: str = "") -> Session:
    return Session(
        access_token="made-up", expires_at=4_102_444_800.0, account_id="A1", adapter_id="upstox", algo_id=algo_id
    )


def _outcome(client: _Client, run: Any) -> dict[str, Any]:
    try:
        result = asyncio.run(run)
    except Exception as exc:  # noqa: BLE001 - every refusal is recorded
        out: dict[str, Any] = {"error": type(exc).__name__, "message": str(exc)}
        if client.calls:
            out["call"], out["params"] = client.calls[0]
        return out
    out = {}
    if client.calls:
        out["call"], out["params"] = client.calls[0]
    order_ids = getattr(result, "order_ids", None)
    if order_ids is not None:
        out["ids"] = list(order_ids)
        out["id_field"] = result.id_field
    return out


def _gate_fields(order: Order) -> dict[str, Any]:
    """The order's fields as the gate signs them (enums as their codes)."""
    return json.loads(order.model_dump_json())


def place(
    note: str,
    fields: dict[str, Any],
    *,
    key: str | None = None,
    tag: str = "",
    reply: Any = None,
    register: str | None = None,
    rust: Any = None,
) -> None:
    order = Order(**fields)
    instrument_key = KEYS.get(order.exchange.value, "NSE_EQ|INE000A01011") if key is None else key
    reply = ACK_V2 if reply is None else reply
    client = _Client(reply)
    adapter = UpstoxAdapter(client_factory=lambda _s: client, instrument_resolver=lambda _sym, _exch: instrument_key)
    entry: dict[str, Any] = {
        "kind": "place",
        "note": note,
        "order": _gate_fields(order),
        "instrument_key": instrument_key,
        "tag": tag,
        "reply": reply,
        "python": _outcome(client, adapter.place_order(_session(tag), order, _router_token=ROUTER_TOKEN)),
    }
    if register:
        entry["register"] = register
        entry["rust"] = rust
    CASES.append(entry)


def modify(note: str, order_id: str, changes: dict[str, Any], *, register: str | None = None, rust: Any = None) -> None:
    client = _Client({"status": "success", "data": {"order_id": order_id}})
    adapter = UpstoxAdapter(client_factory=lambda _s: client)
    entry: dict[str, Any] = {
        "kind": "modify",
        "note": note,
        "order_id": order_id,
        "changes": changes,
        "python": _outcome(
            client, adapter.modify_order(_session(), order_id, deepcopy(changes), _router_token=ROUTER_TOKEN)
        ),
    }
    if register:
        entry["register"] = register
        entry["rust"] = rust
    CASES.append(entry)


def cancel(note: str, order_id: str, *, register: str | None = None, rust: Any = None) -> None:
    client = _Client({"status": "success", "data": {"order_id": order_id}})
    adapter = UpstoxAdapter(client_factory=lambda _s: client)
    entry: dict[str, Any] = {
        "kind": "cancel",
        "note": note,
        "order_id": order_id,
        "python": _outcome(client, adapter.cancel_order(_session(), order_id, _router_token=ROUTER_TOKEN)),
    }
    if register:
        entry["register"] = register
        entry["rust"] = rust
    CASES.append(entry)


def ack(note: str, reply: Any, *, register: str | None = None, rust: Any = None) -> None:
    try:
        python: dict[str, Any] = {"ids": M.extract_order_ids(deepcopy(reply))}
    except Exception as exc:  # noqa: BLE001 - every refusal is recorded
        python = {"error": type(exc).__name__}
    entry: dict[str, Any] = {"kind": "ack", "note": note, "reply": reply, "python": python}
    if register:
        entry["register"] = register
        entry["rust"] = rust
    CASES.append(entry)


class ApiException(Exception):  # noqa: N818 - the SDK's own class name, which the mapping duck-types
    """Stands in for the Upstox SDK's ``rest.ApiException``."""

    def __init__(self, status: int, body: str, reason: str) -> None:
        super().__init__(reason)
        self.status = status
        self.body = body.encode("utf-8")
        self.reason = reason


def error(
    note: str, status: int, body: str, reason: str = "", *, register: str | None = None, rust: Any = None
) -> None:
    mapped = M.map_upstox_error(ApiException(status, body, reason))
    entry: dict[str, Any] = {
        "kind": "error",
        "note": note,
        "status": status,
        "body": body,
        "reason": reason,
        "python": {
            "error": type(mapped).__name__,
            "message": str(mapped.args[0]) if mapped.args else "",
            "broker_code": getattr(mapped, "broker_code", None),
        },
    }
    if register:
        entry["register"] = register
        entry["rust"] = rust
    CASES.append(entry)


# ---------------------------------------------------------------------------
# Cases
# ---------------------------------------------------------------------------


def _record_places() -> None:
    base = {
        "symbol": "RELIANCE",
        "action": "BUY",
        "exchange": "NSE",
        "pricetype": "LIMIT",
        "price": "2500.5",
        "quantity": "10",
    }
    for exchange in ("NSE", "BSE", "NFO", "BFO", "MCX", "CDS", "BCD"):
        for product in ("MIS", "CNC", "NRML"):
            for action in ("BUY", "SELL"):
                place(
                    f"{exchange} {product} {action}",
                    {**base, "exchange": exchange, "product": product, "action": action},
                )
    for pricetype, price, trigger in (
        ("MARKET", "0", "0"),
        ("LIMIT", "101.05", "0"),
        ("SL", "99.5", "100"),
        ("SL-M", "0", "100.25"),
        ("LIMIT", "0.05", "0"),
        ("LIMIT", "123456.75", "0"),
        ("LIMIT", "101.0500", "0"),
        ("SL", "-12.5", "-12"),
    ):
        place(
            f"{pricetype} at {price} trigger {trigger}",
            {**base, "pricetype": pricetype, "price": price, "trigger_price": trigger},
        )
    place(
        "product MTF refused",
        {**base, "product": "MTF"},
        register="upstox-mtf-orders",
        rust={
            "call": "place_order",
            "params": {
                "instrument_token": "NSE_EQ|INE000A01011",
                "quantity": 10,
                "product": "MTF",
                "validity": "DAY",
                "price": 2500.5,
                "order_type": "LIMIT",
                "transaction_type": "BUY",
                "disclosed_quantity": 0,
                "trigger_price": 0.0,
                "is_amo": False,
                "tag": "",
            },
            "ids": ["250101000000001"],
            "id_field": "order_ids",
        },
    )
    for validity in (None, "", "DAY", "IOC", "day", " ioc ", "GTT", "EOS", "GTC"):
        place(f"validity {validity!r}", {**base, "validity": validity})
    for quantity in ("1", "75", "1800", "10.0", "1e2", " 5 ", "+3", "0", "-1", "1.5", "abc", ""):
        place(f"quantity {quantity!r}", {**base, "quantity": quantity})
    for disclosed in ("0", "5", "10", "11", "-1", "2.5"):
        place(f"disclosed quantity {disclosed!r}", {**base, "disclosed_quantity": disclosed})
    for variety in ("regular", "amo", "", "AMO", "Regular"):
        place(f"variety {variety!r}", {**base, "variety": variety})
    for variety in ("bracket", "cover", "BO"):
        place(f"variety {variety!r} refused", {**base, "variety": variety})
    place(
        "iceberg goes to the v3 sliced place",
        {**base, "exchange": "NFO", "symbol": "NIFTY26DEC24000CE", "variety": "iceberg", "quantity": "3600"},
        reply=ACK_V3,
    )
    place("iceberg amo flags", {**base, "variety": "ICEBERG"}, reply=ACK_V3)
    place(
        "iceberg with market protection refused",
        {**base, "variety": "iceberg", "market_protection": True},
        reply=ACK_V3,
    )
    place("regular with market protection refused", {**base, "market_protection": True})
    place("regular with market protection off refused", {**base, "market_protection": False})
    place(
        "gtt goes to the GTT place",
        {**base, "variety": "gtt", "pricetype": "LIMIT", "price": "100", "trigger_price": "99"},
        reply=ACK_GTT,
        register="upstox-gtt-not-ported",
        rust={"error": "variety_not_ported"},
    )
    for tag in ("", "ALGO-7"):
        place(f"session algo id {tag!r} becomes the tag", base, tag=tag)
    place("an index segment key", {**base, "exchange": "NSE_INDEX", "symbol": "NIFTY 50"}, key="NSE_INDEX|Nifty 50")
    place("resolver key on another segment refused", base, key="NSE_FO|43919")
    place("resolver key without a token refused", base, key="NSE_EQ|")
    place("resolver key without a bar refused", base, key="NSE_EQ")
    place(
        "an exchange Upstox does not serve",
        {**base, "exchange": "NCDEX", "symbol": "GUARSEED"},
        key="NCDEX|1",
        register="upstox-write-unknown-exchange",
        rust={"error": "unsupported_exchange"},
    )
    place(
        "price text that is not a number",
        {**base, "price": "abc"},
        register="upstox-write-number-text",
        rust={"error": "bad_price"},
    )
    place("blank price", {**base, "price": ""}, register="upstox-write-number-text", rust={"error": "bad_price"})
    place(
        "blank trigger", {**base, "trigger_price": ""}, register="upstox-write-number-text", rust={"error": "bad_price"}
    )
    place(
        "quantity past 64 bits",
        {**base, "quantity": "1e30"},
        register="upstox-write-number-text",
        rust={"error": "bad_quantity"},
    )
    for reply in (
        {"status": "success", "data": {"order_id": "250101000000009"}},
        {"status": "success", "data": {"order_ids": ["1", "2"]}},
        {"status": "success", "data": {"order_ids": ["1", "2"], "order_id": "1"}},
        {"status": "success", "data": {"order_ids": ["1", "2"], "order_id": "2"}},
        {"status": "error", "data": {"order_id": "1"}},
        {"status": "success", "errors": [{"message": "x"}], "data": {"order_id": "1"}},
        {"status": "success", "data": {}},
    ):
        place(f"reply {json.dumps(reply)}", base, reply=reply)


def _record_modifies() -> None:
    oid = "250101000000001"
    for changes in (
        {"pricetype": "LIMIT", "price": "101.5", "quantity": "10"},
        {"pricetype": "MARKET", "quantity": "5"},
        {"pricetype": "SL", "price": "99", "trigger_price": "100", "quantity": "10"},
        {"pricetype": "SL-M", "trigger_price": "100.05"},
        {"order_type": "LIMIT", "price": "99.95"},
        {"price": "101"},
        {},
        {"pricetype": "limit", "price": "101"},
        {"pricetype": "LIMIT", "price": "101", "validity": "IOC"},
        {"pricetype": "LIMIT", "price": "101", "validity": "GTT"},
        {"pricetype": "LIMIT", "price": "101", "quantity": "0"},
        {"pricetype": "LIMIT", "price": "101", "quantity": "1.5"},
        {"pricetype": "LIMIT", "price": "101", "quantity": "10", "disclosed_quantity": "11"},
        {"pricetype": "LIMIT", "price": "101", "disclosed_quantity": "5"},
        {
            "pricetype": "LIMIT",
            "price": "101",
            "quantity": "10",
            "disclosed_quantity": "5",
            "symbol": "RELIANCE",
            "exchange": "NSE",
        },
    ):
        modify(f"changes {json.dumps(changes)}", oid, changes)
    modify(
        "an unknown order type is passed through",
        oid,
        {"pricetype": "BRACKET", "price": "101"},
        register="upstox-write-raw-order-type",
        rust={"error": "unknown_order_type"},
    )
    modify(
        "price text that is not a number",
        oid,
        {"pricetype": "LIMIT", "price": "abc"},
        register="upstox-write-number-text",
        rust={"error": "bad_price"},
    )
    modify(
        "a GTT id goes to the GTT modify",
        "GTT-C25010100000001",
        {"type": "SINGLE", "quantity": "10", "rules": []},
        register="upstox-gtt-not-ported",
        rust={"error": "variety_not_ported"},
    )


def _record_cancels() -> None:
    for order_id in ("250101000000001", "1", "ABC-123"):
        cancel(f"order {order_id}", order_id)
    cancel(
        "a GTT id goes to the GTT cancel",
        "GTT-C25010100000001",
    )
    cancel(
        "a lower-case GTT id goes to the GTT cancel",
        "gtt-c1",
    )


def _record_acks() -> None:
    for note, reply in (
        ("v2 order id", {"status": "success", "data": {"order_id": "1"}}),
        ("v3 order ids", {"status": "success", "data": {"order_ids": ["1", "2", "3"]}}),
        ("no status", {"data": {"order_id": "1"}}),
        ("bare data", {"order_id": "7"}),
        ("bare ids", {"order_ids": ["7", "8"]}),
        ("status error", {"status": "error", "data": {"order_id": "1"}}),
        ("status partial", {"status": "partial_success", "data": {"order_id": "1"}}),
        ("errors empty list", {"status": "success", "errors": [], "data": {"order_id": "1"}}),
        ("errors null", {"status": "success", "errors": None, "data": {"order_id": "1"}}),
        ("errors listed", {"status": "success", "errors": [{"errorCode": "UDAPI1"}], "data": {"order_id": "1"}}),
        ("errors not a list", {"status": "success", "errors": "x", "data": {"order_id": "1"}}),
        ("data a list", {"status": "success", "data": ["1"]}),
        ("data null", {"status": "success", "data": None}),
        ("ids empty", {"status": "success", "data": {"order_ids": []}}),
        ("ids not a list", {"status": "success", "data": {"order_ids": "1"}}),
        ("ids duplicated", {"status": "success", "data": {"order_ids": ["1", "1"]}}),
        ("ids with a number", {"status": "success", "data": {"order_ids": ["1", 2]}}),
        ("alias agrees", {"status": "success", "data": {"order_ids": ["1", "2"], "order_id": "1"}}),
        ("alias conflicts", {"status": "success", "data": {"order_ids": ["1", "2"], "order_id": "2"}}),
        ("ids null, id given", {"status": "success", "data": {"order_ids": None, "order_id": "4"}}),
        ("id a number", {"status": "success", "data": {"order_id": 1}}),
        ("id blank", {"status": "success", "data": {"order_id": ""}}),
        ("id padded", {"status": "success", "data": {"order_id": " 1"}}),
        ("id with a space", {"status": "success", "data": {"order_id": "1 2"}}),
        ("id with a tab", {"status": "success", "data": {"order_id": "1\t2"}}),
        ("id with a control", {"status": "success", "data": {"order_id": "1\u00072"}}),
        ("no id", {"status": "success", "data": {}}),
        ("id null", {"status": "success", "data": {"order_id": None}}),
        ("not a dict", ["1"]),
    ):
        ack(note, reply)
    ack(
        "id outside ASCII",
        {"status": "success", "data": {"order_id": "\u0661\u0662"}},
        register="upstox-order-id-ascii",
        rust={"error": "UpstoxMappingError"},
    )


def _record_errors() -> None:
    def body(code: str, message: str) -> str:
        return json.dumps({"status": "error", "errors": [{"errorCode": code, "message": message}]})

    for status, code, message in (
        (401, "UDAPI100050", "Invalid token used to access API"),
        (403, "UDAPI100036", "Forbidden"),
        (400, "UDAPI100050", "Invalid token"),
        (400, "UDAPI1", "Unauthorized request"),
        (429, "UDAPI10000", "Too many requests"),
        (400, "UDAPI2", "Rate limit exceeded"),
        (400, "UDAPI100013", "Insufficient funds"),
        (400, "UDAPI3", "Margin shortfall for this order"),
        (400, "UDAPI4", "Not enough funds"),
        (400, "UDAPI100011", "Invalid quantity"),
        (400, "UDAPI5", "Quantity must be in lot size multiples"),
        (400, "UDAPI6", "Order exceeds freeze quantity"),
        (400, "UDAPI7", "Price is out of circuit"),
        (400, "UDAPI8", "Invalid tick size"),
        (400, "UDAPI9", "Invalid price"),
        (400, "UDAPI100049", "Instrument key is invalid"),
        (404, "UDAPI10", "Order not found"),
        (500, "UDAPI11", "Something went wrong"),
        (503, "UDAPI12", "Service unavailable"),
        (200, "UDAPI13", "Odd"),
    ):
        error(f"{status} {code} {message}", status, body(code, message), "Reason")
    error("flat body", 400, json.dumps({"errorCode": "UDAPI14", "message": "Order rejected"}), "Bad Request")
    error(
        "snake case code",
        400,
        json.dumps({"errors": [{"error_code": "UDAPI15", "message": "Invalid quantity"}]}),
        "Bad Request",
    )
    error("number code", 400, json.dumps({"errors": [{"errorCode": 1234, "message": "Bad"}]}), "Bad Request")
    error(
        "empty message, reason used",
        400,
        json.dumps({"errors": [{"errorCode": "UDAPI16", "message": ""}]}),
        "Bad Request",
    )
    error("empty message, no reason", 502, json.dumps({"errors": [{"errorCode": "UDAPI17"}]}), "")
    error("no errors", 400, json.dumps({"status": "error"}), "Bad Request")
    error("text body", 500, "upstream failed\n", "Internal Server Error")
    error("empty body", 401, "", "Unauthorized")
    error("empty body, no reason", 418, "", "")
    error("json text", 400, json.dumps("plain"), "Bad Request")
    error(
        "errors first not a dict",
        400,
        json.dumps({"errors": ["x"], "errorCode": "UDAPI18", "message": "Invalid price"}),
        "Bad Request",
    )


def main() -> None:
    for record in (_record_places, _record_modifies, _record_cancels, _record_acks, _record_errors):
        record()
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    OUT.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "recorder": "scripts/record_core_vectors/upstox_writes.py",
        "counts": counts,
        "cases": CASES,
    }
    # One case a line keeps the file small and its diffs readable.
    head = json.dumps({key: payload[key] for key in ("recorder", "counts")}, ensure_ascii=False)[:-1]
    lines = ",\n".join(json.dumps(entry, ensure_ascii=False, allow_nan=False) for entry in CASES)
    OUT.write_text(f'{head}, "cases": [\n{lines}\n]}}\n', "utf-8")
    print(f"wrote {len(CASES)} cases to {OUT.relative_to(ROOT)}: {counts}")


if __name__ == "__main__":
    main()
