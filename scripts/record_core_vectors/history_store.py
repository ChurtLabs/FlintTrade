"""Record golden vectors for the history store's port to Rust.

``flinttrade_core::history`` gains the pure part of five more modules of the
historical-data package (``flinttrade_historical``), and
``flinttrade_store::watchlist`` the download watchlist's SQLite file:

- ``watchlist``: the download watchlist (``watchlist.db``) and its routes'
  reading of a request body and planning of a download;
- ``historify_jobs``: job ids, progress and the time-remaining estimate, the
  disk-space check and its refusal and mid-run abort;
- ``expiry_tracker``: reading and spelling an expiry, and the snapshot rate
  limiter's arithmetic;
- ``master_contract_status``: ``checksum_for_symbols`` and when a sync is
  stale;
- ``cache``: the cache's TTL, freshness and incremental fetch start.

This script runs today's Python on made-up inputs, broken ones included, and
writes ``crates/core/tests/vectors/historical/``::

    store.json            one case a line: kind, note, input and the Python
                          answer (``{"raises": kind, "message": text}`` for
                          what it raised)
    watchlist_routes.json HTTP exchanges with the historify blueprint against
                          a scratch watchlist: each request's raw body, the
                          body as ``request.get_json(silent=True)`` read it
                          (``flinttrade_native.tagged`` JSON) and the answer

Values JSON cannot hold are written as in ``historical.py``: ``{"$v":
"float", "text": "nan"}`` and the like. Clock reads and sleeps are replaced
with fakes; times are IST wall clocks or carry their own offset.

The package now calls the Rust port, so this recorder must be run against the
Python bodies it was written for (the commit before the cut-over)::

    uv run python scripts/record_core_vectors/history_store.py
"""

from __future__ import annotations

import json
import math
import shutil
import tempfile
from collections import namedtuple
from datetime import UTC, date, datetime, timedelta, timezone
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from flinttrade_native import tagged

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "historical"
IST = timezone(timedelta(hours=5, minutes=30))
INT_MIN, INT_END = -(2**63), 2**63
FORBIDDEN = ("9" + "15", "09:" + "15")

CASES: list[dict[str, Any]] = []


# ---------------------------------------------------------------------------
# Encoding
# ---------------------------------------------------------------------------


def enc(value: Any) -> Any:  # noqa: ANN401
    kind = type(value)
    if kind is str:
        try:
            value.encode("utf-8")
        except UnicodeEncodeError:
            return {"$v": "str", "codes": [ord(c) for c in value]}
        return value
    if value is None or kind is bool:
        return value
    if kind is int:
        return value if INT_MIN <= value < INT_END else {"$v": "int", "text": str(value)}
    if kind is float:
        if math.isfinite(value):
            return value
        return {"$v": "float", "text": "nan" if value != value else ("inf" if value > 0 else "-inf")}
    if kind is datetime:
        return {"$v": "datetime", "iso": value.isoformat()}
    if kind is date:
        return {"$v": "date", "iso": value.isoformat()}
    if kind in (list, tuple):
        return [enc(item) for item in value]
    if kind is dict:
        return {str(key): enc(item) for key, item in value.items()}
    raise TypeError(f"cannot record {kind.__name__}")


def raised(exc: BaseException) -> dict[str, Any]:
    return {"raises": type(exc).__name__, "message": str(exc)}


def attempt(call: Any) -> Any:  # noqa: ANN401
    try:
        return enc(call())
    except Exception as exc:  # noqa: BLE001
        return raised(exc)


def case(kind: str, note: str, input_: Any, python: Any) -> None:  # noqa: ANN401
    CASES.append({"kind": kind, "note": note, "input": enc(input_), "python": python})


