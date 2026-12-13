"""Tests for the dated risk-free rate setting (91-day Treasury bill yield)."""

from __future__ import annotations

import math
from datetime import date

import pytest
from flinttrade_core.risk_free_rate import (
    RATE_INVALID,
    RATE_NOT_SET,
    RATE_UNDATED,
    SEED,
    WORKSPACE_KEY,
    RiskFreeRate,
    current_rate,
    parse_setting,
    rate_from_request,
    store_rate,
)
from flinttrade_core.workspace import Workspace


@pytest.fixture()
def workspace(tmp_path):
    ws = Workspace(tmp_path)
    ws.initialise()
    return ws


def test_seed_is_the_rbi_cut_off_yield_with_its_date():
    assert SEED.rate == 0.061449
    assert SEED.applies_from == date(2026, 12, 9)
    assert SEED.rate_from == "2026-12-09"
    # The implicit yield of a 98.4911 cut-off price over 91 days.
    assert SEED.rate == pytest.approx((100 / 98.4911 - 1) * 365 / 91, abs=5e-6)


def test_a_workspace_that_never_set_the_rate_gets_the_seed(workspace):
    assert workspace.get(WORKSPACE_KEY, "missing") == "missing"
    reading = current_rate(workspace)
    assert reading.rate == SEED
    assert reading.reason is None


def test_stored_rate_round_trips(workspace):
    store_rate(RiskFreeRate(0.0587, date(2027, 1, 6)), workspace)
    assert workspace.get(WORKSPACE_KEY) == {"rate": 0.0587, "applies_from": "2027-01-06"}
    reading = current_rate(Workspace(workspace.workspace_dir))
    assert reading.rate == RiskFreeRate(0.0587, date(2027, 1, 6))


def test_an_unset_rate_answers_rate_not_set(workspace):
    store_rate(None, workspace)
    reading = current_rate(Workspace(workspace.workspace_dir))
    assert reading.rate is None
    assert reading.reason == RATE_NOT_SET


@pytest.mark.parametrize(
    "value",
    [
        "0.06",
        0.06,
        {"rate": "0.06", "applies_from": "2026-12-09"},
        {"rate": True, "applies_from": "2026-12-09"},
        {"rate": math.nan, "applies_from": "2026-12-09"},
        {"rate": math.inf, "applies_from": "2026-12-09"},
        {"rate": 0.06},
        {"rate": 0.06, "applies_from": "09-12-2026"},
        {"rate": 0.06, "applies_from": "2026-12-9"},
        {"rate": 0.06, "applies_from": 20261209},
    ],
)
def test_a_malformed_setting_fails_closed(value):
    reading = parse_setting(value)
    assert reading.rate is None
    assert reading.reason == RATE_INVALID


def test_request_without_a_rate_uses_the_setting(workspace):
    store_rate(RiskFreeRate(0.059, date(2027, 2, 3)), workspace)
    reading = rate_from_request({}, Workspace(workspace.workspace_dir))
    assert reading.rate == RiskFreeRate(0.059, date(2027, 2, 3))


def test_request_with_a_dated_rate_uses_it(workspace):
    reading = rate_from_request({"risk_free_rate": 0.055, "rate_applies_from": "2026-06-01"}, workspace)
    assert reading.rate == RiskFreeRate(0.055, date(2026, 6, 1))


@pytest.mark.parametrize(
    ("body", "code"),
    [
        ({"risk_free_rate": 0.055}, RATE_INVALID),
        ({"rate_applies_from": "2026-06-01"}, RATE_INVALID),
        ({"risk_free_rate": "x", "rate_applies_from": "2026-06-01"}, RATE_INVALID),
        ({"interest_rate": 0.055}, RATE_UNDATED),
    ],
)
def test_request_with_an_undated_or_bad_rate_is_refused(workspace, body, code):
    with pytest.raises(ValueError, match=code):
        rate_from_request(body, workspace)
