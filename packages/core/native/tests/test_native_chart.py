"""The Rust chart and link-bus contracts against today's Python and TypeScript.

The vectors in ``crates/core/tests/vectors/chart`` were recorded by
``scripts/record_core_vectors/chart.py`` from the Python routes and models
that serve chart payloads, and from the terminal's TypeScript for the shapes
only the terminal writes. This test:

- runs the Python half of the recorder again and checks today's Python still
  answers exactly as recorded (and the TypeScript half too, when Node is on
  PATH), so a change to either shows up here until the vectors are recorded
  again;
- reads every payload through the Rust bindings and checks they write it back
  value-equal, normalise stored drawings as the terminal does (except on rows
  that name a Known-failures register entry under ``differs``), and fail
  closed with stable codes on what they cannot read.
"""

from __future__ import annotations

import importlib.util
import json
import math
import re
import shutil
from functools import cache
from pathlib import Path
from types import ModuleType
from typing import Any

import flinttrade_native
import pytest
from flinttrade_core.models import Exchange

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "chart"
RECORDER = ROOT / "scripts" / "record_core_vectors" / "chart.py"
DRAWINGS_TS = ROOT / "packages" / "core" / "design-system" / "src" / "charts" / "drawings.ts"


@cache
def _load(name: str) -> Any:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


@cache
def _recorder() -> ModuleType:
    spec = importlib.util.spec_from_file_location("record_core_vectors_chart", RECORDER)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _codes() -> dict[str, list[str]]:
    return dict(flinttrade_native.chart_codes())


def _rust(contract: str, payload: Any, *, link: bool = False) -> Any:
    parse = flinttrade_native.link_parse if link else flinttrade_native.chart_parse
    return json.loads(parse(contract, json.dumps(payload)))


def _register() -> str:
    return (ROOT / "docs" / "RUST.md").read_text(encoding="utf-8")


# ---------------------------------------------------------------------------
# Today's Python and TypeScript still answer as recorded
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("name", ["bars", "indicators", "oi", "preferences"])
def test_python_still_answers_as_recorded(name: str) -> None:
    recorded = getattr(_recorder(), f"record_{name}")()
    assert json.loads(json.dumps(recorded)) == _load(name)


def test_terminal_link_codes_still_read_as_recorded() -> None:
    recorded = _recorder().record_link_codes()
    link = _load("link")
    assert {key: link[key] for key in recorded} == recorded


@pytest.mark.skipif(shutil.which("node") is None, reason="Node runs the terminal's TypeScript")
def test_typescript_still_answers_as_recorded() -> None:
    recorded = json.loads(json.dumps(_recorder().record_typescript()))
    for name in ["drawings", "default_styles", "view_states", "oi_bars"]:
        assert recorded[name] == _load(name), name
    link = _load("link")
    assert recorded["instrument_contexts"] == link["instrument_contexts"]
    assert recorded["instruments_from_contexts"] == link["instruments_from_contexts"]


# ---------------------------------------------------------------------------
# Codes
# ---------------------------------------------------------------------------


def test_drawing_kinds_and_line_styles_match_the_terminal() -> None:
    source = DRAWINGS_TS.read_text(encoding="utf-8")
    union = re.search(r"export type FlintChartDrawingKind =([^/]+?)\n\n", source)
    styles = re.search(r"export type FlintChartDrawingLineStyle = ([^\n]+)", source)
    assert union and styles
    codes = _codes()
    assert codes["drawing_kind"] == re.findall(r'"(\w+)"', union.group(1))
    assert codes["line_style"] == re.findall(r'"(\w+)"', styles.group(1))
    assert flinttrade_native.CHART_DRAWINGS_VERSION == int(
        re.search(r"FLINT_CHART_DRAWINGS_VERSION = (\d+)", source).group(1)  # type: ignore[union-attr]
    )


def test_series_roles_cover_every_sub_series_the_route_answers() -> None:
    seen = {
        key
        for case in _load("indicators")
        for output in case["response"].values()
        if isinstance(output, dict) and "error" not in output
        for key in output
    }
    assert seen <= set(_codes()["series_role"])