def write(name: str, rows: list[dict[str, Any]]) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    text = json.dumps(rows, indent=None, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    text = text.replace('},{"kind"', '},\n{"kind"').replace('},{"method"', '},\n{"method"')
    for digits in FORBIDDEN:
        if digits in text:
            raise SystemExit(f"{name}.json holds {digits!r}; change the case")
    (OUT / f"{name}.json").write_text(text + "\n", encoding="utf-8")
    print(f"{name}: {len(rows)} rows")


# ---------------------------------------------------------------------------
# Watchlist store
# ---------------------------------------------------------------------------


def _item(item: Any) -> dict[str, Any]:  # noqa: ANN401
    return {"symbol": item.symbol, "exchange": item.exchange, "interval": item.interval, "enabled": item.enabled}


def _run_ops(path: Path, ops: list[list[Any]]) -> list[Any]:
    from flinttrade_historical.watchlist import DownloadWatchlist

    wl = DownloadWatchlist(path)
    answers: list[Any] = []
    for op, *args in ops:
        if op == "add":
            answers.append(attempt(lambda: _item(wl.add(*args))))  # noqa: B023
        elif op == "remove":
            answers.append(attempt(lambda: wl.remove(*args)))  # noqa: B023
        elif op == "toggle":
            answers.append(attempt(lambda: wl.toggle(*args)))  # noqa: B023
        elif op == "list":
            answers.append(attempt(lambda: [_item(i) for i in wl.list_items()]))  # noqa: B023
        elif op == "enabled":
            answers.append(attempt(lambda: [_item(i) for i in wl.get_enabled()]))  # noqa: B023
        elif op == "reopen":
            wl.close()
            wl = DownloadWatchlist(path)
            answers.append(None)
        elif op == "raw":
            # Write a row the way another program might, past the class.
            import sqlite3

            conn = sqlite3.connect(path)
            conn.execute("INSERT OR REPLACE INTO watchlist VALUES (?, ?, ?, ?)", args)
            conn.commit()
            conn.close()
            answers.append(None)
        else:
            raise ValueError(op)
    wl.close()
    return answers


def record_watchlist_store(scratch: Path) -> None:
    sequences: list[tuple[str, list[list[Any]]]] = [
        ("empty", [["list"], ["enabled"]]),
        (
            "add, list and enabled",
            [["add", "RELIANCE", "NSE", "1d"], ["add", "nifty", "nse_index", "15m"], ["list"], ["enabled"]],
        ),
        ("default interval", [["add", "SBIN", "NSE"], ["list"]]),
        (
            "upsert keeps the row, re-enables and changes the interval",
            [
                ["add", "ITC", "NSE", "1d"],
                ["add", "TCS", "NSE", "5m"],
                ["toggle", "ITC", "NSE", False],
                ["enabled"],
                ["add", "itc", "nse", "5m"],
                ["list"],
                ["enabled"],
            ],
        ),
        (
            "remove and toggle any case",
            [
                ["add", "HDFC", "NSE"],
                ["add", "WIPRO", "BSE", "1h"],
                ["remove", "hdfc", "nse"],
                ["toggle", "wipro", "bse", False],
                ["list"],
                ["toggle", "WIPRO", "BSE", True],
                ["enabled"],
            ],
        ),
        (
            "missing rows",
            [["remove", "NONE", "NSE"], ["toggle", "NONE", "NSE", False], ["list"]],
        ),
        (
            "same symbol on two exchanges",
            [["add", "RELIANCE", "NSE"], ["add", "RELIANCE", "BSE", "1w"], ["remove", "RELIANCE", "NSE"], ["list"]],
        ),
        ("reopen keeps rows", [["add", "BAJFINANCE", "NSE", "30m"], ["reopen"], ["list"]]),
        (
            "Unicode case",
            [
                ["add", "straße", "nse"],
                ["add", "ﬁnance", "ǆ"],
                ["add", "ıiİ", "nfo"],
                ["add", "ﬃ", "ŉ"],
                ["list"],
                ["remove", "STRASSE", "NSE"],
                ["list"],
            ],
        ),
        (
            "text kept as given",
            [
                ["add", " spaced ", "\tnse\n", " 1d "],
                ["add", "", "", ""],
                ["add", "x", "y", "unknown"],
                ["list"],
                ["remove", " SPACED ", "\tNSE\n"],
                ["enabled"],
            ],
        ),
        (
            "toggle takes truth",
            [
                ["add", "A", "NSE"],
                ["add", "B", "NSE"],
                ["add", "C", "NSE"],
                ["toggle", "A", "NSE", 0],
                ["toggle", "B", "NSE", ""],
                ["toggle", "C", "NSE", "no"],
                ["list"],
                ["enabled"],
            ],
        ),
        (
            "interval values that are not text",
            [
                ["add", "A", "NSE", 5],
                ["add", "B", "NSE", 2.5],
                ["add", "C", "NSE", None],
                ["add", "D", "NSE", True],
                ["list"],
            ],
        ),
        (
            "symbol and exchange that are not text",
            [["add", 5, "NSE"], ["add", "A", None], ["remove", 3.5, "NSE"], ["toggle", "A", 1.5, True], ["list"]],
        ),
        (
            "rows written past the class",
            [
                ["raw", "X", "NSE", "1d", 0],
                ["raw", "Y", "NSE", "1d", 2],
                ["raw", "Z", "NSE", "1d", "0"],
                ["raw", "W", "NSE", 15, 1],
                ["raw", "V", "NSE", "1d", ""],
                ["raw", "U", "NSE", "1d", 0.0],
                ["raw", "T", "NSE", "1d", "1"],
                ["list"],
                ["enabled"],
            ],
        ),
        (
            "unpaired surrogate",
            [["add", "A\ud800", "NSE"], ["add", "A", "NSE", "\udfff"], ["list"]],
        ),
    ]
    for i, (note, ops) in enumerate(sequences):
        path = scratch / f"watchlist-{i}" / "nested" / "watchlist.db"
        answers = _run_ops(path, ops)
        case("watchlist_ops", note, ops, answers)


# ---------------------------------------------------------------------------
# Watchlist routes
# ---------------------------------------------------------------------------

ROUTES: list[dict[str, Any]] = []


def record_watchlist_routes(scratch: Path) -> None:
    from flask import Flask, json as flask_json

    from flinttrade_historical import watchlist_routes as wr
    from flinttrade_historical.historify_jobs import DownloadJob
    from flinttrade_historical.watchlist import DownloadWatchlist

    app = Flask("history-store-vectors")
    app.testing = True
    app.register_blueprint(wr.historify_bp)
    client = app.test_client()
    wl = DownloadWatchlist(scratch / "routes" / "watchlist.db")
    wr.init_watchlist_routes(wl)

    started: list[dict[str, Any]] = []
    answer_job = {"status": "queued", "error": None}

    class StubManager:
        def start(self, *, total: int, runner: Any, storage_path: str) -> DownloadJob:  # noqa: ANN401
            cells = dict(zip(runner.__code__.co_freevars, (c.cell_contents for c in runner.__closure__ or ())))
            started.append({"total": total, "symbols": cells["symbols"], "intervals": cells["intervals"]})
            return DownloadJob(
                job_id="job-1",
                status=answer_job["status"],
                total=total,
                error=answer_job["error"],
                message="stub",
            )

        def get(self, job_id: str) -> Any:  # noqa: ANN401
            if job_id == "job-1":
                return DownloadJob(job_id="job-1", status="running", total=4, completed=1, started_at=10.0)
            return None

        def list_jobs(self) -> list[DownloadJob]:
            return [DownloadJob(job_id="job-1", status="done", total=3, completed=3)]

    def parsed_body(raw: str | None) -> Any:  # noqa: ANN401
        if raw is None:
            return None
        try:
            return flask_json.loads(raw)
        except ValueError:
            return None

    def call(
        method: str, path: str, raw: str | None = None, note: str = "", *, ctype: str = "application/json"
    ) -> None:
        started.clear()
        body = parsed_body(raw) if ctype == "application/json" else None
        row: dict[str, Any] = {
            "method": method,
            "path": path,
            "note": note,
            "raw": raw,
            "content_type": ctype,
            "body": tagged.encode(body)[0],
        }
        try:
            kwargs: dict[str, Any] = {}
            if raw is not None:
                kwargs = {"data": raw, "content_type": ctype}
            response = client.open(path, method=method, **kwargs)
            row["status"] = response.status_code
            row["answer"] = response.get_data(as_text=True)
        except Exception as exc:  # noqa: BLE001
            row["raises"] = type(exc).__name__
            row["message"] = str(exc)
        if started:
            row["started"] = enc(started[0])
        ROUTES.append(row)

    W = "/v1/historify/watchlist"
    call("GET", W, note="empty")
    bodies_post = [
        ('{"symbol": "reliance", "exchange": "nse", "interval": "15m"}', "add"),
        ('{"symbol": "  sbin ", "exchange": " nse\\t"}', "stripped, default interval"),
        ('{"symbol": "INFY", "exchange": "NSE", "interval": "  "}', "blank interval kept"),
        ('{"symbol": "", "exchange": "NSE"}', "empty symbol"),
        ('{"symbol": "   ", "exchange": "NSE"}', "blank symbol"),
        ('{"symbol": "TCS"}', "no exchange"),
        ('{"symbol": "TCS", "exchange": ""}', "empty exchange"),
        ("{}", "empty object"),
        ("[]", "empty list"),
        ("null", "null"),
        ("0", "zero"),
        ('""', "empty text"),
        ("false", "false"),
        ("not json", "invalid JSON"),
        ('[{"symbol": "A"}]', "a list"),
        ('"TCS"', "text"),
        ("12", "number"),
        ("true", "true"),
        ("NaN", "NaN"),
        ('{"symbol": 5, "exchange": "NSE"}', "symbol a number"),
        ('{"symbol": null, "exchange": "NSE"}', "symbol null"),
        ('{"symbol": "A", "exchange": ["NSE"]}', "exchange a list"),
        ('{"symbol": "A", "exchange": "NSE", "interval": 5}', "interval a number"),
        ('{"symbol": "", "exchange": "NSE", "interval": {}}', "interval an object before the symbol check"),
        ('{"symbol": "A", "exchange": true}', "exchange true"),
        ('{"symbol": "A", "exchange": "NSE", "interval": null}', "interval null"),
        ('{"symbol": "A", "exchange": "NSE", "interval": 1.5}', "interval a float"),
        ('{"symbol": "ﬁx", "exchange": "nse", "interval": "1d"}', "ligature"),
        ('{"symbol": "\\u2003pad\\u2003", "exchange": "\\u0085nse\\u001f"}', "Unicode spaces"),
        ('{"symbol": "dup", "symbol": "dup2", "exchange": "nse"}', "duplicate key"),
        ('{"symbol": "A", "exchange": "NSE", "extra": [1, 2]}', "extra keys"),
        ('{"symbol": "A", "exchange": "NSE", "interval": "1d", "$py": 1}', "a key spelt $py"),
    ]
    for raw, note in bodies_post:
        call("POST", W, raw, note)
    call("POST", W, None, "no body")
    call("POST", W, '{"symbol": "A", "exchange": "NSE"}', "form content type", ctype="text/plain")
    call("GET", W, note="after adds")
    bodies_delete = [
        ('{"symbol": "reliance", "exchange": "nse"}', "remove"),
        ('{"symbol": "NOPE", "exchange": "NSE"}', "missing row"),
        ('{"symbol": "A"}', "no exchange"),
        ('{"exchange": "NSE"}', "no symbol"),
        ("[]", "empty list"),
        ("[1]", "a list"),
        ('{"symbol": 1, "exchange": "NSE"}', "symbol a number"),
        ('{"symbol": "A", "exchange": "NSE", "interval": 5}', "interval ignored"),
        ("bad", "invalid JSON"),
    ]
    for raw, note in bodies_delete:
        call("DELETE", W, raw, note)
    call("GET", W, note="after removes")

    with patch.object(wr, "_get_job_manager", lambda: StubManager()):
        D = "/v1/historify/download"
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "plan")
        call("POST", D, '{"start_date": "bad"}', "bad date")
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-30"}', "no such day")
        answer_job.update(status="refused", error=None)
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "refused")
        answer_job.update(status="refused", error="historical_owner_retired")
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "retired")
        answer_job.update(status="error", error="historical_owner_retired")
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "retired error")
        answer_job.update(status="queued", error="other")
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "queued with an error")
        answer_job.update(status="queued", error=None)
        call("GET", D + "/status?job_id=job-1", note="known job")
        call("GET", D + "/status?job_id=%20job-1%20", note="job id stripped")
        call("GET", D + "/status?job_id=job-9", note="unknown job")
        call("GET", D + "/status", note="all jobs")
        call("GET", D + "/status?job_id=%20", note="blank job id lists all")
        # The plan over many items.
        for sym, exch, interval in [
            ("ZETA", "NSE", "1d"),
            ("alpha", "BSE", "5m"),
            ("ALPHA", "NSE", "1d"),
            ("Ärzte", "NSE", "1h"),
            ("beta", "NSE", "15m"),
        ]:
            wl.add(sym, exch, interval)
        wl.toggle("BETA", "NSE", False)
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "plan over many")
        for item in wl.list_items():
            wl.remove(item.symbol, item.exchange)
        call("POST", D, '{"start_date": "2026-01-05", "end_date": "2026-02-05"}', "nothing enabled")
    wl.close()
    wr.init_watchlist_routes(None)  # type: ignore[arg-type]

    # The download plan over enabled items.
    plans = [
        [("A", "NSE", "1d")],
        [("A", "NSE", "1d"), ("A", "NSE", "5m")],
        [("B", "NSE", "1d"), ("A", "NSE", "1d"), ("a", "NSE", "1d")],
        [("Z", "BSE", "1h"), ("Z", "NSE", "1h"), ("Y", "NSE", "15m"), ("X", "MCX", "1d")],
        [("é", "N", "1d"), ("e", "N", "1d"), ("E", "N", "1d"), ("~", "N", "1d"), ("", "", "")],
        [
            ("ZETA", "NSE", "1d"),
            ("ALPHA", "BSE", "5m"),
            ("ALPHA", "NSE", "1d"),
            ("ÄRZTE", "NSE", "1h"),
            ("SBIN", "NSE", ""),
            ("😀", "NSE", "1w"),
            ("Z", "NSE", "😀"),
        ],
    ]
    from flinttrade_historical.watchlist import WatchlistItem

    for items in plans:
        enabled = [WatchlistItem(symbol=s, exchange=e, interval=i) for s, e, i in items]
        started.clear()

        class OneList:
            def get_enabled(self) -> list[WatchlistItem]:
                return enabled  # noqa: B023

        with (
            patch.object(wr, "_get_watchlist", lambda: OneList()),
            patch.object(wr, "_get_job_manager", lambda: StubManager()),
        ):  # noqa: B023
            wr.start_watchlist_download(date(2026, 1, 5), date(2026, 2, 5))
        st = started[0]
        case(
            "download_plan",
            "made up",
            {"items": [list(t) for t in items]},
            {"total": st["total"], "symbols": [list(s) for s in st["symbols"]], "intervals": st["intervals"]},
        )


