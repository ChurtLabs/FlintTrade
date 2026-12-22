"""Record golden vectors for flinttrade-core's reconciliation rules.

``flinttrade_core::reconcile`` ports the decision parts of broker
reconciliation. This script drives the real Python with stand-in snapshots,
a stand-in clock and stand-in adapters, and writes
``crates/core/tests/vectors/reconcile/*.json``:

    report.json     ``flinttrade_gateway.reconciliation.build_report``: the
                    report payload (every diff, its severity, the error
                    text), plus the runner's mismatch fingerprint and audit
                    digest of it; and ``normalise_order_status``
    payload.json    the runner's check of a persisted report payload
                    (``_normalise_report_payload``) on edited payloads
    runner.json     the runner's path component, account reference,
                    selector filter and cadence; and whole cycles of
                    ``ReconciliationRunner.run_once`` on a stand-in clock
                    with stand-in adapters: who was due, what was reported,
                    which audit events went out and when the mismatch
                    memory was cleared
    positions.json  ``flinttrade_engine.reconciliation``: the snapshot
                    comparison of positions and orders, and the external
                    closes ``BackgroundReconciler`` reports
    reduce_only.json ``flinttrade_engine.reduce_only``: the reduce-only
                    decision, the pending-exit sum, the own-exit check, the
                    contract key and sequences of the process-local exit
                    reservations
    session.json    the broker session-expiry rules: the next 06:00 IST
                    reset, ``is_expiring_soon``, ``is_read_only`` and the
                    registry's connected, expired or disconnected status

SHA-256 digests are written as unpadded base32. Rows are plain JSON, as the adapters' normalised reads give them. Nothing
here reaches a broker or the network: adapters are stand-ins and the
runner writes into a temporary directory that is removed afterwards.

The recorder only reads Python and may be run again at any time::

    python scripts/record_core_vectors/reconcile.py
"""

from __future__ import annotations

import asyncio
import base64
import copy
import hashlib
import json
import logging
import tempfile
from datetime import UTC, datetime, timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import flinttrade_engine.reconciliation_runner as runner_module
import flinttrade_gateway.brokers._base as base_module
import flinttrade_gateway.registry as registry_module
from flinttrade_engine import reduce_only as ro
from flinttrade_engine.reconciliation import BackgroundReconciler, ReconciliationEngine
from flinttrade_engine.reconciliation_runner import ReconciliationRunner
from flinttrade_gateway.brokers._base import Session
from flinttrade_gateway.brokers._session_expiry import next_6am_ist_timestamp
from flinttrade_gateway.reconciliation import LocalStateSnapshot, build_report, normalise_order_status

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "reconcile"
IST = timezone(timedelta(hours=5, minutes=30))
GENERATED = datetime(2026, 12, 21, 4, 10, 0, tzinfo=UTC)
GENERATED_IST = datetime(2026, 12, 21, 9, 40, 0, 120500, tzinfo=IST)

logging.disable(logging.CRITICAL)

# Text the project keeps out of its files: one market-open time, written as
# digits, and that time with its colon. Built from parts so this file does
# not hold it either.
BANNED = (f"{9}{15}", f"0{9}:{15}")


def write(name: str, value: Any) -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    for banned in BANNED:
        if banned in text:
            index = text.index(banned)
            raise SystemExit(f"{name}: banned text near {text[max(0, index - 80) : index + 20]!r}")
    (OUT / name).write_text(text + "\n", encoding="utf-8")
    return len(value) if isinstance(value, list) else sum(len(v) for v in value.values())


def b32(hexdigest: str) -> str:
    """A SHA-256 digest as unpadded base32 (``A`` to ``Z``, ``2`` to ``7``).

    The vectors hold digests in this form so no digest can spell a banned
    number; the Rust tests encode their own digests the same way.
    """
    return base64.b32encode(bytes.fromhex(hexdigest)).decode("ascii").rstrip("=")


def with_(row: dict[str, Any], **changes: Any) -> dict[str, Any]:
    out = dict(row)
    for key, value in changes.items():
        if value is DROP:
            out.pop(key, None)
        else:
            out[key] = value
    return out


DROP = object()

# ---------------------------------------------------------------------------
# report.json
# ---------------------------------------------------------------------------

ORDER = {
    "orderid": "A1",
    "status": "open",
    "symbol": "NIFTY26DEC24000CE",
    "exchange": "NFO",
    "product": "NRML",
    "action": "BUY",
    "quantity": 75,
    "filled_quantity": 0,
    "price": 101.05,
    "trigger_price": 0,
    "price_type": "LIMIT",
    "variety": "regular",
    "validity": "DAY",
    "strategy": "UNKNOWN",
    "average_price": 0,
}
LOCAL_ORDER = {"orderid": "A1", "status": "OPEN", "symbol": "NIFTY26DEC24000CE", "quantity": 75, "filled_quantity": 0}
POSITION = {"symbol": "NIFTY26DEC24000CE", "exchange": "NFO", "product": "NRML", "quantity": 75}
HOLDING = {"symbol": "RELIANCE", "exchange": "NSE", "quantity": 10}


def report_case(
    name: str,
    *,
    broker_orders: Any = (),
    broker_positions: Any = (),
    broker_holdings: Any = (),
    local_orders: Any = (),
    local_positions: Any = (),
    local_holdings: Any = (),
    error: str = "",
    generated: datetime = GENERATED,
    adapter_id: str = "upstox",
    account_id: str = "A1",
) -> dict[str, Any]:
    def plain(value: Any) -> Any:
        return list(value) if isinstance(value, tuple) else value

    inputs = {
        "broker": {
            "orders": plain(broker_orders),
            "positions": plain(broker_positions),
            "holdings": plain(broker_holdings),
        },
        "local": {
            "orders": plain(local_orders),
            "positions": plain(local_positions),
            "holdings": plain(local_holdings),
        },
    }

    def rows(value: Any) -> Any:
        return tuple(copy.deepcopy(value)) if isinstance(value, (list, tuple)) else copy.deepcopy(value)

    local = LocalStateSnapshot(
        orders=rows(local_orders), positions=rows(local_positions), holdings=rows(local_holdings)
    )
    report = build_report(
        adapter_id=adapter_id,
        account_id=account_id,
        generated_at=generated,
        broker_orders=copy.deepcopy(broker_orders),
        broker_positions=copy.deepcopy(broker_positions),
        broker_holdings=copy.deepcopy(broker_holdings),
        local_state=local,
        error=error,
    )
    payload = report.as_dict()
    assert runner_module._normalise_report_payload(payload) == payload, name
    digest = hashlib.sha256(json.dumps(payload, ensure_ascii=False, sort_keys=True, default=str).encode()).hexdigest()
    return {
        "name": name,
        "adapter_id": adapter_id,
        "account_id": account_id,
        "generated_at": generated.isoformat(),
        "error_in": error,
        "inputs": inputs,
        "payload": payload,
        "fingerprint": b32(ReconciliationRunner._mismatch_fingerprint(payload)),
        "report_sha256": b32(digest),
    }


