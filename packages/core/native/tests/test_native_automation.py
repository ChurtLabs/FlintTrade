"""The cron manager and the post-market report answer as the golden vectors say.

``crates/automation/tests/vectors/automation.json`` holds, for every case,
the input as ``flinttrade_native.tagged`` JSON and what the Python cron
manager and post-market report answered before they called
flinttrade-automation (``python``). This test runs the recorder's own cases
(``scripts/record_core_vectors/automation.py``) against today's
``flinttrade_automation``, which calls the ``flinttrade_native.automation_*``
bindings, and compares every answer type for type (``1`` is not ``1.0``).

A case that names Known-failures register rows (``register``) compares with
its ``rust`` answer instead, and every row it names must be in
docs/RUST.md. The Rust replay of the same vectors is
``crates/automation/tests/automation_vectors.rs``.
"""

from __future__ import annotations

import importlib.util
import json
import math
from pathlib import Path
from typing import Any

import flinttrade_native as native
import pytest
from flinttrade_native import tagged

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "automation" / "tests" / "vectors" / "automation.json"
RECORDER = ROOT / "scripts" / "record_core_vectors" / "automation.py"
RUST_MD = ROOT / "docs" / "RUST.md"

# Register rows a case may name.
MONEY = "automation-money-decimal"
EN_IN = "automation-report-en-in"
NAN_ORDER = "automation-report-nan-order"
PLAIN = "automation-plain-values"
ROWS = (MONEY, EN_IN, NAN_ORDER, PLAIN)


def _recorder() -> Any:
    spec = importlib.util.spec_from_file_location("record_automation_vectors", RECORDER)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _fresh() -> list[dict[str, Any]]:
    """Every case, answered by today's package."""
    recorder = _recorder()
    return (
        recorder.default_jobs()
        + recorder.cron_fields()
        + recorder.run_cases()
        + recorder.trade_row_cases()
        + recorder.report_cases()
        + recorder.message_cases()
        + recorder.win_rate_cases()
        + recorder.health_cases()
        + recorder.square_off_cases()
    )


def _load() -> list[dict[str, Any]]:
    return json.loads(VECTORS.read_text("utf-8"))["cases"]


def _same(a: Any, b: Any) -> bool:
    return json.dumps(a, sort_keys=True, ensure_ascii=False) == json.dumps(b, sort_keys=True, ensure_ascii=False)


def _value(node: Any) -> Any:
    """The Python value of a vector's tagged JSON (floats, ints, dicts, lists)."""
    if isinstance(node, list):
        return [_value(item) for item in node]
    if isinstance(node, dict):
        tag = node.get("$py")
        if tag == "float":
            return float(node["value"])
        if tag == "int":
            return int(node["value"])
        if tag == "dict":
            return {_value(k): _value(v) for k, v in node["items"]}
        return {k: _value(v) for k, v in node.items()}
    return node


def _rows_for(case: dict[str, Any], answer: Any) -> list[str]:
    """The register rows that explain how ``answer`` differs from ``python``."""
    kind, python = case["kind"], case["python"]
    if kind == "message":
        return [EN_IN]
    if kind == "trade_row":
        return [PLAIN]
    if kind != "report":
        raise AssertionError(f"{kind} / {case['note']}: Rust differs where no register row allows it")
    if "error" in python or "error" in answer:
        return [PLAIN]
    rows: list[str] = []

    def figures(report: dict[str, Any]) -> dict[str, Any]:
        """Each figure, by name, as its Python value."""
        out = {key: _value(report[key]) for key in ("gross_pnl", "net_pnl", "to_dict")}
        for b in report["breakdown"]:
            name = repr(_value(b["strategy"]))
            out[name] = (_value(b["gross_pnl"]), _value(b["net_pnl"]))
        return out

    def types(value: Any) -> Any:
        if isinstance(value, dict):
            return {k: types(v) for k, v in value.items()}
        if isinstance(value, tuple):
            return [types(v) for v in value]
        return type(value).__name__

    def values(value: Any) -> Any:
        if isinstance(value, dict):
            return {k: values(v) for k, v in value.items()}
        if isinstance(value, tuple):
            return [values(v) for v in value]
        if isinstance(value, float) and math.isnan(value):
            return "nan"
        return float(value) if isinstance(value, int) and not isinstance(value, bool) else value

    if [b["strategy"] for b in python["breakdown"]] != [b["strategy"] for b in answer["breakdown"]]:
        rows.append(NAN_ORDER)
    before, after = figures(python), figures(answer)
    if types(before) != types(after):
        rows.append(PLAIN)
    if values(before) != values(after):
        rows.append(MONEY)
    if sorted(python["text"].split("\n")) != sorted(answer["text"].split("\n")):
        rows.append(EN_IN)
    if not rows:
        raise AssertionError(f"report / {case['note']}: differs in a way no register row explains")
    return rows