# ---------------------------------------------------------------------------
# Download jobs
# ---------------------------------------------------------------------------


def record_jobs() -> None:
    from flinttrade_historical import historify_jobs as hj

    for completed, total in [
        (0, 0),
        (0, 10),
        (1, 3),
        (2, 3),
        (3, 3),
        (5, 3),
        (1, 7),
        (2, 7),
        (1, 6),
        (1, 8),
        (1, 16),
        (3, 16),
        (1, 1000),
        (1, 2000),
        (5, 2000),
        (999, 1000),
        (9999, 10000),
        (-1, 10),
        (-50, 10),
        (10, -1),
        (1, 2**53 + 1),
        (2**53 + 1, 2**53 + 3),
        (2**62, 2**63 - 1),
        (1, 2**63 - 1),
        (2**63 - 2, 2**63 - 1),
        (-(2**63), 2**63 - 1),
        (7, 2**60 + 3),
        (True, 2),
    ]:
        job = hj.DownloadJob(job_id="j", status="running", total=total, completed=completed)
        case("job_progress_pct", "", {"completed": completed, "total": total}, attempt(lambda: job.progress_pct))  # noqa: B023

    for counter in [0, 1, 9, 41, 2**31]:
        mgr = hj.HistorifyJobManager()
        mgr._counter = counter  # noqa: SLF001
        case("job_next_id", "", {"counter": counter}, attempt(mgr._next_id))  # noqa: SLF001

    # Progress ticks: the job's fields after _record_progress, and whether the
    # disk was checked and the run aborted.
    ticks: list[tuple[str, dict[str, Any]]] = [
        ("first tick", {"started_at": 100.0, "now": 110.0, "completed": 2, "total": 10}),
        ("done", {"started_at": 100.0, "now": 110.0, "completed": 10, "total": 10}),
        ("past the total", {"started_at": 100.0, "now": 110.0, "completed": 12, "total": 10}),
        ("no time passed", {"started_at": 100.0, "now": 100.0, "completed": 2, "total": 10}),
        ("clock went back", {"started_at": 100.0, "now": 99.0, "completed": 2, "total": 10}),
        ("nothing done", {"started_at": 100.0, "now": 110.0, "completed": 0, "total": 10}),
        ("zero total keeps the job's total", {"started_at": 100.0, "now": 110.0, "completed": 3, "total": 0}),
        ("negative total", {"started_at": 100.0, "now": 110.0, "completed": 3, "total": -4}),
        ("no start", {"started_at": None, "now": 110.0, "completed": 2, "total": 10}),
        ("start at zero", {"started_at": 0.0, "now": 110.0, "completed": 2, "total": 10}),
        ("third", {"started_at": 0.5, "now": 3.5, "completed": 1, "total": 3}),
        ("rounding", {"started_at": 1000.0, "now": 1000.07, "completed": 3, "total": 1000}),
        ("tie", {"started_at": 0.0, "now": 0.5, "completed": 4, "total": 5}),
        ("tiny elapsed", {"started_at": 1.0, "now": 1.0 + 2**-40, "completed": 1, "total": 2}),
        ("huge elapsed", {"started_at": -1e308, "now": 1e308, "completed": 1, "total": 3}),
        ("nan clock", {"started_at": 100.0, "now": float("nan"), "completed": 1, "total": 3}),
        ("inf clock", {"started_at": 100.0, "now": float("inf"), "completed": 1, "total": 3}),
        ("negative completed", {"started_at": 100.0, "now": 110.0, "completed": -2, "total": 10}),
        ("big counts", {"started_at": 0.0, "now": 7.0, "completed": 2**53 + 1, "total": 2**62}),
        ("integer clock", {"started_at": 3, "now": 10, "completed": 2, "total": 9}),
        ("recheck passes", {"started_at": 0.0, "now": 10.0, "completed": 200, "total": 400, "disk": [True, 900.04]}),
        (
            "recheck fails",
            {"started_at": 0.0, "now": 10.0, "completed": 4, "total": 10, "recheck_every": 2, "disk": [False, 49.95]},
        ),
        (
            "recheck half",
            {"started_at": 0.0, "now": 10.0, "completed": 6, "total": 10, "recheck_every": 4, "disk": [False, 1.5]},
        ),
        (
            "recheck tie",
            {"started_at": 0.0, "now": 10.0, "completed": 2, "total": 10, "recheck_every": 1, "disk": [False, 2.5]},
        ),
        (
            "recheck unreadable",
            {"started_at": 0.0, "now": 10.0, "completed": 2, "total": 10, "recheck_every": 2, "disk": [True, -1.0]},
        ),
        (
            "recheck off",
            {"started_at": 0.0, "now": 10.0, "completed": 4, "total": 10, "recheck_every": 0, "disk": [False, 1.0]},
        ),
        (
            "recheck negative",
            {"started_at": 0.0, "now": 10.0, "completed": 4, "total": 10, "recheck_every": -2, "disk": [False, 1.0]},
        ),
        (
            "recheck at zero done",
            {"started_at": 0.0, "now": 10.0, "completed": 0, "total": 10, "recheck_every": 1, "disk": [False, 1.0]},
        ),
        (
            "recheck huge free",
            {
                "started_at": 0.0,
                "now": 10.0,
                "completed": 3,
                "total": 10,
                "recheck_every": 3,
                "min": 1e250,
                "disk": [False, 3e250],
            },
        ),
        (
            "recheck nan free",
            {
                "started_at": 0.0,
                "now": 10.0,
                "completed": 3,
                "total": 10,
                "recheck_every": 3,
                "disk": [False, float("nan")],
            },
        ),
        (
            "recheck inf need",
            {
                "started_at": 0.0,
                "now": 10.0,
                "completed": 3,
                "total": 10,
                "recheck_every": 3,
                "min": float("inf"),
                "disk": [False, 5.0],
            },
        ),
        (
            "recheck negative free",
            {"started_at": 0.0, "now": 10.0, "completed": 3, "total": 10, "recheck_every": 3, "disk": [False, -0.4]},
        ),
    ]
    for note, tick in ticks:
        checks: list[str] = []
        disk = tick.get("disk", [True, 1000.0])

        def fake_check(path: str, disk: list[Any] = disk, checks: list[str] = checks) -> tuple[bool, float]:
            checks.append(path)
            return disk[0], disk[1]

        mgr = hj.HistorifyJobManager(
            min_free_disk_mb=tick.get("min", 500.0),
            clock=lambda tick=tick: tick["now"],
            recheck_every=tick.get("recheck_every", 200),
        )
        mgr.check_disk_safety = fake_check  # type: ignore[method-assign]
        mgr._jobs["job-x"] = hj.DownloadJob(  # noqa: SLF001
            job_id="job-x",
            status="running",
            total=7,
            started_at=tick["started_at"],
            eta_seconds=123.4,
            storage_path="/data",
            message="Downloading…",
        )
        failure: Any = None
        try:
            mgr._record_progress("job-x", tick["completed"], tick["total"])  # noqa: SLF001
            aborted = False
        except hj._DiskAbort:  # noqa: SLF001
            aborted = True
        except Exception as exc:  # noqa: BLE001
            aborted = False
            failure = raised(exc)
        job = mgr._jobs["job-x"]  # noqa: SLF001
        case(
            "job_tick",
            note,
            {**tick, "min": tick.get("min", 500.0), "recheck_every": tick.get("recheck_every", 200), "disk": disk},
            {
                "aborted": aborted,
                "raises": failure,
                "checked": bool(checks),
                "job": enc(
                    {
                        "status": job.status,
                        "total": job.total,
                        "completed": job.completed,
                        "eta_seconds": job.eta_seconds,
                        "free_disk_mb": job.free_disk_mb,
                        "message": job.message,
                        "updated_at": job.updated_at,
                    }
                ),
            },
        )

    # Starting a job: refused for disk, refused when closed, or queued.
    starts: list[tuple[str, dict[str, Any]]] = [
        ("refused", {"min": 500.0, "disk": [False, 120.45], "accepting": True}),
        ("refused, rounding", {"min": 500.0, "disk": [False, 499.95], "accepting": True}),
        ("refused, tie", {"min": 0.5, "disk": [False, 0.25], "accepting": True}),
        ("refused, huge need", {"min": 10**15, "disk": [False, 123456.789], "accepting": True}),
        ("refused, int need", {"min": 750, "disk": [False, 3.5], "accepting": True}),
        ("refused, inf need", {"min": float("inf"), "disk": [False, 3.5], "accepting": True}),
        ("refused, nan free", {"min": 500.0, "disk": [False, float("nan")], "accepting": True}),
        ("refused, negative", {"min": 500.0, "disk": [False, -1.0], "accepting": True}),
        ("closed", {"min": 500.0, "disk": [False, 1.0], "accepting": False}),
        ("queued", {"min": 500.0, "disk": [True, 2048.06], "accepting": True}),
        ("queued, unreadable", {"min": 500.0, "disk": [True, -1.0], "accepting": True}),
    ]
    for note, start in starts:

        def check(_path: str, start: dict[str, Any] = start) -> tuple[bool, float]:
            return start["disk"][0], start["disk"][1]

        mgr = hj.HistorifyJobManager(min_free_disk_mb=start["min"], clock=lambda: 42.5)
        mgr.check_disk_safety = check  # type: ignore[method-assign]
        mgr._accepting = start["accepting"]  # noqa: SLF001

        async def runner(_progress: Any) -> None:  # noqa: ANN401
            return None

        class IdleThread:
            """Never runs, so the snapshot is the queued job."""

            def __init__(self, **_kw: Any) -> None:  # noqa: ANN401
                pass

            def start(self) -> None:
                pass

        with patch.object(hj.threading, "Thread", IdleThread):
            job = mgr.start(total=6, runner=runner, storage_path="/data")
        case(
            "job_start",
            note,
            start,
            enc(
                {
                    "status": job.status,
                    "error": job.error,
                    "message": job.message,
                    "free_disk_mb": job.free_disk_mb,
                    "started_at": job.started_at,
                    "storage_path": job.storage_path,
                }
            ),
        )

    # The disk check itself, over shutil.disk_usage's free bytes.
    Usage = namedtuple("Usage", "total used free")
    for free, need in [
        (0, 500.0),
        (524288000, 500.0),
        (524287999, 500.0),
        (1, 0.0),
        (123456789, 100.0),
        (2**53 + 1, 1.0),
        (2**63 - 1, 1.0),
        (3 * 2**60 + 7, 0.0),
        (1048575, 1.0),
        (5, 4.76837158203125e-06),
    ]:
        mgr = hj.HistorifyJobManager(min_free_disk_mb=need)
        with patch.object(hj.shutil, "disk_usage", lambda _p, free=free: Usage(0, 0, free)):
            got = mgr.check_disk_safety("/data")
        case("job_disk", "", {"free_bytes": free, "min": need}, enc(list(got)))

    def broken(_p: str) -> Any:  # noqa: ANN401
        raise OSError("gone")

    mgr = hj.HistorifyJobManager(min_free_disk_mb=500.0)
    with patch.object(hj.shutil, "disk_usage", broken):
        case("job_disk", "unreadable", {"free_bytes": None, "min": 500.0}, enc(list(mgr.check_disk_safety("/x"))))

    # The diagnostic counts, by state.
    for statuses in [[], ["queued", "running", "done", "done", "error", "refused", "aborted", "odd"]]:
        mgr = hj.HistorifyJobManager()
        for i, status in enumerate(statuses):
            mgr._jobs[f"j{i}"] = hj.DownloadJob(job_id=f"j{i}", status=status, total=1)  # noqa: SLF001
        case("job_states", "", {"statuses": statuses}, enc(mgr.diagnostic_observation()["states"]))


