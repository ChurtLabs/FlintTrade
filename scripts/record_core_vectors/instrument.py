"""Record golden vectors for flinttrade-core's instrument module.

Run from the repository root:

    uv run python scripts/record_core_vectors/instrument.py

Each vector holds an input and today's Python answer under ``python``. Where
the Rust core deliberately answers differently, because Python disagrees with
the exchange or with another Python copy, the vector also holds ``rust`` and
the ``register`` row in docs/RUST.md that explains it. The Rust tests expect
``rust`` when present and ``python`` otherwise; the Python parity test checks
that today's Python still gives ``python`` and the native module gives the
expected answer.
"""

from __future__ import annotations

import json
from collections.abc import Callable
from datetime import date
from decimal import Decimal
from pathlib import Path
from typing import Any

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
from flinttrade_screener.symbol_converter import SYMBOL_ALIASES, format_expiry_date, normalise_base

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "core" / "tests" / "vectors" / "instrument"

# Register rows in docs/RUST.md, by short name.
CANONICAL_DATES = "canonical-impossible-contracts"
MONTH_SPLIT = "canonical-month-in-name"
HYPHEN = "hyphenated-underlyings"
INDEX_NAMES = "index-names"
SEGMENTS = "segments"

# ---------------------------------------------------------------------------
# Symbols
# ---------------------------------------------------------------------------

SYMBOLS = [
    # Canonical options and futures, index and stock.
    "NIFTY28MAR2420800CE",
    "NIFTY24APR25500CE",
    "BANKNIFTY24MAR2545000PE",
    "nifty24apr25500ce",
    " FINNIFTY30DEC2423500PE ",
    "MIDCPNIFTY27FEB2512000CE",
    "NIFTYNXT5027FEB2565000PE",
    "SENSEX50SEP2475000CE",
    "SENSEX5024APR2580000CE",
    "SENSEX24APR2580000CE",
    "BANKEX24APR2558000PE",
    "BSEPOWER24APR25500CE",
    "BSEOIL&GAS24APR251000CE",
    "M&M24APR252500CE",
    "M&MFIN24APR25300CE",
    "RELIANCE30JAN252900CE",
    "3APR25FUT",
    "NIFTY3APR2524500CE",
    "NIFTY24APR25500.50CE",
    "USDINR24APR2583.5CE",
    "USDINR28MAR2485.50PE",
    "CRUDEOIL17APR255000CE",
    "GOLDM25APR2575000PE",
    "NIFTY28MAR24FUT",
    "NIFTY24APRFUT",
    "NIFTY24APR25FUT",
    "NIFTYSEP24FUT",
    "NIFTYAPRFUT",
    "GOLD24APR25FUT",
    "BANKNIFTY27FEB25FUT",
    # Equities, including ones ending in CE or PE.
    "RELIANCE",
    "TCS",
    "ACE",
    "SPACE",
    "PRINCE",
    "GRACE",
    "REPCOHOME",
    "BAJAJ-AUTO",
    "M&M",
    "360ONE",
    "TATAMOTORS",
    "SEPC",
    "NIFTYBEES",
    # Indices, currencies, commodities.
    "NIFTY",
    "NIFTY50",
    "NIFTY_50",
    "BANKEX",
    "SENSEX50",
    "INDIAVIX",
    "USDINR",
    "CRUDEOIL",
    "GOLD",
    # Exchange spellings, which Python reads as canonical or not at all.
    "NIFTY25APR24500CE",
    "NIFTY24APR22000CE",
    "SENSEX25APR80000CE",
    "CRUDEOIL25APR5000CE",
    "NIFTY2541724500CE",
    "SENSEX2541580000CE",
    "NIFTY25APRFUT",
    "CRUDEOIL25APRFUT",
    # Impossible or malformed canonical spellings.
    "NIFTY31FEB2522000CE",
    "NIFTY99APR2522000CE",
    "NIFTY24APR250CE",
    "NIFTY24APR2522000.CE",
    "NIFTY24APR25.5CE",
    "NIFTY24APR2522000XE",
    "NIFTY24APR2FUT",
    "NIFTY0424APR25500CE",
    "CE",
    "",
    # Stock names that hold a month, or a hyphen.
    "INDIAMART24APR252000CE",
    "INDIAMART24APR25FUT",
    "BAJAJ-AUTO24APR259000CE",
    "BAJAJ-AUTO24APR25FUT",
    # Exchange index names.
    "NIFTY 50",
    "NIFTY BANK",
    "NIFTY_BANK",
]

