"""The Rust Dhan feed decoder answers as the golden vectors say.

``crates/core/tests/vectors/feed/dhan.json`` holds, for every packet, what the
Python decoder answered before the cut-over and what the Rust port answers.
The gateway's ``decode_dhan_tick`` and ``iter_dhan_depth_messages`` now call
the native module, so this checks both the module and those two functions.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import flinttrade_native
import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "feed" / "dhan.json"


def _cases() -> list[dict[str, Any]]:
    return json.loads(VECTORS.read_text("utf-8"))["cases"]


def _native(case: dict[str, Any]) -> Any:
    packet = bytes.fromhex(case["packet"])
    if case["kind"] == "tick":
        return flinttrade_native.dhan_decode_tick(packet)
    return flinttrade_native.dhan_decode_depth(packet)


def test_every_case_matches_the_rust_answer() -> None:
    cases = _cases()
    assert len(cases) > 200
    misses = [case["note"] for case in cases if _native(case) != case["expected"]]
    assert misses == []


def test_cases_differ_from_python_only_with_a_register_row() -> None:
    register = (ROOT / "docs" / "RUST.md").read_text("utf-8")
    for case in _cases():
        if case["python"] != case["expected"]:
            assert f"`{case['register']}`" in register, case["note"]


def test_gateway_decoders_call_the_native_module() -> None:
    from flinttrade_gateway.brokers.dhan_mapping import (  # noqa: PLC0415
        decode_dhan_tick,
        iter_dhan_depth_messages,
    )

    for case in _cases():
        packet = bytes.fromhex(case["packet"])
        if case["kind"] == "tick":
            assert decode_dhan_tick(packet) == case["expected"], case["note"]
        else:
            assert iter_dhan_depth_messages(packet) == case["expected"], case["note"]


def test_floats_are_python_floats() -> None:
    tick = flinttrade_native.dhan_decode_tick(bytes.fromhex(_cases()[0]["packet"]))
    assert tick is not None
    assert type(tick["ltp"]) is float
    assert type(tick["security_id"]) is str
