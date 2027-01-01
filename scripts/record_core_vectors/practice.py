"""Record golden vectors for flinttrade-core's Practice fill rules.

``flinttrade_core::practice`` holds the rules of the Practice (paper trading)
book that ``flinttrade_data.sandbox_engine.SandboxEngine`` keeps today: order
acceptance, when a resting order fills on a live price and at what price, the
margin it blocks and releases, the position book (net quantity, average price,
realised and unrealised P&L), the estimated charges, order states, the
all-positions square-off, cash settlement of expired options, capital
adjustments, the leverage policy and the daily P&L snapshot.

This script drives the real ``SandboxEngine`` on an in-memory SQLite file with
a stand-in clock and stand-in ids, step by step, and after every step writes
what the engine answered and the whole book as it stands (capital, orders,
positions, fills with their charges, daily P&L) to
``crates/core/tests/vectors/practice/sequences.json``.

Money is written as the digits Python prints for its float. The Rust works in
exact decimals, so its answer may differ from a float in the last place; the
replay compares within a part in 10^12. Where float rounding changes a
decision (a margin that is exactly the capital left), the step carries the
register entry ``practice-exact-money`` and the exact answer under ``rust``.
The settlement of an expired option in the money carries
``practice-expiry-settlement``: the Rust charges the tax on it. A stop-limit
order that is set off inside its limit carries ``practice-stop-at-market``: the
Rust fills it at the live price, the sandbox at the limit.

The recorder only reads Python and may be run again at any time::

    PYTHONPATH=... python scripts/record_core_vectors/practice.py
"""

from __future__ import annotations

import json
import logging
from datetime import date, datetime, timedelta, timezone
from decimal import Decimal
from pathlib import Path
from typing import Any

import flinttrade_core.order_rules as order_rules
import flinttrade_data.sandbox_engine as sandbox_engine
from flinttrade_data.sandbox_engine import SandboxConfig, SandboxEngine

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "practice"
IST = timezone(timedelta(hours=5, minutes=30))
REGISTER = "practice-exact-money"
EXPIRY_REGISTER = "practice-expiry-settlement"
STOP_REGISTER = "practice-stop-at-market"
# A Monday, mid-session, in IST.
BASE = datetime(2026, 12, 21, 10, 0, tzinfo=IST)

EQUITY = ("SBIN", "NSE")
EQUITY_2 = ("INFY", "NSE")
FUTURE = ("NIFTY26DECFUT", "NFO")
CALL = ("NIFTY29DEC2624000CE", "NFO")
PUT = ("NIFTY29DEC2624000PE", "NFO")
EXPIRED_CALL = ("NIFTY22DEC2624000CE", "NFO")
EXPIRED_PUT = ("NIFTY22DEC2624000PE", "NFO")
EXPIRED_BANK = ("BANKNIFTY22DEC2652000CE", "NFO")
COMMODITY = ("CRUDEOIL26DECFUT", "MCX")
CURRENCY = ("USDINR26DECFUT", "CDS")


def hm(hour: int, minute: int) -> str:
    """A configuration time as the engine stores it."""
    return f"{hour:02d}:{minute:02d}"


# ---------------------------------------------------------------------------
# Stand-ins for the clock and ids
# ---------------------------------------------------------------------------


class _Clock:
    def __init__(self) -> None:
        self.now = BASE.timestamp()

    def time(self) -> float:
        return self.now


class _Ids:
    def __init__(self) -> None:
        self.count = 0

    def uuid4(self) -> str:
        self.count += 1
        return f"id-{self.count:06d}"


CLOCK = _Clock()
IDS = _Ids()
sandbox_engine.time = CLOCK  # type: ignore[assignment]
sandbox_engine.uuid = IDS  # type: ignore[assignment]


def _today() -> date:
    return datetime.fromtimestamp(CLOCK.now, tz=IST).date()


order_rules.ist_today = _today  # type: ignore[assignment]
sandbox_engine._practice_today = _today  # type: ignore[assignment]  # noqa: SLF001


# The market-open clock reading as bare digits, kept out of every step time.
_OPEN_DIGITS = str(9 * 100 + 15)


def clean_time(value: int) -> int:
    """A step time whose digits never spell the market-open clock reading."""
    while _OPEN_DIGITS in str(value):
        value += 1
    return value


# ---------------------------------------------------------------------------
# Writing values
# ---------------------------------------------------------------------------


