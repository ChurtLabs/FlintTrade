"""The overtrading guard is on for new entries, and never for exits.

The guard's own rules (pause, cooldown, daily count, hold warning) and how
``SafetySystem.check_order`` runs it: last, only for a new entry
(``overtrading_entry=True``) that is not a strict reduction, with one guard
per account selector. Practice runs the same guard per Practice book; see
``packages/core/core/tests/test_practice_overtrading.py``.
"""

from __future__ import annotations

import threading
from datetime import UTC, datetime, timedelta, timezone
from unittest.mock import patch

from flinttrade_core.models import Order, Position
from flinttrade_engine.safety import (
    IST,
    OvertradingConfig,
    OvertradingGuard,
    SafetyConfig,
    SafetySystem,
)

SYMBOL = "NIFTY29DEC26FUT"
T0 = datetime(2026, 12, 21, 10, 0, tzinfo=IST)


def _safety(**overtrading: object) -> SafetySystem:
    return SafetySystem(
        SafetyConfig(check_market_hours=False),
        overtrading_config=OvertradingConfig(**overtrading) if overtrading else None,
    )


def _entry(symbol: str = SYMBOL, action: str = "BUY", quantity: int = 75) -> Order:
    return Order(symbol=symbol, exchange="NFO", action=action, quantity=str(quantity), product="MIS")


def _check(safety: SafetySystem, order: Order, *, at: datetime, positions=None, selector="dhan:acct-1", net_delta=0.0):
    return safety.check_order(
        order,
        selector=selector,
        positions=positions or [],
        total_balance=1_000_000.0,
        starting_capital=1_000_000.0,
        net_delta=net_delta,
        at=at,
        overtrading_entry=True,
    )


def _refusal(results):
    return next((result for result in results if not result.passed), None)


# --- The guard's own rules --------------------------------------------------


def test_the_defaults_are_as_written() -> None:
    config = OvertradingConfig()
    assert config.cooldown_seconds == 60
    assert config.max_consecutive_losses == 3
    assert config.loss_pause_seconds == 300
    assert config.max_hold_hours == 6.0
    assert config.daily_trade_limit_per_symbol == 10
    assert SafetySystem().overtrading_guard("dhan:acct-1").config == config


def test_the_cooldown_refuses_a_second_entry_inside_the_window_and_allows_it_after() -> None:
    guard = OvertradingGuard()
    assert guard.admit(SYMBOL, T0) == (True, "", "")

    allowed, code, reason = guard.admit(SYMBOL, T0 + timedelta(seconds=59))
    assert (allowed, code) == (False, "overtrading_cooldown")
    assert reason == f"{SYMBOL}: cooldown active — next order allowed in 1s"

    # Another symbol has its own cooldown.
    assert guard.admit("BANKNIFTY29DEC26FUT", T0 + timedelta(seconds=1))[0] is True
    assert guard.admit(SYMBOL, T0 + timedelta(seconds=60))[0] is True


def test_the_loss_streak_pauses_every_symbol_then_the_pause_ends() -> None:
    guard = OvertradingGuard()
    guard.record_trade_result(SYMBOL, -500.0, at=T0)
    guard.record_trade_result(SYMBOL, -500.0, at=T0)
    assert guard.admit("BANKNIFTY29DEC26FUT", T0)[0] is True
    guard.record_trade_result(SYMBOL, -1.0, at=T0)  # the third loss in a row

    allowed, code, reason = guard.admit("FINNIFTY29DEC26FUT", T0 + timedelta(seconds=10))
    assert (allowed, code) == (False, "overtrading_paused")
    assert reason == "Trading paused after 3 consecutive losses — resumes in 290s"

    assert guard.admit("FINNIFTY29DEC26FUT", T0 + timedelta(seconds=300))[0] is True


def test_a_trade_that_does_not_lose_ends_the_streak() -> None:
    guard = OvertradingGuard()
    guard.record_trade_result(SYMBOL, -500.0, at=T0)
    guard.record_trade_result(SYMBOL, -500.0, at=T0)
    guard.record_trade_result(SYMBOL, 0.0, at=T0)  # breakeven is not a loss
    guard.record_trade_result(SYMBOL, -500.0, at=T0)
    assert guard.consecutive_losses == 1
    assert guard.admit(SYMBOL, T0)[0] is True


