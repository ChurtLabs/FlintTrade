"""The history store's Rust bindings answer as the golden vectors say.

``crates/core/tests/vectors/historical/store.json`` holds what the Python
historical package answered before the cut-over (``python``) for the download
watchlist, the download jobs, the expiry tracker's spellings and rate limiter,
the master contract checks and the OHLCV cache's freshness;
``watchlist_routes.json`` holds the watchlist routes' HTTP exchanges. This
test replays every case through the ``flinttrade_native`` functions and the
``WatchlistStore`` the package now calls, the way the package calls them,
and compares type for type.

A case that differs names its Known-failures register row in docs/RUST.md.
The Rust replays are ``crates/core/tests/history_store_vectors.rs`` and
``crates/store/tests/watchlist.rs``; the package-level replay (through the
historical modules and Flask) is
``packages/core/historical/tests/test_history_store_vectors.py``.
"""

from __future__ import annotations

import json
import math
import sqlite3
from datetime import date, datetime
from pathlib import Path
from typing import Any

import flinttrade_native as native
import pytest

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "historical"

# Cases whose answer differs from Python's, by register row.
KNOWN = {
    # history-contracts-checksum-types: a non-text symbol is named by its
    # position, not by the failed sort comparison.
    ("contracts_checksum", json.dumps(["A", 1])): {
        "raises": "TypeError",
        "message": "sequence item 1: expected str instance, int found",
    },
}


def _load(name: str) -> list[dict[str, Any]]:
    return json.loads((VECTORS / name).read_text("utf-8"))


def dec(node: Any) -> Any:  # noqa: ANN401
    """A recorded value as Python held it."""
    if isinstance(node, dict):
        tag = node.get("$v")
        if tag == "str":
            return "".join(chr(code) for code in node["codes"])
        if tag == "float":
            return float(node["text"])
        if tag == "int":
            return int(node["text"])
        if tag == "datetime":
            return datetime.fromisoformat(node["iso"])
        if tag == "date":
            return date.fromisoformat(node["iso"])
        return {key: dec(value) for key, value in node.items()}
    if isinstance(node, list):
        return [dec(item) for item in node]
    return node


def enc(value: Any) -> Any:  # noqa: ANN401
    """A value as the recorder wrote it."""
    if isinstance(value, str):
        try:
            value.encode("utf-8")
        except UnicodeEncodeError:
            return {"$v": "str", "codes": [ord(c) for c in value]}
        return value
    if isinstance(value, float) and not math.isfinite(value):
        return {"$v": "float", "text": "nan" if value != value else ("inf" if value > 0 else "-inf")}
    if isinstance(value, (list, tuple)):
        return [enc(item) for item in value]
    if isinstance(value, dict):
        return {key: enc(item) for key, item in value.items()}
    return value


def raised(exc: BaseException) -> dict[str, str]:
    return {"raises": type(exc).__name__, "message": str(exc)}


def attempt(call: Any) -> Any:  # noqa: ANN401
    try:
        return enc(call())
    except Exception as exc:  # noqa: BLE001
        return raised(exc)


def same(got: Any, want: Any) -> bool:  # noqa: ANN401
    """Equal, type for type (``1`` is not ``1.0``, ``-0.0`` is not ``0.0``)."""
    if type(got) is not type(want):
        return False
    if isinstance(got, float):
        return got == want and math.copysign(1, got) == math.copysign(1, want) or (got != got and want != want)
    if isinstance(got, list):
        return len(got) == len(want) and all(same(a, b) for a, b in zip(got, want, strict=True))
    if isinstance(got, dict):
        return got.keys() == want.keys() and all(same(got[k], want[k]) for k in got)
    return got == want


CASES = _load("store.json")


def _cases(kind: str) -> list[dict[str, Any]]:
    found = [c for c in CASES if c["kind"] == kind]
    assert found, kind
    return found


def _check(case: dict[str, Any], got: Any) -> None:  # noqa: ANN401
    symbols = case["input"].get("symbols") if isinstance(case["input"], dict) else None
    want = KNOWN.get((case["kind"], json.dumps(symbols)), case["python"])
    assert same(got, want), (case["kind"], case["note"], case["input"], got, want)


def test_every_kind_is_replayed() -> None:
    replayed = {
        "watchlist_ops",
        "download_plan",
        "job_progress_pct",
        "job_next_id",
        "job_tick",
        "job_start",
        "job_disk",
        "job_states",
        "tracker_normalise",
        "tracker_aliases",
        "rate_limiter",
        "contracts_checksum",
        "contracts_stale",
        "contracts_needs_sync",
        "cache_ttl",
        "cache_fresh",
        "cache_fetch_start",
    }
    assert {c["kind"] for c in CASES} == replayed
    assert len(CASES) == 411


# ---------------------------------------------------------------------------
# The download watchlist
# ---------------------------------------------------------------------------


def _item(symbol: Any, exchange: Any, interval: Any, enabled: bool) -> dict[str, Any]:  # noqa: ANN401
    return {"symbol": symbol, "exchange": exchange, "interval": interval, "enabled": enabled}


