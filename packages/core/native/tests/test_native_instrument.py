"""The Rust instrument model answers as recorded, over the golden vectors in
crates/core/tests/vectors/instrument.

Each vector records the Python answer of the day it was recorded. Where Rust
deliberately differs (a row of the known-failures register in docs/RUST.md),
the vector also holds the Rust answer. The native module must give the
expected answer. Where a Python reader is still in use (the order path's
``symbol_utils``), the tests also check it still gives what was recorded.
Writing symbols, exchange segments and the lot rules no longer have a Python
copy, so only Rust is checked for them.
"""

from __future__ import annotations

import json
from datetime import date
from decimal import Decimal
from functools import cache
from pathlib import Path
from typing import Any

import flinttrade_native
import pytest
from flinttrade_core import instrument_lots as lots
from flinttrade_core.symbol_utils import (
    INDEX_UNDERLYINGS,
    detect_instrument_type,
    normalize_symbol,
    parse_expiry,
    parse_future_symbol,
    parse_option_symbol,
)

pytestmark = pytest.mark.unit

VECTORS = Path(__file__).resolve().parents[4] / "crates" / "core" / "tests" / "vectors" / "instrument"
REGISTER = {
    "canonical-impossible-contracts",
    "canonical-month-in-name",
    "hyphenated-underlyings",
    "index-names",
    "segments",
}


@cache
def _load(name: str) -> dict[str, Any]:
    return json.loads((VECTORS / f"{name}.json").read_text(encoding="utf-8"))


def _expected(vector: dict[str, Any]) -> Any:
    if "register" in vector:
        assert vector["register"] in REGISTER
        return vector["rust"]
    return vector["python"]


def _strike(value: float) -> str:
    text = format(Decimal(str(value)), "f")
    return text.rstrip("0").rstrip(".") if "." in text else text


def _ids(name: str, key: str) -> list[str]:
    return [repr(vector[key]) for vector in _load(name)["vectors"]]


@pytest.mark.parametrize("vector", _load("symbols")["vectors"], ids=_ids("symbols", "symbol"))
def test_symbols(vector: dict[str, Any]) -> None:
    symbol = vector["symbol"]
    option = parse_option_symbol(symbol)
    future = parse_future_symbol(symbol)
    python = {
        "option": None
        if option is None
        else {
            "underlying": option.underlying,
            "expiry": option.expiry,
            "strike": _strike(option.strike),
            "kind": option.option_type,
        },
        "future": None if future is None else {"underlying": future.underlying, "expiry": future.expiry},
        "class": detect_instrument_type(symbol),
    }
    assert python == {key: vector["python"][key] for key in python}, "today's Python changed; record again"

    rust_option = flinttrade_native.parse_canonical_option(symbol)
    rust_future = flinttrade_native.parse_canonical_future(symbol)
    rust = {
        "option": None
        if rust_option is None
        else dict(zip(("underlying", "expiry", "strike", "kind"), rust_option, strict=True)),
        "future": None if rust_future is None else dict(zip(("underlying", "expiry"), rust_future, strict=True)),
        "class": flinttrade_native.classify_symbol(symbol),
    }
    want = _expected(vector)
    assert rust == {key: want[key] for key in rust}


@pytest.mark.parametrize("vector", _load("normalise")["vectors"], ids=_ids("normalise", "input"))
def test_normalise(vector: dict[str, Any]) -> None:
    assert normalize_symbol(vector["input"]) == vector["python"]
    assert flinttrade_native.normalise_symbol(vector["input"]) == _expected(vector)


def test_the_index_table_holds_todays_index_list() -> None:
    assert flinttrade_native.index_codes() == sorted(INDEX_UNDERLYINGS)
    for alias in _load("normalise")["aliases"]:
        found = flinttrade_native.resolve_index(alias["name"])
        assert found is not None and found[0] == alias["code"], alias


@pytest.mark.parametrize("vector", _load("expiry")["vectors"], ids=_ids("expiry", "input"))
def test_expiry(vector: dict[str, Any]) -> None:
    formats = tuple(vector["formats"])
    try:
        python: str | None = parse_expiry(vector["input"], formats=formats).isoformat()
    except ValueError:
        python = None
    assert python == vector["python"]
    try:
        rust: str | None = flinttrade_native.parse_expiry(vector["input"], list(formats))
    except ValueError:
        rust = None
    assert rust == vector["python"]


