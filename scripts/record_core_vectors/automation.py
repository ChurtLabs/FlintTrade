"""Record golden vectors for flinttrade-automation (the cron manager and the post-market report).

``flinttrade_automation`` (``crates/automation``) holds what
``flinttrade_automation.cron_manager`` and ``flinttrade_automation.post_market``
decided in Python: the built-in job table, which trigger fields go to the IST
cron trigger, whether a job may run and what its run does to the job's
counters and history, how the post-market job reads a stored trade row, the
report's figures and the notification texts. This script runs today's Python
on made-up inputs, broken ones included, and writes
``crates/automation/tests/vectors/automation.json``:

    default_jobs   ``DEFAULT_JOBS``: description, trigger type and arguments
    cron_fields    ``_ist_cron_fields`` on trigger arguments
    run            ``CronManager._run_job`` on a job with given counters,
                   history length, ``max_history``, status and outcome, with
                   the monotonic clock patched to give the duration
    trade_row      the post-market job's reading of one stored trade row
                   (the ``TradeEntry`` fields, or the exception it logged)
    report         ``build_report``: counts, totals, best and worst trade
                   (by index), the strategy breakdown, ``to_dict`` and the
                   Telegram text
    message        ``format_report_telegram`` on reports built by hand
    win_rate       ``StrategyPerformance.win_rate`` and ``DailyReport.win_rate``
    health         the health-check failure text, run through the real job
                   with the clock and the broker call patched
    square_off     the square-off warning text, run through the real job

Inputs are ``flinttrade_native.tagged`` JSON, so ``nan``, ``inf`` and an int
past 64 bits cross as what they were. Each case keeps the Python answer under
``python``. Run with ``--annotate`` after the Rust port is built to add the
Rust answer under ``rust``, with its Known-failures register row, wherever it
differs.

The cron manager and the post-market report now call the Rust port, so the
recording step must be run against the Python bodies it was written for (the
recorder's own commit, before the cut-over)::

    uv run python scripts/record_core_vectors/automation.py
    uv run python scripts/record_core_vectors/automation.py --annotate
"""

from __future__ import annotations

import json
import math
import sys
from datetime import datetime, timedelta, timezone
from decimal import Decimal
from pathlib import Path
from typing import Any
from unittest.mock import MagicMock, patch

from flinttrade_native import tagged

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "automation" / "tests" / "vectors" / "automation.json"
IST = timezone(timedelta(hours=5, minutes=30))
MARKER = "Restored from backup"


def enc(value: Any) -> Any:
    """``value`` as tagged JSON (a parsed node)."""
    return json.loads(tagged.encode(value)[0])


def error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__}


# ---------------------------------------------------------------------------
# The cron manager
# ---------------------------------------------------------------------------


def default_jobs() -> list[dict[str, Any]]:
    from flinttrade_automation import cron_manager

    return [
        {
            "kind": "default_jobs",
            "note": "the built-in job table",
            "input": {},
            "python": enc(
                [
                    [name, job["description"], job["trigger_type"], job["trigger_args"]]
                    for name, job in cron_manager.DEFAULT_JOBS.items()
                ]
            ),
        }
    ]


def cron_fields() -> list[dict[str, Any]]:
    from flinttrade_automation import cron_manager

    kolkata = "Asia/Kolkata"
    args: list[tuple[str, dict[Any, Any]]] = [
        ("an IST weekday job", {"hour": 9, "minute": 20, "day_of_week": "mon-fri", "timezone": kolkata}),
        ("an IST daily job", {"hour": 0, "minute": 30, "timezone": kolkata}),
        (
            "every cron field",
            dict.fromkeys(("year", "month", "day", "week", "day_of_week", "hour", "minute", "second"), 1)
            | {"timezone": kolkata},
        ),
        ("only the zone", {"timezone": kolkata}),
        ("zone first", {"timezone": kolkata, "minute": "*/5", "hour": "10-14"}),
        ("no zone", {"hour": 9, "minute": 20}),
        ("UTC", {"hour": 9, "minute": 20, "timezone": "UTC"}),
        ("zone in another case", {"hour": 9, "timezone": "asia/kolkata"}),
        ("a zone object", {"hour": 9, "timezone": timezone(timedelta(hours=5, minutes=30))}),
        ("no zone value", {"hour": 9, "timezone": None}),
        ("jitter", {"hour": 9, "minute": 20, "jitter": 30, "timezone": kolkata}),
        ("a start date", {"hour": 9, "start_date": "2026-01-01", "timezone": kolkata}),
        ("an end date", {"hour": 9, "end_date": "2026-12-31", "timezone": kolkata}),
        ("a key in capitals", {"HOUR": 9, "timezone": kolkata}),
        ("a key that is not text", {1: 9, "timezone": kolkata}),
        ("a None value", {"hour": None, "minute": None, "timezone": kolkata}),
        ("interval arguments", {"minutes": 5, "timezone": kolkata}),
        ("empty", {}),
    ]
    cases = []
    for note, trigger_args in args:
        try:
            answer: Any = cron_manager._ist_cron_fields(dict(trigger_args))
            out = {"fields": None if answer is None else enc(answer)}
        except Exception as exc:  # pragma: no cover - none expected
            out = error(exc)
        cases.append({"kind": "cron_fields", "note": note, "input": {"trigger_args": enc(trigger_args)}, "python": out})
    return cases


