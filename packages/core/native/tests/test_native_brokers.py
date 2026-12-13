"""The Rust broker field mappings answer as the golden vectors say.

The vectors under ``crates/core/tests/vectors/brokers/`` hold, for every case,
what today's Python adapter answers and what the Rust port answers. This test
checks both halves: the native module gives the recorded Rust answer, and a
fresh run of the Python adapters still gives the recorded Python answer, so a
change on either side shows up here. Where the two deliberately differ, the
case names a row of the Known-failures register in docs/RUST.md.
"""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
from types import ModuleType
from typing import Any

import flinttrade_native
import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "brokers"
RECORDER = ROOT / "scripts" / "record_core_vectors" / "brokers.py"
BROKERS = ["dhan", "upstox", "kotakneo", "indmoney", "deltaexchange", "groww"]


def _load(broker: str) -> dict[str, Any]:
    return json.loads((VECTORS / f"{broker}.json").read_text("utf-8"))


def _recorder() -> ModuleType:
    spec = importlib.util.spec_from_file_location("record_broker_vectors", RECORDER)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _native(broker: str, op: str, args: list[str]) -> Any:
    try:
        return flinttrade_native.broker_map(broker, op, args)
    except ValueError as error:
        return {"error": error.args[0]}


def test_native_module_serves_every_broker() -> None:
    served = [broker for broker, _ in flinttrade_native.broker_operations()]
    assert sorted(served) == sorted(BROKERS)


@pytest.mark.parametrize("broker", BROKERS)
def test_native_answers_match_the_vectors(broker: str) -> None:
    data = _load(broker)
    assert data["broker"] == broker
    mismatches = [
        (case["op"], case["args"], case["expected"], got)
        for case in data["cases"]
        if (got := _native(broker, case["op"], case["args"])) != case["expected"]
    ]
    assert not mismatches, mismatches[:10]


def test_python_adapters_still_answer_as_recorded() -> None:
    fresh = _recorder().record()
    assert sorted(fresh) == sorted(BROKERS)
    for broker in BROKERS:
        recorded = _load(broker)
        assert fresh[broker] == recorded, f"{broker} vectors are stale: run {recorded['recorder']}"


def test_every_disagreement_names_a_register_row() -> None:
    register = (ROOT / "docs" / "RUST.md").read_text("utf-8")
    for broker in BROKERS:
        for case in _load(broker)["cases"]:
            python, expected = case["python"], case["expected"]
            agrees = python == expected or ("refused" in python and "error" in expected)
            if "register" in case:
                assert f"`{case['register']}`" in register, case["register"]
            else:
                assert agrees, (broker, case["op"], case["args"])


def test_unknown_values_fail_closed_with_a_stable_code() -> None:
    with pytest.raises(ValueError) as error:
        flinttrade_native.broker_map("dhan", "order_status", ["SOMETHING_NEW", "0", "0"])
    assert error.value.args[:2] == ("unknown_status", "dhan")
    with pytest.raises(ValueError) as error:
        flinttrade_native.broker_map("groww", "order_status", ["traded", "0", "0"])
    assert error.value.args[:2] == ("unknown_status", "groww")
    with pytest.raises(ValueError) as error:
        flinttrade_native.broker_map("groww", "to_exchange", ["MCX"])
    assert error.value.args[:2] == ("unsupported_exchange", "groww")
    with pytest.raises(ValueError) as error:
        flinttrade_native.broker_map("nobody", "order_status", ["OPEN", "0", "0"])
    assert error.value.args[0] == "unknown_broker"


def test_groww_reads_only_its_documented_values() -> None:
    assert flinttrade_native.broker_map("groww", "to_exchange", ["NFO"]) == ["NSE", "FNO"]
    assert flinttrade_native.broker_map("groww", "from_exchange", ["bse", "fno"]) == ["BFO"]
    assert flinttrade_native.broker_map("groww", "to_order_type", ["SL-M"]) == ["SL_M"]
    assert flinttrade_native.broker_map("groww", "order_status", ["ACKED", "10", "4"]) == ["PARTIALLY_FILLED"]
    for op, value, code in (
        ("from_product", "MARGIN", "unknown_product"),
        ("from_order_type", "SLM", "unknown_order_type"),
        ("to_validity", "IOC", "unsupported_validity"),
    ):
        with pytest.raises(ValueError) as error:
            flinttrade_native.broker_map("groww", op, [value])
        assert error.value.args[0] == code