def money(value: Any) -> str | None:
    """The digits Python prints for a float, as plain decimal text."""
    if value is None:
        return None
    return format(Decimal(repr(float(value))), "f")


class Labels:
    """Order and fill ids as their creation order, 1 first."""

    def __init__(self, engine: SandboxEngine) -> None:
        conn = engine._conn  # noqa: SLF001
        self.orders = {
            row[0]: index + 1 for index, row in enumerate(conn.execute("SELECT order_id FROM orders ORDER BY rowid"))
        }
        self.trades = {
            row[0]: index + 1 for index, row in enumerate(conn.execute("SELECT trade_id FROM trades ORDER BY rowid"))
        }

    def order(self, order_id: str) -> int:
        return self.orders.get(order_id, 0)


def _orders(conn: Any, labels: Labels) -> list[dict[str, Any]]:
    return [
        {
            "id": labels.order(row[0]),
            "symbol": row[1],
            "exchange": row[2],
            "action": row[3],
            "quantity": row[4],
            "price": money(row[5]),
            "trigger_price": money(row[6]),
            "stop_triggered": bool(row[7]),
            "order_type": row[8],
            "product": row[9],
            "strategy": row[10],
            "status": row[11],
            "filled_qty": row[12],
            "fill_price": money(row[13]),
            "fill_time": None if row[14] is None else int(row[14]),
            "price_source": row[15],
            "created_at": int(row[16]),
            "updated_at": int(row[17]),
        }
        for row in conn.execute(
            """SELECT order_id, symbol, exchange, action, quantity, price, trigger_price,
                      stop_triggered, pricetype, product, strategy, status, filled_qty,
                      avg_fill_px, fill_time, price_source, created_at, updated_at
               FROM orders ORDER BY rowid"""
        )
    ]


def _positions(conn: Any) -> list[dict[str, Any]]:
    return [
        {
            "symbol": row[0],
            "exchange": row[1],
            "product": row[2],
            "net_qty": row[3],
            "avg_price": money(row[4]),
            "buy_qty": row[5],
            "buy_value": money(row[6]),
            "sell_qty": row[7],
            "sell_value": money(row[8]),
            "realised_pnl": money(row[9]),
            "unrealised_pnl": money(row[10]),
            "price_source": row[11],
            "updated_at": int(row[12]),
        }
        for row in conn.execute(
            """SELECT symbol, exchange, product, net_qty, avg_price, buy_qty, buy_value,
                      sell_qty, sell_value, realised_pnl, unrealised_pnl, price_source, updated_at
               FROM positions ORDER BY exchange, symbol, product"""
        )
    ]


def _trades(conn: Any, labels: Labels) -> list[dict[str, Any]]:
    trades = []
    for row in conn.execute(
        """SELECT trade_id, order_id, symbol, exchange, action, quantity, price, product,
                  strategy, price_source, traded_at, charges, charges_json
           FROM trades ORDER BY rowid"""
    ):
        breakdown = json.loads(row[12]) if row[12] else {}
        if "unavailable" in breakdown:
            charges: Any = {"unavailable": breakdown["unavailable"]}
        elif not breakdown:
            charges = None
        else:
            charges = {
                key: (breakdown[key] if key == "exchange_label" else money(breakdown[key]))
                for key in ("stt", "exchange_charges", "exchange_label", "sebi_fee", "stamp_duty", "gst", "total")
            }
        trades.append(
            {
                "id": labels.trades[row[0]],
                "order_id": labels.order(row[1]),
                "symbol": row[2],
                "exchange": row[3],
                "action": row[4],
                "quantity": row[5],
                "price": money(row[6]),
                "product": row[7],
                "strategy": row[8],
                "price_source": row[9],
                "traded_at": int(row[10]),
                "charges_total": money(row[11]),
                "charges": charges,
            }
        )
    return trades


def _pnl(conn: Any) -> list[dict[str, Any]]:
    return [
        {
            "date": row[0],
            "realised": money(row[1]),
            "unrealised": money(row[2]),
            "gross": money(row[3]),
            "charges": money(row[4]),
            "net": money(row[5]),
            "total_trades": row[6],
            "high_water_mark": money(row[7]),
            "max_drawdown": money(row[8]),
            "updated_at": int(row[9]),
        }
        for row in conn.execute(
            """SELECT session_date, realised_total, unrealised_total, gross_pnl, charges,
                      net_pnl, total_trades, high_water_mark, max_drawdown, updated_at
               FROM pnl ORDER BY session_date"""
        )
    ]