def test_link_codes_match_the_terminal() -> None:
    link = _load("link")
    codes = _codes()
    assert codes["link_channel"] == [channel["id"] for channel in link["channels"]]
    for channel in link["channels"]:
        assert "#{:02x}{:02x}{:02x}".format(*flinttrade_native.link_channel_rgb(channel["id"])) == channel["colour"]
    assert flinttrade_native.link_membership(None) == link["default_channel"]
    assert flinttrade_native.link_membership("none") is None
    assert codes["link_intent"] == [row["intent"] for row in link["intents"]]
    for row in link["intents"]:
        assert flinttrade_native.link_intent_target(row["intent"]) == row["target"]


def test_fault_codes_are_unique() -> None:
    faults = _codes()["fault"]
    assert len(faults) == len(set(faults))


# ---------------------------------------------------------------------------
# Every recorded payload reads and writes back value-equal
# ---------------------------------------------------------------------------


def test_bars_round_trip() -> None:
    for case in _load("bars"):
        assert _rust(case["contract"], case["payload"]) == case["payload"], case["name"]
        assert flinttrade_native.chart_validate(case["contract"], json.dumps(case["payload"])) == "ok"


def test_indicator_requests_and_answers_round_trip() -> None:
    for case in _load("indicators"):
        assert _rust("indicator_request", case["request"]) == case["request"]
        assert _rust("indicator_response", case["response"]) == case["response"]
        pair = json.dumps({"request": case["request"], "response": case["response"]})
        assert flinttrade_native.chart_validate("indicator_response", pair) == "ok"


OI_KEYS = [
    "underlying",
    "expiry",
    "spot_price",
    "atm_strike",
    "max_pain_strike",
    "strikes",
    "total_ce_oi",
    "total_pe_oi",
    "pcr",
]


def test_the_oi_overlay_contract_round_trips() -> None:
    for case in _load("oi"):
        projected = {key: case["payload"][key] for key in OI_KEYS}
        assert _rust("oi_profile", projected) == projected, case["name"]
        assert flinttrade_native.chart_validate("oi_profile", json.dumps(projected)) == "ok"
        if "futures_ohlcv" in case["payload"]:
            candles = case["payload"]["futures_ohlcv"]
            assert _rust("bars", candles) == candles


def test_the_oi_overlay_bar_matches_the_terminal() -> None:
    for case in _load("oi_bars"):
        given, want = case["input"], case["terminal"]
        got = flinttrade_native.chart_oi_overlay_bar(given["latestTime"], given["totalCeOi"], given["totalPeOi"])
        if want is None:
            assert got is None
            continue
        assert got is not None
        time, value, lean = got
        assert time == want["time"]
        assert math.isclose(value, want["value"], rel_tol=1e-12, abs_tol=1e-12)
        assert lean == ("call_heavy" if want["color"].startswith("rgba(239,68,68") else "put_heavy")


def test_saved_preferences_round_trip() -> None:
    for case in _load("preferences"):
        assert _rust("preferences", case["payload"]) == case["payload"]


def test_stored_drawings_normalise_as_the_terminal_reads_them() -> None:
    register = _register()
    for case in _load("drawings"):
        envelope, refused, dropped = flinttrade_native.chart_normalise_drawings(case["stored"])
        if "differs" in case:
            assert case["differs"] in register, case["differs"]
            assert json.loads(envelope) == case["rust"], case["name"]
        else:
            assert json.loads(envelope) == case["terminal"], case["name"]
            assert _rust("drawing_set", case["terminal"]) == case["terminal"]
            assert flinttrade_native.chart_validate("drawing_set", json.dumps(case["terminal"])) == "ok"
        if case["name"] == "not_json":
            assert refused == "invalid_json"
        if case["name"] == "unreadable_drawings_dropped":
            assert [code for _, code in dropped] == [
                "unknown_drawing_kind",
                "empty_id",
                "invalid_shape",
                "point_count",
                "point_count",
                "invalid_shape",
                "invalid_shape",
            ]


def test_default_styles_match_the_terminal() -> None:
    for case in _load("default_styles"):
        assert json.loads(flinttrade_native.chart_default_style(case["kind"])) == case["style"]


def test_saved_views_round_trip() -> None:
    register = _register()
    for case in _load("view_states"):
        stored = case["stored"]
        assert _rust("view_state", stored) == stored
        verdict = flinttrade_native.chart_validate("view_state", json.dumps(stored))
        if "differs" in case:
            assert case["differs"] in register
            assert verdict == case["rust"]
        else:
            assert verdict == "ok"
            assert case["terminal"] == stored


