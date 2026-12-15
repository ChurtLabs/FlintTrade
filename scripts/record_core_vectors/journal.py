"""Record golden vectors for flinttrade-core's trade journal.

``flinttrade_core::journal`` holds what the journal service (``flinttrade_journal``)
computed in Python: an entry's P&L and its checks, the stats over a set of
entries, the CSV export, how stored tags and times read back, the tradebook
import's reading of a broker row, daily-note previews, screenshot data URLs,
order execution analytics, the realised and open P&L tracker and the trade
logger's daily summary. ``flinttrade_store::journal`` holds the journal's
SQLite database and screenshot files. This script runs today's Python on made-up
inputs, broken ones included, and writes::

    crates/core/tests/vectors/journal/journal.json   one case a line, by kind
    crates/core/tests/vectors/journal/routes.json    HTTP exchanges with the
                                                     journal and analytics routes

Each case holds ``kind``, ``note``, ``input`` and ``python`` (the Python
answer, or ``{"error": kind}`` for what it raised). Inputs that are Python
values (broker rows, orders) are ``flinttrade_native.tagged`` JSON, so a
``nan`` or a 30-digit int crosses as what it was.

Two deliberate differences have Known-failures register rows (docs/RUST.md),
and a case they touch holds the Rust answer as ``rust`` beside ``register``:

- ``journal-money-decimal``: money (P&L, totals, fees, drawdown, slippage) is
  exact decimal arithmetic on each float's shortest text, where Python added and
  multiplied binary floats. ``rust`` comes from Python's ``decimal`` module
  here, independently of the Rust code, with the same fallback the Rust uses:
  a value that is not finite or does not fit a 96-bit decimal with at most 28
  places is worked in floats as before.
- ``journal-analytics-naive-ist``: order analytics read a time without a zone
  as the IST wall clock, where Python read it in the computer's own zone. The
  analytics cases are recorded with ``TZ=UTC`` (as in the Docker image), and
  ``rust`` is the same Python run with ``TZ=Asia/Kolkata``.

The routes file is a sequence of requests against the Flask blueprints with an
in-memory journal, recorded with ``TZ=Asia/Kolkata``; ids and times the server
makes are replaced by placeholders so the replay can compare the bodies byte
for byte.
After the cut-over, the exchanges whose answer the money row changes also
hold the Rust journal's answer under ``rust`` (with ``register``), added by
replaying them against the cut-over journal; the route test checks those
answers differ from the Python ones only in P&L figures. Recording again
drops them; add them back with the cut-over journal::

    uv run python scripts/record_core_vectors/journal.py --rust-route-answers

The journal service now calls the Rust port, so this recorder must be run
against the Python bodies it was written for (git history before the
cut-over)::

    uv run python scripts/record_core_vectors/journal.py
"""

from __future__ import annotations

import base64
import hashlib
import json
import math
import os
import re
import time
from datetime import UTC, date, datetime, timedelta, timezone
from decimal import Context, Decimal, localcontext
from pathlib import Path
from typing import Any

from flinttrade_native import tagged

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "journal"
IST = timezone(timedelta(hours=5, minutes=30))

MONEY = "journal-money-decimal"
NAIVE = "journal-analytics-naive-ist"

CASES: list[dict[str, Any]] = []


def set_tz(name: str) -> None:
    os.environ["TZ"] = name
    time.tzset()


# ---------------------------------------------------------------------------
# Values
# ---------------------------------------------------------------------------


def plain(value: Any) -> Any:
    """``value`` as tagged JSON with no object ids (floats and ints carry their text)."""

    def strip(node: Any) -> Any:
        if type(node) is list:
            return [strip(item) for item in node]
        if type(node) is not dict:
            return node
        out = {key: strip(item) for key, item in node.items()}
        if node.get(tagged.TAG) in ("float", "int") and "value" in node:
            out.pop("id", None)
        return out

    text, _ = tagged.encode(value)
    return strip(json.loads(text))


def fnum(x: float) -> Any:
    """A float as JSON: a number, or a ``float`` tag when it is not finite."""
    return plain(x)


def dt_parts(d: datetime | None) -> Any:
    """A datetime as ``[y, mo, d, h, mi, s, us, offset_us | None]``."""
    if d is None:
        return None
    off = d.utcoffset()
    off_us = None if off is None else (off.days * 86400 + off.seconds) * 1_000_000 + off.microseconds
    return [d.year, d.month, d.day, d.hour, d.minute, d.second, d.microsecond, off_us]


def case(kind: str, note: str, input_: Any, python: Any, *, register: str | None = None, expected: Any = None) -> None:
    entry: dict[str, Any] = {"kind": kind, "note": note, "input": input_, "python": python}
    if register is not None and expected != python:
        entry["register"] = register
        entry["rust"] = expected
    CASES.append(entry)


# ---------------------------------------------------------------------------
# The independent decimal reference for journal-money-decimal
# ---------------------------------------------------------------------------

_EXACT = Context(prec=400)


def fits(d: Decimal) -> bool:
    """Whether ``d`` fits a rust_decimal: |mantissa| < 2**96 and at most 28 places."""
    sign, digits, exp = d.as_tuple()
    mantissa = int("".join(map(str, digits)) or "0")
    if exp > 0:
        mantissa *= 10**exp
        scale = 0
    else:
        scale = -exp
    return scale <= 28 and mantissa < 2**96


def exact(x: Any) -> Decimal | None:
    """A float's shortest text, or an int, as a decimal that fits; else ``None``."""
    if isinstance(x, bool):
        x = int(x)
    if isinstance(x, int):
        d = Decimal(x)
    else:
        if not math.isfinite(x):
            return None
        d = Decimal(repr(float(x)))
    return d if fits(d) else None


class NoFit(Exception):
    pass


def chk(d: Decimal) -> Decimal:
    if not fits(d):
        raise NoFit
    return d


def dop(fn: Any, *args: Any) -> Decimal:
    with localcontext(_EXACT):
        return chk(fn(*args))


def to_float(d: Decimal) -> float:
    return float(d)


def ref_pnl_exact(side_buy: bool, qty: Any, entry: Any, exit_: Any) -> Decimal | None:
    e, x, q = exact(entry), exact(exit_), exact(qty)
    if e is None or x is None or q is None:
        return None
    try:
        diff = dop(lambda a, b: a - b, x, e) if side_buy else dop(lambda a, b: a - b, e, x)
        return dop(lambda a, b: a * b, diff, q)
    except NoFit:
        return None


def ref_pnl(side_buy: bool, qty: Any, entry: Any, exit_: Any) -> float | None:
    d = ref_pnl_exact(side_buy, qty, entry, exit_)
    return None if d is None else to_float(d)


def ref_pct(pnl: float, qty: Any, entry: Any, pnl_exact: Decimal | None = None) -> float | None:
    """``pnl / (entry * qty) * 100`` in decimals; ``None`` when the entry value is 0.

    The decimal P&L is used where given. Where a step does not fit, the
    floats Python used.
    """
    e, q = exact(entry), exact(qty)
    p = pnl_exact if pnl_exact is not None else exact(pnl)
    try:
        if e is None or q is None or p is None:
            raise NoFit
        value = dop(lambda a, b: a * b, e, q)
        if value == 0:
            return None
        with localcontext(Context(prec=40)):
            return float(p / value * 100)
    except NoFit:
        value_f = entry * qty
        return (pnl / value_f) * 100 if value_f != 0 else None


# ---------------------------------------------------------------------------
# Entry P&L, side and quality
# ---------------------------------------------------------------------------


