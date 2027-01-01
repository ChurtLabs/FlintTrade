"""Record the Practice account fixtures flinttrade-store's tests read.

Run from the repository root:

    uv run python scripts/record_store_fixtures/practice.py

It writes ``crates/store/tests/fixtures/practice/``:

* ``state.sqlite``: an account today's ``SandboxEngine`` kept over two days,
  with open, closed, expired and restored positions, resting and finished
  orders, a fill the charge table cannot price and live marks.
* ``reads.json``: what each read route under ``/v1/sandbox`` answered for it.
* ``after.json``: every row after ``steps`` below ran on a copy of it. The
  Rust test makes the same changes and must leave the same rows.

``rust.sqlite`` beside them is written by the Rust test (set
``FLINTTRADE_RECORD_FIXTURES=1`` and run ``cargo nextest run -p
flinttrade-store``), and ``packages/core/data/tests/
test_rust_practice_account.py`` checks today's Python goes on from it.
"""

from __future__ import annotations

import json
import shutil
import tempfile
from contextlib import closing
from datetime import date, datetime, timedelta, timezone
from pathlib import Path
from typing import Any

from flask import Flask

import flinttrade_core.order_rules as order_rules
import flinttrade_data.sandbox_engine as sandbox_engine
import flinttrade_data.state_store as state_store
from flinttrade_data.sandbox_engine import SandboxConfig, SandboxEngine
from flinttrade_data.sandbox_routes import data_sandbox_bp

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "store" / "tests" / "fixtures" / "practice"
IST = timezone(timedelta(hours=5, minutes=30))
FIRST_DAY = datetime(2026, 12, 21, 10, 0, 0, 250_000, tzinfo=IST)
NOW = datetime(2026, 12, 24, 10, 0, tzinfo=IST)
READS = ("config", "capital", "funds", "status", "positions", "orders", "trades", "pnl", "pnl/history")
TABLES = {
    "capital": "initial, current, used_margin",
    "sandbox_config": "starting_capital, futures_leverage, squareoff_time, fno_squareoff_time, mcx_squareoff_time",
    "positions": "symbol, exchange, product, net_qty, avg_price, buy_qty, buy_value, sell_qty, sell_value, "
    "realised_pnl, unrealised_pnl, price_source, updated_at",
    "orders": "symbol, exchange, action, quantity, price, trigger_price, stop_triggered, pricetype, product, "
    "strategy, status, filled_qty, avg_fill_px, fill_time, price_source, created_at, updated_at",
    "trades": "symbol, exchange, action, quantity, price, product, strategy, price_source, traded_at, charges, "
    "charges_json",
    "pnl": "session_date, realised_total, unrealised_total, gross_pnl, charges, net_pnl, total_trades, "
    "high_water_mark, max_drawdown, updated_at",
}


class Clock:
    now = FIRST_DAY.timestamp()

    def time(self) -> float:
        return self.now


CLOCK = Clock()


class ClockDatetime(datetime):
    @classmethod
    def now(cls, tz: Any = None) -> datetime:  # type: ignore[override]
        return datetime.fromtimestamp(CLOCK.now, tz=tz)


def today() -> date:
    return datetime.fromtimestamp(CLOCK.now, tz=IST).date()


def use_stand_in_clock() -> None:
    sandbox_engine.time = CLOCK  # type: ignore[assignment]
    sandbox_engine.datetime = ClockDatetime  # type: ignore[misc]
    state_store.time = CLOCK  # type: ignore[assignment]
    order_rules.ist_today = today  # type: ignore[assignment]


def later(seconds: float) -> None:
    CLOCK.now += seconds


def done(result: dict[str, Any], status: str) -> str:
    assert result["status"] == status, result
    later(60)
    return str(result["order_id"])