def report_cases() -> list[dict[str, Any]]:
    cases = []
    add = cases.append
    add(report_case("empty on both sides"))
    add(
        report_case(
            "all three surfaces agree",
            broker_orders=[ORDER],
            broker_positions=[POSITION],
            broker_holdings=[HOLDING],
            local_orders=[LOCAL_ORDER],
            local_positions=[POSITION],
            local_holdings=[HOLDING],
        )
    )
    add(report_case("the IST stamp is kept", generated=GENERATED_IST, broker_orders=[ORDER]))
    add(report_case("an order only on the broker", broker_orders=[ORDER]))
    add(report_case("an order only in FlintTrade", local_orders=[LOCAL_ORDER]))
    add(
        report_case(
            "a status mismatch",
            broker_orders=[with_(ORDER, status="complete", filled_quantity=75)],
            local_orders=[with_(LOCAL_ORDER, filled_quantity=75)],
        )
    )
    for broker_status, local_status in [
        ("Open", "OPEN"),
        ("traded", "COMPLETE"),
        ("trigger pending", "TRIGGER_PENDING"),
        ("weird", "also weird"),
        ("cancelled", "CANCELED"),
        ("closed", "COMPLETE"),
        ("cancel requested", "CANCEL_PENDING"),
        ("rejected", "REJECTED"),
        ("modify pending", "OPEN"),
    ]:
        add(
            report_case(
                f"status {broker_status} against {local_status}",
                broker_orders=[with_(ORDER, status=broker_status)],
                local_orders=[with_(LOCAL_ORDER, status=local_status)],
            )
        )
    add(
        report_case(
            "an open order part filled reads as partly filled",
            broker_orders=[with_(ORDER, filled_quantity=25)],
            local_orders=[with_(LOCAL_ORDER, status="PARTIALLY_FILLED", filled_quantity=25)],
        )
    )
    add(
        report_case(
            "part filled on the broker, open locally",
            broker_orders=[with_(ORDER, filled_quantity=25)],
            local_orders=[with_(LOCAL_ORDER, filled_quantity=25)],
        )
    )
    add(
        report_case(
            "a fractional part fill",
            broker_orders=[with_(ORDER, quantity=1.5, filled_quantity="0.25")],
            local_orders=[with_(LOCAL_ORDER, quantity="1.5", filled_quantity=0.25)],
        )
    )
    add(
        report_case(
            "a quantity mismatch",
            broker_orders=[with_(ORDER, quantity=150)],
            local_orders=[LOCAL_ORDER],
        )
    )
    add(
        report_case(
            "a fill mismatch and a status mismatch",
            broker_orders=[with_(ORDER, status="complete", filled_quantity=75)],
            local_orders=[LOCAL_ORDER],
        )
    )
    add(
        report_case(
            "both quantities differ",
            broker_orders=[with_(ORDER, quantity=1234567, filled_quantity=0.000012345)],
            local_orders=[with_(LOCAL_ORDER, quantity=1e20, filled_quantity=0)],
        )
    )
    add(
        report_case(
            "quantities as text and float agree",
            broker_orders=[with_(ORDER, quantity="75.0", filled_quantity=" 0 ")],
            local_orders=[with_(LOCAL_ORDER, quantity=75.0, filled_quantity="0e0")],
        )
    )
    add(
        report_case(
            "a difference under a billionth",
            broker_orders=[with_(ORDER, quantity=75.0000000001)],
            local_orders=[LOCAL_ORDER],
        )
    )
    add(
        report_case(
            "a difference over a billionth",
            broker_orders=[with_(ORDER, quantity=75.00000001)],
            local_orders=[LOCAL_ORDER],
        )
    )
    for value in [2.5, 0.5, 1234565, 1234575, 999999.5, 0.0001, 0.00001, 123456, 1e16, 100000.4]:
        add(
            report_case(
                f"detail text of {value!r}",
                broker_orders=[with_(ORDER, quantity=value)],
                local_orders=[with_(LOCAL_ORDER, quantity=value + 1)],
            )
        )
    add(
        report_case(
            "an underscore quantity",
            broker_orders=[with_(ORDER, quantity="1_000")],
            local_orders=[with_(LOCAL_ORDER, quantity=1000)],
        )
    )
    add(
        report_case(
            "the order_id alias",
            broker_orders=[with_(ORDER, orderid=DROP, order_id="A1")],
            local_orders=[with_(LOCAL_ORDER, orderid=DROP, order_id="A1")],
        )
    )
    add(
        report_case(
            "orderid wins over order_id", broker_orders=[with_(ORDER, order_id="B9")], local_orders=[LOCAL_ORDER]
        )
    )
    add(report_case("a blank orderid hides order_id", broker_orders=[with_(ORDER, orderid=" ", order_id="A1")]))
    add(report_case("a padded order id", broker_orders=[with_(ORDER, orderid=" A1 ")], local_orders=[LOCAL_ORDER]))
    add(
        report_case(
            "a numeric order id",
            broker_orders=[with_(ORDER, orderid=250001)],
            local_orders=[with_(LOCAL_ORDER, orderid="250001")],
        )
    )
    add(report_case("the pricetype alias", broker_orders=[with_(ORDER, price_type=DROP, pricetype="MARKET")]))
    add(report_case("price_type wins over pricetype", broker_orders=[with_(ORDER, pricetype="")]))
    add(
        report_case(
            "a blank price_type hides pricetype", broker_orders=[with_(ORDER, price_type="", pricetype="LIMIT")]
        )
    )
    for field in ["status", "symbol", "exchange", "product", "action", "price_type", "variety", "validity", "strategy"]:
        add(report_case(f"broker order without {field}", broker_orders=[with_(ORDER, **{field: DROP})]))
        add(report_case(f"broker order with a blank {field}", broker_orders=[with_(ORDER, **{field: "  "})]))
    for field in ["quantity", "filled_quantity", "price", "trigger_price", "average_price"]:
        add(report_case(f"broker order without {field}", broker_orders=[with_(ORDER, **{field: DROP})]))
        for label, value in [
            ("null", None),
            ("empty", ""),
            ("blank", "   "),
            ("true", True),
            ("text", "abc"),
            ("nan", "nan"),
            ("infinity", "-Infinity"),
            ("negative", -1),
            ("a list", [1]),
            ("a map", {"a": 1}),
        ]:
            add(report_case(f"broker order {field} {label}", broker_orders=[with_(ORDER, **{field: value})]))
    for label, value in [
        ("zero", 0),
        ("false", False),
        ("an empty list", []),
        ("a list", [1, "a"]),
        ("a one-item list", ["x"]),
        ("a map", {"k": "v"}),
        ("a nested map", {"b": [1, None], "a": {"c": 2.5, "d": [True]}}),
        ("a float", 1.5),
        ("true", True),
    ]:
        add(report_case(f"broker order symbol is {label}", broker_orders=[with_(ORDER, symbol=value)]))
        add(
            report_case(
                f"broker order status is {label}",
                broker_orders=[with_(ORDER, status=value)],
                local_orders=[with_(LOCAL_ORDER, status=value)],
            )
        )
    add(
        report_case(
            "text quantities with exponents",
            broker_orders=[with_(ORDER, quantity="7.5e1", filled_quantity="2.5E+1")],
            local_orders=[with_(LOCAL_ORDER, quantity=75, filled_quantity=25)],
        )
    )
    add(report_case("broker fill above quantity", broker_orders=[with_(ORDER, filled_quantity=76)]))
    add(report_case("local fill above quantity", local_orders=[with_(LOCAL_ORDER, filled_quantity=76)]))
    add(report_case("local order without status", local_orders=[with_(LOCAL_ORDER, status=DROP)]))
    add(report_case("local order without quantity", local_orders=[with_(LOCAL_ORDER, quantity=DROP)]))
    add(
        report_case(
            "local order without a fill", local_orders=[with_(LOCAL_ORDER, filled_quantity=DROP)], broker_orders=[ORDER]
        )
    )
    add(report_case("local order with a null fill", local_orders=[with_(LOCAL_ORDER, filled_quantity=None)]))
    add(report_case("local order with a negative fill", local_orders=[with_(LOCAL_ORDER, filled_quantity=-1)]))
    add(report_case("local order without an id", local_orders=[with_(LOCAL_ORDER, orderid=DROP)]))
    add(report_case("duplicate broker order ids", broker_orders=[ORDER, with_(ORDER, status="complete")]))
    add(
        report_case(
            "duplicate local order ids", local_orders=[LOCAL_ORDER, with_(LOCAL_ORDER, order_id="A1", orderid=DROP)]
        )
    )
    add(
        report_case(
            "orders are diffed in id order",
            broker_orders=[
                with_(ORDER, orderid="Z9"),
                with_(ORDER, orderid="b2"),
                with_(ORDER, orderid="B2", status="complete", filled_quantity=75),
            ],
            local_orders=[with_(LOCAL_ORDER, orderid="B2"), with_(LOCAL_ORDER, orderid="a0", symbol="BANKNIFTY")],
        )
    )
    add(
        report_case(
            "an order with extra fields",
            broker_orders=[with_(ORDER, tag="x", nested={"a": [1, 2.5, None]})],
            local_orders=[with_(LOCAL_ORDER, note="kept")],
        )
    )
    add(
        report_case(
            "a status mismatch with a quantity mismatch",
            broker_orders=[with_(ORDER, status="rejected", quantity=50)],
            local_orders=[LOCAL_ORDER],
        )
    )
    add(report_case("a unicode symbol", broker_orders=[with_(ORDER, symbol="ÄBC\u20ac")]))
    # positions
    add(report_case("a position only on the broker", broker_positions=[POSITION]))
    add(report_case("a position only in FlintTrade", local_positions=[POSITION]))
    add(
        report_case(
            "a position quantity mismatch", broker_positions=[POSITION], local_positions=[with_(POSITION, quantity=-75)]
        )
    )
    add(
        report_case(
            "flat positions are dropped",
            broker_positions=[with_(POSITION, quantity=0)],
            local_positions=[with_(POSITION, quantity="0.0", symbol="OTHER")],
        )
    )
    add(
        report_case(
            "a short position on both sides",
            broker_positions=[with_(POSITION, quantity=-150)],
            local_positions=[with_(POSITION, quantity="-150")],
        )
    )
    add(
        report_case(
            "position keys are upper-cased",
            broker_positions=[with_(POSITION, symbol="nifty26dec24000ce", exchange="nfo", product="nrml")],
            local_positions=[POSITION],
        )
    )
    add(
        report_case(
            "a padded position key",
            broker_positions=[with_(POSITION, symbol=" NIFTY26DEC24000CE ")],
            local_positions=[POSITION],
        )
    )
    add(
        report_case(
            "another product is another position",
            broker_positions=[with_(POSITION, product="MIS")],
            local_positions=[POSITION],
        )
    )
    add(
        report_case(
            "another exchange is another position",
            broker_positions=[with_(POSITION, exchange="BFO")],
            local_positions=[POSITION],
        )
    )
    add(
        report_case(
            "duplicate position keys after upper-casing",
            broker_positions=[POSITION, with_(POSITION, symbol="nifty26dec24000ce")],
        )
    )
    add(
        report_case(
            "two flat duplicates still refuse",
            broker_positions=[with_(POSITION, quantity=0), with_(POSITION, quantity=0)],
        )
    )
    for field in ["symbol", "exchange", "product", "quantity"]:
        add(report_case(f"broker position without {field}", broker_positions=[with_(POSITION, **{field: DROP})]))
        add(report_case(f"local position without {field}", local_positions=[with_(POSITION, **{field: DROP})]))
    for label, value in [("text", "x"), ("true", True), ("null", None), ("infinite", "inf")]:
        add(report_case(f"position quantity {label}", broker_positions=[with_(POSITION, quantity=value)]))
    add(
        report_case(
            "positions are diffed in key order",
            broker_positions=[
                with_(POSITION, symbol="ZED", quantity=1),
                with_(POSITION, symbol="ABC", quantity=2),
                with_(POSITION, symbol="ABC", product="MIS", quantity=3),
            ],
            local_positions=[with_(POSITION, symbol="ABC", quantity=5), with_(POSITION, symbol="MID", quantity=-1)],
        )
    )
    add(
        report_case(
            "fractional position quantities",
            broker_positions=[with_(POSITION, quantity=0.1)],
            local_positions=[with_(POSITION, quantity=0.30000000000000004)],
        )
    )
    # holdings
    add(report_case("a holding only on the broker", broker_holdings=[HOLDING]))
    add(report_case("a holding only in FlintTrade", local_holdings=[HOLDING]))
    add(
        report_case(
            "a holding quantity mismatch", broker_holdings=[HOLDING], local_holdings=[with_(HOLDING, quantity=12)]
        )
    )
    add(
        report_case(
            "holdings ignore product",
            broker_holdings=[with_(HOLDING, product="CNC")],
            local_holdings=[with_(HOLDING, product="MTF")],
        )
    )
    add(report_case("a negative holding", broker_holdings=[with_(HOLDING, quantity=-1)]))
    add(report_case("a holding without an exchange", local_holdings=[with_(HOLDING, exchange=DROP)]))
    add(report_case("flat holdings are dropped", broker_holdings=[with_(HOLDING, quantity=0)]))
    add(report_case("duplicate holdings", broker_holdings=[HOLDING, with_(HOLDING, quantity=3, symbol="reliance")]))
    # whole snapshots
    for label, value in [("null", None), ("text", "rows"), ("a map", {"a": 1}), ("a number", 5), ("true", True)]:
        add(report_case(f"broker orders snapshot is {label}", broker_orders=value))
        add(report_case(f"local holdings snapshot is {label}", local_holdings=value))
    for label, value in [("a number", 5), ("text", "ab"), ("null", None), ("an empty list", []), ("true", True)]:
        add(report_case(f"an order row that is {label}", broker_orders=[value]))
        add(report_case(f"a position row that is {label}", local_positions=[value]))
    add(
        report_case(
            "an order row as pairs",
            broker_orders=[[[k, v] for k, v in ORDER.items()]],
            local_orders=[[["orderid", "A1"], ["status", "OPEN"], ["quantity", 75]]],
        )
    )
    add(
        report_case(
            "a later pair wins",
            local_orders=[[["orderid", "A1"], ["status", "x"], ["status", "OPEN"], ["quantity", 75]]],
        )
    )
    add(report_case("an order row of two-letter texts", local_orders=[["ab", "cd"]]))
    add(
        report_case(
            "the first invalid surface is reported",
            broker_holdings=[with_(HOLDING, quantity=-1)],
            local_orders=[with_(LOCAL_ORDER, status=DROP)],
            broker_positions=[with_(POSITION, product=DROP)],
        )
    )
    add(
        report_case(
            "an error report keeps no diffs",
            broker_orders=[ORDER],
            local_positions=[POSITION],
            error="broker fetch failed: timed out",
        )
    )
    add(report_case("a malformed row under an error", broker_orders=[5], error="broker fetch failed: x"))
    add(
        report_case(
            "every surface at once",
            broker_orders=[
                ORDER,
                with_(ORDER, orderid="A2", status="complete", filled_quantity=75),
                with_(ORDER, orderid="A3"),
            ],
            local_orders=[with_(LOCAL_ORDER, orderid="A2"), with_(LOCAL_ORDER, orderid="A4", status="TRIGGER_PENDING")],
            broker_positions=[POSITION, with_(POSITION, symbol="BANKNIFTY26DEC52000PE", quantity=-30)],
            local_positions=[with_(POSITION, quantity=150)],
            broker_holdings=[HOLDING],
            local_holdings=[with_(HOLDING, symbol="TCS")],
            adapter_id="dhan",
            account_id="11002233",
        )
    )
    add(report_case("an account with text to escape", account_id='A\u00e9"\\\n1', broker_orders=[ORDER]))
    return cases