# Where Rust answers differently, and why.
SYMBOL_DIFFERENCES: dict[str, tuple[str, dict[str, Any]]] = {
    "NIFTY24APR22000CE": (CANONICAL_DATES, {"option": None, "class": "equity"}),
    "SENSEX25APR80000CE": (CANONICAL_DATES, {"option": None, "class": "equity"}),
    "CRUDEOIL25APR5000CE": (CANONICAL_DATES, {"option": None, "class": "equity"}),
    "NIFTY31FEB2522000CE": (CANONICAL_DATES, {"option": None, "class": "equity"}),
    "NIFTY99APR2522000CE": (CANONICAL_DATES, {"option": None, "class": "equity"}),
    "NIFTY24APR250CE": (CANONICAL_DATES, {"option": None, "class": "equity"}),
    "INDIAMART24APR252000CE": (
        MONTH_SPLIT,
        {"option": {"underlying": "INDIAMART", "expiry": "24APR25", "strike": "2000", "kind": "CE"}, "class": "option"},
    ),
    "INDIAMART24APR25FUT": (
        MONTH_SPLIT,
        {"future": {"underlying": "INDIAMART", "expiry": "24APR25"}, "class": "future"},
    ),
    "BAJAJ-AUTO24APR259000CE": (
        HYPHEN,
        {
            "option": {"underlying": "BAJAJ-AUTO", "expiry": "24APR25", "strike": "9000", "kind": "CE"},
            "class": "option",
        },
    ),
    "BAJAJ-AUTO24APR25FUT": (
        HYPHEN,
        {"future": {"underlying": "BAJAJ-AUTO", "expiry": "24APR25"}, "class": "future"},
    ),
    "NIFTY 50": (INDEX_NAMES, {"class": "index"}),
    "NIFTY BANK": (INDEX_NAMES, {"class": "index"}),
    "NIFTY_BANK": (INDEX_NAMES, {"class": "index"}),
}


def _strike(value: float) -> str:
    text = format(Decimal(str(value)), "f")
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    return text


def _recorded_order_rules_kind() -> dict[str, Any]:
    path = OUT / "symbols.json"
    if not path.exists():
        return {}
    recorded = json.loads(path.read_text(encoding="utf-8"))
    return {vector["symbol"]: vector["python"].get("order_rules_kind") for vector in recorded["vectors"]}


_RECORDED_ORDER_RULES_KIND = _recorded_order_rules_kind()


def _symbol_vector(symbol: str) -> dict[str, Any]:
    option = parse_option_symbol(symbol)
    future = parse_future_symbol(symbol)
    python: dict[str, Any] = {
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
        # The Python order rules' own reading, kept from the committed vectors:
        # that copy is gone and Rust reads with the exchange through
        # parse_symbol instead.
        "order_rules_kind": _RECORDED_ORDER_RULES_KIND.get(symbol),
    }
    vector: dict[str, Any] = {"symbol": symbol, "python": python}
    if symbol in SYMBOL_DIFFERENCES:
        register, rust = SYMBOL_DIFFERENCES[symbol]
        vector["register"] = register
        vector["rust"] = {key: rust.get(key, python[key]) for key in ("option", "future", "class")}
    return vector


# ---------------------------------------------------------------------------
# Normalising and index names
# ---------------------------------------------------------------------------

NORMALISE = [
    "reliance",
    "NIFTY50",
    "NIFTY_50",
    "NIFTY-50",
    "BANK_NIFTY",
    "TCS",
    "  NIFTY  ",
    "bank-nifty",
    "Bajaj-Auto",
    "M&M",
    "sensex",
    "SENSEX_50",
    "INDIA-VIX",
    "BSEOIL&GAS",
    "NIFTY 50",
    "NIFTY BANK",
    "NIFTY_BANK",
    "Nifty Fin Service",
    "INDIA VIX",
    "NIFTY MID SELECT",
    "S&P BSE SENSEX",
    "NIFTYBEES",
    "",
]