def test_expiry_writing() -> None:
    for vector in _load("expiry")["format"]:
        assert flinttrade_native.format_expiry(vector["date"]) == vector["python"]


def test_symbol_writing() -> None:
    payload = _load("format")
    for vector in payload["options"]:
        args = (vector["underlying"], vector["expiry"], vector["strike"], vector["kind"])
        assert flinttrade_native.format_option_symbol(*args) == vector["python"]
    for vector in payload["futures"]:
        assert flinttrade_native.format_future_symbol(vector["underlying"], vector["expiry"]) == vector["python"]


@pytest.mark.parametrize("vector", _load("segments")["vectors"], ids=_ids("segments", "input"))
def test_segments(vector: dict[str, Any]) -> None:
    try:
        rust: str | None = flinttrade_native.exchange_segment(vector["input"])
    except ValueError:
        rust = None
    assert rust == _expected(vector)


def _rows(vector: dict[str, Any]) -> list[tuple[str, str, str | None, int, str]]:
    return [
        (row["security_id"], row["underlying"], row["expiry"], row["lot_size"], row["class"]) for row in vector["rows"]
    ]


@pytest.mark.parametrize("vector", _load("lots")["vectors"], ids=_ids("lots", "name"))
def test_lot_sizes(vector: dict[str, Any]) -> None:
    rows = _rows(vector)
    python = vector["python"]
    if "conflict" in python:
        conflict = python["conflict"]
        with pytest.raises(ValueError, match=f"{conflict['underlying']} {conflict['expiry'] or 'undated'}"):
            flinttrade_native.reconcile_contracts(rows)
        return
    contracts = [
        dict(zip(("security_ids", "underlying", "expiry", "lot_size", "class"), contract, strict=True))
        for contract in flinttrade_native.reconcile_contracts(rows)
    ]
    assert contracts == python["contracts"]
    for lookup in python["lookups"]:
        as_of = lookup["as_of"]
        for token, want in lookup["contract_lot_size"].items():
            assert flinttrade_native.contract_lot_size(rows, token, as_of) == want, (token, as_of)
        for name, want in lookup["near_month_lot_size"].items():
            assert flinttrade_native.near_month_lot_size(rows, name, as_of) == want, (name, as_of)
            live = flinttrade_native.live_contracts(rows, name, as_of)
            if live:
                assert live[0][0] == want, (name, as_of)
                assert [expiry for _, expiry in live] == sorted(expiry for _, expiry in live)
        for name, want in lookup["last_listed_lot"].items():
            got = flinttrade_native.last_listed_lot(rows, name, as_of)
            month = None if got is None else [got[0], date.fromisoformat(got[1]).strftime("%b")]
            assert month == want, (name, as_of)


def test_lot_vectors_through_the_master_reader() -> None:
    # The recorder read the broker columns with Python; this checks that the
    # master reader in instrument_lots still turns those rows into the same
    # contracts.
    recorded = {vector["name"]: vector for vector in _load("lots")["vectors"]}
    assert recorded
    for vector in recorded.values():
        if "conflict" in vector["python"]:
            continue
        rows = [
            {
                "security_id": row["security_id"],
                "UNDERLYING_SYMBOL": row["underlying"],
                "expiry": row["expiry"] or "",
                "lot_size": row["lot_size"],
                "instrument_type": row["class"],
            }
            for row in vector["rows"]
        ]
        contracts = lots.contracts_from_rows(rows)
        assert [contract.lot_size for contract in contracts] == [c["lot_size"] for c in vector["python"]["contracts"]]


@pytest.mark.parametrize(
    ("exchange", "symbol", "style", "kind", "underlying"),
    [
        ("NSE", "ACE", "CANONICAL", "EQ", "ACE"),
        ("BSE", "SPACE", "EXCHANGE", "EQ", "SPACE"),
        ("NSE", "NIFTY24APR2522000CE", "CANONICAL", "EQ", "NIFTY24APR2522000CE"),
        ("NFO", "NIFTY24APR2522000CE", "CANONICAL", "CE", "NIFTY"),
        ("NFO", "NIFTY2541724500PE", "EXCHANGE", "PE", "NIFTY"),
        ("BFO", "SENSEX25APR80000CE", "EXCHANGE", "CE", "SENSEX"),
        ("MCX", "CRUDEOIL25APRFUT", "EXCHANGE", "FUT", "CRUDEOIL"),
        ("NSE_INDEX", "Nifty Bank", "EXCHANGE", "INDEX", "BANKNIFTY"),
    ],
)
def test_parse_symbol_knows_the_exchange(exchange: str, symbol: str, style: str, kind: str, underlying: str) -> None:
    parsed = flinttrade_native.parse_symbol(exchange, symbol, style)
    assert parsed[:2] == (kind, underlying)


