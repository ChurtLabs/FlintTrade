"""The nightly speed run's rule for what counts as a fault."""

import importlib.util
from pathlib import Path

_SCRIPT = Path(__file__).resolve().parents[1] / "measure-desk.py"
_spec = importlib.util.spec_from_file_location("measure_desk", _SCRIPT)
assert _spec is not None and _spec.loader is not None
measure_desk = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(measure_desk)


def test_only_a_figure_more_than_a_fifth_worse_is_a_fault():
    last = {"window_ms": 1000.0, "memory_mb": 200.0}
    assert measure_desk.worse_than_last({"window_ms": 1190.0, "memory_mb": 239.0}, last) == []
    assert measure_desk.worse_than_last({"window_ms": 1250.0, "memory_mb": 150.0}, last) == ["window_ms"]
    # A first run has nothing to compare with.
    assert measure_desk.worse_than_last({"window_ms": 9000.0}, {}) == []


def test_a_slower_runner_is_not_a_fault():
    last = {"engine_start_ms": 78.0, "memory_mb": 200.0, "backtest_ms": 54.0}
    slower = {"engine_start_ms": 133.0, "memory_mb": 300.0, "backtest_ms": 75.0}
    assert measure_desk.worse_than_last(slower, last) == ["memory_mb"]
    assert measure_desk.worse_than_last(slower | {"backtest_ms": 54.0}, last) == ["engine_start_ms", "memory_mb"]


def test_a_tiny_change_in_a_tiny_figure_is_not_a_fault():
    assert measure_desk.worse_than_last({"idle_cpu_percent": 1.0}, {"idle_cpu_percent": 0.2}) == []


def test_the_table_says_what_got_worse_and_which_targets_are_met():
    text = measure_desk.table({"window_ms": 2500.0, "memory_mb": 300.0}, {"window_ms": 1000.0}, ["window_ms"])
    assert "2500 ms (worse) | 1000 ms | none" in text
    assert "300 MB | none | under 500 MB, met" in text