def status_cases() -> list[dict[str, Any]]:
    out = []
    for raw, quantity, filled in [
        ("open", 10, 0),
        ("open", 10, 4),
        ("open", 10, 10),
        ("open", 1.5, 0.25),
        ("open", 0.1, 0.05),
        ("open", 1e-12, 1e-13),
        ("open", 1e20, 1),
        ("open", 4.6e18, 1),
        ("pending", 3, 2),
        (" trigger pending ", 5, 1),
        ("", 5, 1),
        ("   ", 5, 1),
        ("cancel pending", 5, 1),
        ("complete", 5, 1),
        ("PARTIALLY_FILLED", 5, 0),
        ("unknown words", 5, 1),
        ("open", -10, -4),
        ("open", 10.123456789012, 0.5),
    ]:
        out.append(
            {
                "raw": raw,
                "quantity": quantity,
                "filled": filled,
                "status": normalise_order_status(raw, quantity=quantity, filled_quantity=filled),
            }
        )
    return out


# ---------------------------------------------------------------------------
# payload.json
# ---------------------------------------------------------------------------


def payload_cases() -> list[dict[str, Any]]:
    base = report_case(
        "base",
        broker_orders=[ORDER, with_(ORDER, orderid="A2", status="complete", filled_quantity=75)],
        local_orders=[with_(LOCAL_ORDER, orderid="A2")],
        broker_positions=[POSITION],
        broker_holdings=[HOLDING],
    )["payload"]
    clean = report_case("clean")["payload"]
    error = report_case("error", error="broker fetch failed: x")["payload"]
    out: list[dict[str, Any]] = []

    def edit(name: str, payload: Any) -> None:
        out.append({"name": name, "payload": payload, "normalised": runner_module._normalise_report_payload(payload)})

    def change(source: dict[str, Any], **changes: Any) -> dict[str, Any]:
        payload = copy.deepcopy(source)
        for key, value in changes.items():
            if value is DROP:
                payload.pop(key, None)
            else:
                payload[key] = value
        return payload

    def row_change(surface: str, index: int, **changes: Any) -> dict[str, Any]:
        payload = copy.deepcopy(base)
        row = payload[surface][index]
        for key, value in changes.items():
            if value is DROP:
                row.pop(key, None)
            else:
                row[key] = value
        return payload

    edit("a report with diffs", base)
    edit("a clean report", clean)
    edit("an error report", error)
    edit("a list", [base])
    edit("text", "report")
    edit("null", None)
    edit("extra keys are dropped", change(base, snapshot_generation=4, extra="x"))
    edit(
        "identity is trimmed and lower-cased",
        change(base, adapter_id=" UpStox ", account_id=" A1 ", generated_at=" 2026 "),
    )
    for key in ["adapter_id", "account_id", "generated_at"]:
        edit(f"{key} missing", change(base, **{key: DROP}))
        edit(f"{key} blank", change(base, **{key: "  "}))
        edit(f"{key} a number", change(base, **{key: 5}))
    for key in ["orders_diff", "positions_diff", "holdings_diff"]:
        edit(f"{key} missing", change(base, **{key: DROP}))
        edit(f"{key} a map", change(base, **{key: {}}))
        edit(f"{key} null", change(base, **{key: None}))
    edit("an order row with an extra field", row_change("orders_diff", 0, extra="dropped"))
    edit("an order row without detail", row_change("orders_diff", 0, detail=DROP))
    edit("an order row with a numeric status", row_change("orders_diff", 0, broker_status=1))
    edit("an order row that is a list", change(base, orders_diff=[["x"]]))
    edit("an order row with another severity", row_change("orders_diff", 0, severity="critical"))
    edit("an order row with an unknown discrepancy", row_change("orders_diff", 0, discrepancy="other"))
    edit("an order row with a null field", row_change("orders_diff", 0, symbol=None))
    edit("a position quantity as text", row_change("positions_diff", 0, broker_qty="75"))
    edit("a position quantity true", row_change("positions_diff", 0, flinttrade_qty=True))
    edit("a position quantity as a whole number", row_change("positions_diff", 0, broker_qty=75))
    edit("a position with another severity", row_change("positions_diff", 0, severity="warning"))
    edit("a position quantity mismatch is critical", row_change("positions_diff", 0, discrepancy="qty_mismatch"))
    edit("a position status mismatch is unknown", row_change("positions_diff", 0, discrepancy="status_mismatch"))
    edit("a holding with another severity", row_change("holdings_diff", 0, severity="critical"))
    edit("a holding without a product is fine", row_change("holdings_diff", 0, product="kept out"))
    edit("counts missing", change(base, severity_counts=DROP))
    edit("counts as a list", change(base, severity_counts=[0, 2, 1]))
    edit("counts with an extra level", change(base, severity_counts={**base["severity_counts"], "fatal": 0}))
    edit("counts without a level", change(base, severity_counts={"info": 0, "warning": 2}))
    edit("counts with a negative", change(base, severity_counts={**base["severity_counts"], "info": -1}))
    edit("counts as floats", change(base, severity_counts={**base["severity_counts"], "info": 0.0}))
    edit("counts true", change(base, severity_counts={**base["severity_counts"], "info": True}))
    edit("counts that do not add up", change(base, severity_counts={**base["severity_counts"], "warning": 9}))
    edit(
        "counts in another order",
        change(
            base,
            severity_counts={
                "critical": base["severity_counts"]["critical"],
                "warning": base["severity_counts"]["warning"],
                "info": 0,
            },
        ),
    )
    edit("clean as text", change(base, clean="false"))
    edit("clean as a number", change(base, clean=0))
    edit("error as null", change(base, error=None))
    edit("severity as null", change(base, severity=None))
    edit("a report with diffs marked clean", change(base, clean=True))
    edit("a report with diffs and the wrong severity", change(base, severity="warning"))
    edit("a clean report marked dirty", change(clean, clean=False))
    edit("a clean report with a severity", change(clean, severity="info"))
    edit("an error marked clean", change(error, clean=True))
    edit("an error with a warning severity", change(error, severity="warning"))
    edit("an error with diffs", change(base, error="x", clean=False, severity="critical"))
    edit(
        "an error report with empty severity counts kept",
        change(error, severity_counts={"info": 0, "warning": 0, "critical": 0}),
    )
    warning_only = report_case("warning only", broker_orders=[ORDER])["payload"]
    edit("a warning-only report", warning_only)
    edit("a warning-only report marked critical", change(warning_only, severity="critical"))
    return out