def account(path: Path) -> None:
    """Two days of one account."""
    with SandboxEngine(str(path), config=SandboxConfig(futures_leverage=5)) as engine:
        engine.adjust_capital(250_000.55)
        done(engine.place_order("SBIN", "NSE", "BUY", 10, 800.55, price_source="ltp"), "COMPLETE")
        done(engine.place_order("SBIN", "NSE", "BUY", 5, 803.1, price_source="ltp"), "COMPLETE")
        done(engine.place_order("SBIN", "NSE", "SELL", 4, 810.25, strategy="Flint ₹", price_source="ltp"), "COMPLETE")
        done(engine.place_order("NIFTY26DECFUT", "NFO", "BUY", 75, 24120.5, "NRML", price_source="ltp"), "COMPLETE")
        done(engine.place_order("EURUSD26DECFUT", "CDS", "BUY", 1000, 1.0812, "NRML", price_source="ltp"), "COMPLETE")
        call = ("NIFTY22DEC2624000CE", "NFO")
        done(engine.place_order(*call, "BUY", 75, 150.0, "NRML", order_type="LIMIT"), "PENDING")
        assert len(engine.process_tick(call[1], call[0], 149.35)) == 1
        done(engine.place_order("INFY", "NSE", "BUY", 5, 1500.0, "CNC", order_type="LIMIT"), "PENDING")
        engine.cancel_pending_orders()
        CLOCK.now = (NOW - timedelta(minutes=30)).timestamp()
        done(engine.place_order("TCS", "NSE", "BUY", 3, 3900.0, "CNC", price_source="ltp"), "COMPLETE")
        done(engine.place_order("TCS", "NSE", "SELL", 3, 3890.05, "CNC", price_source="ltp"), "COMPLETE")
        done(engine.place_order("HDFCBANK", "NSE", "BUY", 5, 1650.0, order_type="LIMIT"), "PENDING")
        done(engine.place_order("SBIN", "NSE", "SELL", 6, 790.0, order_type="SL", trigger_price=791.0), "PENDING")
        engine.process_tick("NFO", "NIFTY26DECFUT", 24188.35)
        later(1.5)
        engine.process_tick("NSE", "SBIN", 799.9)
        # A contract held only from a backup.
        done(engine.place_order("WIPRO", "NSE", "BUY", 8, 240.0, "CNC"), "COMPLETE")
        engine._conn.execute(  # noqa: SLF001
            "UPDATE trades SET strategy = ? WHERE symbol = 'WIPRO'", (sandbox_engine.RESTORED_FROM_BACKUP,)
        )
        engine._conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")  # noqa: SLF001
        engine._conn.execute("PRAGMA journal_mode = DELETE")  # noqa: SLF001


def reads(path: Path) -> dict[str, Any]:
    with SandboxEngine(str(path)) as engine:
        app = Flask(__name__)
        app.config["DATA_SANDBOX_ENGINE"] = engine
        app.register_blueprint(data_sandbox_bp)
        answers = {}
        for name in READS:
            answer = app.test_client().get(f"/v1/sandbox/{name}")
            assert answer.status_code == 200, name
            answers[name] = answer.get_json()["data"]
        return answers


def steps(engine: SandboxEngine) -> None:
    """The changes ``the_same_changes_leave_the_same_rows`` makes in Rust."""
    done(engine.place_order("INFY", "NSE", "BUY", 20, 1490.55, price_source="ltp"), "COMPLETE")
    done(engine.place_order("INFY", "NSE", "SELL", 20, 1500.0, order_type="LIMIT", strategy="Target"), "PENDING")
    assert len(engine.process_tick("NSE", "INFY", 1501.25)) == 1
    later(60)
    call = ("NIFTY29DEC2624000CE", "NFO")
    order = done(engine.place_order(*call, "BUY", 75, 120.0, "NRML", order_type="LIMIT"), "PENDING")
    done(engine.modify_order(order, price=118.05), "PENDING")
    assert len(engine.process_tick(call[1], call[0], 117.4)) == 1
    later(60)
    done(engine.place_order("EURUSD26DECFUT", "CDS", "BUY", 1000, 1.0823, "NRML"), "COMPLETE")
    done(engine.place_order("ITC", "NSE", "BUY", 5, 400.0, "CNC", order_type="LIMIT"), "PENDING")
    resting = engine._conn.execute("SELECT order_id FROM orders WHERE symbol = 'ITC'").fetchone()[0]  # noqa: SLF001
    done(engine.cancel_order(resting), "CANCELLED")
    # At its limit, where the Rust book and this engine fill a stop alike.
    assert engine.process_tick("NSE", "SBIN", 790.0) == [
        engine._conn.execute(  # noqa: SLF001
            "SELECT order_id FROM orders WHERE symbol = 'SBIN' AND pricetype = 'SL'"
        ).fetchone()[0]
    ]
    CLOCK.now = datetime(2026, 12, 24, 15, 20, tzinfo=IST).timestamp()
    engine.process_tick("NSE", "SBIN", 795.05)
    later(5)
    closed = engine.square_off_intraday(trading_day=lambda _exchange, _day: True)
    assert len(closed["closed"]) == 1
    assert len(closed["cancelled"]) == 1


def rows(engine: SandboxEngine) -> dict[str, list[list[Any]]]:
    found = {}
    for table, columns in TABLES.items():
        order = "session_date" if table == "pnl" else "rowid"
        query = f"SELECT {columns} FROM {table} ORDER BY {order}"  # noqa: S608
        found[table] = [list(row) for row in engine._conn.execute(query)]  # noqa: SLF001
    return found


def write(name: str, value: Any) -> None:
    text = json.dumps(value, ensure_ascii=False, indent=1, sort_keys=True)
    (OUT / name).write_text(text + "\n", encoding="utf-8")


def main() -> None:
    use_stand_in_clock()
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "state.sqlite"
        account(path)
        shutil.copyfile(path, OUT / "state.sqlite")
        CLOCK.now = NOW.timestamp()
        write("reads.json", {"now": NOW.timestamp(), "reads": reads(path)})
        shutil.copyfile(OUT / "state.sqlite", path)
        with closing(SandboxEngine(str(path))) as engine:
            steps(engine)
            write("after.json", rows(engine))


if __name__ == "__main__":
    main()