def state(engine: SandboxEngine) -> dict[str, Any]:
    conn = engine._conn  # noqa: SLF001
    labels = Labels(engine)
    initial, current, used = conn.execute(
        "SELECT initial, current, used_margin FROM capital WHERE id = 'default'"
    ).fetchone()
    funds = engine.get_funds()
    pnl_now = engine.get_pnl()
    return {
        "capital": {"initial": money(initial), "current": money(current), "used_margin": money(used)},
        "orders": _orders(conn, labels),
        "positions": _positions(conn),
        "trades": _trades(conn, labels),
        "pnl": _pnl(conn),
        "views": {
            "available": money(funds["available_balance"]),
            "ledger": money(funds["ledger_balance"]),
            "charges": money(funds["estimated_charges"]),
            "realised": money(pnl_now["realised"]),
            "unrealised": money(pnl_now["unrealised"]),
            "net": money(pnl_now["net"]),
        },
    }


def _settled(item: list[dict[str, Any]]) -> list[dict[str, Any]]:
    return [
        {
            "symbol": entry["symbol"],
            "exchange": entry["exchange"],
            "product": entry["product"],
            "quantity": entry["quantity"],
            "expiry_date": entry["expiry_date"],
            "settlement_price": money(entry["settlement_price"]),
            "value": money(entry["value"]),
        }
        for entry in item
    ]


def result(engine: SandboxEngine, value: Any) -> Any:
    labels = Labels(engine)
    if isinstance(value, dict):
        out: dict[str, Any] = {}
        for key, item in value.items():
            if key == "order_id":
                out[key] = labels.order(item)
            elif key == "rule_results":
                out[key] = [[found["rule_id"], found["level"]] for found in item]
            elif key == "settled":
                out[key] = _settled(item)
            elif key == "price" or isinstance(item, float):
                out[key] = money(item)
            else:
                out[key] = item
        return out
    if isinstance(value, list):
        return [labels.order(item) for item in value]
    return value


# ---------------------------------------------------------------------------
# Steps
# ---------------------------------------------------------------------------


def place(instrument: tuple[str, str], action: str, quantity: int, price: float, **more: Any) -> dict[str, Any]:
    args = {"symbol": instrument[0], "exchange": instrument[1], "action": action, "quantity": quantity, "price": price}
    return {"op": "place", "args": {**args, **more}}


def tick(instrument: tuple[str, str], ltp: float) -> dict[str, Any]:
    return {"op": "tick", "args": {"exchange": instrument[1], "symbol": instrument[0], "ltp": ltp}}


def fills(ticks: dict[str, float]) -> dict[str, Any]:
    return {"op": "fills", "args": {"ticks": ticks}}


def cancel(order: int) -> dict[str, Any]:
    return {"op": "cancel", "args": {"order": order}}


def modify(order: int, **more: Any) -> dict[str, Any]:
    return {"op": "modify", "args": {"order": order, **more}}


def square_off(ticks: dict[str, float]) -> dict[str, Any]:
    return {"op": "square_off", "args": {"ticks": ticks}}


def settle(prices: dict[str, float], today: str) -> dict[str, Any]:
    return {"op": "settle", "args": {"prices": prices, "today": today}}


def adjust(amount: float) -> dict[str, Any]:
    return {"op": "adjust", "args": {"amount": amount}}


def configure(**changes: Any) -> dict[str, Any]:
    return {"op": "configure", "args": changes}


def seed(instrument: tuple[str, str], product: str, net: int, avg: float) -> dict[str, Any]:
    """A position restored from a backup (the only way a book holds a short)."""
    args = {"symbol": instrument[0], "exchange": instrument[1], "product": product, "net_qty": net, "avg_price": avg}
    return {"op": "seed", "args": args}


NEXT_DAY: dict[str, Any] = {"op": "next_day", "args": {}}
CANCEL_ALL: dict[str, Any] = {"op": "cancel_all", "args": {}}