# ---------------------------------------------------------------------------
# runner.json
# ---------------------------------------------------------------------------


def component_cases() -> list[dict[str, Any]]:
    values = [
        "upstox",
        "",
        None,
        "..",
        ".",
        "a/b",
        "A b",
        "--",
        "_",
        "é",
        "ok.name-1_2",
        "  x  ",
        "x y z",
        "../../etc",
        "\u00e9t\u00e9",
        0,
        5,
        "a:b@c",
        "ÄÖ.1",
    ]
    return [
        {"raw": raw, "fallback": "unknown", "component": runner_module._safe_component(raw, "unknown")}
        for raw in values
    ]


def account_ref_cases() -> list[dict[str, Any]]:
    return [{"account": value, "ref": runner_module._account_ref(value)} for value in ["", None, "A1", "11002233", "é"]]


def selector_cases() -> list[dict[str, Any]]:
    out = []
    for selectors in [
        None,
        [],
        ["upstox:A1"],
        ["UPSTOX : A1 "],
        ["upstox:A1", "upstox:A1", "dhan:x"],
        ["upstox"],
        [":A1"],
        ["upstox:"],
        ["upstox:A:1"],
        [None],
        ["  :  "],
        ["upstox: A1", "dhan"],
    ]:
        try:
            result = ReconciliationRunner._selector_filter(selectors)
            out.append({"selectors": selectors, "filter": None if result is None else sorted(result)})
        except ValueError as exc:
            out.append({"selectors": selectors, "error": str(exc)})
    return out


def interval_cases() -> list[dict[str, Any]]:
    out = []
    for value in [None, 0, -5, 30, "45", " 7 ", "7.0", "x", 3.7, True, False, 1e3, "1_0", [5]]:
        adapter = SimpleNamespace(capabilities=SimpleNamespace(reconcile_recommended_seconds=value))
        runner = ReconciliationRunner(list, default_interval_seconds=300)
        out.append({"recommended": value, "default": 300, "interval": runner._interval_for(adapter)})
    runner = ReconciliationRunner(list, default_interval_seconds=120)
    out.append({"recommended": "no capabilities", "default": 120, "interval": runner._interval_for(SimpleNamespace())})
    return out


class _FixedDatetime(datetime):
    @classmethod
    def now(cls, tz: Any = None) -> datetime:  # noqa: D102 - stand-in clock
        return GENERATED.astimezone(tz) if tz is not None else GENERATED.replace(tzinfo=None)


class _Adapter:
    def __init__(self, broker_id: str, interval: Any) -> None:
        self.broker_id = broker_id
        self.capabilities = SimpleNamespace(reconcile_recommended_seconds=interval)
        self.plan: dict[str, Any] = {}

    async def reconcile(self, session: Any) -> Any:
        spec = self.plan[session.account_id]
        if spec == "raise":
            raise RuntimeError("stand-in failure")
        if spec == "not a report":
            return {"clean": True}
        return build_report(
            adapter_id=self.broker_id.lower(),
            account_id=session.account_id,
            generated_at=GENERATED,
            broker_orders=copy.deepcopy(spec.get("broker_orders", [])),
            broker_positions=copy.deepcopy(spec.get("broker_positions", [])),
            broker_holdings=copy.deepcopy(spec.get("broker_holdings", [])),
            local_state=LocalStateSnapshot(
                orders=tuple(copy.deepcopy(spec.get("local_orders", []))),
                positions=tuple(copy.deepcopy(spec.get("local_positions", []))),
                holdings=tuple(copy.deepcopy(spec.get("local_holdings", []))),
            ),
            error=spec.get("error", ""),
        )


class _Audit:
    def __init__(self) -> None:
        self.events: list[dict[str, Any]] = []
        self.fail = False

    def log_event(self, event_type: str, **fields: Any) -> None:
        if self.fail:
            raise OSError("stand-in audit failure")
        self.events.append({"event": event_type, **fields})


CLEAN: dict[str, Any] = {}
DRIFT = {"broker_positions": [POSITION]}
DRIFT_2 = {"broker_positions": [POSITION], "local_orders": [LOCAL_ORDER]}
WARN = {"broker_orders": [ORDER]}