# ---------------------------------------------------------------------------
# Expiry tracker
# ---------------------------------------------------------------------------

EXPIRIES = [
    "260326",
    "2026-03-26",
    "26MAR26",
    "26mar26",
    "  26Mar26  ",
    "2026-3-6",
    "2026-03-6",
    "2026-1-15",
    "260230",
    "2026-02-29",
    "2024-02-29",
    "240229",
    "29FEB24",
    "29FEB25",
    "0001-01-01",
    "0000-01-01",
    "9999-12-31",
    "991231",
    "690101",
    "680101",
    "000101",
    "2611",
    "26111",
    "261110",
    "2603261",
    "26031",
    "2603",
    "26 0326",
    "2026-03-26 ",
    "2026-03-26T00:00",
    "20260326",
    "2026-W13-4",
    "1MAR26",
    " 1MAR26",
    "01MAR26",
    "1 MAR26",
    "31APR26",
    "30APR26",
    "3MAR26",
    "32MAR26",
    "26SEPT26",
    "26ſep26",
    "26ſEP26",
    "SEP",
    "",
    "   ",
    "　260326　",
    "\u0085260326\x1c",
    "२६०३२६",
    "２０２６-０３-２６",
    "2026-03-2６",
    "26MAR２６",
    "२६MAR26",
    "1२MAR26",
    "260326X",
    "X260326",
    "26-MAR-26",
    "NOT-A-DATE",
    "weekly",
    "26DEC99",
    "1JAN00",
    "123456",
    "999999",
    "000000",
    "010101",
    "ǅ",
    "ﬁ",
    "ß",
    "26maŕ26",
]