def run_cases() -> list[dict[str, Any]]:
    from flinttrade_automation import cron_manager
    from flinttrade_automation.cron_manager import CronManager, JobHistory, JobStatus

    statuses: list[tuple[str, Any]] = [
        ("ACTIVE", "ACTIVE"),
        ("the ACTIVE enum", JobStatus.ACTIVE),
        ("PAUSED", "PAUSED"),
        ("DISABLED", JobStatus.DISABLED),
        ("lower case", "active"),
        ("padded", " ACTIVE"),
        ("empty", ""),
    ]
    shapes = [
        # (run_count, error_count, history_len, max_history, success, start, end, handler)
        (0, 0, 0, 50, True, 100.0, 100.25, True),
        (7, 2, 3, 50, False, 100.0, 101.0, True),
        (49, 0, 49, 50, True, 5.0, 5.0004, True),
        (50, 1, 50, 50, True, 5.0, 5.0005, True),
        (50, 1, 50, 50, False, 5.0, 5.0015, True),
        (3, 0, 5, 3, True, 0.0, 2.0006, True),
        (3, 0, 2, 3, True, 0.0, 0.1 + 0.2, True),
        (3, 0, 4, 0, True, 1000.0, 1000.1235, True),
        (3, 0, 4, 1, False, 1000.0, 1001.9999, True),
        (3, 0, 6, -2, True, 1.5, 3.0, True),
        (3, 0, 2, -5, True, 1.5, 3.0, True),
        (0, 0, 0, 50, True, 1.0, 1.0, False),
        (2**40, 2**33, 10, 50, False, 0.0, 12345.6789, True),
        (0, 0, 0, 50, True, 7.0, 6.9995, True),
    ]
    cases = []
    for status_note, status in statuses:
        for run_count, error_count, history_len, max_history, success, start, end, has_handler in shapes:
            if status_note != "ACTIVE" and (run_count, history_len, max_history) != (7, 3, 50):
                continue
            cron = CronManager()

            def handler(ok: bool = success) -> None:
                if not ok:
                    raise RuntimeError("job failed")

            cron.register("job", handler=handler if has_handler else None, trigger_type="cron", trigger_args={})
            job = cron._jobs["job"]
            job.status = status
            job.run_count = run_count
            job.error_count = error_count
            job.max_history = max_history
            job.history = [JobHistory(job_name=f"h{i}", started_at=str(i)) for i in range(history_len)]
            clock = iter([start, end])
            with patch.object(cron_manager.time, "monotonic", lambda clock=clock: next(clock)):
                cron._run_job("job")
            ran = job.run_count != run_count
            kept = [int(h.started_at) for h in job.history if h.job_name.startswith("h")]
            new = [h for h in job.history if not h.job_name.startswith("h")]
            cases.append(
                {
                    "kind": "run",
                    "note": f"{status_note}, {'succeeds' if success else 'fails'}, {history_len} of {max_history} kept"
                    + ("" if has_handler else ", no handler"),
                    "input": {
                        "status": enc(status if isinstance(status, str) and type(status) is str else str(status)),
                        "status_is_enum": type(status) is not str,
                        "has_handler": has_handler,
                        "run_count": run_count,
                        "error_count": error_count,
                        "history_len": history_len,
                        "max_history": max_history,
                        "success": success,
                        "duration": enc(end - start),
                    },
                    "python": {
                        "ran": ran,
                        "run_count": job.run_count,
                        "error_count": job.error_count,
                        "last_success": job.last_success,
                        "kept_from": kept[0] if kept else history_len,
                        "kept": len(kept),
                        "entry": None
                        if not new
                        else {
                            "success": new[0].success,
                            "duration_seconds": enc(new[0].duration_seconds),
                            "error": new[0].error,
                        },
                    },
                }
            )
    return cases