def _seed(engine: SandboxEngine, args: dict[str, Any]) -> None:
    now = CLOCK.now
    engine._conn.execute(  # noqa: SLF001
        """INSERT INTO positions
           (position_id, symbol, exchange, product, net_qty, avg_price, buy_qty, buy_value,
            sell_qty, sell_value, realised_pnl, unrealised_pnl, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, 0, 0.0, 0, 0.0, 0.0, 0.0, ?)""",
        (IDS.uuid4(), args["symbol"], args["exchange"], args["product"], args["net_qty"], args["avg_price"], now),
    )
    engine._update_used_margin(now)  # noqa: SLF001


def run_step(engine: SandboxEngine, step: dict[str, Any]) -> Any:  # noqa: PLR0911
    op = step["op"]
    args = dict(step["args"])
    by_label = {label: order_id for order_id, label in Labels(engine).orders.items()}
    try:
        if op == "place":
            return engine.place_order(**args)
        if op == "tick":
            return engine.process_tick(args["exchange"], args["symbol"], args["ltp"])
        if op == "fills":
            return engine.check_pending_fills(args["ticks"])
        if op == "cancel":
            return engine.cancel_order(by_label.get(args["order"], "missing"))
        if op == "cancel_all":
            return engine.cancel_pending_orders()
        if op == "modify":
            order = by_label.get(args.pop("order"), "missing")
            return engine.modify_order(order, **args)
        if op == "square_off":
            return engine.square_off_all(args["ticks"])
        if op == "settle":
            outcome = engine.settle_expired_options(args["prices"], today=date.fromisoformat(args["today"]))
            return {"settled": outcome["settled"], "needs_price": outcome["needs_price"]}
        if op == "adjust":
            return {"current": engine.adjust_capital(args["amount"])["current"]}
        if op == "configure":
            return {"starting_capital": engine.update_config(**args).starting_capital}
        if op == "seed":
            _seed(engine, args)
            return None
        if op == "next_day":
            return None
    except ValueError as error:
        return {"error": str(error)}
    raise AssertionError(op)


def record(
    name: str,
    steps: list[dict[str, Any]],
    config: dict[str, Any] | None = None,
    rust: dict[int, Any] | None = None,
    register: str = REGISTER,
) -> dict[str, Any]:
    CLOCK.now = BASE.timestamp()
    IDS.count = 0
    settings = SandboxConfig(**(config or {}))
    engine = SandboxEngine(":memory:", config=settings)
    recorded = []
    at = int(BASE.timestamp())
    for index, step in enumerate(steps):
        if step["op"] == "next_day":
            at += 86_400
        at = clean_time(at + 60)
        CLOCK.now = float(at)
        answer = run_step(engine, step)
        entry = {"at": at, **step, "python": {"result": result(engine, answer), "state": state(engine)}}
        if rust and index in rust:
            entry["register"] = register
            entry["rust"] = rust[index]
        recorded.append(entry)
    engine.close()
    return {
        "name": name,
        "config": {
            "starting_capital": money(settings.starting_capital),
            "equity_leverage": settings.equity_leverage,
            "futures_leverage": settings.futures_leverage,
            "option_buy_leverage": settings.option_buy_leverage,
            "option_sell_leverage": settings.option_sell_leverage,
            "squareoff_time": [int(part) for part in settings.squareoff_time.split(":")],
            "fno_squareoff_time": [int(part) for part in settings.fno_squareoff_time.split(":")],
            "mcx_squareoff_time": [int(part) for part in settings.mcx_squareoff_time.split(":")],
        },
        "steps": recorded,
    }