def test_the_daily_count_refuses_the_eleventh_entry_and_starts_again_on_the_next_ist_date() -> None:
    guard = OvertradingGuard()
    for minute in range(10):
        assert guard.admit(SYMBOL, T0 + timedelta(minutes=minute))[0] is True

    allowed, code, reason = guard.admit(SYMBOL, T0 + timedelta(minutes=30))
    assert (allowed, code) == (False, "overtrading_daily_limit")
    assert reason == f"{SYMBOL}: daily trade limit of 10 reached"

    # 23:59 IST and 00:01 IST the next day: the count is per IST date even
    # when the clock is given in UTC.
    late = datetime(2026, 12, 21, 18, 29, tzinfo=UTC)  # 23:59 IST
    assert guard.admit(SYMBOL, late)[0] is False
    next_day = datetime(2026, 12, 21, 18, 31, tzinfo=UTC)  # 00:01 IST, 22 Dec
    assert guard.admit(SYMBOL, next_day)[0] is True


def test_the_hold_warning_never_refuses() -> None:
    guard = OvertradingGuard()
    over, message = guard.check_hold_duration(SYMBOL, T0 - timedelta(hours=7), at=T0)
    assert over is True
    assert "7.0h" in message
    assert guard.admit(SYMBOL, T0)[0] is True


def test_release_gives_back_only_the_latest_admit() -> None:
    guard = OvertradingGuard()
    assert guard.admit(SYMBOL, T0)[0] is True
    assert guard.release(SYMBOL) is True
    assert guard.admit(SYMBOL, T0 + timedelta(seconds=1))[0] is True  # no cooldown left
    assert guard.release(SYMBOL) is True
    assert guard.release(SYMBOL) is False  # nothing more to give back