def annotate(cases: list[dict[str, Any]]) -> None:
    """Add the Rust answer and its register rows wherever it differs (the recorder's ``--annotate``)."""
    fresh = _fresh()
    assert len(fresh) == len(cases)
    for case, now in zip(cases, fresh, strict=True):
        assert (case["kind"], case["note"]) == (now["kind"], now["note"])
        assert _same(case["input"], now["input"]), case["note"]
        case.pop("rust", None)
        case.pop("register", None)
        if not _same(case["python"], now["python"]):
            case["register"] = _rows_for(case, now["python"])
            case["rust"] = now["python"]


CASES = _load()


@pytest.fixture(scope="module")
def fresh() -> list[dict[str, Any]]:
    return _fresh()


def test_vectors_cover_every_kind() -> None:
    kinds = {case["kind"] for case in CASES}
    assert kinds == {
        "default_jobs",
        "cron_fields",
        "run",
        "trade_row",
        "report",
        "message",
        "win_rate",
        "health",
        "square_off",
    }


@pytest.mark.parametrize("index", range(len(CASES)), ids=[f"{c['kind']}-{c['note']}" for c in CASES])
def test_package_answers_as_recorded(fresh: list[dict[str, Any]], index: int) -> None:
    case, now = CASES[index], fresh[index]
    assert (case["kind"], case["note"]) == (now["kind"], now["note"])
    assert _same(case["input"], now["input"])
    expected = case.get("rust", case["python"])
    assert _same(now["python"], expected), (now["python"], expected)


def test_register_rows_are_documented() -> None:
    text = RUST_MD.read_text("utf-8")
    named = {row for case in CASES for row in case.get("register", [])}
    assert named <= set(ROWS)
    for row in named:
        assert f"(`{row}`)" in text, row
        assert "open (new with the automation port)" in text.split(f"(`{row}`)", 1)[1].split("\n", 1)[0]


def test_bindings_win_rate() -> None:
    for case in (c for c in CASES if c["kind"] == "win_rate"):
        got = native.automation_win_rate(case["input"]["winning"], case["input"]["total"])
        assert _same(json.loads(tagged.encode(got)[0]), case["python"])


def test_bindings_cron_fields() -> None:
    for case in (c for c in CASES if c["kind"] == "cron_fields"):
        args = _value(case["input"]["trigger_args"])
        keys = native.automation_ist_cron_fields(args)
        python = case["python"]["fields"]
        if python is None:
            assert keys is None, case["note"]
        else:
            assert keys == list(_value(python)), case["note"]


def test_bindings_report_figures() -> None:
    for case in (c for c in CASES if c["kind"] == "report" and c["input"]["trades"]):
        trades = case["input"]["trades"]
        expected = case.get("rust", case["python"])
        if "error" in expected or '"foreign"' in json.dumps(trades):
            continue  # the package's own replay covers what the bindings refuse
        figures = native.automation_report([_value(t["pnl"]) for t in trades], [_value(t["strategy"]) for t in trades])
        assert figures["best"] == expected["best"]
        assert figures["worst"] == expected["worst"]
        assert figures["total_trades"] == expected["total_trades"]
        got = json.loads(tagged.encode(figures["gross_pnl"])[0])
        want = expected["gross_pnl"]
        if isinstance(want, dict) and want.get("value") == "nan":
            assert math.isnan(figures["gross_pnl"])
        else:
            assert _same(got, want), case["note"]


def test_bindings_trade_row_refusals() -> None:
    with pytest.raises(AttributeError):
        native.automation_trade_row(tagged.encode([1, 2])[0])
    with pytest.raises(TypeError):
        native.automation_trade_row(tagged.encode({"pnl": [1]})[0])


def test_bindings_ledger_counts_fail_closed() -> None:
    with pytest.raises(OverflowError):
        native.automation_record_run(2**63 - 1, 0, 0, 50, True, 0.0)