def test_exchange_spellings() -> None:
    assert flinttrade_native.parse_symbol("NFO", "NIFTY25APR24500CE", "EXCHANGE") == (
        "CE",
        "NIFTY",
        "25APR",
        None,
        "2025-04",
        "24500",
    )
    assert flinttrade_native.parse_symbol("NFO", "NIFTY2541724500CE", "EXCHANGE") == (
        "CE",
        "NIFTY",
        "25417",
        "2025-04-17",
        None,
        "24500",
    )
    assert flinttrade_native.parse_symbol("NFO", "NIFTY24APR25FUT", "CANONICAL") == (
        "FUT",
        "NIFTY",
        "24APR25",
        "2025-04-24",
        None,
        None,
    )
    with pytest.raises(ValueError, match="not a EXCHANGE contract symbol"):
        flinttrade_native.parse_symbol("NFO", "ACE", "EXCHANGE")
    with pytest.raises(ValueError, match="unknown"):
        flinttrade_native.parse_symbol("NFO", "ACE", "canonical")


# Cases from the Python tests of the deleted copies (build_option_symbol,
# build_future_symbol and exchange_segment in symbol_utils; symbol_converter
# in the screener), now asked of Rust.


@pytest.mark.parametrize(
    ("day", "written"),
    [("2024-03-28", "28MAR24"), ("2025-01-03", "03JAN25"), ("2026-12-25", "25DEC26"), ("2024-02-29", "29FEB24")],
)
def test_expiry_written_and_read_back(day: str, written: str) -> None:
    assert flinttrade_native.format_expiry(day) == written
    assert flinttrade_native.parse_expiry(written, ["DDMMMYY"]) == day


def test_expiry_day_month_year_only() -> None:
    assert flinttrade_native.parse_expiry("3APR25", ["DDMMMYY"]) == "2025-04-03"
    for text in ("2024-03-28", "28XYZ24", "", "32MAR24"):
        with pytest.raises(ValueError):
            flinttrade_native.parse_expiry(text, ["DDMMMYY"])


@pytest.mark.parametrize(
    ("name", "code"),
    [
        ("NIFTY 50", "NIFTY"),
        ("NIFTY BANK", "BANKNIFTY"),
        ("NIFTY FINANCIAL SERVICES", "FINNIFTY"),
        ("RELIANCE", "RELIANCE"),
        ("  TCS  ", "TCS"),
        ("infy", "INFY"),
        ("BAJAJ-AUTO", "BAJAJ-AUTO"),
    ],
)
def test_normalise_symbol_cases(name: str, code: str) -> None:
    assert flinttrade_native.normalise_symbol(name) == code


@pytest.mark.parametrize(
    ("args", "written"),
    [
        (("NIFTY", "24APR25", "22000.0", "CE"), "NIFTY24APR2522000CE"),
        (("USDINR", "24APR25", "83.5", "PE"), "USDINR24APR2583.5PE"),
        (("nifty", "24apr25", "500", "ce"), "NIFTY24APR25500CE"),
        (("NIFTY", "28MAR24", "20800", "CE"), "NIFTY28MAR2420800CE"),
        (("BANKNIFTY", "28MAR24", "48000", "PE"), "BANKNIFTY28MAR2448000PE"),
        (("USDINR", "28MAR24", "85.50", "CE"), "USDINR28MAR2485.5CE"),
        (("CRUDEOIL", "28MAR24", "9000", "CE"), "CRUDEOIL28MAR249000CE"),
        (("RELIANCE", "24APR25", "2800", "CE"), "RELIANCE24APR252800CE"),
    ],
)
def test_option_symbols_written(args: tuple[str, str, str, str], written: str) -> None:
    assert flinttrade_native.format_option_symbol(*args) == written


def test_option_kind_must_be_ce_or_pe() -> None:
    with pytest.raises(ValueError):
        flinttrade_native.format_option_symbol("NIFTY", "28MAR24", "20800", "XX")


