"""The Rust session rules, through the Python bindings, give the recorded answers.

The golden vectors in ``crates/core/tests/vectors/session`` hold the answers
the Python market hours gave before the cut-over. Where a file's ``rust``
list records a deliberate difference (the owner's sign-off of 13 Dec 2026),
the recorded Rust answer replaces the Python one. ``crates/core/tests/
session_vectors.rs`` asks the same of the Rust crate directly; this file asks
it of the bindings the Python callers use.
"""

from __future__ import annotations

import json
from datetime import datetime
from functools import cache
from pathlib import Path
from typing import Any

import flinttrade_native
import pytest

pytestmark = pytest.mark.unit

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "session"

#: Register rows (docs/RUST.md) a vector may name where Rust differs.
REGISTER = {"session (pre-open)", "session (closing auction)", "session (weekday special session)", "session (MCX hours)"}

IST_OFFSET = "+05:30"


def _set_pointer(document: Any, pointer: str, value: Any) -> None:
    parts = [part.replace("~1", "/").replace("~0", "~") for part in pointer.split("/")[1:]]
    target = document
    for part in parts[:-1]:
        target = target[int(part)] if isinstance(target, list) else target[part]
    last = parts[-1]
    if isinstance(target, list):
        target[int(last)] = value
    else:
        assert last in target, pointer
        target[last] = value


@cache
def _load(name: str) -> Any:
    """A vector file with its recorded Rust answers in place."""
    vectors = json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))
    if isinstance(vectors, dict):
        for entry in vectors.pop("rust", []):
            assert entry["register"] in REGISTER, entry
            _set_pointer(vectors, entry["pointer"], entry["value"])
    return vectors


def _contract(value: dict[str, Any]) -> tuple[str, str | None]:
    return (value["kind"], value["expiry"])


def _instant(wall: str) -> str:
    return f"{wall}{IST_OFFSET}"


def _clock(value: str | None) -> str:
    return "" if value is None else datetime.fromisoformat(value).time().isoformat()


def _encoded(decision: tuple[Any, ...]) -> str:
    """A native decision in the vectors' ``phase|entry|close|square_off|reason`` form."""
    _exchange, phase, entry, close, square_off, reason = decision
    return "|".join([phase or "", entry, _clock(close), _clock(square_off), reason])


def _wall(value: str | None) -> str | None:
    return None if value is None else datetime.fromisoformat(value).replace(tzinfo=None).isoformat()


def _special(value: dict[str, Any] | None) -> tuple[Any, ...] | None:
    if value is None:
        return None
    assert value["name"].startswith("Muhurat Trading")
    return (value["date"], "muhurat", value["open"], value["close"], value["exchanges"], value["pre_open"])


def _supplied(value: dict[str, Any]) -> tuple[Any, ...]:
    return (value["date"], value["open"], value["close"], value["exchanges"], value["pre_open"])


@cache
def _calendar() -> flinttrade_native.SessionCalendar:
    """The scheduler's loaded calendar, as recorded."""
    recorded = _load("calendar")["calendar"]
    days = [
        (
            day["date"],
            list(day["closed"]),
            [(s["exchange"], s["start"], s["end"], list(s["symbols"])) for s in day["sessions"]],
        )
        for day in recorded["days"]
    ]
    return flinttrade_native.SessionCalendar(days, list(recorded["holidays"]))


def _hours(fn, exchange: str, day: str) -> list[str] | None:  # noqa: ANN001
    try:
        return list(fn(exchange, day))
    except ValueError:
        return None


def test_contracts_read_from_symbols() -> None:
    """session_contract reads each recorded symbol as the session rules saw it.

    The recorded contracts predate the commodity kinds, which they called ``other``.
    """
    table = _load("calendar")
    for symbol, recorded in zip(table["symbols"], table["contracts"], strict=True):
        kind, expiry = flinttrade_native.session_contract(symbol)
        if kind.startswith("commodity_"):
            kind = "other"
        assert (kind, expiry) == _contract(recorded), symbol


def test_standard_and_market_hours() -> None:
    hours = _load("hours")
    for exchange, day, expected in hours["standard_hours"]:
        assert _hours(flinttrade_native.session_standard_hours, exchange, day) == expected, (exchange, day)
    for exchange, day, expected in hours["market_hours"]:
        assert _hours(flinttrade_native.session_market_hours, exchange, day) == expected, (exchange, day)


def test_special_sessions() -> None:
    hours = _load("hours")
    for day, exchange, expected in hours["special_session"]:
        assert flinttrade_native.session_special(day, exchange) == _special(expected), (day, exchange)
    for row in hours["upcoming"]:
        expected = [_special(s) for s in row["sessions"]]
        assert flinttrade_native.session_upcoming(row["from"], row["limit"]) == expected, row