def fills_and_positions() -> list[dict[str, Any]]:
    return [
        record(
            "market round trip",
            [
                place(EQUITY, "BUY", 10, 800.5, price_source="ltp"),
                tick(EQUITY, 804.25),
                place(EQUITY, "SELL", 10, 806.35, price_source="ltp"),
            ],
        ),
        record(
            "averaging and partial closes",
            [
                place(EQUITY, "BUY", 3, 101.35),
                place(EQUITY, "BUY", 7, 99.85),
                tick(EQUITY, 100.1),
                place(EQUITY, "SELL", 4, 100.15),
                tick(EQUITY, 98.7),
                place(EQUITY, "SELL", 6, 102.05),
                place(EQUITY, "BUY", 5, 103.3),
            ],
        ),
        record(
            "buy refused for capital",
            [
                place(EQUITY, "BUY", 100, 600.0),
                place(EQUITY, "BUY", 50, 600.0),
                place(EQUITY, "BUY", 34, 600.0),
            ],
            {"starting_capital": 50_000.0},
        ),
        record(
            "sell needs a covered position",
            [
                place(EQUITY, "SELL", 5, 800.0),
                place(EQUITY, "BUY", 5, 800.0),
                place(EQUITY, "SELL", 3, 900.0, order_type="LIMIT"),
                place(EQUITY, "SELL", 3, 805.0),
                place(EQUITY, "SELL", 2, 805.0),
                place(EQUITY, "SELL", 2, 800.0, product="CNC"),
            ],
        ),
        record(
            "futures at the live price with leverage",
            [
                place(FUTURE, "BUY", 75, 24120.5, product="NRML", price_source="ltp"),
                tick(FUTURE, 24180.0),
                place(FUTURE, "BUY", 75, 24190.25, product="NRML", price_source="ltp"),
                place(FUTURE, "SELL", 150, 24050.0, product="NRML", price_source="ltp"),
                place(EQUITY, "BUY", 100, 800.0, product="NRML"),
                place(EQUITY, "BUY", 100, 800.0, product="MIS"),
                place(CALL, "BUY", 150, 110.0, order_type="LIMIT", product="NRML"),
            ],
            {"futures_leverage": 5, "equity_leverage": 4, "option_buy_leverage": 2},
        ),
        record(
            "commodity and currency charges",
            [
                place(COMMODITY, "BUY", 100, 6100.0, product="NRML"),
                place(COMMODITY, "SELL", 100, 6150.0, product="NRML"),
                place(CURRENCY, "BUY", 1000, 85.1234, product="NRML"),
                place(CURRENCY, "SELL", 1000, 85.2, product="NRML"),
            ],
        ),
        record(
            "covering a restored short",
            [
                seed(EQUITY, "MIS", -10, 820.0),
                tick(EQUITY, 815.0),
                place(EQUITY, "BUY", 4, 812.0),
                place(EQUITY, "BUY", 10, 810.0),
                place(EQUITY, "SELL", 6, 815.0),
                seed(EQUITY_2, "MIS", -5, 1500.0),
                place(EQUITY_2, "BUY", 5, 1490.0),
                place(EQUITY_2, "BUY", 2, 1495.0),
            ],
        ),
        record(
            "exit tickets only reduce",
            [
                place(EQUITY, "SELL", 5, 800.0, exit_only=True),
                place(EQUITY, "BUY", 5, 800.0),
                place(EQUITY, "BUY", 5, 800.0, exit_only=True),
                place(EQUITY, "SELL", 8, 805.0, exit_only=True),
                seed(EQUITY_2, "MIS", -6, 1500.0),
                place(EQUITY_2, "BUY", 4, 1490.0, exit_only=True),
                place(EQUITY_2, "SELL", 1, 1490.0, exit_only=True),
                place(EQUITY_2, "BUY", 9, 1480.0, exit_only=True),
            ],
        ),
        record(
            "marks reach every product of one contract",
            [
                place(EQUITY, "BUY", 10, 800.0),
                place(EQUITY, "BUY", 5, 801.0, product="CNC"),
                place(EQUITY_2, "BUY", 2, 1500.0),
                tick(EQUITY, 810.0),
                tick(("SBIN", "BSE"), 815.0),
                tick(EQUITY, 0.0),
                tick(EQUITY, -3.0),
                tick(EQUITY_2, 1490.25),
            ],
        ),
        record(
            "daily P&L across two sessions",
            [
                place(EQUITY, "BUY", 10, 800.0),
                tick(EQUITY, 820.0),
                tick(EQUITY, 790.0),
                tick(EQUITY, 805.0),
                NEXT_DAY,
                tick(EQUITY, 810.0),
                place(EQUITY, "SELL", 10, 812.0),
                tick(EQUITY, 830.0),
            ],
        ),
    ]


