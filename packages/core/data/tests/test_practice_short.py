"""Practice selling as the Python engine goes on from it.

The Rust order routes open the shorts; Python marks, fills, exits, squares off
and backs up the same account.
"""

from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pytest

from flinttrade_data.sandbox_engine import SandboxConfig, SandboxEngine
from flinttrade_data.state_store import ensure_schema

CALL = ("NIFTY26DECFUT", "NFO")


def _resting_short(engine: SandboxEngine, quantity: int = 65, margin: float | None = 2000.0) -> str:
    """A resting sale as the Rust routes leave one."""
    engine._conn.execute(  # noqa: SLF001
        """INSERT INTO orders (order_id, symbol, exchange, action, quantity, price, pricetype,
                               product, status, unit_margin, created_at, updated_at)
           VALUES ('short-1', ?, ?, 'SELL', ?, 100.0, 'LIMIT', 'NRML', 'PENDING', ?, 1.0, 1.0)""",
        (*CALL, quantity, margin),
    )
    engine._update_used_margin(1.0)  # noqa: SLF001
    return "short-1"


def _position(engine: SandboxEngine) -> dict:
    return engine._get_position(*CALL, "NRML")  # noqa: SLF001


def test_a_resting_short_fills_on_the_brokers_margin_and_covers() -> None:
    with SandboxEngine(":memory:") as engine:
        order = _resting_short(engine)
        assert engine.get_capital()["used_margin"] == 130_000.0
        assert engine.process_tick(CALL[1], CALL[0], 101.0) == [order]
        held = _position(engine)
        assert (held["net_qty"], held["avg_price"], held["unit_margin"]) == (-65, 100.0, 2000.0)
        assert engine.get_capital()["used_margin"] == 130_000.0

        # The buy that covers it needs no margin, however little is left.
        engine._conn.execute("UPDATE capital SET current = 130000.0")  # noqa: SLF001
        covered = engine.place_order(*CALL, "BUY", 65, 90.0, "NRML")
        assert covered["status"] == "COMPLETE"
        assert _position(engine)["unit_margin"] is None
        assert engine.get_capital()["used_margin"] == 0.0
        assert engine.get_capital()["current"] == 130_650.0


def test_adding_to_a_short_averages_price_and_margin() -> None:
    with SandboxEngine(":memory:") as engine:
        for price, margin in ((100.0, 2000.0), (140.0, 2200.0)):
            engine._update_position(  # noqa: SLF001
                symbol=CALL[0],
                exchange=CALL[1],
                product="NRML",
                action="SELL",
                quantity=65,
                price=price,
                now=1.0,
                unit_margin=margin,
            )
        held = _position(engine)
        assert (held["net_qty"], held["avg_price"], held["unit_margin"]) == (-130, 120.0, 2100.0)


def test_a_sale_without_a_margin_never_opens_a_short() -> None:
    with SandboxEngine(":memory:") as engine:
        assert engine.place_order(*CALL, "SELL", 65, 100.0, "NRML")["status"] == "REJECTED"
        _resting_short(engine, margin=None)
        assert engine.process_tick(CALL[1], CALL[0], 101.0) == []
        assert engine.get_all_orders()[0]["status"] == "REJECTED"


def test_a_backup_keeps_the_shorts_margin() -> None:
    with SandboxEngine(":memory:") as engine:
        _resting_short(engine)
        engine.process_tick(CALL[1], CALL[0], 101.0)
        backup = engine.export_data()
        engine.reset()
        engine.import_data(backup)
        assert _position(engine)["unit_margin"] == 2000.0
        assert engine.get_capital()["used_margin"] == 130_000.0