def record_entries() -> None:
    from flinttrade_journal.trade_journal import JournalEntry

    rows = [
        ("BUY", 50, 120.0, 145.0, "a closed BUY in profit"),
        ("SELL", 50, 145.0, 120.0, "a closed SELL in profit"),
        ("BUY", 10, 2500.0, 2480.0, "a BUY at a loss"),
        ("SELL", 10, 2500.0, 2520.0, "a SELL at a loss"),
        ("BUY", 1, 0.1, 0.3, "float noise: 0.3 - 0.1"),
        ("BUY", 3, 0.1, 0.2, "float noise times three"),
        ("SELL", 75, 101.15, 100.05, "option premium in paise"),
        ("BUY", 25, 48000.0, 48500.0, "BANKNIFTY lot"),
        ("BUY", 1800, 23.35, 24.4, "a NIFTY option, 1800 units"),
        ("BUY", 7, 1234.56, 1234.57, "one paisa"),
        ("SELL", 1, 1e-7, 2e-7, "tiny prices"),
        ("BUY", 3, 1e20, 1.0000000000000002e20, "large prices"),
        ("BUY", 2, 1e30, 2e30, "past the decimal range"),
        ("BUY", 10, 0.0, 5.0, "a zero entry price: no percentage"),
        ("BUY", 0, 100.0, 110.0, "zero quantity"),
        ("BUY", -5, 100.0, 110.0, "a negative quantity"),
        ("SELL", 5, -10.5, -12.25, "negative prices (commodity futures)"),
        ("BUY", 2**70, 1.5, 2.5, "a quantity past 64 bits"),
        ("BUY", 2**100, 1.5, 2.5, "a quantity past the decimal range"),
        ("BUY", 4, float("inf"), 5.0, "an infinite entry price"),
        ("BUY", 4, float("nan"), 5.0, "a NaN entry price"),
        ("SELL", 3, 5.0, float("-inf"), "an infinite exit price"),
        ("BUY", 1, 1e-29, 2e-29, "more than 28 places"),
        ("BUY", 100, 99.99, 100.01, "two paise spread"),
        ("SELL", 50, 0.05, 0.1, "the smallest tick"),
        ("BUY", 15, 333.33, 666.67, "thirds"),
        ("BUY", 1, 5e-324, 1e-323, "subnormal prices"),
        ("BUY", 9_007_199_254_740_993, 1.0, 2.0, "a quantity a float cannot hold"),
    ]
    for side, qty, entry, exit_, note in rows:
        e = JournalEntry(symbol="X", exchange="NSE", side=side, quantity=qty, entry_price=entry, exit_price=exit_)
        python = {"pnl": fnum(e.pnl), "pnl_pct": None if e.pnl_pct is None else fnum(e.pnl_pct)}
        ref = ref_pnl(side == "BUY", qty, entry, exit_)
        expected = python
        if ref is not None:
            pnl = ref
            pct = ref_pct(ref, qty, entry, ref_pnl_exact(side == "BUY", qty, entry, exit_))
            expected = {"pnl": fnum(pnl), "pnl_pct": None if pct is None else fnum(pct)}
        case(
            "entry_pnl",
            note,
            {"side": side, "quantity": plain(qty), "entry_price": fnum(entry), "exit_price": fnum(exit_)},
            python,
            register=MONEY,
            expected=expected,
        )

    for value in [
        "BUY",
        "SELL",
        "buy",
        "Sell",
        "sElL",
        "SHORT",
        "",
        " BUY",
        "BUY ",
        "ſell",
        "bUy",
        "B",
        "LONG",
        "ＢＵＹ",
    ]:
        try:
            python: Any = JournalEntry.validate_side(value)
        except ValueError:
            python = {"error": "side"}
        case("side", f"side {value!r}", value, python)

    for value in [-1, 0, 1, 2, 3, 4, 5, 6, 100, -(2**70), 2**70]:
        try:
            python = JournalEntry.validate_quality(value)
        except ValueError:
            python = {"error": "quality"}
        case("quality", f"quality {value}", plain(value), plain(python))

    for keys, note in [
        (["notes"], "notes only"),
        (["exit_price"], "exit price"),
        (["entry_price", "notes"], "entry price and notes"),
        (["quantity"], "quantity"),
        (["side"], "side"),
        (["tags", "strategy"], "tags and strategy"),
        ([], "nothing"),
        (["pnl"], "a P&L the caller sets"),
    ]:
        clears = bool(set(keys) & {"exit_price", "entry_price", "quantity", "side"})
        case("update_clears_pnl", note, keys, clears)


# ---------------------------------------------------------------------------
# ISO times
# ---------------------------------------------------------------------------

ISO_TEXTS = [
    "2026-04-07T10:00:00",
    "2026-04-07T10:00:00+05:30",
    "2026-04-07T10:00:00Z",
    "2026-04-07 10:00:00",
    "2026-04-07T10:00",
    "2026-04-07T10",
    "2026-04-07",
    "20260407",
    "20260407T101500",
    "2026-04-07T101500",
    "2026-04-07T10:00:00.5",
    "2026-04-07T10:00:00.123456",
    "2026-04-07T10:00:00.1234567",
    "2026-04-07T10:00:00,25",
    "2026-04-07T10:00:00.000001+05:30",
    "2026-04-07T10:00:00-00:00",
    "2026-04-07T10:00:00+00:00",
    "2026-04-07T10:00:00+0530",
    "2026-04-07T10:00:00+05",
    "2026-04-07T10:00:00-0330",
    "2026-04-07T10:00:00+05:30:15",
    "2026-04-07T10:00:00+05:30:15.5",
    "2026-04-07T10:00:00+053015",
    "2026-04-07T10:00:00+053015.25",
    "2026-04-07T24:00:00",
    "2026-12-31T24:00:00",
    "2026-04-07T24:00:01",
    "2026-04-07T23:59:59.999999",
    "2026-04-07T25:00:00",
    "2026-04-07T10:60:00",
    "2026-04-07T10:00:60",
    "2026-02-29T10:00:00",
    "2024-02-29T10:00:00",
    "2026-13-01",
    "2026-00-10",
    "2026-04-31",
    "0000-01-01",
    "0001-01-01T00:00:00",
    "9999-12-31T23:59:59.999999",
    "2026-W14",
    "2026W14",
    "2026-W14-2",
    "2026W142",
    "2026-W53-1",
    "2020-W53-7",
    "2026-W00-1",
    "2026-W14-8",
    "2026-W14-0",
    "2026-W142",
    "2026W14-2",
    "2026-04-07é10:00:00",
    "2026-04-07 10:00",
    "2026-04-07X10:00",
    "2026-04-07T10:00:00+24:00",
    "2026-04-07T10:00:00+23:59",
    "2026-04-07T10:00:00Z ",
    " 2026-04-07T10:00:00",
    "2026-04-07T10:00:00ZZ",
    "2026-04-07T10:00:00+",
    "2026-04-07T10:00:00+5",
    "2026-04-07T10:00:00+05:3",
    "2026-04-07T10:00:00+05:30Z",
    "2026-04-07T10:00:00.Z",
    "2026-04-07T10:00:00.",
    "2026-04-07T10.5",
    "2026-04-07T10:00.5",
    "2026-04-07T1",
    "2026-04-07T",
    "2026-04-0",
    "2026-4-07",
    "26-04-07",
    "2026/04/07",
    "2026-04-07T10:00:00 +05:30",
    "2026-04-07T10:0000",
    "2026-04-07T1000:00",
    "2026-04-07T10:00:00:00",
    "2026-04-07T١٠:00:00",
    "٢٠٢٦-04-07",
    "+026-04-07",
    "2026-+4-07",
    "2026-04-07T10:00:00-05:30",
    "2026-04-07T00:00:00+00:00:00.000001",
    "2026-04-07T10:00:00.12345678901234567890",
    "2026-04-07T10:00:00,",
    "2026-04-07t10:00:00",
    "2026-04-07T10:00:00z",
    "2026-04-07T10:00:00 ",
    "2026-04-07T10:00:00\n",
    "abcdefg",
    "1234567",
    "2026-04",
    "2026-04-07T10:00:00+05:30:15.",
    "2026-04-07T-05:30",
    "2026-04-07T+05:30",
    "2026-04-07TZ",
    "1700000000",
    "2026-04-07T10:00:00.000000",
]


def record_times() -> None:
    for text in ISO_TEXTS:
        try:
            python: Any = dt_parts(datetime.fromisoformat(text))
        except ValueError:
            python = {"error": "value"}
        case("fromisoformat", f"fromisoformat {text!r}", text, python)

    for parts in [
        (2026, 4, 7, 10, 0, 0, 0, IST),
        (2026, 4, 7, 10, 0, 0, 500000, IST),
        (2026, 4, 7, 10, 0, 0, 1, UTC),
        (2026, 4, 7, 0, 0, 0, 0, None),
        (2026, 4, 7, 10, 0, 0, 0, timezone(timedelta(hours=-3, minutes=-30))),
        (2026, 4, 7, 10, 0, 0, 0, timezone(timedelta(hours=5, minutes=30, seconds=15))),
        (2026, 4, 7, 10, 0, 0, 0, timezone(timedelta(hours=5, minutes=30, seconds=15, microseconds=500000))),
        (2026, 4, 7, 10, 0, 0, 0, timezone(-timedelta(hours=5, minutes=30, seconds=15, microseconds=1))),
        (1, 1, 1, 0, 0, 0, 0, None),
        (999, 12, 31, 23, 59, 59, 999999, timezone(timedelta(hours=23, minutes=59))),
    ]:
        d = datetime(*parts[:7], tzinfo=parts[7])
        case("isoformat", f"isoformat {d!r}", dt_parts(d), d.isoformat())

    for value in [
        0,
        1,
        1.5,
        0.0000005,
        0.0000015,
        0.0000025,
        1775536200,
        1775536200.123456,
        1775536200.9999996,
        -1.5,
        -0.0000005,
        1e11,
        -1e11,
        253402300799.999999,
        253402300800,
        -62135596800,
        -62135616600,
        1e15,
        1e20,
        float("nan"),
        float("inf"),
        float("-inf"),
        True,
        False,
        2**70,
        -(2**70),
        1700000000,
    ]:
        try:
            python = dt_parts(datetime.fromtimestamp(value, tz=IST))
        except ValueError, OSError:
            python = {"error": "value"}
        except OverflowError:
            python = {"error": "overflow"}
        case("fromtimestamp", f"fromtimestamp {value!r}", plain(value), python)


# ---------------------------------------------------------------------------
# Stored tags
# ---------------------------------------------------------------------------


def record_tags() -> None:
    from flinttrade_journal.trade_journal import _row_to_entry

    base = {
        "id": "t",
        "symbol": "X",
        "exchange": "NSE",
        "side": "BUY",
        "quantity": 1,
        "entry_price": 1.0,
        "created_at": "2026-04-07T10:00:00+05:30",
        "updated_at": "2026-04-07T10:00:00+05:30",
    }
    for raw in [
        '["options", "nifty"]',
        "[]",
        "",
        None,
        "options, nifty",
        " a , ,b ",
        "a",
        '["a", 1]',
        '"abc"',
        '{"a": 1}',
        "[1, 2]",
        '["héllo", "\\u20b9"]',
        "[",
        "null",
        "  ",
        "a,,",
        '["a", "a"]',
        "true",
    ]:
        try:
            tags: Any = _row_to_entry({**base, "tags": raw}).tags
        except Exception as exc:  # noqa: BLE001 — what the read raised is the answer
            tags = {"error": type(exc).__name__}
        case("tags_read", f"stored tags {raw!r}", raw, tags)

    for tags in [[], ["options", "nifty"], ["héllo"], ["₹", 'a"b', "back\\slash", "tab\t", "\u0001"], ["😀"], [""]]:
        case("tags_write", f"tags {tags!r}", tags, json.dumps(tags))

    for raw in [
        "2026-04-07T10:00:00+05:30",
        "2026-04-07T10:00:00",
        "2026-04-07 02:00:00",
        None,
        "garbage",
        "2026-04-07T10:00:00Z",
        "2026-04-07",
        1775536200,
        "2026-04-07T10:00:00.5-03:00",
    ]:
        from flinttrade_journal.trade_journal import _coerce_timestamp

        got = _coerce_timestamp(raw)
        case("stored_time", f"stored time {raw!r}", plain(raw), dt_parts(got))