def _normalise_vector(value: str) -> dict[str, Any]:
    vector: dict[str, Any] = {"input": value, "python": normalize_symbol(value)}
    # The index table maps exchange index names that symbol_utils leaves alone.
    expected = {
        "NIFTY 50": "NIFTY",
        "NIFTY BANK": "BANKNIFTY",
        "NIFTY_BANK": "BANKNIFTY",
        "Nifty Fin Service": "FINNIFTY",
        "INDIA VIX": "INDIAVIX",
        "NIFTY MID SELECT": "MIDCPNIFTY",
        "S&P BSE SENSEX": "SENSEX",
    }
    if value in expected:
        vector["register"] = INDEX_NAMES
        vector["rust"] = expected[value]
    return vector


def _aliases() -> list[dict[str, Any]]:
    """symbol_converter's alias table: the code each name should resolve to."""
    return [
        {"name": name, "code": code, "python_normalise_base": normalise_base(name)}
        for name, code in SYMBOL_ALIASES.items()
    ]


# ---------------------------------------------------------------------------
# Expiry dates, formatting and segments
# ---------------------------------------------------------------------------

ALL_FORMATS = ("DDMMMYY", "YYMMDD", "ISO")
EXPIRIES: list[tuple[str, tuple[str, ...]]] = [
    (text, ALL_FORMATS)
    for text in (
        "28MAR24",
        "240328",
        "2024-03-28",
        " 03jan25 ",
        "3APR25",
        "20240328",
        "2024-W13-4",
        "2024W134",
        "2024-W13",
        "2024W13",
        "2020-W53-7",
        "690101",
        "681231",
        "000101",
        "29FEB24",
        "29FEB25",
        "",
        "28XXX24",
        "9903AA",
        "not-a-date",
        "32JAN24",
        "0MAR24",
        "28MAR2024",
        "2024-03-28T00:00",
        "24-03-28",
        "2024-0328",
        "2024W13-4",
        "2024-W134",
        "2024-W53",
        "2024-W00-1",
        "2024-W13-8",
        "0000-01-01",
        "0001-01-01",
        "9999-12-31",
        "2024-02-30",
        "2024-3-28",
    )
] + [
    ("240328", ("DDMMMYY",)),
    ("2024-03-28", ("DDMMMYY",)),
    ("28MAR24", ("YYMMDD", "ISO")),
    ("240328", ("ISO", "YYMMDD")),
    ("20240328", ("YYMMDD",)),
]


def _expiry_vector(text: str, formats: tuple[str, ...]) -> dict[str, Any]:
    try:
        answer: str | None = parse_expiry(text, formats=formats).isoformat()  # type: ignore[arg-type]
    except ValueError:
        answer = None
    return {"input": text, "formats": list(formats), "python": answer}


FORMAT_DATES = ["2024-03-28", "2025-01-03", "2024-12-26", "2099-11-09", "2000-02-29"]

OPTION_BUILDS = [
    ("NIFTY", "24APR25", 22000.0, "CE"),
    ("USDINR", "24APR25", 83.5, "PE"),
    ("nifty", "24apr25", 500.0, "ce"),
    ("USDINR", "28MAR24", 85.50, "CE"),
    ("BANKNIFTY", "27FEB25", 45000.25, "PE"),
    ("CRUDEOIL", "17APR25", 5000, "CE"),
]
FUTURE_BUILDS = [("NIFTY", "24APR25"), ("gold", "24apr25"), ("CRUDEOIL", "APR25")]

SEGMENT_INPUTS = [
    "NSE",
    "BSE",
    "NFO",
    "BFO",
    "CDS",
    "BCD",
    "MCX",
    "NCDEX",
    "NSE_INDEX",
    "BSE_INDEX",
    "nse",
    " nfo ",
    "NCO",
    "MCX_INDEX",
    "GLOBAL_INDEX",
    "CRYPTO",
    "UNKNOWN",
]
SEGMENT_DIFFERENCES = {"NCO": "COM", "MCX_INDEX": "IDX", "GLOBAL_INDEX": "IDX"}


def _segment_vector(value: str) -> dict[str, Any]:
    try:
        answer: str | None = exchange_segment(value)
    except ValueError:
        answer = None
    vector: dict[str, Any] = {"input": value, "python": answer}
    if value in SEGMENT_DIFFERENCES:
        vector["register"] = SEGMENTS
        vector["rust"] = SEGMENT_DIFFERENCES[value]
    return vector


# ---------------------------------------------------------------------------
# Lot sizes from master rows
# ---------------------------------------------------------------------------