@pytest.mark.parametrize(
    ("held", "expected"),
    [("15:15", ("15:20", "15:25", "23:25")), ("15:05", ("15:05", "15:05", "23:25"))],
)
def test_an_older_account_moves_to_the_brokers_times_once(
    tmp_path: Path, held: str, expected: tuple[str, str, str]
) -> None:
    path = tmp_path / "state.sqlite"
    with sqlite3.connect(path, isolation_level=None) as conn:
        conn.execute(
            """CREATE TABLE sandbox_config (
                   id TEXT PRIMARY KEY DEFAULT 'default', starting_capital REAL NOT NULL,
                   equity_leverage INTEGER NOT NULL DEFAULT 1, futures_leverage INTEGER NOT NULL DEFAULT 1,
                   option_buy_leverage INTEGER NOT NULL DEFAULT 1, option_sell_leverage INTEGER NOT NULL DEFAULT 1,
                   squareoff_time TEXT NOT NULL DEFAULT '15:15', mcx_squareoff_time TEXT NOT NULL DEFAULT '23:25',
                   updated_at REAL NOT NULL)"""
        )
        conn.execute(
            "INSERT INTO sandbox_config (starting_capital, squareoff_time, updated_at) VALUES (1000000.0, ?, 1.0)",
            (held,),
        )
        ensure_schema(conn)
    with SandboxEngine(str(path)) as engine:
        times = (engine.config.squareoff_time, engine.config.fno_squareoff_time, engine.config.mcx_squareoff_time)
        assert times == expected
        engine.update_config(squareoff_time="15:15")
    with SandboxEngine(str(path)) as reopened:
        assert reopened.config.squareoff_time == "15:15"


def test_a_backup_with_one_time_uses_it_for_futures_and_options_too() -> None:
    with SandboxEngine(":memory:", config=SandboxConfig(squareoff_time="15:05")) as engine:
        backup = engine.export_data().replace('"fno_squareoff_time": "15:25", ', "")
        engine.import_data(backup)
        assert engine.config.fno_squareoff_time == "15:05"


def test_a_future_bought_on_the_brokers_margin_keeps_it() -> None:
    with SandboxEngine(":memory:") as engine:
        engine._conn.execute(  # noqa: SLF001
            """INSERT INTO orders (order_id, symbol, exchange, action, quantity, price, pricetype,
                                   product, status, unit_margin, created_at, updated_at)
               VALUES ('future-1', ?, ?, 'BUY', 65, 24000.0, 'LIMIT', 'NRML', 'PENDING', 3000.0, 1.0, 1.0)""",
            CALL,
        )
        engine._update_used_margin(1.0)  # noqa: SLF001
        assert engine.get_capital()["used_margin"] == 195_000.0
        assert engine.modify_order("future-1", quantity=130)["status"] == "PENDING"
        assert engine.get_capital()["used_margin"] == 390_000.0
        assert engine.process_tick(CALL[1], CALL[0], 23_990.0) == ["future-1"]
        assert _position(engine)["unit_margin"] == 3000.0
        assert engine.place_order(*CALL, "SELL", 65, 24_000.0, "NRML")["status"] == "COMPLETE"
        assert _position(engine)["unit_margin"] == 3000.0
        assert engine.get_capital()["used_margin"] == 195_000.0


def _hold(engine: SandboxEngine, action: str, price: float, margin: float | None) -> None:
    engine._update_position(  # noqa: SLF001
        symbol=CALL[0],
        exchange=CALL[1],
        product="NRML",
        action=action,
        quantity=65,
        price=price,
        now=1.0,
        unit_margin=margin,
    )
    engine._update_used_margin(1.0)  # noqa: SLF001


@pytest.mark.parametrize("margins", [(3000.0, None), (None, 3000.0)])
def test_a_position_with_mixed_margins_blocks_each_units_own(margins: tuple[float | None, float | None]) -> None:
    with SandboxEngine(":memory:") as engine:
        for margin in margins:
            _hold(engine, "BUY", 24_000.0, margin)
        assert engine.get_capital()["used_margin"] == 65 * 3000.0 + 65 * 24_000.0