def test_future_symbols_written() -> None:
    assert flinttrade_native.format_future_symbol("NIFTY", "24APR25") == "NIFTY24APR25FUT"
    assert flinttrade_native.format_future_symbol("gold", "24apr25") == "GOLD24APR25FUT"


@pytest.mark.parametrize(
    ("exchange", "symbol", "parsed"),
    [
        ("NSE", "RELIANCE", ("EQ", "RELIANCE", None, None, None, None)),
        ("NFO", "NIFTY28MAR24FUT", ("FUT", "NIFTY", "28MAR24", "2024-03-28", None, None)),
        ("NFO", "NIFTY28MAR2420800CE", ("CE", "NIFTY", "28MAR24", "2024-03-28", None, "20800")),
        ("NFO", "BANKNIFTY28MAR2448000PE", ("PE", "BANKNIFTY", "28MAR24", "2024-03-28", None, "48000")),
        ("CDS", "USDINR28MAR2485.5CE", ("CE", "USDINR", "28MAR24", "2024-03-28", None, "85.5")),
        ("MCX", "CRUDEOIL28MAR249000CE", ("CE", "CRUDEOIL", "28MAR24", "2024-03-28", None, "9000")),
        ("NFO", "NIFTY3APR2520800CE", ("CE", "NIFTY", "3APR25", "2025-04-03", None, "20800")),
        ("NFO", "RELIANCE28MAR24FUT", ("FUT", "RELIANCE", "28MAR24", "2024-03-28", None, None)),
        ("BFO", "SENSEX28MAR2475000CE", ("CE", "SENSEX", "28MAR24", "2024-03-28", None, "75000")),
        ("NSE_INDEX", "NIFTY", ("INDEX", "NIFTY", None, None, None, None)),
    ],
)
def test_canonical_symbols_read(exchange: str, symbol: str, parsed: tuple[str | None, ...]) -> None:
    assert flinttrade_native.parse_symbol(exchange, symbol, "CANONICAL") == parsed


def test_written_symbols_read_back() -> None:
    for underlying, expiry, strike, kind in (
        ("NIFTY", "28MAR24", "20800", "CE"),
        ("BANKNIFTY", "26JUN25", "55000", "PE"),
        ("USDINR", "28MAR24", "85.5", "CE"),
        ("CRUDEOIL", "19SEP24", "7500", "PE"),
        ("RELIANCE", "24APR25", "2800", "CE"),
    ):
        written = flinttrade_native.format_option_symbol(underlying, expiry, strike, kind)
        assert flinttrade_native.parse_canonical_option(written) == (underlying, expiry, strike, kind)
    for underlying, expiry in (("NIFTY", "28MAR24"), ("RELIANCE", "30JAN25")):
        written = flinttrade_native.format_future_symbol(underlying, expiry)
        assert flinttrade_native.parse_canonical_future(written) == (underlying, expiry)


def test_unreadable_contract_is_refused() -> None:
    with pytest.raises(ValueError):
        flinttrade_native.parse_symbol("NFO", "12345INVALID", "CANONICAL")


@pytest.mark.parametrize(
    ("exchange", "segment"),
    [("NSE", "EQ"), ("nse", "EQ"), ("NFO", "FO"), ("NSE_INDEX", "IDX"), ("MCX", "COM"), ("CDS", "CD")],
)
def test_exchange_segment_cases(exchange: str, segment: str) -> None:
    assert flinttrade_native.exchange_segment(exchange) == segment


def test_exchange_segment_unknown_raises() -> None:
    with pytest.raises(ValueError):
        flinttrade_native.exchange_segment("UNKNOWN")


def test_live_contracts_name_each_live_month() -> None:
    rows = [
        ("1", "NIFTY", "2025-12-30", 75, "FUT"),
        ("2", "NIFTY", "2026-01-27", 65, "FUT"),
        ("3", "NIFTY", "2026-01-27", 65, "OPT"),
        ("4", "NIFTY", None, 50, "FUT"),
    ]
    assert flinttrade_native.live_contracts(rows, "nifty", "2025-12-01") == [(75, "2025-12-30"), (65, "2026-01-27")]
    assert flinttrade_native.live_contracts(rows, "NIFTY", "2025-12-31") == [(65, "2026-01-27")]
    assert flinttrade_native.live_contracts(rows, "NIFTY", "2026-02-01") == []
    assert flinttrade_native.near_month_lot_size(rows, "NIFTY", "2026-02-01") == 50