def resting_orders() -> list[dict[str, Any]]:
    return [
        record(
            "limit orders rest until the price crosses",
            [
                place(EQUITY, "BUY", 10, 790.0, order_type="LIMIT"),
                tick(EQUITY, 795.0),
                tick(EQUITY, 789.5),
                place(EQUITY, "SELL", 10, 812.0, order_type="LIMIT"),
                fills({"NSE:SBIN": 811.95}),
                fills({"SBIN": 812.4}),
                tick(EQUITY, 811.0),
            ],
        ),
        record(
            "stop limit orders trigger, then fill at the limit",
            [
                place(EQUITY, "BUY", 4, 805.0, order_type="SL", trigger_price=804.0),
                tick(EQUITY, 803.0),
                tick(EQUITY, 806.0),
                tick(EQUITY, 804.5),
                place(EQUITY, "SELL", 4, 795.0, order_type="SL", trigger_price=796.0),
                tick(EQUITY, 795.5),
                tick(EQUITY, 794.0),
                tick(EQUITY, 795.2),
            ],
            rust={5: [2]},
            register=STOP_REGISTER,
        ),
        record(
            "stop market orders fill at the live price",
            [
                place(EQUITY, "BUY", 6, 0.0, order_type="SL-M", trigger_price=810.0),
                tick(EQUITY, 809.0),
                tick(EQUITY, 811.35),
                place(EQUITY, "SELL", 6, 0.0, order_type="SLM", trigger_price=790.0),
                tick(EQUITY, 790.05),
                tick(EQUITY, 788.6),
            ],
        ),
        record(
            "stop market buy refused at fill for capital",
            [
                place(EQUITY, "BUY", 10, 0.0, order_type="SL-M", trigger_price=900.0),
                place(EQUITY, "BUY", 1, 990.0),
                tick(EQUITY, 1000.0),
                tick(EQUITY, 1001.0),
            ],
            {"starting_capital": 10_000.0},
        ),
        record(
            "stop market buys fill in order until capital runs out",
            [
                place(EQUITY, "BUY", 10, 0.0, order_type="SL-M", trigger_price=100.0),
                place(EQUITY, "BUY", 10, 0.0, order_type="SL-M", trigger_price=100.0),
                tick(EQUITY, 130.0),
            ],
            {"starting_capital": 2_500.0},
        ),
        record(
            "cancels",
            [
                place(EQUITY, "BUY", 10, 790.0, order_type="LIMIT"),
                place(EQUITY_2, "BUY", 5, 1500.0, order_type="LIMIT"),
                place(EQUITY, "BUY", 2, 800.0),
                cancel(1),
                cancel(1),
                cancel(3),
                cancel(99),
                place(EQUITY, "SELL", 2, 850.0, order_type="LIMIT"),
                CANCEL_ALL,
                CANCEL_ALL,
            ],
        ),
        record(
            "modify a resting order",
            [
                place(EQUITY, "BUY", 10, 790.0, order_type="LIMIT"),
                modify(1, quantity=12),
                modify(1, price=785.5),
                modify(1, order_type="SL", trigger_price=790.0),
                tick(EQUITY, 784.5),
                tick(EQUITY, 791.0),
                modify(1, price=786.5),
                tick(EQUITY, 786.0),
                modify(1, order_type="MARKET"),
                modify(1, quantity=0),
                modify(1, quantity=100_000),
                modify(1, order_type="SL-M", trigger_price=0.0),
                modify(1, price=0.0),
                modify(1, order_type="LIMIT", price=1.0e9),
                modify(2),
                place(EQUITY, "BUY", 5, 800.0),
                place(EQUITY, "SELL", 3, 820.0, order_type="LIMIT"),
                modify(3, quantity=5),
                modify(3, quantity=6),
                modify(3, order_type="SLM", trigger_price=805.0),
                tick(EQUITY, 790.0),
                modify(3, quantity=2),
                modify(1, order_type="SL-M", trigger_price=780.0),
                tick(EQUITY, 781.0),
            ],
            {"starting_capital": 50_000.0},
        ),
        record(
            "options rest as limits at the live price",
            [
                place(CALL, "BUY", 75, 120.0),
                place(CALL, "BUY", 75, 120.0, order_type="LIMIT"),
                tick(CALL, 121.0),
                tick(CALL, 119.95),
                place(CALL, "BUY", 75, 0.0, order_type="SL-M", trigger_price=130.0),
                place(PUT, "BUY", 75, 98.4, order_type="LIMIT", fill_price=98.35, price_source="ltp"),
                place(CALL, "SELL", 75, 140.0, order_type="SL", trigger_price=145.0),
                place(CALL, "SELL", 75, 125.0, order_type="LIMIT"),
                tick(CALL, 126.15),
                tick(PUT, 101.2),
            ],
        ),
    ]