def test_an_exit_order_never_opens_a_position() -> None:
    with SandboxEngine(":memory:") as engine:
        for cover, filled in ((65, 0), (40, 25)):
            _hold(engine, "SELL", 100.0, 2000.0)
            stop = engine.place_order(
                *CALL, "BUY", 65, 152.0, "NRML", order_type="SL", trigger_price=150.0, exit_only=True
            )["order_id"]
            engine.place_order(*CALL, "BUY", cover, 90.0, "NRML")
            engine.process_tick(CALL[1], CALL[0], 151.0)
            assert _position(engine)["net_qty"] == 0
            row = engine._conn.execute(  # noqa: SLF001
                "SELECT status, filled_qty FROM orders WHERE order_id = ?", (stop,)
            ).fetchone()
            assert row == ("COMPLETE" if filled else "CANCELLED", filled)


def test_a_second_cover_needs_margin_and_moving_the_first_does_not() -> None:
    with SandboxEngine(":memory:") as engine:
        _hold(engine, "SELL", 100.0, 2000.0)
        engine._conn.execute("UPDATE capital SET current = 131000.0")  # noqa: SLF001
        first = engine.place_order(*CALL, "BUY", 65, 90.0, "NRML", order_type="LIMIT")
        assert first["status"] == "PENDING"
        second = engine.place_order(*CALL, "BUY", 65, 90.0, "NRML", order_type="LIMIT")
        assert second["status"] == "REJECTED"
        assert engine.modify_order(first["order_id"], price=91.0)["status"] == "PENDING"
        out = engine.place_order(*CALL, "BUY", 65, 90.0, "NRML", exit_only=True)
        assert out["status"] == "COMPLETE"


def test_an_account_below_zero_is_topped_up_and_restored() -> None:
    with SandboxEngine(":memory:") as engine:
        engine._conn.execute("UPDATE capital SET current = -38500.0")  # noqa: SLF001
        assert engine.adjust_capital(10_000.0)["current"] == -28_500.0
        with pytest.raises(ValueError, match="Cannot remove"):
            engine.adjust_capital(-1.0)
        saved = engine.export_data()
        with SandboxEngine(":memory:") as other:
            other.import_data(saved)
            assert other.get_capital()["current"] == -28_500.0


def test_an_old_backup_moves_to_upstoxs_close_out_times() -> None:
    with SandboxEngine(":memory:") as engine:
        old = json.loads(engine.export_data())
        del old["config"]["fno_squareoff_time"]
        for saved, expected in (("15:15", ("15:20", "15:25")), ("15:00", ("15:00", "15:00"))):
            old["config"]["squareoff_time"] = saved
            engine.import_data(json.dumps(old))
            assert (engine.config.squareoff_time, engine.config.fno_squareoff_time) == expected


@pytest.mark.parametrize("shared", [True, False])
def test_an_account_shared_with_rust_fills_exits_as_rust_does(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, shared: bool
) -> None:
    monkeypatch.setenv("FLINTTRADE_PRACTICE_SHARED", "true" if shared else "")
    with SandboxEngine(str(tmp_path / "state.sqlite")) as engine:
        _hold(engine, "SELL", 100.0, 2000.0)
        engine.place_order(*CALL, "BUY", 65, 0.0, "NRML", order_type="SL-M", trigger_price=150.0)
        engine.process_tick(CALL[1], CALL[0], 151.0)
        fill = engine._conn.execute("SELECT price FROM trades").fetchone()[0]  # noqa: SLF001
        assert fill == (151.2 if shared else 151.0)


def test_a_stop_larger_than_what_an_exit_left_still_closes_the_rest() -> None:
    with SandboxEngine(":memory:") as engine:
        engine.place_order(*CALL, "BUY", 65, 100.0, "NRML")
        stop = engine.place_order(*CALL, "SELL", 65, 0.0, "NRML", order_type="SL-M", trigger_price=80.0)
        assert stop["status"] == "PENDING"
        assert engine.place_order(*CALL, "SELL", 40, 110.0, "NRML", exit_only=True)["status"] == "COMPLETE"
        engine.process_tick(CALL[1], CALL[0], 79.0)
        rows = engine._conn.execute(  # noqa: SLF001
            "SELECT status, filled_qty FROM orders WHERE order_id = ?", (stop["order_id"],)
        ).fetchone()
        assert tuple(rows) == ("COMPLETE", 25)
