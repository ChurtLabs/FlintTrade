"""The trade journal's Rust bindings answer as the golden vectors say.

``crates/core/tests/vectors/journal/journal.json`` holds, for every case, the
input as ``flinttrade_native.tagged`` JSON and what the Python journal
answered before the cut-over (``python``). This test replays every case
through the ``flinttrade_native.journal_*`` functions the journal package now
calls, the way the package calls them, and compares type for type (``1`` is
not ``1.0``, ``-0.0`` is not ``0.0``).

A case that names a Known-failures register row (``journal-money-decimal``,
``journal-analytics-naive-ist``) compares with its ``rust`` answer instead.
The Rust replay of the same vectors is ``crates/core/tests/journal_vectors.rs``.
"""

from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path
from typing import Any

import flinttrade_native as native
import pytest
from flinttrade_native import tagged

pytestmark = pytest.mark.unit

ROOT = Path(__file__).resolve().parents[4]
VECTORS = ROOT / "crates" / "core" / "tests" / "vectors" / "journal" / "journal.json"

# The import's fixed "now", as the vectors were recorded with.
_NOW = (2026, 4, 7, 11, 22, 33, 444_555, 19_800_000_000)
_IST_US = 19_800_000_000

# The service's message for each screenshot refusal code.
_SCREENSHOT_MESSAGES = {
    "not_data_url": "data_url must be a base64 data URL (data:image/...;base64,...)",
    "content_type": "Unsupported screenshot type — PNG, JPEG, WebP, or GIF required",
    "too_large": "Screenshot exceeds the 2 MiB size limit",
    "base64": "data_url payload is not valid base64",
    "empty": "Screenshot payload is empty",
}


def _load() -> list[dict[str, Any]]:
    return json.loads(VECTORS.read_text("utf-8"))["cases"]


def _value(node: Any) -> Any:
    """The Python value of a vector's tagged JSON (no foreign objects)."""
    return tagged.decode(json.dumps(node, ensure_ascii=False), [])


def _text(value: Any) -> str:
    return tagged.encode(value)[0]


def _error(exc: BaseException) -> dict[str, str]:
    return {"error": type(exc).__name__}


def _import_answer(row: Any) -> Any:
    """What the journal's tradebook import made of one row, as the vectors write it."""
    try:
        read = tagged.decode(native.journal_import_row(_text(row), _NOW), [])
    except Exception as exc:  # noqa: BLE001 - what the import raised is the answer
        return _error(exc)
    if "skip" in read:
        return "skipped"
    # The entry model checks the side and the strategy; SQLite refuses an int
    # past 64 bits and stores a NaN price as NULL (a NOT NULL failure).
    side = read["side"]
    if native.journal_side(side) is None or side != side.upper():
        return {"error": "ValidationError"}
    if type(read["strategy"]) is not str:
        return {"error": "ValidationError"}
    quantity = read["quantity"]
    if not -(2**63) <= quantity < 2**63:
        return {"error": "OverflowError"}
    if read["price"] != read["price"]:
        return {"error": "IntegrityError"}
    entry_time = read["entry_time"]
    if entry_time is not None and entry_time[7] is None:
        entry_time = [*entry_time[:7], _IST_US]
    order = row.get("orderid", "N/A") if isinstance(row, dict) else "N/A"
    return {
        "symbol": read["symbol"],
        "exchange": read["exchange"],
        "side": side,
        "quantity": quantity,
        "entry_price": read["price"],
        "entry_time": entry_time,
        "strategy": read["strategy"],
        "notes": f"Auto-imported from tradebook. OrderID: {order}",
        "tags": ["imported"],
    }


def _stats_answer(entries: list[dict[str, Any]]) -> Any:
    stats = native.journal_stats(
        [
            (
                e["pnl"],
                e["strategy"] == "Restored from backup",
                e["strategy"],
                e["entry_time"],
                e["setup_quality"],
                e["execution_quality"],
            )
            for e in entries
        ]
    )
    stats["by_strategy"] = [[k, v] for k, v in stats["by_strategy"].items()]
    stats["by_day_of_week"] = [[k, v] for k, v in stats["by_day_of_week"].items()]
    return stats


def _screenshot_url(spec: Any) -> str:
    if isinstance(spec, str):
        return spec
    if "png_zero_bytes" in spec:
        return "data:image/png;base64," + native.journal_base64(bytes(spec["png_zero_bytes"]))
    return spec["prefix"] + spec["repeat"] * spec["count"]