def record_tracker() -> None:
    from flinttrade_historical import expiry_tracker as et

    for value in EXPIRIES:
        case("tracker_normalise", "", {"expiry": value}, attempt(lambda: et.normalise_expiry(value)))  # noqa: B023
        case("tracker_aliases", "", {"expiry": value}, attempt(lambda: list(et._expiry_aliases(value))))  # noqa: B023

    # The rate limiter over a fake clock: each step is a clock reading for the
    # call (and one more after any sleep); the answer is what slept and raised.
    sequences: list[tuple[str, dict[str, Any]]] = [
        ("burst under the limit", {"per_second": 5, "per_day": 0, "start": 1000.0, "steps": [1000.0, 1000.1, 1000.2]}),
        (
            "burst over the limit",
            {"per_second": 2, "per_day": 0, "start": 1000.0, "steps": [1000.0, 1000.25, 1000.5, 1000.75]},
        ),
        ("window slides", {"per_second": 2, "per_day": 0, "start": 0.0, "steps": [0.0, 0.5, 1.0, 1.4, 1.6, 3.0]}),
        ("exactly one second", {"per_second": 1, "per_day": 0, "start": 0.0, "steps": [0.0, 1.0, 1.999, 3.0]}),
        ("daily limit", {"per_second": 100, "per_day": 3, "start": 0.0, "steps": [1.0, 2.0, 3.0, 4.0, 5.0]}),
        (
            "daily reset",
            {"per_second": 100, "per_day": 2, "start": 0.0, "steps": [1.0, 2.0, 3.0, 86400.0, 86401.0, 86402.0]},
        ),
        ("reset just short", {"per_second": 100, "per_day": 1, "start": 0.0, "steps": [1.0, 86399.999]}),
        ("negative day limit", {"per_second": 100, "per_day": -1, "start": 0.0, "steps": [1.0, 2.0]}),
        ("zero per second", {"per_second": 0, "per_day": 0, "start": 0.0, "steps": [1.0]}),
        ("negative per second", {"per_second": -3, "per_day": 0, "start": 0.0, "steps": [1.0]}),
        ("clock goes back", {"per_second": 1, "per_day": 0, "start": 10.0, "steps": [10.0, 9.0, 8.5, 12.0]}),
        ("clock far back", {"per_second": 1, "per_day": 0, "start": 0.0, "steps": [1.0, -100000.0, -99999.5]}),
        ("nan clock", {"per_second": 1, "per_day": 2, "start": 0.0, "steps": [float("nan"), 1.0, 1.5]}),
        ("big day limit", {"per_second": 3, "per_day": 2**62, "start": 0.0, "steps": [0.0, 0.1, 0.2, 0.3, 2.0]}),
    ]
    for note, seq in sequences:
        clock = iter([seq["start"]] + [t for step in seq["steps"] for t in (step, step + 0.01)])
        slept: list[float] = []
        fake_time = SimpleNamespace(time=lambda clock=clock: next(clock), sleep=slept.append)
        with patch.object(et, "time", fake_time):
            limiter = et.SnapshotRateLimiter(max_per_second=seq["per_second"], max_per_day=seq["per_day"])
            answers = []
            for _ in seq["steps"]:
                before = len(slept)
                try:
                    limiter.wait_if_needed()
                    outcome: Any = {"slept": slept[before:] or None}
                except Exception as exc:  # noqa: BLE001
                    outcome = raised(exc)
                    # A raise skips the second clock read.
                    next(clock)
                outcome["today"] = limiter.requests_today
                answers.append(enc(outcome))
        case("rate_limiter", note, seq, answers)