def _dhan(
    security_id: str, name: str, expiry: str, lot: object, instrument: str = "FUTIDX", symbol: str = ""
) -> dict[str, object]:
    return {
        "SEM_SMST_SECURITY_ID": security_id,
        "SEM_CUSTOM_SYMBOL": name,
        "SEM_INSTRUMENT_NAME": instrument,
        "SEM_TRADING_SYMBOL": symbol or f"{name}-FUT",
        "SEM_EXPIRY_DATE": expiry,
        "SEM_LOT_UNITS": lot,
    }


def _neo(
    security_id: str, name: str, expiry: str, lot: object, instrument: str = "FUTIDX", symbol: str = ""
) -> dict[str, object]:
    return {
        "pSymbol": security_id,
        "pSymbolName": name,
        "pInstType": instrument,
        "pTrdSymbol": symbol or f"{name}FUT",
        "pExpiryDate": expiry,
        "lLotSize": lot,
    }


LOT_SCENARIOS: dict[str, list[dict[str, object]]] = {
    "three-months-two-sizes": [
        _dhan("35001", "NIFTY", "2025-12-30", "75"),
        _dhan("35002", "NIFTY", "2026-01-27", "65"),
        _dhan("35003", "NIFTY", "2026-02-24", "65"),
        _neo("53001", "NIFTY", "2025-12-30", "75"),
        _neo("53002", "NIFTY", "2026-01-27", "65"),
        _dhan("35101", "BANKNIFTY", "2025-12-30", "35"),
        _dhan("35102", "BANKNIFTY", "2026-01-27", "30"),
        _dhan("1101", "SENSEX", "2025-12-24", "20"),
        _neo("1201", "Sensex", "2026-01-29", "20"),
    ],
    "options-and-futures": [
        _dhan("40001", "NIFTY", "2025-12-23", "75", "OPTIDX", "NIFTY-Dec2025-26000-CE"),
        _dhan("40002", "NIFTY", "2025-12-30", "75", "OPTIDX", "NIFTY-Dec2025-26000-PE"),
        _dhan("35001", "NIFTY", "2025-12-30", "75"),
        _dhan("35002", "NIFTY", "2026-01-27", "65"),
        _dhan("50001", "RELIANCE", "", "500", "EQUITY", "RELIANCE"),
    ],
    "same-contract-two-sizes": [
        _dhan("35001", "NIFTY", "2025-12-30", "75"),
        _neo("53001", "NIFTY", "2025-12-02", "65"),
    ],
    "same-id-two-sizes": [
        _dhan("35001", "NIFTY", "2025-12-30", "75"),
        _dhan("35001", "NIFTY", "2026-01-27", "65"),
    ],
    "skipped-rows": [
        _dhan("35001", "NIFTY", "2025-12-30", "75"),
        _dhan("35009", "", "2025-12-30", "75"),
        _dhan("35010", "NIFTY", "2026-01-27", "0"),
        _dhan("35011", "NIFTY", "2026-01-27", "7.5"),
        _dhan("35012", "NIFTY", "2026-01-27", "abc"),
        _dhan("", "BANKNIFTY", "2026-01-27", "30"),
    ],
    "named-month-expiries": [
        _dhan("35001", "NIFTY", "Dec 2025", "75"),
        _dhan("35002", "NIFTY", "", "65", "FUTIDX", "NIFTY26JANFUT"),
        _dhan("35003", "NIFTY", "garbage", "65", "FUTIDX", "NIFTY-FUT"),
    ],
    "expired-agree": [
        _dhan("35001", "NIFTY", "2025-10-28", "75"),
        _dhan("35002", "NIFTY", "2025-11-25", "75"),
        _dhan("35101", "BANKNIFTY", "2025-10-28", "35"),
        _dhan("35102", "BANKNIFTY", "2025-11-25", "30"),
    ],
}
AS_OF = ["2025-10-01", "2025-12-01", "2025-12-25", "2025-12-31", "2026-01-28", "2026-03-01"]
LOOKUP_IDS = ["35001", "35002", "35003", "53001", "40001", "50001", "1201", " 35001 ", "", "99999"]
LOOKUP_UNDERLYINGS = ["NIFTY", "nifty", "BANKNIFTY", "SENSEX", "RELIANCE", "FINNIFTY"]