# ---------------------------------------------------------------------------
# Stats and CSV
# ---------------------------------------------------------------------------


def _journal():
    from flinttrade_journal.trade_journal import TradeJournal

    journal = TradeJournal(":memory:", screenshots_dir=ROOT / "target" / "unused-journal-shots")
    journal.initialise()
    return journal


def _stats_dict(stats: Any) -> dict[str, Any]:
    out = stats.model_dump()
    out["by_strategy"] = [[k, fnum(v)] for k, v in stats.by_strategy.items()]
    out["by_day_of_week"] = [[k, fnum(v)] for k, v in stats.by_day_of_week.items()]
    for key in (
        "win_rate",
        "avg_pnl",
        "total_pnl",
        "best_trade_pnl",
        "worst_trade_pnl",
        "avg_setup_quality",
        "avg_execution_quality",
    ):
        out[key] = None if out[key] is None else fnum(out[key])
    return out


def _ref_stats(entries: list[dict[str, Any]], python: dict[str, Any]) -> dict[str, Any]:
    """The decimal reference: money sums exact, the same floats for the rest."""
    restored = "Restored from backup"
    closed = [e for e in entries if e["pnl"] is not None]
    scored = [e for e in closed if e["strategy"] != restored]
    out = dict(python)
    pnls = [exact(e["pnl"]) for e in closed]
    if all(p is not None for p in pnls):
        try:
            total = Decimal(0)
            for p in pnls:
                total = dop(lambda a, b: a + b, total, p)
            from decimal import ROUND_HALF_EVEN

            with localcontext(_EXACT):
                out["total_pnl"] = fnum(float(total.quantize(Decimal("0.01"), rounding=ROUND_HALF_EVEN)))
                if closed:
                    avg = (total / Decimal(len(closed))).quantize(Decimal("0.01"), rounding=ROUND_HALF_EVEN)
                    out["avg_pnl"] = fnum(float(avg))
        except NoFit:
            pass

    def bucket(rows: list[dict[str, Any]], key_of: Any) -> list[list[Any]] | None:
        sums: dict[str, Decimal] = {}
        order: list[str] = []
        for e in rows:
            key = key_of(e)
            if key is None:
                continue
            p = exact(e["pnl"] or 0.0)
            if p is None:
                return None
            if key not in sums:
                sums[key] = Decimal(0)
                order.append(key)
            try:
                sums[key] = dop(lambda a, b: a + b, sums[key], p)
            except NoFit:
                return None
        return [[k, fnum(float(sums[k]))] for k in order]

    by_strategy = bucket(scored, lambda e: e["strategy"] or "Unknown")
    if by_strategy is not None:
        out["by_strategy"] = by_strategy
    names = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]

    def day(e: dict[str, Any]) -> str | None:
        if e["entry_time"] is None:
            return None
        return names[datetime.fromisoformat(e["entry_time"]).weekday()]

    by_day = bucket(closed, day)
    if by_day is not None:
        out["by_day_of_week"] = by_day
    return out


def _entry_input(e: Any) -> dict[str, Any]:
    return {
        "pnl": None if e.pnl is None else fnum(e.pnl),
        "strategy": e.strategy,
        "entry_time": None if e.entry_time is None else e.entry_time.isoformat(),
        "setup_quality": e.setup_quality,
        "execution_quality": e.execution_quality,
    }


def record_stats_and_csv() -> None:
    from flinttrade_journal.trade_journal import JournalEntry

    t0 = datetime(2026, 4, 6, 9, 30, tzinfo=IST)  # a Monday

    def mk(i: int, **kw: Any) -> Any:
        base = {
            "symbol": f"S{i}",
            "exchange": "NSE",
            "side": "BUY",
            "quantity": 10,
            "entry_price": 100.0,
            "id": f"00000000-0000-4000-8000-{i:012d}",
            "created_at": datetime(2026, 4, 1, 9, 0, tzinfo=IST),
            "updated_at": datetime(2026, 4, 1, 9, 0, tzinfo=IST),
            "entry_time": t0 + timedelta(hours=i * 7),
        }
        base.update(kw)
        return JournalEntry(**base)

    sets: list[tuple[str, list[Any]]] = [
        ("an empty journal", []),
        ("open entries only", [mk(1), mk(2)]),
        (
            "wins and losses",
            [
                mk(1, exit_price=110.0),
                mk(2, exit_price=95.0),
                mk(3, exit_price=100.0),
                mk(4, exit_price=130.5, strategy="momentum"),
            ],
        ),
        (
            "float noise in totals",
            [mk(i, entry_price=0.1, exit_price=0.3, quantity=1, strategy="s") for i in range(1, 8)],
        ),
        ("thirds", [mk(1, exit_price=100.0 + 1 / 3), mk(2, exit_price=100.0 - 2 / 3), mk(3, exit_price=100.01)]),
        (
            "restored fills keep P&L only",
            [
                mk(1, exit_price=120.0, strategy="Restored from backup", setup_quality=1),
                mk(2, exit_price=90.0, strategy="s", setup_quality=5, execution_quality=4),
            ],
        ),
        ("only restored fills", [mk(1, exit_price=120.0, strategy="Restored from backup")]),
        (
            "quality averages",
            [
                mk(1, setup_quality=3, execution_quality=4),
                mk(2, setup_quality=4),
                mk(3, setup_quality=4, execution_quality=5, exit_price=101.0),
            ],
        ),
        (
            "weekdays over IST midnight",
            [
                mk(1, exit_price=101.0, entry_time=datetime(2026, 4, 5, 23, 59, tzinfo=IST)),
                mk(2, exit_price=102.0, entry_time=datetime(2026, 4, 6, 0, 0, tzinfo=IST)),
                mk(3, exit_price=103.0, entry_time=datetime(2026, 4, 5, 20, 0, tzinfo=UTC)),
                mk(4, exit_price=104.0, entry_time=None),
            ],
        ),
        ("ties at a half paisa", [mk(1, exit_price=100.125, quantity=1), mk(2, exit_price=100.135, quantity=1)]),
        ("win rate ties", [mk(i, exit_price=101.0 if i <= 1 else 99.0) for i in range(1, 9)]),
        ("one in three", [mk(1, exit_price=101.0), mk(2, exit_price=99.0), mk(3, exit_price=99.0)]),
        ("explicit P&L", [mk(1, pnl=1234.565, exit_price=None), mk(2, pnl=-0.005), mk(3, pnl=0.0)]),
        ("a NaN P&L", [mk(1, pnl=float("nan")), mk(2, exit_price=110.0)]),
        ("huge P&L", [mk(1, pnl=1e30), mk(2, pnl=2.5)]),
        ("SELL entries", [mk(1, side="SELL", exit_price=90.0), mk(2, side="SELL", exit_price=110.0, strategy="")]),
        ("many strategies", [mk(i, exit_price=100.0 + i, strategy=f"s{i % 3}") for i in range(1, 13)]),
        (
            "a non-ASCII note and tags",
            [
                mk(
                    1,
                    exit_price=101.0,
                    notes='₹ gain, "quoted"\nnext line',
                    tags=["héllo", "a,b"],
                    emotion_before="calm",
                    emotion_after="FOMO",
                    screenshot_path="/x/y.png",
                    risk_reward_ratio=2.5,
                    setup_quality=5,
                    execution_quality=1,
                )
            ],
        ),
        ("odd text in the CSV", [mk(1, notes="", strategy=" lead space", symbol="A\rB", exchange="N,SE", tags=[])]),
        (
            "microseconds and offsets",
            [
                mk(
                    1,
                    entry_time=datetime(2026, 4, 6, 9, 30, 0, 123, tzinfo=IST),
                    exit_time=datetime(2026, 4, 6, 15, 0, tzinfo=timezone(timedelta(hours=-5))),
                    exit_price=100.5,
                )
            ],
        ),
    ]
    for note, entries in sets:
        journal = _journal()
        for e in entries:
            journal.add_entry(e)
        listed = journal.list_entries()
        stats = journal.get_stats()
        inputs = [_entry_input(e) for e in listed]
        python = _stats_dict(stats)
        case("stats", note, inputs, python, register=MONEY, expected=_ref_stats(inputs, python))

        csv_text = journal.export_csv()
        from flinttrade_journal.trade_journal import _entry_to_row

        rows = []
        for e in listed:
            row = _entry_to_row(e)
            row = {k: (fnum(v) if isinstance(v, float) else v) for k, v in row.items()}
            rows.append(row)
        case("csv", note, rows, csv_text)
        journal.close()


# ---------------------------------------------------------------------------
# Tradebook import
# ---------------------------------------------------------------------------

FROZEN = datetime(2026, 4, 7, 11, 22, 33, 444555, tzinfo=IST)