def _screenshot_answer(spec: Any) -> Any:
    try:
        content_type, data = native.journal_decode_screenshot(_screenshot_url(spec))
    except ValueError as exc:
        return {"error": _SCREENSHOT_MESSAGES.get(str(exc), str(exc))}
    return {"content_type": content_type, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def _analytics_answer(orders: Any) -> Any:
    answers = tagged.decode(native.journal_order_analytics(_text(orders)), [])
    classes = {
        "type_error": "TypeError",
        "value_error": "ValueError",
        "attribute_error": "AttributeError",
        "overflow_error": "OverflowError",
        "os_error": "OSError",
        "object_text": "TypeError",
    }
    return {
        name: answer["ok"] if "ok" in answer else {"error": classes[answer["error"]]}
        for name, answer in answers.items()
    }


def _logger_summary(trades: list[dict[str, Any]]) -> Any:
    total, winning, losing, gross, fees, net, drawdown = native.journal_day_summary(
        _text([[t.get("pnl"), t.get("fees")] for t in trades])
    )
    return {
        "total_trades": total,
        "winning_trades": winning,
        "losing_trades": losing,
        "gross_pnl": gross,
        "fees": fees,
        "net_pnl": net,
        "max_drawdown": drawdown,
        "win_rate": native.journal_win_rate(total, winning),
        "avg_pnl_per_trade": native.journal_average_per_trade(net, total),
    }


def _tracker_answer(given: dict[str, Any]) -> Any:
    objects: list[Any] = []
    trades, objects = tagged.encode(given["trades"], objects)
    positions, objects = tagged.encode(given["positions"], objects)
    ltp, objects = tagged.encode(given["ltp"], objects)
    try:
        realized, unrealized, total, count = native.journal_tracker_snapshot(trades, positions, ltp)
    except Exception as exc:  # noqa: BLE001 - what the tracker raised is the answer
        return _error(exc)
    return {"realized": realized, "unrealized": unrealized, "total": total, "trade_count": count}


def _time_error(exc: BaseException) -> dict[str, str]:
    return {"error": "overflow" if isinstance(exc, OverflowError) else "value"}


def _from_timestamp(value: Any) -> Any:
    try:
        return list(native.journal_from_timestamp(value))
    except (ValueError, OverflowError) as exc:
        return _time_error(exc)


def _tags_read(stored: Any) -> Any:
    read = json.loads(native.journal_read_tags(stored if isinstance(stored, str) else None))
    if isinstance(read, list) and all(type(t) is str for t in read):
        return read
    return {"error": "ValidationError"}


def _csv(rows: Any) -> Any:
    try:
        return native.journal_csv(_text(rows))
    except Exception as exc:  # noqa: BLE001 - what the export raised is the answer
        return _error(exc)


def _entry_pnl(given: dict[str, Any]) -> Any:
    side = native.journal_side(given["side"])
    pnl, pct = native.journal_entry_pnl(side, given["quantity"], given["entry_price"], given["exit_price"])
    return {"pnl": pnl, "pnl_pct": pct}


def _quality(score: Any) -> Any:
    return score if native.journal_quality_ok(score) else {"error": "quality"}


def _note_listing(content: str) -> Any:
    if not content:
        return None
    words, preview = native.journal_note_listing(content)
    return {"word_count": words, "preview": preview}


def _parts_or(parts: Any, missing: Any) -> Any:
    return missing if parts is None else list(parts)


_ANSWERS: dict[str, Any] = {
    "entry_pnl": _entry_pnl,
    "side": lambda text: native.journal_side(text) or {"error": "side"},
    "quality": _quality,
    "update_clears_pnl": native.journal_update_clears_pnl,
    "fromisoformat": lambda text: _parts_or(native.journal_fromisoformat(text), {"error": "value"}),
    "isoformat": lambda parts: native.journal_isoformat(tuple(parts)),
    "fromtimestamp": _from_timestamp,
    "tags_read": _tags_read,
    "tags_write": native.journal_write_tags,
    # The journal reads a stored time as text (``str()`` of whatever SQLite held).
    "stored_time": lambda value: _parts_or(native.journal_stored_time(None if value is None else str(value)), None),
    "stats": _stats_answer,
    "csv": _csv,
    "import_row": _import_answer,
    "note_date": native.journal_valid_note_date,
    "note_listing": _note_listing,
    "screenshot_data_url": _screenshot_answer,
    "screenshot_trade_key": native.journal_screenshot_trade_key_ok,
    "base64_encode": lambda text: native.journal_base64(bytes.fromhex(text)),
    "tracker": _tracker_answer,
    "tracker_summary": lambda totals: tagged.decode(
        native.journal_tracker_summary([(t, 0.0, t, 1) for t in totals]), []
    ),
    "logger_pnl": lambda g: native.journal_trade_pnl(g["action"], g["quantity"], g["entry_price"], g["exit_price"]),
    "logger_slippage": lambda g: native.journal_slippage(g["price"], g["expected"]),
    "logger_summary": _logger_summary,
    "logger_win_rate": lambda pair: native.journal_win_rate(pair[0], pair[1]),
    "analytics": _analytics_answer,
}


def _same(want: Any, got: Any) -> bool:
    """Equal type for type; floats by bits (NaN equals NaN, ``-0.0`` is not ``0.0``)."""
    if isinstance(got, tuple):
        got = list(got)
    if type(want) is not type(got):
        return False
    if type(want) is float:
        if math.isnan(want):
            return math.isnan(got)
        return want == got and math.copysign(1.0, want) == math.copysign(1.0, got)
    if type(want) is list:
        return len(want) == len(got) and all(_same(a, b) for a, b in zip(want, got, strict=True))
    if type(want) is dict:
        return want.keys() == got.keys() and all(_same(want[k], got[k]) for k in want)
    return want == got


def test_every_kind_is_replayed() -> None:
    kinds = {case["kind"] for case in _load()}
    assert kinds == set(_ANSWERS)


def test_journal_vectors_replay() -> None:
    cases = _load()
    assert len(cases) > 400, "the journal vectors are missing cases"
    failures = []
    for case in cases:
        want = _value(case["rust"] if "register" in case else case["python"])
        try:
            got = _ANSWERS[case["kind"]](_value(case["input"]))
        except Exception as exc:  # noqa: BLE001 - reported with the case
            got = f"raised {exc!r}"
        if not _same(want, got):
            failures.append(f"{case['kind']} / {case['note']}:\n  want {want!r:.400}\n  got  {got!r:.400}")
    assert not failures, f"{len(failures)} of {len(cases)} journal vectors differ:\n" + "\n".join(failures)