def _typed_rows(rows: list[dict[str, object]]) -> list[dict[str, object]]:
    """The rows after today's Python reads the broker columns, the part Rust
    does not port (broker mapping)."""
    typed: list[dict[str, object]] = []
    for row in rows:
        underlying = lots._underlying(row)  # noqa: SLF001 - recording today's reading
        lot = lots._lot_units(row)  # noqa: SLF001
        if not underlying or lot is None:
            continue
        expiry = lots._expiry(row)  # noqa: SLF001
        kind = lots._kind(row)  # noqa: SLF001
        key = lots._contract_key(underlying, expiry, kind)  # noqa: SLF001
        typed.append(
            {
                "security_id": lots._security_id(row, key),  # noqa: SLF001
                "underlying": underlying,
                "expiry": None if expiry is None else expiry.isoformat(),
                "lot_size": lot,
                "class": kind,
            }
        )
    return typed


def _contract(contract: lots.ContractLot) -> dict[str, object]:
    return {
        "security_ids": list(contract.security_ids),
        "underlying": contract.underlying,
        "expiry": None if contract.expiry is None else contract.expiry.isoformat(),
        "lot_size": contract.lot_size,
        "class": contract.kind,
    }


def _lot_vector(name: str, rows: list[dict[str, object]]) -> dict[str, Any]:
    vector: dict[str, Any] = {"name": name, "rows": _typed_rows(rows)}
    try:
        contracts = lots.contracts_from_rows(rows)
    except ValueError as error:
        # "Scrip master disagrees on the lot size for NIFTY 2025-12-30"
        underlying, when = str(error).rsplit(" ", 2)[-2:]
        vector["python"] = {"conflict": {"underlying": underlying, "expiry": None if when == "undated" else when}}
        return vector
    lookups: list[dict[str, Any]] = []
    for as_of in AS_OF:
        day = date.fromisoformat(as_of)
        lookups.append(
            {
                "as_of": as_of,
                "contract_lot_size": {
                    token: lots.lot_size_for_contract(token, rows, as_of=day) for token in LOOKUP_IDS
                },
                "near_month_lot_size": {
                    name: lots.lot_size_from_master(name, rows, as_of=day) for name in LOOKUP_UNDERLYINGS
                },
                "last_listed_lot": {
                    name: None if (found := lots.last_listed_lot(name, rows, as_of=day)) is None else list(found)
                    for name in LOOKUP_UNDERLYINGS
                },
            }
        )
    vector["python"] = {"contracts": [_contract(contract) for contract in contracts], "lookups": lookups}
    return vector


# ---------------------------------------------------------------------------


def _write(name: str, payload: object) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / f"{name}.json"
    path.write_text(json.dumps(payload, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")


def _each(items: list[Any], build: Callable[..., dict[str, Any]]) -> list[dict[str, Any]]:
    return [build(*item) if isinstance(item, tuple) else build(item) for item in items]


def main() -> None:
    note = "Recorded by scripts/record_core_vectors/instrument.py from today's Python. Do not edit by hand."
    _write("symbols", {"note": note, "vectors": _each(SYMBOLS, _symbol_vector)})
    _write(
        "normalise",
        {
            "note": note,
            "vectors": _each(NORMALISE, _normalise_vector),
            "index_underlyings": sorted(INDEX_UNDERLYINGS),
            "aliases": _aliases(),
        },
    )
    _write(
        "expiry",
        {
            "note": note,
            "vectors": _each(EXPIRIES, _expiry_vector),
            "format": [{"date": text, "python": format_expiry_date(date.fromisoformat(text))} for text in FORMAT_DATES],
        },
    )
    _write(
        "format",
        {
            "note": note,
            "options": [
                {"underlying": u, "expiry": e, "strike": str(s), "kind": k, "python": build_option_symbol(u, e, s, k)}  # type: ignore[arg-type]
                for u, e, s, k in OPTION_BUILDS
            ],
            "futures": [{"underlying": u, "expiry": e, "python": build_future_symbol(u, e)} for u, e in FUTURE_BUILDS],
        },
    )
    _write("segments", {"note": note, "vectors": _each(SEGMENT_INPUTS, _segment_vector)})
    _write("lots", {"note": note, "vectors": [_lot_vector(name, rows) for name, rows in LOT_SCENARIOS.items()]})


if __name__ == "__main__":
    main()
