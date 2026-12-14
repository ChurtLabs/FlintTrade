"""The Rust instrument model answers as today's Python does, over the golden
vectors in crates/core/tests/vectors/instrument.

Each vector records today's Python answer. Where Rust deliberately differs
(a row of the known-failures register in docs/RUST.md), the vector also holds
the Rust answer. These tests check both halves: today's Python still gives
what was recorded, and the native module gives the expected answer.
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
    build_future_symbol,
    build_option_symbol,
    detect_instrument_type,
    exchange_segment,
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
        assert build_option_symbol(args[0], args[1], float(args[2]), args[3]) == vector["python"]  # type: ignore[arg-type]
        assert flinttrade_native.format_option_symbol(*args) == vector["python"]
    for vector in payload["futures"]:
        assert build_future_symbol(vector["underlying"], vector["expiry"]) == vector["python"]
        assert flinttrade_native.format_future_symbol(vector["underlying"], vector["expiry"]) == vector["python"]


@pytest.mark.parametrize("vector", _load("segments")["vectors"], ids=_ids("segments", "input"))
def test_segments(vector: dict[str, Any]) -> None:
    def answer(function: Any) -> str | None:
        try:
            return function(vector["input"])
        except ValueError:
            return None

    assert answer(exchange_segment) == vector["python"]
    assert answer(flinttrade_native.exchange_segment) == _expected(vector)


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
        for name, want in lookup["last_listed_lot"].items():
            got = flinttrade_native.last_listed_lot(rows, name, as_of)
            month = None if got is None else [got[0], date.fromisoformat(got[1]).strftime("%b")]
            assert month == want, (name, as_of)


def test_lot_vectors_still_match_todays_python() -> None:
    # The recorder read the broker columns with today's Python; this checks
    # that Python still reconciles those rows the same way.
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