def test_the_scheduler_hands_its_loaded_calendar_to_the_rules() -> None:
    """The engine scheduler loads the recorded holiday payload into the same calendar."""
    from flinttrade_engine.scheduler import TimeScheduler

    scheduler = TimeScheduler()
    scheduler.set_holidays(_load("calendar")["payload"], year="2026")
    loaded = scheduler.session_calendar()
    recorded = _calendar()
    for row in _load("hours")["market_session"]:
        args = (row["exchange"], row["date"], row["symbol"], _contract(row["contract"]), None, row["risk_increasing"])
        assert loaded.market_session(*args) == recorded.market_session(*args), row
    grid = _load("grid")
    for row in grid["rows"][::5]:
        exchange = grid["exchanges"][row[2]]
        at = _instant(f"{grid['dates'][row[0]]}T{grid['times'][row[1]]}")
        assert loaded.admit(exchange, at) == recorded.admit(exchange, at), row


def test_market_sessions_and_trading_days() -> None:
    calendar = _calendar()
    for row in _load("hours")["market_session"]:
        found = calendar.market_session(
            row["exchange"],
            row["date"],
            row["symbol"],
            _contract(row["contract"]),
            None,
            row["risk_increasing"],
        )
        assert (None if found is None else list(found)) == row["session"], row


def test_phases() -> None:
    phases = _load("phases")
    for day, codes in phases["cash"].items():
        for minute, code in enumerate(codes):
            assert flinttrade_native.session_nse_cash_phase(minute, day) == code, (day, minute)
    for minute, code in enumerate(phases["muhurat"]):
        assert flinttrade_native.session_muhurat_equity_phase(minute) == code, minute
    for at, expected in phases["auction"]:
        assert flinttrade_native.session_cash_auction_order_entry(_instant(at)) == expected, at


def test_contract_closes() -> None:
    vectors = _load("contract_close")
    contracts = _load("calendar")["contracts"]
    for exchange, day, contract_index, calendar_index, risk, apply_special, close, expiry in vectors["rows"]:
        contract = _contract(contracts[contract_index])
        calendar = vectors["calendars"][calendar_index]
        row = (exchange, day, contract, calendar, risk, apply_special)
        assert (
            flinttrade_native.session_contract_close(exchange, day, contract, calendar, bool(risk), bool(apply_special))
            == close
        ), row
        assert flinttrade_native.session_authoritative_expiry(contract, calendar, bool(risk)) == expiry, row


def _check_runner(
    exchange: str,
    at: str,
    symbol: str | None,
    contract: tuple[str, str | None] | None,
    expiry_calendar: list[str] | None,
    runner: list[Any],
    context: Any,  # noqa: ANN401
) -> None:
    """session_active, time_to_square_off, should_square_off, next_open, next_close."""
    calendar = _calendar()
    active, remaining, square_off, next_open, next_close = runner
    assert calendar.session_active(exchange, at, symbol, contract, expiry_calendar, False) == bool(active), context
    assert calendar.time_to_square_off(exchange, at, symbol, contract) == remaining, context
    assert calendar.should_square_off(exchange, at, symbol, contract) == bool(square_off), context
    assert _wall(calendar.next_open(exchange, at, symbol, contract)) == next_open, context
    assert _wall(calendar.next_close(exchange, at, symbol, contract)) == next_close, context


def test_grid() -> None:
    grid = _load("grid")
    calendar = _calendar()
    assert len(grid["rows"]) > 10_000
    for row in grid["rows"]:
        exchange = grid["exchanges"][row[2]]
        at = _instant(f"{grid['dates'][row[0]]}T{grid['times'][row[1]]}")
        assert _encoded(flinttrade_native.session_decision(exchange, at)) == row[3], row
        assert _encoded(calendar.admit(exchange, at)) == row[4], row
        assert calendar.is_market_open(exchange, at) == bool(row[5]), row
        _check_runner(exchange, at, None, None, None, row[6:], row)


def test_contract_grid() -> None:
    vectors = _load("contracts")
    table = _load("calendar")
    calendar = _calendar()
    for row in vectors["rows"]:
        day = vectors["dates"][row[0]]
        at = _instant(f"{day}T{vectors['times'][row[1]]}")
        exchange = vectors["exchanges"][row[2]]
        symbol = table["symbols"][row[3]]
        contract = _contract(table["contracts"][row[3]])
        expiry_calendar = [day] if row[4] else None
        args = (at, symbol, contract, expiry_calendar, bool(row[5]))
        assert _encoded(flinttrade_native.session_decision(exchange, *args)) == row[6], row
        assert _encoded(calendar.admit(exchange, *args)) == row[7], row
        assert calendar.is_market_open(exchange, *args) == bool(row[8]), row
        if row[9] is not None:
            _check_runner(exchange, at, symbol, contract, expiry_calendar, row[9], row)


def test_muhurat_notes() -> None:
    vectors = _load("muhurat")
    sets = {label: [_supplied(s) for s in sessions] for label, sessions in vectors["sessions"].items()}
    for label, exchange, at_text, state, note, funds in vectors["rows"]:
        sessions = sets.get(label)
        at = _instant(at_text)
        context = (label, exchange, at_text)
        assert flinttrade_native.session_fo_state(at, sessions, exchange) == state, context
        worded = _word_note(flinttrade_native.session_muhurat_amo_note(at, sessions, exchange))
        assert worded == (None if note is None else vectors["notes"][note]), context
        assert flinttrade_native.session_muhurat_funds_note(at, sessions, exchange) == bool(funds), context