def cycle_sequences() -> list[dict[str, Any]]:
    sequences = [
        {
            "name": "first sight, cadence, then due again",
            "default_interval": 300,
            "adapters": {"upstox": 60, "dhan": None},
            "steps": [
                {"now": 1000.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", CLEAN]]},
                {"now": 1030.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", CLEAN]]},
                {"now": 1060.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", CLEAN]]},
                {"now": 1299.9, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", CLEAN]]},
                {"now": 1300.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", CLEAN]]},
            ],
        },
        {
            "name": "a mismatch is emitted once until it changes or clears",
            "default_interval": 300,
            "adapters": {"upstox": 10},
            "steps": [
                {"now": 0.0, "targets": [["upstox", "A1", DRIFT]]},
                {"now": 10.0, "targets": [["upstox", "A1", DRIFT]]},
                {"now": 20.0, "targets": [["upstox", "A1", DRIFT_2]]},
                {"now": 30.0, "targets": [["upstox", "A1", DRIFT_2]]},
                {"now": 40.0, "targets": [["upstox", "A1", CLEAN]]},
                {"now": 50.0, "targets": [["upstox", "A1", DRIFT]]},
                {"now": 60.0, "targets": [["upstox", "A1", WARN]]},
            ],
        },
        {
            "name": "errors are reported and back off",
            "default_interval": 300,
            "adapters": {"upstox": 30},
            "steps": [
                {"now": 0.0, "targets": [["upstox", "A1", "raise"]]},
                {"now": 15.0, "targets": [["upstox", "A1", "raise"]]},
                {"now": 30.0, "targets": [["upstox", "A1", "raise"]]},
                {"now": 60.0, "targets": [["upstox", "A1", "not a report"]]},
                {"now": 90.0, "targets": [["upstox", "A1", {"error": "broker fetch failed: timed out"}]]},
                {"now": 120.0, "targets": [["upstox", "A1", CLEAN]]},
            ],
        },
        {
            "name": "forced runs and selectors",
            "default_interval": 300,
            "adapters": {"upstox": 60, "dhan": 60},
            "steps": [
                {"now": 0.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", DRIFT]], "selectors": ["dhan:D1"]},
                {"now": 1.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", DRIFT]]},
                {"now": 2.0, "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", DRIFT]], "force": True},
                {
                    "now": 3.0,
                    "targets": [["upstox", "A1", CLEAN], ["dhan", "D1", DRIFT]],
                    "force": True,
                    "selectors": ["UPSTOX:A1"],
                },
                {"now": 70.0, "targets": [["dhan", "D1", DRIFT], ["upstox", "A2", WARN]]},
            ],
        },
        {
            "name": "accounts are kept apart and ids are lower-cased",
            "default_interval": 50,
            "adapters": {"UpStox": 0, "": -1},
            "steps": [
                {"now": 5.0, "targets": [["UpStox", "A1", DRIFT], ["UpStox", "A2", DRIFT], ["", "Z", CLEAN]]},
                {"now": 54.0, "targets": [["UpStox", "A1", DRIFT], ["UpStox", "A2", CLEAN], ["", "Z", CLEAN]]},
                {"now": 55.0, "targets": [["UpStox", "A1", DRIFT], ["UpStox", "A2", CLEAN], ["", "Z", CLEAN]]},
            ],
        },
        {
            "name": "an audit failure retries the emission",
            "default_interval": 300,
            "adapters": {"upstox": 5},
            "steps": [
                {"now": 0.0, "targets": [["upstox", "A1", DRIFT]], "audit_fails": True},
                {"now": 5.0, "targets": [["upstox", "A1", DRIFT]]},
                {"now": 10.0, "targets": [["upstox", "A1", DRIFT]]},
            ],
        },
    ]
    original_datetime = runner_module.datetime
    runner_module.datetime = _FixedDatetime
    try:
        for sequence in sequences:
            with tempfile.TemporaryDirectory() as home:
                audit = _Audit()
                adapters = {name: _Adapter(name, interval) for name, interval in sequence["adapters"].items()}
                clock = {"now": 0.0}
                current: list[tuple[Any, Any]] = []
                runner = ReconciliationRunner(
                    lambda current=current: list(current),
                    audit_logger=audit,
                    home_dir=home,
                    default_interval_seconds=sequence["default_interval"],
                    clock=lambda clock=clock: clock["now"],
                )
                for step in sequence["steps"]:
                    clock["now"] = step["now"]
                    current.clear()
                    for broker, account, spec in step["targets"]:
                        adapter = adapters[broker]
                        adapter.plan[account] = spec
                        current.append((adapter, SimpleNamespace(account_id=account)))
                    audit.fail = bool(step.get("audit_fails"))
                    before = len(audit.events)
                    payloads = asyncio.run(
                        runner.run_once(selectors=step.get("selectors"), force=bool(step.get("force")))
                    )
                    step["reported"] = payloads
                    step["events"] = [
                        {**event, "report_sha256": b32(event["report_sha256"])} for event in audit.events[before:]
                    ]
                    step["memory"] = sorted(str(path.relative_to(home)) for path in Path(home).rglob("*.mismatch.json"))
                    step["next_due"] = sorted(
                        [broker, account, due] for (broker, account), due in runner._next_due.items()
                    )
    finally:
        runner_module.datetime = original_datetime
    return sequences


# ---------------------------------------------------------------------------
# positions.json
# ---------------------------------------------------------------------------

EPOS = {"symbol": "NIFTY26DEC24000CE", "exchange": "NFO", "product": "NRML", "quantity": 75, "average_price": 101.05}
EORD = {"orderid": "A1", "symbol": "NIFTY26DEC24000CE", "quantity": 75, "status": "OPEN"}


def engine_cases() -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []

    def case(name: str, surface: str, broker: Any, local: Any, tolerance: float = 0.1) -> None:
        engine = ReconciliationEngine(tolerance)
        try:
            result = (engine.reconcile_positions if surface == "positions" else engine.reconcile_orders)(
                copy.deepcopy(broker), copy.deepcopy(local)
            )
        except ValueError as exc:
            out.append(
                {
                    "name": name,
                    "surface": surface,
                    "tolerance": tolerance,
                    "broker": broker,
                    "local": local,
                    "error": str(exc),
                }
            )
            return
        out.append(
            {
                "name": name,
                "surface": surface,
                "tolerance": tolerance,
                "broker": broker,
                "local": local,
                "checked": result.checked_count,
                "mismatches": [
                    {
                        "kind": m.kind.value,
                        "symbol": m.symbol,
                        "order_id": m.order_id,
                        "broker_value": m.broker_value,
                        "local_value": m.local_value,
                        "detail": m.detail,
                    }
                    for m in result.mismatches
                ],
            }
        )

    case("matching positions", "positions", [EPOS], [EPOS])
    case("a position closed outside", "positions", [], [EPOS])
    case("a flat local position is not a close", "positions", [], [with_(EPOS, quantity=0)])
    case("a position only on the broker", "positions", [EPOS], [])
    case("a flat broker position is still listed", "positions", [with_(EPOS, quantity=0)], [])
    case("a quantity mismatch", "positions", [EPOS], [with_(EPOS, quantity=50)])
    case("a price within tolerance", "positions", [EPOS], [with_(EPOS, average_price=101.1)])
    case("a price past tolerance", "positions", [EPOS], [with_(EPOS, average_price=101.2)])
    case(
        "a price exactly at tolerance",
        "positions",
        [with_(EPOS, average_price=100)],
        [with_(EPOS, average_price=100.1)],
    )
    case(
        "a price as text",
        "positions",
        [with_(EPOS, average_price="200")],
        [with_(EPOS, avg_price=210, average_price=DROP)],
    )
    case(
        "prices not compared when quantities differ", "positions", [EPOS], [with_(EPOS, quantity=10, average_price=500)]
    )
    case(
        "prices not compared for flat rows",
        "positions",
        [with_(EPOS, quantity=0)],
        [with_(EPOS, quantity=0, average_price=500)],
    )
    case("prices not compared when one is zero", "positions", [EPOS], [with_(EPOS, average_price=0)])
    case("a negative price is not compared", "positions", [EPOS], [with_(EPOS, average_price=-5)])
    case("zero tolerance", "positions", [EPOS], [with_(EPOS, average_price=101.0500001)], tolerance=0.0)
    case("a wide tolerance", "positions", [EPOS], [with_(EPOS, average_price=110)], tolerance=10.0)
    case("the qty alias", "positions", [with_(EPOS, quantity=DROP, qty="75")], [EPOS])
    case("a zero quantity falls to the alias", "positions", [with_(EPOS, quantity=0, qty=75)], [EPOS])
    case("a fractional quantity", "positions", [with_(EPOS, quantity=7.5)], [EPOS])
    case("a quantity as exponent text", "positions", [with_(EPOS, quantity="7.5E1")], [EPOS])
    case("a quantity of true", "positions", [with_(EPOS, quantity=True)], [EPOS])
    case("a quantity of nan", "positions", [with_(EPOS, quantity="nan")], [EPOS])
    case("a quantity as words", "positions", [with_(EPOS, quantity="ten")], [EPOS])
    case("a price as words", "positions", [with_(EPOS, average_price="x")], [EPOS])
    case("a price of true", "positions", [with_(EPOS, average_price=True)], [EPOS])
    case("an infinite price", "positions", [with_(EPOS, average_price="inf")], [EPOS])
    case("a position without a symbol", "positions", [with_(EPOS, symbol=DROP)], [])
    case("a blank symbol", "positions", [], [with_(EPOS, symbol="   ")])
    case("duplicate positions", "positions", [EPOS, with_(EPOS, symbol="nifty26dec24000ce ")], [])
    case(
        "keys are upper-cased; exchange is not trimmed",
        "positions",
        [with_(EPOS, exchange=" nfo", product="nrml")],
        [EPOS],
    )
    case("a missing product joins the key", "positions", [with_(EPOS, product=DROP)], [with_(EPOS, product="")])
    case(
        "many positions in key order",
        "positions",
        [with_(EPOS, symbol="ZED"), with_(EPOS, symbol="ABC", quantity=-10), with_(EPOS, symbol="MID", product="MIS")],
        [
            with_(EPOS, symbol="ABC", quantity=-10, average_price=90),
            with_(EPOS, symbol="OLD", quantity=-25),
            with_(EPOS, symbol="MID"),
        ],
    )
    case("matching orders", "orders", [EORD], [EORD])
    case("an order missing at the broker", "orders", [], [EORD])
    case("a finished order missing at the broker", "orders", [], [with_(EORD, status="complete")])
    for status in ["CANCELLED", "REJECTED", "EXPIRED", "cancelled", "CANCELED", "FILLED"]:
        case(f"a local {status} order missing at the broker", "orders", [], [with_(EORD, status=status)])
    case("an order only at the broker", "orders", [EORD], [])
    case("a status mismatch", "orders", [with_(EORD, status="complete")], [EORD])
    case("a quantity mismatch", "orders", [with_(EORD, quantity=50)], [EORD])
    case("status and quantity both differ", "orders", [with_(EORD, status="rejected", quantity=50)], [EORD])
    case("status case is folded, not trimmed", "orders", [with_(EORD, status="open ")], [EORD])
    case("the order_id alias", "orders", [with_(EORD, orderid=DROP, order_id="A1")], [EORD])
    case("an order without an id", "orders", [with_(EORD, orderid=DROP)], [])
    case("duplicate order ids", "orders", [EORD, with_(EORD, orderid=" A1 ")], [])
    case("order quantity as text", "orders", [with_(EORD, quantity="75")], [EORD])
    case("order quantity fractional", "orders", [with_(EORD, quantity=7.5)], [EORD])
    case("order prices are ignored", "orders", [with_(EORD, average_price="x")], [EORD])
    case("an order without a status", "orders", [with_(EORD, status=DROP)], [with_(EORD, status="")])
    case(
        "orders in id order",
        "orders",
        [with_(EORD, orderid="b"), with_(EORD, orderid="A")],
        [with_(EORD, orderid="C"), with_(EORD, orderid="a", status="EXPIRED")],
    )
    return out


def tolerance_cases() -> list[dict[str, Any]]:
    out = []
    for value in [0.1, 0.0, -0.1, "nan", "inf"]:
        number = float(value)
        try:
            ReconciliationEngine(number)
            out.append({"tolerance": value, "accepted": True})
        except ValueError as exc:
            out.append({"tolerance": value, "accepted": False, "error": str(exc)})
    return out


def background_cases() -> list[dict[str, Any]]:
    out = []
    for name, broker, local in [
        (
            "closes are reported",
            [with_(EPOS, symbol="KEEP")],
            [
                with_(EPOS, symbol="KEEP"),
                with_(EPOS, symbol="GONE", quantity=-25),
                with_(EPOS, symbol="ALSO", quantity=10),
            ],
        ),
        ("only closes are reported", [EPOS], [with_(EPOS, quantity=50)]),
        ("an invalid snapshot reports nothing", [with_(EPOS, quantity="x")], [EPOS]),
        ("a failed read reports nothing", "raise", [EPOS]),
    ]:
        calls: list[list[Any]] = []

        async def get_broker(value: Any = broker) -> list[Any]:
            if value == "raise":
                raise RuntimeError("stand-in read failure")
            return copy.deepcopy(value)

        async def on_closed(symbol: str, quantity: int, sink: list[list[Any]] = calls) -> None:
            sink.append([symbol, quantity])

        reconciler = BackgroundReconciler(get_broker, lambda value=local: copy.deepcopy(value), on_closed)
        result = asyncio.run(reconciler._run_once())
        out.append({"name": name, "broker": broker, "local": local, "error": result.error, "closed": calls})
    return out


# ---------------------------------------------------------------------------
# reduce_only.json
# ---------------------------------------------------------------------------

LONG = {"symbol": "NIFTY26DEC24000CE", "exchange": "NFO", "product": "NRML", "net_qty": 75}
EXIT = {
    "order_id": "E1",
    "symbol": "NIFTY26DEC24000CE",
    "exchange": "NFO",
    "product": "NRML",
    "action": "SELL",
    "quantity": 25,
    "filled_quantity": 0,
    "status": "OPEN",
}
CONTRACT = {"symbol": "NIFTY26DEC24000CE", "exchange": "NFO", "product": "NRML"}


def classify_cases() -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []

    def case(
        name: str,
        *,
        action: str = "SELL",
        quantity: Any = 25,
        positions: Any = (LONG,),
        our: Any = (),
        broker: Any = (),
        live: bool = False,
        extra: Any = 0,
        **contract: Any,
    ) -> None:
        args = {**CONTRACT, **contract}
        decision = ro.classify_reduce_only(
            symbol=args["symbol"],
            exchange=args["exchange"],
            product=args["product"],
            action=action,
            quantity=quantity,
            positions=copy.deepcopy(list(positions)),
            our_orders=copy.deepcopy(list(our)),
            broker_orders=None if broker is None else copy.deepcopy(list(broker)),
            live=live,
            extra_pending=extra,
        )
        own = ro.own_exit_already_pending(
            symbol=args["symbol"],
            exchange=args["exchange"],
            product=args["product"],
            action=action,
            positions=copy.deepcopy(list(positions)),
            our_orders=copy.deepcopy(list(our)),
            extra_pending=extra if isinstance(extra, int) and not isinstance(extra, bool) else 0,
        )
        out.append(
            {
                "name": name,
                "contract": args,
                "action": action,
                "quantity": quantity,
                "positions": list(positions),
                "our_orders": list(our),
                "broker_orders": None if broker is None else list(broker),
                "live": live,
                "extra_pending": extra,
                "decision": [decision.qualifies, decision.open_quantity, decision.pending_exits, decision.cap],
                "own_exit_pending": own,
            }
        )

    case("a plain exit of a long")
    case("the whole long")
    case("the whole long", quantity=75)
    case("more than the long", quantity=76)
    case("the wrong side", action="BUY")
    case("a short is exited by buying", action="BUY", positions=[with_(LONG, net_qty=-50)], quantity=50)
    case("a short is not exited by selling", positions=[with_(LONG, net_qty=-50)])
    case("no position", positions=[])
    case("a flat position", positions=[with_(LONG, net_qty=0)])
    case("another contract's position", positions=[with_(LONG, symbol="OTHER")])
    case("lower-case contract fields", symbol="nifty26dec24000ce", exchange="nfo", product="nrml", action="sell")
    case("a blank product reads as MIS", product="", positions=[with_(LONG, product=DROP)])
    case("product MIS against a row without one", product="MIS", positions=[with_(LONG, product=None)])
    case("an unknown action", action="HOLD")
    for label, value in [("zero", 0), ("negative", -1), ("true", True), ("a float", 25.0), ("text", "25")]:
        case(f"quantity {label}", quantity=value)
    for label, value in [("negative", -1), ("true", True), ("a float", 1.0)]:
        case(f"extra pending {label}", extra=value)
    case("extra pending counts against the cap", extra=60)
    case("extra pending fills the cap", extra=75)
    case("one of our exits pending", our=[EXIT])
    case("one of our exits pending, part filled", our=[with_(EXIT, filled_quantity=10)])
    case("one of our exits filled", our=[with_(EXIT, status="COMPLETE", filled_quantity=25)])
    case("one of our exits cancelled", our=[with_(EXIT, status="cancelled")])
    case("one of our exits with an unknown status is pending", our=[with_(EXIT, status="weird")])
    case("one of our exits with no status is pending", our=[with_(EXIT, status=DROP)])
    case("our exits fill the cap", our=[with_(EXIT, quantity=75)])
    case("our exit leaves no room", quantity=51, our=[EXIT])
    case("our entries do not count", our=[with_(EXIT, action="BUY")])
    case("another contract's exit does not count", our=[with_(EXIT, symbol="OTHER")])
    case("an open exit without a side refuses", our=[with_(EXIT, action=DROP)])
    case("a finished order without a side is fine", our=[with_(EXIT, action=DROP, status="COMPLETE")])
    case("an open exit without an id refuses", our=[with_(EXIT, order_id=DROP)])
    case("a finished exit without an id is fine", our=[with_(EXIT, order_id=DROP, status="REJECTED")])
    case("disagreeing side aliases refuse", our=[with_(EXIT, transaction_type="BUY")])
    case("agreeing side aliases", our=[with_(EXIT, transaction_type="sell")])
    case("disagreeing symbol aliases refuse", our=[with_(EXIT, trading_symbol="OTHER")])
    case("disagreeing status aliases refuse", our=[with_(EXIT, order_status="COMPLETE")])
    case("disagreeing id aliases refuse", our=[with_(EXIT, orderid="E2")])
    case("a numeric id alias that agrees", our=[with_(EXIT, order_id="7", orderid=7)])
    case("a boolean id alias refuses", our=[with_(EXIT, orderid=True)])
    case("a fractional quantity refuses", our=[with_(EXIT, quantity=25.5)])
    case("a text quantity with a fraction refuses", our=[with_(EXIT, quantity="25.0000000000000001")])
    case("a text quantity that is whole", our=[with_(EXIT, quantity="25.0")])
    case("an exponent text quantity", our=[with_(EXIT, quantity="2.5e1")])
    case("an underscore text quantity", our=[with_(EXIT, quantity="2_5")])
    case("quantity aliases that disagree refuse", our=[with_(EXIT, qty=30)])
    case("quantity aliases that agree", our=[with_(EXIT, qty="25")])
    case("fill aliases that disagree refuse", our=[with_(EXIT, filledQty=5)])
    case("a fill above the quantity refuses", our=[with_(EXIT, filled_quantity=26)])
    case("a negative fill refuses", our=[with_(EXIT, filled_quantity=-1)])
    case("a missing quantity refuses", our=[with_(EXIT, quantity=DROP)])
    case("the qty alias alone", our=[with_(EXIT, quantity=DROP, qty=25)])
    case("a missing fill counts all of it", our=[with_(EXIT, filled_quantity=DROP)])
    case("tradedQty counts as the fill", our=[with_(EXIT, filled_quantity=DROP, tradedQty=20)])
    case("two copies of one exit agree", our=[EXIT, dict(EXIT)])
    case("two copies of one exit disagree", our=[EXIT, with_(EXIT, filled_quantity=5)])
    case("copies with another status refuse", our=[EXIT, with_(EXIT, status="PENDING")])
    case("two exits", our=[EXIT, with_(EXIT, order_id="E2", quantity=30)])
    case("live without a book refuses", live=True, broker=None)
    case("practice ignores a missing book", live=False, broker=None)
    case("live with an empty book", live=True)
    case("live counts the broker's exits", live=True, broker=[with_(EXIT, order_id="B1", quantity=40)])
    case("live counts a repeated exit once", live=True, our=[EXIT], broker=[dict(EXIT)])
    case("live refuses a broker copy that disagrees", live=True, our=[EXIT], broker=[with_(EXIT, filled_quantity=10)])
    case("practice ignores the broker's exits", live=False, broker=[with_(EXIT, order_id="B1", quantity=40)])
    case("two matching position rows refuse", positions=[LONG, dict(LONG)])
    case("a position row with disagreeing quantity aliases", positions=[with_(LONG, quantity=10)])
    case("a position with a fractional quantity", positions=[with_(LONG, net_qty=7.5)])
    case("a position quantity as text", positions=[with_(LONG, net_qty="75")])
    case("a position quantity as words", positions=[with_(LONG, net_qty="lots")])
    case(
        "a sell-side quantity row is short",
        action="BUY",
        quantity=10,
        positions=[{**CONTRACT, "quantity": 75, "side": "SELL"}],
    )
    case("a sell-side net row stays long", positions=[{**CONTRACT, "net_qty": 75, "quantity": 75, "side": "SELL"}])
    case("the netQty alias", positions=[{**CONTRACT, "netQty": 75}])
    case(
        "the trading_symbol alias for a position",
        positions=[{"trading_symbol": "NIFTY26DEC24000CE", "exchange": "NFO", "product": "NRML", "net_qty": 75}],
    )
    case(
        "an earlier blank symbol alias",
        positions=[
            {"symbol": "", "tradingsymbol": "NIFTY26DEC24000CE", "exchange": "NFO", "product": "NRML", "net_qty": 75}
        ],
    )
    case(
        "a hidden matching alias refuses",
        positions=[
            {
                "symbol": "OTHER",
                "tradingsymbol": "NIFTY26DEC24000CE",
                "exchange": "NFO",
                "product": "NRML",
                "net_qty": 75,
            }
        ],
    )
    case("rows that are not maps are skipped", positions=[5, "x", LONG], our=[None, EXIT])
    case(
        "a short with our buy exit pending",
        action="BUY",
        quantity=20,
        positions=[with_(LONG, net_qty=-50)],
        our=[with_(EXIT, action="BUY", quantity=30)],
    )
    case("an open order with an unknown side refuses", our=[with_(EXIT, action="HOLD")])
    case("an exit on another product", our=[with_(EXIT, product="MIS")])
    case(
        "an exit with no product counts as MIS",
        product="MIS",
        positions=[with_(LONG, product="MIS")],
        our=[with_(EXIT, product=DROP)],
    )
    case("a status with spaces", our=[with_(EXIT, status=" trigger pending ")])
    case("a lower-case closed status", our=[with_(EXIT, status="traded")])
    case("text quantities in a position", positions=[with_(LONG, net_qty=" 75 ")])
    case("a large position", quantity=10**15, positions=[with_(LONG, net_qty=10**15)])
    return out


def pending_cases() -> list[dict[str, Any]]:
    out = []
    for name, orders, seen in [
        ("one exit", [EXIT], None),
        ("a seen id is skipped", [EXIT], ["E1"]),
        ("the same id twice counts once", [EXIT, EXIT], None),
        ("no id counts each time", [with_(EXIT, order_id=DROP), with_(EXIT, order_id=DROP)], None),
        ("filled part is left out", [with_(EXIT, filled_quantity=20)], None),
        ("overfilled is zero", [with_(EXIT, filled_quantity=30)], None),
        ("an unreadable fill counts all of it", [with_(EXIT, filled_quantity="x")], None),
        ("a missing quantity is zero", [with_(EXIT, quantity=DROP)], None),
        ("finished orders are left out", [with_(EXIT, status="COMPLETE")], None),
        ("entries are left out", [with_(EXIT, action="BUY")], None),
        ("a negative fill is none", [with_(EXIT, filled_quantity=-5)], None),
    ]:
        sink = set(seen) if seen is not None else None
        total = ro.pending_exit_quantity(copy.deepcopy(orders), **CONTRACT, exit_action="SELL", seen_ids=sink)
        out.append(
            {
                "name": name,
                "orders": orders,
                "seen": seen,
                "pending": total,
                "seen_after": None if sink is None else sorted(sink),
            }
        )
    return out


def contract_key_cases() -> list[dict[str, Any]]:
    out = []
    for mode, adapter, account, symbol, exchange, product in [
        ("live", "upstox", "A1", "nifty", "nfo", "nrml"),
        ("practice", " UpStox ", "A1", "X", "NSE", ""),
        ("live", "upstox", "a.b-c:d@e+f", "X", "NSE", "MIS"),
        ("live", "upstox", " A1", "X", "NSE", "MIS"),
        ("live", "up stox", "A1", "X", "NSE", "MIS"),
        ("live", "-upstox", "A1", "X", "NSE", "MIS"),
        ("live", "upstox", "...", "X", "NSE", "MIS"),
        ("live", "upstox", "", "X", "NSE", "MIS"),
        ("live", "upstox", "A" * 129, "X", "NSE", "MIS"),
        ("live", "u" * 65, "A1", "X", "NSE", "MIS"),
        ("live", "u" * 64, "A1", "X", "NSE", "MIS"),
    ]:
        try:
            key = ro.contract_key(
                mode=mode, adapter=adapter, account=account, symbol=symbol, exchange=exchange, product=product
            )
            out.append({"args": [mode, adapter, account, symbol, exchange, product], "key": list(key)})
        except ValueError as exc:
            out.append({"args": [mode, adapter, account, symbol, exchange, product], "error": str(exc)})
    return out


KEY = ("LIVE", "UPSTOX", "A1", "NIFTY26DEC24000CE", "NFO", "NRML")
ACK = {
    "order_id": "E1",
    "symbol": "NIFTY26DEC24000CE",
    "exchange": "NFO",
    "product": "NRML",
    "action": "SELL",
    "quantity": 25,
    "filled_quantity": 0,
    "status": "OPEN",
}


def reservation_sequences() -> list[dict[str, Any]]:
    sequences: list[dict[str, Any]] = [
        {
            "name": "reserve and release",
            "steps": [["reserve", 25], ["reserve", 0], ["release", 10], ["release", 40], ["release", 0]],
        },
        {
            "name": "an acknowledged exit is covered while the book shows it",
            "steps": [
                ["reserve", 25],
                ["note", "E1", 25, 75],
                ["reconcile", [ACK], 75],
                ["reconcile", [ACK], 75],
                ["reconcile", [], 75],
                ["reconcile", [with_(ACK, status="COMPLETE", filled_quantity=25)], 50],
                ["reconcile", [ACK], 50],
            ],
        },
        {
            "name": "an unreadable book restores the hold",
            "steps": [["reserve", 25], ["note", "E1", 25, 75], ["reconcile", [ACK], 75], ["reconcile", None, 75]],
        },
        {
            "name": "a terminal row while uncovered releases",
            "steps": [["reserve", 25], ["note", "E1", 25, 75], ["reconcile", [with_(ACK, status="CANCELLED")], 75]],
        },
        {
            "name": "an unresolved id is never covered",
            "steps": [
                ["reserve", 25],
                ["note", "", 25, 75],
                ["reconcile", [with_(ACK, order_id="")], 75],
                ["note", "E2", 0, 75],
            ],
        },
        {
            "name": "rows that do not prove the exit",
            "steps": [
                ["reserve", 25],
                ["note", "E1", 25, 75],
                ["reconcile", [with_(ACK, quantity=30)], 75],
                ["reconcile", [with_(ACK, action="BUY")], 75],
                ["reconcile", [with_(ACK, symbol="OTHER")], 75],
                ["reconcile", [with_(ACK, status="weird")], 75],
                ["reconcile", [with_(ACK, status="COMPLETE", filled_quantity=10)], 75],
                ["reconcile", [with_(ACK, account_id="A2")], 75],
                ["reconcile", [with_(ACK, broker="dhan")], 75],
                ["reconcile", [with_(ACK, orderid=7)], 75],
                ["reconcile", [ACK, with_(ACK, filled_quantity=5)], 75],
                ["reconcile", [with_(ACK, order_id=7)], 75],
                ["reconcile", [with_(ACK, status="CANCEL_REQUESTED")], 75],
            ],
        },
        {
            "name": "rows that do prove it",
            "steps": [
                ["reserve", 50],
                ["note", "E1", 25, 75],
                ["note", "E2", 25, 75],
                [
                    "reconcile",
                    [ACK, with_(ACK, order_id="E2", broker="UPSTOX", account_id="A1", status="pending cancel")],
                    75,
                ],
                [
                    "reconcile",
                    [with_(ACK, filled_quantity=DROP, status="COMPLETE"), with_(ACK, order_id="E2", status="EXPIRED")],
                    75,
                ],
            ],
        },
        {
            "name": "a short's exit is a buy",
            "steps": [
                ["reserve", 20],
                ["note", "E1", 20, -40],
                ["reconcile", [with_(ACK, action="BUY", quantity=20)], -40],
                ["reconcile", [with_(ACK, action="SELL", quantity=20)], -40],
            ],
        },
    ]
    for sequence in sequences:
        ro.reset_reduce_only_for_tests()
        for step in sequence["steps"]:
            op = step[0]
            if op == "reserve":
                ro.reserve_exit(KEY, step[1])
            elif op == "release":
                ro.release_exit(KEY, step[1])
            elif op == "note":
                ro.note_reserved_order(KEY, step[1], step[2], step[3])
            elif op == "reconcile":
                ro.reconcile_reserved_exit(KEY, orders=copy.deepcopy(step[1]), position_net=step[2])
            step.append(ro.reserved_exit(KEY))
            step.append([[b.order_id, b.quantity, b.position_net, b.covered] for b in ro._bound_exits.get(KEY, [])])
        ro.reset_reduce_only_for_tests()
    return sequences


# ---------------------------------------------------------------------------
# session.json
# ---------------------------------------------------------------------------


def session_cases() -> dict[str, Any]:
    resets = []
    for when in [
        datetime(2026, 12, 21, 0, 0, tzinfo=IST),
        datetime(2026, 12, 21, 5, 59, 59, 999999, tzinfo=IST),
        datetime(2026, 12, 21, 6, 0, tzinfo=IST),
        datetime(2026, 12, 21, 6, 0, 0, 1, tzinfo=IST),
        datetime(2026, 12, 21, 15, 30, tzinfo=IST),
        datetime(2026, 12, 31, 23, 59, tzinfo=IST),
        datetime(2026, 12, 21, 0, 29, tzinfo=UTC),
        datetime(2026, 12, 21, 0, 30, tzinfo=UTC),
        datetime(2028, 2, 28, 7, 0, tzinfo=IST),
    ]:
        resets.append({"now": when.isoformat(), "reset": next_6am_ist_timestamp(when)})

    expiring = []
    original = base_module.datetime

    class _Clock(datetime):
        now_value = 0.0

        @classmethod
        def now(cls, tz: Any = None) -> datetime:  # noqa: D102 - stand-in clock
            return datetime.fromtimestamp(cls.now_value, tz)

    base_module.datetime = _Clock
    try:
        for expires_at, now, leeway in [
            (1000.0, 900.0, 60),
            (1000.0, 940.0, 60),
            (1000.0, 939.5, 60),
            (1000.0, 1000.0, 0),
            (1000.0, 999.0, 0),
            (1000.0, 1001.0, 0),
            (1000.0, 879.0, 120),
            (1000.0, 880.0, 120),
            (1000.0, 2000.0, -2000),
        ]:
            _Clock.now_value = now
            session = Session(access_token="made-up", expires_at=expires_at)
            expiring.append(
                {"expires_at": expires_at, "now": now, "leeway": leeway, "expiring": session.is_expiring_soon(leeway)}
            )
        read_only = []
        for lifetime, until, now in [
            (False, None, 100.0),
            (True, None, 100.0),
            (False, 200.0, 100.0),
            (False, 200.0, 200.0),
            (False, 200.0, 300.0),
            (True, 50.0, 300.0),
        ]:
            _Clock.now_value = now
            session = Session(
                access_token="made-up", expires_at=0.0, read_only_until_at=until, read_only_lifetime=lifetime
            )
            read_only.append({"lifetime": lifetime, "until": until, "now": now, "read_only": session.is_read_only})
    finally:
        base_module.datetime = original

    status = []
    original_time = registry_module.time.time
    try:
        for expires_at, now in [
            (1000.0, 999.0),
            (1000.0, 1000.0),
            (1000.0, 1001.0),
            (1000, 10.0),
            (True, 0.0),
            ("1000", 0.0),
            (float("inf"), 0.0),
            (float("nan"), 0.0),
            (None, 0.0),
        ]:
            registry_module.time.time = lambda value=now: value
            session = Session(access_token="made-up", expires_at=expires_at)
            record = SimpleNamespace(session=session)
            label = (
                expires_at
                if not isinstance(expires_at, float) or expires_at == expires_at and abs(expires_at) != float("inf")
                else str(expires_at)
            )
            status.append(
                {
                    "expires_at": label,
                    "now": now,
                    "status": registry_module.BrokerRegistry._status(registry_module.BrokerRegistry, record),
                }
            )
    finally:
        registry_module.time.time = original_time
    return {"reset": resets, "expiring": expiring, "read_only": read_only, "status": status}


def main() -> None:
    counts = {
        "report": write("report.json", {"reports": report_cases(), "statuses": status_cases()}),
        "payload": write("payload.json", {"payloads": payload_cases()}),
        "runner": write(
            "runner.json",
            {
                "components": component_cases(),
                "account_refs": account_ref_cases(),
                "selectors": selector_cases(),
                "intervals": interval_cases(),
                "cycles": cycle_sequences(),
            },
        ),
        "positions": write(
            "positions.json",
            {"compare": engine_cases(), "tolerances": tolerance_cases(), "background": background_cases()},
        ),
        "reduce_only": write(
            "reduce_only.json",
            {
                "classify": classify_cases(),
                "pending": pending_cases(),
                "contract_keys": contract_key_cases(),
                "reservations": reservation_sequences(),
            },
        ),
        "session": write("session.json", session_cases()),
    }
    print(json.dumps(counts))


if __name__ == "__main__":
    main()