# ---------------------------------------------------------------------------
# Master contract status
# ---------------------------------------------------------------------------


def record_contracts() -> None:
    from flinttrade_historical import master_contract_status as mcs

    for symbols in [
        [],
        ["NIFTY"],
        ["NIFTY", "RELIANCE"],
        ["RELIANCE", "NIFTY"],
        ["b", "B", "a", "A", "é", "e", "~", ""],
        ["NIFTY", "NIFTY"],
        ["with\nnewline", "x"],
        ["अ", "a", "😀", "\x00"],
        "NIFTY",
        ("SBIN", "TCS"),
        {"K": 1, "A": 2},
        ["A", 1],
        [1, 2],
        ["A\ud800"],
        None,
    ]:
        given = list(symbols) if isinstance(symbols, (tuple, dict)) else symbols
        answer = attempt(lambda: mcs.checksum_for_symbols(symbols))  # noqa: B023
        case("contracts_checksum", "", {"symbols": given, "shape": type(symbols).__name__}, answer)

    now = datetime(2026, 3, 10, 6, 30, 0, tzinfo=UTC)

    class FixedNow(datetime):
        @classmethod
        def now(cls, tz: Any = None) -> datetime:  # noqa: ANN401
            return now if tz is not None else now.replace(tzinfo=None)

    entries = [
        "2026-03-10T06:30:00+00:00",
        "2026-03-09T06:30:00+00:00",
        "2026-03-09T06:29:59.999999+00:00",
        "2026-03-09T06:30:00.000001+00:00",
        "2026-03-09T06:30:00",
        "2026-03-09T12:00:00+05:30",
        "2026-03-09T11:59:59+05:30",
        "2026-03-11T00:00:00+00:00",
        "2025-03-10T06:30:00+00:00",
        "0001-01-01T00:00:00+00:00",
        "9999-12-31T23:59:59+00:00",
        "2026-03-09",
        "20260309T063000Z",
        "None",
        "",
        "garbage",
        "2026-02-30T00:00:00",
    ]
    for hours in [24, 0, 1, -1, 48, 23.99, 10**6]:
        rows = [
            {"broker": "b", "exchange": f"E{i}", "last_sync_utc": ts, "symbol_count": 1, "checksum": ""}
            for i, ts in enumerate(entries)
        ]
        store = SimpleNamespace(all_statuses=lambda rows=rows: rows)
        with patch.object(mcs, "datetime", FixedNow):
            stale = mcs.MasterContractStatus.stale_contracts(store, max_age_hours=hours)  # type: ignore[arg-type]
        case(
            "contracts_stale",
            "",
            {"now": now.isoformat(), "max_age_hours": hours, "entries": entries},
            [row["last_sync_utc"] for row in stale],
        )
    for last in [
        None,
        now - timedelta(hours=24),
        now - timedelta(hours=24, microseconds=1),
        now - timedelta(days=400),
        now + timedelta(hours=1),
    ]:
        for hours in [24, 6, 0]:
            store = SimpleNamespace(last_sync=lambda _b, _e, last=last: last)
            with patch.object(mcs, "datetime", FixedNow):
                got = mcs.MasterContractStatus.needs_sync(store, "dhan", "NSE", max_age_hours=hours)  # type: ignore[arg-type]
            case(
                "contracts_needs_sync",
                "",
                {"now": now.isoformat(), "last": None if last is None else last.isoformat(), "max_age_hours": hours},
                got,
            )