def _hhmm(minutes: int) -> str:
    return f"{minutes // 60:02d}:{minutes % 60:02d}"


def _word_note(note: tuple[str, int, int, int, int, int] | None) -> str | None:
    """The engine's en-IN wording of a Muhurat after-market note code."""
    if note is None:
        return None
    stage, open_min, pre_open, equity, fo_pre, fo_normal = (note[0], *(_hhmm(m) for m in note[1:]))
    return {
        "collecting": (
            "F&O after-market orders for the Muhurat session are collected until "
            f"{fo_pre} IST, 3 minutes before pre-open, and until {fo_normal} IST, "
            f"4 minutes before the {open_min} normal open. Equity after-market orders are "
            f"collected until {equity} IST, 2 minutes before the {pre_open} equity pre-open."
        ),
        "fo_pre_open_closed": (
            "F&O after-market orders for Muhurat pre-open have closed. Orders for the "
            f"{open_min} normal open are collected until {fo_normal} IST. Equity "
            f"after-market orders are collected until {equity} IST."
        ),
        "equity_closed": (
            "Equity after-market orders for the Muhurat session have closed. F&O after-market "
            f"orders for the {open_min} normal open are collected until {fo_normal} IST."
        ),
        "closed": f"After-market orders for the Muhurat session have closed. F&O opens at {open_min} IST.",
    }[stage]


def test_deploy_freeze() -> None:
    for exchanges, at_text, frozen in _load("deploy"):
        at = _instant(at_text)
        assert flinttrade_native.session_deploy_frozen(exchanges, at) == bool(frozen), (exchanges, at_text)


def test_pre_open_and_auction_entry() -> None:
    """The signed-off pre-open and closing-auction windows (NSE's FAQs)."""
    calendar = _calendar()
    pre_open = {
        "08:59": None,
        "09:00": "pre_open",
        "09:04": "pre_open",
        "09:05": "limit_only",
        "09:07": "limit_only",
        "09:08": "closed",
        "09:14": "closed",
        "09:15": None,
    }
    for clock, entry in pre_open.items():
        text = f"2026-12-08T{clock}:00+05:30"
        assert flinttrade_native.session_pre_open_order_entry(text) == entry, clock
        future = calendar.admit("NFO", text, "NIFTY29DEC26FUT", ("index", "2026-12-29"), None, True, True)
        option = calendar.admit("NFO", text, "NIFTY29DEC2624000CE", ("index", "2026-12-29"), None, True, False)
        if entry is not None:
            assert future[2] == entry, clock
            assert option[2] == "closed", clock
    assert flinttrade_native.session_pre_open_order_entry("2026-09-04T09:01:00+05:30") is None
    auction = {"15:30": "closed", "15:31": "auction_entry", "15:36": "limit_only", "15:38": "closed"}
    for clock, entry in auction.items():
        text = f"2026-12-08T{clock}:00+05:30"
        assert flinttrade_native.session_cash_auction_entry(text) == entry, clock
        assert calendar.admit("NSE", text)[2] == entry, clock
        assert calendar.is_market_open("NSE", text) == (entry != "closed"), clock


def test_nco_non_agri_winter_close() -> None:
    """NCO non-agri contracts trade to 23:55 from 2 Nov 2026 to 12 Mar 2027."""
    calendar = _calendar()
    non_agri = ("commodity_non_agri", "2027-03-19")
    for day, close in (
        ("2026-10-30", "17:00:00"),
        ("2026-11-02", "23:55:00"),
        ("2027-03-12", "23:55:00"),
        ("2027-03-15", "17:00:00"),
    ):
        assert flinttrade_native.session_contract_close("NCO", day, non_agri) == close, day
    assert flinttrade_native.session_contract_close("NCO", "2026-12-08", ("commodity_agri", None)) == "17:00:00"
    assert flinttrade_native.session_contract_close("NCO", "2026-12-08", ("other", None)) == "17:00:00"
    assert calendar.market_session("NCO", "2026-12-08", contract=non_agri) == ("09:00:00", "23:55:00")
    assert calendar.is_market_open("NCO", "2026-12-08T23:30:00+05:30", contract=non_agri)
    assert not calendar.is_market_open("NCO", "2026-12-08T23:30:00+05:30")
    assert calendar.is_market_open("MCX", "2026-12-08T23:54:00+05:30", contract=non_agri)
    assert not calendar.is_market_open("MCX", "2026-12-08T23:55:00+05:30", contract=non_agri)
    assert not calendar.is_market_open("MCX", "2027-03-15T23:30:00+05:30", contract=non_agri)


def test_instants_in_other_offsets_are_read_as_the_same_moment() -> None:
    utc = "2026-12-07T10:00:00+00:00"  # 15:30 IST
    assert flinttrade_native.session_decision("NSE", utc)[5] == "auction_closed"
    with pytest.raises(ValueError, match="instant"):
        flinttrade_native.session_decision("NSE", "2026-12-07T15:30:00")