def record_import() -> None:
    from flinttrade_journal import trade_journal as tj

    real_datetime, real_date = tj.datetime, tj.date

    class FrozenDatetime(real_datetime):  # type: ignore[misc, valid-type]
        @classmethod
        def now(cls, tz: Any = None) -> Any:  # noqa: ARG003
            return FROZEN

    class FrozenDate(real_date):  # type: ignore[misc, valid-type]
        @classmethod
        def today(cls) -> Any:
            return real_date(2026, 4, 7)

    tj.datetime, tj.date = FrozenDatetime, FrozenDate
    try:
        good = {
            "symbol": "RELIANCE",
            "exchange": "NSE",
            "action": "BUY",
            "quantity": 10,
            "price": 2500.0,
            "orderid": "OID-1",
            "timestamp": "2026-04-07T10:15:00+05:30",
            "strategy": "breakout",
        }
        rows: list[tuple[str, Any]] = [
            ("a full row", good),
            (
                "the side alias and qty, trade_price aliases",
                {"symbol": "TCS", "side": "sell", "qty": "5", "trade_price": "3700.5"},
            ),
            ("no exchange, no side, no time", {"symbol": "INFY", "quantity": 1, "price": 1.0}),
            ("a null side", {"symbol": "A", "action": None, "quantity": 1, "price": 1.0}),
            ("not a dict: int", 123),
            ("not a dict: None", None),
            ("not a dict: str", "x"),
            ("not a dict: list", [1, 2]),
            ("text quantity", {"symbol": "B", "quantity": "abc", "price": 1.0}),
            ("float quantity truncates", {"symbol": "C", "quantity": 5.9, "price": 1.0}),
            ("negative float quantity", {"symbol": "C", "quantity": -5.9, "price": 1.0}),
            ("text float quantity", {"symbol": "C", "quantity": "5.0", "price": 1.0}),
            ("spaced, underscored quantity", {"symbol": "C", "quantity": " 1_000 ", "price": 1.0}),
            ("Unicode digits", {"symbol": "C", "quantity": "٥", "price": "٢.٥"}),
            ("signed quantity", {"symbol": "C", "quantity": "+7", "price": 1.0}),
            ("bool quantity", {"symbol": "C", "quantity": True, "price": 2.0}),
            ("NaN quantity", {"symbol": "C", "quantity": float("nan"), "price": 2.0}),
            ("zero quantity", {"symbol": "C", "quantity": 0, "price": 2.0}),
            ("zero price", {"symbol": "C", "quantity": 1, "price": 0}),
            ("text zero price", {"symbol": "C", "quantity": 1, "price": "0.0"}),
            ("NaN price", {"symbol": "C", "quantity": 1, "price": float("nan")}),
            ("text NaN price", {"symbol": "C", "quantity": 1, "price": "nan"}),
            ("text infinite price", {"symbol": "C", "quantity": 1, "price": "-inf"}),
            ("list price", {"symbol": "C", "quantity": 1, "price": [1]}),
            ("dict quantity", {"symbol": "C", "quantity": {"a": 1}, "price": 1.0}),
            ("empty symbol", {"symbol": "", "quantity": 1, "price": 1.0}),
            ("int symbol", {"symbol": 500325, "quantity": 1, "price": 1.0}),
            ("float symbol", {"symbol": 1.5, "quantity": 1, "price": 1.0}),
            ("bool symbol", {"symbol": True, "quantity": 1, "price": 1.0}),
            ("False symbol", {"symbol": False, "quantity": 1, "price": 1.0}),
            ("exchange int", {"symbol": "D", "exchange": 1, "quantity": 1, "price": 1.0}),
            ("side ſell", {"symbol": "D", "action": "ſell", "quantity": 1, "price": 1.0}),
            ("side short", {"symbol": "D", "action": "short", "quantity": 1, "price": 1.0}),
            ("side int", {"symbol": "D", "action": 5, "quantity": 1, "price": 1.0}),
            ("epoch int time", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": 1775536200}),
            ("epoch float time", {"symbol": "E", "quantity": 1, "price": 1.0, "time": 1775536200.5}),
            ("order_time naive", {"symbol": "E", "quantity": 1, "price": 1.0, "order_time": "2026-04-07 09:15:00"}),
            (
                "a time Python cannot read",
                {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": "07/04/2026 09:15"},
            ),
            ("a UTC time", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": "2026-04-06T22:00:00Z"}),
            ("a bool time", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": True}),
            ("a NaN time", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": float("nan")}),
            ("a time far out of range", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": 1e15}),
            ("a time past time_t", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": 1e20}),
            ("a list time", {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": [2026]}),
            (
                "empty time falls through",
                {"symbol": "E", "quantity": 1, "price": 1.0, "timestamp": "", "time": "2026-04-07T09:20:00"},
            ),
            ("product as strategy", {"symbol": "F", "quantity": 1, "price": 1.0, "product": "MIS"}),
            ("int strategy", {"symbol": "F", "quantity": 1, "price": 1.0, "strategy": 7}),
            ("int orderid", {"symbol": "F", "quantity": 1, "price": 1.0, "orderid": 12345}),
            ("None orderid", {"symbol": "F", "quantity": 1, "price": 1.0, "orderid": None}),
            ("list orderid", {"symbol": "F", "quantity": 1, "price": 1.0, "orderid": ["a", 1]}),
            ("float orderid", {"symbol": "F", "quantity": 1, "price": 1.0, "orderid": 1e16}),
            ("quantity past 64 bits", {"symbol": "G", "quantity": 2**70, "price": 1.0}),
            ("infinite quantity", {"symbol": "G", "quantity": float("inf"), "price": 1.0}),
            ("huge text quantity", {"symbol": "G", "quantity": "1" * 30, "price": 1.0}),
            ("price as int", {"symbol": "H", "quantity": 2, "price": 2501}),
            ("price with spaces", {"symbol": "H", "quantity": 2, "price": " 12.5\n"}),
            ("price 1_0.5", {"symbol": "H", "quantity": 2, "price": "1_0.5"}),
        ]
        for note, row in rows:
            journal = _journal()
            try:
                created = journal.import_from_tradebook([row])
            except Exception as exc:  # noqa: BLE001 — what the import raised is the answer
                python: Any = {"error": type(exc).__name__}
            else:
                if created:
                    e = journal.get_entry(created[0])
                    python = {
                        "symbol": e.symbol,
                        "exchange": e.exchange,
                        "side": e.side,
                        "quantity": plain(e.quantity),
                        "entry_price": fnum(e.entry_price),
                        "entry_time": dt_parts(e.entry_time),
                        "strategy": e.strategy,
                        "notes": e.notes,
                        "tags": e.tags,
                    }
                else:
                    python = "skipped"
            journal.close()
            case("import_row", note, plain(row), python)
    finally:
        tj.datetime, tj.date = real_datetime, real_date


# ---------------------------------------------------------------------------
# Daily notes and screenshots
# ---------------------------------------------------------------------------


def record_notes_and_screenshots() -> None:
    from flinttrade_journal.journal_routes import _valid_note_date
    from flinttrade_journal.trade_journal import TradeJournal

    for text in [
        "2026-04-07",
        "2026-02-29",
        "2024-02-29",
        "2026-13-01",
        "2026-04-7",
        "2026-04-07\n",
        "２０２６-04-07",
        "2026-04-07T00:00",
        "0000-01-01",
        "0001-01-01",
        "9999-12-31",
        "abcd-ef-gh",
        "",
        "2026-00-00",
        "2026-4-007",
    ]:
        case("note_date", f"note date {text!r}", text, _valid_note_date(text))

    for content in [
        "",
        "one",
        "two words",
        "  spaced\tout\nlines  ",
        "a" * 130,
        "é" * 125,
        "😀" * 121,
        "word nbsp",
        "x y　z",
        "\u001cfile\u001dsep",
        "a​b",
        "line sep",
    ]:
        journal = _journal()
        journal.upsert_daily_note("2026-04-07", content)
        listed = journal.list_daily_notes()
        python = None if not listed else {"word_count": listed[0]["word_count"], "preview": listed[0]["preview"]}
        case("note_listing", f"note {content[:20]!r}", content, python)
        journal.close()

    def url(data: bytes, kind: str = "image/png") -> str:
        return f"data:{kind};base64," + base64.b64encode(data).decode("ascii")

    two_mib = 2 * 1024 * 1024
    inputs = [
        url(b"png-bytes"),
        url(b"jpg", "image/jpeg"),
        url(b"webp", "image/webp"),
        url(b"gif", "image/gif"),
        url(b"x", "image/svg+xml"),
        url(b"x", "image/PNG"),
        url(b"x", "text/plain"),
        "https://example.invalid/x.png",
        "data:image/png;base64,",
        "data:image/png;base64,YQ=",
        "data:image/png;base64,YQ",
        "data:image/png;base64,YQ===",
        "data:image/png;base64,YQ==YQ==",
        "data:image/png;base64,Y Q==",
        "data:image/png;base64,=YQ=",
        "data:image/png;base64,YW=j",
        "data:image/png;base64,YQ==\n",
        "data:image/png;base64,YWJj",
        "data:image/png;base64,YW-j",
        "data:image/png;base64,YW_j",
        "data:image/png,YWJj",
        "image/png;base64,YWJj",
        "data:image/png;base64,YWJj;base64,YWJj",
        "data:;base64,YWJj",
        "DATA:image/png;base64,YWJj",
        "data:image/png;charset=x;base64,YWJj",
        "data:image/png;base64,YWI",
        "data:image/png;base64,YWI=",
        "data:image/png;base64,YWJjZA==",
        "data:image/png;base64,AA==",
        "data:image/png;base64,é===",
        url(b"\x00" * two_mib),
        url(b"\x00" * (two_mib + 1)),
        url(bytes(range(256)) * 3),
    ]
    big_b64 = ((two_mib + 2) // 3) * 4
    inputs.append("data:image/png;base64," + "A" * (big_b64 + 4))
    inputs.append("data:image/png;base64," + "A" * big_b64)
    for data_url in inputs:
        try:
            content_type, blob = TradeJournal._decode_screenshot_data_url(data_url)
        except ValueError as exc:
            python: Any = {"error": str(exc)}
        else:
            python = {"content_type": content_type, "size": len(blob), "sha256": hashlib.sha256(blob).hexdigest()}
        shown = data_url if len(data_url) < 200 else f"{data_url[:60]}... ({len(data_url)} chars)"
        case(
            "screenshot_data_url",
            f"data URL {shown!r}",
            data_url
            if len(data_url) < 4096
            else {"prefix": data_url[:22], "repeat": data_url[22], "count": len(data_url) - 22}
            if len(set(data_url[22:])) == 1
            else {"png_zero_bytes": len(base64.b64decode(data_url[22:]))},
            python,
        )

    for key in ["trade-1", "", "k" * 300, "k" * 301, "é" * 300, "é" * 301, " ", "😀" * 300]:
        ok = bool(key) and len(key) <= 300
        case("screenshot_trade_key", f"trade key of {len(key)} chars", key, ok)

    for data in [b"", b"a", b"ab", b"abc", bytes(range(256)), b"\xff\xfe\xfd"]:
        case("base64_encode", f"encode {len(data)} bytes", data.hex(), base64.b64encode(data).decode("ascii"))


# ---------------------------------------------------------------------------
# Order analytics
# ---------------------------------------------------------------------------


def _analytics_answer(orders: Any) -> Any:
    from flinttrade_journal.order_analytics import OrderAnalytics

    a = OrderAnalytics(orders)
    out: dict[str, Any] = {}
    for name, fn in [
        ("fill_rate", lambda: fnum(a.fill_rate())),
        ("average_slippage", lambda: fnum(a.average_slippage())),
        ("execution_speed", lambda: {k: fnum(v) for k, v in a.execution_speed().items()}),
        ("rejection_analysis", lambda: [[k, v] for k, v in a.rejection_analysis().items()]),
        ("by_hour", lambda: [[h, {k: fnum(v) for k, v in s.items()}] for h, s in a.by_hour().items()]),
        ("by_symbol", lambda: [[sym, {k: fnum(v) for k, v in s.items()}] for sym, s in a.by_symbol().items()]),
        (
            "summary",
            lambda: {
                k: (fnum(v) if isinstance(v, float) else [list(t) for t in v] if k == "top_rejection_reasons" else v)
                for k, v in a.summary().model_dump().items()
            },
        ),
    ]:
        try:
            out[name] = fn()
        except Exception as exc:  # noqa: BLE001 — what the method raised is the answer
            out[name] = {"error": type(exc).__name__}
    return out


def _order(**kw: Any) -> dict[str, Any]:
    o = {
        "status": "complete",
        "price": 100.0,
        "average_price": 100.0,
        "quantity": 10,
        "symbol": "NIFTY",
        "action": "BUY",
        "order_timestamp": "2026-04-09T09:15:00",
        "fill_timestamp": "2026-04-09T09:15:01",
    }
    o.update(kw)
    return {k: v for k, v in o.items() if v is not _DROP}


_DROP = object()


def record_analytics() -> None:
    base = datetime(2026, 4, 9, 9, 15, tzinfo=IST).timestamp()
    sets: list[tuple[str, Any]] = [
        ("no orders", []),
        ("one filled order", [_order()]),
        (
            "status spellings",
            [
                _order(status=s)
                for s in [
                    "complete",
                    "FILLED",
                    " Traded ",
                    "rejected",
                    "CANCELLED",
                    "cancelled_by_exchange",
                    "error",
                    "open",
                    "pending",
                    "",
                ]
            ],
        ),
        (
            "filled by quantity",
            [
                _order(status="open", filled_quantity=10),
                _order(status="open", filled_quantity=5),
                _order(status="open", fill_quantity=12, quantity=12),
                _order(status="x", quantity=0, filled_quantity=0),
            ],
        ),
        (
            "slippage both sides",
            [
                _order(price=100.0, average_price=100.5),
                _order(action="SELL", price=100.0, average_price=99.5),
                _order(transaction_type="S", action=_DROP, price=200.0, average_price=201.0),
                _order(action="b", price=50.0, average_price=50.25),
                _order(price=0.0, average_price=1.0),
                _order(price=None),
                _order(average_price=None),
                _order(price="101.5", average_price="101.75"),
            ],
        ),
        (
            "slippage only when filled",
            [_order(status="rejected", price=100.0, average_price=150.0), _order(price=100.0, average_price=100.1)],
        ),
        ("a spread of latencies", [_order(order_timestamp=base, fill_timestamp=base + i * 0.37) for i in range(1, 30)]),
        (
            "101 latencies for the percentiles",
            [_order(order_timestamp=base, fill_timestamp=base + (i * 7919 % 101) / 10) for i in range(101)],
        ),
        (
            "negative latency dropped",
            [
                _order(order_timestamp=base + 5, fill_timestamp=base),
                _order(order_timestamp=base, fill_timestamp=base + 1),
            ],
        ),
        (
            "time formats",
            [
                _order(order_timestamp="2026-04-09T09:15:00.250", fill_timestamp="2026-04-09 09:15:01.5"),
                _order(order_timestamp="2026-04-09 09:15:00", fill_timestamp="2026-04-09 09:15:02"),
                _order(order_timestamp="2026-04-09T09:15:00+05:30", fill_timestamp="2026-04-09T09:15:02Z"),
                _order(order_timestamp="", fill_timestamp=None),
                _order(order_timestamp=" 2026-04-09T09:15:00 ", fill_timestamp="2026-04-09T09:15:03"),
                _order(order_timestamp=True, fill_timestamp=3),
                _order(order_timestamp="2026-04-09T09:15:00.1234567"),
            ],
        ),
        (
            "hours in IST from epochs",
            [
                _order(
                    order_timestamp=base + h * 3600,
                    status="complete" if h % 2 else "rejected",
                    rejection_reason=f"r{h % 3}",
                )
                for h in range(-10, 16)
            ],
        ),
        (
            "hours from naive text",
            [
                _order(
                    order_timestamp=f"2026-04-09T{h:02d}:05:00",
                    fill_timestamp=_DROP,
                    status="complete" if h % 3 else "open",
                )
                for h in range(24)
            ],
        ),
        ("hour from the fill time", [_order(order_timestamp=None, fill_timestamp=base + 3600)]),
        (
            "rejection reasons",
            [
                _order(status="rejected", rejection_reason=r)
                for r in ["Margin", "Margin", " RMS ", "Freeze", "Freeze", "Freeze", "a", "b", "c", "d"]
            ]
            + [
                _order(status="rejected", rejection_reason=_DROP, status_message="from message"),
                _order(status="error", rejection_reason=_DROP),
            ],
        ),
        (
            "rejection reason types",
            [_order(status="rejected", rejection_reason=None), _order(status="rejected", rejection_reason=5)],
        ),
        (
            "symbols",
            [
                _order(symbol="nifty "),
                _order(symbol="BANKNIFTY", status="open"),
                _order(symbol=_DROP, tradingsymbol="reliance"),
                _order(symbol=_DROP),
                _order(symbol="NIFTY", filled_quantity=7.5),
                _order(symbol=12),
            ],
        ),
        ("ties for best and worst hour", [_order(order_timestamp=base + h * 3600) for h in (0, 1, 2)]),
        (
            "all orders unfilled",
            [_order(status="open", order_timestamp=base), _order(status="rejected", order_timestamp=base + 7200)],
        ),
        (
            "text numbers",
            [_order(quantity="10", filled_quantity="10", status="open"), _order(quantity="abc", status="open")],
        ),
        ("None quantity", [_order(quantity=None, status="open")]),
        ("non-dict order", [_order(), [1, 2]]),
        (
            "NaN prices",
            [_order(price=float("nan"), average_price=100.0), _order(price=100.0, average_price=float("inf"))],
        ),
        ("huge epoch", [_order(order_timestamp=1e20)]),
        ("status not text", [_order(status=None), _order(status=3)]),
    ]
    for note, orders in sets:
        set_tz("UTC")
        python = _analytics_answer(orders)
        set_tz("Asia/Kolkata")
        expected = _analytics_answer(orders)
        set_tz("UTC")
        case("analytics", note, plain(orders), python, register=NAIVE, expected=expected)


# ---------------------------------------------------------------------------
# P&L tracker and trade logger
# ---------------------------------------------------------------------------


def _ref_sum(terms: list[tuple[Any, Any, Any]]) -> Decimal | None:
    """Sum of ``(a - b) * q`` in exact decimals, or ``None`` where any step does not fit."""
    total = Decimal(0)
    try:
        for a, b, q in terms:
            da, db, dq = exact(a), exact(b), exact(q)
            if da is None or db is None or dq is None:
                return None
            total = dop(lambda x, y: x + y, total, dop(lambda x, y: x * y, dop(lambda x, y: x - y, da, db), dq))
    except NoFit:
        return None
    return total


def record_tracker() -> None:
    from flinttrade_journal.pnl_tracker import PnLTracker

    sets: list[tuple[str, Any, Any, Any]] = [
        ("nothing", [], [], {}),
        (
            "closed trades both sides",
            [
                {"action": "BUY", "quantity": 10, "entry_price": 2500.0, "exit_price": 2520.0},
                {"action": "sell", "quantity": 5, "entry_price": 100.0, "exit_price": 90.5},
                {"action": "SELL", "quantity": 0, "entry_price": 1.0, "exit_price": 2.0},
                {"quantity": 3, "entry_price": 10.0, "exit_price": 11.0},
                {"action": "BUY", "quantity": 1, "entry_price": None, "exit_price": 2.0},
                {"action": "BUY", "quantity": 1, "exit_price": 2.0},
            ],
            [],
            {},
        ),
        ("float noise", [{"action": "BUY", "quantity": 1, "entry_price": 0.1, "exit_price": 0.3}] * 7, [], {}),
        (
            "open positions",
            [],
            [
                {"symbol": "INFY", "exchange": "NSE", "quantity": 5, "average_price": 1800.0},
                {"symbol": "TCS", "exchange": "NSE", "quantity": -3, "average_price": 3700.0},
                {"symbol": "SBIN", "exchange": "NSE", "quantity": 0, "average_price": 600.0},
                {"symbol": "WIPRO", "exchange": "NSE", "quantity": 2, "average_price": 0.0},
                {"symbol": "HDFC", "exchange": "NSE", "quantity": 2, "average_price": 1500.0},
                {"symbol": "ITC", "quantity": 4, "average_price": 400.1},
            ],
            {"NSE:INFY": 1820.0, "TCS": 3650.5, "SBIN": 610.0, "NSE:WIPRO": 300.0, "ITC": 400.3},
        ),
        (
            "a zero LTP falls back to the bare symbol",
            [],
            [{"symbol": "X", "exchange": "NSE", "quantity": 1, "average_price": 10.0}],
            {"NSE:X": 0.0, "X": 12.0},
        ),
        (
            "text numbers",
            [{"action": "BUY", "quantity": "2", "entry_price": "10.5", "exit_price": "11.25"}],
            [{"symbol": "Y", "exchange": "NSE", "quantity": "1.5", "average_price": "100"}],
            {"Y": "101.5"},
        ),
        ("fractional quantity", [{"action": "BUY", "quantity": 2.5, "entry_price": 10.0, "exit_price": 10.1}], [], {}),
        ("bad quantity", [{"action": "BUY", "quantity": "abc", "entry_price": 1.0, "exit_price": 2.0}], [], {}),
        ("None quantity", [{"action": "BUY", "quantity": None, "entry_price": 1.0, "exit_price": 2.0}], [], {}),
        ("NaN price", [{"action": "BUY", "quantity": 1, "entry_price": float("nan"), "exit_price": 2.0}], [], {}),
        (
            "huge prices",
            [
                {"action": "BUY", "quantity": 1, "entry_price": 1e30, "exit_price": 2e30},
                {"action": "BUY", "quantity": 1, "entry_price": 1.0, "exit_price": 2.0},
            ],
            [],
            {},
        ),
        (
            "action not text",
            [
                {"action": 1, "quantity": 1, "entry_price": 1.0, "exit_price": 2.0},
                {"action": None, "quantity": 1, "entry_price": 1.0, "exit_price": 2.0},
            ],
            [],
            {},
        ),
        (
            "both books",
            [{"action": "BUY", "quantity": 75, "entry_price": 101.15, "exit_price": 100.05}],
            [{"symbol": "NIFTY", "exchange": "NFO", "quantity": 75, "average_price": 101.15}],
            {"NFO:NIFTY": 99.95},
        ),
    ]
    for note, trades, positions, ltp in sets:
        tracker = PnLTracker()
        try:
            p = tracker.update(trades, positions, ltp)
        except Exception as exc:  # noqa: BLE001 — what update raised is the answer
            python: Any = {"error": type(exc).__name__}
            expected = python
        else:
            python = {
                "realized": fnum(p.realized_pnl),
                "unrealized": fnum(p.unrealized_pnl),
                "total": fnum(p.total_pnl),
                "trade_count": p.trade_count,
            }
            expected = dict(python)
            realized_terms = []
            for t in trades:
                entry, exit_ = t.get("entry_price"), t.get("exit_price")
                qty = float(t.get("quantity", 0))
                if entry is not None and exit_ is not None and qty > 0:
                    buy = str(t.get("action", "BUY")).upper() == "BUY"
                    a, b = (float(exit_), float(entry)) if buy else (float(entry), float(exit_))
                    realized_terms.append((a, b, qty))
            unreal_terms = []
            for pos in positions:
                qty = float(pos.get("quantity", 0))
                avg = float(pos.get("average_price", 0.0))
                if qty == 0:
                    continue
                key = f"{pos.get('exchange', '')}:{pos.get('symbol', '')}"
                ltp_v = ltp.get(key) or ltp.get(str(pos.get("symbol", "")))
                if ltp_v is not None and avg > 0:
                    unreal_terms.append((float(ltp_v), avg, qty))
            r, u = _ref_sum(realized_terms), _ref_sum(unreal_terms)
            if r is not None:
                expected["realized"] = fnum(float(r))
            if u is not None:
                expected["unrealized"] = fnum(float(u))
            if r is not None and u is not None:
                with localcontext(_EXACT):
                    expected["total"] = fnum(float(r + u))
            else:
                rf = float(r) if r is not None else p.realized_pnl
                uf = float(u) if u is not None else p.unrealized_pnl
                expected["total"] = fnum(rf + uf)
        case(
            "tracker",
            note,
            {"trades": plain(trades), "positions": plain(positions), "ltp": plain(ltp)},
            python,
            register=MONEY,
            expected=expected,
        )

    for totals in [[], [1.0], [1.0, -2.5, 3.25], [float("nan"), 1.0], [1.0, float("nan")], [0.0, -0.0]]:
        tracker = PnLTracker()
        for t in totals:
            from flinttrade_journal.pnl_tracker import PnLPoint

            tracker._series.append(
                PnLPoint(timestamp=0.0, realized_pnl=t, unrealized_pnl=0.0, total_pnl=t, trade_count=1)
            )
        s = tracker.get_summary()
        case(
            "tracker_summary",
            f"totals {totals!r}",
            [fnum(t) for t in totals],
            {k: fnum(v) if isinstance(v, float) else v for k, v in s.items()},
        )


def record_logger() -> None:
    from flinttrade_journal.trade_logger import TradeLogger, TradeSummary

    for action, qty, entry, exit_ in [
        ("BUY", 10, 2500.0, 2520.0),
        ("SELL", 10, 2520.0, 2500.0),
        ("buy", 10, 2500.0, 2480.0),
        ("sell", 3, 0.1, 0.3),
        ("BUY", 1, 0.1, 0.3),
        ("Short", 2, 10.0, 9.0),
        ("ſell", 2, 10.0, 9.0),
        ("BUY", 2, 1e30, 2e30),
        ("BUY", 2, float("nan"), 1.0),
    ]:
        python = TradeLogger.calculate_pnl(action, qty, entry, exit_)
        ref = ref_pnl(action.upper() == "BUY", qty, entry, exit_)
        case(
            "logger_pnl",
            f"{action} {qty} {entry} -> {exit_}",
            {"action": action, "quantity": qty, "entry_price": fnum(entry), "exit_price": fnum(exit_)},
            fnum(python),
            register=MONEY,
            expected=fnum(ref) if ref is not None else fnum(python),
        )

    class Storage:
        def __init__(self, trades: list[dict[str, Any]]) -> None:
            self.trades = trades
            self.inserted: dict[str, Any] = {}

        def get_trades_by_strategy(self, *_: Any) -> list[dict[str, Any]]:
            return self.trades

        def upsert_daily_summary(self, **_: Any) -> None:
            return None

        def insert_trade(self, **kw: Any) -> None:
            self.inserted = kw

    for price, expected_price in [
        (2500.0, 2499.5),
        (2500.0, None),
        (0.0, 10.0),
        (-1.0, 10.0),
        (100.1, 100.3),
        (10.0, 10.0),
        (1e30, 1.0),
        (float("nan"), 1.0),
    ]:
        storage = Storage([])
        TradeLogger(storage).log_trade(
            orderid="1",
            symbol="X",
            exchange="NSE",
            action="BUY",
            quantity=1,
            price=price,
            expected_price=expected_price,
        )
        slip = storage.inserted["slippage"]
        ref = None
        if expected_price is not None and price > 0:
            a, b = exact(price), exact(expected_price)
            if a is not None and b is not None:
                try:
                    ref = abs(dop(lambda x, y: x - y, a, b))
                except NoFit:
                    ref = None
        exp = slip if ref is None else float(ref)
        case(
            "logger_slippage",
            f"fill {price} expected {expected_price}",
            {"price": fnum(price), "expected": None if expected_price is None else fnum(expected_price)},
            None if slip is None else fnum(slip),
            register=MONEY,
            expected=None if exp is None else fnum(exp),
        )

    sets: list[tuple[str, list[dict[str, Any]]]] = [
        ("no trades", []),
        (
            "wins, losses and opens",
            [
                {"pnl": 100.0, "fees": 20.0},
                {"pnl": -50.0, "fees": 20.0},
                {"pnl": None, "fees": 5.0},
                {"pnl": 0.0},
                {"pnl": 30.5, "fees": None},
            ],
        ),
        ("a drawdown", [{"pnl": 100.0}, {"pnl": -30.0}, {"pnl": -40.0}, {"pnl": 20.0}, {"pnl": -90.0}, {"pnl": 200.0}]),
        ("losses from the start", [{"pnl": -10.0}, {"pnl": -5.0}]),
        ("float noise", [{"pnl": 0.1, "fees": 0.1}, {"pnl": 0.2, "fees": 0.2}, {"pnl": 0.3}]),
        ("NaN P&L", [{"pnl": float("nan")}, {"pnl": 1.0}]),
        ("huge P&L", [{"pnl": 1e30}, {"pnl": 1.0, "fees": 0.5}]),
    ]
    for note, trades in sets:
        summary = TradeLogger(Storage(trades)).compute_daily_summary("2026-03-16", "Flint")
        python = {
            "total_trades": summary.total_trades,
            "winning_trades": summary.winning_trades,
            "losing_trades": summary.losing_trades,
            "gross_pnl": fnum(summary.gross_pnl),
            "fees": fnum(summary.fees),
            "net_pnl": fnum(summary.net_pnl),
            "max_drawdown": fnum(summary.max_drawdown),
            "win_rate": fnum(summary.win_rate),
            "avg_pnl_per_trade": fnum(summary.avg_pnl_per_trade),
        }
        expected = dict(python)
        pnls = [exact(t["pnl"]) for t in trades if t.get("pnl") is not None]
        fees = [exact(t["fees"]) for t in trades if t.get("fees") is not None]
        if all(p is not None for p in pnls + fees):
            try:
                gross = Decimal(0)
                run = peak = dd = Decimal(0)
                for p in pnls:
                    gross = dop(lambda a, b: a + b, gross, p)
                    run = dop(lambda a, b: a + b, run, p)
                    peak = max(peak, run)
                    dd = max(dd, dop(lambda a, b: a - b, peak, run))
                fee_total = Decimal(0)
                for f in fees:
                    fee_total = dop(lambda a, b: a + b, fee_total, f)
                net = dop(lambda a, b: a - b, gross, fee_total)
                expected.update(
                    {
                        "gross_pnl": fnum(float(gross)),
                        "fees": fnum(float(fee_total)),
                        "net_pnl": fnum(float(net)),
                        "max_drawdown": fnum(float(dd)),
                    }
                )
                if trades:
                    with localcontext(Context(prec=60)):
                        expected["avg_pnl_per_trade"] = fnum(float(net / Decimal(len(trades))))
            except NoFit:
                pass
        case("logger_summary", note, plain(trades), python, register=MONEY, expected=expected)

    for total, winning in [(0, 0), (3, 1), (8, 1), (7, 7)]:
        s = TradeSummary(trade_date=date(2026, 3, 16), strategy="x", total_trades=total, winning_trades=winning)
        case("logger_win_rate", f"{winning} of {total}", [total, winning], fnum(s.win_rate))


# ---------------------------------------------------------------------------
# Routes
# ---------------------------------------------------------------------------

_UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")
_NOW = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:\+05:30)")


def record_routes(scratch: Path, *, rust_answers: bool = False) -> None:
    from flask import Flask

    from flinttrade_journal import journal_routes
    from flinttrade_journal.order_analytics import order_analytics_bp
    from flinttrade_journal.trade_journal import TradeJournal

    set_tz("Asia/Kolkata")
    journal = TradeJournal(":memory:", screenshots_dir=scratch / "journal_screenshots")
    journal.initialise()
    app = Flask("vectors")
    # Not TESTING: an error the view does not catch answers 500, as in production.
    journal_routes.init_journal_routes(journal)
    app.register_blueprint(journal_routes.journal_bp)
    app.register_blueprint(order_analytics_bp, url_prefix="/api/v1")
    client = app.test_client()

    names: dict[str, str] = {}
    started = datetime.now(IST)

    def mask(text: str) -> str:
        def uid(m: re.Match[str]) -> str:
            return names.setdefault(m.group(0), f"<id{len(names) + 1}>")

        text = _UUID.sub(uid, text)

        def now(m: re.Match[str]) -> str:
            try:
                when = datetime.fromisoformat(m.group(0))
            except ValueError:
                return m.group(0)
            return "<now>" if abs((when - started).total_seconds()) < 3600 else m.group(0)

        return _NOW.sub(now, text)

    exchanges: list[dict[str, Any]] = []

    def call(method: str, path: str, *, body: Any = None, raw: str | None = None, note: str = "") -> Any:
        path = path.format(**{k[1:-1]: v for v, k in names.items()}) if "{" in path else path
        kwargs: dict[str, Any] = {}
        if raw is not None:
            kwargs["data"] = raw
            kwargs["content_type"] = "application/json"
        elif body is not None:
            kwargs["json"] = body
        resp = client.open(path, method=method, **kwargs)
        text = resp.get_data(as_text=True)
        exchanges.append(
            {
                "note": note,
                "method": method,
                "path": mask_path(path),
                "body": body,
                "raw": raw,
                "status": resp.status_code,
                "content_type": resp.headers.get("Content-Type"),
                "disposition": resp.headers.get("Content-Disposition"),
                "response": mask(text),
            }
        )
        return resp.get_json(silent=True)

    def mask_path(path: str) -> str:
        return _UUID.sub(lambda m: "{" + names.setdefault(m.group(0), f"<id{len(names) + 1}>")[1:-1] + "}", path)

    entry = {
        "symbol": "BANKNIFTY",
        "exchange": "NFO",
        "side": "buy",
        "quantity": 25,
        "entry_price": 48000.0,
        "exit_price": 48500.0,
        "strategy": "momentum",
        "tags": ["breakout", "trending"],
        "notes": "Clean breakout above resistance.",
        "setup_quality": 4,
        "entry_time": "2026-04-06T09:20:00+05:30",
    }
    j = "/api/v1/journal"
    call("GET", f"{j}/entries", note="empty list")
    call("GET", f"{j}/stats", note="empty stats")
    call("GET", f"{j}/export", note="empty export")
    first = call("POST", f"{j}/entries", body=entry, note="create")
    call(
        "POST",
        f"{j}/entries",
        body={
            **entry,
            "symbol": "RELIANCE",
            "exchange": "NSE",
            "side": "SELL",
            "quantity": 10,
            "entry_price": 2900.55,
            "exit_price": 2880.1,
            "strategy": "fade",
            "tags": ["reversal"],
            "notes": "faded the gap up",
            "setup_quality": None,
            "execution_quality": 2,
            "entry_time": "2026-04-07T02:00:00+05:30",
            "exit_time": "2026-04-07T03:00:00Z",
            "emotion_before": "calm",
        },
        note="create a SELL",
    )
    call(
        "POST",
        f"{j}/entries",
        body={
            **entry,
            "symbol": "INFY",
            "exit_price": None,
            "tags": [],
            "notes": None,
            "entry_time": "2026-04-08T15:29:59.5",
            "quantity": "7",
            "entry_price": "1500.25",
        },
        note="create open, naive time, text numbers",
    )
    call(
        "POST",
        f"{j}/entries",
        body={
            **entry,
            "symbol": "TCS",
            "entry_price": 0.1,
            "exit_price": 0.3,
            "quantity": 3,
            "entry_time": "2026-04-09T10:00:00+05:30",
            "strategy": "Restored from backup",
            "pnl": None,
        },
        note="create with float noise, restored",
    )
    call(
        "POST",
        f"{j}/entries",
        body={
            **entry,
            "symbol": "SBIN",
            "pnl": 123.456,
            "pnl_pct": 1.5,
            "exit_price": 601.0,
            "entry_time": "2026-04-10T11:00:00+05:30",
            "id": "attacker",
            "created_at": "1999-01-01",
        },
        note="caller P&L kept, id ignored",
    )
    for bad, note in [
        ([], "a list body"),
        ({**entry, "side": "SHORT"}, "a bad side"),
        ({**entry, "setup_quality": 0}, "quality 0"),
        ({**entry, "setup_quality": 6}, "quality 6"),
        ({**entry, "quantity": "abc"}, "text quantity"),
        ({k: v for k, v in entry.items() if k != "symbol"}, "no symbol"),
        ({**entry, "entry_time": "yesterday"}, "bad time"),
        ({**entry, "tags": "a,b"}, "tags as text"),
        ({**entry, "quantity": 2.5}, "fractional quantity"),
    ]:
        call("POST", f"{j}/entries", body=bad, note=f"refused: {note}")
    call("POST", f"{j}/entries", raw="{not json", note="refused: not JSON")
    call("GET", f"{j}/entries", note="list all")
    for query in [
        "symbol=RELIANCE",
        "strategy=momentum",
        "side=sell",
        "tags=breakout",
        "tags=breakout,trending",
        "tags=breakout,reversal",
        "tags=%20,",
        "start_date=2026-04-07",
        "end_date=2026-04-07",
        "start_date=2026-04-07&end_date=2026-04-08",
        "limit=2",
        "limit=2&offset=2",
        "limit=0",
        "limit=5000",
        "offset=-3",
        "limit=abc",
        "limit=1.5",
        "symbol=&strategy=",
    ]:
        call("GET", f"{j}/entries?{query}", note=f"list {query}")
    eid = first["data"]["id"]
    names.setdefault(eid, f"<id{len(names) + 1}>")
    key = names[eid][1:-1]
    call("GET", f"{j}/entries/{{{key}}}", note="get")
    call("GET", f"{j}/entries/ghost", note="get missing")
    call("PATCH", f"{j}/entries/{{{key}}}", body={"notes": "revised"}, note="patch notes")
    call("PATCH", f"{j}/entries/{{{key}}}", body={"side": "sell"}, note="patch side flips P&L")
    call(
        "PATCH",
        f"{j}/entries/{{{key}}}",
        body={"exit_price": 48100.35, "quantity": 30},
        note="patch price and quantity",
    )
    call("PATCH", f"{j}/entries/{{{key}}}", body={"setup_quality": 9}, note="patch refused")
    call(
        "PATCH",
        f"{j}/entries/{{{key}}}",
        body={"id": "x", "created_at": "1999-01-01", "tags": ["breakout", "breakout", ""]},
        note="patch tags, immutable keys dropped",
    )
    call("PATCH", f"{j}/entries/{{{key}}}", body=["x"], note="patch a list")
    call("PATCH", f"{j}/entries/ghost", body={"notes": "x"}, note="patch missing")
    for q in [
        "breakout",
        "gap",
        "RELIANCE",
        "fade",
        "nifty OR reliance",
        '"unterminated',
        "AND OR",
        "",
        "   ",
        "momentum",
        "breakout&limit=0",
        "breakout&limit=x",
    ]:
        call("GET", f"{j}/search?q={q}", note=f"search {q!r}")
    call("GET", f"{j}/stats", note="stats")
    call("GET", f"{j}/stats?start_date=2026-04-07&end_date=2026-04-09", note="stats in a range")
    call("GET", f"{j}/export", note="export")
    call("GET", f"{j}/export?start_date=2026-04-08", note="export from a day")
    call(
        "POST",
        f"{j}/import",
        body={
            "trades": [
                {
                    "symbol": "HDFCBANK",
                    "exchange": "NSE",
                    "action": "BUY",
                    "quantity": 4,
                    "price": 1650.5,
                    "orderid": "A1",
                    "timestamp": "2026-04-07T10:00:00+05:30",
                    "product": "MIS",
                },
                {
                    "symbol": "HDFCBANK",
                    "exchange": "NSE",
                    "action": "BUY",
                    "quantity": 4,
                    "price": 1650.5005,
                    "timestamp": "2026-04-07T13:00:00+05:30",
                },
                {
                    "symbol": "HDFCBANK",
                    "exchange": "NSE",
                    "action": "BUY",
                    "quantity": 4,
                    "price": 1650.502,
                    "timestamp": "2026-04-07T14:00:00+05:30",
                },
                {"symbol": "ITC", "quantity": 1, "price": 400.0},
                {"symbol": "ITC", "quantity": 1, "price": 400.0},
                123,
                None,
                {"symbol": "B", "quantity": "abc", "price": 1.0},
                {"symbol": "", "quantity": 1, "price": 1.0},
                {"symbol": "EPOCH", "quantity": 2, "price": 5.5, "timestamp": 1775536200},
            ]
        },
        note="import",
    )
    call("POST", f"{j}/import", body=[{"symbol": "LISTFORM", "quantity": 1, "price": 1.0}], note="import a bare list")
    call("POST", f"{j}/import", body={"rows": []}, note="import refused")
    call(
        "POST",
        f"{j}/import",
        body={"trades": [{"symbol": "Z", "action": "short", "quantity": 1, "price": 1.0}]},
        note="import a bad side",
    )
    call("DELETE", f"{j}/entries/{{{key}}}", note="delete")
    call("DELETE", f"{j}/entries/{{{key}}}", note="delete again")
    call("GET", f"{j}/entries/{{{key}}}", note="get deleted")
    call("GET", f"{j}/notes", note="no notes")
    call("GET", f"{j}/notes/2026-04-07", note="absent note")
    call("PUT", f"{j}/notes/2026-04-07", body={"content": "Gap up, faded.\nStayed patient."}, note="put note")
    call("PUT", f"{j}/notes/2026-04-08", body={"content": "é" * 130}, note="put a long note")
    call("GET", f"{j}/notes/2026-04-07", note="get note")
    call("GET", f"{j}/notes", note="list notes")
    call("PUT", f"{j}/notes/2026-04-07", body={"content": ""}, note="empty content deletes")
    call("GET", f"{j}/notes", note="list after delete")
    for path, body, note in [
        ("2026-02-30", {"content": "x"}, "impossible date"),
        ("2026-4-7", {"content": "x"}, "short date"),
        ("2026-04-07", {"content": 5}, "content not text"),
        ("2026-04-07", ["x"], "a list body"),
        ("2026-04-07", {"content": "x" * 100_001}, "content too long"),
        ("2026-04-07", {}, "no content"),
    ]:
        call("PUT", f"{j}/notes/{path}", body=body, note=f"refused note: {note}")
    call("GET", f"{j}/notes/2026-99-99", note="get a bad date")
    png = "data:image/png;base64," + base64.b64encode(b"\x89PNG fake").decode()
    call("GET", f"{j}/screenshots", note="no screenshots")
    shot = call("POST", f"{j}/screenshots", body={"trade_key": "trade-1", "data_url": png}, note="add screenshot")
    call("POST", f"{j}/screenshots", body={"trade_key": "trade-1", "data_url": png}, note="same screenshot again")
    call(
        "POST",
        f"{j}/screenshots",
        body={"trade_key": "trade-2", "data_url": "data:image/gif;base64,R0lG"},
        note="add a gif",
    )
    for body, note in [
        ({"trade_key": "t", "data_url": "data:image/svg+xml;base64,PHN2Zz4="}, "svg"),
        ({"trade_key": "", "data_url": png}, "empty key"),
        ({"trade_key": "t", "data_url": "data:image/png;base64,@@"}, "bad base64"),
        ({"trade_key": 5, "data_url": png}, "key not text"),
        (["x"], "a list body"),
        ({"trade_key": "k" * 301, "data_url": png}, "long key"),
    ]:
        call("POST", f"{j}/screenshots", body=body, note=f"refused screenshot: {note}")
    call("GET", f"{j}/screenshots", note="list screenshots")
    call("GET", f"{j}/screenshots?include_data=YES", note="list screenshots with data")
    sid = shot["data"]["id"]
    names.setdefault(sid, f"<id{len(names) + 1}>")
    skey = names[sid][1:-1]
    call("GET", f"{j}/screenshots/{{{skey}}}", note="get screenshot")
    call("GET", f"{j}/screenshots/ghost", note="get missing screenshot")
    call("DELETE", f"{j}/screenshots/{{{skey}}}", note="delete screenshot")
    call("DELETE", f"{j}/screenshots/{{{skey}}}", note="delete screenshot again")
    call("GET", f"{j}/screenshots", note="list after delete")

    orders = [
        {
            "status": "complete",
            "price": 100.0,
            "average_price": 100.5,
            "order_timestamp": "2026-04-09T09:15:00",
            "fill_timestamp": "2026-04-09T09:15:01.25",
            "symbol": "NIFTY",
            "action": "BUY",
            "quantity": 75,
        },
        {
            "status": "rejected",
            "rejection_reason": "Margin shortfall",
            "order_timestamp": "2026-04-09T10:00:00",
            "symbol": "NIFTY",
        },
        {"status": "cancelled", "order_timestamp": 1775706300, "symbol": "BANKNIFTY"},
        {
            "status": "complete",
            "price": 200.0,
            "average_price": 199.0,
            "action": "SELL",
            "order_timestamp": "2026-04-09T11:30:00",
            "fill_timestamp": "2026-04-09T11:30:03",
            "symbol": "BANKNIFTY",
            "quantity": 30,
        },
    ]
    a = "/api/v1/analytics/execution"
    call("POST", a, body={"orders": orders}, note="analytics")
    call("POST", a, body={"orders": []}, note="analytics, no orders")
    call("POST", a, body={}, note="analytics refused: empty body")
    call("POST", a, body={"rows": []}, note="analytics refused: no orders")
    call("POST", a, body={"orders": {}}, note="analytics refused: orders not a list")
    call(
        "POST",
        a,
        body={"orders": [{"quantity": "abc", "status": "open"}]},
        note="analytics: an order Python cannot read",
    )
    call("POST", a, body={"orders": [[1]]}, note="analytics: an order that is a list")

    journal.close()
    journal_routes.init_journal_routes(None)  # type: ignore[arg-type]
    payload: dict[str, Any] = {"recorder": "scripts/record_core_vectors/journal.py"}
    if rust_answers:
        # This run is the cut-over journal: keep the recorded Python answers and
        # add the Rust one wherever it differs (the money row).
        recorded = json.loads((OUT / "routes.json").read_text("utf-8"))["exchanges"]
        if [e["note"] for e in recorded] != [e["note"] for e in exchanges]:
            raise SystemExit("routes.json does not match this recorder's requests; record it first")
        for old, new in zip(recorded, exchanges, strict=True):
            old.pop("register", None)
            old.pop("rust", None)
            if new["response"] != old["response"]:
                old["register"] = MONEY
                old["rust"] = {"response": new["response"]}
        exchanges = recorded
        payload["rust_answers"] = (
            "Where an exchange names a register row, its rust.response is the Rust journal's answer "
            "(exact decimal money), taken by replaying the exchanges against the cut-over journal; "
            "the route test checks it differs from the Python answer only in P&L figures."
        )
    payload["tz"] = "Asia/Kolkata"
    payload["exchanges"] = exchanges
    (OUT / "routes.json").write_text(json.dumps(payload, ensure_ascii=False, indent=1) + "\n", "utf-8")
    print(f"wrote {len(exchanges)} route exchanges")


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    scratch = ROOT / "target" / "journal-vectors-scratch"
    scratch.mkdir(parents=True, exist_ok=True)
    set_tz("Asia/Kolkata")
    record_entries()
    record_times()
    record_tags()
    record_stats_and_csv()
    record_import()
    record_notes_and_screenshots()
    record_tracker()
    record_logger()
    record_analytics()
    set_tz("Asia/Kolkata")
    record_routes(scratch)
    counts: dict[str, int] = {}
    for entry in CASES:
        counts[entry["kind"]] = counts.get(entry["kind"], 0) + 1
    payload = {"recorder": "scripts/record_core_vectors/journal.py", "counts": counts}
    head = json.dumps(payload, ensure_ascii=False)[:-1]
    lines = ",\n".join(json.dumps(entry, ensure_ascii=False) for entry in CASES)
    (OUT / "journal.json").write_text(f'{head}, "cases": [\n{lines}\n]}}\n', "utf-8")
    differs = sum(1 for e in CASES if "register" in e)
    print(f"wrote {len(CASES)} cases ({differs} where Rust differs): {counts}")


if __name__ == "__main__":
    import sys

    if sys.argv[1:] == ["--rust-route-answers"]:
        _scratch = ROOT / "target" / "journal-vectors-scratch"
        _scratch.mkdir(parents=True, exist_ok=True)
        record_routes(_scratch, rust_answers=True)
    else:
        main()