class _Capture:
    """Stands in for ``PostMarketAnalysis`` and keeps the trades it was given."""

    trades: list[Any] = []

    def __init__(self, **_kwargs: Any) -> None:
        pass

    def run(self, trades: list[Any], report_date: str = "", account: str = "") -> Any:
        _Capture.trades = trades
        report = MagicMock()
        report.report_date = report_date
        report.total_trades = len(trades)
        report.net_pnl = 0.0
        return report


class _Big(int):
    pass


def trade_rows() -> list[tuple[str, Any]]:
    big = 2**70
    return [
        (
            "a stored row",
            {
                "symbol": "RELIANCE",
                "exchange": "NSE",
                "action": "BUY",
                "quantity": 10,
                "entry_price": 2900.0,
                "exit_price": 2950.0,
                "pnl": 500.0,
                "strategy": "momentum",
            },
        ),
        ("an empty row", {}),
        (
            "None everywhere",
            dict.fromkeys(("symbol", "exchange", "action", "quantity", "entry_price", "exit_price", "pnl", "strategy")),
        ),
        (
            "falsy values",
            {
                "symbol": "",
                "exchange": 0,
                "action": False,
                "quantity": 0,
                "entry_price": 0.0,
                "exit_price": -0.0,
                "pnl": 0,
                "strategy": [],
            },
        ),
        (
            "numbers as text",
            {"symbol": "TCS", "quantity": "5", "entry_price": "4100.5", "exit_price": " 4120 ", "pnl": "1e2"},
        ),
        ("float quantity", {"symbol": "INFY", "quantity": 2.9, "pnl": -12.25}),
        ("negative float quantity", {"symbol": "INFY", "quantity": -2.9, "pnl": 1}),
        ("int prices", {"symbol": "SBIN", "quantity": 3, "entry_price": 800, "exit_price": 810, "pnl": 30}),
        ("bool numbers", {"symbol": "X", "quantity": True, "entry_price": True, "pnl": True}),
        ("big quantity", {"symbol": "X", "quantity": big, "pnl": big}),
        (
            "non-finite prices",
            {"symbol": "X", "quantity": 1, "entry_price": math.inf, "exit_price": -math.inf, "pnl": math.nan},
        ),
        ("a numeric symbol", {"symbol": 12345, "exchange": 1.5, "action": True, "strategy": 7}),
        ("a list symbol", {"symbol": ["A", 1], "strategy": {"k": None}}),
        ("text quantity with underscores", {"symbol": "X", "quantity": "1_000"}),
        ("text quantity with a point", {"symbol": "X", "quantity": "2.5"}),
        ("text price not a number", {"symbol": "X", "entry_price": "abc"}),
        ("text pnl nan", {"symbol": "X", "pnl": "nan"}),
        ("text pnl infinity", {"symbol": "X", "pnl": "-Infinity"}),
        ("nan quantity", {"symbol": "X", "quantity": math.nan}),
        ("infinite quantity", {"symbol": "X", "quantity": math.inf}),
        ("list quantity", {"symbol": "X", "quantity": [1]}),
        ("dict pnl", {"symbol": "X", "pnl": {"a": 1}}),
        ("Unicode digits", {"symbol": "X", "quantity": "١٢", "pnl": "٣.٥"}),
        ("extra keys", {"symbol": "X", "orderid": "A1", "fees": 20.0, "ts": "2026-03-16T10:30:00"}),
        ("Unicode text", {"symbol": "निफ्टी", "exchange": "NSE", "action": "SELL", "strategy": "ब्रेकआउट"}),
        ("huge int price", {"symbol": "X", "entry_price": 10**400}),
        ("a Decimal P&L", {"symbol": "X", "pnl": Decimal("12.5")}),
        ("a row that is not a dict", ["X", 1]),
    ]