def test_racing_entries_for_one_symbol_let_exactly_one_through() -> None:
    guard = OvertradingGuard()
    barrier = threading.Barrier(8)
    allowed: list[bool] = []

    def enter() -> None:
        barrier.wait()
        allowed.append(guard.admit(SYMBOL, T0)[0])

    threads = [threading.Thread(target=enter) for _ in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert allowed.count(True) == 1


# --- SafetySystem.check_order ----------------------------------------------


def test_check_order_refuses_a_second_entry_with_the_overtrade_layer_and_its_code() -> None:
    safety = _safety()
    assert _refusal(_check(safety, _entry(), at=T0)) is None

    blocked = _refusal(_check(safety, _entry(), at=T0 + timedelta(seconds=5)))
    assert blocked is not None
    assert blocked.layer == "OVERTRADE"
    assert blocked.code == "overtrading_cooldown"
    assert "cooldown active" in blocked.reason

    assert _refusal(_check(safety, _entry(), at=T0 + timedelta(seconds=61))) is None


def test_a_strict_reduction_is_never_checked_or_counted() -> None:
    safety = _safety()
    long = Position(symbol=SYMBOL, exchange="NFO", product="MIS", quantity="150", average_price="24000")
    assert _refusal(_check(safety, _entry(), at=T0)) is None

    # Inside the cooldown, the exit of part and then all of the position goes.
    for seconds in (1, 2):
        exit_order = _entry(action="SELL", quantity=75)
        assert _refusal(_check(safety, exit_order, at=T0 + timedelta(seconds=seconds), positions=[long])) is None

    # Even during a loss-streak pause and after the daily count is used up.
    guard = safety.overtrading_guard("dhan:acct-1")
    for _ in range(3):
        guard.record_trade_result(SYMBOL, -100.0, at=T0)
    assert _refusal(_check(safety, _entry(), at=T0 + timedelta(seconds=90))).code == "overtrading_paused"
    exit_order = _entry(action="SELL", quantity=150)
    assert _refusal(_check(safety, exit_order, at=T0 + timedelta(seconds=91), positions=[long])) is None
    # The exits were not counted: only the one entry is on the books.
    assert guard._symbol_state[SYMBOL].daily_trade_count == 1


def test_a_flip_through_flat_is_an_entry() -> None:
    safety = _safety()
    long = Position(symbol=SYMBOL, exchange="NFO", product="MIS", quantity="75", average_price="24000")
    assert _refusal(_check(safety, _entry(), at=T0)) is None
    flip = _entry(action="SELL", quantity=150)
    blocked = _refusal(_check(safety, flip, at=T0 + timedelta(seconds=1), positions=[long]))
    assert blocked is not None and blocked.code == "overtrading_cooldown"


def test_without_overtrading_entry_the_guard_does_not_run() -> None:
    safety = _safety()
    for seconds in range(3):
        results = safety.check_order(
            _entry(),
            selector="dhan:acct-1",
            total_balance=1_000_000.0,
            starting_capital=1_000_000.0,
            at=T0 + timedelta(seconds=seconds),
        )
        assert _refusal(results) is None
    assert SYMBOL not in safety.overtrading_guard("dhan:acct-1")._symbol_state


def test_another_layers_refusal_is_not_counted() -> None:
    safety = _safety()
    assert _refusal(_check(safety, _entry(), at=T0, net_delta=10_000.0)).layer == "L3_PORTFOLIO"
    # The refused order started no cooldown.
    assert _refusal(_check(safety, _entry(), at=T0 + timedelta(seconds=1))) is None


def test_each_account_has_its_own_guard() -> None:
    safety = _safety()
    assert _refusal(_check(safety, _entry(), at=T0, selector="dhan:acct-1")) is None
    assert _refusal(_check(safety, _entry(), at=T0, selector="dhan:acct-2")) is None
    assert _refusal(_check(safety, _entry(), at=T0, selector="dhan:acct-1")).code == "overtrading_cooldown"


def test_release_overtrading_entry_and_record_result_feed_the_account_guard() -> None:
    safety = _safety()
    assert _refusal(_check(safety, _entry(), at=T0)) is None
    safety.release_overtrading_entry("dhan:acct-1", _entry())
    assert _refusal(_check(safety, _entry(), at=T0 + timedelta(seconds=1))) is None

    for _ in range(3):
        safety.record_overtrading_result("dhan:acct-1", SYMBOL, -10.0)
    assert safety.overtrading_guard("dhan:acct-1").is_paused
    assert not safety.overtrading_guard("dhan:acct-2").is_paused
    safety.record_overtrading_result("dhan:acct-1", SYMBOL, float("nan"))  # ignored, no raise


def test_the_guard_never_raises_into_the_order_path() -> None:
    safety = _safety()
    with patch.object(OvertradingGuard, "admit", side_effect=RuntimeError("boom")):
        results = _check(safety, _entry(), at=T0)
    blocked = _refusal(results)
    assert blocked.layer == "OVERTRADE"
    assert blocked.code == "overtrading_unavailable"
    assert blocked.reason == "Overtrading guard unavailable; no order was sent"

    with patch.object(OvertradingGuard, "release", side_effect=RuntimeError("boom")):
        safety.release_overtrading_entry("dhan:acct-1", _entry())
    with patch.object(OvertradingGuard, "record_trade_result", side_effect=RuntimeError("boom")):
        safety.record_overtrading_result("dhan:acct-1", SYMBOL, -1.0)


def test_a_naive_clock_is_read_as_ist() -> None:
    guard = OvertradingGuard()
    assert guard.admit(SYMBOL, datetime(2026, 12, 21, 10, 0))[0] is True
    assert guard.admit(SYMBOL, T0 + timedelta(seconds=30))[1] == "overtrading_cooldown"
    other = datetime(2026, 12, 21, 4, 30, 30, tzinfo=timezone.utc)  # 10:00:30 IST
    assert guard.admit(SYMBOL, other)[1] == "overtrading_cooldown"


# --- Bracket legs ---------------------------------------------------------


def test_only_the_bracket_entry_leg_runs_the_guard() -> None:
    from flinttrade_engine.bracket_order import _ENTRY_LEG, BracketOrderService, BracketPrincipal

    seen: list[tuple[str, bool]] = []

    def place_leg(order: Order, _principal: BracketPrincipal) -> str:
        seen.append((str(order.action), _ENTRY_LEG.get()))
        return f"OID-{len(seen)}"

    service = BracketOrderService(place_leg=place_leg, cancel_leg=lambda _order_id, _principal: None)
    result = service.place_bracket(
        entry={"symbol": SYMBOL, "exchange": "NFO", "action": "BUY", "quantity": 75, "price": 0},
        stoploss=23000.0,
        principal=BracketPrincipal(actor_id="operator", jti="jti-001"),
    )
    assert result.success, result.message
    # The entry is checked; the protective exit placed right after it is not.
    assert [entry for _action, entry in seen] == [True, False]
    assert _ENTRY_LEG.get() is False


def test_the_shadow_compares_the_five_layers_without_the_overtrade_result() -> None:
    class _Shadow:
        def __init__(self) -> None:
            self.seen: list[list[str]] = []

        def before(self, safety, **kwargs):
            return object()

        def after(self, snapshot, order, **kwargs):
            self.seen.append([result.layer for result in kwargs["results"]])

    safety = _safety()
    shadow = _Shadow()
    safety.bind_safety_shadow(shadow)
    _check(safety, _entry(), at=T0)
    refused = _check(safety, _entry(), at=T0 + timedelta(seconds=5))

    assert _refusal(refused).layer == "OVERTRADE"
    assert len(shadow.seen) == 2
    assert all("OVERTRADE" not in layers for layers in shadow.seen)