def test_instrument_contexts_match_the_terminal() -> None:
    link = _load("link")
    assert [row["instrument"]["exchange"] for row in link["instrument_contexts"]] == [e.value for e in Exchange]
    for row in link["instrument_contexts"]:
        built = flinttrade_native.link_instrument_context(row["instrument"]["symbol"], row["instrument"]["exchange"])
        assert json.loads(built) == row["context"]
        assert _rust("instrument", row["context"], link=True) == row["context"]
    for row in link["instruments_from_contexts"]:
        if row["instrument"] is None:
            with pytest.raises(ValueError):
                flinttrade_native.link_instrument_from_context(json.dumps(row["context"]))
        else:
            symbol, exchange = flinttrade_native.link_instrument_from_context(json.dumps(row["context"]))
            assert {"symbol": symbol, "exchange": exchange} == row["instrument"]
    for position in link["positions"]:
        assert _rust("context", position, link=True) == position


# ---------------------------------------------------------------------------
# Fail closed
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    ("contract", "payload", "code"),
    [
        ("drawing", {"kind": "pitchfork", "id": "a"}, "unknown_drawing_kind"),
        ("drawing_set", {"version": 2, "drawings": []}, "unsupported_version"),
        (
            "drawing",
            {"kind": "hline", "id": "a", "price": 1, "style": {"color": "red", "lineWidth": 1, "lineStyle": "solid"}},
            "invalid_colour",
        ),
        ("drawing", {"kind": "vline", "id": "a", "time": "2026-12-07"}, "time_out_of_range"),
        ("indicator_output", {"wobble": [1.0]}, "unknown_series_role"),
        ("view_state", {"symbol": "X", "exchange": "LSE", "interval": "5m"}, "unknown_exchange"),
        ("bars", [{"timestamp": 1765079100, "open": "1", "high": 1, "low": 1, "close": 1}], "invalid_shape"),
    ],
)
def test_chart_payloads_fail_closed_with_stable_codes(contract: str, payload: Any, code: str) -> None:
    with pytest.raises(ValueError, match=f"^{code}"):
        flinttrade_native.chart_parse(contract, json.dumps(payload))
    assert flinttrade_native.chart_validate(contract, json.dumps(payload)) == code


@pytest.mark.parametrize(
    ("payload", "code"),
    [
        ({"type": "fdc3.contact", "id": {}}, "unknown_context_type"),
        ({"type": "fdc3.instrument", "id": {"ticker": "X"}, "exchange": "LSE"}, "unknown_exchange"),
    ],
)
def test_link_contexts_fail_closed_with_stable_codes(payload: Any, code: str) -> None:
    with pytest.raises(ValueError, match=f"^{code}"):
        flinttrade_native.link_parse("context", json.dumps(payload))


def test_unknown_channels_fail_closed() -> None:
    with pytest.raises(ValueError, match="^unknown_channel$"):
        flinttrade_native.link_membership("fdc3.channel.purple")


def test_drawing_rules() -> None:
    def point(i: int, price: float) -> dict[str, Any]:
        return {"time": 1_765_079_100 + 300 * i, "price": price}

    long_wrong_way = {"kind": "long_position", "id": "a", "p1": point(0, 100), "p2": point(0, 90), "p3": point(0, 95)}
    assert flinttrade_native.chart_validate("drawing", json.dumps(long_wrong_way)) == "position_order"
    backwards = {"kind": "elliott_correction", "id": "w", "points": [point(i, 1.0) for i in (0, 2, 1, 3)]}
    assert flinttrade_native.chart_validate("drawing", json.dumps(backwards)) == "times_not_ascending"
    short_wave = {"kind": "elliott_impulse", "id": "w", "points": [point(i, 1.0) for i in range(4)]}
    assert flinttrade_native.chart_validate("drawing", json.dumps(short_wave)) == "point_count"
    too_early = {"kind": "hline", "id": "h", "price": 1}
    assert flinttrade_native.chart_validate("drawing", json.dumps(too_early)) == "ok"
    ancient = {"kind": "vline", "id": "v", "time": 17}
    assert flinttrade_native.chart_validate("drawing", json.dumps(ancient)) == "time_out_of_range"