def trade_row_cases() -> list[dict[str, Any]]:
    from flinttrade_automation import cron_manager

    cases = []
    for note, row in trade_rows():
        storage = MagicMock()
        storage.get_trades_by_date = MagicMock(return_value=[row])
        logged: list[Any] = []
        _Capture.trades = []

        def capture_error(_msg: str, *args: Any, logged: list[Any] = logged) -> None:
            logged.extend(args)

        job = cron_manager.make_post_market_analysis_job(lambda s=storage: (s, None, None))
        with (
            patch.object(cron_manager, "_is_market_holiday", lambda holidays=None: False),
            patch("flinttrade_automation.post_market.PostMarketAnalysis", _Capture),
            patch.object(cron_manager.logger, "error", capture_error),
        ):
            job()
        if logged:
            out: Any = error(logged[0])
        else:
            (trade,) = _Capture.trades
            out = enc(
                {
                    "symbol": trade.symbol,
                    "exchange": trade.exchange,
                    "action": trade.action,
                    "quantity": trade.quantity,
                    "entry_price": trade.entry_price,
                    "exit_price": trade.exit_price,
                    "pnl": trade.pnl,
                    "strategy": trade.strategy,
                }
            )
        cases.append({"kind": "trade_row", "note": note, "input": {"row": enc(row)}, "python": out})
    return cases


def health_cases() -> list[dict[str, Any]]:
    from flinttrade_automation import cron_manager

    cases = []
    for hour, minute, failure in [
        (9, 20, RuntimeError("connection refused")),
        (10, 30, None),
        (0, 0, RuntimeError("")),
        (23, 59, ValueError("timeout after 45s — retry")),
        (9, 5, RuntimeError("line one\nline two")),
        (14, 7, RuntimeError("*bold* _it_ `code`")),
        (11, 11, RuntimeError("ब्रोकर बंद")),
    ]:
        sent: list[str] = []
        bot = MagicMock()
        bot.send_message = sent.append
        at = datetime(2026, 3, 16, hour, minute, 41, 123456, tzinfo=IST)

        class Clock(datetime):
            fixed = at

            @classmethod
            def now(cls, tz: Any = None) -> datetime:  # type: ignore[override]
                return cls.fixed

        def call(_client: Any, _coro: Any, exc: BaseException | None = failure) -> Any:
            _coro.close() if hasattr(_coro, "close") else None
            if exc is not None:
                raise exc
            return {"status": "error"}

        client = MagicMock()
        client.ping = MagicMock(return_value=None)
        job = cron_manager.make_health_check_job(client, None, bot, set())
        with (
            patch.object(cron_manager, "_is_market_holiday", lambda holidays=None: False),
            patch.object(cron_manager, "datetime", Clock),
            patch("flinttrade_core.broker_client.client_call_sync", call),
            patch.object(cron_manager.logger, "error", lambda *a: None),
        ):
            job()
        (text,) = sent
        cases.append(
            {
                "kind": "health",
                "note": f"{hour:02d}:{minute:02d}, {'no response' if failure is None else 'an error'}",
                "input": {"hour": hour, "minute": minute, "error": "" if failure is None else str(failure)},
                "python": {"text": text},
            }
        )
    return cases


def square_off_cases() -> list[dict[str, Any]]:
    from flinttrade_automation import cron_manager

    sent: list[str] = []
    bot = MagicMock()
    bot.send_message = sent.append
    job = cron_manager.make_square_off_warning_job(bot, set())
    with (
        patch.object(cron_manager, "_is_market_holiday", lambda holidays=None: False),
        patch.object(cron_manager.logger, "warning", lambda *a: None),
    ):
        job()
    return [{"kind": "square_off", "note": "the warning", "input": {}, "python": {"text": sent[0]}}]


# ---------------------------------------------------------------------------
# The post-market report
# ---------------------------------------------------------------------------