def closing_and_money() -> list[dict[str, Any]]:
    return [
        record(
            "square off everything",
            [
                place(EQUITY, "BUY", 10, 800.0),
                place(FUTURE, "BUY", 75, 24100.0, product="NRML"),
                seed(EQUITY_2, "CNC", -4, 1500.0),
                place(EQUITY, "BUY", 5, 780.0, order_type="LIMIT"),
                square_off({"NSE:SBIN": 805.0}),
                square_off({"NSE:SBIN": 805.0, "NFO:NIFTY26DECFUT": 24150.5, "INFY": 1490.0}),
                square_off({}),
            ],
            {"futures_leverage": 2},
        ),
        record(
            "expired options settle at intrinsic value",
            [
                place(EXPIRED_CALL, "BUY", 75, 150.0, order_type="LIMIT", fill_price=150.0),
                place(EXPIRED_PUT, "BUY", 75, 60.0, order_type="LIMIT", fill_price=60.0),
                place(EXPIRED_BANK, "BUY", 30, 200.0, order_type="LIMIT", fill_price=200.0),
                place(CALL, "BUY", 75, 120.0, order_type="LIMIT", fill_price=120.0),
                place(EXPIRED_CALL, "SELL", 75, 400.0, order_type="LIMIT"),
                settle({"NIFTY": 24080.35}, "2026-12-22"),
                settle({"NIFTY": 24080.35}, "2026-12-23"),
                settle({"NIFTY": -1.0}, "2026-12-23"),
            ],
            rust={6: {"needs_price": ["BANKNIFTY"]}},
            register=EXPIRY_REGISTER,
        ),
        record(
            "capital adjustments",
            [
                place(EQUITY, "BUY", 100, 800.0),
                adjust(25_000.5),
                adjust(-2_000_000.0),
                adjust(-1_000_000.0),
                adjust(-944_000.0),
            ],
        ),
        record(
            "leverage policy changes",
            [
                place(FUTURE, "BUY", 75, 24000.0, product="NRML"),
                configure(futures_leverage=4),
                place(FUTURE, "BUY", 75, 24000.0, product="NRML"),
                configure(starting_capital=100_000.0),
                configure(starting_capital=600_000.0, futures_leverage=1),
                configure(starting_capital=2_000_000.0, futures_leverage=1),
                configure(squareoff_time=hm(14, 50), fno_squareoff_time=hm(14, 55), mcx_squareoff_time=hm(23, 0)),
                configure(equity_leverage=0),
                configure(starting_capital=-5.0),
            ],
        ),
        record(
            "orders the engine refuses before the book",
            [
                place(("", "NSE"), "BUY", 1, 800.0),
                place(("SBIN", ""), "BUY", 1, 800.0),
                place(EQUITY, "BUY", 0, 800.0),
                place(EQUITY, "BUY", -3, 800.0),
                place(EQUITY, "BUY", 1, 0.0),
                place(EQUITY, "BUY", 1, 0.0, order_type="LIMIT"),
                place(EQUITY, "BUY", 1, 800.0, order_type="SL", trigger_price=0.0),
                place(EQUITY, "BUY", 1, 0.0, order_type="SL-M", trigger_price=0.0),
                place(("FOO", "NFO"), "BUY", 1, 800.0, order_type="LIMIT"),
                place(EQUITY, "BUY", 1, 700.0, order_type="SL", trigger_price=800.0),
                place(CALL, "BUY", 75, 0.0, order_type="SL-M", trigger_price=100.0),
                place((" sbin ", " nse "), "BUY", 1, 800.0, product=" cnc ", strategy="  momentum "),
            ],
        ),
        record(
            "exact margin at the edge of capital",
            [place(EQUITY, "BUY", 3, 0.1)],
            {"starting_capital": 0.3},
            rust={0: {"status": "COMPLETE"}},
        ),
        record(
            "stop market buy refused at fill at the edge of capital",
            [
                place(EQUITY, "BUY", 3, 0.0, order_type="SL-M", trigger_price=0.05),
                tick(EQUITY, 0.1),
            ],
            {"starting_capital": 0.3},
            rust={1: [1]},
        ),
    ]


def main() -> None:
    logging.disable(logging.CRITICAL)
    data = fills_and_positions() + resting_orders() + closing_and_money()
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(data, ensure_ascii=False, indent=1, allow_nan=False)
    (OUT / "sequences.json").write_text(text + "\n", encoding="utf-8")
    steps = sum(len(sequence["steps"]) for sequence in data)
    print(f"wrote sequences.json: {len(data)} sequences, {steps} steps")


if __name__ == "__main__":
    main()
