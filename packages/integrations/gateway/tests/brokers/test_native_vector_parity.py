"""Each adapter sends the broker what it sent before the Rust cut-over.

The golden vectors in ``crates/core/tests/vectors/brokers/`` hold, for every
outbound case, the value today's Python adapter sent (``python``). The
adapters now take those values from ``flinttrade_native``; this test reads
them back through each adapter's own tables and functions and checks they
still equal the recorded Python answer. A case that names a signed-off
register row is checked against the Rust answer instead; a case whose row is
still open keeps the Python answer.
"""

from __future__ import annotations

import json
import re
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest

from flinttrade_core.exceptions import BrokerError
from flinttrade_gateway.brokers import (
    delta_mapping,
    dhan_mapping,
    groww_mapping,
    indmoney_mapping,
    kotakneo_mapping,
    upstox_mapping,
)

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[5]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers"

_REFUSED = object()

# Register rows in docs/RUST.md marked signed off, e.g. ``brokers (`dhan-statuses`)``.
_SIGNED_OFF = frozenset(
    re.findall(
        r"^\| brokers \(`([a-z0-9-]+)`\) \|.*\| signed off",
        (ROOT / "docs" / "RUST.md").read_text("utf-8"),
        flags=re.MULTILINE,
    )
)


def _table(table: dict[str, Any], key: Callable[[str], str] = lambda code: code) -> Callable[..., Any]:
    def read(code: str) -> Any:
        return table.get(key(code), _REFUSED)

    return read


def _member(codes: frozenset[str]) -> Callable[..., Any]:
    def read(code: str) -> Any:
        return True if code in codes else _REFUSED

    return read


def _call(function: Callable[..., Any]) -> Callable[..., Any]:
    def read(*args: str) -> Any:
        try:
            return function(*args)
        except BrokerError:
            return _REFUSED

    return read


def _kotak_validity(validity: str, exchange: str) -> Any:
    try:
        return kotakneo_mapping.check_validity(validity, exchange)
    except kotakneo_mapping.KotakNeoMappingError:
        return _REFUSED


# broker -> op -> how the adapter answers that op today.
ADAPTERS: dict[str, dict[str, Callable[..., Any]]] = {
    "dhan": {
        "to_exchange": _table(dhan_mapping.EXCHANGE_SEGMENT_MAP),
        "to_side": _table(dhan_mapping.SIDE_MAP),
        "to_product": _table(dhan_mapping.PRODUCT_MAP),
        "to_order_type": _table(dhan_mapping.ORDER_TYPE_MAP, lambda code: "SLM" if code == "SL-M" else code),
        "to_validity": _table(dhan_mapping.VALIDITY_MAP),
    },
    "upstox": {
        "to_exchange": _table(upstox_mapping.EXCHANGE_TO_UPSTOX),
        "to_side": _table(upstox_mapping.SIDE_TO_UPSTOX),
        "to_product": _table(upstox_mapping.PRODUCT_TO_UPSTOX),
        "to_order_type": _table(upstox_mapping.ORDER_TYPE_TO_UPSTOX),
        "to_validity": lambda code: code if code in upstox_mapping.UPSTOX_VALIDITIES else _REFUSED,
    },
    "kotakneo": {
        "to_exchange": _table(kotakneo_mapping.EXCHANGE_TO_KOTAK),
        "to_order_exchange": _member(kotakneo_mapping.ORDER_EXCHANGES),
        "to_side": _table(kotakneo_mapping.SIDE_TO_KOTAK),
        "to_product": _table(kotakneo_mapping.PRODUCT_TO_KOTAK),
        "to_order_type": _table(kotakneo_mapping.ORDER_TYPE_TO_KOTAK),
        "to_validity": _kotak_validity,
    },
    "indmoney": {
        "to_exchange": _table(indmoney_mapping.EXCHANGE_SEGMENT_MAP),
        "to_side": _table(indmoney_mapping.SIDE_MAP),
        "to_product": _table(indmoney_mapping.PRODUCT_MAP),
        "to_order_type": _table(indmoney_mapping.ORDER_TYPE_MAP),
        "to_validity": _table(indmoney_mapping.VALIDITY_MAP),
    },
    "deltaexchange": {
        "to_side": _call(delta_mapping._side),
        "to_validity": _call(delta_mapping.time_in_force),
    },
    "groww": {
        "to_exchange": _call(groww_mapping.exchange_segment),
        "to_side": _call(lambda code: groww_mapping._request_enum(code, {"BUY", "SELL"}, "transaction_type")),
        "to_product": _call(groww_mapping.product),
        "to_order_type": _call(groww_mapping.order_type),
        "to_validity": _call(lambda code: groww_mapping._request_enum(code, {"DAY", "IOC"}, "validity")),
    },
}


def _as_answer(value: Any) -> Any:
    if value is _REFUSED:
        return "refused"
    if value is True:
        return "accepted"
    if isinstance(value, tuple):
        return list(value)
    return [value]


def _recorded(case: dict[str, Any], *, membership: bool) -> Any:
    answer = case["expected"] if case.get("register") in _SIGNED_OFF else case["python"]
    if isinstance(answer, dict):
        return "refused"
    return "accepted" if membership else answer


def _cases() -> list[tuple[str, str, dict[str, Any]]]:
    out = []
    for broker, ops in ADAPTERS.items():
        data = json.loads((VECTORS / f"{broker}.json").read_text("utf-8"))
        out.extend((broker, case["op"], case) for case in data["cases"] if case["op"] in ops)
    return out


CASES = _cases()


def test_the_register_is_read() -> None:
    assert "brokers-raw-passthrough" in _SIGNED_OFF
    assert "groww-undocumented-values" not in _SIGNED_OFF


def test_every_outbound_op_with_a_table_is_covered() -> None:
    for broker, ops in ADAPTERS.items():
        covered = {op for name, op, _ in CASES if name == broker}
        assert covered == set(ops), broker


@pytest.mark.parametrize(
    ("broker", "op", "case"),
    CASES,
    ids=[f"{broker}-{op}-{'-'.join(case['args'])}" for broker, op, case in CASES],
)
def test_adapter_sends_what_it_sent_before(broker: str, op: str, case: dict[str, Any]) -> None:
    got = _as_answer(ADAPTERS[broker][op](*case["args"]))
    assert got == _recorded(case, membership=op == "to_order_exchange")