def _trade_sets() -> list[tuple[str, list[tuple[str, Any, Any]], str]]:
    """``(note, [(symbol, pnl, strategy), ...], llm_analysis)``."""
    return [
        ("no trades", [], ""),
        ("one win", [("NIFTY", 7500.0, "Supertrend")], ""),
        ("one loss", [("BANKNIFTY", -1200.5, "EMA")], ""),
        ("one flat trade", [("SBIN", 0.0, "EMA")], ""),
        (
            "two strategies",
            [
                ("A", 1000.0, "EMA"),
                ("B", -200.0, "RSI"),
                ("C", 500.0, "RSI"),
                ("D", -100.0, "RSI"),
                ("E", 300.0, "EMA"),
            ],
            "",
        ),
        ("no strategy names", [("A", 100.0, ""), ("B", -50.0, None), ("C", 25.0, "")], ""),
        ("a restored fill", [("A", 100.0, MARKER), ("B", -40.0, "EMA"), ("C", 10.0, "EMA")], ""),
        ("only restored fills", [("A", 100.0, MARKER), ("B", -40.0, MARKER)], ""),
        ("restored fill is the best", [("A", 9000.0, MARKER), ("B", 40.0, "EMA")], ""),
        ("marker in another case", [("A", 1.0, "restored from backup"), ("B", 2.0, MARKER + " ")], ""),
        ("float noise", [("A", 0.1, "S"), ("B", 0.2, "S"), ("C", -0.3, "T")], ""),
        ("paise", [("A", 1234.55, "S"), ("B", 2345.45, "S"), ("C", -0.05, "S")], ""),
        ("half rupees", [("A", 2.5, "S"), ("B", 0.5, "T"), ("C", -1.5, "U"), ("D", 3.5, "V")], ""),
        ("lakh and crore", [("RELIANCE", 150000.0, "S"), ("TCS", 12345678.9, "T"), ("INFY", -1500000.0, "U")], ""),
        ("ties for best and worst", [("A", 100.0, "S"), ("B", 100.0, "T"), ("C", -5.0, "S"), ("D", -5.0, "T")], ""),
        ("strategy ties", [("A", 50.0, "S"), ("B", 50.0, "T"), ("C", 50.0, "U")], ""),
        ("negative zero", [("A", -0.0, "S")], ""),
        ("zero and negative zero", [("A", 0.0, "S"), ("B", -0.0, "T")], ""),
        ("int P&L", [("A", 100, "S"), ("B", -40, "S")], ""),
        ("mixed int and float", [("A", 100, "S"), ("B", 0.5, "T")], ""),
        ("a NaN P&L", [("A", 100.0, "S"), ("B", math.nan, "T"), ("C", -5.0, "U")], ""),
        ("NaN first", [("A", math.nan, "S"), ("B", 100.0, "T"), ("C", -5.0, "U")], ""),
        ("infinite P&L", [("A", math.inf, "S"), ("B", -5.0, "T")], ""),
        ("both infinities", [("A", math.inf, "S"), ("B", -math.inf, "S")], ""),
        ("past a decimal", [("A", 1e30, "S"), ("B", 1.0, "S")], ""),
        ("tiny amounts", [("A", 1e-30, "S"), ("B", 5e-324, "S")], ""),
        ("large float", [("A", 1e23, "S")], ""),
        ("many trades", [(f"S{i}", (i * 37 % 23 - 11) * 10.25, f"T{i % 4}") for i in range(40)], ""),
        ("with AI analysis", [("A", 100.0, "S"), ("B", -20.0, "S")], "Good risk management. Cut losers early."),
        ("AI analysis without trades", [], "unused"),
        ("Unicode names", [("निफ्टी", 1500.0, "ब्रेकआउट"), ("बैंक", -300.0, "ब्रेकआउट")], ""),
        ("one win in three", [("A", 10.0, "S"), ("B", -1.0, "S"), ("C", -1.0, "S")], ""),
        ("one win in eight", [("A", 10.0, "S")] + [(f"L{i}", -1.0, "S") for i in range(7)], ""),
        ("a strategy that is not text", [("A", 10.0, 7), ("B", -1.0, "S")], ""),
        ("a Decimal P&L", [("A", Decimal("2.5"), "S")], ""),
    ]