def test_watchlist_ops(tmp_path: Path) -> None:
    for i, case in enumerate(_cases("watchlist_ops")):
        path = tmp_path / f"watchlist-{i}" / "nested" / "watchlist.db"
        store = native.WatchlistStore(path)
        answers: list[Any] = []
        for op, *args in dec(case["input"]):
            if op == "add":
                interval = args[2] if len(args) > 2 else "1d"
                answers.append(
                    attempt(lambda a=args, iv=interval: _item(*store.add(a[0], a[1], iv), iv, True))  # noqa: B023
                )
            elif op == "remove":
                answers.append(attempt(lambda a=args: store.remove(*a)))  # noqa: B023
            elif op == "toggle":
                answers.append(attempt(lambda a=args: store.toggle(*a)))  # noqa: B023
            elif op == "list":
                answers.append(attempt(lambda: [_item(*row) for row in store.list_items()]))  # noqa: B023
            elif op == "enabled":
                answers.append(attempt(lambda: [_item(*row) for row in store.enabled_items()]))  # noqa: B023
            elif op == "reopen":
                store.close()
                store = native.WatchlistStore(path)
                answers.append(None)
            elif op == "raw":
                conn = sqlite3.connect(path)
                conn.execute("INSERT OR REPLACE INTO watchlist VALUES (?, ?, ?, ?)", args)
                conn.commit()
                conn.close()
                answers.append(None)
        store.close()
        _check(case, answers)


def test_a_closed_watchlist_refuses(tmp_path: Path) -> None:
    store = native.WatchlistStore(tmp_path / "watchlist.db")
    store.close()
    with pytest.raises(sqlite3.ProgrammingError, match="closed database"):
        store.list_items()


def test_an_unbindable_interval_is_refused_as_sqlite3_did(tmp_path: Path) -> None:
    store = native.WatchlistStore(tmp_path / "watchlist.db")
    with pytest.raises(sqlite3.ProgrammingError, match="Error binding parameter 3: type 'list' is not supported"):
        store.add("A", "NSE", ["1d"])
    with pytest.raises(OverflowError):
        store.add("A", "NSE", 2**63)
    store.add("A", "NSE", b"1d")
    assert store.list_items() == [("A", "NSE", b"1d", True)]


def test_download_plan() -> None:
    for case in _cases("download_plan"):
        items = [tuple(item) for item in dec(case["input"])["items"]]
        symbols, intervals, total = native.watchlist_download_plan(items)
        got = {"total": total, "symbols": [list(s) for s in symbols], "intervals": intervals}
        _check(case, enc(got))


def test_watchlist_route_bodies() -> None:
    rows = [
        r for r in _load("watchlist_routes.json") if r["path"] == "/v1/historify/watchlist" and r["method"] != "GET"
    ]
    assert len(rows) > 40
    for row in rows:
        kind, *rest = native.watchlist_request(row["body"], row["method"] == "POST")
        note = (row["method"], row["note"])
        if "raises" in row:
            assert (kind, rest[0]) == ("fault", row["message"]), note
            assert row["raises"] == "AttributeError", note
        elif row["status"] == 400:
            assert (kind, rest[0]) == ("refused", json.loads(row["answer"])["message"]), note
        else:
            assert kind == "item", note
            data = json.loads(row["answer"]).get("data")
            if data is not None:
                assert (rest[0].upper(), rest[1].upper(), rest[2]) == (
                    data["symbol"],
                    data["exchange"],
                    data["interval"],
                ), note


def test_download_status_codes() -> None:
    assert native.historify_start_status("queued", None) == 202
    assert native.historify_start_status("refused", None) == 507
    assert native.historify_start_status("refused", "historical_owner_retired") == 503
    assert native.historify_start_status("error", "historical_owner_retired") == 503
    assert native.historify_start_status("queued", "other") == 202


# ---------------------------------------------------------------------------
# Download jobs
# ---------------------------------------------------------------------------


def test_job_progress_and_ids() -> None:
    for case in _cases("job_progress_pct"):
        given = dec(case["input"])
        _check(case, attempt(lambda g=given: native.historify_progress_pct(g["completed"], g["total"])))
    for case in _cases("job_next_id"):
        _check(case, native.historify_job_id(dec(case["input"])["counter"] + 1))


def test_job_disk_and_states() -> None:
    for case in _cases("job_disk"):
        given = dec(case["input"])
        if given["free_bytes"] is None:
            continue  # an unreadable path never reaches the core
        _check(case, enc(list(native.historify_disk_check(given["free_bytes"], given["min"]))))
    for case in _cases("job_states"):
        _check(case, dict(native.historify_state_counts(dec(case["input"])["statuses"])))