# ---------------------------------------------------------------------------
# Cache
# ---------------------------------------------------------------------------


def record_cache() -> None:
    from flinttrade_historical import cache as cm

    for interval in ["1m", "2m", "3m", "5m", "10m", "15m", "30m", "1h", "1d", "D", "1w", "W", "4h", "", "5M", " 5m"]:
        c = cm.OHLCVCache(db_path=":memory:", ttl_intraday=60, ttl_daily=86400)
        case("cache_ttl", "", {"interval": interval, "intraday": 60, "daily": 86400}, c._ttl_for(interval))  # noqa: SLF001

    now = datetime(2026, 3, 10, 6, 30, 0, tzinfo=UTC)

    class FixedNow(datetime):
        @classmethod
        def now(cls, tz: Any = None) -> datetime:  # noqa: ANN401
            return now if tz is not None else now.replace(tzinfo=None)

    fetches = [
        None,
        now,
        now - timedelta(seconds=59),
        now - timedelta(seconds=60),
        now - timedelta(seconds=59, microseconds=999999),
        now - timedelta(seconds=86399),
        now - timedelta(days=1),
        now + timedelta(hours=1),
        datetime(2026, 3, 10, 12, 0, 0, tzinfo=IST),
        datetime(2026, 3, 10, 11, 59, 30, tzinfo=IST),
        datetime(2026, 3, 10, 6, 29, 30),
        datetime(1, 1, 1, tzinfo=UTC),
    ]
    for last in fetches:
        for interval, ttl_intraday, ttl_daily in [
            ("5m", 60, 86400),
            ("1d", 60, 86400),
            ("5m", 0, 0),
            ("5m", -5, 1),
            ("1d", 60, 59.5),
        ]:
            c = cm.OHLCVCache(db_path=":memory:", ttl_intraday=ttl_intraday, ttl_daily=ttl_daily)
            entry = cm.CacheEntry(symbol="X", exchange="NSE", interval=interval, last_fetch=last)
            with patch.object(cm, "datetime", FixedNow):
                got = attempt(lambda: c._is_fresh(entry, interval))  # noqa: B023, SLF001
            case(
                "cache_fresh",
                "",
                {
                    "now": now.isoformat(),
                    "last_fetch": None if last is None else last.isoformat(),
                    "interval": interval,
                    "intraday": ttl_intraday,
                    "daily": ttl_daily,
                },
                got,
            )

    # The incremental fetch start, through get() with a stub provider.
    class Registry:
        def __init__(self) -> None:
            self.calls: list[str] = []

        def fetch(self, symbol: str, exchange: str, interval: str, start: str, end: str) -> Any:  # noqa: ANN401
            self.calls.append(start)
            return SimpleNamespace(success=False, error="", provider="stub", bars=[])

    heads = [
        None,
        datetime(2026, 3, 9, 15, 29, 0),
        datetime(2026, 3, 9, 23, 59, 59),
        datetime(2026, 3, 9, 23, 59, 58, 500000),
        datetime(2026, 3, 31, 23, 59, 59),
        datetime(2026, 4, 1, 10, 30, 0),
        datetime(2025, 12, 31, 23, 59, 59, tzinfo=IST),
        datetime(9999, 12, 31, 23, 59, 59),
        datetime(9999, 12, 31, 23, 59, 58),
    ]
    for head in heads:
        for start, end in [
            ("2026-03-01", "2026-03-31"),
            ("2026-03-01", "2026-3-31"),
            ("2026-03-01", ""),
            ("x", "9999-12-31"),
        ]:
            registry = Registry()
            c = cm.OHLCVCache(registry=registry, db_path=":memory:")
            c.initialise()
            entry = cm.CacheEntry(symbol="X", exchange="NSE", interval="1d", last_fetch=None, head_bar_ts=head)
            with patch.object(c, "get_entry", lambda *_a, entry=entry: entry):
                got = attempt(lambda: c.get("X", "NSE", "1d", start, end, force_refresh=True))  # noqa: B023
            answer = registry.calls[0] if registry.calls else got
            case(
                "cache_fetch_start",
                "",
                {"head": None if head is None else head.isoformat(), "start": start, "end": end},
                answer,
            )
            c.close()


def main() -> None:
    scratch = Path(tempfile.mkdtemp(prefix="history-store-vectors-"))
    try:
        record_watchlist_store(scratch)
        record_watchlist_routes(scratch)
        record_jobs()
        record_tracker()
        record_contracts()
        record_cache()
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    write("store", CASES)
    write("watchlist_routes", ROUTES)


if __name__ == "__main__":
    main()