def report_cases() -> list[dict[str, Any]]:
    from flinttrade_automation.post_market import TradeEntry, build_report, format_report_telegram

    cases = []
    for note, rows, llm in _trade_sets():
        trades = [TradeEntry(symbol=s, pnl=p, strategy=k) for s, p, k in rows]
        inputs = {"trades": [{"symbol": s, "pnl": enc(p), "strategy": enc(k)} for s, p, k in rows], "llm_analysis": llm}
        try:
            report = build_report(trades, report_date="2026-03-16")
        except Exception as exc:
            cases.append({"kind": "report", "note": note, "input": inputs, "python": error(exc)})
            continue
        report.llm_analysis = llm

        def index(trade: Any, trades: list[Any] = trades) -> int | None:
            return None if trade is None else next(i for i, t in enumerate(trades) if t is trade)

        out = {
            "report_date": report.report_date,
            "total_trades": report.total_trades,
            "winning_trades": report.winning_trades,
            "losing_trades": report.losing_trades,
            "gross_pnl": enc(report.gross_pnl),
            "net_pnl": enc(report.net_pnl),
            "fees": enc(report.fees),
            "win_rate": enc(report.win_rate),
            "best": index(report.best_trade),
            "worst": index(report.worst_trade),
            "breakdown": [
                {
                    "strategy": enc(s.strategy),
                    "total_trades": s.total_trades,
                    "winning_trades": s.winning_trades,
                    "losing_trades": s.losing_trades,
                    "gross_pnl": enc(s.gross_pnl),
                    "net_pnl": enc(s.net_pnl),
                    "fees": enc(s.fees),
                    "win_rate": enc(s.win_rate),
                }
                for s in report.strategy_breakdown
            ],
            "to_dict": enc(report.to_dict()),
            "text": format_report_telegram(report),
        }
        cases.append(
            {
                "kind": "report",
                "note": note,
                "input": inputs,
                "python": out,
            }
        )
    return cases


def message_cases() -> list[dict[str, Any]]:
    from flinttrade_automation.post_market import DailyReport, StrategyPerformance, TradeEntry, format_report_telegram

    def perf(name: str, net: float, total: int, wins: int) -> StrategyPerformance:
        return StrategyPerformance(
            strategy=name,
            total_trades=total,
            winning_trades=wins,
            losing_trades=total - wins,
            gross_pnl=net,
            net_pnl=net,
        )

    reports: list[tuple[str, DailyReport]] = [
        ("an empty report", DailyReport(report_date="2026-03-16")),
        ("no date", DailyReport()),
        (
            "figures only",
            DailyReport(
                report_date="2026-03-20",
                total_trades=4,
                winning_trades=3,
                losing_trades=1,
                gross_pnl=1234.4,
                net_pnl=1234.5,
            ),
        ),
        (
            "a loss",
            DailyReport(
                report_date="2026-03-20",
                total_trades=2,
                winning_trades=0,
                losing_trades=2,
                gross_pnl=-0.4,
                net_pnl=-0.4,
            ),
        ),
        ("net exactly zero", DailyReport(report_date="2026-03-20", total_trades=1, gross_pnl=0.0, net_pnl=0.0)),
        ("net negative zero", DailyReport(report_date="2026-03-20", total_trades=1, gross_pnl=-0.0, net_pnl=-0.0)),
        (
            "net a little below zero",
            DailyReport(report_date="2026-03-20", total_trades=1, gross_pnl=-0.6, net_pnl=-0.6),
        ),
        (
            "fees taken",
            DailyReport(
                report_date="2026-03-20",
                total_trades=3,
                winning_trades=2,
                losing_trades=1,
                gross_pnl=5000.0,
                fees=200.0,
                net_pnl=4800.0,
            ),
        ),
        (
            "best and worst",
            DailyReport(
                report_date="2026-03-20",
                total_trades=2,
                winning_trades=1,
                losing_trades=1,
                gross_pnl=99.5,
                net_pnl=99.5,
                best_trade=TradeEntry(symbol="NIFTY26MAR22500CE", pnl=150.5),
                worst_trade=TradeEntry(symbol="BANKNIFTY", pnl=-51.0),
            ),
        ),
        (
            "a strategy table",
            DailyReport(
                report_date="2026-03-20",
                total_trades=7,
                winning_trades=4,
                losing_trades=3,
                gross_pnl=2500000.0,
                net_pnl=2500000.0,
                strategy_breakdown=[perf("Breakout", 2600000.0, 4, 3), perf("Fade", -100000.0, 3, 1)],
            ),
        ),
        (
            "a strategy with no trades",
            DailyReport(report_date="2026-03-20", strategy_breakdown=[perf("Idle", 0.0, 0, 0)]),
        ),
        (
            "crore amounts",
            DailyReport(
                report_date="2026-03-20", total_trades=1, winning_trades=1, gross_pnl=123456789.49, net_pnl=-987654321.5
            ),
        ),
        ("a huge amount", DailyReport(report_date="2026-03-20", total_trades=1, gross_pnl=1e23, net_pnl=-1e30)),
        (
            "non-finite amounts",
            DailyReport(report_date="2026-03-20", total_trades=1, gross_pnl=math.inf, net_pnl=math.nan),
        ),
        (
            "negative infinity",
            DailyReport(report_date="2026-03-20", total_trades=1, gross_pnl=-math.inf, net_pnl=-math.inf),
        ),
        (
            "half a rupee",
            DailyReport(
                report_date="2026-03-20", total_trades=8, winning_trades=1, losing_trades=7, gross_pnl=0.5, net_pnl=2.5
            ),
        ),
        (
            "AI analysis",
            DailyReport(
                report_date="2026-03-20",
                total_trades=1,
                winning_trades=1,
                gross_pnl=10.0,
                net_pnl=10.0,
                llm_analysis="Line one.\nLine two.",
            ),
        ),
        (
            "Unicode",
            DailyReport(
                report_date="२०२६-०३-२०",
                total_trades=1,
                winning_trades=1,
                gross_pnl=10.0,
                net_pnl=10.0,
                best_trade=TradeEntry(symbol="निफ्टी", pnl=10.0),
                worst_trade=TradeEntry(symbol="निफ्टी", pnl=10.0),
                strategy_breakdown=[perf("ब्रेकआउट", 10.0, 1, 1)],
            ),
        ),
    ]
    cases = []
    for note, report in reports:

        def trade(t: TradeEntry | None) -> Any:
            return None if t is None else {"symbol": t.symbol, "pnl": enc(t.pnl)}

        cases.append(
            {
                "kind": "message",
                "note": note,
                "input": {
                    "report_date": report.report_date,
                    "total_trades": report.total_trades,
                    "winning_trades": report.winning_trades,
                    "losing_trades": report.losing_trades,
                    "gross_pnl": enc(report.gross_pnl),
                    "net_pnl": enc(report.net_pnl),
                    "best": trade(report.best_trade),
                    "worst": trade(report.worst_trade),
                    "breakdown": [
                        {
                            "strategy": s.strategy,
                            "net_pnl": enc(s.net_pnl),
                            "total_trades": s.total_trades,
                            "winning_trades": s.winning_trades,
                        }
                        for s in report.strategy_breakdown
                    ],
                    "llm_analysis": report.llm_analysis,
                },
                "python": {"text": format_report_telegram(report)},
            }
        )
    return cases