def test_job_ticks() -> None:
    for case in _cases("job_tick"):
        given = dec(case["input"])
        job = {
            "status": "running",
            "total": 7,
            "completed": given["completed"],
            "eta_seconds": 123.4,
            "free_disk_mb": None,
            "message": "Downloading…",
            "updated_at": given["now"],
        }
        total, eta, seconds, recheck = native.historify_tick(
            given["started_at"], given["now"], given["completed"], given["total"], given["recheck_every"]
        )
        if total is not None:
            job["total"] = given["total"]
        failure = None
        aborted = False
        if eta == "zero_rate":
            failure = {"raises": "ZeroDivisionError", "message": "division by zero"}
            recheck = False
        elif eta == "seconds":
            job["eta_seconds"] = seconds
        if recheck and not given["disk"][0]:
            free, message = native.historify_abort(given["disk"][1], given["min"])
            job.update(status="aborted", free_disk_mb=free, message=message)
            aborted = True
        got = {"aborted": aborted, "raises": failure, "checked": recheck, "job": enc(job)}
        _check(case, got)


def test_job_starts() -> None:
    for case in _cases("job_start"):
        given = dec(case["input"])
        if not given["accepting"]:
            got = {
                "status": "refused",
                "error": "historical_owner_retired",
                "message": "Historical download owner is shutting down",
                "free_disk_mb": None,
                "started_at": None,
                "storage_path": None,
            }
        else:
            status, free, message = native.historify_admit(given["disk"][0], given["disk"][1], given["min"])
            queued = status == "queued"
            got = {
                "status": status,
                "error": None,
                "message": message,
                "free_disk_mb": free,
                "started_at": 42.5 if queued else None,
                "storage_path": "/data" if queued else None,
            }
        _check(case, enc(got))


# ---------------------------------------------------------------------------
# The expiry tracker
# ---------------------------------------------------------------------------


def test_expiry_spellings() -> None:
    for case in _cases("tracker_normalise"):
        _check(case, attempt(lambda c=case: native.expiry_tracker_normalise(dec(c["input"])["expiry"])))
    for case in _cases("tracker_aliases"):
        _check(case, attempt(lambda c=case: native.expiry_tracker_aliases(dec(c["input"])["expiry"])))


def test_expiry_text_that_is_not_text() -> None:
    with pytest.raises(AttributeError, match="'int' object has no attribute 'strip'"):
        native.expiry_tracker_normalise(260326)


def test_rate_window() -> None:
    for case in _cases("rate_limiter"):
        given = dec(case["input"])
        window = native.SnapshotRateWindow(given["per_second"], given["per_day"], given["start"])
        answers = []
        for step in given["steps"]:
            try:
                sleep = window.admit(step)
                window.record(step + 0.01)
                outcome: dict[str, Any] = {"slept": None if sleep is None else [sleep]}
            except Exception as exc:  # noqa: BLE001
                outcome = raised(exc)
            outcome["today"] = window.requests_today
            answers.append(enc(outcome))
        _check(case, answers)


# ---------------------------------------------------------------------------
# Master contract status
# ---------------------------------------------------------------------------


def _shaped(symbols: Any, shape: str) -> Any:  # noqa: ANN401
    if shape == "tuple":
        return tuple(symbols)
    if shape == "dict":
        return dict.fromkeys(symbols, 0)
    return symbols


def test_contract_checksums() -> None:
    for case in _cases("contracts_checksum"):
        given = dec(case["input"])
        _check(case, attempt(lambda g=given: native.contracts_checksum(_shaped(g["symbols"], g["shape"]))))


def test_contract_staleness() -> None:
    for case in _cases("contracts_stale"):
        given = dec(case["input"])
        now = datetime.fromisoformat(given["now"])
        got = [e for e in given["entries"] if native.contracts_is_stale(e, now, given["max_age_hours"])]
        _check(case, got)
    for case in _cases("contracts_needs_sync"):
        given = dec(case["input"])
        now = datetime.fromisoformat(given["now"])
        last = given["last"]
        _check(case, True if last is None else native.contracts_is_stale(last, now, given["max_age_hours"]))
    now = datetime.fromisoformat("2026-03-10T06:30:00+00:00")
    assert native.contracts_is_stale(None, now, 24)
    assert native.contracts_is_stale(42, now, 24)
    assert native.contracts_is_stale("2026-03-10T06:30:00\ud800", now, 24)


# ---------------------------------------------------------------------------
# The OHLCV cache
# ---------------------------------------------------------------------------


def test_cache_ttls_and_freshness() -> None:
    for case in _cases("cache_ttl"):
        given = dec(case["input"])
        _check(case, given["intraday"] if native.ohlcv_cache_is_intraday(given["interval"]) else given["daily"])
    for case in _cases("cache_fresh"):
        given = dec(case["input"])
        now = datetime.fromisoformat(given["now"])
        last = None if given["last_fetch"] is None else datetime.fromisoformat(given["last_fetch"])
        ttl = given["intraday"] if native.ohlcv_cache_is_intraday(given["interval"]) else given["daily"]
        if last is None:
            _check(case, False)
        else:
            _check(case, attempt(lambda la=last, n=now, t=ttl: native.ohlcv_cache_is_fresh(la, n, t)))


def test_cache_fetch_start() -> None:
    for case in _cases("cache_fetch_start"):
        given = dec(case["input"])
        head = None if given["head"] is None else datetime.fromisoformat(given["head"])
        _check(
            case,
            attempt(lambda h=head, g=given: native.ohlcv_cache_fetch_start(h, g["start"], g["end"])),
        )