def win_rate_cases() -> list[dict[str, Any]]:
    from flinttrade_automation.post_market import DailyReport, StrategyPerformance

    cases = []
    for winning, total in [
        (0, 0),
        (5, 0),
        (5, 5),
        (0, 4),
        (3, 10),
        (7, 10),
        (1, 3),
        (2, 3),
        (1, 8),
        (1, 7),
        (13, 17),
        (-1, 4),
        (3, -4),
        (10**15, 3 * 10**15),
    ]:
        a = StrategyPerformance(total_trades=total, winning_trades=winning).win_rate
        b = DailyReport(total_trades=total, winning_trades=winning).win_rate
        assert a == b or (math.isnan(a) and math.isnan(b))
        cases.append(
            {
                "kind": "win_rate",
                "note": f"{winning} of {total}",
                "input": {"winning": winning, "total": total},
                "python": enc(a),
            }
        )
    return cases


# ---------------------------------------------------------------------------


def record() -> None:
    cases = (
        default_jobs()
        + cron_fields()
        + run_cases()
        + trade_row_cases()
        + report_cases()
        + message_cases()
        + win_rate_cases()
        + health_cases()
        + square_off_cases()
    )
    counts: dict[str, int] = {}
    for case in cases:
        counts[case["kind"]] = counts.get(case["kind"], 0) + 1
    write({"recorder": "scripts/record_core_vectors/automation.py", "counts": counts, "cases": cases})


def write(doc: dict[str, Any]) -> None:
    OUT.parent.mkdir(parents=True, exist_ok=True)
    text = json.dumps(doc, ensure_ascii=False, indent=1)
    OUT.write_text(text + "\n", encoding="utf-8")
    print(f"wrote {OUT.relative_to(ROOT)}: {sum(doc['counts'].values())} cases {doc['counts']}")


if __name__ == "__main__":
    if "--annotate" in sys.argv[1:]:
        sys.path.insert(0, str(ROOT / "packages" / "core" / "native" / "tests"))
        from test_native_automation import annotate  # type: ignore[import-not-found]

        doc = json.loads(OUT.read_text("utf-8"))
        annotate(doc["cases"])
        write(doc)
    else:
        record()
